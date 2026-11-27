import {
  colorScheme,
  createMotion,
  locale,
  nativeComponent,
  resource,
  signal,
  Text,
  View,
  type NativeComponentRef,
} from "nsh";
import { t } from "nsh/i18n";
import type { PluginViewBundle } from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { motion } from "../ui/motion";
import { hostOverlayOpen } from "../ui/overlay";
import { StatusBadge, Surface } from "../ui/Surface";

interface PluginNshViewSource {
  code: string;
  assetDir?: string;
  params: Record<string, unknown>;
}

interface PluginNshViewProps {
  source: PluginNshViewSource;
  appearance?: "system" | "light" | "dark";
  locale?: string;
  occluded?: boolean;
}

interface PluginNshViewEvents {
  ready: { generation: number };
  error: { message: string; fatal: boolean };
  call: { method: string; seq: number };
}

const NativePluginView = nativeComponent<PluginNshViewProps, PluginNshViewEvents>(
  "plugin-nsh-view",
  {
    props: ["source", "appearance", "locale", "occluded"],
    events: ["ready", "error", "call"],
  },
);

export function PluginView(props: {
  pluginId: string;
  viewId: string;
  title: string;
  appearance?: "system" | "light" | "dark";
  loadViewBundle?: (pluginId: string, viewId: string) => Promise<PluginViewBundle>;
  onBack: () => void;
}) {
  const status = signal<"loading" | "ready" | "error">("loading");
  const errorMessage = signal("");
  let viewRef: NativeComponentRef | undefined;

  const bundleState = resource(
    () => `${props.pluginId}:${props.viewId}`,
    async () => {
      if (!props.loadViewBundle) {
        throw new Error(t("plugins.view.loadFailed"));
      }
      return props.loadViewBundle(props.pluginId, props.viewId);
    },
  );

  const reveal = createMotion({
    enter: {
      keyframes: [{ opacity: 0, translateY: motion.distance }, { opacity: 1, translateY: 0 }],
      duration: motion.base,
      easing: "easeOut",
    },
  });

  const reload = () => {
    errorMessage.set("");
    status.set("loading");
    if (bundleState.error()) {
      bundleState.refetch();
      return;
    }
    viewRef?.command("reload", {});
  };

  const effectiveError = () => {
    if (errorMessage()) return errorMessage();
    const loadError = bundleState.error();
    if (!loadError) return "";
    return loadError instanceof Error ? loadError.message : String(loadError);
  };

  const effectiveStatus = () => {
    if (bundleState.error()) return "error" as const;
    return status();
  };

  const statusLabel = () =>
    effectiveStatus() === "ready"
      ? t("plugins.view.statusReady")
      : effectiveStatus() === "error"
        ? t("plugins.view.statusError")
        : t("plugins.view.statusLoading");

  const statusTone = () =>
    effectiveStatus() === "ready" ? "success" : effectiveStatus() === "error" ? "warning" : "neutral";

  const activeCode = () => bundleState()?.code ?? "";

  return (
    <View class="min-h-0 flex-1 gap-3" style={reveal.style}>
      <Surface class="flex-row flex-wrap items-center justify-between gap-2 p-3">
        <View class="flex-row items-center gap-2">
          <Button label={t("common.back")} size="sm" onPress={props.onBack} />
          <Text role="header" class="text-sm font-semibold text-foreground">{props.title}</Text>
          <StatusBadge label={statusLabel()} tone={statusTone()} />
        </View>
        <Button label={t("plugins.view.reload")} size="sm" onPress={reload} />
      </Surface>

      <If when={effectiveStatus() === "error"}>
        <Surface class="gap-2 p-4">
          <Text role="header" class="text-sm font-semibold text-warning">{t("plugins.view.errorTitle")}</Text>
          <Text class="select-text font-mono text-xs text-muted-foreground">{effectiveError()}</Text>
          <Button label={t("plugins.view.reload")} variant="primary" size="sm" onPress={reload} />
        </Surface>
      </If>

      <If when={bundleState.loading() && !activeCode()}>
        <Surface class="items-center justify-center p-8">
          <Text class="text-sm text-muted-foreground">{t("plugins.view.loading")}</Text>
        </Surface>
      </If>

      <If when={Boolean(activeCode())}>
        <Surface class="min-h-80 flex-1 overflow-hidden p-0">
          <NativePluginView
            ref={(ref) => { viewRef = ref; }}
            class="flex-1"
            source={{
              code: activeCode(),
              assetDir: bundleState()?.assetDir ?? undefined,
              params: {
                pluginId: props.pluginId,
                viewId: props.viewId,
                locale: locale(),
                appearance: props.appearance ?? colorScheme(),
              },
            }}
            appearance={props.appearance ?? colorScheme()}
            locale={locale()}
            occluded={hostOverlayOpen()}
            onReady={() => status.set("ready")}
            onError={({ message }) => {
              errorMessage.set(message);
              status.set("error");
            }}
          />
        </Surface>
      </If>
    </View>
  );
}
