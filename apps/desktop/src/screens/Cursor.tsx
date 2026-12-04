import { effect, platform, Scroll, signal, Text, View } from "nsh";
import { Tray, currentWindow, titleBar } from "nsh/desktop";
import { t } from "nsh/i18n";
import type { DesktopState, ContextPreset, ModelsState } from "cursor-byok-next/native";
import type { ImageAsset } from "nsh";
import type { WindowRef } from "nsh/desktop";
import { Button, IconButton } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { NavigationGroup, NavigationItem, Surface } from "../ui/Surface";
import type { Appearance } from "../ui/appearance";
import { CallDetails } from "./CallDetails";
import { Calls, type CallLog } from "./Calls";
import { Plugins, type PluginCatalog, type PluginViewTarget } from "./Plugins";
import { Providers, type CustomProvidersCatalog } from "./Providers";
import { SystemSettings } from "./SystemSettings";
import {
  createTakeoverController,
  TakeoverBanner,
  TakeoverDialog,
  TakeoverDock,
  type CursorTakeover,
} from "./Takeover";

export type { CursorTakeover };

type Page = "providers" | "plugins" | "calls" | "settings";

export interface DesktopPreferences {
  snapshot(): Promise<DesktopState>;
  restore(): Promise<void>;
  setDockIconVisible(visible: boolean): Promise<DesktopState>;
  setSilentStart(enabled: boolean): Promise<DesktopState>;
  setWindowPresence(presence: "open" | "closed"): Promise<void>;
  setAppearance(appearance: Appearance): Promise<void>;
}

export interface ModelPreferences {
  snapshot(): Promise<ModelsState>;
  setDefaultContext(preset: ContextPreset): Promise<ModelsState>;
}

export function Cursor(props: { takeover: CursorTakeover; plugins: PluginCatalog; calls: CallLog; desktop: DesktopPreferences; models: ModelPreferences; providers: CustomProvidersCatalog; trayIcon: ImageAsset | string; silentStart?: boolean; development?: boolean; onWindow?: (window: WindowRef) => void }) {
  const window = currentWindow();
  props.onWindow?.(window);
  const isDev = Boolean(props.development);
  const silentStart = !isDev && Boolean(props.silentStart);
  const syncWindowPresence = (presence: "open" | "closed") =>
    props.desktop.setWindowPresence(presence).catch((cause: unknown) => {
      console.warn("the Dock icon state did not follow the window", cause);
    });
  const reopen = () => {
    if (platform.os === "macos") {
      // Restore Regular activation policy before focusing when Dock is enabled
      // so the menu bar and Dock icon appear with the window.
      void syncWindowPresence("open").finally(() => window.focus());
      return;
    }
    window.focus();
  };
  if (isDev) {
    if (platform.desktop) {
      window.set({ title: "Cursor-BYOK-Next (Dev)" });
    }
  } else {
    Tray.set({
      icon: props.trayIcon,
      tooltip: "Cursor-BYOK-Next",
      onClick: reopen,
      menu: [
        { label: t("tray.open"), onSelect: reopen },
        { type: "separator" },
        { role: "quit" },
      ],
    });
    if (platform.desktop) {
      window.set({ closeOnPress: false });
      window.on("closePress", () => window.hide());
    }
    // NSH opens the first window with the first frame (`window.defaultVisible`
    // has no effect), so a silent launch hides it while it renders: the request
    // goes to the window before that frame is on the screen.
    if (platform.desktop && silentStart) window.hide();
    if (platform.os === "macos") {
      let wasOpen = !silentStart;
      effect(() => {
        const state = window.state();
        if (!state) return;
        const open = state.visible || state.minimized;
        if (open !== wasOpen) {
          void syncWindowPresence(open ? "open" : "closed");
        }
        wasOpen = open;
      });
    }
  }
  const page = signal<Page>("providers");
  const selectedCall = signal<string | null>(null);
  // The plugins page's own chrome: which plugin view is open, and whether the
  // install dialog is showing. Both live here because the header renders the
  // install action and the two are mutually exclusive.
  const pluginView = signal<PluginViewTarget | null>(null);
  const installOpen = signal(false);
  const selectedProviderId = signal<string | null>(null);
  const addProviderOpen = signal(false);
  const providersRefresh = signal(0);
  const takeoverController = createTakeoverController(props.takeover);
  const title = () =>
    page() === "plugins" ? t("nav.plugins")
      : page() === "calls" ? t("nav.calls")
        : page() === "settings" ? t("nav.systemSettings")
          : t("nav.providers");
  // Leaving the plugins page drops its chrome, as it did when the page owned
  // these signals and unmounted.
  const go = (next: Page) => {
    if (next !== "plugins") {
      pluginView.set(null);
      installOpen.set(false);
    }
    if (next !== "providers") {
      selectedProviderId.set(null);
      addProviderOpen.set(false);
    }
    page.set(next);
  };
  const canInstallPlugin = () => Boolean(props.plugins.previewPackage && props.plugins.installPackage);

  return (
    <View class="flex-1 flex-row bg-background">
      <Surface variant="sidebar" class="w-60 shrink-0 flex-col self-stretch pt-[env(safe-area-inset-top)]">
        {/* The system title bar is hidden: macOS's traffic lights float over the
            sidebar's top left, so the strip keeps their height free and drags
            the window as the bar it replaced did. Windows' and GTK's window
            buttons are on the right instead, where the header reserves them. */}
        <If when={platform.os === "macos"}>
          <View class="shrink-0" style={{ height: titleBar().height }} desktop={{ windowDrag: true }} />
        </If>
        <Scroll class="min-h-0 flex-1" contentClass="py-1.5 pl-1.5 pr-3">
          <View class="gap-0.5">
            <NavigationItem label={t("nav.overview")} icon="chart" disabled />
            <NavigationItem
              label={t("nav.calls")}
              icon="list"
              selected={page() === "calls"}
              onPress={() => {
                selectedCall.set(null);
                go("calls");
              }}
            />
            <NavigationGroup label={t("nav.modelConfig")} />
            <NavigationItem
              label={t("nav.providers")}
              icon="layers"
              selected={page() === "providers"}
              onPress={() => {
                selectedProviderId.set(null);
                addProviderOpen.set(false);
                go("providers");
              }}
            />
            <NavigationGroup label={t("nav.settings")} />
            <NavigationItem
              label={t("nav.plugins")}
              icon="plugin"
              selected={page() === "plugins"}
              onPress={() => go("plugins")}
            />
            <NavigationItem
              label={t("nav.systemSettings")}
              icon="settings"
              selected={page() === "settings"}
              onPress={() => go("settings")}
            />
          </View>
        </Scroll>
        <TakeoverDock controller={takeoverController} />
      </Surface>

      <View class="min-w-0 flex-1 pt-[env(safe-area-inset-top)]">
        <View class="min-h-16 flex-row items-center justify-between gap-4 pb-3 pl-5" style={{ paddingRight: 16 + titleBar().right }} desktop={{ windowDrag: true }}>
          <Text role="header" class="text-2xl font-semibold text-foreground">{title()}</Text>
          <If when={page() === "providers" && selectedProviderId() === null}>
            <View class="flex-row items-center gap-2">
              <Button
                accessibilityLabel={t("providers.add.open")}
                testID="providers-add-open"
                onPress={() => addProviderOpen.set(true)}
              >
                <Icon name="plus" size="sm" tone="card" />
                <Text class="text-sm text-card-foreground">{t("providers.add.open")}</Text>
              </Button>
              <IconButton
                label={t("common.refresh")}
                icon="refresh"
                onPress={() => providersRefresh.update((n) => n + 1)}
              />
            </View>
          </If>
          <If when={page() === "plugins" && pluginView() === null && canInstallPlugin()}>
            <Button
              accessibilityLabel={t("plugins.install.open")}
              onPress={() => installOpen.set(true)}
            >
              <Icon name="plus" size="sm" tone="card" />
              <Text class="text-sm text-card-foreground">{t("plugins.install.open")}</Text>
            </Button>
          </If>
        </View>

        <If when={page() === "plugins"}>
          <Plugins
            catalog={props.plugins}
            view={pluginView}
            onViewChange={(view) => pluginView.set(view)}
            installOpen={installOpen}
            onInstallOpenChange={(open) => installOpen.set(open)}
          />
        </If>
        <If when={page() === "settings"}>
          <SystemSettings
            takeover={props.takeover}
            takeoverState={takeoverController.current}
            onTakeoverState={takeoverController.mutate}
            calls={props.calls}
            desktop={props.desktop}
            models={props.models}
          />
        </If>
        <If when={page() === "calls" && selectedCall() === null}>
          <Calls log={props.calls} onOpen={(callId) => selectedCall.set(callId)} />
        </If>
        <If when={page() === "calls" && selectedCall() !== null}>
          <CallDetails
            callId={selectedCall() ?? ""}
            inspector={props.calls}
            onBack={() => selectedCall.set(null)}
          />
        </If>
        <If when={page() === "providers"}>
          <Providers
            catalog={props.providers}
            takeover={takeoverController}
            selectedId={selectedProviderId}
            onSelectId={(id) => selectedProviderId.set(id)}
            addOpen={addProviderOpen}
            onAddOpenChange={(open) => addProviderOpen.set(open)}
            refreshTick={providersRefresh}
          />
        </If>
      </View>

      <TakeoverDialog controller={takeoverController} onOpenSettings={() => go("settings")} />
    </View>
  );
}