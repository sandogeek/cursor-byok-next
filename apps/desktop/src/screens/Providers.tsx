import { Scroll, Text, View, createMotion, effect, resource, signal, token } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { t } from "nsh/i18n";
import type {
  CustomProviderView,
  ProtocolKind,
  ProvidersSnapshot,
} from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field, SearchField } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { SelectField } from "../ui/Select";
import { StatusBadge, Surface } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { motion } from "../ui/motion";
import {
  ProviderDetail,
  protocolOptions,
  protocolTitle,
  type CustomProvidersCatalog,
} from "./ProviderDetail";
import { TakeoverBanner, type TakeoverController } from "./Takeover";

export type { CustomProvidersCatalog };

const emptySnapshot: ProvidersSnapshot = { providers: [] };

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

function ProviderRow(props: {
  provider: () => CustomProviderView;
  masked: () => boolean;
  busy: () => boolean;
  first: () => boolean;
  onOpen: () => void;
  onToggle: (enabled: boolean) => void;
}) {
  const p = () => props.provider();
  const hasEnabledKey = () => p().keys.some((k) => k.enabled);
  const subtitle = () =>
    [
      p().host,
      t("providers.row.modelCount", { count: String(p().models.length) }),
      protocolTitle(p().protocol),
    ].join(" · ");
  const keySummary = () => {
    const keys = p().keys;
    if (keys.length === 0) return t("providers.row.noKey");
    if (props.masked()) return t("providers.mask.hidden");
    if (keys.length === 1) return keys[0].maskedSecret;
    return t("providers.row.keyCount", { count: String(keys.length) });
  };
  const dotClass = () => {
    if (!p().enabled) return "bg-muted-foreground/40";
    return hasEnabledKey() ? "bg-success" : "bg-warning";
  };

  return (
    <View
      class={`flex-row items-center gap-3 px-4 py-3 ${
        props.first() ? "" : "border-t border-border/60"
      }`}
    >
      <BaseButton
        accessibilityLabel={p().name}
        testID={`provider-row-${p().id}`}
        onPress={props.onOpen}
        class="min-w-0 flex-1 flex-row items-center justify-between gap-3 rounded-(--radius) py-0.5 text-left hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring"
      >
        <View class="min-w-0 flex-1 gap-0.5">
          <View class="flex-row items-center gap-2">
            <Text class="truncate text-sm font-semibold text-foreground">{p().name}</Text>
            <If when={!p().enabled}>
              <StatusBadge label={t("providers.status.disabled")} />
            </If>
          </View>
          <Text class="truncate text-xs text-muted-foreground">{subtitle()}</Text>
        </View>
        <View class="shrink-0 flex-row items-center gap-1.5">
          <View class={`size-2 rounded-full ${dotClass()}`} />
          <Text class="font-mono text-xs text-muted-foreground">{keySummary()}</Text>
        </View>
      </BaseButton>
      <View class="shrink-0 flex-row items-center gap-2">
        <Switch
          checked={p().enabled}
          label={t("providers.toggle", { name: p().name })}
          testID={`provider-switch-${p().id}`}
          disabled={props.busy()}
          onChange={(ev) => props.onToggle(ev.checked)}
        />
        <Icon name="chevronRight" size={14} color={token("muted-foreground")} />
      </View>
    </View>
  );
}

export function Providers(props: {
  catalog: CustomProvidersCatalog;
  takeover: TakeoverController;
  selectedId: () => string | null;
  onSelectId: (id: string | null) => void;
  addOpen: () => boolean;
  onAddOpenChange: (open: boolean) => void;
  refreshTick?: () => number;
}) {
  const cached = signal<ProvidersSnapshot>(emptySnapshot);
  const hasLoaded = signal(false);
  const state = resource(async () => {
    const snap = await props.catalog.snapshot();
    cached.set(snap);
    hasLoaded.set(true);
    return snap;
  }, { initialValue: emptySnapshot });

  const search = signal("");
  const masked = signal(false);
  const disabledExpanded = signal(true);
  const busy = signal(false);
  const actionError = signal<string | null>(null);

  // Add-provider dialog form signals
  const addName = signal("");
  const addBaseUrl = signal("");
  const addProtocol = signal<ProtocolKind>("openai-chat");
  const addKeyLabel = signal("");
  const addKeySecret = signal("");
  const addError = signal<string | null>(null);

  const reveal = createMotion({
    enter: {
      keyframes: [
        { opacity: 0, translateY: motion.distance },
        { opacity: 1, translateY: 0 },
      ],
      duration: motion.base,
      easing: "easeOut",
    },
  });

  let lastTick = props.refreshTick?.() ?? 0;
  effect(() => {
    const tick = props.refreshTick?.() ?? 0;
    if (tick !== lastTick) {
      lastTick = tick;
      state.refetch();
    }
  });

  let wasAddOpen = false;
  effect(() => {
    const open = props.addOpen();
    if (open && !wasAddOpen) {
      addName.set("");
      addBaseUrl.set("");
      addProtocol.set("openai-chat");
      addKeyLabel.set("");
      addKeySecret.set("");
      addError.set(null);
    }
    wasAddOpen = open;
  });

  const applySnapshot = (next: ProvidersSnapshot) => {
    cached.set(next);
    hasLoaded.set(true);
    state.mutate(next);
  };

  const current = () => {
    const live = state();
    if (state.error() && hasLoaded()) return cached();
    return live ?? cached();
  };

  let lastSelected: CustomProviderView | null = null;
  const selectedProvider = () => {
    const id = props.selectedId();
    if (!id) return null;
    const found = current().providers.find((p) => p.id === id) ?? null;
    if (found) lastSelected = found;
    return found;
  };

  effect(() => {
    if (hasLoaded() && props.selectedId() !== null && selectedProvider() === null) {
      props.onSelectId(null);
    }
  });

  const filteredProviders = () => {
    const q = search().trim().toLowerCase();
    const list = current().providers;
    if (!q) return list;
    return list.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        p.host.toLowerCase().includes(q) ||
        p.baseUrl.toLowerCase().includes(q),
    );
  };

  const activeProviders = () => filteredProviders().filter((p) => p.enabled);
  const disabledProviders = () => filteredProviders().filter((p) => !p.enabled);

  const toggleProvider = async (providerId: string, enabled: boolean) => {
    if (busy()) return;
    busy.set(true);
    actionError.set(null);
    try {
      applySnapshot(await props.catalog.setProviderEnabled(providerId, enabled));
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  const submitAdd = async () => {
    const name = addName().trim();
    const baseUrl = addBaseUrl().trim();
    if (!name || !baseUrl || busy()) return;
    const keyLabel = addKeyLabel().trim() || null;
    const keySecret = addKeySecret().trim() || null;
    busy.set(true);
    addError.set(null);
    try {
      const created = await props.catalog.createProvider(
        name,
        baseUrl,
        addProtocol(),
        keyLabel,
        keySecret,
      );
      applySnapshot(created.snapshot);
      props.onAddOpenChange(false);
      props.onSelectId(created.providerId);
    } catch (cause) {
      addError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  return (
    <View class="min-h-0 flex-1">
      <If when={selectedProvider() !== null}>
        <ProviderDetail
          provider={() => selectedProvider() ?? lastSelected!}
          catalog={props.catalog}
          masked={() => masked()}
          onSnapshot={applySnapshot}
          onBack={() => props.onSelectId(null)}
        />
      </If>

      <If when={selectedProvider() === null}>
        <Scroll class="min-h-0 flex-1" contentClass="grow gap-4 pb-4">
          <TakeoverBanner controller={props.takeover} />

          <If when={state.loading() && !hasLoaded()}>
            <Surface class="items-center justify-center p-8">
              <Text class="text-sm text-muted-foreground">{t("providers.loading")}</Text>
            </Surface>
          </If>

          <If when={state.error() && !hasLoaded()}>
            <Surface class="gap-3 p-6">
              <Text role="alert" class="text-sm text-warning">
                {t("providers.error.status")}
              </Text>
              <Button
                variant="secondary"
                size="sm"
                label={t("common.retry")}
                onPress={() => state.refetch()}
              />
            </Surface>
          </If>

          <If when={!state.error() || hasLoaded()}>
            <If when={state.error() && hasLoaded()}>
              <Text role="alert" class="text-sm text-warning">
                {t("providers.error.status")}
              </Text>
            </If>

            <If when={actionError()}>
              <Text role="alert" class="text-sm text-warning">{actionError()}</Text>
            </If>

            <If when={current().providers.length === 0 && (!state.loading() || hasLoaded())}>
              <View
                class="min-h-64 flex-1 items-center justify-center gap-3 rounded-(--radius-lg) border border-dashed border-border p-8"
                style={reveal.style}
              >
                <Text role="header" class="text-base font-semibold text-foreground">
                  {t("providers.empty.title")}
                </Text>
                <Text class="max-w-md text-center text-sm text-muted-foreground">
                  {t("providers.empty.body")}
                </Text>
                <Button
                  variant="primary"
                  size="sm"
                  label={t("providers.add.open")}
                  testID="providers-empty-add"
                  onPress={() => props.onAddOpenChange(true)}
                />
              </View>
            </If>

            <If when={current().providers.length > 0}>
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 max-w-xs">
                  <SearchField
                    value={search()}
                    placeholder={t("providers.search.placeholder")}
                    accessibilityLabel={t("providers.search.placeholder")}
                    testID="providers-search"
                    onChange={(value) => search.set(value)}
                  />
                </View>
                <Button
                  variant="ghost"
                  size="sm"
                  accessibilityLabel={t("providers.mask.label")}
                  testID="providers-mask-toggle"
                  onPress={() => masked.update((value) => !value)}
                >
                  <Icon
                    name={masked() ? "eyeOff" : "eye"}
                    size={14}
                    color={token("muted-foreground")}
                  />
                  <Text class="text-xs text-muted-foreground">
                    {t("providers.mask.label")}
                  </Text>
                </Button>
              </View>

              <If when={activeProviders().length === 0 && disabledProviders().length === 0}>
                <Surface class="items-center justify-center p-8">
                  <Text class="text-sm text-muted-foreground">
                    {t("providers.search.empty")}
                  </Text>
                </Surface>
              </If>

              <If when={activeProviders().length > 0}>
                <Surface class="overflow-hidden">
                  <Each of={activeProviders()} key={(p) => p.id}>
                    {(p) => (
                      <ProviderRow
                        provider={p}
                        masked={() => masked()}
                        busy={() => busy()}
                        first={() => activeProviders()[0]?.id === p().id}
                        onOpen={() => props.onSelectId(p().id)}
                        onToggle={(enabled) => void toggleProvider(p().id, enabled)}
                      />
                    )}
                  </Each>
                </Surface>
              </If>

              <If when={disabledProviders().length > 0}>
                <View class="gap-2">
                  <BaseButton
                    accessibilityLabel={t("providers.section.disabled", {
                      count: String(disabledProviders().length),
                    })}
                    testID="providers-disabled-toggle"
                    onPress={() => disabledExpanded.update((value) => !value)}
                    class="flex-row items-center gap-1.5 self-start rounded-(--radius) px-1 py-1 text-muted-foreground hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("providers.section.disabled", {
                        count: String(disabledProviders().length),
                      })}
                    </Text>
                    <Icon
                      name={disabledExpanded() ? "chevronDown" : "chevronRight"}
                      size={12}
                      color={token("muted-foreground")}
                    />
                  </BaseButton>
                  <If when={disabledExpanded()}>
                    <Surface class="overflow-hidden">
                      <Each of={disabledProviders()} key={(p) => p.id}>
                        {(p) => (
                          <ProviderRow
                            provider={p}
                            masked={() => masked()}
                            busy={() => busy()}
                            first={() => disabledProviders()[0]?.id === p().id}
                            onOpen={() => props.onSelectId(p().id)}
                            onToggle={(enabled) => void toggleProvider(p().id, enabled)}
                          />
                        )}
                      </Each>
                    </Surface>
                  </If>
                </View>
              </If>
            </If>
          </If>
        </Scroll>
      </If>

      <Dialog
        open={props.addOpen()}
        title={t("providers.add.title")}
        size="lg"
        cancelLabel={t("common.cancel")}
        confirmLabel={t("providers.add.submit")}
        confirmLoading={busy()}
        confirmDisabled={!addName().trim() || !addBaseUrl().trim() || busy()}
        onCancel={() => props.onAddOpenChange(false)}
        onConfirm={() => void submitAdd()}
      >
        <View class="gap-3">
          <Field
            label={t("providers.fields.name")}
            value={addName()}
            placeholder={t("providers.fields.namePlaceholder")}
            testID="provider-add-name"
            onChange={(value) => addName.set(value)}
          />
          <Field
            label={t("providers.fields.baseUrl")}
            value={addBaseUrl()}
            placeholder={t("providers.fields.baseUrlPlaceholder")}
            keyboardType="url"
            testID="provider-add-base-url"
            onChange={(value) => addBaseUrl.set(value)}
          />
          <SelectField
            label={t("providers.fields.protocol")}
            accessibilityLabel={t("providers.fields.protocol")}
            testID="provider-add-protocol"
            value={addProtocol()}
            items={protocolOptions()}
            onChange={(value) => addProtocol.set(value as ProtocolKind)}
          />
          <Field
            label={t("providers.fields.keyLabel")}
            value={addKeyLabel()}
            placeholder={t("providers.fields.keyLabelPlaceholder")}
            testID="provider-add-key-label"
            onChange={(value) => addKeyLabel.set(value)}
          />
          <Field
            label={t("providers.fields.apiKey")}
            value={addKeySecret()}
            placeholder={t("providers.fields.apiKeyPlaceholder")}
            masked
            testID="provider-add-key-secret"
            onChange={(value) => addKeySecret.set(value)}
          />
          <If when={addError()}>
            <Text role="alert" class="text-xs text-warning">{addError()}</Text>
          </If>
        </View>
      </Dialog>
    </View>
  );
}
