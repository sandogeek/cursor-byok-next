import { cleanup, computed, createMotion, effect, platform, reduceMotion, Scroll, signal, Text, token, View } from "nsh";
import { Tabs as BaseTabs } from "nsh/base";
import { Application, Tray, currentWindow, titleBar } from "nsh/desktop";
import { t } from "nsh/i18n";
import type { ImageAsset } from "nsh";
import type { WindowRef } from "nsh/desktop";
import type { CallRecord } from "cursor-byok-next/native";
import { continuityEase, motion, playDirectionalReveal } from "../ui/motion";
import { headingWeightClass, rootInterfaceFontClass } from "../ui/fonts";
import type { DialogOrigin } from "../ui/Dialog";
import { NavigationGroup, NavigationItem, NotificationDot, Surface } from "../ui/Surface";
import { CallDetails } from "./CallDetails";
import { Calls, type CallLog } from "./Calls";
import { Overview } from "./Overview";
import { Providers, type CustomProvidersCatalog } from "./Providers";
import { SystemSettings, type SettingsCategory } from "./SystemSettings";
import type { ImageGenPreferences } from "./ImageGenSettings";
import type { WebToolsPreferences } from "./WebToolsSettings";
import {
  AppServicesContext,
  type BackupPreferences,
  type DesktopPreferences,
  type ModelPreferences,
} from "./services";
import {
  createTakeoverController,
  TakeoverDialog,
  TakeoverDock,
  type CursorTakeover,
} from "./Takeover";
import { UpdateDialog } from "./UpdateDialog";
import {
  acknowledgeCurrentUpdate,
  checkDueUpdates,
  currentUpdateVersion,
  hasUnreadUpdate,
  openUpdateDialog,
} from "./updates";

export type { BackupPreferences, CursorTakeover, DesktopPreferences, ImageGenPreferences, ModelPreferences, WebToolsPreferences };

type Page = "overview" | "calls" | "providers" | "settings";
const PAGE_ORDER: readonly Page[] = ["overview", "calls", "providers", "settings"];

export function Cursor(props: { takeover: CursorTakeover; calls: CallLog; desktop: DesktopPreferences; models: ModelPreferences; providers: CustomProvidersCatalog; webTools?: WebToolsPreferences; imageGen?: ImageGenPreferences; backup?: BackupPreferences; trayIcon: ImageAsset | string; silentStart?: boolean; development?: boolean; onWindow?: (window: WindowRef) => void }) {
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
    const trayVersion = computed(() => currentUpdateVersion());
    const trayUnread = computed(() => hasUnreadUpdate());
    effect(() => {
      const version = trayVersion();
      const unread = trayUnread();
      Tray.set({
        icon: props.trayIcon,
        tooltip: version ? t("tray.tooltipUpdate", { version }) : "Cursor-BYOK-Next",
        title: unread ? [{ text: "•", color: token("badge-dot") }] : undefined,
        onClick: reopen,
        menu: [
          { label: t("tray.open"), onSelect: reopen },
          ...(version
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
      window.set({ title: "Cursor-BYOK-Next", closeOnPress: false });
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
  let settingsInitialCategory: SettingsCategory = "all";
  const selectedCall = signal<string | null>(null);
  const selectedCallPreview = signal<CallRecord | null>(null);
  const closingCall = signal(false);
  const selectedProviderId = signal<string | null>(null);
  const addProviderOpen = signal(false);
  const windowSize = signal({ width: 1100, height: 720 });
  const takeoverOrigin = signal<DialogOrigin | null>(null);
  const titleMotion = createMotion();
  const pageMotion = createMotion();
  const callsListMotion = createMotion();

  const openCallDetail = (callId: string, preview?: CallRecord) => {
    closingCall.set(false);
    selectedCallPreview.set(preview ?? null);
    selectedCall.set(callId);
    if (reduceMotion()) {
      void callsListMotion.play({
        keyframes: [{ opacity: 1 }, { opacity: 0 }],
        duration: motion.reducedFadeDuration,
        easing: "easeOut",
        ignoreReduceMotion: true,
      });
    } else {
      void callsListMotion.play({
        keyframes: {
          opacity: [
            { offset: 0, value: 1, easing: "easeOut" },
            { offset: 0.35, value: 0 },
            { offset: 1, value: 0 },
          ],
          translateX: [
            { offset: 0, value: 0, easing: continuityEase },
            { offset: 1, value: -18 },
          ],
        },
        duration: 280,
      });
    }
  };

  const finishCloseCallDetail = () => {
    if (!closingCall()) return;
    closingCall.set(false);
    selectedCall.set(null);
    selectedCallPreview.set(null);
  };

  const closeCallDetail = () => {
    if (selectedCall() === null || closingCall()) return;
    closingCall.set(true);
    if (reduceMotion()) {
      void callsListMotion.play({
        keyframes: [{ opacity: 0 }, { opacity: 1 }],
        duration: motion.reducedFadeDuration,
        easing: "easeOut",
        ignoreReduceMotion: true,
      });
    } else {
      void callsListMotion.play({
        keyframes: {
          opacity: [
            { offset: 0, value: 0, easing: "easeOut" },
            { offset: 1, value: 1 },
          ],
          translateX: [
            { offset: 0, value: -18, easing: continuityEase },
            { offset: 1, value: 0 },
          ],
        },
        duration: 240,
      });
    }
    playDirectionalReveal(titleMotion, {
      axis: "y",
      direction: -1,
      distance: motion.headerTitleDistance,
    });
  };
  const takeoverController = createTakeoverController(props.takeover);
  const services = {
    takeover: props.takeover,
    takeoverController,
    calls: props.calls,
    desktop: props.desktop,
    models: props.models,
    providers: props.providers,
    webTools: props.webTools,
    imageGen: props.imageGen,
    backup: props.backup,
  };
  const title = () =>
    page() === "overview" ? t("nav.overview")
      : page() === "calls" ? t("nav.calls")
      : page() === "settings" ? t("nav.systemSettings")
        : t("nav.providers");
  const go = (next: Page) => {
    const prev = page();
    if (next !== "calls" && closingCall()) {
      closingCall.set(false);
      selectedCall.set(null);
      selectedCallPreview.set(null);
      callsListMotion.reset();
    }
    if (next !== "providers") {
      selectedProviderId.set(null);
      addProviderOpen.set(false);
    }
    if (next === "settings") {
      if (prev !== "settings") {
        settingsInitialCategory = hasUnreadUpdate() ? "about" : "all";
      }
      acknowledgeCurrentUpdate();
    }
    page.set(next);
    if (next !== prev) {
      const direction = PAGE_ORDER.indexOf(next) > PAGE_ORDER.indexOf(prev) ? 1 : -1;
      playDirectionalReveal(titleMotion, {
        axis: "y",
        direction,
        distance: motion.headerTitleDistance,
      });
      playDirectionalReveal(pageMotion, {
        axis: "y",
        direction,
        distance: motion.pageShiftDistance,
      });
    }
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

  const takeoverExpanded = () => takeoverController.dialog() === "detail";

  return (
    <AppServicesContext.Provider value={services}>
      <View
        class={`flex-1 bg-background ${rootInterfaceFontClass()}`}
        onLayout={({ bounds }) => {
          if (bounds.size.width > 0 && bounds.size.height > 0) {
            windowSize.set({ width: bounds.size.width, height: bounds.size.height });
          }
        }}
      >
        <View
          class={`flex-1 flex-row bg-background transition duration-300 ease-continuity motion-reduce:transition-none ${
            takeoverExpanded() ? "scale-[0.94] opacity-70 motion-reduce:scale-100" : "scale-100 opacity-100"
          }`}
        >
      <Surface variant="sidebar" class="w-60 shrink-0 flex-col self-stretch pt-[env(safe-area-inset-top)]">
        {/* The system title bar is hidden: macOS's traffic lights float over the
            sidebar's top left, so the strip keeps their height free and drags
            the window as the bar it replaced did. Linux reserves the equivalent
            strip for its native caption controls. Windows content starts at the
            top edge; its native controls overlay the top right, which stays
            free of UI. */}
        <If when={platform.os === "macos" || (platform.os === "linux" && titleBar().right > 0)}>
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
                closeCallDetail();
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
        <TakeoverDock
          windowSize={() => windowSize()}
          onOrigin={(origin) => takeoverOrigin.set(origin)}
        />
      </Surface>

      <View class="min-w-0 flex-1 pt-[env(safe-area-inset-top)]">
        <If when={platform.os === "linux" && titleBar().right > 0}>
          <View class="shrink-0" style={{ height: titleBar().height }} desktop={{ windowDrag: true }} />
        </If>
        <View
          class={`flex-row items-center justify-between gap-4 px-5 pb-3 ${platform.os === "linux" && titleBar().right > 0 ? "min-h-11 pt-1" : "min-h-14 pt-3.5"}`}
          desktop={{ windowDrag: platform.os === "windows" || titleBar().right === 0 }}
        >
          <View style={titleMotion.style}>
            <Text role="header" class={`text-xl text-foreground ${headingWeightClass()}`}>{title()}</Text>
          </View>
        </View>

        <View class="min-h-0 flex-1" style={pageMotion.style}>
          <If when={page() === "overview"}>
            <Overview />
          </If>
          <If when={page() === "settings"}>
            <SystemSettings initialCategory={settingsInitialCategory} />
          </If>
          <If when={page() === "calls"}>
            <View class="relative min-h-0 flex-1">
              <View
                class="min-h-0 flex-1"
                accessibilityElementsHidden={selectedCall() !== null}
                style={{
                  ...callsListMotion.style,
                  pointerEvents: selectedCall() !== null ? "none" : "auto",
                }}
              >
                <Calls onOpen={openCallDetail} />
              </View>
              <If when={selectedCall() !== null}>
                <View class="absolute inset-0" style={{ pointerEvents: closingCall() ? "none" : "auto" }}>
                  <CallDetails
                    callId={selectedCall() ?? ""}
                    preview={selectedCallPreview()}
                    closing={() => closingCall()}
                    onExited={finishCloseCallDetail}
                    onBack={closeCallDetail}
                  />
                </View>
              </If>
            </View>
          </If>
          <If when={page() === "providers"}>
            <Providers
              selectedId={selectedProviderId}
              onSelectId={(id) => selectedProviderId.set(id)}
              addOpen={addProviderOpen}
              onAddOpenChange={(open) => addProviderOpen.set(open)}
            />
          </If>
        </View>
        </View>
      </View>

      <TakeoverDialog origin={takeoverOrigin()} onOpenSettings={() => go("settings")} />
      <UpdateDialog />
      </View>
    </AppServicesContext.Provider>
  );
}