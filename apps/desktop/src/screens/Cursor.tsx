import { cleanup, effect, platform, Scroll, signal, Text, token, View } from "nsh";
import { Tabs as BaseTabs } from "nsh/base";
import { Application, Tray, currentWindow, titleBar } from "nsh/desktop";
import { t } from "nsh/i18n";
import type { AskQuestionSettings as AskQuestionConfig, DesktopState, ContextPreset, ModelsState } from "cursor-byok-next/native";
import type { ImageAsset } from "nsh";
import type { WindowRef } from "nsh/desktop";
import { Button, IconButton } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { NavigationGroup, NavigationItem, NotificationDot, Surface } from "../ui/Surface";
import type { Appearance } from "../ui/appearance";
import { CallDetails } from "./CallDetails";
import { Calls, type CallLog } from "./Calls";
import { Overview } from "./Overview";
import { Providers, type CustomProvidersCatalog } from "./Providers";
import { SystemSettings } from "./SystemSettings";
import type { ImageGenPreferences } from "./ImageGenSettings";
import type { WebToolsPreferences } from "./WebToolsSettings";
import {
  createTakeoverController,
  TakeoverBanner,
  TakeoverDialog,
  TakeoverDock,
  type CursorTakeover,
} from "./Takeover";
import { UpdateDialog } from "./UpdateDialog";
import {
  acknowledgeCurrentUpdate,
  checkDueUpdates,
  currentUpdateVersion,
  hasAvailableUpdate,
  hasUnreadUpdate,
  openUpdateDialog,
  updateState,
} from "./updates";

export type { CursorTakeover };

type Page = "overview" | "providers" | "calls" | "settings";

export interface DesktopPreferences {
  snapshot(): Promise<DesktopState>;
  restore(): Promise<void>;
  setDockIconVisible(visible: boolean): Promise<DesktopState>;
  setSilentStart(enabled: boolean): Promise<DesktopState>;
  setWindowPresence(presence: "open" | "closed"): Promise<void>;
  setAppearance(appearance: Appearance): Promise<void>;
  pickDirectory(): Promise<string | null>;
}

export interface ModelPreferences {
  snapshot(): Promise<ModelsState>;
  setDefaultContext(preset: ContextPreset): Promise<ModelsState>;
  setAutoReviewModel(modelId: string | null): Promise<ModelsState>;
  setCommitMessageModel(modelId: string | null): Promise<ModelsState>;
  setAskQuestion(config: AskQuestionConfig): Promise<ModelsState>;
}

export type { ImageGenPreferences, WebToolsPreferences };

export function Cursor(props: { takeover: CursorTakeover; calls: CallLog; desktop: DesktopPreferences; models: ModelPreferences; providers: CustomProvidersCatalog; webTools?: WebToolsPreferences; imageGen?: ImageGenPreferences; trayIcon: ImageAsset | string; silentStart?: boolean; development?: boolean; onWindow?: (window: WindowRef) => void }) {
  const window = currentWindow();
  props.onWindow?.(window);
  const isDev = Boolean(props.development);
  const silentStart = !isDev && Boolean(props.silentStart);
  const syncWindowPresence = (presence: "open" | "closed") =>
    props.desktop.setWindowPresence(presence).catch((cause: unknown) => {
      console.warn("the Dock icon state did not follow the window", cause);
    });
  let wasOpen: boolean | undefined = silentStart ? false : undefined;
  const setPresence = (open: boolean) => {
    wasOpen = open;
    return syncWindowPresence(open ? "open" : "closed");
  };
  const reopen = () => {
    if (platform.os === "macos" && wasOpen !== true) {
      // Restore Regular activation policy before focusing when Dock is enabled
      // so the menu bar and Dock icon appear with the window.
      void setPresence(true).finally(() => window.focus());
      return;
    }
    window.focus();
  };
  if (isDev) {
    if (platform.desktop) {
      window.set({ title: "Cursor-BYOK-Next (Dev)" });
      cleanup(Application.on("reopen", () => window.focus()));
    }
  } else {
    effect(() => {
      const update = hasAvailableUpdate() ? updateState().update : null;
      const unread = hasUnreadUpdate();
      const version = update?.version ?? "";
      Tray.set({
        icon: props.trayIcon,
        tooltip: update ? t("tray.tooltipUpdate", { version }) : "Cursor-BYOK-Next",
        title: unread ? [{ text: "•", color: token("badge-dot") }] : undefined,
        onClick: reopen,
        menu: [
          { label: t("tray.open"), onSelect: reopen },
          ...(update
            ? [{
                label: t("tray.updateAvailable", { version }),
                onSelect: () => {
                  reopen();
                  openUpdateDialog();
                },
              }]
            : []),
          { type: "separator" },
          { role: "quit" },
        ],
      });
    });
    if (platform.desktop) {
      window.set({ closeOnPress: false });
      window.on("closePress", () => window.hide());
      cleanup(Application.on("reopen", reopen));
      cleanup(window.on("focusChange", ({ focused }) => {
        if (focused) void checkDueUpdates();
      }));
    }
    // NSH never shows the app host and opens the implicit main window with the
    // app root's first frame (`window.defaultVisible` has no effect in window
    // model v2), so a silent launch hides it while it renders: the request
    // goes to the window before that frame is on the screen.
    if (platform.desktop && silentStart) window.hide();
    if (platform.os === "macos") {
      effect(() => {
        const state = window.state();
        if (!state) return;
        const open = state.visible || state.minimized;
        if (wasOpen === undefined && !open && !silentStart) {
          // NSH 0.7 reports `visible: false` when creating the implicit main
          // window before its first frame; wait for that initial show before
          // tracking open/closed transitions.
          return;
        }
        if (wasOpen !== undefined && open !== wasOpen) {
          void setPresence(open);
        }
        wasOpen = open;
      });
    }
  }
  const page = signal<Page>("providers");
  const selectedCall = signal<string | null>(null);
  const selectedProviderId = signal<string | null>(null);
  const addProviderOpen = signal(false);
  const providersRefresh = signal(0);
  const takeoverController = createTakeoverController(props.takeover);
  const title = () =>
    page() === "overview" ? t("nav.overview")
      : page() === "calls" ? t("nav.calls")
      : page() === "settings" ? t("nav.systemSettings")
        : t("nav.providers");
  const go = (next: Page) => {
    if (next !== "providers") {
      selectedProviderId.set(null);
      addProviderOpen.set(false);
    }
    if (next === "settings") {
      acknowledgeCurrentUpdate();
    }
    page.set(next);
  };

  effect(() => {
    if (page() !== "settings" || !hasUnreadUpdate()) return;
    const visible = !platform.desktop || Boolean(window.state()?.visible);
    if (visible) acknowledgeCurrentUpdate();
  });

  const unreadUpdate = () => hasUnreadUpdate();
  const settingsNavLabel = () => {
    const base = t("nav.systemSettings");
    const version = currentUpdateVersion();
    return unreadUpdate() && version
      ? t("nav.systemSettingsUpdate", { label: base, version })
      : base;
  };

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
          <BaseTabs
            orientation="vertical"
            accessibilityLabel={t("nav.overview")}
            class="relative gap-0.5"
            indicatorClass="inset-x-0 rounded-(--radius) bg-sidebar-accent"
          >
            <NavigationItem
              label={t("nav.overview")}
              icon="chart"
              selected={page() === "overview"}
              onPress={() => go("overview")}
            />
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
              label={t("nav.systemSettings")}
              accessibilityLabel={settingsNavLabel()}
              testID="nav-settings"
              icon="settings"
              selected={page() === "settings"}
              badge={
                <If when={unreadUpdate()}>
                  <NotificationDot testID="nav-settings-update-dot" />
                </If>
              }
              onPress={() => go("settings")}
            />
          </BaseTabs>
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
        </View>

        <If when={page() === "overview"}>
          <Overview log={props.calls} providers={props.providers} />
        </If>
        <If when={page() === "settings"}>
          <SystemSettings
            takeover={props.takeover}
            takeoverState={takeoverController.current}
            onTakeoverState={takeoverController.mutate}
            calls={props.calls}
            desktop={props.desktop}
            models={props.models}
            providers={props.providers}
            webTools={props.webTools}
            imageGen={props.imageGen}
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
            pickDirectory={() => props.desktop.pickDirectory()}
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
      <UpdateDialog />
    </View>
  );
}