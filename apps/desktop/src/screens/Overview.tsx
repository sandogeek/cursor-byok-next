import { cleanup, createMotion, effect, signal, Text, token, View, type JSX } from "nsh";
import { Arc, Bar, Cell, Grid, Plot, PlotAxis } from "nsh/base/plot";
import { t } from "nsh/i18n";
import type {
  Overview as OverviewData,
  ProvidersSnapshot,
  TokenUsageGranularity,
} from "cursor-byok-next/native";
import { Button, IconButton } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { Chip } from "../ui/Chip";
import { Field } from "../ui/Field";
import { GroupHeading } from "../ui/GroupHeading";
import { Popover } from "../ui/Popover";
import { PageScroll } from "../ui/ScrollArea";
import { Surface } from "../ui/Surface";
import { motion } from "../ui/motion";
import { SnapshotSync } from "./callSync";
import {
  calculateRate,
  formatCompactInteger,
  formatInteger,
  formatTimeInput,
  formatUSD,
  parseTimeInput,
} from "./overviewTime";

export interface UsageLog {
  overview(
    startMs: number | null,
    endMs: number | null,
    modelHashes: string[],
    bucketMs: number | null,
  ): Promise<OverviewData>;
}

export interface OverviewCatalog {
  snapshot(): Promise<ProvidersSnapshot>;
}

type Preset = "ten-minutes" | "hour" | "today" | "week" | "month" | "custom";
type TimeRange = { startMs: number; endMs: number };
type TokenRow = {
  bucketStartMs: number;
  label: string;
  inputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
};
type CalendarCell = { week: string; weekday: string; date: string; tokens: number };
type ModelOption = { value: string; label: string; group: string };

const CALENDAR_DAYS = 365;
const DAY_MS = 24 * 60 * 60_000;
const DEFAULT_PRICING = {
  inputPerMillion: 5,
  outputPerMillion: 25,
  cacheReadPerMillion: 0.5,
  cacheWritePerMillion: 6.25,
};

const emptyOverview: OverviewData = {
  metrics: {
    llmCalls: 0,
    successfulCalls: 0,
    failedCalls: 0,
    tokenUsage: 0,
    promptTokens: 0,
    inputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 0,
  },
  tokenUsageGranularity: "day",
  tokenUsageSeries: [],
};

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function pad(value: number) {
  return String(value).padStart(2, "0");
}

function formatDay(value: Date) {
  return `${value.getUTCMonth() + 1}/${value.getUTCDate()}`;
}

function formatAxisLabel(bucketStartMs: number, granularity: TokenUsageGranularity) {
  const value = new Date(bucketStartMs);
  if (granularity === "minute") return `${pad(value.getHours())}:${pad(value.getMinutes())}`;
  if (granularity === "hour") return `${pad(value.getHours())}:00`;
  const day = value.getUTCDay();
  if (day === 6) return t("overview.chart.saturday");
  if (day === 0) return t("overview.chart.sunday");
  return formatDay(value);
}

function formatTooltipTime(bucketStartMs: number, granularity: TokenUsageGranularity) {
  const value = new Date(bucketStartMs);
  if (granularity === "day") return formatDay(value);
  return `${value.getMonth() + 1}/${value.getDate()} ${pad(value.getHours())}:${pad(value.getMinutes())}`;
}

function presetRange(preset: Exclude<Preset, "custom">, now = new Date()): TimeRange {
  const endMs = now.getTime();
  if (preset === "today") {
    const start = new Date(now);
    start.setHours(0, 0, 0, 0);
    return { startMs: start.getTime(), endMs };
  }
  if (preset === "month") {
    const start = new Date(now);
    start.setMonth(start.getMonth() - 1);
    return { startMs: start.getTime(), endMs };
  }
  const duration = preset === "ten-minutes" ? 10 * 60_000
    : preset === "hour" ? 60 * 60_000
    : 7 * 24 * 60 * 60_000;
  return { startMs: now.getTime() - duration, endMs };
}

function mondayIndex(date: Date) {
  return (date.getUTCDay() + 6) % 7;
}

function contributionCells(series: OverviewData["tokenUsageSeries"], endMs: number): CalendarCell[] {
  const tokensByDate = new Map<string, number>();
  for (const bucket of series) {
    const date = new Date(bucket.bucketStartMs).toISOString().slice(0, 10);
    const tokens = bucket.inputTokens + bucket.cacheReadTokens + bucket.cacheWriteTokens + bucket.outputTokens;
    tokensByDate.set(date, (tokensByDate.get(date) ?? 0) + tokens);
  }
  const lastDay = new Date(Math.max(0, endMs - 1));
  lastDay.setUTCHours(0, 0, 0, 0);
  const firstDayMs = lastDay.getTime() - (CALENDAR_DAYS - 1) * DAY_MS;
  const calendarStart = new Date(firstDayMs - mondayIndex(new Date(firstDayMs)) * DAY_MS);
  return Array.from({ length: CALENDAR_DAYS }, (_, offset) => {
    const date = new Date(firstDayMs + offset * DAY_MS);
    const key = date.toISOString().slice(0, 10);
    const daysFromStart = Math.round((date.getTime() - calendarStart.getTime()) / DAY_MS);
    return {
      week: `w${Math.floor(daysFromStart / 7)}`,
      weekday: String(mondayIndex(date)),
      date: key,
      tokens: tokensByDate.get(key) ?? 0,
    };
  });
}

function modelOptions(snapshot: ProvidersSnapshot): ModelOption[] {
  return snapshot.providers.flatMap((provider) =>
    provider.models
      .filter((model) => model.enabled)
      .map((model) => ({
        value: `custom:${provider.id}/${model.id}`,
        label: model.displayName,
        group: provider.name,
      })),
  );
}

function groupedOptions(options: ModelOption[]) {
  const groups: { name: string; options: ModelOption[] }[] = [];
  for (const option of options) {
    const group = groups.find((item) => item.name === option.group);
    if (group) group.options.push(option);
    else groups.push({ name: option.group, options: [option] });
  }
  return groups;
}

function priceTokens(tokens: number, pricePerMillion: number) {
  return (tokens / 1_000_000) * pricePerMillion;
}

function TokenChart(props: { rows: TokenRow[]; granularity: TokenUsageGranularity }) {
  const hovered = signal<number | null>(null);
  const shown = () => props.rows[hovered() ?? -1];
  const average = () => {
    const totals = props.rows
      .map((row) => row.inputTokens + row.cacheReadTokens + row.cacheWriteTokens + row.outputTokens)
      .filter((total) => total > 0);
    if (totals.length === 0) return 0;
    return totals.reduce((sum, total) => sum + total, 0) / totals.length;
  };
  return (
    <Surface class="gap-3 p-4">
      <View class="flex-row items-baseline justify-between gap-3">
        <Text class="text-sm text-muted-foreground">{t("overview.chart.title")}</Text>
        <If when={shown()}>
          <Text class="text-xs tabular-nums text-muted-foreground">
            {`${formatTooltipTime(shown().bucketStartMs, props.granularity)} · ${formatCompactInteger(shown().inputTokens + shown().cacheReadTokens + shown().cacheWriteTokens + shown().outputTokens)}`}
          </Text>
        </If>
      </View>
      <If when={props.rows.length === 0}>
        <Text class="py-8 text-sm text-muted-foreground">{t("overview.empty.chart")}</Text>
      </If>
      <If when={props.rows.length > 0}>
        <Plot
          data={props.rows}
          xScale={{ type: "band", paddingInner: 0.28, paddingOuter: 0.08, maxBandWidth: 18 }}
          accessibilityLabel={t("overview.chart.title")}
          appearGeneration={props.rows.length}
          motion={{ appear: { duration: 450, easing: "easeOut" }, enter: { duration: 120 }, exit: { duration: 160 } }}
          crossLineClass="h-full w-full bg-foreground/5"
          onHoverChange={({ index }) => hovered.set(index)}
          class="mb-5 h-44"
        >
          <Bar value="inputTokens" stack="tokens" inactiveOpacity={0.35} class="fill-chart-input" />
          <Bar value="cacheReadTokens" stack="tokens" inactiveOpacity={0.35} class="fill-chart-cache-read" />
          <Bar value="cacheWriteTokens" stack="tokens" inactiveOpacity={0.35} class="fill-chart-cache-write" />
          <Bar value="outputTokens" stack="tokens" cornerRadii={{ topLeft: 2, topRight: 2 }} inactiveOpacity={0.35} class="fill-chart-output" />
          <If when={average() > 0}>
            <Grid y={[average()]} class="stroke-chart-output" style={{ strokeDasharray: "4 4" }} />
          </If>
          <PlotAxis
            placement="bottom"
            format={(value: number) => formatAxisLabel(props.rows[Math.round(value)]?.bucketStartMs ?? 0, props.granularity)}
            labelClass="pt-2 text-[10px] text-muted-foreground"
          />
        </Plot>
        <View class="flex-row flex-wrap gap-3">
          <LegendSwatch class="bg-chart-input" label={t("overview.chart.input")} />
          <LegendSwatch class="bg-chart-cache-read" label={t("overview.chart.cacheRead")} />
          <LegendSwatch class="bg-chart-cache-write" label={t("overview.chart.cacheWrite")} />
          <LegendSwatch class="bg-chart-output" label={t("overview.chart.output")} />
        </View>
      </If>
    </Surface>
  );
}

function LegendSwatch(props: { class: string; label: string }) {
  return (
    <View class="flex-row items-center gap-1.5">
      <View class={`size-2 rounded-sm ${props.class}`} />
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
    </View>
  );
}

function CacheGauge(props: { rate: number | null; generation: number }) {
  const start = 1.5 * Math.PI;
  const rate = () => Math.max(0, Math.min(1, props.rate ?? 0));
  const label = () => (props.rate == null ? t("overview.metrics.noData") : `${(rate() * 100).toFixed(2)}%`);
  return (
    <View class="relative size-[4.5rem]" accessibilityLabel={t("overview.metrics.cacheHitRate", { rate: label() })}>
      <Plot data={[{ n: 1 }]} interactive={false} appearGeneration={props.generation} class="size-[4.5rem]">
        <Arc startAngle={start} endAngle={start + Math.PI} innerRadius="68%" outerRadius="100%" cornerRadius={6} class="fill-muted" />
        <Arc startAngle={start} endAngle={start + rate() * Math.PI} innerRadius="68%" outerRadius="100%" cornerRadius={6} class="fill-chart-cache-read" />
      </Plot>
      <View class="absolute inset-x-0 bottom-1 items-center">
        <Text class="text-xs font-medium tabular-nums text-foreground">{label()}</Text>
      </View>
    </View>
  );
}

function MetricCard(props: {
  title: string;
  explanation: string;
  value?: string;
  secondary?: string;
  children?: JSX.Element;
}) {
  return (
    <View class="min-w-40 min-h-[7.5rem] flex-1 justify-between gap-3 border-r border-border p-4">
      <Button
        variant="ghost"
        size="sm"
        accessibilityLabel={t("overview.metrics.explain", { name: props.title })}
        tooltip={<Text class="max-w-64 text-xs text-popover-foreground">{props.explanation}</Text>}
      >
        <Text class="text-xs text-muted-foreground">{props.title}</Text>
      </Button>
      <If when={props.children}>
        {props.children}
      </If>
      <If when={!props.children}>
        <View class="gap-1">
          <Text class="text-2xl font-semibold tabular-nums text-foreground">{props.value ?? ""}</Text>
          <Text class="text-xs text-muted-foreground">{props.secondary ?? ""}</Text>
        </View>
      </If>
    </View>
  );
}

function CalendarChart(props: { cells: CalendarCell[] }) {
  const hovered = signal<number | null>(null);
  const shown = () => props.cells[hovered() ?? -1];
  const weeks = () => [...new Set(props.cells.map((cell) => cell.week))];
  return (
    <Surface class="gap-3 p-4">
      <View class="flex-row items-baseline justify-between gap-3">
        <Text class="text-sm text-muted-foreground">{t("overview.calendar.title")}</Text>
        <If when={shown()}>
          <Text class="text-xs tabular-nums text-muted-foreground">
            {t("overview.calendar.tokens", { date: shown().date, tokens: formatInteger(shown().tokens) })}
          </Text>
        </If>
      </View>
      <Plot
        data={props.cells}
        xScale={{ type: "band", domain: weeks(), paddingInner: 0.18 }}
        yScale={{ type: "band", domain: ["0", "1", "2", "3", "4", "5", "6"], paddingInner: 0.18 }}
        colorScale={{
          type: "sequential",
          range: [token("muted"), token("chart-calendar-1"), token("chart-calendar-2"), token("chart-calendar-3"), token("chart-calendar-4")],
        }}
        accessibilityLabel={t("overview.calendar.title")}
        appearGeneration={props.cells.length}
        motion={{ appear: { duration: 360, easing: "easeOut" }, enter: { duration: 120 }, exit: { duration: 160 } }}
        onHoverChange={({ index }) => hovered.set(index)}
        class="h-28"
      >
        <Cell x="week" y="weekday" value="tokens" cornerRadii={2} inactiveOpacity={0.45} />
      </Plot>
    </Surface>
  );
}

export function Overview(props: { log: UsageLog; providers: OverviewCatalog }) {
  const overview = signal(emptyOverview);
  const loading = signal(true);
  const readError = signal("");
  const preset = signal<Preset>("month");
  const customOpen = signal(false);
  const customStart = signal("");
  const customEnd = signal("");
  const customRange = signal<TimeRange | null>(null);
  const selectedModels = signal<string[]>([]);
  const appliedModels = signal<string[]>([]);
  const refreshVersion = signal(0);
  const providers = signal<ProvidersSnapshot>({ providers: [] });
  let active = true;
  let initialized = false;
  const sync = new SnapshotSync();
  const reveal = createMotion({
    enter: { keyframes: [{ opacity: 0, translateY: motion.distance }, { opacity: 1, translateY: 0 }], duration: motion.base, easing: "easeOut" },
  });
  void props.providers.snapshot().then((snapshot) => {
    if (active) providers.set(snapshot);
  }).catch(() => undefined);

  const selectedRange = (): TimeRange | null => {
    if (preset() === "custom") return customRange();
    return presetRange(preset() as Exclude<Preset, "custom">);
  };

  const load = (range: TimeRange, hashes: string[]) => {
    const revision = sync.begin();
    loading.set(!initialized);
    readError.set("");
    void props.log.overview(range.startMs, range.endMs, hashes, null).then((next) => {
      if (active && sync.isLatest(revision)) overview.set(next);
    }).catch((cause: unknown) => {
      if (active && sync.isLatest(revision)) readError.set(errorText(cause));
    }).finally(() => {
      if (active && sync.isLatest(revision)) {
        loading.set(false);
        initialized = true;
      }
    });
  };

  effect(() => {
    const range = selectedRange();
    const hashes = appliedModels();
    const _tick = refreshVersion();
    if (!range) return;
    load(range, hashes);
  });
  cleanup(() => {
    active = false;
    sync.invalidate();
  });

  const options = () => modelOptions(providers());
  const groups = () => groupedOptions(options());
  const rows = (): TokenRow[] =>
    overview().tokenUsageSeries.map((bucket) => ({
      bucketStartMs: bucket.bucketStartMs,
      label: formatAxisLabel(bucket.bucketStartMs, overview().tokenUsageGranularity),
      inputTokens: bucket.inputTokens,
      cacheReadTokens: bucket.cacheReadTokens,
      cacheWriteTokens: bucket.cacheWriteTokens,
      outputTokens: bucket.outputTokens,
    }));
  const cells = () => contributionCells(overview().tokenUsageSeries, selectedRange()?.endMs ?? Date.now());
  const metrics = () => overview().metrics;
  const inputTokens = () => Math.max(0, metrics().promptTokens - metrics().cacheReadTokens - metrics().cacheWriteTokens);
  const outputTokens = () => Math.max(0, metrics().tokenUsage - metrics().promptTokens);
  const cacheHit = () => calculateRate(metrics().cacheReadTokens, metrics().cacheReadTokens + inputTokens());
  const cacheReuse = () => calculateRate(
    metrics().cacheReadTokens,
    metrics().cacheReadTokens + metrics().cacheWriteTokens + inputTokens(),
  );
  const costs = () => ({
    input: priceTokens(inputTokens(), DEFAULT_PRICING.inputPerMillion),
    output: priceTokens(outputTokens(), DEFAULT_PRICING.outputPerMillion),
    cacheRead: priceTokens(metrics().cacheReadTokens, DEFAULT_PRICING.cacheReadPerMillion),
    cacheWrite: priceTokens(metrics().cacheWriteTokens, DEFAULT_PRICING.cacheWritePerMillion),
  });
  const totalCost = () => costs().input + costs().output + costs().cacheRead + costs().cacheWrite;
  const rateLabel = (value: number | null) =>
    value == null ? t("overview.metrics.noData") : `${(value * 100).toFixed(2)}%`;
  const customValid = () => {
    const startMs = parseTimeInput(customStart());
    const endMs = parseTimeInput(customEnd());
    return startMs != null && endMs != null && startMs < endMs;
  };
  const openCustom = (open: boolean) => {
    if (open && !customStart() && !customEnd()) {
      const now = new Date();
      customEnd.set(formatTimeInput(now));
      customStart.set(formatTimeInput(new Date(now.getTime() - 60 * 60_000)));
    }
    customOpen.set(open);
  };
  const applyCustom = () => {
    const startMs = parseTimeInput(customStart());
    const endMs = parseTimeInput(customEnd());
    if (startMs == null || endMs == null || startMs >= endMs) return;
    customRange.set({ startMs, endMs });
    appliedModels.set(selectedModels());
    preset.set("custom");
    customOpen.set(false);
  };
  const selectQuick = (durationMs: number) => {
    const end = new Date();
    const start = new Date(end.getTime() - durationMs);
    customStart.set(formatTimeInput(start));
    customEnd.set(formatTimeInput(end));
    customRange.set({ startMs: start.getTime(), endMs: end.getTime() });
    appliedModels.set(selectedModels());
    preset.set("custom");
    customOpen.set(false);
  };
  const toggleModel = (value: string) => {
    selectedModels.update((current) =>
      current.includes(value) ? current.filter((item) => item !== value) : [...current, value],
    );
  };
  const toggleGroup = (group: ModelOption[], on: boolean) => {
    const values = new Set(group.map((option) => option.value));
    selectedModels.update((current) =>
      on ? [...new Set([...current, ...values])] : current.filter((item) => !values.has(item)),
    );
  };

  return (
    <PageScroll contentClass="gap-4" bottomClass="pb-4">
      <View class="flex-row flex-wrap items-center justify-between gap-2" style={reveal.style}>
        <ChoiceGroup
          label={t("overview.range.label")}
          value={preset() === "custom" ? "" : preset()}
          options={[
            { value: "hour", title: t("overview.range.hour"), testID: "overview-preset-hour" },
            { value: "today", title: t("overview.range.today"), testID: "overview-preset-today" },
            { value: "ten-minutes", title: t("overview.range.tenMinutes"), testID: "overview-preset-ten-minutes" },
            { value: "week", title: t("overview.range.week"), testID: "overview-preset-week" },
            { value: "month", title: t("overview.range.month"), testID: "overview-preset-month" },
          ]}
          onChange={(value) => {
            preset.set(value as Exclude<Preset, "custom">);
            customOpen.set(false);
          }}
        />
        <View class="flex-row items-center gap-1.5">
          <Popover
            open={customOpen()}
            align="end"
            onOpenChange={openCustom}
            trigger={
              <Button
                variant={preset() === "custom" ? "primary" : "secondary"}
                size="sm"
                label={t("overview.range.custom")}
                accessibilityLabel={t("overview.range.custom")}
                testID="overview-custom"
              />
            }
          >
            <View class="gap-3" accessibilityLabel={t("overview.range.custom")}>
              <View class="flex-row gap-1.5">
                <Button size="sm" label={t("overview.range.fourHours")} onPress={() => selectQuick(4 * 60 * 60_000)} />
                <Button size="sm" label={t("overview.range.twentyFourHours")} onPress={() => selectQuick(24 * 60 * 60_000)} />
              </View>
              <Field
                label={t("overview.range.start")}
                value={customStart()}
                placeholder={t("overview.range.startPlaceholder")}
                testID="overview-custom-start"
                onChange={(value) => customStart.set(value)}
              />
              <Field
                label={t("overview.range.end")}
                value={customEnd()}
                placeholder={t("overview.range.endPlaceholder")}
                testID="overview-custom-end"
                onChange={(value) => customEnd.set(value)}
              />
              <View class="gap-1.5">
                <Text class="text-xs text-muted-foreground">{t("overview.range.models")}</Text>
                <If when={groups().length === 0}>
                  <Text class="text-xs text-muted-foreground">{t("overview.range.modelsEmpty")}</Text>
                </If>
                <Each of={groups()} key={(group) => group.name}>
                  {(group) => {
                    const all = () => group().options.every((option) => selectedModels().includes(option.value));
                    return (
                      <View class="gap-1.5">
                        <GroupHeading
                          label={group().name}
                          all={all()}
                          accessibilityLabel={t("overview.range.groupToggle", { group: group().name })}
                          onPress={() => toggleGroup(group().options, !all())}
                        />
                        <View class="flex-row flex-wrap gap-1.5">
                          <Each of={group().options} key={(option) => option.value}>
                            {(option) => (
                              <Chip
                                label={option().label}
                                selected={selectedModels().includes(option().value)}
                                onPress={() => toggleModel(option().value)}
                              />
                            )}
                          </Each>
                        </View>
                      </View>
                    );
                  }}
                </Each>
              </View>
              <View class="flex-row justify-end gap-1.5">
                <Button size="sm" label={t("common.cancel")} onPress={() => customOpen.set(false)} />
                <Button variant="primary" size="sm" label={t("overview.range.apply")} disabled={!customValid()} testID="overview-custom-apply" onPress={applyCustom} />
              </View>
            </View>
          </Popover>
          <IconButton
            label={t("common.refresh")}
            icon="refresh"
            loading={loading()}
            onPress={() => refreshVersion.update((value) => value + 1)}
          />
        </View>
      </View>

      <If when={readError()}>
        <Surface class="gap-2 p-4">
          <Text role="header" class="text-base font-semibold text-foreground">{t("overview.error.status")}</Text>
          <Text class="text-sm text-muted-foreground">{readError()}</Text>
          <Button label={t("common.retry")} variant="primary" loading={loading()} onPress={() => refreshVersion.update((value) => value + 1)} />
        </Surface>
      </If>
      <If when={!readError()}>
        <View class="gap-4" style={reveal.style}>
          <If when={loading() && overview().tokenUsageSeries.length === 0}>
            <Text class="text-sm text-muted-foreground">{t("overview.loading")}</Text>
          </If>
          <TokenChart rows={rows()} granularity={overview().tokenUsageGranularity} />
          <Surface class="flex-row flex-wrap overflow-hidden">
            <MetricCard
              title={t("overview.metrics.cacheHit")}
              explanation={[
                t("overview.tooltip.cacheCurrent", { rate: rateLabel(cacheHit()) }),
                t("overview.tooltip.cacheFormula"),
                t("overview.tooltip.cacheModes", { defaultRate: rateLabel(cacheHit()), reuseRate: rateLabel(cacheReuse()) }),
              ].join("\n")}
            >
              <CacheGauge rate={cacheHit()} generation={refreshVersion()} />
            </MetricCard>
            <MetricCard
              title={t("overview.metrics.calls")}
              explanation={[
                t("overview.tooltip.callsIntro"),
                "",
                t("overview.tooltip.callsTotal", { count: formatInteger(metrics().llmCalls) }),
                t("overview.tooltip.callsSuccess", { count: formatInteger(metrics().successfulCalls) }),
                t("overview.tooltip.callsFailed", { count: formatInteger(metrics().failedCalls) }),
              ].join("\n")}
              value={formatCompactInteger(metrics().llmCalls)}
              secondary={t("overview.metrics.successFailed", {
                successful: formatCompactInteger(metrics().successfulCalls),
                failed: formatCompactInteger(metrics().failedCalls),
              })}
            />
            <MetricCard
              title={t("overview.metrics.tokens")}
              explanation={[
                t("overview.tooltip.tokensIntro"),
                "",
                t("overview.tooltip.tokensTotal", { tokens: formatInteger(metrics().tokenUsage) }),
                t("overview.tooltip.tokensPrompt", { tokens: formatInteger(metrics().promptTokens) }),
                t("overview.tooltip.tokensOutput", { tokens: formatInteger(outputTokens()) }),
              ].join("\n")}
              value={formatCompactInteger(metrics().tokenUsage)}
              secondary={t("overview.metrics.prompt", { tokens: formatCompactInteger(metrics().promptTokens) })}
            />
            <MetricCard
              title={t("overview.metrics.cost")}
              explanation={[
                t("overview.tooltip.costIntro"),
                t("overview.tooltip.costInput", { tokens: formatInteger(inputTokens()), price: String(DEFAULT_PRICING.inputPerMillion), cost: formatUSD(costs().input) }),
                t("overview.tooltip.costOutput", { tokens: formatInteger(outputTokens()), price: String(DEFAULT_PRICING.outputPerMillion), cost: formatUSD(costs().output) }),
                t("overview.tooltip.costCacheRead", { tokens: formatInteger(metrics().cacheReadTokens), price: String(DEFAULT_PRICING.cacheReadPerMillion), cost: formatUSD(costs().cacheRead) }),
                t("overview.tooltip.costCacheWrite", { tokens: formatInteger(metrics().cacheWriteTokens), price: String(DEFAULT_PRICING.cacheWritePerMillion), cost: formatUSD(costs().cacheWrite) }),
                "",
                t("overview.tooltip.costTotal", { cost: formatUSD(totalCost()) }),
              ].join("\n")}
              value={formatUSD(totalCost())}
              secondary={t("overview.metrics.cacheCost", { cost: formatUSD(costs().cacheRead + costs().cacheWrite) })}
            />
          </Surface>
          <CalendarChart cells={cells()} />
        </View>
      </If>
    </PageScroll>
  );
}
