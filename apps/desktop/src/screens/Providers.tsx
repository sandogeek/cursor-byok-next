import { Text, View, cleanup, createMotion, effect, resource, signal } from "nsh";
import { Button as BaseButton, Collapsible } from "nsh/base";
import { t } from "nsh/i18n";
import type {
  CustomProviderView,
  ProvidersSnapshot,
} from "cursor-byok-next/native";
import { Button, IconButton } from "../ui/Button";
import { SearchField } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { LetterMark } from "../ui/LetterMark";
import { PageScroll } from "../ui/ScrollArea";
import { StatusBadge, Surface } from "../ui/Surface";
import { Switch } from "../ui/Switch";
import { colorMotion, configureReflowLayout, playPopupItemStagger } from "../ui/motion";
import type { DialogOrigin } from "../ui/Dialog";
import {
  ProviderDetailDialog,
  protocolTitle,
  type CustomProvidersCatalog,
} from "./ProviderDetail";
import { ProviderAddDialog } from "./ProviderAddDialog";
import { useAppServices } from "./services";
import { TakeoverBanner } from "./Takeover";

export type { CustomProvidersCatalog };

const emptySnapshot: ProvidersSnapshot = { providers: [] };

const errorText = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

function ProviderRow(props: {
  provider: () => CustomProviderView;
  busy: () => boolean;
  first: () => boolean;
  staggerTick?: () => number;
  staggerIndex?: () => number;
  justExpanded?: () => boolean;
  onMeasure?: (bounds: { x: number; y: number; width: number; height: number }) => void;
  onOpen: () => void;
  onToggle: (enabled: boolean) => void;
}) {
  const rowMotion = props.staggerTick ? createMotion() : null;
  if (rowMotion && props.staggerTick) {
    let lastTick = props.justExpanded?.() ? 0 : props.staggerTick();
    effect(() => {
      const tick = props.staggerTick!();
      if (tick === lastTick) return;
      lastTick = tick;
      const idx = props.staggerIndex?.() ?? -1;
      if (tick > 0 && idx >= 0) {
        playPopupItemStagger(rowMotion, idx);
      }
    });
  }
  const p = () => props.provider();
  const isLocalMagpie = () => p().kind === "local-magpie";
  const hasEnabledKey = () => p().keys.some((k) => k.enabled);
  const subtitle = () =>
    isLocalMagpie()
      ? [
        p().host,
        t("providers.row.modelCount", { count: String(p().models.length) }),
        t("providers.localMagpie.readOnlyTag"),
      ].join(" · ")
      : [
        p().host,
        t("providers.row.modelCount", { count: String(p().models.length) }),
        protocolTitle(p().protocol),
      ].join(" · ");
  const keySummary = () => {
    if (isLocalMagpie()) {
      if (p().localMagpie?.error) return t("providers.localMagpie.errorShort");
      if (p().localMagpie?.syncedAtMs) return t("providers.localMagpie.synced");
      return t("providers.localMagpie.notSyncedYet");
    }
    const keys = p().keys;
    if (keys.length === 0) return t("providers.row.noKey");
    if (keys.length === 1) return keys[0].maskedSecret;
    return t("providers.row.keyCount", { count: String(keys.length) });
  };
  const dotClass = () => {
    if (!p().enabled) return "bg-muted-foreground/40";
    if (isLocalMagpie()) {
      return p().localMagpie?.error || p().models.length === 0 ? "bg-warning" : "bg-success";
    }
    return hasEnabledKey() ? "bg-success" : "bg-warning";
  };

  return (
    <View
      class={`relative ${props.first() ? "" : "border-t border-border/55"}`}
      style={rowMotion?.style}
      onLayout={({ bounds }) => {
        props.onMeasure?.({
          x: bounds.origin.x,
          y: bounds.origin.y,
          width: bounds.size.width,
          height: bounds.size.height,
        });
      }}
    >
      <BaseButton
        accessibilityLabel={p().name}
        testID={`provider-row-${p().id}`}
        onPress={props.onOpen}
        class={`absolute inset-0 bg-transparent ${colorMotion} hover:bg-muted/35 active:bg-accent/50 focus-visible:ring-2 focus-visible:ring-ring`}
      />
      <View class="pointer-events-none flex-row items-center gap-4 px-4 py-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-3">
          <View class={p().enabled ? "shrink-0" : "shrink-0 opacity-55"}>
            <LetterMark name={p().name} size={32} />
          </View>
          <View class="min-w-0 flex-1 gap-1">
            <View class="flex-row items-center gap-2">
              <Text
                class={`truncate text-sm font-semibold ${p().enabled ? "text-foreground" : "text-foreground/80"
                  }`}
              >
                {p().name}
              </Text>
              <If when={isLocalMagpie()}>
                <StatusBadge label={t("providers.localMagpie.badge")} />
              </If>
              <If when={!p().enabled}>
                <StatusBadge label={t("providers.status.disabled")} />
              </If>
            </View>
            <Text class="truncate text-xs text-muted-foreground">{subtitle()}</Text>
          </View>
        </View>
        <View class="shrink-0 flex-row items-center gap-1.5">
          <View class={`size-2 rounded-full ${dotClass()}`} />
          <Text class="font-mono text-xs text-muted-foreground">{keySummary()}</Text>
        </View>
        <View class="shrink-0 flex-row items-center gap-2.5">
          <View class="pointer-events-auto">
            <Switch
              checked={p().enabled}
              label={t("providers.toggle", { name: p().name })}
              testID={`provider-switch-${p().id}`}
              disabled={props.busy()}
              onChange={(ev) => props.onToggle(ev.checked)}
            />
          </View>
          <Icon name="chevronRight" size="sm" tone="muted" />
        </View>
      </View>
    </View>
  );
}

export function Providers(props: {
  selectedId: () => string | null;
  onSelectId: (id: string | null) => void;
  addOpen: () => boolean;
  onAddOpenChange: (open: boolean) => void;
}) {
  const { providers: catalog } = useAppServices();
  const cached = signal<ProvidersSnapshot>(emptySnapshot);
  const hasLoaded = signal(false);
  const state = resource(async () => {
    const snap = await catalog.snapshot();
    cached.set(snap);
    hasLoaded.set(true);
    return snap;
  }, { initialValue: emptySnapshot });

  const search = signal("");
  const disabledExpanded = signal(true);
  const disabledRevealTick = signal(0);
  let justExpandedDisabled = false;
  const busy = signal(false);
  const actionError = signal<string | null>(null);
  const selectedOrigin = signal<DialogOrigin | null>(null);
  const rowFrames = new Map<string, { x: number; y: number; width: number; height: number }>();
  let containerHeight = 640;

  const originForProvider = (id: string): DialogOrigin => {
    const frame = rowFrames.get(id);
    const dx = frame && frame.width > 0 ? frame.width / 2 - 430 : 110;
    const dy = frame
      ? Math.max(-220, Math.min(220, frame.y + frame.height / 2 + 110 - containerHeight / 2))
      : -40;
    const scaleX = frame && frame.width > 0 ? Math.max(0.76, Math.min(0.94, frame.width / 860)) : 0.86;
    const scaleY = frame && frame.height > 0 ? Math.max(0.06, Math.min(0.18, frame.height / 720)) : 0.08;
    return {
      dx,
      dy,
      scaleX,
      scaleY,
    };
  };

  const openProvider = (id: string) => {
    selectedOrigin.set(originForProvider(id));
    props.onSelectId(id);
  };

  const refresh = () => {
    if (localMagpieEnabled()) {
      void catalog
        .syncLocalMagpie()
        .then((next) => applySnapshot(next))
        .catch(() => state.refetch());
    } else {
      state.refetch();
    }
  };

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

  const localMagpieEnabled = () =>
    current().providers.some((p) => p.kind === "local-magpie" && p.enabled);

  const pollTimer = setInterval(() => {
    if (localMagpieEnabled() && !busy()) {
      void catalog
        .snapshot()
        .then((next) => applySnapshot(next))
        .catch(() => { });
    }
  }, 2000);
  cleanup(() => clearInterval(pollTimer));

  const selectedProvider = () => {
    const id = props.selectedId();
    if (!id) return null;
    return current().providers.find((p) => p.id === id) ?? null;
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
      const next = await catalog.setProviderEnabled(providerId, enabled);
      configureReflowLayout();
      applySnapshot(next);
    } catch (cause) {
      actionError.set(errorText(cause));
    } finally {
      busy.set(false);
    }
  };

  return (
    <View
      class="min-h-0 flex-1"
      onLayout={({ bounds }) => {
        if (bounds.size.height > 0) containerHeight = bounds.size.height;
      }}
    >
      <PageScroll contentClass="grow gap-4 px-5">
        <TakeoverBanner />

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

          <View class="flex-row items-center justify-between gap-3">
            <View class="min-w-0 flex-1 max-w-xs">
              <If when={current().providers.length > 0}>
                <SearchField
                  value={search()}
                  placeholder={t("providers.search.placeholder")}
                  accessibilityLabel={t("providers.search.placeholder")}
                  testID="providers-search"
                  onChange={(value) => {
                    configureReflowLayout(220);
                    search.set(value);
                  }}
                />
              </If>
            </View>
            <View class="flex-row items-center gap-2">
              <Button
                size="sm"
                accessibilityLabel={t("providers.add.open")}
                testID="providers-add-open"
                onPress={() => props.onAddOpenChange(true)}
              >
                <Icon name="plus" size="sm" tone="foreground" />
                <Text class="text-xs font-medium text-foreground">{t("providers.add.open")}</Text>
              </Button>
              <IconButton
                label={t("common.refresh")}
                icon="refresh"
                size="md"
                variant="outline"
                onPress={refresh}
              />
            </View>
          </View>

          <If when={current().providers.length === 0 && (!state.loading() || hasLoaded())}>
            <View
              class="min-h-64 flex-1 items-center justify-center gap-3 rounded-(--radius-lg) border border-dashed border-border p-8"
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
            <View class="gap-4">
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
                        busy={() => busy()}
                        first={() => activeProviders()[0]?.id === p().id}
                        onMeasure={(bounds) => rowFrames.set(p().id, bounds)}
                        onOpen={() => openProvider(p().id)}
                        onToggle={(enabled) => void toggleProvider(p().id, enabled)}
                      />
                    )}
                  </Each>
                </Surface>
              </If>

              <If when={disabledProviders().length > 0}>
                <Collapsible
                  open={disabledExpanded()}
                  reveal
                  content={
                    <Surface class="mt-2 overflow-hidden">
                      <Each of={disabledProviders()} key={(p) => p.id}>
                        {(p) => (
                          <ProviderRow
                            provider={p}
                            busy={() => busy()}
                            first={() => disabledProviders()[0]?.id === p().id}
                            staggerTick={() => disabledRevealTick()}
                            staggerIndex={() => disabledProviders().findIndex((item) => item.id === p().id)}
                            justExpanded={() => justExpandedDisabled}
                            onMeasure={(bounds) => rowFrames.set(p().id, bounds)}
                            onOpen={() => openProvider(p().id)}
                            onToggle={(enabled) => void toggleProvider(p().id, enabled)}
                          />
                        )}
                      </Each>
                    </Surface>
                  }
                >
                  <BaseButton
                    expanded={disabledExpanded()}
                    accessibilityLabel={t("providers.section.disabled", {
                      count: String(disabledProviders().length),
                    })}
                    testID="providers-disabled-toggle"
                    onPress={() => {
                      const next = !disabledExpanded();
                      if (next) {
                        justExpandedDisabled = true;
                        disabledExpanded.set(true);
                        disabledRevealTick.update((n) => n + 1);
                        queueMicrotask(() => {
                          justExpandedDisabled = false;
                        });
                      } else {
                        disabledExpanded.set(false);
                      }
                    }}
                    class={`flex-row items-center gap-1.5 self-start rounded-(--radius) bg-transparent px-1.5 py-1 text-muted-foreground ${colorMotion} hover:bg-muted/50 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring`}
                  >
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("providers.section.disabled", {
                        count: String(disabledProviders().length),
                      })}
                    </Text>
                    <View
                      class={`shrink-0 transition-transform duration-180 ease-soft motion-reduce:transition-none ${disabledExpanded() ? "rotate-90" : "rotate-0"
                        }`}
                    >
                      <Icon name="chevronRight" size="xs" tone="muted" />
                    </View>
                  </BaseButton>
                </Collapsible>
              </If>
            </View>
          </If>
        </If>
      </PageScroll>

      <ProviderDetailDialog
        open={props.selectedId() !== null}
        origin={selectedOrigin()}
        provider={() => selectedProvider()}
        onSnapshot={(next) => {
          configureReflowLayout();
          applySnapshot(next);
        }}
        onClose={() => props.onSelectId(null)}
      />

      <ProviderAddDialog
        open={props.addOpen()}
        busy={() => busy()}
        onBusy={(next) => busy.set(next)}
        onCancel={() => props.onAddOpenChange(false)}
        onCreated={(created) => {
          configureReflowLayout();
          applySnapshot(created.snapshot);
          props.onAddOpenChange(false);
          openProvider(created.providerId);
          busy.set(false);
        }}
      />
    </View>
  );
}
