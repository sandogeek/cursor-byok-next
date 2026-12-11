import { View } from "nsh";
import { t } from "nsh/i18n";
import type { GrokCliSettings as GrokCliConfig } from "cursor-byok-next/native";
import { SelectField } from "../ui/Select";
import { SettingGroup, SettingRow } from "../ui/SettingRow";
import { Switch } from "../ui/Switch";

export const defaultGrokCliSettings: GrokCliConfig = {
  promptSuggestions: true,
  promptSuggestionsModel: null,
  promptSuggestionsReasoningEffort: null,
  turnSummary: true,
  titleRefresh: true,
  sessionRecap: true,
  sessionSummaryModel: null,
  sessionSummaryReasoningEffort: null,
};

const FOLLOW_SESSION_MODEL = "__follow_session__";
const EFFORT_DEFAULT = "__default__";
const CANONICAL_EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

type CallableModelOption = {
  value: string;
  title: string;
  efforts?: string[] | null;
};

function effortTitle(effort: string): string {
  switch (effort) {
    case "low":
    case "medium":
    case "high":
    case "xhigh":
    case "max":
      return t(`providers.models.settings.effort.${effort}`);
    default:
      return effort;
  }
}

function allowedEffortsFor(
  modelId: string | null | undefined,
  candidates: CallableModelOption[],
): string[] | null {
  if (!modelId) return null;
  const entry = candidates.find((item) => item.value === modelId);
  if (!entry) return null;
  return entry.efforts && entry.efforts.length > 0
    ? entry.efforts
    : [...CANONICAL_EFFORTS];
}

function effortSelectView(
  modelId: string | null | undefined,
  savedEffort: string | null | undefined,
  candidates: CallableModelOption[],
) {
  const allowed = allowedEffortsFor(modelId, candidates);
  if (!allowed) {
    return {
      visible: false,
      value: EFFORT_DEFAULT,
      items: [] as { value: string; title: string }[],
    };
  }
  const current = savedEffort ?? null;
  const items = [
    { value: EFFORT_DEFAULT, title: t("settings.reasoningEffort.inlineDefault") },
    ...allowed.map((effort) => ({
      value: effort,
      title: t("settings.reasoningEffort.inlineOption", {
        level: effortTitle(effort),
      }),
    })),
  ];
  if (current && !items.some((item) => item.value === current)) {
    items.push({
      value: current,
      title: t("settings.reasoningEffort.inlineOption", {
        level: effortTitle(current),
      }),
    });
  }
  return {
    visible: true,
    value: current ?? EFFORT_DEFAULT,
    items,
  };
}

function modelSelectView(
  saved: string | null | undefined,
  candidates: CallableModelOption[],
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
  callableModels: () => CallableModelOption[];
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

  const promptSuggestionsEffort = () =>
    effortSelectView(
      current().promptSuggestionsModel,
      current().promptSuggestionsReasoningEffort,
      props.callableModels(),
    );

  const sessionSummaryModel = () =>
    modelSelectView(
      current().sessionSummaryModel,
      props.callableModels(),
      props.providersLoaded(),
    );

  const sessionSummaryEffort = () =>
    effortSelectView(
      current().sessionSummaryModel,
      current().sessionSummaryReasoningEffort,
      props.callableModels(),
    );

  const chooseModel = (
    field: "promptSuggestionsModel" | "sessionSummaryModel",
    effortField:
      | "promptSuggestionsReasoningEffort"
      | "sessionSummaryReasoningEffort",
    value: string,
  ) => {
    const next = value === FOLLOW_SESSION_MODEL || value === "" ? null : value;
    const saved = current()[field] ?? null;
    if (next === saved) return;
    const savedEffort = current()[effortField] ?? null;
    const allowed = allowedEffortsFor(next, props.callableModels());
    const clearEffort = Boolean(
      savedEffort && (!allowed || !allowed.includes(savedEffort)),
    );
    patch({
      [field]: next,
      ...(clearEffort ? { [effortField]: null } : {}),
    });
  };

  const chooseEffort = (
    field:
      | "promptSuggestionsReasoningEffort"
      | "sessionSummaryReasoningEffort",
    value: string,
  ) => {
    const next = value === EFFORT_DEFAULT || value === "" ? null : value;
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
        <View class="flex-row items-center">
          <View class="w-56">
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
              joined={promptSuggestionsEffort().visible ? "start" : undefined}
              onChange={(value) =>
                chooseModel(
                  "promptSuggestionsModel",
                  "promptSuggestionsReasoningEffort",
                  value,
                )
              }
            />
          </View>
          <If when={promptSuggestionsEffort().visible}>
            <View class="w-32">
              <SelectField
                accessibilityLabel={t("settings.reasoningEffort.label")}
                testID="settings-grok-prompt-suggestions-effort"
                value={promptSuggestionsEffort().value}
                items={promptSuggestionsEffort().items}
                muted={
                  !current().promptSuggestions ||
                  promptSuggestionsEffort().value === EFFORT_DEFAULT
                }
                disabled={props.disabled() || !current().promptSuggestions}
                joined="end"
                onChange={(value) =>
                  chooseEffort("promptSuggestionsReasoningEffort", value)
                }
              />
            </View>
          </If>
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
        <View class="flex-row items-center">
          <View class="w-56">
            <SelectField
              accessibilityLabel={t("settings.grokCli.sessionSummaryModel")}
              testID="settings-grok-session-summary-model"
              value={sessionSummaryModel().value}
              items={sessionSummaryModel().items}
              muted={sessionSummaryModel().value === FOLLOW_SESSION_MODEL}
              disabled={props.disabled()}
              joined={sessionSummaryEffort().visible ? "start" : undefined}
              onChange={(value) =>
                chooseModel(
                  "sessionSummaryModel",
                  "sessionSummaryReasoningEffort",
                  value,
                )
              }
            />
          </View>
          <If when={sessionSummaryEffort().visible}>
            <View class="w-32">
              <SelectField
                accessibilityLabel={t("settings.reasoningEffort.label")}
                testID="settings-grok-session-summary-effort"
                value={sessionSummaryEffort().value}
                items={sessionSummaryEffort().items}
                muted={sessionSummaryEffort().value === EFFORT_DEFAULT}
                disabled={props.disabled()}
                joined="end"
                onChange={(value) =>
                  chooseEffort("sessionSummaryReasoningEffort", value)
                }
              />
            </View>
          </If>
        </View>
      </SettingRow>
    </SettingGroup>
  );
}
