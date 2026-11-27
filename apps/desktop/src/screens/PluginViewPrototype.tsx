import { createMotion, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { motion } from "../ui/motion";
import { StatusBadge, Surface } from "../ui/Surface";
import { PluginView } from "./PluginView";
import { prototypeBundleCode, type PrototypeScenario } from "./pluginViewPrototype";

export function PluginViewPrototype(props: {
  pluginId: string;
  title: string;
  onBack: () => void;
}) {
  const scenario = signal<PrototypeScenario>("normal");
  const overlayOpen = signal(false);
  const reveal = createMotion({
    enter: {
      keyframes: [{ opacity: 0, translateY: motion.distance }, { opacity: 1, translateY: 0 }],
      duration: motion.base,
      easing: "easeOut",
    },
  });

  return (
    <View class="min-h-0 flex-1 gap-3" style={reveal.style}>
      <Surface class="flex-row flex-wrap items-center justify-between gap-2 p-3">
        <View class="flex-row items-center gap-2">
          <Button label={t("common.back")} size="sm" onPress={props.onBack} />
          <Text role="header" class="text-sm font-semibold text-foreground">{props.title}</Text>
          <StatusBadge label={t("plugins.prototype.statusLoading")} tone="neutral" />
        </View>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            label={t("plugins.prototype.scenarioNormal")}
            size="sm"
            variant={scenario() === "normal" ? "primary" : "secondary"}
            onPress={() => scenario.set("normal")}
          />
          <Button
            label={t("plugins.prototype.scenarioLoop")}
            size="sm"
            variant={scenario() === "loop" ? "primary" : "secondary"}
            onPress={() => scenario.set("loop")}
          />
          <Button
            label={t("plugins.prototype.scenarioOom")}
            size="sm"
            variant={scenario() === "oom" ? "primary" : "secondary"}
            onPress={() => scenario.set("oom")}
          />
          <Button
            label={t("plugins.prototype.testOverlay")}
            size="sm"
            onPress={() => overlayOpen.set(true)}
          />
        </View>
      </Surface>
      <Text class="px-1 text-xs text-muted-foreground">
        {prototypeBundleCode(scenario()).slice(0, 0)}
      </Text>
      <PluginView
        pluginId={props.pluginId}
        viewId="overview"
        title={props.title}
        onBack={props.onBack}
      />
      <Dialog
        open={overlayOpen()}
        title={t("plugins.prototype.overlayTitle")}
        description={t("plugins.prototype.overlayBody")}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("common.close")}
        onCancel={() => overlayOpen.set(false)}
        onConfirm={() => overlayOpen.set(false)}
      />
    </View>
  );
}
