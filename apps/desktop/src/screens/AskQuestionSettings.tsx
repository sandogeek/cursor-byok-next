import { signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type {
  AskQuestionGuidance,
  AskQuestionMode,
  AskQuestionSettings as AskQuestionConfig,
} from "cursor-byok-next/native";
import { Chip } from "../ui/Chip";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { SettingDisclosure, SettingGroup, SettingRow } from "../ui/SettingRow";
import { Switch } from "../ui/Switch";

export const defaultAskQuestionSettings: AskQuestionConfig = {
  enabledModes: ["agent", "plan"],
  antiToolDescription: true,
  guidance: "decisions",
  antiUserRule: false,
  antiSystemReminder: false,
  autoRejectFirst: false,
};

const MODE_ORDER: AskQuestionMode[] = ["plan", "agent", "chat", "debug", "triage", "multitask"];

function modeLabel(mode: AskQuestionMode): string {
  return t(`settings.askQuestion.modeNames.${mode}`);
}

export function AskQuestionSettings(props: {
  value: () => AskQuestionConfig;
  disabled: () => boolean;
  staggerIndex?: number;
  onChange: (next: AskQuestionConfig) => void;
}) {
  const pendingCacheChange = signal<AskQuestionConfig | null>(null);
  const advancedExpanded = signal(false);
  const current = () => props.value();

  const summary = () => {
    const enabled = MODE_ORDER.filter((mode) => current().enabledModes.includes(mode));
    if (enabled.length === 0) return t("settings.askQuestion.summaryOff");
    return t("settings.askQuestion.summaryModes", {
      modes: enabled.map(modeLabel).join(" · "),
    });
  };

  const requestCacheBreakingChange = (next: AskQuestionConfig) => {
    pendingCacheChange.set(next);
  };

  const confirmCacheChange = () => {
    const next = pendingCacheChange();
    pendingCacheChange.set(null);
    if (next) props.onChange(next);
  };

  const toggleMode = (mode: AskQuestionMode) => {
    const existing = current();
    const active = existing.enabledModes.includes(mode);
    const nextModes = active
      ? existing.enabledModes.filter((item) => item !== mode)
      : MODE_ORDER.filter((item) => item === mode || existing.enabledModes.includes(item));
    requestCacheBreakingChange({ ...existing, enabledModes: nextModes });
  };

  const setGuidance = (value: string) => {
    const next = value as AskQuestionGuidance;
    const existing = current();
    if (next === existing.guidance) return;
    requestCacheBreakingChange({ ...existing, guidance: next });
  };

  const guidanceOptions = () => [
    {
      value: "off",
      title: t("settings.askQuestion.guidanceOptions.off"),
      testID: "settings-ask-question-guidance-off",
    },
    {
      value: "decisions",
      title: t("settings.askQuestion.guidanceOptions.decisions"),
      testID: "settings-ask-question-guidance-decisions",
    },
    {
      value: "full",
      title: t("settings.askQuestion.guidanceOptions.full"),
      testID: "settings-ask-question-guidance-full",
    },
  ];

  const promptTuningDisabled = () => props.disabled() || current().enabledModes.length === 0;

  const advancedSummary = () => {
    const cfg = current();
    const guidanceLabel = t(`settings.askQuestion.guidanceOptions.${cfg.guidance}`);
    const enabledGuardrails = [
      cfg.antiToolDescription,
      cfg.antiUserRule,
      cfg.antiSystemReminder,
      cfg.autoRejectFirst,
    ].filter(Boolean).length;
    return t("settings.askQuestion.advancedSummary", {
      guidance: guidanceLabel,
      enabled: String(enabledGuardrails),
      total: "4",
    });
  };

  return (
    <>
      <SettingGroup label={t("settings.askQuestion.title")} icon="info" detail={summary()} staggerIndex={props.staggerIndex}>
        <View class="gap-2.5 py-3.5">
          <View class="gap-1">
            <Text class="text-sm font-medium text-foreground">{t("settings.askQuestion.modes")}</Text>
            <Text class="text-xs leading-relaxed text-muted-foreground">{t("settings.askQuestion.modesHint")}</Text>
          </View>
          <View class="flex-row flex-wrap gap-1.5">
            {MODE_ORDER.map((mode) => (
              <Chip
                label={modeLabel(mode)}
                selected={current().enabledModes.includes(mode)}
                disabled={props.disabled()}
                testID={`settings-ask-question-mode-${mode}`}
                onPress={() => toggleMode(mode)}
              />
            ))}
          </View>
        </View>

        <SettingDisclosure
          title={t("settings.askQuestion.advanced")}
          summary={advancedSummary()}
          open={advancedExpanded()}
          testID="settings-ask-question-advanced-toggle"
          onToggle={() => advancedExpanded.update((open) => !open)}
        >
          <SettingRow
            title={t("settings.askQuestion.guidance")}
            description={t("settings.askQuestion.guidanceHint")}
          >
            <ChoiceGroup
              label={t("settings.askQuestion.guidance")}
              value={current().guidance}
              options={guidanceOptions()}
              disabled={promptTuningDisabled()}
              onChange={setGuidance}
            />
          </SettingRow>

          <SettingRow
            title={t("settings.askQuestion.antiToolDescription")}
            description={t("settings.askQuestion.antiToolDescriptionHint")}
            divided
          >
            <Switch
              checked={current().antiToolDescription}
              testID="settings-ask-question-anti-description"
              label={t("settings.askQuestion.antiToolDescription")}
              disabled={promptTuningDisabled()}
              onChange={({ checked }) =>
                requestCacheBreakingChange({ ...current(), antiToolDescription: checked })
              }
            />
          </SettingRow>

          <SettingRow
            title={t("settings.askQuestion.antiUserRule")}
            description={t("settings.askQuestion.antiUserRuleHint")}
            divided
          >
            <Switch
              checked={current().antiUserRule}
              testID="settings-ask-question-anti-user-rule"
              label={t("settings.askQuestion.antiUserRule")}
              disabled={promptTuningDisabled()}
              onChange={({ checked }) =>
                requestCacheBreakingChange({ ...current(), antiUserRule: checked })
              }
            />
          </SettingRow>

          <SettingRow
            title={t("settings.askQuestion.antiSystemReminder")}
            description={t("settings.askQuestion.antiSystemReminderHint")}
            divided
          >
            <Switch
              checked={current().antiSystemReminder}
              testID="settings-ask-question-anti-sys-reminder"
              label={t("settings.askQuestion.antiSystemReminder")}
              disabled={promptTuningDisabled()}
              onChange={({ checked }) => props.onChange({ ...current(), antiSystemReminder: checked })}
            />
          </SettingRow>

          <SettingRow
            title={t("settings.askQuestion.autoRejectFirst")}
            description={t("settings.askQuestion.autoRejectFirstHint")}
            divided
          >
            <Switch
              checked={current().autoRejectFirst}
              testID="settings-ask-question-auto-reject-first"
              label={t("settings.askQuestion.autoRejectFirst")}
              disabled={promptTuningDisabled()}
              onChange={({ checked }) => props.onChange({ ...current(), autoRejectFirst: checked })}
            />
          </SettingRow>
        </SettingDisclosure>
      </SettingGroup>

      <Dialog
        open={pendingCacheChange() !== null}
        title={t("settings.askQuestion.cacheConfirm.title")}
        description={t("settings.askQuestion.cacheConfirm.body")}
        cancelLabel={t("common.cancel")}
        cancelTestID="settings-ask-question-cache-cancel"
        confirmLabel={t("settings.askQuestion.cacheConfirm.confirm")}
        confirmTestID="settings-ask-question-cache-confirm"
        onCancel={() => pendingCacheChange.set(null)}
        onConfirm={confirmCacheChange}
      />
    </>
  );
}
