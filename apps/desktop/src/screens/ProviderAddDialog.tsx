import { Scroll, Text, View, effect, signal } from "nsh";
import { t } from "nsh/i18n";
import type {
  DetectionView,
  FetchedModelView,
  ModelDetectionView,
  ProtocolKind,
  ProviderCreateResult,
  ProviderModelView,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { Chip } from "../ui/Chip";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { FieldInput, SearchField, SecretInput } from "../ui/Field";
import { InspectorRow } from "../ui/FormRow";
import { GroupHeading } from "../ui/GroupHeading";
import { Icon } from "../ui/Icon";
import { LetterMark } from "../ui/LetterMark";
import { ContextMenu, Menu, MenuItem, MenuSeparator } from "../ui/Menu";
import { copyText } from "../ui/Record";
import { SectionReveal, StatusBadge } from "../ui/Surface";
import { configureReflowLayout, controlMotion } from "../ui/motion";
import { ModelSettingsDialog } from "./ModelSettingsDialog";
import { protocolOptions, protocolTitle } from "./ProviderDetail";
import { groupModels, modelLabel, prefixOf } from "./providerModelGroups";
import { respellUrl, typedIds, urlHint } from "./providerForm";
import { useAppServices } from "./services";

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

type CandidateTest =
  | { status: "testing" }
  | { status: "ok"; ms: number }
  | { status: "error"; error: string };

const shortProtocolTitle = (protocol: ProtocolKind): string => {
  if (protocol === "openai-responses") return t("providers.protocolShort.openaiResponses");
  if (protocol === "anthropic") return t("providers.protocolShort.anthropic");
  if (protocol === "gemini") return t("providers.protocolShort.gemini");
  if (protocol === "system-one") return t("providers.protocolShort.systemOne");
  return t("providers.protocolShort.openaiChat");
};

const formatContext = (tokens: number | null | undefined): string => {
  if (!tokens) return "";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
  if (tokens >= 1_000) {
    const thousands = tokens / 1_000;
    return `${Number.isInteger(thousands) ? thousands : thousands.toFixed(1)}k`;
  }
  return String(tokens);
};

function DetectionLine(props: { item: () => DetectionView }) {
  const item = () => props.item();
  const detail = () => {
    if (item().ok) return `${item().status ?? 200} · ${item().ms}ms`;
    if (item().status) return `${item().status} · ${item().error}`;
    return item().error;
  };
  return (
    <View class="flex-row items-center gap-2.5 py-1">
      <View
        class={`size-5 shrink-0 items-center justify-center rounded-full ${
          item().ok ? "bg-success/10" : "bg-warning/10"
        }`}
      >
        <Icon
          name={item().ok ? "check" : "x"}
          size="xs"
          tone={item().ok ? "success" : "warning"}
        />
      </View>
      <Text class="w-40 shrink-0 text-xs font-medium text-foreground">
        {protocolTitle(item().protocol)}
      </Text>
      <Text class="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
        {item().base || "—"}
      </Text>
      <Text
        class={`shrink-0 font-mono text-xs tabular-nums ${
          item().ok ? "text-success" : "text-warning"
        }`}
      >
        {detail()}
      </Text>
    </View>
  );
}

export function ProviderAddDialog(props: {
  open: boolean;
  busy: () => boolean;
  onBusy: (busy: boolean) => void;
  onCancel: () => void;
  onCreated: (created: ProviderCreateResult) => void;
}) {
  const { providers: catalog } = useAppServices();
  const name = signal("");
  const baseUrl = signal("");
  const protocol = signal<ProtocolKind>("openai-chat");
  const keySecret = signal("");
  const modelsText = signal("");
  const detectModel = signal("");
  const formError = signal<string | null>(null);
  const detecting = signal(false);
  const detectingEach = signal(false);
  const fetching = signal(false);
  const detectResults = signal<DetectionView[]>([]);
  const modelGrid = signal<ModelDetectionView[]>([]);
  const fetchedModels = signal<FetchedModelView[]>([]);
  const fetchSearch = signal("");
  const fetchNote = signal<string | null>(null);
  const iconFromHost = signal(false);
  const discardOpen = signal(false);
  const candidateDrafts = signal<Record<string, ProviderModelView>>({});
  const candidateTests = signal<Record<string, CandidateTest>>({});
  const settingsOpen = signal(false);
  const settingsId = signal<string | null>(null);

  const dirty = () => Boolean(
    name().trim()
      || baseUrl().trim()
      || keySecret().trim()
      || modelsText().trim()
      || detectModel().trim()
      || Object.keys(candidateDrafts()).length > 0,
  );

  const reset = () => {
    name.set("");
    baseUrl.set("");
    protocol.set("openai-chat");
    keySecret.set("");
    modelsText.set("");
    detectModel.set("");
    formError.set(null);
    detecting.set(false);
    detectingEach.set(false);
    fetching.set(false);
    detectResults.set([]);
    modelGrid.set([]);
    fetchedModels.set([]);
    fetchSearch.set("");
    fetchNote.set(null);
    iconFromHost.set(false);
    discardOpen.set(false);
    candidateDrafts.set({});
    candidateTests.set({});
    settingsOpen.set(false);
    settingsId.set(null);
  };

  const requestClose = () => {
    if (discardOpen()) return;
    if (dirty()) {
      discardOpen.set(true);
      return;
    }
    props.onCancel();
  };

  const discard = () => {
    discardOpen.set(false);
    props.onCancel();
  };

  let wasOpen = false;
  effect(() => {
    const open = props.open;
    if (open && !wasOpen) reset();
    wasOpen = open;
  });

  const mark = () => {
    if (iconFromHost()) {
      try {
        return new URL(respellUrl(baseUrl(), protocol()) || `https://${baseUrl()}`).host;
      } catch {
        return name();
      }
    }
    return name();
  };

  const hasMarkSource = () =>
    Boolean(name().trim() || (iconFromHost() && baseUrl().trim()));

  const endpointPreview = () => {
    const url = baseUrl().trim();
    if (!url) return urlHint(protocol());
    return respellUrl(url, protocol()) || url;
  };

  const switchProtocol = (next: ProtocolKind) => {
    if (next === protocol()) return;
    const current = baseUrl().trim();
    if (current) baseUrl.set(respellUrl(current, next));
    protocol.set(next);
  };

  const runDetect = async (each: boolean) => {
    const url = baseUrl().trim();
    if (!url || props.busy()) return;
    const ids = typedIds(modelsText());
    if (each && ids.length === 0) {
      formError.set(t("providers.add.detectNeedModels"));
      return;
    }
    props.onBusy(true);
    if (each) detectingEach.set(true);
    else detecting.set(true);
    formError.set(null);
    detectResults.set([]);
    modelGrid.set([]);
    try {
      if (each) {
        const reply = await catalog.detectModels(
          url,
          keySecret().trim(),
          JSON.stringify(ids),
        );
        detectResults.set(reply.results);
        modelGrid.set(reply.models);
      } else {
        const results = await catalog.detectProtocols(
          url,
          keySecret().trim(),
          detectModel().trim(),
          JSON.stringify(ids),
        );
        detectResults.set(results);
      }
    } catch (cause) {
      formError.set(errorText(cause));
    } finally {
      detecting.set(false);
      detectingEach.set(false);
      props.onBusy(false);
    }
  };

  const okDetectCount = () => detectResults().filter((item) => item.ok).length;

  const useDetected = () => {
    const ok = detectResults().filter((item) => item.ok);
    if (ok.length === 0) return;
    const current = ok.find((item) => item.protocol === protocol()) ?? ok[0];
    if (!current) return;
    protocol.set(current.protocol);
    if (current.base) baseUrl.set(current.base);
  };

  const fetchCatalog = async () => {
    const url = baseUrl().trim();
    if (!url || props.busy()) return;
    props.onBusy(true);
    fetching.set(true);
    formError.set(null);
    fetchNote.set(null);
    fetchSearch.set("");
    try {
      const list = await catalog.previewModels(url, protocol(), keySecret().trim());
      fetchedModels.set(list);
      fetchNote.set(list.length === 0 ? t("providers.add.fetchEmpty") : null);
    } catch (cause) {
      fetchedModels.set([]);
      formError.set(errorText(cause));
    } finally {
      fetching.set(false);
      props.onBusy(false);
    }
  };

  const toggleFetched = (id: string) => {
    const ids = typedIds(modelsText());
    modelsText.set(
      (ids.includes(id) ? ids.filter((item) => item !== id) : [...ids, id]).join(", "),
    );
  };

  // What a fetched candidate would be added as; the model settings dialog
  // edits this draft, and the menu's image switch writes it too. Every field
  // the `/models` response advertised is pre-filled here, so adding a model
  // keeps its window, price, reasoning depths, image support and protocol
  // instead of resetting them to blanks.
  const candidateBase = (id: string): ProviderModelView => {
    const listed = fetchedModels().find((item) => item.id === id);
    const override =
      listed?.protocol && listed.protocol !== protocol() ? listed.protocol : null;
    return {
      id,
      displayName: listed?.displayName || id,
      protocol: override,
      images: listed?.images ?? false,
      maxOutputTokens: listed?.maxOutputTokens ?? null,
      contextWindow: listed?.contextWindow ?? null,
      price: listed?.price ?? null,
      efforts: listed?.efforts ?? null,
      fast: listed?.fast ?? true,
      callIdPolicy: "preserve",
      systemPrompt: null,
      headers: [],
      enabled: true,
    };
  };

  const candidateModel = (id: string): ProviderModelView =>
    candidateDrafts()[id] ?? candidateBase(id);

  const setCandidateModel = (next: ProviderModelView) => {
    candidateDrafts.update((prev) => {
      const draft = { ...prev };
      if (JSON.stringify(next) === JSON.stringify(candidateBase(next.id))) {
        delete draft[next.id];
      } else {
        draft[next.id] = next;
      }
      return draft;
    });
  };

  const removeCandidateDraft = (id: string) => {
    candidateDrafts.update((prev) => {
      const draft = { ...prev };
      delete draft[id];
      return draft;
    });
  };

  const candidateTestLabel = (id: string) => {
    const result = candidateTests()[id];
    if (!result) return "";
    if (result.status === "testing") return t("providers.models.test.testing");
    if (result.status === "ok") {
      return t("providers.models.test.ok", { ms: String(result.ms) });
    }
    return t("providers.models.test.failed");
  };

  const candidateTestTone = (id: string): "neutral" | "success" | "warning" => {
    const result = candidateTests()[id];
    if (!result || result.status === "testing") return "neutral";
    return result.status === "ok" ? "success" : "warning";
  };

  const candidateTestTip = (id: string) => {
    const result = candidateTests()[id];
    return result?.status === "error" ? result.error : undefined;
  };

  const runCandidateTest = async (id: string) => {
    const url = baseUrl().trim();
    if (!url || props.busy() || candidateTests()[id]?.status === "testing") return;
    candidateTests.update((prev) => ({ ...prev, [id]: { status: "testing" } }));
    try {
      const result = await catalog.testPreviewModel(
        url,
        keySecret().trim(),
        candidateModel(id).protocol ?? protocol(),
        id,
      );
      candidateTests.update((prev) => ({
        ...prev,
        [id]: result.ok
          ? { status: "ok", ms: result.ms }
          : { status: "error", error: result.error || t("providers.models.test.failed") },
      }));
    } catch (cause) {
      candidateTests.update((prev) => ({
        ...prev,
        [id]: { status: "error", error: errorText(cause) },
      }));
    }
  };

  const copyCandidate = async (id: string) => {
    try {
      await copyText(id);
    } catch (cause) {
      formError.set(errorText(cause));
    }
  };

  const toggleCandidateImages = (id: string) => {
    const model = candidateModel(id);
    setCandidateModel({ ...model, images: !model.images });
  };

  const openCandidateSettings = (id: string) => {
    settingsId.set(id);
    settingsOpen.set(true);
  };

  const candidateSettings = () => {
    const id = settingsId();
    return id ? candidateModel(id) : null;
  };

  const fetchedIds = () => fetchedModels().map((item) => item.id);
  const filteredFetched = () => {
    const q = fetchSearch().trim().toLowerCase();
    const list = fetchedModels();
    if (!q) return list;
    return list.filter(
      (m) => m.id.toLowerCase().includes(q) || m.displayName.toLowerCase().includes(q),
    );
  };
  const groupedFetched = () => groupModels(filteredFetched());

  const chipLabel = (item: FetchedModelView) => {
    const label = modelLabel(item, prefixOf(item));
    const context = formatContext(item.contextWindow);
    return context ? `${label} · ${context}` : label;
  };

  const typedModelCount = () => typedIds(modelsText()).length;

  const pickedCount = () => {
    const ids = typedIds(modelsText());
    return fetchedIds().filter((id) => ids.includes(id)).length;
  };
  const allFetchedPicked = () => {
    const ids = typedIds(modelsText());
    const all = fetchedIds();
    return all.length > 0 && all.every((id) => ids.includes(id));
  };
  const noFetchedPicked = () => {
    const ids = typedIds(modelsText());
    return !fetchedIds().some((id) => ids.includes(id));
  };
  const selectAllFetched = () => {
    const ids = typedIds(modelsText());
    const next = [...ids];
    for (const id of fetchedIds()) if (!next.includes(id)) next.push(id);
    modelsText.set(next.join(", "));
  };
  const selectNoneFetched = () => {
    const all = new Set(fetchedIds());
    modelsText.set(typedIds(modelsText()).filter((id) => !all.has(id)).join(", "));
  };

  const allGroupPicked = (ids: string[]) => {
    const picked = typedIds(modelsText());
    return ids.length > 0 && ids.every((id) => picked.includes(id));
  };
  const selectGroupFetched = (ids: string[]) => {
    const next = typedIds(modelsText());
    for (const id of ids) if (!next.includes(id)) next.push(id);
    modelsText.set(next.join(", "));
  };
  const selectNoneGroupFetched = (ids: string[]) => {
    const drop = new Set(ids);
    modelsText.set(typedIds(modelsText()).filter((id) => !drop.has(id)).join(", "));
  };
  const toggleGroupFetched = (ids: string[]) => {
    if (allGroupPicked(ids)) selectNoneGroupFetched(ids);
    else selectGroupFetched(ids);
  };

  const formReady = () => Boolean(name().trim() && baseUrl().trim());
  const canSubmit = () => !props.busy() && !discardOpen() && formReady();

  const statusDotClass = () => {
    if (!formReady()) return "bg-muted-foreground/40";
    return keySecret().trim() ? "bg-success" : "bg-primary";
  };

  const footerStatusText = () => {
    if (!formReady()) return t("providers.add.statusIncomplete");
    if (!keySecret().trim()) return t("providers.add.statusReadyNoKey");
    return t("providers.add.statusReady");
  };

  const submit = async () => {
    if (!canSubmit()) return;
    const nextName = name().trim();
    const nextUrl = baseUrl().trim();
    if (!nextName || !nextUrl) return;
    props.onBusy(true);
    formError.set(null);
    try {
      const created = await catalog.createProvider(
        nextName,
        nextUrl,
        protocol(),
        null,
        keySecret().trim() || null,
      );
      const ids = typedIds(modelsText());
      if (ids.length > 0) {
        const snapshot = await catalog.addModels(
          created.providerId,
          JSON.stringify(ids.map((id) => candidateModel(id))),
        );
        props.onCreated({ providerId: created.providerId, snapshot });
      } else {
        props.onCreated(created);
      }
    } catch (cause) {
      formError.set(errorText(cause));
      props.onBusy(false);
    }
  };

  return (
    <>
      <Dialog
        open={props.open}
        title={t("providers.add.title")}
        size="sheet"
        closeOnEscape={!dirty() && !discardOpen()}
        closeOnBackdropPress={!dirty() && !discardOpen()}
        onCancel={requestClose}
      >
        <View class="min-h-0 flex-1">
          {/* Pinned identity header matching ProviderDetail inspector sheet */}
          <View class="shrink-0 gap-2.5 border-b border-border/60 bg-popover px-6 py-4">
            <View class="flex-row items-center gap-3">
              <Menu
                trigger={
                  <View
                    testID="provider-add-icon-trigger"
                    accessibilityLabel={t("providers.add.icon.get")}
                    class={`shrink-0 rounded-(--radius) ${controlMotion} hover:opacity-85 active:scale-95 focus-visible:ring-2 focus-visible:ring-ring`}
                  >
                    <If when={hasMarkSource()}>
                      <LetterMark name={mark()} size={36} />
                    </If>
                    <If when={!hasMarkSource()}>
                      <View class="size-9 items-center justify-center rounded-(--radius) border border-primary/25 bg-primary/10">
                        <Icon name="box" size="lg" tone="primary" />
                      </View>
                    </If>
                  </View>
                }
              >
                <MenuItem onSelect={() => iconFromHost.set(true)}>
                  <View class="flex-row items-center gap-2 py-0.5">
                    <View class="size-4 shrink-0 items-center justify-center">
                      <If when={iconFromHost()}>
                        <Icon name="check" size="sm" tone="primary" />
                      </If>
                    </View>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm text-popover-foreground">
                        {t("providers.add.icon.automatic")}
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {t("providers.add.icon.automaticHint")}
                      </Text>
                    </View>
                  </View>
                </MenuItem>
                <MenuItem onSelect={() => iconFromHost.set(false)}>
                  <View class="flex-row items-center gap-2 py-0.5">
                    <View class="size-4 shrink-0 items-center justify-center">
                      <If when={!iconFromHost()}>
                        <Icon name="check" size="sm" tone="primary" />
                      </If>
                    </View>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm text-popover-foreground">
                        {t("providers.add.icon.letter")}
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {t("providers.add.icon.letterHint")}
                      </Text>
                    </View>
                  </View>
                </MenuItem>
              </Menu>
              <View class="min-w-0 flex-1 gap-0.5">
                <View class="flex-row items-center gap-2">
                  <Text role="header" class="truncate text-base font-semibold text-foreground">
                    {t("providers.add.title")}
                  </Text>
                  <If when={name().trim().length > 0}>
                    <StatusBadge label={name().trim()} />
                  </If>
                </View>
                <View class="flex-row items-center gap-2">
                  <View class={`size-1.5 shrink-0 rounded-full ${statusDotClass()}`} />
                  <Text class="min-w-0 truncate font-mono text-xs text-muted-foreground">
                    {endpointPreview()}
                  </Text>
                  <Text class="shrink-0 text-xs text-muted-foreground/60">·</Text>
                  <Text class="shrink-0 text-xs text-muted-foreground">
                    {protocolTitle(protocol())}
                  </Text>
                  <If when={typedModelCount() > 0}>
                    <Text class="shrink-0 text-xs text-muted-foreground/60">·</Text>
                    <Text class="shrink-0 tabular-nums text-xs text-muted-foreground">
                      {t("providers.row.modelCount", { count: String(typedModelCount()) })}
                    </Text>
                  </If>
                </View>
              </View>
            </View>

            <If when={formError()}>
              <View class="rounded-(--radius) border border-warning/30 bg-warning/10 px-3 py-2">
                <Text role="alert" class="text-xs text-warning">{formError()}</Text>
              </View>
            </If>
          </View>

          {/* Recessed scroll well with grouped bg-card sections */}
          <Scroll class="min-h-0 flex-1 bg-background" contentClass="grow gap-5 px-6 py-5">
            {/* Section 1: Basic settings & credentials */}
            <View class="gap-2">
              <Text role="header" class="px-1 text-xs font-medium text-muted-foreground">
                {t("providers.detail.basicTitle")}
              </Text>
              <View class="rounded-(--radius-lg) border border-border/60 bg-card px-4">
                <InspectorRow label={t("providers.fields.name")} first>
                  <FieldInput
                    value={name()}
                    placeholder={t("providers.fields.namePlaceholder")}
                    testID="provider-add-name"
                    accessibilityLabel={t("providers.fields.name")}
                    onChange={(value) => name.set(value)}
                  />
                </InspectorRow>
                <InspectorRow
                  label={t("providers.fields.protocol")}
                  align={protocol() === "system-one" ? "start" : "center"}
                >
                  <View class="gap-1.5">
                    <ChoiceGroup
                      label={t("providers.fields.protocol")}
                      value={protocol()}
                      options={protocolOptions()}
                      disabled={props.busy()}
                      onChange={(value) => switchProtocol(value as ProtocolKind)}
                    />
                    <If when={protocol() === "system-one"}>
                      <Text class="text-xs text-muted-foreground">
                        {t("providers.add.systemOneHint")}
                      </Text>
                    </If>
                  </View>
                </InspectorRow>
                <InspectorRow label={t("providers.fields.baseUrl")}>
                  <FieldInput
                    mono
                    keyboardType="url"
                    value={baseUrl()}
                    placeholder={urlHint(protocol())}
                    testID="provider-add-base-url"
                    accessibilityLabel={t("providers.fields.baseUrl")}
                    onChange={(value) => baseUrl.set(value)}
                  />
                </InspectorRow>
                <InspectorRow label={t("providers.fields.apiKey")}>
                  <SecretInput
                    value={keySecret()}
                    placeholder={t("providers.fields.apiKeyPlaceholder")}
                    testID="provider-add-key-secret"
                    disabled={props.busy()}
                    accessibilityLabel={t("providers.fields.apiKey")}
                    onChange={(value) => keySecret.set(value)}
                  />
                </InspectorRow>
              </View>
            </View>

            {/* Section 2: Protocol probe (placed after URL & credentials) */}
            <View class="gap-2">
              <View class="flex-row items-center justify-between gap-3 px-1">
                <Text role="header" class="shrink-0 text-xs font-medium text-muted-foreground">
                  {t("providers.add.probeTitle")}
                </Text>
                <Text class="min-w-0 truncate text-xs text-muted-foreground/75">
                  {t("providers.add.probeHint")}
                </Text>
              </View>
              <View class="rounded-(--radius-lg) border border-border/60 bg-card px-4">
                <InspectorRow label={t("providers.add.probeModelLabel")} first>
                  <View class="flex-row items-center gap-2">
                    <View class="min-w-0 flex-1">
                      <FieldInput
                        mono
                        value={detectModel()}
                        placeholder={t("providers.add.detectModel")}
                        testID="provider-add-detect-model"
                        accessibilityLabel={t("providers.add.detectModel")}
                        onChange={(value) => detectModel.set(value)}
                      />
                    </View>
                    <Button
                      variant="secondary"
                      size="sm"
                      accessibilityLabel={
                        detecting() ? t("providers.add.detecting") : t("providers.add.detect")
                      }
                      testID="provider-add-detect"
                      loading={detecting()}
                      disabled={props.busy() || !baseUrl().trim()}
                      onPress={() => void runDetect(false)}
                    >
                      <If when={!detecting()}>
                        <Icon name="zap" size="xs" tone="muted" />
                      </If>
                      <Text class="text-xs">
                        {detecting() ? t("providers.add.detecting") : t("providers.add.detect")}
                      </Text>
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      label={
                        detectingEach()
                          ? t("providers.add.detecting")
                          : t("providers.add.detectEach")
                      }
                      testID="provider-add-detect-each"
                      loading={detectingEach()}
                      disabled={props.busy() || !baseUrl().trim()}
                      onPress={() => void runDetect(true)}
                    />
                  </View>
                </InspectorRow>

                <If when={detectResults().length > 0}>
                  <SectionReveal class="gap-1 border-t border-border/50 py-3">
                    <View class="flex-row items-center justify-between gap-2 pb-1">
                      <Text class="text-xs tabular-nums text-muted-foreground">
                        {t("providers.add.detectSummary", {
                          ok: String(okDetectCount()),
                          total: String(detectResults().length),
                        })}
                      </Text>
                      <If when={okDetectCount() > 0}>
                        <Button
                          variant="secondary"
                          size="sm"
                          label={t("providers.add.useDetected")}
                          testID="provider-add-use-detected"
                          onPress={useDetected}
                        />
                      </If>
                    </View>
                    <Each of={detectResults()} key={(item) => item.protocol}>
                      {(item) => <DetectionLine item={item} />}
                    </Each>
                  </SectionReveal>
                </If>

                <If when={modelGrid().length > 0}>
                  <SectionReveal class="gap-0.5 border-t border-border/50 py-3">
                    <View class="flex-row items-center gap-2 pb-1">
                      <Text class="min-w-0 flex-1 text-xs font-medium text-muted-foreground">
                        {t("providers.add.modelsInputLabel")}
                      </Text>
                      <Each of={modelGrid()[0]?.results ?? []} key={(col) => col.protocol}>
                        {(col) => (
                          <Text class="w-20 shrink-0 text-center text-xs font-medium text-muted-foreground">
                            {shortProtocolTitle(col().protocol)}
                          </Text>
                        )}
                      </Each>
                    </View>
                    <Each of={modelGrid()} key={(item) => item.model}>
                      {(row) => (
                        <View class="flex-row items-center gap-2 border-t border-border/40 py-1.5">
                          <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">
                            {row().model}
                          </Text>
                          <Each of={row().results} key={(item) => item.protocol}>
                            {(cell) => (
                              <View
                                class="w-20 shrink-0 items-center justify-center"
                                tooltip={cell().ok ? undefined : cell().error || undefined}
                              >
                                <If when={cell().ok}>
                                  <View class="flex-row items-center gap-1 rounded-full bg-success/10 px-2 py-0.5">
                                    <Icon name="check" size="xs" tone="success" />
                                    <Text class="font-mono text-[11px] tabular-nums text-success">
                                      {`${cell().ms}ms`}
                                    </Text>
                                  </View>
                                </If>
                                <If when={!cell().ok}>
                                  <View class="size-5 items-center justify-center rounded-full bg-muted">
                                    <Icon name="x" size="xs" tone="muted" />
                                  </View>
                                </If>
                              </View>
                            )}
                          </Each>
                        </View>
                      )}
                    </Each>
                  </SectionReveal>
                </If>
              </View>
            </View>

            {/* Section 3: Model catalog */}
            <View class="gap-2">
              <View class="flex-row items-center justify-between gap-3 px-1">
                <View class="min-w-0 flex-1 flex-row items-center gap-2">
                  <Text role="header" class="shrink-0 text-xs font-medium text-muted-foreground">
                    {t("providers.models.title")}
                  </Text>
                  <If when={fetchedModels().length > 0}>
                    <Text class="tabular-nums text-xs text-muted-foreground/80">
                      {t("providers.add.fetchPicked", {
                        n: String(pickedCount()),
                        all: String(fetchedModels().length),
                      })}
                    </Text>
                  </If>
                  <If when={fetchedModels().length === 0 && typedModelCount() > 0}>
                    <Text class="tabular-nums text-xs text-muted-foreground/80">
                      {t("providers.row.modelCount", { count: String(typedModelCount()) })}
                    </Text>
                  </If>
                </View>
                <If when={fetchedModels().length > 0}>
                  <View class="shrink-0 flex-row items-center gap-1">
                    <Button
                      variant="ghost"
                      size="sm"
                      label={t("providers.add.selectAll")}
                      testID="provider-add-select-all"
                      disabled={props.busy() || allFetchedPicked()}
                      onPress={selectAllFetched}
                    />
                    <Button
                      variant="ghost"
                      size="sm"
                      label={t("providers.add.selectNone")}
                      testID="provider-add-select-none"
                      disabled={props.busy() || noFetchedPicked()}
                      onPress={selectNoneFetched}
                    />
                  </View>
                </If>
              </View>

              <View class="rounded-(--radius-lg) border border-border/60 bg-card px-4">
                <InspectorRow label={t("providers.add.modelsInputLabel")} first>
                  <View class="flex-row items-center gap-2">
                    <View class="min-w-0 flex-1">
                      <FieldInput
                        mono
                        value={modelsText()}
                        placeholder={t("providers.add.modelsPlaceholder")}
                        testID="provider-add-models"
                        accessibilityLabel={t("providers.models.title")}
                        onChange={(value) => modelsText.set(value)}
                      />
                    </View>
                    <Button
                      variant="secondary"
                      size="sm"
                      accessibilityLabel={
                        fetching()
                          ? t("providers.models.fetching")
                          : t("providers.add.fetchModels")
                      }
                      testID="provider-add-fetch-models"
                      loading={fetching()}
                      disabled={props.busy() || !baseUrl().trim()}
                      onPress={() => void fetchCatalog()}
                    >
                      <If when={!fetching()}>
                        <Icon name="refresh" size="xs" tone="muted" />
                      </If>
                      <Text class="text-xs">
                        {fetching()
                          ? t("providers.models.fetching")
                          : t("providers.add.fetchModels")}
                      </Text>
                    </Button>
                  </View>
                </InspectorRow>

                <If when={fetchNote()}>
                  <View class="border-t border-border/50 py-2.5">
                    <Text class="text-xs text-muted-foreground">{fetchNote()}</Text>
                  </View>
                </If>

                <If when={fetchedModels().length === 0 && !fetchNote()}>
                  <View class="flex-row items-center gap-2 border-t border-border/50 py-2.5">
                    <Icon name="info" size="xs" tone="muted" />
                    <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
                      {t("providers.add.modelsHint")}
                    </Text>
                  </View>
                </If>

                <If when={fetchedModels().length > 0}>
                  <SectionReveal class="gap-3.5 border-t border-border/50 py-3.5">
                    <If when={fetchedModels().length > 8}>
                      <SearchField
                        value={fetchSearch()}
                        placeholder={t("providers.models.fetchDialog.search")}
                        accessibilityLabel={t("providers.models.fetchDialog.search")}
                        testID="provider-add-fetch-search"
                        onChange={(value) => {
                          configureReflowLayout(220);
                          fetchSearch.set(value);
                        }}
                      />
                    </If>
                    <If when={groupedFetched().length === 0}>
                      <Text class="py-2 text-center text-xs text-muted-foreground">
                        {t("providers.models.fetchDialog.empty")}
                      </Text>
                    </If>
                    <View class="flex-row flex-wrap items-start gap-4">
                      <Each of={groupedFetched()} key={(group) => group.prefix || "other"}>
                        {(group) => (
                          <View class="min-w-0 max-w-full gap-2">
                            <GroupHeading
                              label={group().prefix || t("providers.group.other")}
                              all={allGroupPicked(group().models.map((item) => item.id))}
                              disabled={props.busy()}
                              accessibilityLabel={t("providers.add.groupToggle", {
                                group: group().prefix || t("providers.group.other"),
                              })}
                              testID={`provider-add-group-toggle-${group().prefix || "other"}`}
                              onPress={() =>
                                toggleGroupFetched(group().models.map((item) => item.id))
                              }
                            />
                            <View class="flex-row flex-wrap gap-1.5">
                              <Each of={group().models} key={(item) => item.id}>
                                {(item) => (
                                  <View class="flex-row items-center gap-1">
                                    <ContextMenu
                                      disabled={props.busy()}
                                      trigger={
                                        <Chip
                                          label={chipLabel(item())}
                                          selected={typedIds(modelsText()).includes(item().id)}
                                          disabled={props.busy()}
                                          testID={`provider-add-fetch-chip-${item().id}`}
                                          onPress={() => toggleFetched(item().id)}
                                        />
                                      }
                                    >
                                      <MenuItem
                                        disabled={
                                          props.busy()
                                          || !baseUrl().trim()
                                          || candidateTests()[item().id]?.status === "testing"
                                        }
                                        tooltip={
                                          !baseUrl().trim()
                                            ? t("providers.add.testNeedsUrl")
                                            : undefined
                                        }
                                        onSelect={() => void runCandidateTest(item().id)}
                                      >
                                        <Text class="text-sm text-popover-foreground">
                                          {t("providers.models.menu.test")}
                                        </Text>
                                      </MenuItem>
                                      <MenuItem
                                        disabled={props.busy()}
                                        onSelect={() => void copyCandidate(item().id)}
                                      >
                                        <Text class="text-sm text-popover-foreground">
                                          {t("providers.models.menu.copy")}
                                        </Text>
                                      </MenuItem>
                                      <MenuSeparator />
                                      <MenuItem
                                        disabled={props.busy()}
                                        onSelect={() => toggleCandidateImages(item().id)}
                                      >
                                        <Text class="text-sm text-popover-foreground">
                                          {candidateModel(item().id).images
                                            ? t("providers.models.menu.imageOff")
                                            : t("providers.models.menu.imageOn")}
                                        </Text>
                                      </MenuItem>
                                      <MenuSeparator />
                                      <MenuItem
                                        disabled={props.busy()}
                                        onSelect={() => openCandidateSettings(item().id)}
                                      >
                                        <Text class="text-sm text-popover-foreground">
                                          {t("providers.models.menu.settings")}
                                        </Text>
                                      </MenuItem>
                                    </ContextMenu>
                                    <If when={candidateTests()[item().id]}>
                                      <View tooltip={candidateTestTip(item().id)}>
                                        <StatusBadge
                                          label={candidateTestLabel(item().id)}
                                          tone={candidateTestTone(item().id)}
                                        />
                                      </View>
                                    </If>
                                  </View>
                                )}
                              </Each>
                            </View>
                          </View>
                        )}
                      </Each>
                    </View>
                  </SectionReveal>
                </If>
              </View>
            </View>
          </Scroll>

          {/* Pinned sticky footer */}
          <View class="shrink-0 flex-row items-center justify-between gap-3 border-t border-border/60 bg-popover px-6 py-3">
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <View class={`size-1.5 shrink-0 rounded-full ${statusDotClass()}`} />
              <Text class="truncate text-xs text-muted-foreground">{footerStatusText()}</Text>
            </View>
            <View class="shrink-0 flex-row items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                label={t("common.cancel")}
                testID="provider-add-cancel"
                onPress={requestClose}
              />
              <Button
                variant="primary"
                size="sm"
                label={t("providers.add.submit")}
                testID="provider-add-submit"
                loading={props.busy()}
                disabled={!canSubmit()}
                onPress={() => void submit()}
              />
            </View>
          </View>
        </View>
      </Dialog>

      <ModelSettingsDialog
        open={settingsOpen()}
        model={candidateSettings}
        busy={props.busy}
        onCancel={() => settingsOpen.set(false)}
        onRestore={() => {
          const id = settingsId();
          if (id) removeCandidateDraft(id);
        }}
        onSave={(next) => {
          setCandidateModel(next);
          settingsOpen.set(false);
        }}
      />

      <Dialog
        open={discardOpen()}
        title={t("providers.add.discard.title")}
        description={t("providers.add.discard.body")}
        cancelLabel={t("common.cancel")}
        cancelTestID="provider-add-discard-cancel"
        confirmLabel={t("providers.add.discard.confirm")}
        confirmTestID="provider-add-discard"
        onCancel={() => discardOpen.set(false)}
        onConfirm={discard}
      />
    </>
  );
}
