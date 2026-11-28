//! macOS `AppView` host for `plugin-nsh-view`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::{JsonValue, platform::Appearance};
use nsh_platform_macos::{
    AppOptions, AppView, AssetBase, ComponentContext, Components, NativeComponent,
    objc2::{AnyThread, MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{NSAutoresizingMaskOptions, NSImage, NSImageScaling, NSImageView, NSView},
    objc2_foundation::{NSPoint, NSRect, NSSize},
    set_components, set_ui_sets,
};
use serde_json::json;

use super::{
    HostHooks, PLUGIN_VIEW_COMPONENT, ParsedViewState, ViewEventFn, ViewTrial,
    bridge::ViewSessionGuard, build_plugin_bundle, plugin_view_limits,
};

/// Registers `plugin-nsh-view` on macOS.
pub(crate) fn register(components: &Components, hooks: HostHooks<Components>) {
    components.register(
        PLUGIN_VIEW_COMPONENT,
        Rc::new(move |ctx| Box::new(MacPluginView::new(ctx, hooks))),
    );
}

fn noop_components(_components: &Components) {}

/// Main-thread RAII guard that temporarily swaps the process-global NSH
/// registries so the child `AppView` receives only `nsh_base::registry()` and
/// zero host native components (`plugin-nsh-view`, etc.).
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

struct MacPluginView {
    ctx: ComponentContext,
    hooks: HostHooks<Components>,
    container: Retained<NSView>,
    child: Rc<AppView>,
    snapshot_view: Retained<NSImageView>,
    state: ParsedViewState,
    generation: Arc<AtomicU64>,
    loaded: Cell<bool>,
    session: RefCell<Option<ViewSessionGuard>>,
}

impl MacPluginView {
    fn new(ctx: ComponentContext, hooks: HostHooks<Components>) -> Self {
        let mtm = MainThreadMarker::new().expect("macOS NativeComponent runs on the main thread");
        let _guard = IsolationGuard::enter(hooks);

        let container = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(100.0, 100.0)),
        );
        container.setWantsLayer(true);
        container.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );

        let child = AppView::new(
            mtm,
            AppOptions {
                app_id: "dev.cursorbyoknext.plugin-view".to_owned(),
                limits: plugin_view_limits(),
                appearance: Appearance::System,
                inline_root: true,
                ..AppOptions::default()
            },
        );
        let child_ns = child.view();
        child_ns.setFrame(container.bounds());
        child_ns.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        container.addSubview(&child_ns);

        let snapshot_view = NSImageView::initWithFrame(NSImageView::alloc(mtm), container.bounds());
        snapshot_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        snapshot_view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        snapshot_view.setHidden(true);
        container.addSubview(&snapshot_view);

        Self {
            ctx,
            hooks,
            container,
            child,
            snapshot_view,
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
        let child_ns = self.child.view();
        if self.state.is_occluded() {
            let bounds = child_ns.bounds();
            let image = if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
                child_ns
                    .bitmapImageRepForCachingDisplayInRect(bounds)
                    .map(|rep| {
                        child_ns.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
                        let img = NSImage::initWithSize(NSImage::alloc(), bounds.size);
                        img.addRepresentation(&rep);
                        img
                    })
            } else {
                None
            };
            self.snapshot_view.setImage(image.as_deref());
            self.snapshot_view.setHidden(false);
            child_ns.setHidden(true);
        } else {
            child_ns.setHidden(false);
            self.snapshot_view.setHidden(true);
            self.snapshot_view.setImage(None);
        }
    }
}

impl Drop for MacPluginView {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.session.borrow_mut().take();
        self.child.stop();
    }
}

impl NativeComponent for MacPluginView {
    fn view(&self) -> Retained<NSView> {
        self.container.clone()
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        match self.state.apply_prop(name, value) {
            super::PropChange::None => {}
            super::PropChange::Reload => self.reload_bundle(),
            super::PropChange::AssetBase => {
                self.child.set_asset_base(
                    self.state
                        .asset_dir()
                        .map(|dir| AssetBase::Directory(dir.clone())),
                );
                if self.loaded.get() {
                    self.reload_bundle();
                }
            }
            super::PropChange::Params => {
                self.state.sync_params(&self.child.host());
                if self.loaded.get() {
                    self.state.send_env(&self.child.host());
                } else {
                    self.reload_bundle();
                }
            }
            super::PropChange::Appearance | super::PropChange::Locale => {
                self.child.set_locale(self.state.locale());
                if self.loaded.get() {
                    self.state.send_env(&self.child.host());
                }
            }
            super::PropChange::Theme => {
                if let Err(err) = self.child.set_theme_overrides(self.state.theme_overrides()) {
                    self.ctx.emit(
                        "error",
                        json!({ "message": err.to_string(), "fatal": false }),
                    );
                }
            }
            super::PropChange::Occluded => self.sync_occlusion(),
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
