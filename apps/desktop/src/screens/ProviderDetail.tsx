import { Scroll, Text, View, effect, signal } from "nsh";
import { Button as BaseButton, type SelectItem } from "nsh/base";
import { t } from "nsh/i18n";
import type {
  CustomProviderView,
  DetectModelsView,
  DetectionView,
  FetchedModelView,
  ProtocolKind,
  ProviderCreateResult,
  ProviderKeyView,
  ProviderModelView,
  ProvidersSnapshot,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { Chip } from "../ui/Chip";
import { GroupHeading } from "../ui/GroupHeading";
import { Dialog } from "../ui/Dialog";
import { Field, SearchField, DirField } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { ContextMenu, MenuItem, MenuSeparator } from "../ui/Menu";
import { NumberField } from "../ui/NumberField";
import { copyText } from "../ui/Record";
import { PageScroll } from "../ui/ScrollArea";
import { SelectField } from "../ui/Select";
import { StatusBadge, Surface } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { ModelSettingsDialog } from "./ModelSettingsDialog";
import { groupModels, modelLabel } from "./providerModelGroups";

export interface CustomProvidersCatalog {
  snapshot(): Promise<ProvidersSnapshot>;
  createProvider(
    name: string,
    baseUrl: string,
    protocol: ProtocolKind,
    initialKeyLabel?: string | null,
    initialKeySecret?: string | null,
  ): Promise<ProviderCreateResult>;
  updateProvider(
    providerId: string,
    name: string,
    baseUrl: string,
    protocol: ProtocolKind,
  ): Promise<ProvidersSnapshot>;
  updateLocalMagpie(
    providerId: string,
    name: string,
    configDir?: string | null,
    cacheDir?: string | null,
  ): Promise<ProvidersSnapshot>;
  syncLocalMagpie(): Promise<ProvidersSnapshot>;
  setProviderEnabled(providerId: string, enabled: boolean): Promise<ProvidersSnapshot>;
  deleteProvider(providerId: string): Promise<ProvidersSnapshot>;
  addKey(providerId: string, label: string, secret: string): Promise<ProvidersSnapshot>;
  updateKey(
    providerId: string,
    keyId: string,
    label: string,
    secret?: string | null,
  ): Promise<ProvidersSnapshot>;
  setKeyEnabled(providerId: string, keyId: string, enabled: boolean): Promise<ProvidersSnapshot>;
  removeKey(providerId: string, keyId: string): Promise<ProvidersSnapshot>;
  addModels(providerId: string, modelsJson: string): Promise<ProvidersSnapshot>;
  updateModels(providerId: string, updatesJson: string): Promise<ProvidersSnapshot>;
  setModelEnabled(
    providerId: string,
    modelId: string,
    enabled: boolean,
  ): Promise<ProvidersSnapshot>;
  setModelsEnabled(
    providerId: string,
    modelIdsJson: string,
    enabled: boolean,
  ): Promise<ProvidersSnapshot>;
  removeModel(providerId: string, modelId: string): Promise<ProvidersSnapshot>;
  testModel(providerId: string, modelId: string): Promise<DetectionView>;
  fetchModels(providerId: string): Promise<FetchedModelView[]>;
  previewModels(baseUrl: string, protocol: ProtocolKind, apiKey: string): Promise<FetchedModelView[]>;
  testPreviewModel(
    baseUrl: string,
    apiKey: string,
    protocol: ProtocolKind,
    model: string,
  ): Promise<DetectionView>;
  detectProtocols(
    baseUrl: string,
    apiKey: string,
    model: string,
    pickedJson: string,
  ): Promise<DetectionView[]>;
  detectModels(
    baseUrl: string,
    apiKey: string,
    modelsJson: string,
  ): Promise<DetectModelsView>;
}

type ModalState =
  | null
  | { kind: "delete" }
  | { kind: "addKey" }
  | { kind: "fetchModels" }
  | { kind: "addModel" }
  | { kind: "discard" };

type ModelTest =
  | { status: "testing" }
  | { status: "ok"; ms: number }
  | { status: "error"; error: string };

const INHERIT_PROTOCOL = "inherit";

export const protocolOptions = (): SelectItem[] => [
  { value: "openai-chat", title: t("providers.protocol.openaiChat") },
  { value: "openai-responses", title: t("providers.protocol.openaiResponses") },
  { value: "anthropic", title: t("providers.protocol.anthropic") },
  { value: "gemini", title: t("providers.protocol.gemini") },
  { value: "system-one", title: t("providers.protocol.systemOne") },
];

export const protocolTitle = (protocol: ProtocolKind): string => {
  if (protocol === "openai-responses") return t("providers.protocol.openaiResponses");
  if (protocol === "anthropic") return t("providers.protocol.anthropic");
  if (protocol === "gemini") return t("providers.protocol.gemini");
  if (protocol === "system-one") return t("providers.protocol.systemOne");
  return t("providers.protocol.openaiChat");
};

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

/** A model's context window as `1.0M` / `128k` / `900`. */
const formatContext = (tokens: number | null | undefined): string => {
  if (!tokens) return "";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
  if (tokens >= 1_000) {
    const thousands = tokens / 1_000;
    return `${Number.isInteger(thousands) ? thousands : thousands.toFixed(1)}k`;
  }
  return String(tokens);
};

function KeyRow(props: {
  keyItem: () => ProviderKeyView;
  masked: () => boolean;
  busy: () => boolean;
  onToggle: (enabled: boolean) => void;
  onRemove: () => void;
}) {
  const key = () => props.keyItem();
  const title = () => key().label.trim() || t("providers.row.defaultKey");
  return (
    <View class="flex-row items-center justify-between gap-3 border-t border-border/60 py-2.5">
      <View class="min-w-0 flex-1 gap-0.5">
        <Text class="truncate text-sm text-foreground">{title()}</Text>
        <Text class="truncate font-mono text-xs text-muted-foreground">
          {props.masked() ? t("providers.mask.hidden") : key().maskedSecret}
        </Text>
      </View>
      <View class="shrink-0 flex-row items-center gap-2">
        <Switch
          checked={key().enabled}
          label={t("providers.keys.toggle", { label: title() })}
          testID={`provider-key-switch-${key().id}`}
          disabled={props.busy()}
          onChange={(ev) => props.onToggle(ev.checked)}
        />
        <Button
          variant="ghost"
          size="sm"
          accessibilityLabel={`${t("providers.keys.remove")} ${title()}`}
          testID={`provider-key-remove-${key().id}`}
          disabled={props.busy()}
          onPress={props.onRemove}
        >
          <Icon name="trash" size="sm" tone="muted" />
        </Button>
      </View>
    </View>
  );
}

function ModelChip(props: {
  model: () => ProviderModelView;
  groupPrefix: () => string;
  draft: () => boolean;
  readOnly?: () => boolean;
  busy: () => boolean;
  testing: () => boolean;
  testResult: () => ModelTest | null;
  onToggle: (enabled: boolean) => void;
  onEdit: () => void;
  onRemove: () => void;
  onTest: () => void;
  onCopy: () => void;
  onToggleImages: () => void;
}) {
  const m = () => props.model();
  const readOnly = () => Boolean(props.readOnly?.());
  const label = () => modelLabel(m(), props.groupPrefix());
  const context = () => formatContext(m().contextWindow);
  const testLabel = () => {
    const result = props.testResult();
    if (!result) return "";
    if (result.status === "testing") return t("providers.models.test.testing");
    if (result.status === "ok") {
      return t("providers.models.test.ok", { ms: String(result.ms) });
    }
    return t("providers.models.test.failed");
  };
  const testTone = () => {
    const result = props.testResult();
    if (!result || result.status === "testing") return "text-muted-foreground";
    return result.status === "ok" ? "text-success" : "text-warning";
  };
  const testTip = () => {
    const result = props.testResult();
    return result?.status === "error" ? result.error : undefined;
  };
  const hasBadges = () =>
    Boolean(context()) || props.draft() || Boolean(props.testResult());
  return (
    <ContextMenu
      disabled={props.busy()}
      trigger={
        <Chip
          label={label()}
          selected={m().enabled}
          faded={!m().enabled}
          strong
          disabled={props.busy()}
          testID={`provider-model-row-${m().id}`}
          accessibilityLabel={
            readOnly() ? label() : t("providers.models.toggle", { name: label() })
          }
          onPress={() => {
            if (!readOnly()) props.onToggle(!m().enabled);
          }}
        >
          <If when={hasBadges()}>
            <View class="flex-row items-center gap-1.5">
              <If when={context()}>
                <Text class="shrink-0 rounded-full border border-border px-1.5 py-px font-mono text-[10px] text-muted-foreground">
                  {context()}
                </Text>
              </If>
              <If when={props.draft()}>
                <Text class="shrink-0 text-[10px] text-warning">
                  {t("providers.models.draft.unsaved")}
                </Text>
              </If>
              <If when={props.testResult()}>
                <View tooltip={testTip()}>
                  <Text class={`shrink-0 text-[10px] ${testTone()}`}>{testLabel()}</Text>
                </View>
              </If>
            </View>
          </If>
        </Chip>
      }
    >
      <MenuItem
        disabled={props.testing() || props.busy()}
        tooltip={
          props.testing() ? t("providers.models.test.testing") : undefined
        }
        onSelect={props.onTest}
      >
        <Text class="text-sm text-popover-foreground">
          {t("providers.models.menu.test")}
        </Text>
      </MenuItem>
      <MenuItem disabled={props.busy()} onSelect={props.onCopy}>
        <Text class="text-sm text-popover-foreground">
          {t("providers.models.menu.copy")}
        </Text>
      </MenuItem>
      <If when={!readOnly()}>
        <MenuSeparator />
        <MenuItem disabled={props.busy()} onSelect={props.onToggleImages}>
          <Text class="text-sm text-popover-foreground">
            {m().images
              ? t("providers.models.menu.imageOff")
              : t("providers.models.menu.imageOn")}
          </Text>
        </MenuItem>
        <MenuSeparator />
        <MenuItem disabled={props.busy()} onSelect={props.onEdit}>
          <Text class="text-sm text-popover-foreground">
            {t("providers.models.menu.settings")}
          </Text>
        </MenuItem>
        <MenuSeparator />
        <MenuItem disabled={props.busy()} onSelect={props.onRemove}>
          <Text class="text-sm text-warning">
            {t("providers.models.menu.remove")}
          </Text>
        </MenuItem>
      </If>
    </ContextMenu>
  );
}

export function ProviderDetail(props: {
  provider: () => CustomProviderView;
  catalog: CustomProvidersCatalog;
  masked: () => boolean;
  onSnapshot: (snapshot: ProvidersSnapshot) => void;
  onClose: () => void;
  /** Opens the native folder picker; `null` when the user cancels. */
  pickDirectory: () => Promise<string | null>;
  /** A counter the host dialog bumps when its close control is pressed. The
   * dirty check runs through the same path as closing the detail. */
  closeTick?: () => number;
}) {
  const name = signal(props.provider().name);
  const baseUrl = signal(props.provider().baseUrl);
  const protocol = signal<ProtocolKind>(props.provider().protocol);
  const magpieConfigDir = signal("");
  const magpieCacheDir = signal("");
  const syncingMagpie = signal(false);
  const saving = signal(false);
  const saved = signal(false);
  const busy = signal(false);
  const actionError = signal<string | null>(null);
  const modal = signal<ModalState>(null);
  const modalError = signal<string | null>(null);
  const draftModels = signal<Record<string, ProviderModelView>>({});
  const showAllModels = signal(false);
  const modelTests = signal<Record<string, ModelTest>>({});
  const settingsOpen = signal(false);
  const settingsId = signal<string | null>(null);

  // Add-key dialog form
  const keyLabel = signal("");
  const keySecret = signal("");

  // Fetch-models dialog state
  const fetchingModels = signal(false);
  const fetchedModels = signal<FetchedModelView[]>([]);
  const fetchSearch = signal("");
  const pickedIds = signal<string[]>([]);

  // Add/edit-model dialog form
  const modelId = signal("");
  const modelDisplayName = signal("");
  const modelProtocol = signal<string>(INHERIT_PROTOCOL);
  const modelImages = signal(false);
  const modelMaxTokens = signal("");

  let lastSyncedStamp = "";
  let lastSyncedProvider = "";
  effect(() => {
    const p = props.provider();
    if (p.id !== lastSyncedProvider) {
      lastSyncedProvider = p.id;
      // Drafts and test results belong to the provider they were staged on.
      draftModels.set({});
      modelTests.set({});
      magpieConfigDir.set("");
      magpieCacheDir.set("");
      showAllModels.set(false);
      settingsOpen.set(false);
      settingsId.set(null);
    }
    const stamp = `${p.id}|${p.name}|${p.baseUrl}|${p.protocol}`;
    if (stamp !== lastSyncedStamp) {
      lastSyncedStamp = stamp;
      name.set(p.name);
      baseUrl.set(p.baseUrl);
      protocol.set(p.protocol);
    }
  });

  const isLocalMagpie = () => props.provider().kind === "local-magpie";

  const basicDirty = () => {
    const p = props.provider();
    if (isLocalMagpie()) {
      return (
        name().trim() !== p.name ||
        magpieConfigDir().trim().length > 0 ||
        magpieCacheDir().trim().length > 0
      );
    }
    return (
      name().trim() !== p.name ||
      baseUrl().trim() !== p.baseUrl ||
      protocol() !== p.protocol
    );
  };

  const modelDirty = () => Object.keys(draftModels()).length > 0;
  const dirty = () => basicDirty() || modelDirty();

  const basicValid = () =>
    isLocalMagpie()
      ? name().trim().length > 0
      : name().trim().length > 0 && baseUrl().trim().length > 0;

  const modelSummary = () => {
    const models = props.provider().models;
    const enabledCount = models.filter((m) => m.enabled).length;
    return t("providers.models.summary", {
      enabled: String(enabledCount),
      total: String(models.length),
    });
  };

  const SHOWN_MODELS = 12;

  const orderedModels = () =>
    groupModels(props.provider().models).flatMap((group) => group.models);

  const hiddenModelCount = () =>
    showAllModels() ? 0 : Math.max(0, orderedModels().length - SHOWN_MODELS);

  const modelGroups = () =>
    groupModels(
      showAllModels() ? orderedModels() : orderedModels().slice(0, SHOWN_MODELS),
    );

  const runAction = async (operation: () => Promise<ProvidersSnapshot>) => {
    if (busy() || saving()) return;
    busy.set(true);
    actionError.set(null);
    try {
      props.onSnapshot(await operation());
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  /** Whether every model in a group is switched on. */
  const groupAllEnabled = (models: ProviderModelView[]) =>
    models.length > 0 && models.every((model) => model.enabled);

  /** The group heading's toggle: all on clears them, anything less turns all on. */
  const toggleGroupEnabled = async (models: ProviderModelView[]) => {
    if (models.length === 0) return;
    const enable = !groupAllEnabled(models);
    await runAction(() =>
      props.catalog.setModelsEnabled(
        props.provider().id,
        JSON.stringify(models.map((model) => model.id)),
        enable,
      ),
    );
  };

  const saveAll = async () => {
    if (!dirty() || !basicValid() || busy() || saving()) return;
    saving.set(true);
    actionError.set(null);
    saved.set(false);
    try {
      const providerId = props.provider().id;
      let next: ProvidersSnapshot | null = null;
      if (basicDirty()) {
        if (isLocalMagpie()) {
          next = await props.catalog.updateLocalMagpie(
            providerId,
            name().trim(),
            magpieConfigDir().trim() || null,
            magpieCacheDir().trim() || null,
          );
          magpieConfigDir.set("");
          magpieCacheDir.set("");
        } else {
          next = await props.catalog.updateProvider(
            providerId,
            name().trim(),
            baseUrl().trim(),
            protocol(),
          );
        }
      }
      // One atomic write for every staged model; a stale draft stops here and
      // nothing on disk changes.
      const updates = Object.values(draftModels());
      if (updates.length > 0) {
        next = await props.catalog.updateModels(providerId, JSON.stringify(updates));
      }
      if (next) props.onSnapshot(next);
      draftModels.set({});
      saved.set(true);
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      saving.set(false);
    }
  };

  const discardAll = () => {
    const p = props.provider();
    name.set(p.name);
    baseUrl.set(p.baseUrl);
    protocol.set(p.protocol);
    magpieConfigDir.set("");
    magpieCacheDir.set("");
    draftModels.set({});
    saved.set(false);
  };

  const syncNow = async () => {
    if (syncingMagpie() || busy()) return;
    syncingMagpie.set(true);
    actionError.set(null);
    try {
      props.onSnapshot(await props.catalog.syncLocalMagpie());
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      syncingMagpie.set(false);
    }
  };

  const browseDir = async (which: "config" | "cache") => {
    const dir = await props.pickDirectory();
    if (!dir) return;
    if (which === "config") magpieConfigDir.set(dir);
    else magpieCacheDir.set(dir);
    saved.set(false);
  };

  const requestClose = () => {
    if (dirty()) {
      modal.set({ kind: "discard" });
      return;
    }
    props.onClose();
  };

  // The host dialog's close control is outside this component, so it bumps a
  // counter instead of calling `requestClose` directly; discarding a draft
  // must run through the same confirmation.
  let lastCloseTick = props.closeTick?.() ?? 0;
  effect(() => {
    const tick = props.closeTick?.() ?? 0;
    if (tick !== lastCloseTick) {
      lastCloseTick = tick;
      requestClose();
    }
  });

  const effectiveModel = (model: ProviderModelView): ProviderModelView =>
    draftModels()[model.id] ?? model;

  const setDraftModel = (next: ProviderModelView) => {
    draftModels.update((prev) => {
      const draft = { ...prev };
      const persisted = props.provider().models.find((m) => m.id === next.id);
      if (!persisted || JSON.stringify(next) === JSON.stringify(persisted)) {
        delete draft[next.id];
      } else {
        draft[next.id] = next;
      }
      return draft;
    });
  };

  const toggleImages = (model: ProviderModelView) => {
    const current = effectiveModel(model);
    setDraftModel({ ...current, images: !current.images });
  };

  const removeDraft = (modelId: string) => {
    draftModels.update((prev) => {
      const draft = { ...prev };
      delete draft[modelId];
      return draft;
    });
  };

  const openSettings = (model: ProviderModelView) => {
    settingsId.set(model.id);
    settingsOpen.set(true);
  };

  const settingsModel = () => {
    const id = settingsId();
    if (!id) return null;
    const model = props.provider().models.find((m) => m.id === id) ?? null;
    return model ? effectiveModel(model) : null;
  };

  const runTest = async (model: ProviderModelView) => {
    if (modelTests()[model.id]?.status === "testing" || busy()) return;
    modelTests.update((prev) => ({ ...prev, [model.id]: { status: "testing" } }));
    try {
      const result = await props.catalog.testModel(props.provider().id, model.id);
      modelTests.update((prev) => ({
        ...prev,
        [model.id]: result.ok
          ? { status: "ok", ms: result.ms }
          : {
              status: "error",
              error: result.status
                ? `${result.status} · ${result.error}`
                : result.error || t("providers.models.test.failed"),
            },
      }));
    } catch (cause) {
      modelTests.update((prev) => ({
        ...prev,
        [model.id]: { status: "error", error: errorText(cause) },
      }));
    }
  };

  const copyModel = async (model: ProviderModelView) => {
    try {
      await copyText(model.id);
    } catch (cause) {
      actionError.set(errorText(cause));
    }
  };

  const confirmDelete = async () => {
    if (busy()) return;
    busy.set(true);
    modalError.set(null);
    try {
      const next = await props.catalog.deleteProvider(props.provider().id);
      modal.set(null);
      props.onClose();
      props.onSnapshot(next);
    } catch (cause) {
      modalError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const openAddKey = () => {
    keyLabel.set("");
    keySecret.set("");
    modalError.set(null);
    modal.set({ kind: "addKey" });
  };

  const confirmAddKey = async () => {
    const secret = keySecret().trim();
    if (!secret || busy()) return;
    busy.set(true);
    modalError.set(null);
    try {
      const next = await props.catalog.addKey(props.provider().id, keyLabel().trim(), secret);
      props.onSnapshot(next);
      modal.set(null);
    } catch (cause) {
      modalError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const startFetchModels = async () => {
    if (fetchingModels() || busy()) return;
    fetchingModels.set(true);
    actionError.set(null);
    try {
      const list = await props.catalog.fetchModels(props.provider().id);
      fetchedModels.set(list);
      fetchSearch.set("");
      pickedIds.set([]);
      modalError.set(null);
      modal.set({ kind: "fetchModels" });
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      fetchingModels.set(false);
    }
  };

  const existingModelIds = () => new Set(props.provider().models.map((m) => m.id));

  const filteredFetched = () => {
    const q = fetchSearch().trim().toLowerCase();
    const list = fetchedModels();
    if (!q) return list;
    return list.filter(
      (m) => m.id.toLowerCase().includes(q) || m.displayName.toLowerCase().includes(q),
    );
  };

  const togglePicked = (id: string) => {
    if (existingModelIds().has(id)) return;
    pickedIds.update((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const confirmFetchedModels = async () => {
    const selected = new Set(pickedIds());
    if (selected.size === 0 || busy()) return;
    const payload = fetchedModels()
      .filter((m) => selected.has(m.id))
      .map((m) => ({
        id: m.id,
        displayName: m.displayName || m.id,
        protocol:
          m.protocol && m.protocol !== props.provider().protocol ? m.protocol : null,
        images: m.images,
        maxOutputTokens: m.maxOutputTokens ?? null,
        contextWindow: m.contextWindow ?? null,
        price: m.price ?? null,
        efforts: m.efforts ?? null,
        fast: m.fast,
        callIdPolicy: "preserve",
        systemPrompt: null,
        headers: [],
      }));
    busy.set(true);
    modalError.set(null);
    try {
      const next = await props.catalog.addModels(
        props.provider().id,
        JSON.stringify(payload),
      );
      props.onSnapshot(next);
      modal.set(null);
    } catch (cause) {
      modalError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const openAddModel = () => {
    modelId.set("");
    modelDisplayName.set("");
    modelProtocol.set(INHERIT_PROTOCOL);
    modelImages.set(false);
    modelMaxTokens.set("");
    modalError.set(null);
    modal.set({ kind: "addModel" });
  };

  const parsedMaxTokens = (): number | null | "invalid" => {
    const raw = modelMaxTokens().trim();
    if (!raw) return null;
    if (!/^\d+$/.test(raw)) return "invalid";
    const parsed = Number(raw);
    if (!Number.isSafeInteger(parsed) || parsed <= 0) return "invalid";
    return parsed;
  };

  const confirmModelForm = async () => {
    if (modal()?.kind !== "addModel") return;
    const id = modelId().trim();
    const tokens = parsedMaxTokens();
    if (!id || tokens === "invalid" || busy()) return;
    const overrideProtocol: ProtocolKind | null =
      modelProtocol() === INHERIT_PROTOCOL ? null : (modelProtocol() as ProtocolKind);
    const displayName = modelDisplayName().trim();
    busy.set(true);
    modalError.set(null);
    try {
      const next = await props.catalog.addModels(
        props.provider().id,
        JSON.stringify([
          {
            id,
            displayName,
            protocol: overrideProtocol,
            images: modelImages(),
            maxOutputTokens: tokens,
          },
        ]),
      );
      props.onSnapshot(next);
      modal.set(null);
    } catch (cause) {
      modalError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const modelProtocolItems = (): SelectItem[] => [
    { value: INHERIT_PROTOCOL, title: t("providers.protocol.inherit") },
    ...protocolOptions(),
  ];

  return (
    <View class="min-h-0 flex-1">
      {/* The detail header stays outside the scroll view so the enable switch
          and Delete remain reachable at any scroll offset inside the sheet. */}
      <View class="gap-2 border-b border-border/60 px-4 pb-3 pt-1">
        <View class="flex-row items-center justify-between gap-3">
          <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
            <Text role="header" class="truncate text-base font-semibold text-foreground">
              {props.provider().name}
            </Text>
            <If when={isLocalMagpie()}>
              <StatusBadge label={t("providers.localMagpie.badge")} />
            </If>
            <Text class="shrink-0 font-mono text-xs text-muted-foreground">
              {props.provider().host}
            </Text>
          </View>
          <View class="shrink-0 flex-row items-center gap-3">
            <Switch
              checked={props.provider().enabled}
              label={t("providers.toggle", { name: props.provider().name })}
              testID="provider-detail-switch"
              disabled={busy()}
              onChange={(ev) =>
                void runAction(() =>
                  props.catalog.setProviderEnabled(props.provider().id, ev.checked),
                )
              }
            />
            <If when={!isLocalMagpie()}>
              <Button
                variant="ghost"
                size="sm"
                label={t("providers.detail.delete")}
                testID="provider-detail-delete"
                disabled={busy()}
                onPress={() => {
                  modalError.set(null);
                  modal.set({ kind: "delete" });
                }}
              />
            </If>
          </View>
        </View>

        <If when={actionError()}>
          <Text role="alert" class="text-sm text-warning">{actionError()}</Text>
        </If>
      </View>

      <PageScroll contentClass="grow gap-4 pt-4">
        <Surface class="gap-3 p-4">
          <View class="flex-row items-center justify-between gap-2">
            <Text role="header" class="text-sm font-semibold text-foreground">
              {t("providers.detail.basicTitle")}
            </Text>
            <If when={isLocalMagpie()}>
              <Button
                variant="secondary"
                size="sm"
                label={
                  syncingMagpie()
                    ? t("providers.localMagpie.syncing")
                    : t("providers.localMagpie.syncNow")
                }
                testID="local-magpie-sync-now"
                loading={syncingMagpie()}
                disabled={busy()}
                onPress={() => void syncNow()}
              />
            </If>
          </View>
          <Field
            label={t("providers.fields.name")}
            value={name()}
            placeholder={t("providers.fields.namePlaceholder")}
            testID="provider-detail-name"
            onChange={(value) => {
              name.set(value);
              saved.set(false);
            }}
          />
          <If when={!isLocalMagpie()}>
            <Field
              label={t("providers.fields.baseUrl")}
              value={baseUrl()}
              placeholder={t("providers.fields.baseUrlPlaceholder")}
              keyboardType="url"
              testID="provider-detail-base-url"
              onChange={(value) => {
                baseUrl.set(value);
                saved.set(false);
              }}
            />
            <SelectField
              label={t("providers.fields.protocol")}
              accessibilityLabel={t("providers.fields.protocol")}
              testID="provider-detail-protocol"
              value={protocol()}
              items={protocolOptions()}
              onChange={(value) => {
                protocol.set(value as ProtocolKind);
                saved.set(false);
              }}
            />
          </If>
          <If when={isLocalMagpie()}>
            <View class="gap-2 rounded-(--radius) border border-border/70 bg-muted/30 p-3">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs text-muted-foreground">
                  {t("providers.localMagpie.gatewayUrl")}
                </Text>
                <Text class="font-mono text-xs text-foreground">
                  {props.provider().localMagpie?.gatewayUrl || props.provider().baseUrl}
                </Text>
              </View>
              <DirField
                label={t("providers.localMagpie.configDir")}
                value={magpieConfigDir()}
                placeholder={
                  props.provider().localMagpie?.configDir ||
                  t("providers.localMagpie.configDirPlaceholder")
                }
                testID="local-magpie-detail-config-dir"
                browseLabel={t("providers.localMagpie.browseConfigDir")}
                onChange={(value) => {
                  magpieConfigDir.set(value);
                  saved.set(false);
                }}
                onBrowse={() => void browseDir("config")}
              />
              <DirField
                label={t("providers.localMagpie.cacheDir")}
                value={magpieCacheDir()}
                placeholder={
                  props.provider().localMagpie?.cacheDir ||
                  t("providers.localMagpie.cacheDirPlaceholder")
                }
                testID="local-magpie-detail-cache-dir"
                browseLabel={t("providers.localMagpie.browseCacheDir")}
                onChange={(value) => {
                  magpieCacheDir.set(value);
                  saved.set(false);
                }}
                onBrowse={() => void browseDir("cache")}
              />
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs text-muted-foreground">
                  {t("providers.localMagpie.lastSynced")}
                </Text>
                <Text class="text-xs text-foreground">
                  {props.provider().localMagpie?.syncedAtMs
                    ? new Date(props.provider().localMagpie!.syncedAtMs!).toLocaleTimeString()
                    : t("providers.localMagpie.notSyncedYet")}
                </Text>
              </View>
              <If when={props.provider().localMagpie?.error}>
                <Text role="alert" class="text-xs text-warning">
                  {props.provider().localMagpie?.error}
                </Text>
              </If>
            </View>
          </If>
          <View class="flex-row items-center justify-between pt-1">
            <If when={saved()}>
              <Text class="text-xs text-success">{t("providers.detail.saved")}</Text>
            </If>
            <If when={!saved() && !dirty()}>
              <View />
            </If>
            <If when={!saved() && dirty()}>
              <Text class="text-xs text-warning">{t("providers.detail.unsaved")}</Text>
            </If>
            <View class="flex-row items-center gap-2">
              <Button
                variant="ghost"
                size="sm"
                label={t("providers.models.draft.discard")}
                testID="provider-detail-discard"
                disabled={!dirty() || busy()}
                onPress={discardAll}
              />
              <Button
                variant="primary"
                size="sm"
                label={t("providers.detail.save")}
                testID="provider-detail-save"
                disabled={!dirty() || !basicValid() || busy()}
                loading={saving()}
                onPress={() => void saveAll()}
              />
            </View>
          </View>
        </Surface>

        <If when={!isLocalMagpie()}>
          <Surface class="gap-2 p-4">
            <View class="flex-row items-center justify-between gap-3">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text role="header" class="text-sm font-semibold text-foreground">
                  {t("providers.keys.title")}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("providers.keys.roundRobinHint")}
                </Text>
              </View>
              <Button
                variant="secondary"
                size="sm"
                label={t("providers.keys.add")}
                testID="provider-keys-add"
                disabled={busy()}
                onPress={openAddKey}
              />
            </View>
            <If when={props.provider().keys.length === 0}>
              <Text class="py-2 text-xs text-muted-foreground">{t("providers.keys.empty")}</Text>
            </If>
            <View>
              <Each of={props.provider().keys} key={(k) => k.id}>
                {(k) => (
                  <KeyRow
                    keyItem={k}
                    masked={props.masked}
                    busy={busy}
                    onToggle={(enabled) =>
                      void runAction(() =>
                        props.catalog.setKeyEnabled(props.provider().id, k().id, enabled),
                      )
                    }
                    onRemove={() =>
                      void runAction(() =>
                        props.catalog.removeKey(props.provider().id, k().id),
                      )
                    }
                  />
                )}
              </Each>
            </View>
          </Surface>
        </If>

        <Surface class="gap-2 p-4">
          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text role="header" class="text-sm font-semibold text-foreground">
                {t("providers.models.title")}
              </Text>
              <Text class="text-xs text-muted-foreground">{modelSummary()}</Text>
              <If when={isLocalMagpie()}>
                <Text class="text-xs text-muted-foreground">
                  {t("providers.localMagpie.modelsHint")}
                </Text>
              </If>
            </View>
            <If when={!isLocalMagpie()}>
              <View class="shrink-0 flex-row items-center gap-2">
                <Button
                  variant="secondary"
                  size="sm"
                  label={
                    fetchingModels()
                      ? t("providers.models.fetching")
                      : t("providers.models.fetch")
                  }
                  testID="provider-models-fetch"
                  disabled={busy()}
                  loading={fetchingModels()}
                  onPress={() => void startFetchModels()}
                />
                <Button
                  variant="secondary"
                  size="sm"
                  label={t("providers.models.addManual")}
                  testID="provider-models-add"
                  disabled={busy()}
                  onPress={openAddModel}
                />
              </View>
            </If>
          </View>
          <If when={props.provider().models.length === 0}>
            <Text class="py-2 text-xs text-muted-foreground">{t("providers.models.empty")}</Text>
          </If>
          <View class="gap-4">
            <View class="flex-row flex-wrap items-start gap-4">
              <Each of={modelGroups()} key={(group) => group.prefix || "other"}>
                {(group) => (
                  <View class="min-w-0 max-w-full gap-2">
                    <If when={isLocalMagpie()}>
                      <Text class="min-h-7 px-1.5 text-xs font-medium text-muted-foreground">
                        {group().prefix || t("providers.group.other")}
                      </Text>
                    </If>
                    <If when={!isLocalMagpie()}>
                      <GroupHeading
                        label={group().prefix || t("providers.group.other")}
                        all={groupAllEnabled(group().models)}
                        disabled={busy()}
                        accessibilityLabel={t("providers.models.groupToggle", {
                          group: group().prefix || t("providers.group.other"),
                        })}
                        testID={`provider-model-group-toggle-${group().prefix || "other"}`}
                        onPress={() => void toggleGroupEnabled(group().models)}
                      />
                    </If>
                    <View class="flex-row flex-wrap gap-1.5">
                      <Each of={group().models} key={(m) => m.id}>
                        {(m) => (
                          <ModelChip
                            model={() => effectiveModel(m())}
                            groupPrefix={() => group().prefix}
                            draft={() => draftModels()[m().id] !== undefined}
                            readOnly={isLocalMagpie}
                            busy={busy}
                            testing={() => modelTests()[m().id]?.status === "testing"}
                            testResult={() => modelTests()[m().id] ?? null}
                            onToggle={(enabled) =>
                              void runAction(() =>
                                props.catalog.setModelEnabled(props.provider().id, m().id, enabled),
                              )
                            }
                            onEdit={() => openSettings(m())}
                            onRemove={() => {
                              removeDraft(m().id);
                              void runAction(() =>
                                props.catalog.removeModel(props.provider().id, m().id),
                              );
                            }}
                            onTest={() => void runTest(m())}
                            onCopy={() => void copyModel(m())}
                            onToggleImages={() => toggleImages(m())}
                          />
                        )}
                      </Each>
                    </View>
                  </View>
                )}
              </Each>
            </View>
            <If when={hiddenModelCount() > 0}>
              <Button
                variant="secondary"
                size="sm"
                label={t("providers.models.expand", { n: String(hiddenModelCount()) })}
                testID="provider-models-expand"
                onPress={() => showAllModels.set(true)}
              />
            </If>
            <If when={showAllModels() && props.provider().models.length > SHOWN_MODELS}>
              <Button
                variant="ghost"
                size="sm"
                label={t("providers.models.collapse")}
                testID="provider-models-collapse"
                onPress={() => showAllModels.set(false)}
              />
            </If>
          </View>
        </Surface>
      </PageScroll>

      <Dialog
        open={modal()?.kind === "delete"}
        title={t("providers.detail.deleteTitle", { name: props.provider().name })}
        description={
          isLocalMagpie()
            ? t("providers.localMagpie.deleteBody")
            : t("providers.detail.deleteBody")
        }
        cancelLabel={t("common.cancel")}
        confirmLabel={t("providers.detail.deleteConfirm")}
        confirmLoading={busy()}
        confirmDisabled={busy()}
        onCancel={() => modal.set(null)}
        onConfirm={() => void confirmDelete()}
      >
        <If when={modalError()}>
          <Text role="alert" class="text-xs text-warning">{modalError()}</Text>
        </If>
      </Dialog>

      <Dialog
        open={modal()?.kind === "addKey"}
        title={t("providers.keys.dialog.title")}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("providers.keys.dialog.confirm")}
        confirmLoading={busy()}
        confirmDisabled={!keySecret().trim() || busy()}
        onCancel={() => modal.set(null)}
        onConfirm={() => void confirmAddKey()}
      >
        <View class="gap-3">
          <Field
            label={t("providers.keys.dialog.label")}
            value={keyLabel()}
            placeholder={t("providers.keys.dialog.labelPlaceholder")}
            testID="provider-key-label"
            onChange={(value) => keyLabel.set(value)}
          />
          <Field
            label={t("providers.keys.dialog.secret")}
            value={keySecret()}
            placeholder={t("providers.keys.dialog.secretPlaceholder")}
            masked
            testID="provider-key-secret"
            onChange={(value) => keySecret.set(value)}
          />
          <If when={modalError()}>
            <Text role="alert" class="text-xs text-warning">{modalError()}</Text>
          </If>
        </View>
      </Dialog>

      <Dialog
        open={modal()?.kind === "fetchModels"}
        title={t("providers.models.fetchDialog.title")}
        size="lg"
        cancelLabel={t("common.cancel")}
        confirmLabel={t("providers.models.fetchDialog.confirm", {
          count: String(pickedIds().length),
        })}
        confirmLoading={busy()}
        confirmDisabled={pickedIds().length === 0 || busy()}
        onCancel={() => modal.set(null)}
        onConfirm={() => void confirmFetchedModels()}
      >
        <View class="gap-3">
          <SearchField
            value={fetchSearch()}
            placeholder={t("providers.models.fetchDialog.search")}
            accessibilityLabel={t("providers.models.fetchDialog.search")}
            testID="provider-fetch-search"
            onChange={(value) => fetchSearch.set(value)}
          />
          <Scroll class="max-h-72 rounded-(--radius) border border-border" contentClass="py-1 pl-1 pr-3">
            <If when={filteredFetched().length === 0}>
              <Text class="p-4 text-center text-xs text-muted-foreground">
                {t("providers.models.fetchDialog.empty")}
              </Text>
            </If>
            <View class="gap-0.5">
              <Each of={filteredFetched()} key={(item) => item.id}>
                {(item) => {
                  const id = () => item().id;
                  const alreadyAdded = () => existingModelIds().has(id());
                  const checked = () => alreadyAdded() || pickedIds().includes(id());
                  return (
                    <BaseButton
                      disabled={alreadyAdded()}
                      accessibilityLabel={item().displayName || id()}
                      testID={`provider-fetch-item-${id()}`}
                      onPress={() => togglePicked(id())}
                      class="flex-row items-center justify-between gap-3 rounded-(--radius) px-2.5 py-2 hover:bg-muted/60 disabled:opacity-60"
                    >
                      <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                        <View
                          class={`size-4 shrink-0 items-center justify-center rounded-(--radius-inset) border ${
                            checked()
                              ? "border-primary bg-primary"
                              : "border-input bg-background"
                          }`}
                        >
                          <If when={checked()}>
                            <Text class="text-[11px] font-semibold text-primary-foreground">✓</Text>
                          </If>
                        </View>
                        <View class="min-w-0 flex-1">
                          <Text class="truncate text-sm text-foreground">
                            {item().displayName || id()}
                          </Text>
                          <If when={item().displayName && item().displayName !== id()}>
                            <Text class="truncate font-mono text-xs text-muted-foreground">
                              {id()}
                            </Text>
                          </If>
                          <If when={item().contextWindow}>
                            <Text class="truncate font-mono text-[11px] text-muted-foreground">
                              {formatContext(item().contextWindow)}
                            </Text>
                          </If>
                        </View>
                      </View>
                      <If when={alreadyAdded()}>
                        <StatusBadge label={t("providers.models.fetchDialog.added")} />
                      </If>
                    </BaseButton>
                  );
                }}
              </Each>
            </View>
          </Scroll>
          <If when={pickedIds().length === 0 && filteredFetched().length > 0}>
            <Text class="text-xs text-muted-foreground">
              {t("providers.models.fetchDialog.selectPrompt")}
            </Text>
          </If>
          <If when={modalError()}>
            <Text role="alert" class="text-xs text-warning">{modalError()}</Text>
          </If>
        </View>
      </Dialog>

      <Dialog
        open={modal()?.kind === "addModel"}
        title={t("providers.models.editDialog.addTitle")}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("providers.models.editDialog.save")}
        confirmLoading={busy()}
        confirmDisabled={!modelId().trim() || parsedMaxTokens() === "invalid" || busy()}
        onCancel={() => modal.set(null)}
        onConfirm={() => void confirmModelForm()}
      >
        <View class="gap-3">
          <Field
            label={t("providers.models.editDialog.id")}
            value={modelId()}
            placeholder={t("providers.models.editDialog.idPlaceholder")}
            testID="provider-model-id"
            onChange={(value) => modelId.set(value)}
          />
          <Field
            label={t("providers.models.editDialog.displayName")}
            value={modelDisplayName()}
            placeholder={t("providers.models.editDialog.displayNamePlaceholder")}
            testID="provider-model-display-name"
            onChange={(value) => modelDisplayName.set(value)}
          />
          <SelectField
            label={t("providers.models.editDialog.protocol")}
            accessibilityLabel={t("providers.models.editDialog.protocol")}
            testID="provider-model-protocol"
            value={modelProtocol()}
            items={modelProtocolItems()}
            onChange={(value) => modelProtocol.set(value)}
          />
          <View class="flex-row items-center justify-between py-1">
            <Text class="text-sm text-foreground">
              {t("providers.models.editDialog.images")}
            </Text>
            <Switch
              checked={modelImages()}
              label={t("providers.models.editDialog.images")}
              testID="provider-model-images"
              onChange={(ev) => modelImages.set(ev.checked)}
            />
          </View>
          <NumberField
            label={t("providers.models.editDialog.maxOutputTokens")}
            accessibilityLabel={t("providers.models.editDialog.maxOutputTokens")}
            value={modelMaxTokens()}
            placeholder={t("providers.models.editDialog.maxOutputTokensPlaceholder")}
            invalid={parsedMaxTokens() === "invalid"}
            testID="provider-model-max-tokens"
            onChange={(value) => modelMaxTokens.set(value)}
          />
          <If when={modalError()}>
            <Text role="alert" class="text-xs text-warning">{modalError()}</Text>
          </If>
        </View>
      </Dialog>

      <ModelSettingsDialog
        open={settingsOpen()}
        model={settingsModel}
        busy={busy}
        onCancel={() => {
          settingsOpen.set(false);
          settingsId.set(null);
        }}
        onRestore={() => {
          const id = settingsId();
          if (id) removeDraft(id);
        }}
        onSave={(next) => {
          setDraftModel(next);
          settingsOpen.set(false);
          settingsId.set(null);
        }}
      />

      <Dialog
        open={modal()?.kind === "discard"}
        title={t("providers.models.draft.discardTitle")}
        description={t("providers.models.draft.discardBody")}
        cancelLabel={t("common.cancel")}
        confirmLabel={t("providers.models.draft.discardConfirm")}
        onCancel={() => modal.set(null)}
        onConfirm={() => {
          modal.set(null);
          discardAll();
          props.onClose();
        }}
      />
    </View>
  );
}

/**
 * The provider's detail lives in a sheet dialog: the dialog title names the
 * surface, the close control keeps the detail's dirty confirmation, and the
 * detail fills the sheet with its own scroll viewport.
 */
export function ProviderDetailDialog(props: {
  open: boolean;
  provider: () => CustomProviderView | null;
  catalog: CustomProvidersCatalog;
  masked: () => boolean;
  pickDirectory: () => Promise<string | null>;
  onSnapshot: (snapshot: ProvidersSnapshot) => void;
  onClose: () => void;
}) {
  const closeTick = signal(0);
  const mounted = signal(false);
  let lastProvider: CustomProviderView | null = null;
  // The dialog stays mounted on the providers screen, so its detail mounts
  // once instead of once per snapshot. A transient null while the snapshot
  // updates then cannot reset a draft that just saved.
  const shown = () => {
    const provider = props.provider();
    if (provider) lastProvider = provider;
    return lastProvider;
  };
  effect(() => {
    if (!mounted() && props.provider() !== null) mounted.set(true);
  });
  return (
    <Dialog
      open={props.open}
      title={t("providers.detail.title")}
      size="sheet"
      cancelLabel={t("common.close")}
      cancelTestID="provider-detail-close"
      closeOnEscape={false}
      closeOnBackdropPress={false}
      onCancel={() => closeTick.update((tick) => tick + 1)}
    >
      <If when={mounted()}>
        <ProviderDetail
          provider={() => shown()!}
          catalog={props.catalog}
          masked={props.masked}
          pickDirectory={props.pickDirectory}
          onSnapshot={props.onSnapshot}
          onClose={props.onClose}
          closeTick={() => closeTick()}
        />
      </If>
    </Dialog>
  );
}
