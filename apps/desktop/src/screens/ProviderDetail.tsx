import { Scroll, Text, View, createMotion, effect, signal } from "nsh";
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
import { Dialog, type DialogOrigin } from "../ui/Dialog";
import { configureReflowLayout, playSectionStagger } from "../ui/motion";
import { DirInput, Field, FieldInput, SearchField } from "../ui/Field";
import { InspectorRow } from "../ui/FormRow";
import { Icon } from "../ui/Icon";
import { LetterMark } from "../ui/LetterMark";
import { ContextMenu, MenuItem, MenuSeparator } from "../ui/Menu";
import { NumberField } from "../ui/NumberField";
import { copyText } from "../ui/Record";
import { SelectField } from "../ui/Select";
import { StatusBadge } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { ModelSettingsDialog } from "./ModelSettingsDialog";
import { groupModels, modelLabel } from "./providerModelGroups";
import { useAppServices } from "./services";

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
  fetchModels(
    providerId: string,
    baseUrl?: string | null,
    protocol?: ProtocolKind | null,
  ): Promise<FetchedModelView[]>;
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
  busy: () => boolean;
  first?: boolean;
  onToggle: (enabled: boolean) => void;
  onRemove: () => void;
}) {
  const key = () => props.keyItem();
  const title = () => key().label.trim() || t("providers.row.defaultKey");
  return (
    <View
      class={`flex-row items-center justify-between gap-3 py-2.5 ${
        props.first ? "" : "border-t border-border/50"
      }`}
    >
      <View class="min-w-0 flex-1 gap-0.5">
        <Text class="truncate text-sm text-foreground">{title()}</Text>
        <Text class="truncate font-mono text-xs text-muted-foreground">
          {key().maskedSecret}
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
  open?: () => boolean;
  onSnapshot: (snapshot: ProvidersSnapshot) => void;
  onClose: () => void;
  /** A counter the host dialog bumps when its close control is pressed. The
   * dirty check runs through the same path as closing the detail. */
  closeTick?: () => number;
}) {
  const { providers: catalog, desktop } = useAppServices();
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

  const basicSectionMotion = createMotion();
  const keysSectionMotion = createMotion();
  const modelsSectionMotion = createMotion();
  let wasOpen = false;
  effect(() => {
    const isOpen = props.open ? props.open() : true;
    if (isOpen && !wasOpen) {
      const baseDelay = props.open ? 110 : 0;
      playSectionStagger(basicSectionMotion, 0, baseDelay);
      if (!isLocalMagpie()) {
        playSectionStagger(keysSectionMotion, 1, baseDelay);
      }
      playSectionStagger(modelsSectionMotion, isLocalMagpie() ? 1 : 2, baseDelay);
    }
    wasOpen = isOpen;
  });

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
      catalog.setModelsEnabled(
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
          next = await catalog.updateLocalMagpie(
            providerId,
            name().trim(),
            magpieConfigDir().trim() || null,
            magpieCacheDir().trim() || null,
          );
          magpieConfigDir.set("");
          magpieCacheDir.set("");
        } else {
          next = await catalog.updateProvider(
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
        next = await catalog.updateModels(providerId, JSON.stringify(updates));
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
      props.onSnapshot(await catalog.syncLocalMagpie());
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      syncingMagpie.set(false);
    }
  };

  const browseDir = async (which: "config" | "cache") => {
    const dir = await desktop.pickDirectory();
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
      const result = await catalog.testModel(props.provider().id, model.id);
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
      const next = await catalog.deleteProvider(props.provider().id);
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
      const next = await catalog.addKey(props.provider().id, keyLabel().trim(), secret);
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
      const list = await catalog.fetchModels(
        props.provider().id,
        baseUrl().trim(),
        protocol(),
      );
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
        protocol: m.protocol && m.protocol !== protocol() ? m.protocol : null,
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
      const next = await catalog.addModels(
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
      const next = await catalog.addModels(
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

  const statusDotClass = () => {
    const p = props.provider();
    if (!p.enabled) return "bg-muted-foreground/40";
    if (isLocalMagpie()) {
      if (p.localMagpie?.error) return "bg-warning";
      if (p.localMagpie?.syncedAtMs) return "bg-success";
      return "bg-muted-foreground/40";
    }
    return p.keys.some((k) => k.enabled) ? "bg-success" : "bg-warning";
  };

  const lastSyncedTime = () => {
    const ms = props.provider().localMagpie?.syncedAtMs;
    return ms ? new Date(ms).toLocaleTimeString() : t("providers.localMagpie.notSyncedYet");
  };

  const magpieSyncStatusText = () => {
    const magpie = props.provider().localMagpie;
    if (magpie?.error) return t("providers.localMagpie.errorShort");
    if (magpie?.syncedAtMs) return `${t("providers.localMagpie.synced")} · ${new Date(magpie.syncedAtMs).toLocaleTimeString()}`;
    return t("providers.localMagpie.notSyncedYet");
  };

  return (
    <View class="min-h-0 flex-1">
      {/* Unified identity header stays pinned above the scroll well. */}
      <View class="shrink-0 gap-2.5 border-b border-border/60 bg-popover px-6 py-4">
        <View class="flex-row items-center justify-between gap-4">
          <View class="min-w-0 flex-1 flex-row items-center gap-3">
            <LetterMark name={props.provider().name} size={36} />
            <View class="min-w-0 flex-1 gap-0.5">
              <View class="flex-row items-center gap-2">
                <Text role="header" class="truncate text-base font-semibold text-foreground">
                  {props.provider().name}
                </Text>
                <If when={isLocalMagpie()}>
                  <StatusBadge label={t("providers.localMagpie.badge")} />
                </If>
                <If when={!props.provider().enabled}>
                  <StatusBadge label={t("providers.status.disabled")} />
                </If>
              </View>
              <View class="flex-row items-center gap-2">
                <View class={`size-1.5 shrink-0 rounded-full ${statusDotClass()}`} />
                <If when={isLocalMagpie()}>
                  <Text
                    class={`shrink-0 tabular-nums text-xs ${
                      props.provider().localMagpie?.error ? "text-warning" : "text-muted-foreground"
                    }`}
                  >
                    {magpieSyncStatusText()}
                  </Text>
                  <Text class="shrink-0 text-xs text-muted-foreground/60">·</Text>
                  <Text class="min-w-0 truncate font-mono text-xs text-muted-foreground">
                    {props.provider().host}
                  </Text>
                </If>
                <If when={!isLocalMagpie()}>
                  <Text class="min-w-0 truncate font-mono text-xs text-muted-foreground">
                    {props.provider().host}
                  </Text>
                  <Text class="shrink-0 text-xs text-muted-foreground/60">·</Text>
                  <Text class="shrink-0 text-xs text-muted-foreground">
                    {protocolTitle(props.provider().protocol)}
                  </Text>
                </If>
              </View>
            </View>
          </View>
          <View class="shrink-0 flex-row items-center gap-2.5">
            <If when={isLocalMagpie()}>
              <Button
                variant="secondary"
                size="sm"
                accessibilityLabel={
                  syncingMagpie()
                    ? t("providers.localMagpie.syncing")
                    : t("providers.localMagpie.syncNow")
                }
                testID="local-magpie-sync-now"
                loading={syncingMagpie()}
                disabled={busy()}
                onPress={() => void syncNow()}
              >
                <If when={!syncingMagpie()}>
                  <Icon name="refresh" size="xs" tone="muted" />
                </If>
                <Text class="min-w-0 truncate text-xs">
                  {syncingMagpie()
                    ? t("providers.localMagpie.syncing")
                    : t("providers.localMagpie.syncNow")}
                </Text>
              </Button>
            </If>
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
            <Switch
              checked={props.provider().enabled}
              label={t("providers.toggle", { name: props.provider().name })}
              testID="provider-detail-switch"
              disabled={busy()}
              onChange={(ev) =>
                void runAction(() =>
                  catalog.setProviderEnabled(props.provider().id, ev.checked),
                )
              }
            />
          </View>
        </View>

        <If when={actionError()}>
          <View class="rounded-(--radius) border border-warning/30 bg-warning/10 px-3 py-2">
            <Text role="alert" class="text-xs text-warning">{actionError()}</Text>
          </View>
        </If>
      </View>

      <Scroll class="min-h-0 flex-1 bg-background" contentClass="grow gap-5 px-6 py-5">
        <View class="gap-2" style={basicSectionMotion.style}>
          <Text role="header" class="px-1 text-xs font-medium text-muted-foreground">
            {t("providers.detail.basicTitle")}
          </Text>
          <View class="rounded-(--radius-lg) border border-border/60 bg-card px-4">
            <InspectorRow label={t("providers.fields.name")} first>
              <FieldInput
                value={name()}
                placeholder={t("providers.fields.namePlaceholder")}
                accessibilityLabel={t("providers.fields.name")}
                testID="provider-detail-name"
                onChange={(value) => {
                  name.set(value);
                  saved.set(false);
                }}
              />
            </InspectorRow>
            <If when={!isLocalMagpie()}>
              <InspectorRow label={t("providers.fields.baseUrl")}>
                <FieldInput
                  mono
                  keyboardType="url"
                  value={baseUrl()}
                  placeholder={t("providers.fields.baseUrlPlaceholder")}
                  accessibilityLabel={t("providers.fields.baseUrl")}
                  testID="provider-detail-base-url"
                  onChange={(value) => {
                    baseUrl.set(value);
                    saved.set(false);
                  }}
                />
              </InspectorRow>
              <InspectorRow label={t("providers.fields.protocol")}>
                <SelectField
                  accessibilityLabel={t("providers.fields.protocol")}
                  testID="provider-detail-protocol"
                  value={protocol()}
                  items={protocolOptions()}
                  onChange={(value) => {
                    protocol.set(value as ProtocolKind);
                    saved.set(false);
                  }}
                />
              </InspectorRow>
            </If>
            <If when={isLocalMagpie()}>
              <InspectorRow label={t("providers.localMagpie.gatewayUrl")}>
                <View class="flex-row items-center justify-between gap-3">
                  <Text class="min-w-0 flex-1 truncate select-text font-mono text-xs text-foreground">
                    {props.provider().localMagpie?.gatewayUrl || props.provider().baseUrl}
                  </Text>
                  <Text class="shrink-0 tabular-nums text-xs text-muted-foreground">
                    {`${t("providers.localMagpie.lastSynced")} · ${lastSyncedTime()}`}
                  </Text>
                </View>
              </InspectorRow>
              <InspectorRow label={t("providers.localMagpie.configDir")}>
                <DirInput
                  clickToEdit
                  value={magpieConfigDir()}
                  displayValue={props.provider().localMagpie?.configDir || undefined}
                  placeholder={t("providers.localMagpie.configDirPlaceholder")}
                  accessibilityLabel={t("providers.localMagpie.configDir")}
                  testID="local-magpie-detail-config-dir"
                  browseLabel={t("providers.localMagpie.browseConfigDir")}
                  onChange={(value) => {
                    magpieConfigDir.set(value);
                    saved.set(false);
                  }}
                  onBrowse={() => void browseDir("config")}
                />
              </InspectorRow>
              <InspectorRow label={t("providers.localMagpie.cacheDir")}>
                <DirInput
                  clickToEdit
                  value={magpieCacheDir()}
                  displayValue={props.provider().localMagpie?.cacheDir || undefined}
                  placeholder={t("providers.localMagpie.cacheDirPlaceholder")}
                  accessibilityLabel={t("providers.localMagpie.cacheDir")}
                  testID="local-magpie-detail-cache-dir"
                  browseLabel={t("providers.localMagpie.browseCacheDir")}
                  onChange={(value) => {
                    magpieCacheDir.set(value);
                    saved.set(false);
                  }}
                  onBrowse={() => void browseDir("cache")}
                />
              </InspectorRow>
              <If when={props.provider().localMagpie?.error}>
                <View class="border-t border-border/50 py-2.5">
                  <Text role="alert" class="text-xs text-warning">
                    {props.provider().localMagpie?.error}
                  </Text>
                </View>
              </If>
            </If>
          </View>
        </View>

        <If when={!isLocalMagpie()}>
          <View class="gap-2" style={keysSectionMotion.style}>
            <View class="flex-row items-center justify-between gap-3 px-1">
              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                <Text role="header" class="shrink-0 text-xs font-medium text-muted-foreground">
                  {t("providers.keys.title")}
                </Text>
                <Text class="min-w-0 truncate text-xs text-muted-foreground/75">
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
            <View class="rounded-(--radius-lg) border border-border/60 bg-card px-4">
              <If when={props.provider().keys.length === 0}>
                <Text class="py-3 text-xs text-muted-foreground">{t("providers.keys.empty")}</Text>
              </If>
              <View>
                <Each of={props.provider().keys} key={(k) => k.id}>
                  {(k) => (
                    <KeyRow
                      keyItem={k}
                      busy={busy}
                      first={props.provider().keys[0]?.id === k().id}
                      onToggle={(enabled) =>
                        void runAction(() =>
                          catalog.setKeyEnabled(props.provider().id, k().id, enabled),
                        )
                      }
                      onRemove={() =>
                        void runAction(() =>
                          catalog.removeKey(props.provider().id, k().id),
                        )
                      }
                    />
                  )}
                </Each>
              </View>
            </View>
          </View>
        </If>

        <View class="gap-2" style={modelsSectionMotion.style}>
          <View class="flex-row items-center justify-between gap-3 px-1">
            <View class="min-w-0 flex-1 flex-row items-center gap-2">
              <Text role="header" class="shrink-0 text-xs font-medium text-muted-foreground">
                {t("providers.models.title")}
              </Text>
              <Text class="tabular-nums text-xs text-muted-foreground/80">{modelSummary()}</Text>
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
          <View class="gap-4 rounded-(--radius-lg) border border-border/60 bg-card p-4">
            <If when={isLocalMagpie()}>
              <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted/40 px-3 py-2">
                <Icon name="info" size="xs" tone="muted" />
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
                  {t("providers.localMagpie.modelsHint")}
                </Text>
              </View>
            </If>
            <If when={props.provider().models.length === 0}>
              <Text class="py-1 text-xs text-muted-foreground">
                {isLocalMagpie() ? t("providers.localMagpie.empty") : t("providers.models.empty")}
              </Text>
            </If>
            <If when={props.provider().models.length > 0}>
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
                                    catalog.setModelEnabled(props.provider().id, m().id, enabled),
                                  )
                                }
                                onEdit={() => openSettings(m())}
                                onRemove={() => {
                                  removeDraft(m().id);
                                  void runAction(() =>
                                    catalog.removeModel(props.provider().id, m().id),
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
                  <View class="self-start">
                    <Button
                      variant="secondary"
                      size="sm"
                      label={t("providers.models.expand", { n: String(hiddenModelCount()) })}
                      testID="provider-models-expand"
                      onPress={() => {
                        configureReflowLayout();
                        showAllModels.set(true);
                      }}
                    />
                  </View>
                </If>
                <If when={showAllModels() && props.provider().models.length > SHOWN_MODELS}>
                  <View class="self-start">
                    <Button
                      variant="ghost"
                      size="sm"
                      label={t("providers.models.collapse")}
                      testID="provider-models-collapse"
                      onPress={() => {
                        configureReflowLayout();
                        showAllModels.set(false);
                      }}
                    />
                  </View>
                </If>
              </View>
            </If>
          </View>
        </View>
      </Scroll>

      {/* Unified sticky footer: draft state + save/discard + close. */}
      <View class="shrink-0 flex-row items-center justify-between gap-3 border-t border-border/60 bg-popover px-6 py-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <If when={saved()}>
            <View class="size-1.5 shrink-0 rounded-full bg-success" />
            <Text class="text-xs text-success">{t("providers.detail.saved")}</Text>
          </If>
          <If when={!saved() && dirty()}>
            <View class="size-1.5 shrink-0 rounded-full bg-warning" />
            <Text class="text-xs text-warning">{t("providers.detail.unsaved")}</Text>
          </If>
        </View>
        <View class="shrink-0 flex-row items-center gap-2">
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
          <View class="mx-1 h-4 w-px bg-border" />
          <Button
            variant="secondary"
            size="sm"
            label={t("common.close")}
            testID="provider-detail-close"
            onPress={requestClose}
          />
        </View>
      </View>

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
            onChange={(value) => {
              configureReflowLayout(220);
              fetchSearch.set(value);
            }}
          />
          <Scroll class="max-h-80 rounded-(--radius) border border-border" contentClass="py-1 pl-1 pr-3">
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
                            <Icon name="check" size="xs" tone="primaryForeground" />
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
  origin?: DialogOrigin | null;
  provider: () => CustomProviderView | null;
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
      origin={props.origin}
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
          open={() => props.open}
          onSnapshot={props.onSnapshot}
          onClose={props.onClose}
          closeTick={() => closeTick()}
        />
      </If>
    </Dialog>
  );
}
