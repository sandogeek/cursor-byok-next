import { Input } from "nsh/base";
import { Text, View, effect, signal } from "nsh";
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
import { GroupHeading } from "../ui/GroupHeading";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { fieldInputClass, SecretInput } from "../ui/Field";
import { FormRow } from "../ui/FormRow";
import { Icon } from "../ui/Icon";
import { LetterMark } from "../ui/LetterMark";
import { ContextMenu, Menu, MenuItem, MenuSeparator } from "../ui/Menu";
import { copyText } from "../ui/Record";
import { StatusBadge } from "../ui/Surface";
import { colorMotion } from "../ui/motion";
import { ModelSettingsDialog } from "./ModelSettingsDialog";
import { protocolOptions, protocolTitle, type CustomProvidersCatalog } from "./ProviderDetail";
import { groupModels } from "./providerModelGroups";
import { respellUrl, typedIds, urlHint } from "./providerForm";

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

type CandidateTest =
  | { status: "testing" }
  | { status: "ok"; ms: number }
  | { status: "error"; error: string };

function DetectionLine(props: { item: () => DetectionView }) {
  const item = () => props.item();
  const detail = () => {
    if (item().ok) return `${item().status ?? 200} · ${item().ms}ms`;
    if (item().status) return `${item().status} · ${item().error}`;
    return item().error;
  };
  return (
    <View class="flex-row items-center gap-2">
      <Text class="w-28 shrink-0 text-xs text-foreground">{protocolTitle(item().protocol)}</Text>
      <Text class="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
        {item().base || "—"}
      </Text>
      <Text class={`shrink-0 text-xs ${item().ok ? "text-success" : "text-warning"}`}>
        {detail()}
      </Text>
    </View>
  );
}

export function ProviderAddDialog(props: {
  open: boolean;
  busy: () => boolean;
  catalog: CustomProvidersCatalog;
  hasLocalMagpie?: () => boolean;
  onBusy: (busy: boolean) => void;
  onCancel: () => void;
  onCreated: (created: ProviderCreateResult) => void;
}) {
  const kind = signal<"custom" | "local-magpie">("custom");
  const name = signal("");
  const baseUrl = signal("");
  const protocol = signal<ProtocolKind>("openai-chat");
  const keySecret = signal("");
  const modelsText = signal("");
  const detectModel = signal("");
  const magpieConfigDir = signal("");
  const magpieCacheDir = signal("");
  const formError = signal<string | null>(null);
  const detecting = signal(false);
  const detectingEach = signal(false);
  const fetching = signal(false);
  const detectResults = signal<DetectionView[]>([]);
  const modelGrid = signal<ModelDetectionView[]>([]);
  const fetchedModels = signal<FetchedModelView[]>([]);
  const fetchNote = signal<string | null>(null);
  const iconFromHost = signal(false);
  const discardOpen = signal(false);
  const candidateDrafts = signal<Record<string, ProviderModelView>>({});
  const candidateTests = signal<Record<string, CandidateTest>>({});
  const settingsOpen = signal(false);
  const settingsId = signal<string | null>(null);

  const isLocalMagpie = () => kind() === "local-magpie";
  const localMagpieExists = () => Boolean(props.hasLocalMagpie?.());

  const dirty = () => {
    if (isLocalMagpie()) {
      return Boolean(
        (name().trim() && name().trim() !== "Local Magpie") ||
          magpieConfigDir().trim() ||
          magpieCacheDir().trim(),
      );
    }
    return Boolean(
      name().trim()
        || baseUrl().trim()
        || keySecret().trim()
        || modelsText().trim()
        || detectModel().trim()
        || Object.keys(candidateDrafts()).length > 0,
    );
  };

  const reset = () => {
    kind.set("custom");
    name.set("");
    baseUrl.set("");
    protocol.set("openai-chat");
    keySecret.set("");
    modelsText.set("");
    detectModel.set("");
    magpieConfigDir.set("");
    magpieCacheDir.set("");
    formError.set(null);
    detecting.set(false);
    detectingEach.set(false);
    fetching.set(false);
    detectResults.set([]);
    modelGrid.set([]);
    fetchedModels.set([]);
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
        const reply = await props.catalog.detectModels(
          url,
          keySecret().trim(),
          JSON.stringify(ids),
        );
        detectResults.set(reply.results);
        modelGrid.set(reply.models);
      } else {
        const results = await props.catalog.detectProtocols(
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
    try {
      const list = await props.catalog.previewModels(url, protocol(), keySecret().trim());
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
      const result = await props.catalog.testPreviewModel(
        url,
        keySecret().trim(),
        protocol(),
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
  const groupedFetched = () => groupModels(fetchedModels());

  const contextLabel = (tokens: number | null | undefined) => {
    if (!tokens) return "";
    if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
    if (tokens >= 1_000) {
      const thousands = tokens / 1_000;
      return `${Number.isInteger(thousands) ? thousands : thousands.toFixed(1)}k`;
    }
    return String(tokens);
  };

  const chipLabel = (item: FetchedModelView) => {
    const name = item.displayName || item.id;
    const context = contextLabel(item.contextWindow);
    return context ? `${name} · ${context}` : name;
  };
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

  const canSubmit = () => {
    if (props.busy() || discardOpen()) return false;
    if (isLocalMagpie()) return !localMagpieExists();
    return Boolean(name().trim() && baseUrl().trim());
  };

  const submit = async () => {
    if (!canSubmit()) return;
    if (isLocalMagpie()) {
      props.onBusy(true);
      formError.set(null);
      try {
        const created = await props.catalog.createLocalMagpie(
          name().trim() || null,
          magpieConfigDir().trim() || null,
          magpieCacheDir().trim() || null,
        );
        props.onCreated(created);
      } catch (cause) {
        formError.set(errorText(cause));
        props.onBusy(false);
      }
      return;
    }
    const nextName = name().trim();
    const nextUrl = baseUrl().trim();
    if (!nextName || !nextUrl) return;
    props.onBusy(true);
    formError.set(null);
    try {
      const created = await props.catalog.createProvider(
        nextName,
        nextUrl,
        protocol(),
        null,
        keySecret().trim() || null,
      );
      const ids = typedIds(modelsText());
      if (ids.length > 0) {
        const snapshot = await props.catalog.addModels(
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

  const kindOptions = () => [
    {
      value: "custom",
      title: t("providers.add.kind.custom"),
      testID: "provider-add-kind-custom",
    },
    {
      value: "local-magpie",
      title: t("providers.add.kind.localMagpie"),
      testID: "provider-add-kind-local-magpie",
    },
  ];

  const selectKind = (next: string) => {
    const target = next === "local-magpie" ? "local-magpie" : "custom";
    if (target === kind()) return;
    kind.set(target);
    formError.set(null);
    if (target === "local-magpie" && !name().trim()) {
      name.set("Local Magpie");
    } else if (target === "custom" && name().trim() === "Local Magpie") {
      name.set("");
    }
  };

  return (
    <>
      <Dialog
        open={props.open}
        title={t("providers.add.title")}
        titleIcon="box"
        size="xl"
        cancelLabel={t("common.cancel")}
        cancelTestID="provider-add-cancel"
        confirmLabel={t("providers.add.submit")}
        confirmTestID="provider-add-submit"
        confirmLoading={props.busy()}
        confirmDisabled={!canSubmit()}
        closeOnEscape={!dirty() && !discardOpen()}
        closeOnBackdropPress={!dirty() && !discardOpen()}
        onCancel={requestClose}
        onConfirm={() => void submit()}
      >
      <FormRow label={t("providers.add.kind.label")}>
        <ChoiceGroup
          label={t("providers.add.kind.label")}
          value={kind()}
          options={kindOptions()}
          disabled={props.busy()}
          onChange={selectKind}
        />
      </FormRow>

      <FormRow label={t("providers.fields.name")}>
        <Input
          value={name()}
          placeholder={
            isLocalMagpie() ? "Local Magpie" : t("providers.fields.namePlaceholder")
          }
          testID="provider-add-name"
          autoCorrect={false}
          autoCapitalize="none"
          accessibilityLabel={t("providers.fields.name")}
          onChange={({ value }) => name.set(value)}
          class={fieldInputClass()}
        />
      </FormRow>

      <If when={isLocalMagpie()}>
        <FormRow label={t("providers.localMagpie.badge")}>
          <Text class="text-xs leading-5 text-muted-foreground">
            {t("providers.localMagpie.addHint")}
          </Text>
          <If when={localMagpieExists()}>
            <Text role="alert" class="text-xs text-warning">
              {t("providers.localMagpie.alreadyExists")}
            </Text>
          </If>
        </FormRow>
        <FormRow label={t("providers.localMagpie.configDir")}>
          <Input
            value={magpieConfigDir()}
            placeholder={t("providers.localMagpie.configDirPlaceholder")}
            testID="provider-add-magpie-config-dir"
            autoCorrect={false}
            autoCapitalize="none"
            accessibilityLabel={t("providers.localMagpie.configDir")}
            onChange={({ value }) => magpieConfigDir.set(value)}
            class={fieldInputClass()}
          />
        </FormRow>
        <FormRow label={t("providers.localMagpie.cacheDir")}>
          <Input
            value={magpieCacheDir()}
            placeholder={t("providers.localMagpie.cacheDirPlaceholder")}
            testID="provider-add-magpie-cache-dir"
            autoCorrect={false}
            autoCapitalize="none"
            accessibilityLabel={t("providers.localMagpie.cacheDir")}
            onChange={({ value }) => magpieCacheDir.set(value)}
            class={fieldInputClass()}
          />
        </FormRow>
      </If>

      <If when={!isLocalMagpie()}>
      <FormRow label={t("providers.fields.baseUrl")}>
        <ChoiceGroup
          label={t("providers.fields.protocol")}
          value={protocol()}
          options={protocolOptions()}
          disabled={props.busy()}
          onChange={(value) => switchProtocol(value as ProtocolKind)}
        />
        <Input
          value={baseUrl()}
          placeholder={urlHint(protocol())}
          testID="provider-add-base-url"
          keyboardType="url"
          autoCorrect={false}
          autoCapitalize="none"
          accessibilityLabel={t("providers.fields.baseUrl")}
          onChange={({ value }) => baseUrl.set(value)}
          class={fieldInputClass()}
        />
        <View class="flex-row items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            label={detecting() ? t("providers.add.detecting") : t("providers.add.detect")}
            testID="provider-add-detect"
            loading={detecting()}
            disabled={props.busy() || !baseUrl().trim()}
            onPress={() => void runDetect(false)}
          />
          <Input
            value={detectModel()}
            placeholder={t("providers.add.detectModel")}
            testID="provider-add-detect-model"
            autoCorrect={false}
            autoCapitalize="none"
            accessibilityLabel={t("providers.add.detectModel")}
            onChange={({ value }) => detectModel.set(value)}
            class={`${fieldInputClass()} min-w-0 flex-1`}
          />
          <Button
            variant="secondary"
            size="sm"
            label={detectingEach() ? t("providers.add.detecting") : t("providers.add.detectEach")}
            testID="provider-add-detect-each"
            loading={detectingEach()}
            disabled={props.busy() || !baseUrl().trim()}
            onPress={() => void runDetect(true)}
          />
        </View>
        <If when={detectResults().length > 0}>
          <View class="gap-1.5 rounded-(--radius) border border-border bg-muted/40 px-2.5 py-2">
            <Each of={detectResults()} key={(item) => item.protocol}>
              {(item) => <DetectionLine item={item} />}
            </Each>
            <If when={detectResults().some((item) => item.ok)}>
              <Button
                variant="ghost"
                size="sm"
                label={t("providers.add.useDetected")}
                testID="provider-add-use-detected"
                onPress={useDetected}
              />
            </If>
          </View>
        </If>
        <If when={modelGrid().length > 0}>
          <View class="gap-1 rounded-(--radius) border border-border px-2.5 py-2">
            <Each of={modelGrid()} key={(item) => item.model}>
              {(row) => (
                <View class="flex-row items-center gap-2">
                  <Text class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">
                    {row().model}
                  </Text>
                  <Each of={row().results} key={(item) => item.protocol}>
                    {(cell) => (
                      <Text class={`w-16 shrink-0 text-center text-xs ${cell().ok ? "text-success" : "text-warning"}`}>
                        {cell().ok ? "✓" : "✗"}
                      </Text>
                    )}
                  </Each>
                </View>
              )}
            </Each>
          </View>
        </If>
      </FormRow>

      <FormRow label={t("providers.fields.apiKey")}>
        <SecretInput
          value={keySecret()}
          placeholder={t("providers.fields.apiKeyPlaceholder")}
          testID="provider-add-key-secret"
          disabled={props.busy()}
          accessibilityLabel={t("providers.fields.apiKey")}
          onChange={(value) => keySecret.set(value)}
        />
      </FormRow>

      <FormRow label={t("providers.add.icon.label")}>
        <View class="flex-row flex-wrap items-center gap-2.5">
          <LetterMark name={mark()} />
          <Menu
            trigger={
              <View
                accessibilityLabel={t("providers.add.icon.get")}
                class={`min-h-8 flex-row items-center gap-1 rounded-(--radius) px-2.5 ${colorMotion} hover:bg-muted`}
              >
                <Text class="text-xs text-muted-foreground">{t("providers.add.icon.get")}</Text>
                <Icon name="chevronDown" size="xs" tone="muted" />
              </View>
            }
          >
            <MenuItem onSelect={() => iconFromHost.set(true)}>
              <View class="gap-0.5 py-0.5">
                <Text class="text-sm text-popover-foreground">{t("providers.add.icon.automatic")}</Text>
                <Text class="text-xs text-muted-foreground">{t("providers.add.icon.automaticHint")}</Text>
              </View>
            </MenuItem>
            <MenuItem onSelect={() => iconFromHost.set(false)}>
              <View class="gap-0.5 py-0.5">
                <Text class="text-sm text-popover-foreground">{t("providers.add.icon.letter")}</Text>
                <Text class="text-xs text-muted-foreground">{t("providers.add.icon.letterHint")}</Text>
              </View>
            </MenuItem>
          </Menu>
        </View>
      </FormRow>

      <FormRow label={t("providers.models.title")}>
        <View class="flex-row items-center gap-2">
          <Input
            value={modelsText()}
            placeholder={t("providers.add.modelsPlaceholder")}
            testID="provider-add-models"
            autoCorrect={false}
            autoCapitalize="none"
            accessibilityLabel={t("providers.models.title")}
            onChange={({ value }) => modelsText.set(value)}
            class={`${fieldInputClass()} min-w-0 flex-1`}
          />
          <Button
            variant="secondary"
            size="sm"
            label={fetching() ? t("providers.models.fetching") : t("providers.add.fetchModels")}
            testID="provider-add-fetch-models"
            loading={fetching()}
            disabled={props.busy() || !baseUrl().trim()}
            onPress={() => void fetchCatalog()}
          />
        </View>
        <If when={fetchNote()}>
          <Text class="text-xs text-muted-foreground">{fetchNote()}</Text>
        </If>
        <If when={fetchedModels().length > 0}>
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs text-muted-foreground">
              {t("providers.add.fetchPicked", {
                n: String(pickedCount()),
                all: String(fetchedModels().length),
              })}
            </Text>
            <View class="flex-row items-center gap-1">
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
          </View>
          <View class="gap-3">
            <Each of={groupedFetched()} key={(group) => group.prefix || "other"}>
              {(group) => (
                <View class="gap-1.5">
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
                              tooltip={!baseUrl().trim() ? t("providers.add.testNeedsUrl") : undefined}
                              onSelect={() => void runCandidateTest(item().id)}
                            >
                              <Text class="text-sm text-popover-foreground">
                                {t("providers.models.menu.test")}
                              </Text>
                            </MenuItem>
                            <MenuItem disabled={props.busy()} onSelect={() => void copyCandidate(item().id)}>
                              <Text class="text-sm text-popover-foreground">
                                {t("providers.models.menu.copy")}
                              </Text>
                            </MenuItem>
                            <MenuSeparator />
                            <MenuItem disabled={props.busy()} onSelect={() => toggleCandidateImages(item().id)}>
                              <Text class="text-sm text-popover-foreground">
                                {candidateModel(item().id).images
                                  ? t("providers.models.menu.imageOff")
                                  : t("providers.models.menu.imageOn")}
                              </Text>
                            </MenuItem>
                            <MenuSeparator />
                            <MenuItem disabled={props.busy()} onSelect={() => openCandidateSettings(item().id)}>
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
        </If>
      </FormRow>
      </If>

      <If when={formError()}>
        <Text role="alert" class="text-xs text-warning">{formError()}</Text>
      </If>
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
