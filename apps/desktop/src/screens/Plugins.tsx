import { createMotion, resource, Scroll, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type {
  LocalizedText,
  PluginActionDecl,
  PluginCommandResult,
  PluginFormResult,
  PluginInfo,
  PluginPackagePreview,
  PluginSnapshot,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Menu, MenuItem } from "../ui/Menu";
import type { JsonValue } from "../ui/pluginViewProtocol";
import { PluginViewTree } from "../ui/PluginViewTree";
import { Switch } from "../ui/Switch";
import { localized } from "../ui/localized";
import { colorMotion, motion } from "../ui/motion";
import { StatusBadge, Surface } from "../ui/Surface";
import {
  buildManifestCatalogTree,
  buildManifestFormTree,
  formFieldStorageKey,
  parseManifestEvent,
} from "./pluginManifestView";
import { PluginView, type PluginViewSessionClient } from "./PluginView";

export interface PluginCatalog {
  snapshot(): Promise<PluginSnapshot>;
  submitForm(
    pluginId: string,
    resourceType: string,
    methodId: string,
    values: Array<{ id: string; value: string }>,
  ): Promise<PluginFormResult>;
  deleteResource(pluginId: string, resourceType: string, resourceId: string): Promise<PluginSnapshot>;
  refreshCatalog(pluginId: string, providerId: string): Promise<PluginSnapshot>;
  updateBundledPlugin?(pluginId: string): Promise<PluginSnapshot>;
  invokeCommand?(pluginId: string, methodId: string, paramsJson?: string): Promise<PluginCommandResult>;
  previewPackage?(archivePath: string): Promise<PluginPackagePreview>;
  installPackage?(archivePath: string, restoreRetained: boolean, expectedSha256?: string): Promise<PluginSnapshot>;
  uninstallPlugin?(pluginId: string, removeData: boolean): Promise<PluginSnapshot>;
  openView?(pluginId: string, viewId: string, appearance: string, locale: string): Promise<string>;
  pollView?(sessionId: string): Promise<string[]>;
  dispatchViewEvent?(
    sessionId: string,
    rev: number,
    nodeId: string,
    handlerId: string,
    dataJson?: string | null,
  ): Promise<void> | void;
  requestViewResync?(sessionId: string): Promise<void> | void;
  setViewEnv?(sessionId: string, appearance: string, locale: string): Promise<void> | void;
  closeView?(sessionId: string): Promise<void> | void;
}

const emptySnapshot: PluginSnapshot = {
  runtimeReady: false,
  runtimeError: undefined,
  plugins: [],
};

interface NoticeState {
  level: string;
  message: LocalizedText;
}

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function mapCommandError(message: string): string {
  const lower = message.toLowerCase();
  if (lower.includes("unknown_method")) return t("plugins.command.error.unknownMethod");
  if (lower.includes("invalid_params")) return t("plugins.command.error.invalidParams");
  if (lower.includes("denied")) return t("plugins.command.error.denied");
  if (lower.includes("busy")) return t("plugins.command.error.busy");
  if (lower.includes("timeout")) return t("plugins.command.error.timeout");
  if (lower.includes("closed") || lower.includes("not found")) return t("plugins.command.error.closed");
  return t("plugins.command.error.failed");
}

function NoticeBanner(props: { notice?: NoticeState }) {
  const tone = () => props.notice?.level;
  const textClass = () =>
    tone() === "success"
      ? "text-success"
      : tone() === "warning" || tone() === "error"
        ? "text-warning"
        : "text-foreground";
  const boxClass = () =>
    tone() === "success"
      ? "border-success/30 bg-success/10"
      : tone() === "warning" || tone() === "error"
        ? "border-warning/30 bg-warning/10"
        : "border-border bg-muted";
  return (
    <If when={props.notice}>
      <View class={`rounded-(--radius) border px-3 py-2 ${boxClass()}`}>
        <Text role={tone() === "error" || tone() === "warning" ? "alert" : undefined} class={`text-sm ${textClass()}`}>{props.notice ? localized(props.notice.message) : ""}</Text>
      </View>
    </If>
  );
}

function PluginCard(props: {
  plugin: () => PluginInfo;
  catalog: PluginCatalog;
  busy: () => boolean;
  notice: () => NoticeState | undefined;
  formValues: () => Record<string, string>;
  onFormChange: (fieldId: string, value: string) => void;
  onNotice: (notice: NoticeState) => void;
  onSnapshot: (snapshot: PluginSnapshot) => void;
  onBusy: (busy: boolean) => void;
  onError: (message: string) => void;
  onOpenView: (viewId: string, title: string) => void;
  onUninstall: () => void;
  onRemoveResource: (resourceType: string, resourceId: string) => void;
}) {
  const plugin = props.plugin;
  const running = signal<string | null>(null);
  const activeManifestAction = signal<string | null>(null);
  const providers = () => plugin().providers ?? [];
  const resources = () => plugin().resources ?? [];
  const configured = () => providers().some((item) => item.configured);
  const storageError = () => resources().find((item) => item.storageError)?.storageError;
  const cardButtons = () => (plugin().actions ?? []).filter((action) => action.placement === "action" && action.visible);
  const cardMenuItems = () => (plugin().actions ?? []).filter((action) => action.placement === "menu");

  const runAction = async (action: PluginActionDecl) => {
    if (action.targetType === "view") {
      props.onOpenView(action.targetId, localized(action.displayName) || plugin().name);
      return;
    }
    if (props.busy() || running() !== null) return;
    if (!props.catalog.invokeCommand) {
      props.onNotice({ level: "error", message: t("plugins.command.error.unavailable") });
      return;
    }
    running.set(action.id);
    try {
      const result = await props.catalog.invokeCommand(plugin().id, action.targetId);
      props.onNotice(
        result.notice
          ? { level: result.notice.level, message: result.notice.message }
          : { level: "success", message: t("plugins.command.succeeded") },
      );
      try {
        props.onSnapshot(await props.catalog.snapshot());
      } catch (cause) {
        props.onError(errorText(cause));
      }
    } catch (cause) {
      props.onNotice({ level: "error", message: mapCommandError(errorText(cause)) });
    } finally {
      running.set(null);
    }
  };

  const submitResource = (
    resourceType: string,
    methodId: string,
    fields: Array<{ id: string; required: boolean; label: LocalizedText }>,
  ) => {
    if (props.busy()) return;
    const values = fields.map((field) => ({
      id: field.id,
      value: (props.formValues()[formFieldStorageKey(plugin().id, resourceType, field.id)] ?? "").trim(),
    }));
    const missing = fields.find(
      (field) => field.required && !values.find((value) => value.id === field.id)?.value,
    );
    if (missing) {
      props.onError(t("plugins.form.required", { field: localized(missing.label) }));
      return;
    }
    activeManifestAction.set(`submit:${resourceType}:${methodId}`);
    props.onBusy(true);
    props.onError("");
    void (async () => {
      try {
        await props.catalog.submitForm(plugin().id, resourceType, methodId, values);
        props.onSnapshot(await props.catalog.snapshot());
      } catch (cause) {
        props.onError(errorText(cause));
      } finally {
        activeManifestAction.set(null);
        props.onBusy(false);
      }
    })();
  };

  const handleManifestEvent = (
    _nodeId: string,
    handlerId: string,
    data?: Record<string, JsonValue>,
  ) => {
    // Manifest handlers are action tokens produced by `pluginManifestView.ts`, not
    // SDK handler IDs from the plugin VM.
    const parsed = parseManifestEvent(handlerId, data);
    if (!parsed) return;
    switch (parsed.kind) {
      case "change":
        props.onFormChange(parsed.fieldKey, parsed.value);
        break;
      case "submit": {
        const resourceDef = resources().find((item) => item.resourceType === parsed.resourceType);
        const methodDef = resourceDef?.add.find((item) => item.id === parsed.methodId);
        if (methodDef) submitResource(parsed.resourceType, parsed.methodId, methodDef.fields);
        break;
      }
      case "refresh":
        if (props.busy()) return;
        activeManifestAction.set(`refresh:${parsed.providerId}`);
        props.onBusy(true);
        props.onError("");
        void (async () => {
          try {
            props.onSnapshot(await props.catalog.refreshCatalog(plugin().id, parsed.providerId));
          } catch (cause) {
            props.onError(errorText(cause));
          } finally {
            activeManifestAction.set(null);
            props.onBusy(false);
          }
        })();
        break;
      case "remove":
        if (props.busy()) return;
        props.onRemoveResource(parsed.resourceType, parsed.resourceId);
        break;
      case "retry":
        if (props.busy()) return;
        activeManifestAction.set("retry");
        props.onBusy(true);
        props.onError("");
        void (async () => {
          try {
            props.onSnapshot(await props.catalog.snapshot());
          } catch (cause) {
            props.onError(errorText(cause));
          } finally {
            activeManifestAction.set(null);
            props.onBusy(false);
          }
        })();
        break;
    }
  };

  return (
    <View class="gap-4">
      <Surface class="gap-3 p-4">
        <View class="flex-row items-center justify-between gap-3">
          <View class="gap-1">
            <View class="flex-row items-center gap-2">
              <Text role="header" class="text-base font-semibold text-foreground">{plugin().name}</Text>
              <Text class="text-xs text-muted-foreground">{plugin().version}</Text>
            </View>
            <If when={plugin().author}>
              <Text class="text-xs text-muted-foreground">{plugin().author}</Text>
            </If>
            <If when={localized(providers()[0]?.description)}>
              <Text class="text-sm text-muted-foreground">{localized(providers()[0]?.description)}</Text>
            </If>
          </View>
          <View class="flex-row items-center gap-2">
            <If when={plugin().unverified || plugin().origin === "user_installed"}>
              <StatusBadge label={t("plugins.status.unverified")} tone="warning" />
            </If>
            <StatusBadge
              label={storageError() ? t("plugins.status.degraded") : configured() ? t("plugins.status.configured") : t("plugins.status.unconfigured")}
              tone={!storageError() && configured() ? "success" : plugin().runtimeReady ? "neutral" : "warning"}
            />
            <If when={props.catalog.uninstallPlugin}>
              <Button label={t("plugins.uninstall.button")} size="sm" disabled={props.busy()} onPress={props.onUninstall} />
            </If>
          </View>
        </View>
        <If when={plugin().bundledUpdateVersion && props.catalog.updateBundledPlugin}>
          <View class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border px-3 py-2">
            <Text class="text-xs text-muted-foreground">
              {t("plugins.update.available", { version: plugin().bundledUpdateVersion ?? "" })}
            </Text>
            <Button
              label={t("plugins.action.updateBundled")}
              size="sm"
              loading={props.busy()}
              disabled={props.busy()}
              onPress={() => {
                if (!props.catalog.updateBundledPlugin) return;
                props.onBusy(true);
                void (async () => {
                  try {
                    props.onSnapshot(await props.catalog.updateBundledPlugin!(plugin().id));
                  } catch (cause) {
                    props.onError(errorText(cause));
                  } finally {
                    props.onBusy(false);
                  }
                })();
              }}
            />
          </View>
        </If>
        <If when={!plugin().runtimeReady && plugin().runtimeError}>
          <Text role="alert" class="text-sm text-warning">{plugin().runtimeError}</Text>
        </If>
        <PluginViewTree
          tree={() => buildManifestFormTree(plugin(), props.formValues(), props.busy(), activeManifestAction())}
          loadingTimeoutMs={null}
          onEvent={handleManifestEvent}
        />
        <View class="flex-row flex-wrap items-center gap-2">
          <Each of={cardButtons()} key={(action) => action.id}>
            {(action) => (
              <Button
                label={localized(action().displayName)}
                size="sm"
                loading={running() === action().id}
                disabled={props.busy() || running() !== null || !action().enabled}
                onPress={() => { void runAction(action()); }}
              />
            )}
          </Each>
          <If when={cardMenuItems().length > 0}>
            <Menu
              offset={4}
              trigger={
                <View
                  accessibilityLabel={t("plugins.action.more")}
                  class={`min-h-8 items-center justify-center rounded-(--radius) border border-border bg-secondary px-2.5 ${colorMotion} hover:bg-muted active:bg-muted`}
                >
                  <Text class="text-sm text-secondary-foreground">{t("plugins.action.more")}</Text>
                </View>
              }
            >
              <Each of={cardMenuItems()} key={(item) => item.id}>
                {(item) => (
                  <MenuItem
                    disabled={props.busy() || running() !== null || !item().enabled}
                    onSelect={() => { void runAction(item()); }}
                  >
                    <Text class="text-sm text-popover-foreground">{localized(item().displayName)}</Text>
                  </MenuItem>
                )}
              </Each>
            </Menu>
          </If>
        </View>
        <NoticeBanner notice={props.notice()} />
        <Each of={providers().filter((item) => item.catalogError)} key={(item) => item.id}>
          {(provider) => (
            <Text role="alert" class="text-sm text-warning">{provider().catalogError}</Text>
          )}
        </Each>
      </Surface>

      <PluginViewTree
        tree={() => buildManifestCatalogTree(plugin(), props.busy(), activeManifestAction())}
        loadingTimeoutMs={null}
        onEvent={handleManifestEvent}
      />
    </View>
  );
}

export function Plugins(props: { catalog: PluginCatalog }) {
  const state = resource(() => props.catalog.snapshot(), { initialValue: emptySnapshot });
  const busy = signal(false);
  const error = signal("");
  const formValues = signal<Record<string, string>>({});
  const removing = signal<{ pluginId: string; resourceType: string; resourceId: string } | null>(null);
  const archivePath = signal("");
  const pendingInstall = signal<{
    path: string;
    preview: PluginPackagePreview;
    currentVersion?: string;
  } | null>(null);
  const restoreRetained = signal(true);
  const uninstalling = signal<PluginInfo | null>(null);
  const removeDataOnUninstall = signal(false);
  const activeView = signal<{ pluginId: string; viewId: string; title: string } | null>(null);
  const notices = signal<Record<string, NoticeState>>({});
  const reveal = createMotion({
    enter: { keyframes: [{ opacity: 0, translateY: motion.distance }, { opacity: 1, translateY: 0 }], duration: motion.base, easing: "easeOut" },
  });
  const current = () => state() ?? emptySnapshot;
  const hasPlugins = () => current().plugins.length > 0;

  const setNotice = (pluginId: string, notice: NoticeState) => {
    notices.update((prev) => ({ ...prev, [pluginId]: notice }));
  };

  const perform = async (operation: () => Promise<PluginSnapshot>) => {
    if (busy()) return;
    busy.set(true);
    error.set("");
    try {
      state.mutate(await operation());
    } catch (cause) {
      error.set(errorText(cause));
      state.refetch();
    } finally {
      busy.set(false);
    }
  };

  const previewLocalPackage = async () => {
    const path = archivePath().trim();
    if (!path || !props.catalog.previewPackage || busy()) return;
    busy.set(true);
    error.set("");
    try {
      const inspected = await props.catalog.previewPackage(path);
      const existing = current().plugins.find((item) => item.id === inspected.id);
      restoreRetained.set(Boolean(inspected.hasRetainedData));
      pendingInstall.set({
        path,
        preview: inspected,
        currentVersion: existing?.version,
      });
    } catch (cause) {
      error.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const viewClient: PluginViewSessionClient | undefined =
    props.catalog.openView &&
    props.catalog.pollView &&
    props.catalog.dispatchViewEvent &&
    props.catalog.setViewEnv &&
    props.catalog.closeView
      ? {
          openView: (pluginId, viewId, appearance, loc) =>
            props.catalog.openView!(pluginId, viewId, appearance, loc),
          pollView: (sid) => props.catalog.pollView!(sid),
          dispatchViewEvent: (sid, rev, nodeId, handlerId, dataJson) =>
            props.catalog.dispatchViewEvent!(sid, rev, nodeId, handlerId, dataJson),
          requestViewResync: props.catalog.requestViewResync
            ? (sid) => props.catalog.requestViewResync!(sid)
            : undefined,
          setViewEnv: (sid, appearance, loc) =>
            props.catalog.setViewEnv!(sid, appearance, loc),
          closeView: (sid) => props.catalog.closeView!(sid),
        }
      : undefined;

  return (
    <View class="min-h-0 flex-1 gap-4">
      <If when={activeView()}>
        <PluginView
          pluginId={activeView()?.pluginId ?? ""}
          viewId={activeView()?.viewId ?? ""}
          title={activeView()?.title ?? ""}
          client={viewClient}
          onBack={() => activeView.set(null)}
        />
      </If>
      <If when={!activeView()}>
      <View class="min-h-0 flex-1 gap-4">
      <If when={state.error()}>
        <Surface class="gap-2 p-4">
          <Text role="header" class="text-base font-semibold text-foreground">{t("plugins.error.status")}</Text>
          <Text class="text-sm text-muted-foreground">{errorText(state.error())}</Text>
          <Button label={t("common.retry")} variant="primary" loading={state.loading()} onPress={() => state.refetch()} />
        </Surface>
      </If>
      <If when={state.loading() && !hasPlugins()}>
        <Surface class="items-center gap-2 p-8">
          <Text role="header" class="text-base font-semibold text-foreground">{t("plugins.loading")}</Text>
        </Surface>
      </If>
      <If when={!state.loading() && !state.error() && !hasPlugins()}>
        <Surface class="items-center gap-2 p-8">
          <Text role="header" class="text-base font-semibold text-foreground">{t("plugins.runtime.failed")}</Text>
          <Text class="max-w-md text-center text-sm text-muted-foreground">{current().runtimeError ?? t("plugins.runtime.retry")}</Text>
          <Button label={t("plugins.runtime.refresh")} loading={state.loading()} disabled={busy()} onPress={() => state.refetch()} />
        </Surface>
      </If>
      <If when={!state.error() && hasPlugins()}>
        <Scroll class="min-h-0 flex-1" contentClass="gap-4 pb-4">
          <View class="gap-4" style={reveal.style}>
          <Each of={current().plugins} key={(plugin) => plugin.id}>
            {(plugin) => (
              <PluginCard
                plugin={plugin}
                catalog={props.catalog}
                busy={busy}
                notice={() => notices()[plugin().id]}
                formValues={formValues}
                onFormChange={(fieldId, value) => formValues.update((currentValues) => ({ ...currentValues, [fieldId]: value }))}
                onNotice={(notice) => setNotice(plugin().id, notice)}
                onSnapshot={(snapshot) => state.mutate(snapshot)}
                onBusy={(value) => busy.set(value)}
                onError={(message) => error.set(message)}
                onOpenView={(viewId, title) => activeView.set({ pluginId: plugin().id, viewId, title })}
                onUninstall={() => {
                  removeDataOnUninstall.set(false);
                  uninstalling.set(plugin());
                }}
                onRemoveResource={(resourceType, resourceId) => removing.set({ pluginId: plugin().id, resourceType, resourceId })}
              />
            )}
          </Each>
          <If when={error()}>
            <Text role="alert" class="text-sm text-warning">{error()}</Text>
          </If>
          <If when={props.catalog.previewPackage && props.catalog.installPackage}>
            <Surface class="gap-3 p-4">
              <Text role="header" class="text-sm font-semibold text-foreground">{t("plugins.install.title")}</Text>
              <View class="flex-row items-end gap-2">
                <View class="min-w-0 flex-1">
                  <Field
                    label={t("plugins.install.title")}
                    testID="plugins-install-path"
                    value={archivePath()}
                    placeholder={t("plugins.install.placeholder")}
                    onChange={(value) => archivePath.set(value)}
                  />
                </View>
                <Button
                  label={t("plugins.install.button")}
                  loading={busy()}
                  disabled={busy() || !archivePath().trim()}
                  onPress={() => { void previewLocalPackage(); }}
                />
              </View>
            </Surface>
          </If>
          </View>
        </Scroll>
      </If>
      </View>
      </If>

      <Dialog
        open={removing() !== null}
        title={t("plugins.dialog.remove.title")}
        description={t("plugins.dialog.remove.body")}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("common.remove")}
        onCancel={() => removing.set(null)}
        onConfirm={() => {
          const target = removing();
          removing.set(null);
          if (!target) return;
          void perform(() => props.catalog.deleteResource(target.pluginId, target.resourceType, target.resourceId));
        }}
      />

      <Dialog
        open={pendingInstall() !== null}
        title={
          pendingInstall()?.preview.isUpdate
            ? t("plugins.install.updateTitle", { version: pendingInstall()?.preview.version ?? "" })
            : t("plugins.install.previewTitle")
        }
        description={
          pendingInstall()
            ? `${pendingInstall()!.preview.name} (${pendingInstall()!.preview.id})`
            : undefined
        }
        confirmLabel={
          pendingInstall()?.preview.isUpdate
            ? t("plugins.install.updateConfirm")
            : t("plugins.install.confirm")
        }
        onCancel={() => pendingInstall.set(null)}
        onConfirm={() => {
          const item = pendingInstall();
          const restore = restoreRetained();
          pendingInstall.set(null);
          if (!item || !props.catalog.installPackage) return;
          void perform(async () => {
            const snap = await props.catalog.installPackage!(item.path, restore, item.preview.archiveSha256);
            archivePath.set("");
            return snap;
          });
        }}
      >
        <View class="gap-2">
          <View class="rounded-(--radius) border border-warning/30 bg-warning/10 px-3 py-2">
            <Text class="text-xs text-warning">{t("plugins.install.unverified")}</Text>
          </View>
          <Text class="text-xs text-muted-foreground">
            {pendingInstall()?.preview.isUpdate && pendingInstall()?.currentVersion
              ? t("plugins.install.versionUpdate", {
                  from: pendingInstall()!.currentVersion!,
                  to: pendingInstall()!.preview.version,
                })
              : t("plugins.install.versionLine", { version: pendingInstall()?.preview.version ?? "" })}
          </Text>
          <View class="gap-1 rounded-(--radius) border border-border p-3">
            <Text class="text-xs font-semibold text-foreground">{t("plugins.install.permissions")}</Text>
            <Text class="text-xs text-muted-foreground">
              {pendingInstall()?.preview.fingerprint.network.length
                ? t("plugins.install.network", { hosts: pendingInstall()!.preview.fingerprint.network.join(", ") })
                : t("plugins.install.networkNone")}
            </Text>
            <Text class="text-xs text-muted-foreground">
              {pendingInstall()?.preview.fingerprint.methods.length
                ? t("plugins.install.methods", { methods: pendingInstall()!.preview.fingerprint.methods.join(", ") })
                : t("plugins.install.methodsNone")}
            </Text>
            <If when={pendingInstall()?.preview.fingerprint.resourceOrigin}>
              <Text class="text-xs text-muted-foreground">{t("plugins.install.resourceOrigin")}</Text>
            </If>
          </View>
          <If when={pendingInstall()?.preview.diff}>
            <View class="gap-1 rounded-(--radius) border border-border p-3">
              <Text class="text-xs font-semibold text-foreground">
                {pendingInstall()?.preview.diff?.kind === "expanded"
                  ? t("plugins.install.diffExpanded")
                  : pendingInstall()?.preview.diff?.kind === "narrowed"
                    ? t("plugins.install.diffNarrowed")
                    : t("plugins.install.diffUnchanged")}
              </Text>
              <If when={(pendingInstall()?.preview.diff?.addedNetwork.length ?? 0) > 0}>
                <Text class="text-xs text-warning">
                  {t("plugins.install.addedNetwork", {
                    items: pendingInstall()!.preview.diff!.addedNetwork.join(", "),
                  })}
                </Text>
              </If>
              <If when={(pendingInstall()?.preview.diff?.addedMethods.length ?? 0) > 0}>
                <Text class="text-xs text-warning">
                  {t("plugins.install.addedMethods", {
                    items: pendingInstall()!.preview.diff!.addedMethods.join(", "),
                  })}
                </Text>
              </If>
              <If when={(pendingInstall()?.preview.diff?.removedNetwork.length ?? 0) > 0}>
                <Text class="text-xs text-muted-foreground">
                  {t("plugins.install.removedNetwork", {
                    items: pendingInstall()!.preview.diff!.removedNetwork.join(", "),
                  })}
                </Text>
              </If>
              <If when={(pendingInstall()?.preview.diff?.removedMethods.length ?? 0) > 0}>
                <Text class="text-xs text-muted-foreground">
                  {t("plugins.install.removedMethods", {
                    items: pendingInstall()!.preview.diff!.removedMethods.join(", "),
                  })}
                </Text>
              </If>
              <If when={pendingInstall()?.preview.diff?.resourceOriginChanged !== undefined}>
                <Text class="text-xs text-warning">{t("plugins.install.originChanged")}</Text>
              </If>
            </View>
          </If>
          <If when={!pendingInstall()?.preview.isUpdate && pendingInstall()?.preview.hasRetainedData}>
            <View class="flex-row items-center justify-between gap-2 pt-1">
              <Text class="min-w-0 flex-1 text-xs text-foreground">{t("plugins.install.restoreRetained")}</Text>
              <Switch
                checked={restoreRetained()}
                testID="plugins-restore-retained"
                label={t("plugins.install.restoreRetained")}
                onChange={({ checked }) => restoreRetained.set(checked)}
              />
            </View>
          </If>
        </View>
      </Dialog>

      <Dialog
        open={uninstalling() !== null}
        title={t("plugins.uninstall.title", { name: uninstalling()?.name ?? "" })}
        description={t("plugins.uninstall.body")}
        confirmLabel={t("plugins.uninstall.confirm")}
        onCancel={() => uninstalling.set(null)}
        onConfirm={() => {
          const target = uninstalling();
          const removeData = removeDataOnUninstall();
          uninstalling.set(null);
          if (!target || !props.catalog.uninstallPlugin) return;
          void perform(() => props.catalog.uninstallPlugin!(target.id, removeData));
        }}
      >
        <View class="gap-3">
          <If when={(uninstalling()?.activeTasks ?? 0) > 0}>
            <View class="rounded-(--radius) border border-warning/30 bg-warning/10 px-3 py-2">
              <Text role="alert" class="text-xs text-warning">
                {t("plugins.uninstall.activeTasks", { count: uninstalling()?.activeTasks ?? 0 })}
              </Text>
            </View>
          </If>
          <View class="flex-row items-center justify-between gap-2">
            <Text class="min-w-0 flex-1 text-xs text-foreground">{t("plugins.uninstall.removeData")}</Text>
            <Switch
              checked={removeDataOnUninstall()}
              testID="plugins-remove-data"
              label={t("plugins.uninstall.removeData")}
              onChange={({ checked }) => removeDataOnUninstall.set(checked)}
            />
          </View>
        </View>
      </Dialog>
    </View>
  );
}
