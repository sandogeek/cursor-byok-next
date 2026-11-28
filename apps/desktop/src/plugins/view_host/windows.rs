//! Windows (Win32 + Direct2D) `AppView` host for `plugin-nsh-view`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::{JsonValue, platform::Appearance};
use nsh_platform_windows::{
    AppOptions, AppView, AssetBase, ComponentContext, Components, NativeComponent, set_components,
    set_ui_sets,
    windows::Win32::{
        Foundation::HWND,
        Graphics::Direct2D::{
            Common::{D2D_RECT_F, D2D1_COLOR_F},
            ID2D1DeviceContext,
        },
        UI::WindowsAndMessaging::{DestroyWindow, SW_HIDE, SW_SHOW, ShowWindow},
    },
};
use serde_json::json;

use super::{
    HostHooks, PLUGIN_VIEW_COMPONENT, ParsedViewState, PropChange, ViewEventFn, ViewTrial,
    bridge::ViewSessionGuard, build_plugin_bundle, plugin_view_limits,
};

/// Registers `plugin-nsh-view` on Windows.
pub(crate) fn register(components: &Components, hooks: HostHooks<Components>) {
    components.register(
        PLUGIN_VIEW_COMPONENT,
        Rc::new(move |ctx| Box::new(WindowsPluginView::new(ctx, hooks))),
    );
}

fn noop_components(_components: &Components) {}

struct IsolationGuard {
    hooks: HostHooks<Components>,
}

impl IsolationGuard {
    fn enter(hooks: HostHooks<Components>) -> Self {
        set_ui_sets(vec![nsh_base::registry()]);
        set_components(noop_components);
        Self { hooks }
    }
}

impl Drop for IsolationGuard {
    fn drop(&mut self) {
        (self.hooks.restore_ui_sets)();
        (self.hooks.restore_components)();
    }
}

struct WindowsPluginView {
    ctx: ComponentContext,
    hooks: HostHooks<Components>,
    child: Rc<AppView>,
    state: ParsedViewState,
    generation: Arc<AtomicU64>,
    loaded: Cell<bool>,
    session: RefCell<Option<ViewSessionGuard>>,
}

impl WindowsPluginView {
    fn new(ctx: ComponentContext, hooks: HostHooks<Components>) -> Self {
        let _guard = IsolationGuard::enter(hooks);

        let child = AppView::new(
            None,
            AppOptions {
                app_id: "dev.cursorbyoknext.plugin-view".to_owned(),
                limits: plugin_view_limits(),
                appearance: Appearance::System,
                skip_taskbar: true,
                inline_root: true,
                ..AppOptions::default()
            },
        )
        .expect("child Win32 AppView creates");

        Self {
            ctx,
            hooks,
            child,
            state: ParsedViewState::default(),
            generation: Arc::new(AtomicU64::new(0)),
            loaded: Cell::new(false),
            session: RefCell::new(None),
        }
    }

    fn reload_bundle(&self) {
        let Some(code) = self.state.code() else {
            return;
        };
        if self.state.identity().is_none() {
            return;
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let emit: ViewEventFn = {
            let ctx = self.ctx.clone();
            Arc::new(move |name, payload| ctx.emit(name, payload))
        };
        let trial = ViewTrial::new(generation, Arc::clone(&self.generation), Arc::clone(&emit));
        let bundle = build_plugin_bundle(code.to_owned(), trial);

        let asset_base = self
            .state
            .asset_dir()
            .map(|dir| AssetBase::Directory(dir.clone()));
        self.child.set_asset_base(asset_base);
        self.state.sync_params(&self.child.host());
        let next_session = self.state.attach_channel(&self.child.host(), emit);
        *self.session.borrow_mut() = next_session;
        self.child.set_locale(self.state.locale());
        let theme_json = self.state.resolved_theme();
        if let Err(err) = self.child.set_theme_overrides(theme_json) {
            self.ctx.emit(
                "error",
                json!({ "message": err.to_string(), "fatal": false }),
            );
        }

        let _guard = IsolationGuard::enter(self.hooks);
        self.child.load(bundle.into());
        self.loaded.set(true);
    }

    fn sync_occlusion(&self) {
        let cmd = if self.state.is_occluded() {
            SW_HIDE
        } else {
            SW_SHOW
        };
        // SAFETY: `self.child.hwnd()` is a live Win32 window owned by `self.child`.
        unsafe {
            let _ = ShowWindow(self.child.hwnd(), cmd);
        }
        self.ctx.redraw();
    }
}

impl Drop for WindowsPluginView {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.session.borrow_mut().take();
        self.child.stop();
        // SAFETY: `self.child.hwnd()` was created by `AppView::new` and outlives
        // `self.child.stop()`.
        unsafe {
            let _ = DestroyWindow(self.child.hwnd());
        }
    }
}

impl NativeComponent for WindowsPluginView {
    fn window(&self) -> Option<HWND> {
        Some(self.child.hwnd())
    }

    fn draw(&self, dc: &ID2D1DeviceContext, size: (f32, f32)) {
        if !self.state.is_occluded() {
            return;
        }
        let color = D2D1_COLOR_F {
            r: 0.5,
            g: 0.5,
            b: 0.54,
            a: 0.12,
        };
        let rect = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: size.0,
            bottom: size.1,
        };
        // SAFETY: `dc` is the active Direct2D render target for this frame.
        unsafe {
            if let Ok(brush) = dc.CreateSolidColorBrush(&color, None) {
                dc.FillRectangle(&rect, &brush);
            }
        }
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        match self.state.apply_prop(name, value) {
            PropChange::None => {}
            PropChange::Reload => self.reload_bundle(),
            PropChange::AssetBase => {
                self.child.set_asset_base(
                    self.state
                        .asset_dir()
                        .map(|dir| AssetBase::Directory(dir.clone())),
                );
                if self.loaded.get() {
                    self.reload_bundle();
                }
            }
            PropChange::Params => {
                self.state.sync_params(&self.child.host());
                if self.loaded.get() {
                    self.state.send_env(&self.child.host());
                } else {
                    self.reload_bundle();
                }
            }
            PropChange::Appearance | PropChange::Locale => {
                self.child.set_locale(self.state.locale());
                if self.loaded.get() {
                    self.state.send_env(&self.child.host());
                }
            }
            PropChange::Theme => {
                if let Err(err) = self.child.set_theme_overrides(self.state.theme_overrides()) {
                    self.ctx.emit(
                        "error",
                        json!({ "message": err.to_string(), "fatal": false }),
                    );
                }
            }
            PropChange::Occluded => self.sync_occlusion(),
        }
    }

    fn command(&mut self, name: &str, args: &JsonValue) {
        match name {
            "reload" => self.reload_bundle(),
            "hostEvent" => {
                if let Some(event) = args.get("event").and_then(JsonValue::as_str) {
                    let data = args.get("payload").cloned().unwrap_or(JsonValue::Null);
                    let _ = self.child.host().send(event, data);
                }
            }
            _ => {}
        }
    }
}
