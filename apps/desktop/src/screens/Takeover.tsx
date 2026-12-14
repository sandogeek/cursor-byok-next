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
  setAgentsWindowEnabled(enabled: boolean): Promise<HarnessState>;
  runAgentsWindowCommand(): Promise<HarnessState>;
  openAppManagementSettings(): Promise<void>;
  setGrokCliEnabled(enabled: boolean): Promise<HarnessState>;
  setGrokCliSettings(settings: GrokCliSettings): Promise<HarnessState>;
}

export const initialHarnessState: HarnessState = {
  platform: "unknown",
  ca: "missing",
  integration: "disabled",
  settingsApplied: false,
  preferredProxyPort: null,
  dataDir: "",
  agentsWindow: {
    state: "notFound",
    targetPaths: [],
    pendingAction: null,
    manualCommand: null,
    canRunInTerminal: false,
    canOpenAppManagement: false,
  },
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
  copiedAgentsCommand(): boolean;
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
  toggleAgentsWindow(checked: boolean): void;
  updateAgentsWindow(): void;
  runAgentsWindowCommand(): void;
  copyAgentsWindowCommand(): Promise<void>;
  openAppManagementSettings(): Promise<void>;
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
  const copiedAgentsCommand = signal(false);
  const copiedCliCommand = signal(false);

  const current = () => state() ?? initialHarnessState;
  const loading = () => state.loading();
  const statusError = () => state.error();
  // Only our live listener has a URL. Health can degrade while it still needs stopping.
  const enabled = () => Boolean(current().proxyUrl);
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
    copiedAgentsCommand.set(false);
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

  const toggleAgentsWindow = (checked: boolean) => {
    void perform(() => takeover.setAgentsWindowEnabled(checked));
  };

  const updateAgentsWindow = () => {
    void perform(() => takeover.setAgentsWindowEnabled(true));
  };

  const runAgentsWindowCommand = () => {
    void perform(() => takeover.runAgentsWindowCommand());
  };

  const copyAgentsWindowCommand = async () => {
    const command = current().agentsWindow.manualCommand;
    if (!command) return;
    try {
      await copyText(command);
      copiedAgentsCommand.set(true);
      error.set("");
    } catch (cause) {
      error.set(t("takeover.error.copy", { message: errorText(cause) }));
    }
  };

  const openAppManagementSettings = async () => {
    try {
      error.set("");
      await takeover.openAppManagementSettings();
    } catch (cause) {
      error.set(errorText(cause));
    }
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
    copiedAgentsCommand: () => copiedAgentsCommand(),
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
    toggleAgentsWindow,
    updateAgentsWindow,
    runAgentsWindowCommand,
    copyAgentsWindowCommand,
    openAppManagementSettings,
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
        <If when={!c.statusError() && (c.enabled() || c.caReady())}>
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

function degradedMessage(c: TakeoverController) {
  return c.enabled() ? t("takeover.ready.body.degraded") : t("takeover.ready.body.cleanup");
}

function DegradedActions() {
  const c = useAppServices().takeoverController;
  return (
    <>
      <Button
        label={c.enabled() ? t("takeover.switch.disable") : t("takeover.ready.retryCleanup")}
        size="sm"
        loading={c.busy()}
        disabled={c.loading()}
        onPress={() => c.requestToggle(false)}
      />
      <Button label={t("takeover.ca.refresh")} size="sm" loading={c.loading()} disabled={c.busy()} onPress={c.refresh} />
    </>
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
    if (c.degraded()) return degradedMessage(c);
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
            <If when={!c.statusError() && c.caReady() && !c.degraded() && !c.enabled()}>
              <Button label={t("takeover.switch.enable")} variant="primary" size="sm" loading={c.busy()} onPress={() => c.requestToggle(true)} />
            </If>
            <If when={!c.statusError() && c.caReady() && c.degraded()}>
              <DegradedActions />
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

function agentsWindowStatusBadge(current: HarnessState): {
  label: string;
  tone: "neutral" | "success" | "warning";
} {
  const aw = current.agentsWindow;
  if (aw.pendingAction === "apply") {
    return { label: t("takeover.agentsWindow.status.pendingApply"), tone: "warning" };
  }
  if (aw.pendingAction === "restore") {
    return { label: t("takeover.agentsWindow.status.pendingRestore"), tone: "warning" };
  }
  switch (aw.state) {
    case "enabled":
      return { label: t("takeover.agentsWindow.status.enabled"), tone: "success" };
    case "disabled":
      return { label: t("takeover.agentsWindow.status.disabled"), tone: "neutral" };
    case "outdated":
      return { label: t("takeover.agentsWindow.status.outdated"), tone: "warning" };
    case "unreadable":
      return { label: t("takeover.agentsWindow.status.unreadable"), tone: "warning" };
    case "notFound":
      return { label: t("takeover.agentsWindow.status.notFound"), tone: "neutral" };
  }
}

function agentsWindowBody(current: HarnessState, mainEnabled: boolean) {
  switch (current.agentsWindow.state) {
    case "enabled":
      return mainEnabled
        ? t("takeover.agentsWindow.body.enabledActive")
        : t("takeover.agentsWindow.body.enabledIdle");
    case "disabled":
      return t("takeover.agentsWindow.body.disabled");
    case "outdated":
      return t("takeover.agentsWindow.body.outdated");
    case "unreadable":
      return t("takeover.agentsWindow.body.unreadable");
    case "notFound":
      return t("takeover.agentsWindow.body.notFound");
  }
}

function agentsWindowRunLabel(platform: string) {
  if (platform === "windows") return t("takeover.agentsWindow.pending.runWindows");
  if (platform === "linux") return t("takeover.agentsWindow.pending.runLinux");
  return t("takeover.agentsWindow.pending.runMac");
}

function AgentsWindowCard() {
  const c = useAppServices().takeoverController;
  const aw = () => c.current().agentsWindow;
  const badge = () => agentsWindowStatusBadge(c.current());
  const checked = () => aw().state === "enabled" || aw().state === "outdated";
  const canToggle = () =>
    aw().state !== "notFound" &&
    aw().state !== "unreadable" &&
    (checked() || c.caReady());

  return (
    <Surface class="gap-2.5 px-3 py-2.5">
      <View class="flex-row items-center justify-between gap-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <Text class="text-sm font-medium text-card-foreground">{t("takeover.agentsWindow.title")}</Text>
          <StatusBadge label={badge().label} tone={badge().tone} />
        </View>
        <View class="shrink-0 flex-row items-center gap-2">
          <If when={aw().state === "outdated" && c.caReady()}>
            <Button
              testID="takeover-agents-window-update"
              label={t("takeover.agentsWindow.update")}
              size="sm"
              loading={c.busy()}
              disabled={c.loading()}
              onPress={c.updateAgentsWindow}
            />
          </If>
          <If when={aw().state !== "notFound" && aw().state !== "unreadable"}>
            <Switch
              testID="takeover-agents-window-switch"
              checked={checked()}
              label={checked() ? t("takeover.agentsWindow.switch.disable") : t("takeover.agentsWindow.switch.enable")}
              disabled={c.busy() || c.loading() || !canToggle()}
              onChange={({ checked: next }) => c.toggleAgentsWindow(next)}
            />
          </If>
        </View>
      </View>
      <Text class="text-xs leading-relaxed text-muted-foreground">
        {agentsWindowBody(c.current(), c.enabled())}
      </Text>
      <If when={Boolean(aw().pendingAction && aw().manualCommand)}>
        <View class="gap-2 rounded-(--radius) border border-warning/30 bg-warning/10 p-2.5">
          <Text class="text-xs leading-relaxed text-warning">
            {aw().canOpenAppManagement
              ? aw().pendingAction === "restore"
                ? t("takeover.agentsWindow.pending.restoreHintMac")
                : t("takeover.agentsWindow.pending.applyHintMac")
              : aw().pendingAction === "restore"
                ? t("takeover.agentsWindow.pending.restoreHint")
                : t("takeover.agentsWindow.pending.applyHint")}
          </Text>
          <View class="rounded-(--radius) bg-code p-2.5">
            <Text class="select-text font-mono text-xs text-popover-foreground">
              {aw().manualCommand ?? ""}
            </Text>
          </View>
          <View class="flex-row flex-wrap items-center gap-2">
            <If when={aw().canOpenAppManagement}>
              <Button
                testID="takeover-agents-window-permissions"
                label={t("takeover.agentsWindow.pending.openPermissions")}
                variant="primary"
                size="sm"
                onPress={() => void c.openAppManagementSettings()}
              />
            </If>
            <If when={aw().canRunInTerminal}>
              <Button
                testID="takeover-agents-window-run"
                label={agentsWindowRunLabel(c.current().platform)}
                variant={aw().canOpenAppManagement ? "secondary" : "primary"}
                size="sm"
                loading={c.busy()}
                disabled={c.loading()}
                onPress={c.runAgentsWindowCommand}
              />
            </If>
            <Button
              testID="takeover-agents-window-retry"
              label={
                aw().pendingAction === "restore"
                  ? t("takeover.agentsWindow.pending.retryRestore")
                  : t("takeover.agentsWindow.pending.retryApply")
              }
              size="sm"
              loading={c.busy()}
              disabled={c.loading()}
              onPress={() => c.toggleAgentsWindow(aw().pendingAction !== "restore")}
            />
            <Button
              testID="takeover-agents-window-copy"
              label={c.copiedAgentsCommand() ? t("common.copied") : t("takeover.agentsWindow.pending.copyCommand")}
              variant="ghost"
              size="sm"
              onPress={() => void c.copyAgentsWindowCommand()}
            />
            <Button
              testID="takeover-agents-window-refresh"
              label={t("takeover.ca.refresh")}
              variant="ghost"
              size="sm"
              loading={c.loading()}
              disabled={c.busy()}
              onPress={c.refresh}
            />
          </View>
        </View>
      </If>
    </Surface>
  );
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
  const showAgentsWindow = () =>
    !c.statusError() &&
    (c.caReady() ||
      c.current().agentsWindow.state === "enabled" ||
      c.current().agentsWindow.state === "outdated" ||
      Boolean(c.current().agentsWindow.pendingAction));

  return (
    <>
      <Dialog
        open={c.dialog() === "detail"}
        origin={props.origin ?? TAKEOVER_DOCK_ORIGIN}
        size="lg"
        scroll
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
          </If>

          <If when={showAgentsWindow()}>
            <AgentsWindowCard />
          </If>

          <If when={!c.statusError() && c.caReady()}>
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
              <Text role="alert" class="text-xs text-warning">{degradedMessage(c)}</Text>
              <View class="flex-row items-center gap-2">
                <DegradedActions />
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
