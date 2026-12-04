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
import { Dialog } from "../ui/Dialog";
import { Field, SearchField } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { NumberField } from "../ui/NumberField";
import { PageScroll } from "../ui/ScrollArea";
import { SelectField } from "../ui/Select";
import { StatusBadge, Surface } from "../ui/Surface";
import { Switch } from "../ui/Switch";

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
  updateModel(
    providerId: string,
    modelId: string,
    displayName: string,
    protocol: ProtocolKind | null,
    images: boolean,
    maxOutputTokens?: number | null,
  ): Promise<ProvidersSnapshot>;
  setModelEnabled(
    providerId: string,
    modelId: string,
    enabled: boolean,
  ): Promise<ProvidersSnapshot>;
  removeModel(providerId: string, modelId: string): Promise<ProvidersSnapshot>;
  fetchModels(providerId: string): Promise<FetchedModelView[]>;
  previewModels(baseUrl: string, protocol: ProtocolKind, apiKey: string): Promise<FetchedModelView[]>;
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
  | { kind: "editModel"; model: ProviderModelView };

const INHERIT_PROTOCOL = "inherit";

export const protocolOptions = (): SelectItem[] => [
  { value: "openai-chat", title: t("providers.protocol.openaiChat") },
  { value: "openai-responses", title: t("providers.protocol.openaiResponses") },
  { value: "anthropic", title: t("providers.protocol.anthropic") },
];

export const protocolTitle = (protocol: ProtocolKind): string => {
  if (protocol === "openai-responses") return t("providers.protocol.openaiResponses");
  if (protocol === "anthropic") return t("providers.protocol.anthropic");
  return t("providers.protocol.openaiChat");
};

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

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

function ModelRow(props: {
  model: () => ProviderModelView;
  busy: () => boolean;
  onToggle: (enabled: boolean) => void;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const m = () => props.model();
  const label = () => m().displayName || m().id;
  return (
    <View class="flex-row items-center justify-between gap-3 border-t border-border/60 py-2.5">
      <View class="min-w-0 flex-1 gap-1">
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="truncate text-sm text-foreground">{label()}</Text>
          <If when={m().protocol}>
            <StatusBadge label={protocolTitle(m().protocol as ProtocolKind)} />
          </If>
          <If when={m().images}>
            <StatusBadge label={t("providers.models.imagesBadge")} />
          </If>
        </View>
        <If when={m().displayName && m().displayName !== m().id}>
          <Text class="truncate font-mono text-xs text-muted-foreground">{m().id}</Text>
        </If>
      </View>
      <View class="shrink-0 flex-row items-center gap-1.5">
        <Button
          variant="ghost"
          size="sm"
          label={t("providers.models.edit")}
          accessibilityLabel={`${t("providers.models.edit")} ${m().id}`}
          testID={`provider-model-edit-${m().id}`}
          disabled={props.busy()}
          onPress={props.onEdit}
        />
        <Switch
          checked={m().enabled}
          label={t("providers.models.toggle", { name: label() })}
          testID={`provider-model-switch-${m().id}`}
          disabled={props.busy()}
          onChange={(ev) => props.onToggle(ev.checked)}
        />
        <Button
          variant="ghost"
          size="sm"
          accessibilityLabel={`${t("providers.models.remove")} ${m().id}`}
          testID={`provider-model-remove-${m().id}`}
          disabled={props.busy()}
          onPress={props.onRemove}
        >
          <Icon name="trash" size="sm" tone="muted" />
        </Button>
      </View>
    </View>
  );
}

export function ProviderDetail(props: {
  provider: () => CustomProviderView;
  catalog: CustomProvidersCatalog;
  masked: () => boolean;
  onSnapshot: (snapshot: ProvidersSnapshot) => void;
  onBack: () => void;
}) {
  const name = signal(props.provider().name);
  const baseUrl = signal(props.provider().baseUrl);
  const protocol = signal<ProtocolKind>(props.provider().protocol);
  const saving = signal(false);
  const saved = signal(false);
  const busy = signal(false);
  const actionError = signal<string | null>(null);
  const modal = signal<ModalState>(null);
  const modalError = signal<string | null>(null);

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
  effect(() => {
    const p = props.provider();
    const stamp = `${p.id}|${p.name}|${p.baseUrl}|${p.protocol}`;
    if (stamp !== lastSyncedStamp) {
      lastSyncedStamp = stamp;
      name.set(p.name);
      baseUrl.set(p.baseUrl);
      protocol.set(p.protocol);
    }
  });

  const dirty = () => {
    const p = props.provider();
    return (
      name().trim() !== p.name ||
      baseUrl().trim() !== p.baseUrl ||
      protocol() !== p.protocol
    );
  };

  const basicValid = () => name().trim().length > 0 && baseUrl().trim().length > 0;

  const modelSummary = () => {
    const models = props.provider().models;
    const enabledCount = models.filter((m) => m.enabled).length;
    return t("providers.models.summary", {
      enabled: String(enabledCount),
      total: String(models.length),
    });
  };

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

  const saveBasic = async () => {
    if (!dirty() || !basicValid() || busy() || saving()) return;
    saving.set(true);
    actionError.set(null);
    saved.set(false);
    try {
      const next = await props.catalog.updateProvider(
        props.provider().id,
        name().trim(),
        baseUrl().trim(),
        protocol(),
      );
      props.onSnapshot(next);
      saved.set(true);
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      saving.set(false);
    }
  };

  const confirmDelete = async () => {
    if (busy()) return;
    busy.set(true);
    modalError.set(null);
    try {
      const next = await props.catalog.deleteProvider(props.provider().id);
      modal.set(null);
      props.onBack();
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
        display_name: m.displayName || m.id,
        images: false,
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

  const openEditModel = (model: ProviderModelView) => {
    modelId.set(model.id);
    modelDisplayName.set(model.displayName);
    modelProtocol.set(model.protocol ?? INHERIT_PROTOCOL);
    modelImages.set(model.images);
    modelMaxTokens.set(
      model.maxOutputTokens !== null && model.maxOutputTokens !== undefined
        ? String(model.maxOutputTokens)
        : "",
    );
    modalError.set(null);
    modal.set({ kind: "editModel", model });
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
    const currentModal = modal();
    if (!currentModal || (currentModal.kind !== "addModel" && currentModal.kind !== "editModel")) {
      return;
    }
    const id = modelId().trim();
    const tokens = parsedMaxTokens();
    if (!id || tokens === "invalid" || busy()) return;
    const overrideProtocol: ProtocolKind | null =
      modelProtocol() === INHERIT_PROTOCOL ? null : (modelProtocol() as ProtocolKind);
    const displayName = modelDisplayName().trim();
    busy.set(true);
    modalError.set(null);
    try {
      const next =
        currentModal.kind === "editModel"
          ? await props.catalog.updateModel(
              props.provider().id,
              id,
              displayName || id,
              overrideProtocol,
              modelImages(),
              tokens,
            )
          : await props.catalog.addModels(
              props.provider().id,
              JSON.stringify([
                {
                  id,
                  display_name: displayName,
                  protocol: overrideProtocol,
                  images: modelImages(),
                  max_output_tokens: tokens,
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

  const isEditingModel = () => modal()?.kind === "editModel";

  return (
    <View class="min-h-0 flex-1">
      <PageScroll contentClass="grow gap-4">
        <View class="flex-row items-center justify-between gap-3">
          <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
            <Button
              variant="ghost"
              size="sm"
              label={t("common.back")}
              testID="provider-detail-back"
              onPress={props.onBack}
            />
            <Text role="header" class="truncate text-base font-semibold text-foreground">
              {props.provider().name}
            </Text>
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
          </View>
        </View>

        <If when={actionError()}>
          <Text role="alert" class="text-sm text-warning">{actionError()}</Text>
        </If>

        <Surface class="gap-3 p-4">
          <Text role="header" class="text-sm font-semibold text-foreground">
            {t("providers.detail.basicTitle")}
          </Text>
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
          <View class="flex-row items-center justify-between pt-1">
            <If when={saved()}>
              <Text class="text-xs text-success">{t("providers.detail.saved")}</Text>
            </If>
            <If when={!saved()}>
              <View />
            </If>
            <Button
              variant="primary"
              size="sm"
              label={t("providers.detail.save")}
              testID="provider-detail-save"
              disabled={!dirty() || !basicValid() || busy()}
              loading={saving()}
              onPress={() => void saveBasic()}
            />
          </View>
        </Surface>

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

        <Surface class="gap-2 p-4">
          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text role="header" class="text-sm font-semibold text-foreground">
                {t("providers.models.title")}
              </Text>
              <Text class="text-xs text-muted-foreground">{modelSummary()}</Text>
            </View>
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
          </View>
          <If when={props.provider().models.length === 0}>
            <Text class="py-2 text-xs text-muted-foreground">{t("providers.models.empty")}</Text>
          </If>
          <View>
            <Each of={props.provider().models} key={(m) => m.id}>
              {(m) => (
                <ModelRow
                  model={m}
                  busy={busy}
                  onToggle={(enabled) =>
                    void runAction(() =>
                      props.catalog.setModelEnabled(props.provider().id, m().id, enabled),
                    )
                  }
                  onEdit={() => openEditModel(m())}
                  onRemove={() =>
                    void runAction(() =>
                      props.catalog.removeModel(props.provider().id, m().id),
                    )
                  }
                />
              )}
            </Each>
          </View>
        </Surface>
      </PageScroll>

      <Dialog
        open={modal()?.kind === "delete"}
        title={t("providers.detail.deleteTitle", { name: props.provider().name })}
        description={t("providers.detail.deleteBody")}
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
        open={modal()?.kind === "addModel" || modal()?.kind === "editModel"}
        title={
          isEditingModel()
            ? t("providers.models.editDialog.editTitle")
            : t("providers.models.editDialog.addTitle")
        }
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
            disabled={isEditingModel()}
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
    </View>
  );
}
