import { cleanup, colorScheme, createMotion, effect, locale, Scroll, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Button } from "../ui/Button";
import { motion } from "../ui/motion";
import { applyPatch, type JsonValue, type PatchOp, type ViewNode } from "../ui/pluginViewProtocol";
import { PluginViewTree } from "../ui/PluginViewTree";
import { StatusBadge, Surface } from "../ui/Surface";

export interface PluginViewSessionClient {
  openView(pluginId: string, viewId: string, appearance: string, locale: string): Promise<string>;
  pollView(sessionId: string): Promise<string[]>;
  dispatchViewEvent(
    sessionId: string,
    rev: number,
    nodeId: string,
    event: string,
    dataJson?: string | null,
  ): Promise<void> | void;
  setViewEnv(sessionId: string, appearance: string, locale: string): Promise<void> | void;
  closeView(sessionId: string): Promise<void> | void;
}

type InboundFrame =
  | { type: "ready" }
  | { type: "error"; message?: string }
  | { type: "ui.render"; rev: number; tree: ViewNode }
  | { type: "ui.patch"; baseRev: number; rev: number; ops: PatchOp[] };

export function PluginView(props: {
  pluginId: string;
  viewId: string;
  title: string;
  appearance?: "system" | "light" | "dark";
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

  const startSession = () => {
    reloadToken.set(reloadToken() + 1);
  };

  effect(() => {
    const _reload = reloadToken();
    const pluginId = props.pluginId;
    const viewId = props.viewId;
    const client = props.client;

    let cancelled = false;
    let activeSession: string | null = null;
    status.set("loading");
    errorMessage.set("");
    tree.set(null);
    rev.set(0);
    sessionId.set(null);

    if (!client) {
      errorMessage.set(t("plugins.view.loadFailed"));
      status.set("error");
      return;
    }

    void (async () => {
      try {
        const opened = await client.openView(
          pluginId,
          viewId,
          resolvedAppearance(),
          locale(),
        );
        if (cancelled) {
          void client.closeView(opened);
          return;
        }
        activeSession = opened;
        sessionId.set(opened);

        while (!cancelled) {
          const frames = await client.pollView(opened);
          if (cancelled || frames.length === 0) break;
          for (const raw of frames) {
            let parsed: InboundFrame;
            try {
              parsed = JSON.parse(raw) as InboundFrame;
            } catch {
              continue;
            }
            if (parsed.type === "ready") {
              if (status() === "loading") status.set("ready");
            } else if (parsed.type === "error") {
              errorMessage.set(parsed.message ?? t("plugins.view.errorTitle"));
              status.set("error");
            } else if (parsed.type === "ui.render") {
              rev.set(parsed.rev);
              tree.set(parsed.tree);
              status.set("ready");
            } else if (parsed.type === "ui.patch") {
              const current = tree();
              if (current && parsed.baseRev === rev()) {
                rev.set(parsed.rev);
                tree.set(applyPatch(current, parsed.ops));
                status.set("ready");
              }
            }
          }
        }
      } catch (cause) {
        if (!cancelled) {
          errorMessage.set(cause instanceof Error ? cause.message : String(cause));
          status.set("error");
        }
      }
    })();

    return () => {
      cancelled = true;
      if (activeSession && client) {
        sessionId.set(null);
        void client.closeView(activeSession);
      }
    };
  });

  effect(() => {
    const active = sessionId();
    const client = props.client;
    const appearance = resolvedAppearance();
    const loc = locale();
    if (!active || !client) return;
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
    event: string,
    data?: Record<string, JsonValue>,
  ) => {
    const active = sessionId();
    if (!active || !props.client) return;
    void props.client.dispatchViewEvent(
      active,
      rev(),
      nodeId,
      event,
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
    <View class="min-h-0 flex-1 gap-3" style={reveal.style}>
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

      <If when={Boolean(tree())}>
        <Surface class="min-h-0 flex-1 overflow-hidden p-4">
          <Scroll class="min-h-0 flex-1">
            <PluginViewTree tree={() => tree()} onEvent={handleEvent} />
          </Scroll>
        </Surface>
      </If>
    </View>
  );
}
