import { createMotion, effect, signal, Text, View } from "nsh";
import { Collapsible } from "nsh/base";
import { t } from "nsh/i18n";
import type {
  FetchProviderKind,
  GrokSearchProtocol,
  SearchProviderKind,
  SearchProviderView,
  WebToolMode,
  WebToolsPatch,
  WebToolsState,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { Field, SecretInput } from "../ui/Field";
import { RadioCard, RadioCardGroup } from "../ui/RadioCard";
import { SelectField } from "../ui/Select";
import { SettingGroup, SettingRow } from "../ui/SettingRow";
import { Switch } from "../ui/Switch";
import { Tabs } from "../ui/Tabs";
import { playDirectionalReveal } from "../ui/motion";

export interface WebToolsPreferences {
  snapshot(): Promise<WebToolsState>;
  update(patch: WebToolsPatch): Promise<WebToolsState>;
}

const FOLLOW_TURN_MODEL = "__follow_turn__";
const EFFORT_DEFAULT = "__default__";
const CANONICAL_EFFORTS = ["low", "medium", "high", "xhigh", "max"] as const;

const SEARCH_PROVIDER_ORDER: SearchProviderKind[] = [
  "byok-model",
  "duckduckgo",
  "andi",
  "grok",
  "exa",
  "tavily",
  "brave",
  "jina",
  "firecrawl",
];

const MAX_RESULT_CHOICES = [5, 10, 15, 20, 25];

export const defaultWebToolsState: WebToolsState = {
  searchMode: "local",
  searchProviders: [
    { kind: "byok-model", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "duckduckgo", enabled: true, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "andi", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "grok", enabled: false, hasApiKey: false, maskedApiKey: "", grokProtocol: "responses", grokXSearch: false },
    { kind: "exa", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "tavily", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "brave", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "jina", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    { kind: "firecrawl", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
  ],
  searchParallel: false,
  searchMaxResults: 10,
  fetchMode: "local",
  fetchProvider: "builtin",
  fetchAndiHasKey: false,
  fetchAndiMaskedKey: "",
  fetchJinaHasKey: false,
  fetchJinaMaskedKey: "",
  fetchFirecrawlHasKey: false,
  fetchFirecrawlMaskedKey: "",
};

function searchProviderMeta(kind: SearchProviderKind): {
  name: string;
  hint: string;
  needsKey: boolean;
  optionalKey: boolean;
  hasBaseUrl: boolean;
  baseUrlPlaceholder?: string;
} {
  switch (kind) {
    case "byok-model":
      return {
        name: t("settings.webTools.search.providers.byokModel.name"),
        hint: t("settings.webTools.search.providers.byokModel.hint"),
        needsKey: false,
        optionalKey: false,
        hasBaseUrl: false,
      };
    case "duckduckgo":
      return {
        name: t("settings.webTools.search.providers.duckduckgo.name"),
        hint: t("settings.webTools.search.providers.duckduckgo.hint"),
        needsKey: false,
        optionalKey: false,
        hasBaseUrl: false,
      };
    case "andi":
      return {
        name: t("settings.webTools.search.providers.andi.name"),
        hint: t("settings.webTools.search.providers.andi.hint"),
        needsKey: true,
        optionalKey: false,
        hasBaseUrl: true,
        baseUrlPlaceholder: t("settings.webTools.search.andiBaseUrlPlaceholder"),
      };
    case "grok":
      return {
        name: t("settings.webTools.search.providers.grok.name"),
        hint: t("settings.webTools.search.providers.grok.hint"),
        needsKey: true,
        optionalKey: false,
        hasBaseUrl: true,
        baseUrlPlaceholder: t("settings.webTools.search.grokBaseUrlPlaceholder"),
      };
    case "exa":
      return {
        name: t("settings.webTools.search.providers.exa.name"),
        hint: t("settings.webTools.search.providers.exa.hint"),
        needsKey: true,
        optionalKey: false,
        hasBaseUrl: false,
      };
    case "tavily":
      return {
        name: t("settings.webTools.search.providers.tavily.name"),
        hint: t("settings.webTools.search.providers.tavily.hint"),
        needsKey: true,
        optionalKey: false,
        hasBaseUrl: false,
      };
    case "brave":
      return {
        name: t("settings.webTools.search.providers.brave.name"),
        hint: t("settings.webTools.search.providers.brave.hint"),
        needsKey: true,
        optionalKey: false,
        hasBaseUrl: false,
      };
    case "jina":
      return {
        name: t("settings.webTools.search.providers.jina.name"),
        hint: t("settings.webTools.search.providers.jina.hint"),
        needsKey: false,
        optionalKey: true,
        hasBaseUrl: false,
      };
    case "firecrawl":
      return {
        name: t("settings.webTools.search.providers.firecrawl.name"),
        hint: t("settings.webTools.search.providers.firecrawl.hint"),
        needsKey: true,
        optionalKey: false,
        hasBaseUrl: true,
        baseUrlPlaceholder: t("settings.webTools.search.baseUrlPlaceholder"),
      };
  }
}

function fetchProviderName(kind: FetchProviderKind) {
  switch (kind) {
    case "builtin":
      return t("settings.webTools.fetch.providers.builtin.name");
    case "andi":
      return t("settings.webTools.fetch.providers.andi.name");
    case "jina":
      return t("settings.webTools.fetch.providers.jina.name");
    case "firecrawl":
      return t("settings.webTools.fetch.providers.firecrawl.name");
  }
}

function fetchProviderHint(kind: FetchProviderKind) {
  switch (kind) {
    case "builtin":
      return t("settings.webTools.fetch.providers.builtin.hint");
    case "andi":
      return t("settings.webTools.fetch.providers.andi.hint");
    case "jina":
      return t("settings.webTools.fetch.providers.jina.hint");
    case "firecrawl":
      return t("settings.webTools.fetch.providers.firecrawl.hint");
  }
}

function patchFromState(state: WebToolsState): WebToolsPatch {
  return {
    searchMode: state.searchMode,
    searchProviders: state.searchProviders.map((entry) => ({
      kind: entry.kind,
      enabled: entry.enabled,
      baseUrl: entry.baseUrl ?? null,
      modelId: entry.modelId ?? null,
      reasoningEffort: entry.reasoningEffort ?? null,
      grokProtocol: entry.grokProtocol ?? null,
      grokXSearch: entry.grokXSearch,
    })),
    searchParallel: state.searchParallel,
    searchMaxResults: state.searchMaxResults,
    fetchMode: state.fetchMode,
    fetchProvider: state.fetchProvider,
    fetchAndiBaseUrl: state.fetchAndiBaseUrl ?? null,
    fetchFirecrawlBaseUrl: state.fetchFirecrawlBaseUrl ?? null,
  };
}

interface SearchProviderDraft {
  kind: SearchProviderKind;
  enabled: boolean;
  hasApiKey: boolean;
  maskedApiKey: string;
  apiKeyInput: string;
  clearApiKey: boolean;
  baseUrl: string;
  modelId: string;
  reasoningEffort: string;
  grokProtocol: GrokSearchProtocol;
  grokXSearch: boolean;
}

export function WebToolsSettings(props: {
  state: () => WebToolsState;
  loading: () => boolean;
  busy: () => boolean;
  callableModels: () => { value: string; title: string; efforts?: string[] | null }[];
  staggerIndex?: number;
  onSave: (patch: WebToolsPatch) => Promise<void>;
}) {
  const dialogOpen = signal(false);
  const activeTab = signal<"search" | "fetch">("search");
  const notice = signal("");

  const searchDrafts = signal<SearchProviderDraft[]>([]);
  const parallelDraft = signal(false);
  const maxResultsDraft = signal("10");
  const fetchProviderDraft = signal<FetchProviderKind>("builtin");
  const fetchAndiHasKey = signal(false);
  const fetchAndiMaskedKey = signal("");
  const fetchAndiKeyInput = signal("");
  const fetchAndiClearKey = signal(false);
  const fetchAndiBaseUrl = signal("");
  const fetchJinaHasKey = signal(false);
  const fetchJinaMaskedKey = signal("");
  const fetchJinaKeyInput = signal("");
  const fetchJinaClearKey = signal(false);
  const fetchFirecrawlHasKey = signal(false);
  const fetchFirecrawlMaskedKey = signal("");
  const fetchFirecrawlKeyInput = signal("");
  const fetchFirecrawlClearKey = signal(false);
  const fetchFirecrawlBaseUrl = signal("");

  const syncDraftsFromState = (current: WebToolsState) => {
    const byKind = new Map<SearchProviderKind, SearchProviderView>(
      current.searchProviders.map((item) => [item.kind, item]),
    );
    searchDrafts.set(
      SEARCH_PROVIDER_ORDER.map((kind) => {
        const entry = byKind.get(kind);
        return {
          kind,
          enabled: entry?.enabled ?? kind === "duckduckgo",
          hasApiKey: entry?.hasApiKey ?? false,
          maskedApiKey: entry?.maskedApiKey ?? "",
          apiKeyInput: "",
          clearApiKey: false,
          baseUrl: entry?.baseUrl ?? "",
          modelId: entry?.modelId ?? "",
          reasoningEffort: entry?.reasoningEffort ?? "",
          grokProtocol: entry?.grokProtocol ?? "responses",
          grokXSearch: entry?.grokXSearch ?? false,
        };
      }),
    );
    parallelDraft.set(current.searchParallel);
    maxResultsDraft.set(String(current.searchMaxResults));
    fetchProviderDraft.set(current.fetchProvider);
    fetchAndiHasKey.set(current.fetchAndiHasKey);
    fetchAndiMaskedKey.set(current.fetchAndiMaskedKey);
    fetchAndiKeyInput.set("");
    fetchAndiClearKey.set(false);
    fetchAndiBaseUrl.set(current.fetchAndiBaseUrl ?? "");
    fetchJinaHasKey.set(current.fetchJinaHasKey);
    fetchJinaMaskedKey.set(current.fetchJinaMaskedKey);
    fetchJinaKeyInput.set("");
    fetchJinaClearKey.set(false);
    fetchFirecrawlHasKey.set(current.fetchFirecrawlHasKey);
    fetchFirecrawlMaskedKey.set(current.fetchFirecrawlMaskedKey);
    fetchFirecrawlKeyInput.set("");
    fetchFirecrawlClearKey.set(false);
    fetchFirecrawlBaseUrl.set(current.fetchFirecrawlBaseUrl ?? "");
  };

  effect(() => {
    if (dialogOpen()) return;
    syncDraftsFromState(props.state());
  });

  const openDialog = (tab: "search" | "fetch") => {
    notice.set("");
    syncDraftsFromState(props.state());
    activeTab.set(tab);
    dialogOpen.set(true);
  };

  const modeItems = () => [
    { value: "local", title: t("settings.webTools.mode.local") },
    { value: "upstream", title: t("settings.webTools.mode.upstream") },
  ];

  const changeSearchMode = (mode: string) => {
    const next = mode as WebToolMode;
    const current = props.state();
    if (next === current.searchMode) return;
    notice.set("");
    void props.onSave({ ...patchFromState(current), searchMode: next });
  };

  const changeFetchMode = (mode: string) => {
    const next = mode as WebToolMode;
    const current = props.state();
    if (next === current.fetchMode) return;
    notice.set("");
    void props.onSave({ ...patchFromState(current), fetchMode: next });
  };

  const searchSummary = () => {
    const current = props.state();
    if (current.searchMode === "upstream") {
      return t("settings.webTools.search.summaryUpstream");
    }
    const active = current.searchProviders
      .filter((entry) => entry.enabled)
      .map((entry) => searchProviderMeta(entry.kind).name);
    const names = active.length > 0 ? active.join(" + ") : searchProviderMeta("duckduckgo").name;
    const suffix = current.searchParallel && active.length > 1
      ? ` (${t("settings.webTools.search.parallelTag")})`
      : "";
    return `${t("settings.webTools.search.summaryLocal", { providers: `${names}${suffix}` })} · ${t("settings.webTools.search.maxResults", { count: String(current.searchMaxResults) })}`;
  };

  const fetchSummary = () => {
    const current = props.state();
    if (current.fetchMode === "upstream") {
      return t("settings.webTools.fetch.summaryUpstream");
    }
    return t("settings.webTools.fetch.summaryLocal", { provider: fetchProviderName(current.fetchProvider) });
  };

  const updateProviderDraft = (
    kind: SearchProviderKind,
    mutate: (draft: SearchProviderDraft) => SearchProviderDraft,
  ) => {
    searchDrafts.update((list) =>
      list.map((item) => (item.kind === kind ? mutate(item) : item)),
    );
  };

  const byokModelItems = () => [
    { value: FOLLOW_TURN_MODEL, title: t("settings.webTools.search.byokFollowTurn") },
    ...props.callableModels().map(({ value, title }) => ({ value, title })),
  ];

  const byokEffortTitle = (effort: string) => {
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
  };

  const byokAllowedEfforts = (modelId: string): string[] => {
    if (!modelId) return [...CANONICAL_EFFORTS];
    const found = props.callableModels().find((item) => item.value === modelId);
    return found?.efforts && found.efforts.length > 0 ? found.efforts : [...CANONICAL_EFFORTS];
  };

  const byokEffortItems = (modelId: string, savedEffort: string) => {
    const items = [
      { value: EFFORT_DEFAULT, title: t("settings.reasoningEffort.inlineDefault") },
      ...byokAllowedEfforts(modelId).map((effort) => ({
        value: effort,
        title: t("settings.reasoningEffort.inlineOption", { level: byokEffortTitle(effort) }),
      })),
    ];
    if (savedEffort && !items.some((item) => item.value === savedEffort)) {
      items.push({
        value: savedEffort,
        title: t("settings.reasoningEffort.inlineOption", { level: byokEffortTitle(savedEffort) }),
      });
    }
    return items;
  };

  const saveDialog = () => {
    const current = props.state();
    const patch: WebToolsPatch = {
      searchMode: current.searchMode,
      searchProviders: searchDrafts().map((draft) => ({
        kind: draft.kind,
        enabled: draft.enabled,
        apiKey: draft.clearApiKey
          ? ""
          : draft.apiKeyInput.trim() !== ""
            ? draft.apiKeyInput.trim()
            : null,
        baseUrl: draft.baseUrl.trim() || null,
        modelId: draft.kind === "byok-model" || draft.kind === "grok" ? (draft.modelId.trim() || null) : null,
        reasoningEffort: draft.kind === "byok-model" ? (draft.reasoningEffort.trim() || null) : null,
        grokProtocol: draft.kind === "grok" ? draft.grokProtocol : null,
        grokXSearch: draft.kind === "grok" ? draft.grokXSearch : null,
      })),
      searchParallel: parallelDraft(),
      searchMaxResults: Number(maxResultsDraft()) || 10,
      fetchMode: current.fetchMode,
      fetchProvider: fetchProviderDraft(),
      fetchAndiApiKey: fetchAndiClearKey()
        ? ""
        : fetchAndiKeyInput().trim() !== ""
          ? fetchAndiKeyInput().trim()
          : null,
      fetchAndiBaseUrl: fetchAndiBaseUrl().trim() || null,
      fetchJinaApiKey: fetchJinaClearKey()
        ? ""
        : fetchJinaKeyInput().trim() !== ""
          ? fetchJinaKeyInput().trim()
          : null,
      fetchFirecrawlApiKey: fetchFirecrawlClearKey()
        ? ""
        : fetchFirecrawlKeyInput().trim() !== ""
          ? fetchFirecrawlKeyInput().trim()
          : null,
      fetchFirecrawlBaseUrl: fetchFirecrawlBaseUrl().trim() || null,
    };
    void props.onSave(patch).then(() => {
      dialogOpen.set(false);
      notice.set(t("settings.webTools.saved"));
    });
  };

  const tabMotion = createMotion();
  const selectTab = (next: "search" | "fetch") => {
    const prev = activeTab();
    if (next === prev) return;
    activeTab.set(next);
    playDirectionalReveal(tabMotion, {
      axis: "x",
      direction: next === "fetch" ? 1 : -1,
      distance: 16,
      duration: 220,
    });
  };

  return (
    <>
      <SettingGroup label={t("settings.webTools.title")} icon="search" staggerIndex={props.staggerIndex}>
        <SettingRow
          title={t("settings.webTools.search.title")}
          description={searchSummary()}
          indicator={props.state().searchMode === "local" ? "active" : "off"}
          status={notice()}
          statusTone="muted"
        >
          <View class="w-36">
            <SelectField
              accessibilityLabel={t("settings.webTools.search.title")}
              testID="settings-web-search-mode"
              value={props.state().searchMode}
              items={modeItems()}
              muted={props.state().searchMode === "upstream"}
              disabled={props.busy() || props.loading()}
              onChange={changeSearchMode}
            />
          </View>
          <Button
            label={t("settings.webTools.configure")}
            size="sm"
            testID="settings-web-search-configure"
            disabled={props.busy() || props.loading()}
            onPress={() => openDialog("search")}
          />
        </SettingRow>
        <SettingRow
          title={t("settings.webTools.fetch.title")}
          description={fetchSummary()}
          indicator={props.state().fetchMode === "local" ? "active" : "off"}
          divided
        >
          <View class="w-36">
            <SelectField
              accessibilityLabel={t("settings.webTools.fetch.title")}
              testID="settings-web-fetch-mode"
              value={props.state().fetchMode}
              items={modeItems()}
              muted={props.state().fetchMode === "upstream"}
              disabled={props.busy() || props.loading()}
              onChange={changeFetchMode}
            />
          </View>
          <Button
            label={t("settings.webTools.configure")}
            size="sm"
            testID="settings-web-fetch-configure"
            disabled={props.busy() || props.loading()}
            onPress={() => openDialog("fetch")}
          />
        </SettingRow>
      </SettingGroup>

      <Dialog
        open={dialogOpen()}
        title={t("settings.webTools.dialogTitle")}
        size="xl"
        subHeader={() => (
          <Tabs
            label={t("settings.webTools.dialogTitle")}
            value={activeTab()}
            fullWidth
            items={[
              { value: "search", title: t("settings.webTools.tabs.search"), testID: "web-tools-tab-search" },
              { value: "fetch", title: t("settings.webTools.tabs.fetch"), testID: "web-tools-tab-fetch" },
            ]}
            onChange={(value) => selectTab(value as "search" | "fetch")}
          />
        )}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("settings.webTools.save")}
        confirmTestID="web-tools-save"
        confirmLoading={props.busy()}
        confirmDisabled={props.busy()}
        onCancel={() => dialogOpen.set(false)}
        onConfirm={saveDialog}
      >
        <View style={tabMotion.style}>
          <If when={activeTab() === "search"}>
            <View class="gap-2.5">
            <Each of={searchDrafts()} key={(item) => item.kind}>
              {(item) => {
                const meta = () => searchProviderMeta(item().kind);
                const showKeyInput = () => item().enabled && (meta().needsKey || meta().optionalKey);
                const hasDetails = () =>
                  item().enabled &&
                  (item().kind === "byok-model" || meta().needsKey || meta().optionalKey || meta().hasBaseUrl);
                const keyPlaceholder = () => {
                  if (item().clearApiKey) return t("settings.webTools.keyCleared");
                  if (item().hasApiKey && item().maskedApiKey) {
                    return t("settings.webTools.search.apiKeySavedPlaceholder", { masked: item().maskedApiKey });
                  }
                  return t("settings.webTools.search.apiKeyPlaceholder");
                };
                const tabMotion = createMotion();
  const selectTab = (next: "search" | "fetch") => {
    const prev = activeTab();
    if (next === prev) return;
    activeTab.set(next);
    playDirectionalReveal(tabMotion, {
      axis: "x",
      direction: next === "fetch" ? 1 : -1,
      distance: 16,
      duration: 220,
    });
  };

  return (
                  <View class="rounded-(--radius-lg) border border-border bg-card px-3.5 py-3">
                    <Collapsible
                      open={hasDetails()}
                      reveal
                      content={
                        <View class="mt-2.5 gap-2 border-t border-border/60 pt-2.5">
                          <If when={item().enabled && item().kind === "byok-model"}>
                            <View class="gap-1.5">
                              <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.byokModelLabel")}</Text>
                              <View class="flex-row items-center">
                                <View class="min-w-0 flex-1">
                                  <SelectField
                                    accessibilityLabel={t("settings.webTools.search.byokModelLabel")}
                                    testID="web-search-byok-model"
                                    value={item().modelId || FOLLOW_TURN_MODEL}
                                    items={byokModelItems()}
                                    muted={!item().modelId}
                                    joined="start"
                                    onChange={(value) => {
                                      const nextModelId = value === FOLLOW_TURN_MODEL ? "" : value;
                                      updateProviderDraft(item().kind, (draft) => {
                                        const allowed = byokAllowedEfforts(nextModelId);
                                        const keepEffort = draft.reasoningEffort && allowed.includes(draft.reasoningEffort);
                                        return {
                                          ...draft,
                                          modelId: nextModelId,
                                          reasoningEffort: keepEffort ? draft.reasoningEffort : "",
                                        };
                                      });
                                    }}
                                  />
                                </View>
                                <View class="w-32">
                                  <SelectField
                                    accessibilityLabel={t("settings.reasoningEffort.label")}
                                    testID="web-search-byok-effort"
                                    value={item().reasoningEffort || EFFORT_DEFAULT}
                                    items={byokEffortItems(item().modelId, item().reasoningEffort)}
                                    muted={!item().reasoningEffort}
                                    joined="end"
                                    onChange={(value) =>
                                      updateProviderDraft(item().kind, (draft) => ({
                                        ...draft,
                                        reasoningEffort: value === EFFORT_DEFAULT ? "" : value,
                                      }))
                                    }
                                  />
                                </View>
                              </View>
                            </View>
                          </If>
                          <If when={item().enabled && item().kind === "grok"}>
                            <View class="gap-1.5">
                              <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.grokProtocolLabel")}</Text>
                              <ChoiceGroup
                                label={t("settings.webTools.search.grokProtocolLabel")}
                                value={item().grokProtocol}
                                options={[
                                  {
                                    value: "responses",
                                    title: t("settings.webTools.search.grokProtocolResponses"),
                                    testID: "web-search-grok-protocol-responses",
                                  },
                                  {
                                    value: "chat-completions",
                                    title: t("settings.webTools.search.grokProtocolChat"),
                                    testID: "web-search-grok-protocol-chat-completions",
                                  },
                                ]}
                                onChange={(value) =>
                                  updateProviderDraft(item().kind, (draft) => ({
                                    ...draft,
                                    grokProtocol: value as GrokSearchProtocol,
                                  }))
                                }
                              />
                            </View>
                          </If>
                          <If when={showKeyInput()}>
                            <View class="gap-1.5">
                              <View class="flex-row items-center justify-between">
                                <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.apiKeyLabel")}</Text>
                                <If when={item().hasApiKey && !item().clearApiKey && item().apiKeyInput === ""}>
                                  <Button
                                    variant="ghost"
                                    size="sm"
                                    label={t("settings.webTools.clearKey")}
                                    onPress={() =>
                                      updateProviderDraft(item().kind, (draft) => ({ ...draft, clearApiKey: true }))
                                    }
                                  />
                                </If>
                              </View>
                              <SecretInput
                                value={item().apiKeyInput}
                                placeholder={keyPlaceholder()}
                                accessibilityLabel={`${meta().name} ${t("settings.webTools.search.apiKeyLabel")}`}
                                testID={`web-search-key-${item().kind}`}
                                onChange={(value) =>
                                  updateProviderDraft(item().kind, (draft) => ({
                                    ...draft,
                                    apiKeyInput: value,
                                    clearApiKey: false,
                                  }))
                                }
                              />
                            </View>
                          </If>
                          <If when={item().enabled && meta().hasBaseUrl}>
                            <Field
                              label={t("settings.webTools.search.baseUrlLabel")}
                              value={item().baseUrl}
                              placeholder={meta().baseUrlPlaceholder ?? t("settings.webTools.search.baseUrlPlaceholder")}
                              testID={`web-search-base-url-${item().kind}`}
                              keyboardType="url"
                              onChange={(value) =>
                                updateProviderDraft(item().kind, (draft) => ({ ...draft, baseUrl: value }))
                              }
                            />
                          </If>
                          <If when={item().enabled && item().kind === "grok"}>
                            <Field
                              label={t("settings.webTools.search.grokModelLabel")}
                              value={item().modelId}
                              placeholder={t("settings.webTools.search.grokModelPlaceholder")}
                              testID="web-search-grok-model"
                              onChange={(value) =>
                                updateProviderDraft(item().kind, (draft) => ({ ...draft, modelId: value }))
                              }
                            />
                            <If when={item().grokProtocol === "responses"}>
                              <View class="flex-row items-center justify-between gap-4 pt-1">
                                <View class="min-w-0 flex-1 gap-0.5">
                                  <Text class="text-sm text-foreground">{t("settings.webTools.search.grokXSearchLabel")}</Text>
                                  <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.grokXSearchHint")}</Text>
                                </View>
                                <Switch
                                  checked={item().grokXSearch}
                                  testID="web-search-grok-x-search"
                                  label={t("settings.webTools.search.grokXSearchLabel")}
                                  onChange={({ checked }) =>
                                    updateProviderDraft(item().kind, (draft) => ({ ...draft, grokXSearch: checked }))
                                  }
                                />
                              </View>
                            </If>
                          </If>
                        </View>
                      }
                    >
                      <View class="flex-row items-center justify-between gap-4">
                        <View class="min-w-0 flex-1 gap-0.5">
                          <Text class="text-sm text-foreground">{meta().name}</Text>
                          <Text class="text-xs text-muted-foreground">{meta().hint}</Text>
                        </View>
                        <Switch
                          checked={item().enabled}
                          testID={`web-search-provider-${item().kind}`}
                          label={meta().name}
                          onChange={({ checked }) =>
                            updateProviderDraft(item().kind, (draft) => ({ ...draft, enabled: checked }))
                          }
                        />
                      </View>
                    </Collapsible>
                  </View>
                );
              }}
            </Each>

            <View class="rounded-(--radius-lg) border border-border bg-card px-3.5 py-1">
              <SettingRow
                title={t("settings.webTools.search.parallel")}
                description={t("settings.webTools.search.parallelHint")}
              >
                <Switch
                  checked={parallelDraft()}
                  testID="web-search-parallel"
                  label={t("settings.webTools.search.parallel")}
                  onChange={({ checked }) => parallelDraft.set(checked)}
                />
              </SettingRow>
              <SettingRow title={t("settings.webTools.search.maxResultsLabel")}>
                <View class="w-24">
                  <SelectField
                    accessibilityLabel={t("settings.webTools.search.maxResultsLabel")}
                    testID="web-search-max-results"
                    value={maxResultsDraft()}
                    items={MAX_RESULT_CHOICES.map((count) => ({
                      value: String(count),
                      title: String(count),
                    }))}
                    onChange={maxResultsDraft.set}
                  />
                </View>
              </SettingRow>
            </View>
            </View>
          </If>

          <If when={activeTab() === "fetch"}>
            <View>
            <RadioCardGroup label={t("settings.webTools.fetch.providerLabel")}>
            <RadioCard
              title={fetchProviderName("builtin")}
              description={fetchProviderHint("builtin")}
              checked={fetchProviderDraft() === "builtin"}
              testID="web-fetch-provider-builtin"
              onSelect={() => fetchProviderDraft.set("builtin")}
            />
            <RadioCard
              title={fetchProviderName("andi")}
              description={fetchProviderHint("andi")}
              checked={fetchProviderDraft() === "andi"}
              testID="web-fetch-provider-andi"
              onSelect={() => fetchProviderDraft.set("andi")}
              renderDetails={() => (
                <View class="gap-2">
                  <View class="gap-1.5">
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.apiKeyLabel")}</Text>
                      <If when={fetchAndiHasKey() && !fetchAndiClearKey() && fetchAndiKeyInput() === ""}>
                        <Button
                          variant="ghost"
                          size="sm"
                          label={t("settings.webTools.clearKey")}
                          onPress={() => fetchAndiClearKey.set(true)}
                        />
                      </If>
                    </View>
                    <SecretInput
                      value={fetchAndiKeyInput()}
                      placeholder={
                        fetchAndiClearKey()
                          ? t("settings.webTools.keyCleared")
                          : fetchAndiHasKey() && fetchAndiMaskedKey()
                            ? t("settings.webTools.search.apiKeySavedPlaceholder", { masked: fetchAndiMaskedKey() })
                            : t("settings.webTools.search.apiKeyPlaceholder")
                      }
                      accessibilityLabel="Andi API Key"
                      testID="web-fetch-key-andi"
                      onChange={(value) => {
                        fetchAndiKeyInput.set(value);
                        fetchAndiClearKey.set(false);
                      }}
                    />
                  </View>
                  <Field
                    label={t("settings.webTools.search.baseUrlLabel")}
                    value={fetchAndiBaseUrl()}
                    placeholder={t("settings.webTools.search.andiBaseUrlPlaceholder")}
                    testID="web-fetch-base-url-andi"
                    keyboardType="url"
                    onChange={fetchAndiBaseUrl.set}
                  />
                </View>
              )}
            />
            <RadioCard
              title={fetchProviderName("jina")}
              description={fetchProviderHint("jina")}
              checked={fetchProviderDraft() === "jina"}
              testID="web-fetch-provider-jina"
              onSelect={() => fetchProviderDraft.set("jina")}
              renderDetails={() => (
                <View class="gap-1.5">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.apiKeyLabel")}</Text>
                    <If when={fetchJinaHasKey() && !fetchJinaClearKey() && fetchJinaKeyInput() === ""}>
                      <Button
                        variant="ghost"
                        size="sm"
                        label={t("settings.webTools.clearKey")}
                        onPress={() => fetchJinaClearKey.set(true)}
                      />
                    </If>
                  </View>
                  <SecretInput
                    value={fetchJinaKeyInput()}
                    placeholder={
                      fetchJinaClearKey()
                        ? t("settings.webTools.keyCleared")
                        : fetchJinaHasKey() && fetchJinaMaskedKey()
                          ? t("settings.webTools.search.apiKeySavedPlaceholder", { masked: fetchJinaMaskedKey() })
                          : t("settings.webTools.search.apiKeyPlaceholder")
                    }
                    accessibilityLabel="Jina API Key"
                    testID="web-fetch-key-jina"
                    onChange={(value) => {
                      fetchJinaKeyInput.set(value);
                      fetchJinaClearKey.set(false);
                    }}
                  />
                </View>
              )}
            />
            <RadioCard
              title={fetchProviderName("firecrawl")}
              description={fetchProviderHint("firecrawl")}
              checked={fetchProviderDraft() === "firecrawl"}
              testID="web-fetch-provider-firecrawl"
              onSelect={() => fetchProviderDraft.set("firecrawl")}
              renderDetails={() => (
                <View class="gap-2">
                  <View class="gap-1.5">
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("settings.webTools.search.apiKeyLabel")}</Text>
                      <If when={fetchFirecrawlHasKey() && !fetchFirecrawlClearKey() && fetchFirecrawlKeyInput() === ""}>
                        <Button
                          variant="ghost"
                          size="sm"
                          label={t("settings.webTools.clearKey")}
                          onPress={() => fetchFirecrawlClearKey.set(true)}
                        />
                      </If>
                    </View>
                    <SecretInput
                      value={fetchFirecrawlKeyInput()}
                      placeholder={
                        fetchFirecrawlClearKey()
                          ? t("settings.webTools.keyCleared")
                          : fetchFirecrawlHasKey() && fetchFirecrawlMaskedKey()
                            ? t("settings.webTools.search.apiKeySavedPlaceholder", { masked: fetchFirecrawlMaskedKey() })
                            : t("settings.webTools.search.apiKeyPlaceholder")
                      }
                      accessibilityLabel="Firecrawl API Key"
                      testID="web-fetch-key-firecrawl"
                      onChange={(value) => {
                        fetchFirecrawlKeyInput.set(value);
                        fetchFirecrawlClearKey.set(false);
                      }}
                    />
                  </View>
                  <Field
                    label={t("settings.webTools.search.baseUrlLabel")}
                    value={fetchFirecrawlBaseUrl()}
                    placeholder={t("settings.webTools.search.baseUrlPlaceholder")}
                    keyboardType="url"
                    onChange={fetchFirecrawlBaseUrl.set}
                  />
                </View>
              )}
            />
            </RadioCardGroup>
            </View>
          </If>
        </View>
      </Dialog>
    </>
  );
}
