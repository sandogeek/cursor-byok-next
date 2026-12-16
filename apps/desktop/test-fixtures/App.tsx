import { host, mount, setColorScheme } from "nsh";
import type { WindowRef } from "nsh/desktop";
import { Harness } from "cursor-byok-next/native";
import type {
  AskQuestionSettings,
  BackupExportRequest,
  BackupExportResult,
  BackupImportRequest,
  BackupImportResult,
  BackupInspectResult,
  CallDetail,
  CallsSnapshot,
  DesktopState,
  DetectModelsView,
  DetectionView,
  FetchedModelView,
  HarnessState,
  ImageGenPatch,
  ImageGenState,
  ModelsState,
  Overview,
  ProtocolKind,
  ProviderCreateResult,
  ProvidersSnapshot,
  SubagentMode,
  WebToolsPatch,
  WebToolsState,
} from "cursor-byok-next/native";
import { Cursor } from "../src/screens/Cursor";
import { restoreLocale } from "../src/screens/Language";
import { restoreUpdatePreferences, startUpdateScheduler } from "../src/screens/updates";
import { restoreAppearance } from "../src/ui/appearance";
import { restoreInterfaceFont } from "../src/ui/fonts";
import { installScrollbarTheme } from "../src/ui/ScrollArea";
import trayIcon from "./tray.svg";

if (host.params.colorScheme === "light" || host.params.colorScheme === "dark") {
  setColorScheme(host.params.colorScheme);
}

let captureState = Boolean(host.params.captureInitial);
const captureMode = host.params.capture;
const nativePrototype = Harness.prototype as unknown as Record<string, unknown>;
const nativeCaptureReady =
  typeof nativePrototype.captureEnabled === "function" &&
  typeof nativePrototype.setCaptureEnabled === "function" &&
  typeof nativePrototype.clearCaptures === "function" &&
  typeof nativePrototype.debuggerUrl === "function";

const baseTakeover = {
  status: () => host.call<HarnessState>("cursor.status"),
  initializeCa: () => host.call<HarnessState>("cursor.initializeCa"),
  setEnabled: (enabled: boolean) => host.call<HarnessState>("cursor.setEnabled", { enabled }),
  setPreferredPort: (port: number | null) => host.call<HarnessState>("cursor.setPreferredPort", { port }),
  setAgentsWindowEnabled: (enabled: boolean) =>
    host.call<HarnessState>("cursor.setAgentsWindowEnabled", { enabled }),
  runAgentsWindowCommand: () => host.call<HarnessState>("cursor.runAgentsWindowCommand"),
  openAppManagementSettings: () => host.call<void>("cursor.openAppManagementSettings"),
  setGrokCliEnabled: (enabled: boolean) => host.call<HarnessState>("cursor.setGrokCliEnabled", { enabled }),
  setGrokCliSettings: (settings: HarnessState["grokCli"]["settings"]) =>
    host.call<HarnessState>("cursor.setGrokCliSettings", { settings }),
};

const takeover =
  captureMode === "instance" || (captureMode === "native" && nativeCaptureReady)
    ? {
        ...baseTakeover,
        captureEnabled: () => captureState,
        setCaptureEnabled: async (enabled: boolean) => {
          captureState = await host.call<boolean>("cursor.setCaptureEnabled", { enabled });
        },
        clearCaptures: () => host.call<void>("cursor.clearCaptures"),
        debuggerUrl: () => (host.params.debuggerUrl as string | null | undefined) ?? null,
      }
    : captureMode === "missingClearCaptures"
      ? {
          ...baseTakeover,
          captureEnabled: () => captureState,
          setCaptureEnabled: async (enabled: boolean) => {
            captureState = await host.call<boolean>("cursor.setCaptureEnabled", { enabled });
          },
          debuggerUrl: () => null,
        }
      : baseTakeover;

const calls = {
  snapshot: () => host.call<CallsSnapshot>("calls.snapshot"),
  overview: (
    startMs: number | null,
    endMs: number | null,
    modelHashes: string[],
    bucketMs: number | null,
  ) => host.call<Overview>("calls.overview", { startMs, endMs, modelHashes, bucketMs }),
  detail: (callId: string) => host.call<CallDetail | null>("calls.detail", { callId }),
  setDetailed: (enabled: boolean) => host.call<CallsSnapshot>("calls.setDetailed", { enabled }),
  clearDetails: () => host.call<CallsSnapshot>("calls.clearDetails"),
  clearAll: () => host.call<CallsSnapshot>("calls.clearAll"),
};

function toUint8Array(value: unknown): Uint8Array {
  if (value instanceof Uint8Array) return value;
  if (Array.isArray(value)) return Uint8Array.from(value);
  if (value && typeof value === "object") {
    return Uint8Array.from(Object.values(value as Record<string, number>));
  }
  return new Uint8Array();
}

const desktop = {
  snapshot: () => host.call<DesktopState>("desktop.snapshot"),
  restore: () => host.call<void>("desktop.restore"),
  setDockIconVisible: (visible: boolean) => host.call<DesktopState>("desktop.setDockIconVisible", { visible }),
  setSilentStart: (enabled: boolean) => host.call<DesktopState>("desktop.setSilentStart", { enabled }),
  setInterfaceFont: (font: DesktopState["interfaceFont"]) => host.call<DesktopState>("desktop.setInterfaceFont", { font }),
  readCachedFont: async () => {
    const raw = await host.call<unknown>("desktop.readCachedFont");
    return raw == null ? null : toUint8Array(raw);
  },
  installEnhancedFont: async () => toUint8Array(await host.call<unknown>("desktop.installEnhancedFont")),
  clearEnhancedFontCache: () => host.call<DesktopState>("desktop.clearEnhancedFontCache"),
  setWindowPresence: (presence: "open" | "closed") => host.call<void>("desktop.setWindowPresence", { presence }),
  setAppearance: (appearance: string) => host.call<void>("desktop.setAppearance", { appearance }),
  pickDirectory: () => host.call<string | null>("desktop.pickDirectory"),
};

const models = {
  snapshot: () => host.call<ModelsState>("models.snapshot"),
  setDefaultContext: (preset: string) => host.call<ModelsState>("models.setDefaultContext", { preset }),
  setAutoReviewModel: (modelId: string | null) =>
    host.call<ModelsState>("models.setAutoReviewModel", { modelId }),
  setAutoReviewReasoningEffort: (effort: string | null) =>
    host.call<ModelsState>("models.setAutoReviewReasoningEffort", { effort }),
  setCommitMessageModel: (modelId: string | null) =>
    host.call<ModelsState>("models.setCommitMessageModel", { modelId }),
  setCommitMessageReasoningEffort: (effort: string | null) =>
    host.call<ModelsState>("models.setCommitMessageReasoningEffort", { effort }),
  setAskQuestion: (config: AskQuestionSettings) =>
    host.call<ModelsState>("models.setAskQuestion", { config }),
  setSubagentMode: (mode: SubagentMode) =>
    host.call<ModelsState>("models.setSubagentMode", { mode }),
  setHideOfficialModels: (hide: boolean) =>
    host.call<ModelsState>("models.setHideOfficialModels", { hide }),
};
const providers = {
  snapshot: () => host.call<ProvidersSnapshot>("providers.snapshot"),
  createProvider: (
    name: string,
    baseUrl: string,
    protocol: ProtocolKind,
    initialKeyLabel?: string | null,
    initialKeySecret?: string | null,
  ) =>
    host.call<ProviderCreateResult>("providers.createProvider", {
      name,
      baseUrl,
      protocol,
      initialKeyLabel: initialKeyLabel ?? null,
      initialKeySecret: initialKeySecret ?? null,
    }),
  updateLocalMagpie: (
    providerId: string,
    name: string,
    configDir?: string | null,
    cacheDir?: string | null,
  ) =>
    host.call<ProvidersSnapshot>("providers.updateLocalMagpie", {
      providerId,
      name,
      configDir: configDir ?? null,
      cacheDir: cacheDir ?? null,
    }),
  syncLocalMagpie: () => host.call<ProvidersSnapshot>("providers.syncLocalMagpie"),
  updateProvider: (providerId: string, name: string, baseUrl: string, protocol: ProtocolKind) =>
    host.call<ProvidersSnapshot>("providers.updateProvider", { providerId, name, baseUrl, protocol }),
  setProviderEnabled: (providerId: string, enabled: boolean) =>
    host.call<ProvidersSnapshot>("providers.setProviderEnabled", { providerId, enabled }),
  deleteProvider: (providerId: string) =>
    host.call<ProvidersSnapshot>("providers.deleteProvider", { providerId }),
  addKey: (providerId: string, label: string, secret: string) =>
    host.call<ProvidersSnapshot>("providers.addKey", { providerId, label, secret }),
  updateKey: (providerId: string, keyId: string, label: string, secret?: string | null) =>
    host.call<ProvidersSnapshot>("providers.updateKey", {
      providerId,
      keyId,
      label,
      secret: secret ?? null,
    }),
  setKeyEnabled: (providerId: string, keyId: string, enabled: boolean) =>
    host.call<ProvidersSnapshot>("providers.setKeyEnabled", { providerId, keyId, enabled }),
  removeKey: (providerId: string, keyId: string) =>
    host.call<ProvidersSnapshot>("providers.removeKey", { providerId, keyId }),
  addModels: (providerId: string, modelsJson: string) =>
    host.call<ProvidersSnapshot>("providers.addModels", { providerId, modelsJson }),
  updateModels: (providerId: string, updatesJson: string) =>
    host.call<ProvidersSnapshot>("providers.updateModels", { providerId, updatesJson }),
  testModel: (providerId: string, modelId: string) =>
    host.call<DetectionView>("providers.testModel", { providerId, modelId }),
  setModelEnabled: (providerId: string, modelId: string, enabled: boolean) =>
    host.call<ProvidersSnapshot>("providers.setModelEnabled", { providerId, modelId, enabled }),
  setModelsEnabled: (providerId: string, modelIdsJson: string, enabled: boolean) =>
    host.call<ProvidersSnapshot>("providers.setModelsEnabled", { providerId, modelIdsJson, enabled }),
  removeModel: (providerId: string, modelId: string) =>
    host.call<ProvidersSnapshot>("providers.removeModel", { providerId, modelId }),
  fetchModels: (
    providerId: string,
    baseUrl?: string | null,
    protocol?: ProtocolKind | null,
  ) =>
    host.call<FetchedModelView[]>("providers.fetchModels", {
      providerId,
      baseUrl: baseUrl ?? null,
      protocol: protocol ?? null,
    }),
  previewModels: (baseUrl: string, protocol: ProtocolKind, apiKey: string) =>
    host.call<FetchedModelView[]>("providers.previewModels", { baseUrl, protocol, apiKey }),
  testPreviewModel: (
    baseUrl: string,
    apiKey: string,
    protocol: ProtocolKind,
    model: string,
  ) =>
    host.call<DetectionView>("providers.testPreviewModel", {
      baseUrl,
      apiKey,
      protocol,
      model,
    }),
  detectProtocols: (baseUrl: string, apiKey: string, model: string, pickedJson: string) =>
    host.call<DetectionView[]>("providers.detectProtocols", { baseUrl, apiKey, model, pickedJson }),
  detectModels: (baseUrl: string, apiKey: string, modelsJson: string) =>
    host.call<DetectModelsView>("providers.detectModels", { baseUrl, apiKey, modelsJson }),
};

const webTools = {
  snapshot: () => host.call<WebToolsState>("webTools.snapshot"),
  update: (patch: WebToolsPatch) => host.call<WebToolsState>("webTools.update", { patch }),
};

const imageGen = {
  snapshot: () => host.call<ImageGenState>("imageGen.snapshot"),
  update: (patch: ImageGenPatch) => host.call<ImageGenState>("imageGen.update", { patch }),
};

const backup = {
  pickExportPath: (suggestedName: string) =>
    host.call<string | null>("backup.pickExportPath", { suggestedName }),
  pickImportPath: () => host.call<string | null>("backup.pickImportPath"),
  exportBackup: (request: BackupExportRequest) =>
    host.call<BackupExportResult>("backup.exportBackup", { request }),
  inspectBackup: (path: string, password?: string | null) =>
    host.call<BackupInspectResult>("backup.inspectBackup", { path, password: password ?? null }),
  importBackup: (request: BackupImportRequest) =>
    host.call<BackupImportResult>("backup.importBackup", { request }),
};

void Promise.all([
  restoreAppearance().then(async (appearance) => {
    if (appearance) await desktop.setAppearance(appearance);
  }),
  restoreLocale(),
  restoreUpdatePreferences(),
  desktop.snapshot(),
]).then(async ([, , , desktopState]) => {
  await restoreInterfaceFont(desktop, desktopState);
  const development = Boolean(host.params.development);
  const silentStart = !development && desktopState.silentStart;
  let window: WindowRef | undefined;
  installScrollbarTheme();
  mount(() => <Cursor takeover={takeover} calls={calls} desktop={desktop} models={models} providers={providers} webTools={webTools} imageGen={imageGen} backup={backup} trayIcon={trayIcon} silentStart={silentStart} development={development} onWindow={(value) => { window = value; }} />);
  if (!silentStart) window?.focus();
  if (!development && host.params.startUpdateScheduler) startUpdateScheduler();
  host.on("tray.open", () => window?.focus());
  host.on("window.minimize", () => window?.minimize());
});
