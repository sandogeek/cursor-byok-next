import { View } from "nsh";
import { t } from "nsh/i18n";
import type { GrokCliSettings as GrokCliConfig } from "cursor-byok-next/native";
import { SelectField } from "../ui/Select";
import { SettingGroup, SettingRow } from "../ui/SettingRow";
import { Switch } from "../ui/Switch";

export const defaultGrokCliSettings: GrokCliConfig = {
  promptSuggestions: true,
  promptSuggestionsModel: null,
  turnSummary: true,
  titleRefresh: true,
  sessionRecap: true,
  sessionSummaryModel: null,
};

const FOLLOW_SESSION_MODEL = "__follow_session__";

function modelSelectView(
  saved: string | null | undefined,
  candidates: { value: string; title: string }[],
  providersLoaded: boolean,
) {
  const current = saved ?? null;
  const items = [
    { value: FOLLOW_SESSION_MODEL, title: t("settings.grokCli.followSession") },
    ...candidates,
  ];
  if (current && !items.some((item) => item.value === current)) {
    items.push({
      value: current,
      title: `${current} (${t("settings.grokCli.unavailable")})`,
    });
  }
  const missing = Boolean(
    current && providersLoaded && !candidates.some((item) => item.value === current),
  );
  const status = missing
    ? { text: t("settings.grokCli.missingNotice"), tone: "warning" as const }
    : !current && providersLoaded && candidates.length === 0
      ? { text: t("settings.grokCli.emptyHint"), tone: "muted" as const }
      : { text: undefined, tone: "muted" as const };
  return {
    value: current ?? FOLLOW_SESSION_MODEL,
    items,
    status,
    indicator: (current
      ? missing
        ? "warning"
        : "active"
      : "off") as "active" | "warning" | "off",
  };
}

export function GrokCliSettings(props: {
  value: () => GrokCliConfig;
  callableModels: () => { value: string; title: string }[];
  providersLoaded: () => boolean;
  disabled: () => boolean;
  staggerIndex?: number;
  onChange: (next: GrokCliConfig) => void;
}) {
  const current = () => props.value();

  const patch = (partial: Partial<GrokCliConfig>) => {
    props.onChange({ ...current(), ...partial });
  };

  const promptSuggestionsModel = () =>
    modelSelectView(
      current().promptSuggestionsModel,
      props.callableModels(),
      props.providersLoaded(),
    );

  const sessionSummaryModel = () =>
    modelSelectView(
      current().sessionSummaryModel,
      props.callableModels(),
      props.providersLoaded(),
    );

  const chooseModel = (
    field: "promptSuggestionsModel" | "sessionSummaryModel",
    value: string,
  ) => {
    const next = value === FOLLOW_SESSION_MODEL || value === "" ? null : value;
    const saved = current()[field] ?? null;
    if (next === saved) return;
    patch({ [field]: next });
  };

  return (
    <SettingGroup
      label={t("settings.grokCli.title")}
      icon="cursor"
      detail={t("settings.grokCli.detail")}
      staggerIndex={props.staggerIndex}
    >
      <SettingRow
        title={t("settings.grokCli.promptSuggestions")}
        description={t("settings.grokCli.promptSuggestionsHint")}
      >
        <Switch
          checked={current().promptSuggestions}
          testID="settings-grok-prompt-suggestions"
          label={t("settings.grokCli.promptSuggestions")}
          disabled={props.disabled()}
          onChange={({ checked }) => patch({ promptSuggestions: checked })}
        />
      </SettingRow>

      <SettingRow
        title={t("settings.grokCli.promptSuggestionsModel")}
        description={t("settings.grokCli.promptSuggestionsModelHint")}
        indicator={
          current().promptSuggestions ? promptSuggestionsModel().indicator : "off"
        }
        status={
          current().promptSuggestions
            ? promptSuggestionsModel().status.text
            : undefined
        }
        statusTone={promptSuggestionsModel().status.tone}
        divided
      >
        <View class="w-60">
          <SelectField
            accessibilityLabel={t("settings.grokCli.promptSuggestionsModel")}
            testID="settings-grok-prompt-suggestions-model"
            value={promptSuggestionsModel().value}
            items={promptSuggestionsModel().items}
            muted={
              !current().promptSuggestions ||
              promptSuggestionsModel().value === FOLLOW_SESSION_MODEL
            }
            disabled={props.disabled() || !current().promptSuggestions}
            onChange={(value) => chooseModel("promptSuggestionsModel", value)}
          />
        </View>
      </SettingRow>

      <SettingRow
        title={t("settings.grokCli.turnSummary")}
        description={t("settings.grokCli.turnSummaryHint")}
        divided
      >
        <Switch
          checked={current().turnSummary}
          testID="settings-grok-turn-summary"
          label={t("settings.grokCli.turnSummary")}
          disabled={props.disabled()}
          onChange={({ checked }) => patch({ turnSummary: checked })}
        />
      </SettingRow>

      <SettingRow
        title={t("settings.grokCli.titleRefresh")}
        description={t("settings.grokCli.titleRefreshHint")}
        divided
      >
        <Switch
          checked={current().titleRefresh}
          testID="settings-grok-title-refresh"
          label={t("settings.grokCli.titleRefresh")}
          disabled={props.disabled()}
          onChange={({ checked }) => patch({ titleRefresh: checked })}
        />
      </SettingRow>

      <SettingRow
        title={t("settings.grokCli.sessionRecap")}
        description={t("settings.grokCli.sessionRecapHint")}
        divided
      >
        <Switch
          checked={current().sessionRecap}
          testID="settings-grok-session-recap"
          label={t("settings.grokCli.sessionRecap")}
          disabled={props.disabled()}
          onChange={({ checked }) => patch({ sessionRecap: checked })}
        />
      </SettingRow>

      <SettingRow
        title={t("settings.grokCli.sessionSummaryModel")}
        description={t("settings.grokCli.sessionSummaryModelHint")}
        indicator={sessionSummaryModel().indicator}
        status={sessionSummaryModel().status.text}
        statusTone={sessionSummaryModel().status.tone}
        divided
      >
        <View class="w-60">
          <SelectField
            accessibilityLabel={t("settings.grokCli.sessionSummaryModel")}
            testID="settings-grok-session-summary-model"
            value={sessionSummaryModel().value}
            items={sessionSummaryModel().items}
            muted={sessionSummaryModel().value === FOLLOW_SESSION_MODEL}
            disabled={props.disabled()}
            onChange={(value) => chooseModel("sessionSummaryModel", value)}
          />
        </View>
      </SettingRow>
    </SettingGroup>
  );
}
