import { effect, resource, signal, Text, View } from "nsh";
import { Button as BaseButton, Collapsible } from "nsh/base";
import { t } from "nsh/i18n";
import type { GrokCliSettings, HarnessState } from "cursor-byok-next/native";
import { Button, IconButton } from "../ui/Button";
import { Dialog, type DialogOrigin } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { colorMotion } from "../ui/motion";
import { copyText } from "../ui/Record";
import { StatusBadge, Surface } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { defaultGrokCliSettings } from "./GrokCliSettings";
import { useAppServices } from "./services";

export interface CursorTakeover {
  status(): Promise<HarnessState>;
  initializeCa(): Promise<HarnessState>;
  setEnabled(enabled: boolean): Promise<HarnessState>;
  setPreferredPort(port: number | null): Promise<HarnessState>;
  launchCursor(): Promise<HarnessState>;
  setGlassShortcut(enabled: boolean): Promise<HarnessState>;
  setGrokCliEnabled(enabled: boolean): Promise<HarnessState>;
  setGrokCliSettings(settings: GrokCliSettings): Promise<HarnessState>;
}

export const initialHarnessState: HarnessState = {
  platform: "unknown",
  ca: "missing",
  integration: "disabled",
  settingsApplied: false,
  preferredProxyPort: null,
  glass: {
    health: "disabled",
    daemonRunning: false,
    launchedWithProxy: false,
    cursorInstalled: false,
    shortcutSupported: false,
    shortcutInstalled: false,
  },
  dataDir: "",
  grokCli: {
    supported: false,
    installed: false,
    rcPath: null,
    command: "",
    directOverride: false,
    settings: defaultGrokCliSettings,
  },
};

export type TakeoverDialogKind = "detail" | "confirmDisable" | null;

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function portSummary(current: HarnessState) {
  if (current.preferredProxyPort === 0) {
    return current.proxyPort
      ? t("takeover.dialog.detail.portAuto", { port: String(current.proxyPort) })
      : t("takeover.dialog.detail.portAutoUnbound");
  }
  if (current.preferredProxyPort != null) {
    return t("takeover.dialog.detail.portFixed", { port: String(current.preferredProxyPort) });
  }
  return current.proxyPort
    ? t("takeover.dialog.detail.portAuto", { port: String(current.proxyPort) })
    : t("takeover.dialog.detail.portReuse");
}

export interface TakeoverController {
  current(): HarnessState;
  loading(): boolean;
  statusError(): unknown;
  busy(): boolean;
  error(): string;
  dialog(): TakeoverDialogKind;
  copiedCommand(): boolean;
  copiedProxy(): boolean;
  copiedCliCommand(): boolean;
  enabled(): boolean;
  degraded(): boolean;
  caReady(): boolean;
  statusLabel(): string;
  statusTone(): "neutral" | "success" | "warning";
  takeoverLabel(): string;
  mutate(next: HarnessState): void;
  refresh(): void;
  initialize(): Promise<void>;
  requestToggle(checked: boolean): void;
  confirmDisable(): void;
  launchCursor(): void;
  toggleGlassShortcut(checked: boolean): void;
  toggleGrokCli(checked: boolean): void;
  openDetail(): void;
  closeDialog(): void;
  copyCommand(): Promise<void>;
  copyProxyUrl(): Promise<void>;
  copyCliCommand(): Promise<void>;
}

export function createTakeoverController(takeover: CursorTakeover): TakeoverController {
  const state = resource(() => takeover.status(), { initialValue: initialHarnessState });
  const busy = signal(false);
  const error = signal("");
  const dialog = signal<TakeoverDialogKind>(null);
  const copiedCommand = signal(false);
  const copiedProxy = signal(false);
  const copiedCliCommand = signal(false);

  const current = () => state() ?? initialHarnessState;
  const loading = () => state.loading();
  const statusError = () => state.error();
  const enabled = () => current().integration === "enabled";
  const degraded = () => current().integration === "degraded";
  const caReady = () => current().ca === "ready";

  const statusLabel = () => {
    if (statusError()) return t("takeover.status.unknown");
    if (degraded()) return t("takeover.status.degraded");
    if (!caReady()) return t("takeover.status.needsCa");
    return enabled() ? t("takeover.status.enabled") : t("takeover.status.disabled");
  };

  const statusTone = (): "neutral" | "success" | "warning" => {
    if (statusError() || degraded() || !caReady()) return "warning";
    return enabled() ? "success" : "neutral";
  };

  const takeoverLabel = () => enabled() ? t("takeover.switch.disable") : t("takeover.switch.enable");

  const clearTransient = () => {
    error.set("");
    copiedCommand.set(false);
    copiedProxy.set(false);
    copiedCliCommand.set(false);
  };

  const perform = async (operation: () => Promise<HarnessState>) => {
    if (busy()) return;
    busy.set(true);
    clearTransient();
    try {
      state.mutate(await operation());
    } catch (cause) {
      error.set(errorText(cause));
      state.refetch();
    } finally {
      busy.set(false);
    }
  };

  const refresh = () => {
    clearTransient();
    state.refetch();
  };

  const initialize = async () => {
    await perform(async () => {
      const next = await takeover.initializeCa();
      if (next.ca === "untrusted" && next.caInstallCommand) {
        dialog.set("detail");
      }
      return next;
    });
  };

  const requestToggle = (checked: boolean) => {
    if (checked) {
      void perform(() => takeover.setEnabled(true));
      return;
    }
    dialog.set("confirmDisable");
  };

  const confirmDisable = () => {
    dialog.set(null);
    void perform(() => takeover.setEnabled(false));
  };

  const launchCursor = () => {
    void perform(() => takeover.launchCursor());
  };

  const toggleGlassShortcut = (checked: boolean) => {
    void perform(() => takeover.setGlassShortcut(checked));
  };

  const toggleGrokCli = (checked: boolean) => {
    void perform(() => takeover.setGrokCliEnabled(checked));
  };

  const openDetail = () => {
    clearTransient();
    dialog.set("detail");
  };

  const closeDialog = () => {
    dialog.set(null);
  };

  const copyCommand = async () => {
    const command = current().caInstallCommand;
    if (!command) return;
    try {
      await copyText(command);
      copiedCommand.set(true);
      error.set("");
    } catch (cause) {
      error.set(t("takeover.error.copy", { message: errorText(cause) }));
    }
  };

  const copyProxyUrl = async () => {
    const proxyUrl = current().proxyUrl;
    if (!proxyUrl) return;
    try {
      await copyText(proxyUrl);
      copiedProxy.set(true);
      error.set("");
    } catch (cause) {
      error.set(t("takeover.error.copy", { message: errorText(cause) }));
    }
  };

  const copyCliCommand = async () => {
    const command = current().grokCli.command;
    if (!command) return;
    try {
      await copyText(command);
      copiedCliCommand.set(true);
      error.set("");
    } catch (cause) {
      error.set(t("takeover.error.copy", { message: errorText(cause) }));
    }
  };

  return {
    current,
    loading,
    statusError,
    busy: () => busy(),
    error: () => error(),
    dialog: () => dialog(),
    copiedCommand: () => copiedCommand(),
    copiedProxy: () => copiedProxy(),
    copiedCliCommand: () => copiedCliCommand(),
    enabled,
    degraded,
    caReady,
    statusLabel,
    statusTone,
    takeoverLabel,
    mutate: (next) => state.mutate(next),
    refresh,
    initialize,
    requestToggle,
    confirmDisable,
    launchCursor,
    toggleGlassShortcut,
    toggleGrokCli,
    openDetail,
    closeDialog,
    copyCommand,
    copyProxyUrl,
    copyCliCommand,
  };
}

export function TakeoverDock(props: {
  windowSize?: () => { width: number; height: number };
  onOrigin?: (origin: DialogOrigin) => void;
}) {
  const c = useAppServices().takeoverController;
  let dockFrame: { x: number; y: number; width: number; height: number } | null = null;
  let buttonFrame: { x: number; y: number; width: number; height: number } | null = null;

  const updateOrigin = () => {
    if (!dockFrame || !buttonFrame || !props.onOrigin) return;
    const win = props.windowSize?.() ?? { width: 1100, height: 720 };
    if (win.width <= 0 || win.height <= 0 || buttonFrame.width <= 0 || buttonFrame.height <= 0) return;
    const btnCenterX = dockFrame.x + 6 + buttonFrame.x + buttonFrame.width / 2;
    const btnCenterY = dockFrame.y + 7 + buttonFrame.y + buttonFrame.height / 2;
    const dialogWidth = Math.min(460, win.width * 0.9);
    const dialogHeight = Math.min(260, win.height * 0.88);
    props.onOrigin({
      dx: btnCenterX - win.width / 2,
      dy: btnCenterY - win.height / 2,
      scaleX: Math.max(0.18, Math.min(0.95, buttonFrame.width / dialogWidth)),
      scaleY: Math.max(0.08, Math.min(0.6, buttonFrame.height / dialogHeight)),
    });
  };

  if (props.windowSize) {
    effect(() => {
      void props.windowSize!();
      updateOrigin();
    });
  }

  const dotClass = () => {
    const tone = c.statusTone();
    if (tone === "success") return "bg-success";
    if (tone === "warning") return "bg-warning";
    return "bg-muted-foreground";
  };

  const subtitle = () => {
    if (c.statusError()) return { text: t("takeover.dock.error"), mono: false, warning: true };
    const ca = c.current().ca;
    if (ca === "missing") return { text: t("takeover.dock.missing"), mono: false, warning: true };
    if (ca === "untrusted") return { text: t("takeover.dock.untrusted"), mono: false, warning: true };
    if (ca === "invalid") return { text: t("takeover.dock.invalid"), mono: false, warning: true };
    if (c.degraded()) return { text: t("takeover.dock.degraded"), mono: false, warning: true };
    const proxyUrl = c.current().proxyUrl;
    if (c.enabled() && proxyUrl) {
      return { text: proxyUrl.replace(/^https?:\/\//, ""), mono: true, warning: false };
    }
    return { text: t("takeover.ready.disabled"), mono: false, warning: false };
  };

  return (
    <View
      class="shrink-0 border-t border-sidebar-border p-1.5"
      onLayout={({ bounds }) => {
        dockFrame = {
          x: bounds.origin.x,
          y: bounds.origin.y,
          width: bounds.size.width,
          height: bounds.size.height,
        };
        updateOrigin();
      }}
    >
      <View class="flex-row items-center gap-1.5">
        <BaseButton
          testID="takeover-dock-button"
          accessibilityLabel={t("takeover.dock.open", { status: c.statusLabel() })}
          onPress={c.openDetail}
          onLayout={({ bounds }) => {
            buttonFrame = {
              x: bounds.origin.x,
              y: bounds.origin.y,
              width: bounds.size.width,
              height: bounds.size.height,
            };
            updateOrigin();
          }}
          class={`min-w-0 flex-1 flex-row items-center gap-2 rounded-(--radius) bg-transparent px-2 py-1.5 ${colorMotion} hover:bg-sidebar-accent/60 active:bg-sidebar-accent focus-visible:ring-2 focus-visible:ring-ring`}
        >
          <View class="h-5 w-5 shrink-0 items-center justify-center">
            <Icon name="cursor" tone="sidebar" />
          </View>
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="flex-row items-center gap-1.5">
              <View class={`size-2 shrink-0 rounded-full ${dotClass()}`} />
              <Text class="min-w-0 flex-1 truncate text-xs font-medium text-sidebar-foreground">
                {t("takeover.dock.title", { status: c.statusLabel() })}
              </Text>
            </View>
            <Text class={`truncate text-xs ${subtitle().mono ? "font-mono" : ""} ${subtitle().warning ? "text-warning" : "text-muted-foreground"}`}>
              {subtitle().text}
            </Text>
          </View>
          <If when={!c.statusError() && !c.caReady()}>
            <Icon name="chevronRight" size="sm" tone="muted" />
          </If>
        </BaseButton>
        <If when={!c.statusError() && c.caReady()}>
          <View class="shrink-0 pr-1">
            <Switch
              testID="takeover-dock-switch"
              checked={c.enabled()}
              label={c.takeoverLabel()}
              disabled={c.busy() || c.loading()}
              onChange={({ checked }) => c.requestToggle(checked)}
            />
          </View>
        </If>
        <If when={c.statusError()}>
          <IconButton
            label={t("common.retry")}
            icon="refresh"
            loading={c.loading()}
            disabled={c.busy()}
            onPress={c.refresh}
          />
        </If>
      </View>
      <If when={c.error() && c.dialog() === null}>
        <Text role="alert" class="px-2 pt-1 text-xs text-warning">{c.error()}</Text>
      </If>
    </View>
  );
}

export function TakeoverBanner() {
  const c = useAppServices().takeoverController;
  const visible = () => Boolean(c.statusError()) || !c.caReady() || c.degraded() || !c.enabled();
  const isWarning = () => Boolean(c.statusError()) || !c.caReady() || c.degraded();

  const heading = () => {
    if (c.statusError()) return t("takeover.error.status");
    const ca = c.current().ca;
    if (ca === "missing") return t("takeover.ca.missing.title");
    if (ca === "untrusted") return t("takeover.ca.untrusted.title");
    if (ca === "invalid") return t("takeover.ca.invalid.title");
    if (c.degraded()) return t("takeover.status.degraded");
    return t("takeover.ready.disabled");
  };

  const body = () => {
    if (c.statusError()) return errorText(c.statusError());
    const ca = c.current().ca;
    if (ca === "missing") return t("takeover.banner.missing");
    if (ca === "untrusted") return t("takeover.banner.untrusted");
    if (ca === "invalid") return t("takeover.ca.invalid.body");
    if (c.degraded()) return t("takeover.ready.body.degraded");
    return t("takeover.banner.disabled");
  };

  return (
    <Collapsible
      open={visible()}
      reveal
      content={
        <View
          class={`flex-row flex-wrap items-center justify-between gap-4 rounded-(--radius-lg) border bg-card px-4 py-3.5 ${isWarning() ? "border-warning/35" : "border-border/80"}`}
        >
          <View class="min-w-0 flex-1 flex-row items-center gap-3">
            <View
              class={`size-8 shrink-0 items-center justify-center rounded-(--radius) ${isWarning() ? "bg-warning/15" : "bg-muted/80"}`}
            >
              <Icon name="cursor" size="sm" tone={isWarning() ? "warning" : "muted"} />
            </View>
            <View class="min-w-0 flex-1 gap-1">
              <Text role="header" class="text-sm font-semibold text-foreground">{heading()}</Text>
              <Text class="text-xs leading-relaxed text-muted-foreground">{body()}</Text>
            </View>
          </View>
          <View class="shrink-0 flex-row items-center gap-2">
            <If when={Boolean(c.statusError())}>
              <Button label={t("common.retry")} variant="primary" size="sm" loading={c.loading()} onPress={c.refresh} />
            </If>
            <If when={!c.statusError() && c.current().ca === "missing"}>
              <Button label={t("takeover.ca.initialize")} variant="primary" size="sm" loading={c.busy()} onPress={() => void c.initialize()} />
            </If>
            <If when={!c.statusError() && c.current().ca === "untrusted"}>
              <Button label={t("takeover.ca.install")} variant="primary" size="sm" disabled={!c.current().caInstallCommand} onPress={c.openDetail} />
              <Button label={t("takeover.ca.refresh")} size="sm" loading={c.loading()} disabled={c.busy()} onPress={c.refresh} />
            </If>
            <If when={!c.statusError() && c.current().ca === "invalid"}>
              <Button label={t("takeover.ca.recheck")} variant="primary" size="sm" loading={c.loading()} onPress={c.refresh} />
            </If>
            <If when={!c.statusError() && c.caReady() && (c.degraded() || !c.enabled())}>
              <Button label={t("takeover.switch.enable")} variant="primary" size="sm" loading={c.busy()} onPress={() => c.requestToggle(true)} />
              <If when={c.degraded()}>
                <Button label={t("takeover.ca.refresh")} size="sm" loading={c.loading()} disabled={c.busy()} onPress={c.refresh} />
              </If>
            </If>
          </View>
        </View>
      }
    />
  );
}

const TAKEOVER_DOCK_ORIGIN: DialogOrigin = {
  dx: -320,
  dy: 220,
  scaleX: 0.52,
  scaleY: 0.24,
};

function glassStatusLabel(health: HarnessState["glass"]["health"]) {
  if (health === "proxied") return t("takeover.glass.status.proxied");
  if (health === "ready") return t("takeover.glass.status.ready");
  if (health === "untracked") return t("takeover.glass.status.untracked");
  return t("takeover.glass.status.disabled");
}

function glassStatusTone(health: HarnessState["glass"]["health"]): "neutral" | "success" | "warning" {
  if (health === "proxied") return "success";
  if (health === "untracked") return "warning";
  return "neutral";
}

function glassBody(glass: HarnessState["glass"]) {
  if (!glass.cursorInstalled) return t("takeover.glass.body.notInstalled");
  if (glass.health === "proxied") return t("takeover.glass.body.proxied");
  if (glass.health === "ready") return t("takeover.glass.body.ready");
  if (glass.health === "untracked") {
    return t("takeover.glass.body.untracked", { pid: String(glass.daemonPid ?? "?") });
  }
  return t("takeover.glass.body.disabled");
}

export function TakeoverDialog(props: {
  origin?: DialogOrigin | null;
  onOpenSettings: () => void;
}) {
  const c = useAppServices().takeoverController;
  const openSettings = () => {
    c.closeDialog();
    props.onOpenSettings();
  };

  return (
    <>
      <Dialog
        open={c.dialog() === "detail"}
        origin={props.origin ?? TAKEOVER_DOCK_ORIGIN}
        size="lg"
        title={t("takeover.dialog.detail.title")}
        cancelLabel={t("common.close")}
        onCancel={c.closeDialog}
      >
        <View class="gap-3">
          <Surface class="flex-row items-center justify-between gap-3 px-3 py-2.5">
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <Text class="text-sm font-medium text-card-foreground">{t("takeover.dialog.detail.status")}</Text>
              <StatusBadge label={c.statusLabel()} tone={c.statusTone()} />
            </View>
            <View class="shrink-0 flex-row items-center gap-2">
              <Switch
                testID="takeover-dialog-switch"
                checked={c.enabled()}
                label={c.takeoverLabel()}
                disabled={c.busy() || c.loading() || (!c.enabled() && !c.caReady())}
                onChange={({ checked }) => c.requestToggle(checked)}
              />
              <IconButton label={t("common.refresh")} icon="refresh" loading={c.loading()} disabled={c.busy()} onPress={c.refresh} />
            </View>
          </Surface>

          <If when={!c.statusError() && c.caReady()}>
            <Surface class="gap-2.5 px-3 py-2.5">
              <If when={c.current().proxyUrl}>
                <View class="flex-row items-center justify-between gap-3">
                  <Text class="shrink-0 text-xs text-muted-foreground">{t("takeover.dialog.detail.proxy")}</Text>
                  <View class="min-w-0 flex-1 flex-row items-center justify-end gap-2">
                    <Text class="min-w-0 truncate select-text font-mono text-xs text-card-foreground">
                      {c.current().proxyUrl ?? ""}
                    </Text>
                    <Button
                      label={c.copiedProxy() ? t("common.copied") : t("common.copy")}
                      size="sm"
                      onPress={() => void c.copyProxyUrl()}
                    />
                  </View>
                </View>
              </If>
              <View class="flex-row items-center justify-between gap-3">
                <Text class="shrink-0 text-xs text-muted-foreground">{t("takeover.dialog.detail.portLabel")}</Text>
                <View class="min-w-0 flex-1 flex-row items-center justify-end gap-2">
                  <Text class="min-w-0 truncate text-xs text-card-foreground">{portSummary(c.current())}</Text>
                  <Button label={t("takeover.dialog.detail.changePort")} variant="ghost" size="sm" onPress={openSettings} />
                </View>
              </View>
              <If when={c.enabled() && !c.degraded()}>
                <Text class="text-xs text-muted-foreground">{t("takeover.ready.body.enabled")}</Text>
              </If>
              <If when={!c.enabled() && !c.degraded()}>
                <Text class="text-xs text-muted-foreground">{t("takeover.ready.body.disabled")}</Text>
              </If>
            </Surface>

            <Surface class="gap-2.5 px-3 py-2.5">
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 flex-row items-center gap-2">
                  <Text class="text-sm font-medium text-card-foreground">{t("takeover.glass.title")}</Text>
                  <StatusBadge
                    label={glassStatusLabel(c.current().glass.health)}
                    tone={glassStatusTone(c.current().glass.health)}
                  />
                </View>
                <Button
                  testID="takeover-glass-launch"
                  label={
                    c.current().glass.daemonRunning
                      ? t("takeover.glass.relaunch")
                      : t("takeover.glass.launch")
                  }
                  variant={c.current().glass.health === "untracked" ? "primary" : "secondary"}
                  size="sm"
                  loading={c.busy()}
                  disabled={!c.enabled() || !c.current().glass.cursorInstalled || c.loading()}
                  onPress={c.launchCursor}
                />
              </View>
              <Text
                class={`text-xs leading-relaxed ${
                  c.current().glass.health === "untracked" ? "text-warning" : "text-muted-foreground"
                }`}
              >
                {glassBody(c.current().glass)}
              </Text>
              <If when={c.current().glass.shortcutSupported}>
                <View class="gap-1.5 border-t border-border/60 pt-2">
                  <View class="flex-row items-center justify-between gap-3">
                    <Text class="min-w-0 flex-1 text-xs font-medium text-card-foreground">
                      {t("takeover.glass.shortcutTitle")}
                    </Text>
                    <Switch
                      testID="takeover-glass-shortcut-switch"
                      checked={c.current().glass.shortcutInstalled}
                      label={
                        c.current().glass.shortcutInstalled
                          ? t("takeover.glass.shortcutUninstall")
                          : t("takeover.glass.shortcutInstall")
                      }
                      disabled={
                        c.busy()
                        || c.loading()
                        || (!c.current().glass.shortcutInstalled && !c.current().glass.cursorInstalled)
                      }
                      onChange={({ checked }) => c.toggleGlassShortcut(checked)}
                    />
                  </View>
                  <Text class="text-xs leading-relaxed text-muted-foreground">
                    {c.current().glass.shortcutInstalled
                      ? t("takeover.glass.shortcutInstalled", { path: c.current().glass.shortcutPath ?? "" })
                      : t("takeover.glass.shortcutUninstalled", { path: c.current().glass.shortcutPath ?? "" })}
                  </Text>
                </View>
              </If>
            </Surface>

            <Surface class="gap-2.5 px-3 py-2.5">
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 flex-row items-center gap-2">
                  <Text class="text-sm font-medium text-card-foreground">{t("takeover.cli.title")}</Text>
                  <StatusBadge
                    label={c.current().grokCli.installed ? t("takeover.cli.installed") : t("takeover.cli.uninstalled")}
                    tone={c.current().grokCli.installed ? "success" : "neutral"}
                  />
                </View>
                <If when={c.current().grokCli.supported}>
                  <Switch
                    testID="takeover-grok-cli-switch"
                    checked={c.current().grokCli.installed}
                    label={c.current().grokCli.installed ? t("takeover.cli.uninstall") : t("takeover.cli.install")}
                    disabled={c.busy() || c.loading()}
                    onChange={({ checked }) => c.toggleGrokCli(checked)}
                  />
                </If>
              </View>
              <Text class="text-xs leading-relaxed text-muted-foreground">
                {c.current().grokCli.supported
                  ? c.current().grokCli.installed
                    ? t("takeover.cli.body.installed", { rcPath: c.current().grokCli.rcPath ?? "~/.zshrc" })
                    : t("takeover.cli.body.uninstalled", { rcPath: c.current().grokCli.rcPath ?? "~/.zshrc" })
                  : t("takeover.cli.body.manual")}
              </Text>
              <If when={c.current().grokCli.directOverride}>
                <Text class="text-xs leading-relaxed text-warning">{t("takeover.cli.directOverride")}</Text>
              </If>
              <If when={Boolean(c.current().grokCli.command)}>
                <View class="flex-row items-center gap-2">
                  <Button
                    testID="takeover-grok-cli-copy"
                    label={
                      c.copiedCliCommand()
                        ? t("common.copied")
                        : c.current().grokCli.installed
                          ? t("takeover.cli.copySource")
                          : t("takeover.cli.copyEnv")
                    }
                    size="sm"
                    onPress={() => void c.copyCliCommand()}
                  />
                </View>
              </If>
            </Surface>
          </If>

          <If when={Boolean(c.statusError())}>
            <Surface class="gap-2 p-3">
              <Text role="header" class="text-sm font-semibold text-card-foreground">{t("takeover.error.status")}</Text>
              <Text class="text-xs text-muted-foreground">{errorText(c.statusError())}</Text>
              <View class="flex-row">
                <Button label={t("common.retry")} variant="primary" size="sm" loading={c.loading()} onPress={c.refresh} />
              </View>
            </Surface>
          </If>

          <If when={!c.statusError() && c.current().ca === "missing"}>
            <Surface class="gap-2 p-3">
              <Text role="header" class="text-sm font-semibold text-card-foreground">{t("takeover.ca.missing.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("takeover.ca.missing.body")}</Text>
              <View class="flex-row">
                <Button label={t("takeover.ca.initialize")} variant="primary" size="sm" loading={c.busy()} onPress={() => void c.initialize()} />
              </View>
            </Surface>
          </If>

          <If when={!c.statusError() && c.current().ca === "untrusted"}>
            <Surface class="gap-2.5 p-3">
              <Text role="header" class="text-sm font-semibold text-card-foreground">{t("takeover.dialog.ca.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("takeover.dialog.ca.body")}</Text>
              <Text class="text-xs text-popover-foreground">{t("takeover.dialog.ca.hint")}</Text>
              <If when={c.current().caInstallCommand}>
                <View class="rounded-(--radius) bg-code p-3">
                  <Text class="select-text font-mono text-xs text-popover-foreground">{c.current().caInstallCommand}</Text>
                </View>
              </If>
              <View class="flex-row items-center gap-2">
                <Button
                  label={t("takeover.dialog.ca.confirm")}
                  variant="primary"
                  size="sm"
                  disabled={!c.current().caInstallCommand}
                  onPress={() => void c.copyCommand()}
                />
                <Button label={t("takeover.ca.refresh")} size="sm" loading={c.loading()} disabled={c.busy()} onPress={c.refresh} />
                <If when={c.copiedCommand()}>
                  <Text class="text-xs text-success">{t("takeover.dialog.ca.copied")}</Text>
                </If>
              </View>
            </Surface>
          </If>

          <If when={!c.statusError() && c.current().ca === "invalid"}>
            <Surface class="gap-2 p-3">
              <Text role="header" class="text-sm font-semibold text-card-foreground">{t("takeover.ca.invalid.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("takeover.ca.invalid.body")}</Text>
              <View class="flex-row">
                <Button label={t("takeover.ca.recheck")} variant="primary" size="sm" loading={c.loading()} onPress={c.refresh} />
              </View>
            </Surface>
          </If>

          <If when={!c.statusError() && c.degraded()}>
            <View class="gap-2 rounded-(--radius) border border-warning/30 bg-warning/10 p-3">
              <Text role="alert" class="text-xs text-warning">{t("takeover.ready.body.degraded")}</Text>
              <View class="flex-row items-center gap-2">
                <Button label={t("takeover.switch.enable")} variant="primary" size="sm" loading={c.busy()} onPress={() => c.requestToggle(true)} />
                <Button label={t("takeover.ca.refresh")} size="sm" loading={c.loading()} disabled={c.busy()} onPress={c.refresh} />
              </View>
            </View>
          </If>

          <If when={c.error()}>
            <Text role="alert" class="text-xs text-warning">{c.error()}</Text>
          </If>
        </View>
      </Dialog>

      <Dialog
        open={c.dialog() === "confirmDisable"}
        title={t("takeover.dialog.disable.title")}
        description={t("takeover.dialog.disable.body")}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("takeover.dialog.disable.confirm")}
        onCancel={c.closeDialog}
        onConfirm={c.confirmDisable}
      />
    </>
  );
}
