import { effect, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type {
  ImageGenCredentialSource,
  ImageGenMode,
  ImageGenPatch,
  ImageGenProtocol,
  ImageGenState,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { Field, SecretInput } from "../ui/Field";
import { RadioCard, RadioCardGroup } from "../ui/RadioCard";
import { SelectField } from "../ui/Select";
import { SettingGroup, SettingRow } from "../ui/SettingRow";

export interface ImageGenPreferences {
  snapshot(): Promise<ImageGenState>;
  update(patch: ImageGenPatch): Promise<ImageGenState>;
}

const NO_PROVIDER_SELECTED = "__none__";

export const defaultImageGenState: ImageGenState = {
  mode: "upstream",
  protocol: "openai-images",
  credentialSource: "provider",
  providerId: null,
  model: null,
  baseUrl: null,
  hasApiKey: false,
  maskedApiKey: "",
};

function defaultModelFor(protocol: ImageGenProtocol): string {
  return protocol === "gemini" ? "gemini-2.5-flash-image" : "gpt-image-1";
}

function protocolDisplayName(protocol: ImageGenProtocol): string {
  return protocol === "gemini"
    ? t("settings.imageGen.protocols.gemini.name")
    : t("settings.imageGen.protocols.openaiImages.name");
}

function patchFromState(state: ImageGenState): ImageGenPatch {
  return {
    mode: state.mode,
    protocol: state.protocol,
    credentialSource: state.credentialSource,
    providerId: state.providerId ?? null,
    model: state.model ?? null,
    baseUrl: state.baseUrl ?? null,
  };
}

export function ImageGenSettings(props: {
  state: () => ImageGenState;
  loading: () => boolean;
  busy: () => boolean;
  callableProviders: () => { value: string; title: string }[];
  providersLoaded: () => boolean;
  onSave: (patch: ImageGenPatch) => Promise<void>;
}) {
  const dialogOpen = signal(false);
  const notice = signal("");

  const protocolDraft = signal<ImageGenProtocol>("openai-images");
  const sourceDraft = signal<ImageGenCredentialSource>("provider");
  const providerDraft = signal("");
  const modelDraft = signal("");
  const baseUrlDraft = signal("");
  const apiKeyInput = signal("");
  const clearApiKey = signal(false);

  const syncDraftsFromState = (current: ImageGenState) => {
    protocolDraft.set(current.protocol);
    sourceDraft.set(current.credentialSource);
    providerDraft.set(current.providerId ?? "");
    modelDraft.set(current.model ?? "");
    baseUrlDraft.set(current.baseUrl ?? "");
    apiKeyInput.set("");
    clearApiKey.set(false);
  };

  effect(() => {
    if (dialogOpen()) return;
    syncDraftsFromState(props.state());
  });

  const openDialog = () => {
    notice.set("");
    syncDraftsFromState(props.state());
    dialogOpen.set(true);
  };

  const modeItems = () => [
    { value: "upstream", title: t("settings.imageGen.mode.upstream") },
    { value: "local", title: t("settings.imageGen.mode.local") },
  ];

  const changeMode = (value: string) => {
    const next = value as ImageGenMode;
    const current = props.state();
    if (next === current.mode) return;
    notice.set("");
    void props.onSave({ ...patchFromState(current), mode: next });
  };

  const selectedProviderName = (providerId: string | null | undefined) => {
    if (!providerId) return null;
    const found = props.callableProviders().find((item) => item.value === providerId);
    return found ? found.title : null;
  };

  const summary = () => {
    const current = props.state();
    if (current.mode === "upstream") {
      return t("settings.imageGen.summaryUpstream");
    }
    const protocolName = protocolDisplayName(current.protocol);
    const modelName = current.model?.trim() || defaultModelFor(current.protocol);
    const sourceLabel =
      current.credentialSource === "provider"
        ? selectedProviderName(current.providerId) ?? t("settings.imageGen.source.providerUnset")
        : current.baseUrl?.trim() || t("settings.imageGen.source.customOfficial");
    return t("settings.imageGen.summaryLocal", {
      protocol: protocolName,
      model: modelName,
      source: sourceLabel,
    });
  };

  const rowStatus = (): { text: string; tone: "muted" | "warning" } => {
    const current = props.state();
    if (current.mode === "local") {
      if (current.credentialSource === "provider") {
        if (!current.providerId) {
          return { text: t("settings.imageGen.warnings.noProvider"), tone: "warning" };
        }
        if (props.providersLoaded() && !selectedProviderName(current.providerId)) {
          return { text: t("settings.imageGen.warnings.providerUnavailable"), tone: "warning" };
        }
      } else if (!current.baseUrl?.trim() && !current.hasApiKey) {
        return { text: t("settings.imageGen.warnings.noApiKey"), tone: "warning" };
      }
    }
    return { text: notice(), tone: "muted" };
  };

  const providerItems = () => {
    const items = [
      { value: NO_PROVIDER_SELECTED, title: t("settings.imageGen.providerPlaceholder") },
      ...props.callableProviders(),
    ];
    const saved = providerDraft();
    if (saved && !items.some((item) => item.value === saved)) {
      items.push({ value: saved, title: `${saved} (${t("settings.autoReview.unavailable")})` });
    }
    return items;
  };

  const keyPlaceholder = () => {
    const current = props.state();
    if (clearApiKey()) return t("settings.imageGen.keyCleared");
    if (current.hasApiKey && current.maskedApiKey) {
      return t("settings.imageGen.apiKeySavedPlaceholder", { masked: current.maskedApiKey });
    }
    return t("settings.imageGen.apiKeyPlaceholder");
  };

  const saveDialog = () => {
    const current = props.state();
    const patch: ImageGenPatch = {
      mode: current.mode,
      protocol: protocolDraft(),
      credentialSource: sourceDraft(),
      providerId: providerDraft().trim() || null,
      model: modelDraft().trim() || null,
      baseUrl: baseUrlDraft().trim() || null,
      apiKey: clearApiKey()
        ? ""
        : apiKeyInput().trim() !== ""
          ? apiKeyInput().trim()
          : null,
    };
    void props.onSave(patch).then(() => {
      dialogOpen.set(false);
      notice.set(t("settings.imageGen.saved"));
    });
  };

  return (
    <>
      <SettingGroup label={t("settings.imageGen.title")}>
        <SettingRow
          title={t("settings.imageGen.rowTitle")}
          description={summary()}
          status={rowStatus().text}
          statusTone={rowStatus().tone}
        >
          <View class="w-32">
            <SelectField
              accessibilityLabel={t("settings.imageGen.rowTitle")}
              testID="settings-image-gen-mode"
              value={props.state().mode}
              items={modeItems()}
              disabled={props.busy() || props.loading()}
              onChange={changeMode}
            />
          </View>
          <Button
            label={t("settings.imageGen.configure")}
            size="sm"
            testID="settings-image-gen-configure"
            disabled={props.busy() || props.loading()}
            onPress={openDialog}
          />
        </SettingRow>
      </SettingGroup>

      <Dialog
        open={dialogOpen()}
        title={t("settings.imageGen.dialogTitle")}
        size="lg"
        cancelLabel={t("common.cancel")}
        confirmLabel={t("settings.imageGen.save")}
        confirmTestID="image-gen-save"
        confirmLoading={props.busy()}
        confirmDisabled={props.busy()}
        onCancel={() => dialogOpen.set(false)}
        onConfirm={saveDialog}
      >
        <View class="gap-4">
          <RadioCardGroup label={t("settings.imageGen.protocolLabel")}>
            <RadioCard
              title={t("settings.imageGen.protocols.openaiImages.name")}
              description={t("settings.imageGen.protocols.openaiImages.hint")}
              checked={protocolDraft() === "openai-images"}
              testID="image-gen-protocol-openai-images"
              onSelect={() => protocolDraft.set("openai-images")}
            />
            <RadioCard
              title={t("settings.imageGen.protocols.gemini.name")}
              description={t("settings.imageGen.protocols.gemini.hint")}
              checked={protocolDraft() === "gemini"}
              testID="image-gen-protocol-gemini"
              onSelect={() => protocolDraft.set("gemini")}
            />
          </RadioCardGroup>

          <View class="gap-2 rounded-(--radius-lg) border border-border bg-card px-3.5 py-3">
            <View class="gap-1.5">
              <Text class="text-xs text-muted-foreground">{t("settings.imageGen.sourceLabel")}</Text>
              <ChoiceGroup
                label={t("settings.imageGen.sourceLabel")}
                value={sourceDraft()}
                options={[
                  {
                    value: "provider",
                    title: t("settings.imageGen.source.provider"),
                    testID: "image-gen-source-provider",
                  },
                  {
                    value: "custom",
                    title: t("settings.imageGen.source.custom"),
                    testID: "image-gen-source-custom",
                  },
                ]}
                onChange={(value) => sourceDraft.set(value as ImageGenCredentialSource)}
              />
            </View>

            <If when={sourceDraft() === "provider"}>
              <View class="gap-1.5 pt-1">
                <Text class="text-xs text-muted-foreground">{t("settings.imageGen.providerLabel")}</Text>
                <SelectField
                  accessibilityLabel={t("settings.imageGen.providerLabel")}
                  testID="image-gen-provider"
                  value={providerDraft() || NO_PROVIDER_SELECTED}
                  items={providerItems()}
                  onChange={(value) =>
                    providerDraft.set(value === NO_PROVIDER_SELECTED ? "" : value)
                  }
                />
              </View>
            </If>

            <If when={sourceDraft() === "custom"}>
              <View class="gap-2 pt-1">
                <View class="gap-1.5">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-xs text-muted-foreground">{t("settings.imageGen.apiKeyLabel")}</Text>
                    <If when={props.state().hasApiKey && !clearApiKey() && apiKeyInput() === ""}>
                      <Button
                        variant="ghost"
                        size="sm"
                        testID="image-gen-clear-key"
                        label={t("settings.imageGen.clearKey")}
                        onPress={() => clearApiKey.set(true)}
                      />
                    </If>
                  </View>
                  <SecretInput
                    value={apiKeyInput()}
                    placeholder={keyPlaceholder()}
                    accessibilityLabel={t("settings.imageGen.apiKeyLabel")}
                    testID="image-gen-api-key"
                    onChange={(value) => {
                      apiKeyInput.set(value);
                      clearApiKey.set(false);
                    }}
                  />
                </View>
                <Field
                  label={t("settings.imageGen.baseUrlLabel")}
                  value={baseUrlDraft()}
                  placeholder={
                    protocolDraft() === "gemini"
                      ? t("settings.imageGen.geminiBaseUrlPlaceholder")
                      : t("settings.imageGen.openaiBaseUrlPlaceholder")
                  }
                  testID="image-gen-base-url"
                  keyboardType="url"
                  onChange={baseUrlDraft.set}
                />
              </View>
            </If>

            <Field
              label={t("settings.imageGen.modelLabel")}
              value={modelDraft()}
              placeholder={defaultModelFor(protocolDraft())}
              testID="image-gen-model"
              onChange={modelDraft.set}
            />
          </View>
        </View>
      </Dialog>
    </>
  );
}

