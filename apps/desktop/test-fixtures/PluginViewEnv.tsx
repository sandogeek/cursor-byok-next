import { host, mount, setColorScheme, View } from "nsh";
import { currentWindow } from "nsh/desktop";
import { setLocale } from "nsh/i18n";
import { restoreLocale } from "../src/screens/Language";
import { PluginView, type PluginViewSessionClient } from "../src/screens/PluginView";

const queuedBatches: string[][] = [];
let waitingPoll: ((frames: string[]) => void) | null = null;
let waitingOpen: ((sessionId: string) => void) | null = null;

host.on("test.pushFrames", (frames: unknown) => {
  const batch = frames as string[];
  if (waitingPoll) {
    const resolve = waitingPoll;
    waitingPoll = null;
    resolve(batch);
  } else {
    queuedBatches.push(batch);
  }
});

host.on("test.resolveOpen", (sessionId: unknown) => {
  if (waitingOpen) {
    const resolve = waitingOpen;
    waitingOpen = null;
    resolve(String(sessionId));
  }
});

const client: PluginViewSessionClient = {
  openView: async (pluginId, viewId, appearance, locale) => {
    const result = await host.call<string>("plugins.openView", {
      pluginId,
      viewId,
      appearance,
      locale,
    });
    if (host.params.deferOpen) {
      return await new Promise<string>((resolve) => {
        waitingOpen = resolve;
      });
    }
    return result;
  },
  pollView: async (sessionId) => {
    if (host.params.pushPoll) {
      const next = queuedBatches.shift();
      if (next) return next;
      return await new Promise<string[]>((resolve) => {
        waitingPoll = resolve;
      });
    }
    return await host.call<string[]>("plugins.pollView", { sessionId });
  },
  dispatchViewEvent: (sessionId, rev, nodeId, handlerId, dataJson) =>
    host.call<void>("plugins.dispatchViewEvent", { sessionId, rev, nodeId, handlerId, dataJson }),
  requestViewResync: (sessionId) =>
    host.call<void>("plugins.requestViewResync", { sessionId }),
  setViewEnv: (sessionId, appearance, locale) =>
    host.call<void>("plugins.setViewEnv", { sessionId, appearance, locale }),
  closeView: (sessionId) =>
    host.call<void>("plugins.closeView", { sessionId }),
};

host.on("test.setLocale", (tag: unknown) => {
  setLocale((tag as string | null) ?? null);
});

host.on("test.setColorScheme", (scheme: unknown) => {
  if (scheme === "light" || scheme === "dark") {
    setColorScheme(scheme);
  }
});

void restoreLocale().then(() => {
  mount(() => {
    currentWindow().focus();
    const resyncTimeoutMs =
      typeof host.params.resyncTimeoutMs === "number"
        ? host.params.resyncTimeoutMs
        : undefined;
    return (
      <View class="flex-1 p-4">
        <PluginView
          pluginId="dev.example.env"
          viewId="overview"
          title="Env Test"
          resyncTimeoutMs={resyncTimeoutMs}
          client={client}
          onBack={() => {}}
        />
      </View>
    );
  });
});
