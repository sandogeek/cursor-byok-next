//! Linux (GTK 4) `AppView` host for `plugin-nsh-view`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::{JsonValue, platform::Appearance};
use nsh_platform_linux::{
    AppOptions, AppView, AssetBase, ComponentContext, Components, NativeComponent,
    gtk4::{self as gtk, prelude::*},
    set_components, set_ui_sets,
};
use serde_json::json;

use super::{
    HostHooks, PLUGIN_VIEW_COMPONENT, ParsedViewState, PropChange, ViewEventFn, ViewTrial,
    bridge::ViewSessionGuard, build_plugin_bundle, plugin_view_limits,
};

/// Registers `plugin-nsh-view` on Linux.
pub(crate) fn register(components: &Components, hooks: HostHooks<Components>) {
    components.register(
        PLUGIN_VIEW_COMPONENT,
        Rc::new(move |ctx| Box::new(LinuxPluginView::new(ctx, hooks))),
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

struct LinuxPluginView {
    ctx: ComponentContext,
    hooks: HostHooks<Components>,
    stack: gtk::Stack,
    child: Rc<AppView>,
    fallback: gtk::Picture,
    state: ParsedViewState,
    generation: Arc<AtomicU64>,
    loaded: Cell<bool>,
    session: RefCell<Option<ViewSessionGuard>>,
}

impl LinuxPluginView {
    fn new(ctx: ComponentContext, hooks: HostHooks<Components>) -> Self {
        let _guard = IsolationGuard::enter(hooks);

        let child = AppView::new(AppOptions {
            app_id: "dev.cursorbyoknext.plugin-view".to_owned(),
            limits: plugin_view_limits(),
            appearance: Appearance::System,
            inline_root: true,
            ..AppOptions::default()
        });
        let child_widget = child.widget();
        let fallback = gtk::Picture::new();
        fallback.set_can_shrink(true);

        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.add_named(&child_widget, Some("live"));
        stack.add_named(&fallback, Some("occluded"));
        stack.set_visible_child_name("live");

        Self {
            ctx,
            hooks,
            stack,
            child,
            fallback,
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
        if self.state.is_occluded() {
            let paintable = gtk::WidgetPaintable::new(Some(&self.child.widget()));
            self.fallback.set_paintable(Some(&paintable));
            self.stack.set_visible_child_name("occluded");
        } else {
            self.stack.set_visible_child_name("live");
            self.fallback.set_paintable(gtk::gdk::Paintable::NONE);
        }
    }
}

impl Drop for LinuxPluginView {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.session.borrow_mut().take();
        self.child.stop();
    }
}

impl NativeComponent for LinuxPluginView {
    fn widget(&self) -> gtk::Widget {
        self.stack.clone().upcast()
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
