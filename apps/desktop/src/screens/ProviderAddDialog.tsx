import { Input } from "nsh/base";
import { Text, View, effect, signal } from "nsh";
import { t } from "nsh/i18n";
import type {
  DetectionView,
  FetchedModelView,
  ModelDetectionView,
  ProtocolKind,
  ProviderCreateResult,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Dialog } from "../ui/Dialog";
import { fieldInputClass, SecretInput } from "../ui/Field";
import { FormRow } from "../ui/FormRow";
import { Icon } from "../ui/Icon";
import { LetterMark } from "../ui/LetterMark";
import { Menu, MenuItem } from "../ui/Menu";
import { colorMotion } from "../ui/motion";
import { protocolOptions, protocolTitle, type CustomProvidersCatalog } from "./ProviderDetail";
import {
  ALL_PROTOCOLS,
  endpointFor,
  respellUrl,
  typedIds,
  urlHint,
} from "./providerForm";

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

function Fold(props: {
  label: string;
  open: boolean;
  testID: string;
  onToggle: () => void;
}) {
  return (
    <Button
      variant="ghost"
      size="sm"
      testID={props.testID}
      accessibilityLabel={props.label}
      onPress={props.onToggle}
    >
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <Icon
        name={props.open ? "chevronDown" : "chevronRight"}
        size="xs"
        tone="muted"
      />
    </Button>
  );
}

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
  onBusy: (busy: boolean) => void;
  onCancel: () => void;
  onCreated: (created: ProviderCreateResult) => void;
}) {
  const name = signal("");
  const baseUrl = signal("");
  const protocol = signal<ProtocolKind>("openai-chat");
  const keySecret = signal("");
  const modelsText = signal("");
  const detectModel = signal("");
  const advancedOpen = signal(false);
  const moreOpen = signal(false);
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

  const dirty = () =>
    Boolean(
      name().trim()
        || baseUrl().trim()
        || keySecret().trim()
        || modelsText().trim()
        || detectModel().trim(),
    );

  const reset = () => {
    name.set("");
    baseUrl.set("");
    protocol.set("openai-chat");
    keySecret.set("");
    modelsText.set("");
    detectModel.set("");
    advancedOpen.set(false);
    moreOpen.set(false);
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

  const otherProtocols = () => ALL_PROTOCOLS.filter((item) => item !== protocol());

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
      fetchNote.set(
        list.length === 0 ? t("providers.add.fetchEmpty") : t("providers.add.fetchPicked", {
          n: String(typedIds(modelsText()).filter((id) => list.some((item) => item.id === id)).length),
          all: String(list.length),
        }),
      );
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

  const submit = async () => {
    const nextName = name().trim();
    const nextUrl = baseUrl().trim();
    if (!nextName || !nextUrl || props.busy()) return;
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
          JSON.stringify(ids.map((id) => ({ id }))),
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
        titleIcon="box"
        size="xl"
        cancelLabel={t("common.cancel")}
        cancelTestID="provider-add-cancel"
        confirmLabel={t("providers.add.submit")}
        confirmTestID="provider-add-submit"
        confirmLoading={props.busy()}
        confirmDisabled={!name().trim() || !baseUrl().trim() || props.busy() || discardOpen()}
        closeOnEscape={!dirty() && !discardOpen()}
        closeOnBackdropPress={!dirty() && !discardOpen()}
        onCancel={requestClose}
        onConfirm={() => void submit()}
      >
      <FormRow label={t("providers.fields.name")}>
        <Input
          value={name()}
          placeholder={t("providers.fields.namePlaceholder")}
          testID="provider-add-name"
          autoCorrect={false}
          autoCapitalize="none"
          accessibilityLabel={t("providers.fields.name")}
          onChange={({ value }) => name.set(value)}
          class={fieldInputClass()}
        />
      </FormRow>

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
          <View class="flex-row flex-wrap gap-1.5">
            <Each of={fetchedModels()} key={(item) => item.id}>
              {(item) => {
                const picked = () => typedIds(modelsText()).includes(item().id);
                return (
                  <Button
                    variant={picked() ? "secondary" : "ghost"}
                    size="sm"
                    testID={`provider-add-fetch-chip-${item().id}`}
                    onPress={() => toggleFetched(item().id)}
                  >
                    <Text class={`text-xs ${picked() ? "text-foreground" : "text-muted-foreground"}`}>
                      {item().displayName || item().id}
                    </Text>
                  </Button>
                );
              }}
            </Each>
          </View>
        </If>
      </FormRow>

      <Fold
        label={t("providers.add.advanced")}
        open={advancedOpen()}
        testID="provider-add-advanced"
        onToggle={() => advancedOpen.update((value) => !value)}
      />
      <If when={advancedOpen()}>
        <Text class="text-xs text-muted-foreground">{t("providers.add.advancedHint")}</Text>
      </If>

      <Fold
        label={t("providers.add.moreEndpoints")}
        open={moreOpen()}
        testID="provider-add-more"
        onToggle={() => moreOpen.update((value) => !value)}
      />
      <If when={moreOpen()}>
        <View class="gap-1.5">
          <Text class="text-xs text-muted-foreground">{t("providers.add.moreEndpointsHint")}</Text>
          <Each of={otherProtocols()} key={(item) => item}>
            {(item) => (
              <View class="flex-row items-center gap-2">
                <Text class="w-28 shrink-0 text-xs text-muted-foreground">
                  {protocolTitle(item())}
                </Text>
                <Text class="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">
                  {endpointFor(baseUrl(), item()) || "—"}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={formError()}>
        <Text role="alert" class="text-xs text-warning">{formError()}</Text>
      </If>
      </Dialog>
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
