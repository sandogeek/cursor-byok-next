import { cleanup, colorScheme, createMotion, effect, locale, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { Button } from "../ui/Button";
import { motion } from "../ui/motion";
import { applyPatch, type JsonValue, type PatchOp, type ViewNode } from "../ui/pluginViewProtocol";
import { PluginViewTree } from "../ui/PluginViewTree";
import { StatusBadge, Surface } from "../ui/Surface";

export interface PluginViewSessionClient {
  openView(pluginId: string, viewId: string, appearance: string, locale: string): Promise<string>;
  pollView(sessionId: string): Promise<string[]>;
  /**
   * Sends one bound handler back to the plugin VM.
   *
   * `handlerId` comes from `ViewNode.events[eventName]`; it is the SDK's handler token,
   * not the event name.
   */
  dispatchViewEvent(
    sessionId: string,
    rev: number,
    nodeId: string,
    handlerId: string,
    dataJson?: string | null,
  ): Promise<void> | void;
  requestViewResync?(sessionId: string): Promise<void> | void;
  setViewEnv(sessionId: string, appearance: string, locale: string): Promise<void> | void;
  closeView(sessionId: string): Promise<void> | void;
}

type InboundFrame =
  | { type: "ready" }
  | { type: "error"; message?: string }
  | { type: "ui.render"; rev: number; tree: ViewNode }
  | { type: "ui.patch"; baseRev: number; rev: number; ops: PatchOp[] };

const DEFAULT_RESYNC_TIMEOUT_MS = 5000;

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

export function PluginView(props: {
  pluginId: string;
  viewId: string;
  title: string;
  appearance?: "system" | "light" | "dark";
  resyncTimeoutMs?: number;
  client?: PluginViewSessionClient;
  onBack: () => void;
}) {
  const status = signal<"loading" | "ready" | "error">("loading");
  const errorMessage = signal("");
  const tree = signal<ViewNode | null>(null);
  const rev = signal(0);
  const sessionId = signal<string | null>(null);
  const reloadToken = signal(0);

  const resolvedAppearance = () => props.appearance ?? colorScheme();

  const reveal = createMotion({
    enter: {
      keyframes: [{ opacity: 0, translateY: motion.distance }, { opacity: 1, translateY: 0 }],
      duration: motion.base,
      easing: "easeOut",
    },
  });

  let lastSentEnv: { sessionId: string; appearance: string; locale: string } | null = null;

  const startSession = () => {
    reloadToken.set(reloadToken() + 1);
  };

  effect(() => {
    const _reload = reloadToken();
    const pluginId = props.pluginId;
    const viewId = props.viewId;
    const client = props.client;
    const resyncMs =
      props.resyncTimeoutMs !== undefined && props.resyncTimeoutMs > 0
        ? props.resyncTimeoutMs
        : DEFAULT_RESYNC_TIMEOUT_MS;

    let cancelled = false;
    let activeSession: string | null = null;
    let resyncTimer: ReturnType<typeof setTimeout> | null = null;
    let awaitingResync = false;
    let resyncEpoch = 0;

    const clearResyncTimer = () => {
      if (resyncTimer !== null) {
        clearTimeout(resyncTimer);
        resyncTimer = null;
      }
    };

    const closeActiveSession = () => {
      sessionId.set(null);
      if (activeSession && client) {
        const toClose = activeSession;
        activeSession = null;
        void Promise.resolve(client.closeView(toClose)).catch(() => {});
      }
    };

    const enterError = (message: string) => {
      if (cancelled) return;
      cancelled = true;
      awaitingResync = false;
      resyncEpoch += 1;
      clearResyncTimer();
      lastSentEnv = null;
      tree.set(null);
      rev.set(0);
      errorMessage.set(message);
      status.set("error");
      closeActiveSession();
    };

    status.set("loading");
    errorMessage.set("");
    tree.set(null);
    rev.set(0);
    sessionId.set(null);
    lastSentEnv = null;

    if (!client) {
      errorMessage.set(t("plugins.view.loadFailed"));
      status.set("error");
      return;
    }

    const initialAppearance = untracked(resolvedAppearance);
    const initialLocale = untracked(locale);

    void (async () => {
      try {
        const opened = await client.openView(
          pluginId,
          viewId,
          initialAppearance,
          initialLocale,
        );
        if (cancelled) {
          void Promise.resolve(client.closeView(opened)).catch(() => {});
          return;
        }
        activeSession = opened;
        lastSentEnv = {
          sessionId: opened,
          appearance: initialAppearance,
          locale: initialLocale,
        };
        sessionId.set(opened);

        let patchFailureStreak = 0;

        while (!cancelled) {
          const frames = await client.pollView(opened);
          if (cancelled || frames.length === 0) break;
          for (const raw of frames) {
            if (cancelled) break;
            let parsed: InboundFrame;
            try {
              parsed = JSON.parse(raw) as InboundFrame;
            } catch {
              continue;
            }
            if (parsed.type === "ready") {
              if (status() === "loading") status.set("ready");
            } else if (parsed.type === "error") {
              enterError(parsed.message ?? t("plugins.view.errorTitle"));
              return;
            } else if (parsed.type === "ui.render") {
              awaitingResync = false;
              resyncEpoch += 1;
              clearResyncTimer();
              rev.set(parsed.rev);
              tree.set(parsed.tree);
              status.set("ready");
            } else if (parsed.type === "ui.patch") {
              if (awaitingResync) {
                continue;
              }
              const current = tree();
              let patchErr: string | null = null;
              if (!current || parsed.baseRev !== rev()) {
                patchErr = "UI patch revision mismatch";
              } else {
                try {
                  const nextTree = applyPatch(current, parsed.ops);
                  patchFailureStreak = 0;
                  rev.set(parsed.rev);
                  tree.set(nextTree);
                  status.set("ready");
                } catch (cause) {
                  patchErr = errorText(cause);
                }
              }
              if (patchErr !== null) {
                patchFailureStreak += 1;
                if (patchFailureStreak > 1 || !client.requestViewResync) {
                  enterError(patchErr);
                  return;
                }
                awaitingResync = true;
                resyncEpoch += 1;
                const epoch = resyncEpoch;
                clearResyncTimer();
                resyncTimer = setTimeout(() => {
                  resyncTimer = null;
                  if (epoch !== resyncEpoch || !awaitingResync) return;
                  enterError("UI resync timed out");
                }, resyncMs);
                try {
                  void Promise.resolve(client.requestViewResync(opened)).catch((cause) => {
                    if (epoch !== resyncEpoch || !awaitingResync) return;
                    enterError(errorText(cause));
                  });
                } catch (cause) {
                  enterError(errorText(cause));
                  return;
                }
              }
            }
          }
        }
      } catch (cause) {
        enterError(errorText(cause));
      }
    })();

    return () => {
      cancelled = true;
      awaitingResync = false;
      resyncEpoch += 1;
      clearResyncTimer();
      lastSentEnv = null;
      closeActiveSession();
    };
  });

  effect(() => {
    const active = sessionId();
    const client = props.client;
    const appearance = resolvedAppearance();
    const loc = locale();
    if (!active || !client) return;
    if (
      lastSentEnv &&
      lastSentEnv.sessionId === active &&
      lastSentEnv.appearance === appearance &&
      lastSentEnv.locale === loc
    ) {
      return;
    }
    lastSentEnv = { sessionId: active, appearance, locale: loc };
    void client.setViewEnv(active, appearance, loc);
  });

  cleanup(() => {
    const active = sessionId();
    if (active && props.client) {
      void props.client.closeView(active);
    }
  });

  const handleEvent = (
    nodeId: string,
    handlerId: string,
    data?: Record<string, JsonValue>,
  ) => {
    const active = sessionId();
    if (status() === "error" || !active || !props.client) return;
    void props.client.dispatchViewEvent(
      active,
      rev(),
      nodeId,
      handlerId,
      JSON.stringify(data ?? {}),
    );
  };

  const statusLabel = () =>
    status() === "ready"
      ? t("plugins.view.statusReady")
      : status() === "error"
        ? t("plugins.view.statusError")
        : t("plugins.view.statusLoading");

  const statusTone = () =>
    status() === "ready" ? "success" : status() === "error" ? "warning" : "neutral";

  return (
    <View class="min-h-0 flex-1 gap-3 px-4 pb-4" style={reveal.style}>
      <Surface class="flex-row flex-wrap items-center justify-between gap-2 p-3">
        <View class="flex-row items-center gap-2">
          <Button label={t("common.back")} size="sm" onPress={props.onBack} />
          <Text role="header" class="text-sm font-semibold text-foreground">{props.title}</Text>
          <StatusBadge label={statusLabel()} tone={statusTone()} />
        </View>
        <Button label={t("plugins.view.reload")} size="sm" onPress={startSession} />
      </Surface>

      <If when={status() === "error"}>
        <Surface class="gap-2 p-4">
          <Text role="header" class="text-sm font-semibold text-warning">{t("plugins.view.errorTitle")}</Text>
          <Text class="select-text font-mono text-xs text-muted-foreground">{errorMessage()}</Text>
          <Button label={t("plugins.view.reload")} variant="primary" size="sm" onPress={startSession} />
        </Surface>
      </If>

      <If when={status() === "loading" && !tree()}>
        <Surface class="items-center justify-center p-8">
          <Text class="text-sm text-muted-foreground">{t("plugins.view.loading")}</Text>
        </Surface>
      </If>

      <If when={status() !== "error" && Boolean(tree())}>
        <Surface class="min-h-0 flex-1 overflow-hidden">
          <Scroll class="min-h-0 flex-1" contentClass="p-4">
            <PluginViewTree tree={() => tree()} onEvent={handleEvent} />
          </Scroll>
        </Surface>
      </If>
    </View>
  );
}
