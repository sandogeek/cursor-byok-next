import { host, mount, setColorScheme } from "nsh";
import type { WindowRef } from "nsh/desktop";
import type {
  CallDetail,
  CallsSnapshot,
  DesktopState,
  HarnessState,
  PluginCommandResult,
  PluginFormResult,
  PluginPackagePreview,
  PluginSnapshot,
} from "cursor-byok-next/native";
import { Cursor } from "../src/screens/Cursor";
import { restoreLocale } from "../src/screens/Language";
import { restoreAppearance } from "../src/ui/appearance";
import trayIcon from "./tray.svg";

if (host.params.colorScheme === "light" || host.params.colorScheme === "dark") {
  setColorScheme(host.params.colorScheme);
}

const takeover = {
  status: () => host.call<HarnessState>("cursor.status"),
  initializeCa: () => host.call<HarnessState>("cursor.initializeCa"),
  setEnabled: (enabled: boolean) => host.call<HarnessState>("cursor.setEnabled", { enabled }),
  setPreferredPort: (port: number | null) => host.call<HarnessState>("cursor.setPreferredPort", { port }),
};

const plugins = {
  snapshot: () => host.call<PluginSnapshot>("plugins.snapshot"),
  submitForm: (
    pluginId: string,
    resourceType: string,
    methodId: string,
    values: Array<{ id: string; value: string }>,
  ) => host.call<PluginFormResult>("plugins.submitForm", { pluginId, resourceType, methodId, values }),
  deleteResource: (pluginId: string, resourceType: string, resourceId: string) =>
    host.call<PluginSnapshot>("plugins.deleteResource", { pluginId, resourceType, resourceId }),
  refreshCatalog: (pluginId: string, providerId: string) =>
    host.call<PluginSnapshot>("plugins.refreshCatalog", { pluginId, providerId }),
  invokeCommand: (pluginId: string, methodId: string, paramsJson?: string) =>
    host.call<PluginCommandResult>("plugins.invokeCommand", { pluginId, methodId, paramsJson }),
  previewPackage: (archivePath: string) =>
    host.call<PluginPackagePreview>("plugins.previewPackage", { archivePath }),
  installPackage: (archivePath: string, restoreRetained: boolean, expectedSha256?: string) =>
    host.call<PluginSnapshot>("plugins.installPackage", { archivePath, restoreRetained, expectedSha256 }),
  uninstallPlugin: (pluginId: string, removeData: boolean) =>
    host.call<PluginSnapshot>("plugins.uninstallPlugin", { pluginId, removeData }),
  openView: (pluginId: string, viewId: string, appearance: string, locale: string) =>
    host.call<string>("plugins.openView", { pluginId, viewId, appearance, locale }),
  pollView: (sessionId: string) =>
    host.call<string[]>("plugins.pollView", { sessionId }),
  dispatchViewEvent: (sessionId: string, rev: number, nodeId: string, handlerId: string, dataJson?: string | null) =>
    host.call<void>("plugins.dispatchViewEvent", { sessionId, rev, nodeId, handlerId, dataJson }),
  requestViewResync: (sessionId: string) =>
    host.call<void>("plugins.requestViewResync", { sessionId }),
  setViewEnv: (sessionId: string, appearance: string, locale: string) =>
    host.call<void>("plugins.setViewEnv", { sessionId, appearance, locale }),
  closeView: (sessionId: string) =>
    host.call<void>("plugins.closeView", { sessionId }),
};

const calls = {
  snapshot: () => host.call<CallsSnapshot>("calls.snapshot"),
  detail: (callId: string) => host.call<CallDetail | null>("calls.detail", { callId }),
  setDetailed: (enabled: boolean) => host.call<CallsSnapshot>("calls.setDetailed", { enabled }),
  clearDetails: () => host.call<CallsSnapshot>("calls.clearDetails"),
  clearAll: () => host.call<CallsSnapshot>("calls.clearAll"),
};

const desktop = {
  snapshot: () => host.call<DesktopState>("desktop.snapshot"),
  restore: () => host.call<void>("desktop.restore"),
  setDockIconVisible: (visible: boolean) => host.call<DesktopState>("desktop.setDockIconVisible", { visible }),
  setSilentStart: (enabled: boolean) => host.call<DesktopState>("desktop.setSilentStart", { enabled }),
  setWindowPresence: (presence: "open" | "closed") => host.call<void>("desktop.setWindowPresence", { presence }),
  setAppearance: (appearance: string) => host.call<void>("desktop.setAppearance", { appearance }),
};

void Promise.all([
  restoreAppearance().then(async (appearance) => {
    if (appearance) await desktop.setAppearance(appearance);
  }),
  restoreLocale(),
  desktop.snapshot(),
]).then(([, , desktopState]) => {
  let window: WindowRef | undefined;
  mount(() => <Cursor takeover={takeover} plugins={plugins} calls={calls} desktop={desktop} trayIcon={trayIcon} silentStart={desktopState.silentStart} onWindow={(value) => { window = value; }} />);
  if (!desktopState.silentStart) window?.focus();
  host.on("tray.open", () => window?.focus());
  host.on("window.minimize", () => window?.minimize());
});
