import { cleanup, createMotion, effect, reduceMotion, Scroll, signal, Text, token, View, type JSX } from "nsh";
import { Arc, Bar, Cell, Grid, Plot, PlotAxis } from "nsh/base/plot";
import { t } from "nsh/i18n";
import type {
  Overview as OverviewData,
  ProvidersSnapshot,
  TokenUsageBucket,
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
import { InfoTip } from "../ui/Tooltip";
import { configureReflowLayout, continuityEase, motion, playSectionReveal } from "../ui/motion";
import { SnapshotSync } from "./callSync";
import { useAppServices } from "./services";
import {
  buildContributionCalendar,
  calculateRate,
  formatCompactInteger,
  formatInteger,
  formatMetricValue,
  formatTimeInput,
  formatUSD,
  parseTimeInput,
  type ContributionCalendarData,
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
type QuickPreset = "four-hours" | "twenty-four-hours";
type TimeRange = { startMs: number; endMs: number };
type TokenRow = {
  bucketStartMs: number;
  label: string;
  inputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
};
type ModelOption = { value: string; label: string; group: string };

const DEFAULT_PRICING = {
  inputPerMillion: 5,
  outputPerMillion: 25,
  cacheReadPerMillion: 0.5,
  cacheWritePerMillion: 6.25,
};

const CALENDAR_LEVEL_CLASSES = [
  "bg-chart-calendar-0",
  "bg-chart-calendar-1",
  "bg-chart-calendar-2",
  "bg-chart-calendar-3",
  "bg-chart-calendar-4",
] as const;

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

function rowTotal(row: TokenRow) {
  return row.inputTokens + row.cacheReadTokens + row.cacheWriteTokens + row.outputTokens;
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

function TooltipSeriesRow(props: { dotClass: string; label: string; value: string }) {
  return (
    <View class="flex-row items-center justify-between gap-4">
      <View class="flex-row items-center gap-1.5">
        <View class={`size-2 rounded-full ${props.dotClass}`} />
        <Text class="text-xs text-muted-foreground">{props.label}</Text>
      </View>
      <Text class="text-xs font-medium tabular-nums text-popover-foreground">{props.value}</Text>
    </View>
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

function TokenChart(props: {
  rows: TokenRow[];
  granularity: TokenUsageGranularity;
  loading: boolean;
}) {
  const hovered = signal<number | null>(null);
  const shown = () => props.rows[hovered() ?? -1];
  const maxTotal = () =>
    props.rows.reduce((maximum, row) => Math.max(maximum, rowTotal(row)), 0);
  const hasUsage = () => maxTotal() > 0;
  const yAxisMax = () => Math.max(1, Math.ceil(maxTotal() * 1.15));
  const average = () => {
    const totals = props.rows.map(rowTotal).filter((total) => total > 0);
    if (totals.length === 0) return 0;
    return totals.reduce((sum, total) => sum + total, 0) / totals.length;
  };
  return (
    <Surface class="gap-2.5 p-4">
      <View class="flex-row flex-wrap items-center justify-between gap-3">
        <Text class="text-sm font-medium text-foreground">{t("overview.chart.title")}</Text>
        <View class="flex-row flex-wrap items-center gap-3">
          <LegendSwatch class="bg-chart-input" label={t("overview.chart.input")} />
          <LegendSwatch class="bg-chart-cache-read" label={t("overview.chart.cacheRead")} />
          <LegendSwatch class="bg-chart-cache-write" label={t("overview.chart.cacheWrite")} />
          <LegendSwatch class="bg-chart-output" label={t("overview.chart.output")} />
          <If when={average() > 0}>
            <View class="flex-row items-center gap-1.5">
              <View class="h-0.5 w-3 rounded-full bg-chart-output" />
              <Text class="text-xs tabular-nums text-muted-foreground">
                {t("overview.chart.average", { tokens: formatCompactInteger(average()) })}
              </Text>
            </View>
          </If>
        </View>
      </View>

      <If when={!hasUsage()}>
        <View class="h-40 items-center justify-center rounded-(--radius) border border-dashed border-border/70 bg-muted/20 px-4">
          <Text class="text-sm text-muted-foreground">
            {props.loading ? t("overview.loading") : t("overview.empty.chart")}
          </Text>
        </View>
      </If>

      <If when={hasUsage()}>
        <Plot
          data={props.rows}
          xScale={{ type: "band", paddingInner: 0.28, paddingOuter: 0.08, maxBandWidth: 18 }}
          yScale={{ type: "linear", domain: [0, yAxisMax()] }}
          accessibilityLabel={t("overview.chart.title")}
          accessibilityValue={
            shown()
              ? {
                  now: rowTotal(shown()!),
                  text: `${formatTooltipTime(shown()!.bucketStartMs, props.granularity)} · ${formatInteger(rowTotal(shown()!))}`,
                }
              : undefined
          }
          appearGeneration={1}
          motion={{
            appear: { duration: 400, easing: continuityEase },
            update: { duration: 320, easing: continuityEase },
            enter: { duration: 120 },
            exit: { duration: 160 },
          }}
          crossLineClass="h-full w-full bg-foreground/5"
          tooltipPlacement="pointer"
          tooltipOffset={10}
          tooltipContent={
            <If when={shown()}>
              <View class="gap-1 rounded-(--radius) border border-border bg-popover px-2.5 py-2 shadow-lg">
                <View class="flex-row items-baseline justify-between gap-4 border-b border-border/70 pb-1">
                  <Text class="text-xs font-medium text-popover-foreground">
                    {formatTooltipTime(shown()!.bucketStartMs, props.granularity)}
                  </Text>
                  <Text class="text-xs font-semibold tabular-nums text-popover-foreground">
                    {`${t("overview.chart.total")} ${formatCompactInteger(rowTotal(shown()!))}`}
                  </Text>
                </View>
                <TooltipSeriesRow
                  dotClass="bg-chart-input"
                  label={t("overview.chart.input")}
                  value={formatCompactInteger(shown()!.inputTokens)}
                />
                <TooltipSeriesRow
                  dotClass="bg-chart-cache-read"
                  label={t("overview.chart.cacheRead")}
                  value={formatCompactInteger(shown()!.cacheReadTokens)}
                />
                <TooltipSeriesRow
                  dotClass="bg-chart-cache-write"
                  label={t("overview.chart.cacheWrite")}
                  value={formatCompactInteger(shown()!.cacheWriteTokens)}
                />
                <TooltipSeriesRow
                  dotClass="bg-chart-output"
                  label={t("overview.chart.output")}
                  value={formatCompactInteger(shown()!.outputTokens)}
                />
              </View>
            </If>
          }
          onHoverChange={({ index }) => hovered.set(index)}
          class="mb-4 ml-10 h-40 rounded-(--radius) focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Grid ticks={4} class="stroke-border/60" />
          <Bar value="inputTokens" stack="tokens" inactiveOpacity={0.35} class="fill-chart-input" />
          <Bar value="cacheReadTokens" stack="tokens" inactiveOpacity={0.35} class="fill-chart-cache-read" />
          <Bar value="cacheWriteTokens" stack="tokens" inactiveOpacity={0.35} class="fill-chart-cache-write" />
          <Bar value="outputTokens" stack="tokens" cornerRadii={{ topLeft: 2, topRight: 2 }} inactiveOpacity={0.35} class="fill-chart-output" />
          <If when={average() > 0}>
            <Grid y={[average()]} class="stroke-chart-output/80" style={{ strokeDasharray: "4 4" }} />
          </If>
          <PlotAxis
            placement="left"
            ticks={4}
            format={(value: number) => formatCompactInteger(value)}
            labelClass="pr-2 text-[10px] tabular-nums text-muted-foreground"
          />
          <PlotAxis
            placement="bottom"
            ticks={Math.min(props.rows.length, 8)}
            lineClass="h-px bg-border"
            format={(value: number) => formatAxisLabel(props.rows[Math.round(value)]?.bucketStartMs ?? 0, props.granularity)}
            labelClass="pt-1.5 text-[10px] tabular-nums text-muted-foreground"
          />
        </Plot>
      </If>
    </Surface>
  );
}

function CacheGauge(props: { rate: number | null; generation: number }) {
  const start = 1.5 * Math.PI;
  const rate = () => Math.max(0, Math.min(1, props.rate ?? 0));
  const label = () => (props.rate == null ? t("overview.metrics.noData") : `${(rate() * 100).toFixed(2)}%`);
  return (
    <View
      class="relative h-[4.5rem] w-36 self-center overflow-hidden"
      accessibilityLabel={t("overview.metrics.cacheHitRate", { rate: label() })}
    >
      <Plot
        data={[{ n: 1 }]}
        interactive={false}
        appearGeneration={1}
        motion={{
          appear: { duration: 420, easing: continuityEase },
          update: { duration: 320, easing: continuityEase },
        }}
        class="size-36"
      >
        <Arc
          startAngle={start}
          endAngle={start + Math.PI}
          innerRadius="74%"
          outerRadius="96%"
          cornerRadius={8}
          class="fill-muted"
        />
        <If when={rate() > 0}>
          <Arc
            startAngle={start}
            endAngle={start + rate() * Math.PI}
            innerRadius="74%"
            outerRadius="96%"
            cornerRadius={8}
            class="fill-chart-cache-read"
          />
        </If>
      </Plot>
      <View class="absolute inset-x-0 bottom-0.5 items-center">
        <Text
          class={
            props.rate == null
              ? "text-sm font-medium text-muted-foreground"
              : "text-xl font-semibold tabular-nums text-foreground"
          }
        >
          {label()}
        </Text>
      </View>
    </View>
  );
}

function MetricCard(props: {
  title: string;
  explanation: string;
  value?: string;
  secondary?: string;
  divider?: boolean;
  children?: JSX.Element;
}) {
  const valueMotion = createMotion();
  let lastValue: string | undefined;
  effect(() => {
    const next = props.value;
    if (lastValue !== undefined && next !== undefined && next !== lastValue) {
      if (reduceMotion()) {
        void valueMotion.play({
          keyframes: [{ opacity: 0.45 }, { opacity: 1 }],
          duration: motion.reducedFadeDuration,
          easing: "easeOut",
          ignoreReduceMotion: true,
        });
      } else {
        void valueMotion.play({
          keyframes: [
            { opacity: 0.55, scale: 0.96, translateY: 3 },
            { opacity: 1, scale: 1, translateY: 0 },
          ],
          duration: 220,
          easing: continuityEase,
        });
      }
    }
    lastValue = next;
  });
  return (
    <View
      class={`min-w-40 min-h-[7.25rem] flex-1 justify-between gap-2.5 p-4 ${
        props.divider ? "border-l border-border" : ""
      }`}
    >
      <View class="flex-row items-center gap-1">
        <Text class="text-xs font-medium text-muted-foreground">{props.title}</Text>
        <InfoTip
          accessibilityLabel={t("overview.metrics.explain", { name: props.title })}
          content={props.explanation}
        />
      </View>
      <If when={props.children}>
        {props.children}
      </If>
      <If when={!props.children}>
        <View class="gap-1" style={valueMotion.style}>
          <Text class="text-2xl font-semibold tabular-nums text-foreground">{props.value ?? ""}</Text>
          <Text class="text-xs tabular-nums text-muted-foreground">{props.secondary ?? ""}</Text>
        </View>
      </If>
    </View>
  );
}

const MONTH_KEYS = [
  "overview.calendar.months.m1",
  "overview.calendar.months.m2",
  "overview.calendar.months.m3",
  "overview.calendar.months.m4",
  "overview.calendar.months.m5",
  "overview.calendar.months.m6",
  "overview.calendar.months.m7",
  "overview.calendar.months.m8",
  "overview.calendar.months.m9",
  "overview.calendar.months.m10",
  "overview.calendar.months.m11",
  "overview.calendar.months.m12",
] as const;

function CalendarChart(props: { calendar: ContributionCalendarData; generation: number }) {
  const hovered = signal<number | null>(null);
  const shown = () => props.calendar.cells[hovered() ?? -1];
  const monthTickValues = () => props.calendar.monthTicks.map((tick) => tick.weekIndex);
  const monthLabel = (weekIndex: number) => {
    const rounded = Math.round(weekIndex);
    const tick = props.calendar.monthTicks.find((item) => item.weekIndex === rounded);
    if (!tick) return "";
    return t(MONTH_KEYS[tick.monthIndex] ?? MONTH_KEYS[0]);
  };
  return (
    <Surface class="gap-2.5 p-4">
      <View class="flex-row items-center justify-between gap-3">
        <Text class="text-sm font-medium text-foreground">{t("overview.calendar.title")}</Text>
        <View class="flex-row items-center gap-1.5">
          <Text class="text-xs text-muted-foreground">{t("overview.calendar.less")}</Text>
          <View class="flex-row items-center gap-1">
            {CALENDAR_LEVEL_CLASSES.map((cls) => (
              <View class={`size-2.5 rounded-sm ${cls}`} />
            ))}
          </View>
          <Text class="text-xs text-muted-foreground">{t("overview.calendar.more")}</Text>
        </View>
      </View>
      <Plot
        data={props.calendar.cells}
        xScale={{ type: "band", domain: props.calendar.weeks, paddingInner: 0.2 }}
        yScale={{ type: "band", domain: ["0", "1", "2", "3", "4", "5", "6"], paddingInner: 0.2 }}
        colorScale={{
          type: "ordinal",
          domain: ["0", "1", "2", "3", "4"],
          range: [
            token("chart-calendar-0"),
            token("chart-calendar-1"),
            token("chart-calendar-2"),
            token("chart-calendar-3"),
            token("chart-calendar-4"),
          ],
        }}
        accessibilityLabel={t("overview.calendar.title")}
        accessibilityValue={
          shown()
            ? {
                now: shown()!.tokens,
                text: t("overview.calendar.tokens", {
                  date: shown()!.date,
                  tokens: formatInteger(shown()!.tokens),
                }),
              }
            : undefined
        }
        appearGeneration={1}
        motion={{
          appear: { duration: 360, easing: continuityEase },
          update: { duration: 280, easing: continuityEase },
          enter: { duration: 120 },
          exit: { duration: 160 },
        }}
        tooltipPlacement="pointer"
        tooltipOffset={10}
        tooltipContent={
          <If when={shown()}>
            <View class="gap-0.5 rounded-(--radius) border border-border bg-popover px-2.5 py-1.5 shadow-lg">
              <Text class="text-xs font-semibold tabular-nums text-popover-foreground">{shown()!.date}</Text>
              <Text class="text-xs tabular-nums text-muted-foreground">
                {t("overview.calendar.tooltipTokens", { tokens: formatInteger(shown()!.tokens) })}
              </Text>
            </View>
          </If>
        }
        onHoverChange={({ index }) => hovered.set(index)}
        class="mb-5 h-[6.5rem] rounded-(--radius) focus-visible:ring-2 focus-visible:ring-ring"
      >
        <Cell
          x="week"
          y="weekday"
          color="level"
          cornerRadii={2}
          inactiveOpacity={0.45}
          hoverCellClass="rounded-sm outline-2 outline-foreground"
        />
        <PlotAxis
          placement="bottom"
          tickValues={monthTickValues()}
          format={monthLabel}
          labelClass="pt-1.5 text-[10px] text-muted-foreground"
        />
      </Plot>
    </Surface>
  );
}

function AppliedModelsChip(props: { count: number; onClear: () => void }) {
  const chipMotion = createMotion({
    enter: {
      keyframes: [
        { opacity: 0, scale: 0.9 },
        { opacity: 1, scale: 1 },
      ],
      duration: 160,
      easing: "easeOut",
    },
  });
  return (
    <View
      style={chipMotion.style}
      class="min-h-8 flex-row items-center gap-1 rounded-full border border-primary/30 bg-primary/10 pl-2.5 pr-1"
    >
      <Text class="text-xs font-medium text-primary">
        {t("overview.range.selectedModels", { count: String(props.count) })}
      </Text>
      <IconButton
        size="sm"
        label={t("overview.range.clearModels")}
        icon="x"
        testID="overview-clear-models"
        onPress={props.onClear}
      />
    </View>
  );
}

export function Overview() {
  const { calls: log, providers: providersCatalog } = useAppServices();
  const overview = signal(emptyOverview);
  const yearSeries = signal<TokenUsageBucket[]>([]);
  const yearEndMs = signal(Date.now());
  const loading = signal(true);
  const readError = signal("");
  const preset = signal<Preset>("month");
  const quick = signal<QuickPreset | null>(null);
  const customOpen = signal(false);
  const customStart = signal("");
  const customEnd = signal("");
  const customRange = signal<TimeRange | null>(null);
  const selectedModels = signal<string[]>([]);
  const appliedModels = signal<string[]>([]);
  const refreshVersion = signal(0);
  const providers = signal<ProvidersSnapshot>({ providers: [] });
  const chartReveal = createMotion();
  const metricsReveal = createMotion();
  const calendarReveal = createMotion();
  let active = true;
  let initialized = false;
  const sync = new SnapshotSync();
  const yearSync = new SnapshotSync();
  void providersCatalog.snapshot().then((snapshot) => {
    if (active) providers.set(snapshot);
  }).catch(() => undefined);

  const playResultsReveal = () => {
    playSectionReveal(chartReveal, 0);
    playSectionReveal(metricsReveal, 20);
    playSectionReveal(calendarReveal, 40);
  };

  const selectedRange = (): TimeRange | null => {
    if (preset() === "custom") return customRange();
    return presetRange(preset() as Exclude<Preset, "custom">);
  };

  const loadRange = (range: TimeRange, hashes: string[]) => {
    const revision = sync.begin();
    loading.set(!initialized);
    readError.set("");
    void log.overview(range.startMs, range.endMs, hashes, null).then((next) => {
      if (active && sync.isLatest(revision)) {
        overview.set(next);
        playResultsReveal();
      }
    }).catch((cause: unknown) => {
      if (active && sync.isLatest(revision)) readError.set(errorText(cause));
    }).finally(() => {
      if (active && sync.isLatest(revision)) {
        loading.set(false);
        initialized = true;
      }
    });
  };

  const loadYear = (hashes: string[]) => {
    const revision = yearSync.begin();
    const nowMs = Date.now();
    void log.overview(null, null, hashes, null).then((next) => {
      if (active && yearSync.isLatest(revision)) {
        yearEndMs.set(nowMs);
        yearSeries.set(next.tokenUsageSeries);
      }
    }).catch(() => undefined);
  };

  effect(() => {
    const range = selectedRange();
    const hashes = appliedModels();
    const _tick = refreshVersion();
    if (!range) return;
    loadRange(range, hashes);
  });

  effect(() => {
    const hashes = appliedModels();
    const _tick = refreshVersion();
    loadYear(hashes);
  });

  cleanup(() => {
    active = false;
    sync.invalidate();
    yearSync.invalidate();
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
  const calendar = () => buildContributionCalendar(yearSeries(), yearEndMs());
  const metrics = () => overview().metrics;
  const inputTokens = () => Math.max(0, metrics().promptTokens - metrics().cacheReadTokens - metrics().cacheWriteTokens);
  const outputTokens = () => Math.max(0, metrics().tokenUsage - metrics().promptTokens);
  const cacheHit = () => calculateRate(metrics().cacheReadTokens, metrics().cacheReadTokens + inputTokens());
  const cacheReuse = () => calculateRate(
    metrics().cacheReadTokens,
    metrics().cacheReadTokens + metrics().cacheWriteTokens + inputTokens(),
  );
  const successfulCallRate = () => calculateRate(metrics().successfulCalls, metrics().llmCalls);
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
  const customTouchedInvalid = () =>
    (customStart().trim().length > 0 || customEnd().trim().length > 0) && !customValid();
  const customRangeSummary = () => {
    const range = customRange();
    if (preset() !== "custom" || !range) return "";
    return `${formatTimeInput(new Date(range.startMs))} – ${formatTimeInput(new Date(range.endMs))}`;
  };
  const openCustom = (open: boolean) => {
    if (open) {
      selectedModels.set(appliedModels());
      if (!customStart() && !customEnd()) {
        const now = new Date();
        customEnd.set(formatTimeInput(now));
        customStart.set(formatTimeInput(new Date(now.getTime() - 60 * 60_000)));
      }
    }
    customOpen.set(open);
  };
  const applyCustom = () => {
    const startMs = parseTimeInput(customStart());
    const endMs = parseTimeInput(customEnd());
    if (startMs == null || endMs == null || startMs >= endMs) return;
    customRange.set({ startMs, endMs });
    appliedModels.set(selectedModels());
    quick.set(null);
    preset.set("custom");
    customOpen.set(false);
  };
  const selectQuick = (which: QuickPreset, durationMs: number) => {
    const end = new Date();
    const start = new Date(end.getTime() - durationMs);
    customStart.set(formatTimeInput(start));
    customEnd.set(formatTimeInput(end));
    customRange.set({ startMs: start.getTime(), endMs: end.getTime() });
    appliedModels.set(selectedModels());
    quick.set(which);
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
  const clearAppliedModels = () => {
    configureReflowLayout(160);
    selectedModels.set([]);
    appliedModels.set([]);
  };

  return (
    <PageScroll contentClass="gap-3" bottomClass="pb-4">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <ChoiceGroup
            label={t("overview.range.label")}
            value={preset() === "custom" ? "" : preset()}
            options={[
              { value: "ten-minutes", title: t("overview.range.tenMinutes"), testID: "overview-preset-ten-minutes" },
              { value: "hour", title: t("overview.range.hour"), testID: "overview-preset-hour" },
              { value: "today", title: t("overview.range.today"), testID: "overview-preset-today" },
              { value: "week", title: t("overview.range.week"), testID: "overview-preset-week" },
              { value: "month", title: t("overview.range.month"), testID: "overview-preset-month" },
            ]}
            onChange={(value) => {
              quick.set(null);
              preset.set(value as Exclude<Preset, "custom">);
              customOpen.set(false);
            }}
          />
          <Popover
            open={customOpen()}
            align="start"
            onOpenChange={openCustom}
            trigger={
              <Button
                variant={preset() === "custom" ? "primary" : "secondary"}
                size="sm"
                label={
                  appliedModels().length > 0
                    ? t("overview.range.customCount", { count: String(appliedModels().length) })
                    : t("overview.range.custom")
                }
                accessibilityLabel={t("overview.range.custom")}
                testID="overview-custom"
              />
            }
          >
            <View class="gap-3" accessibilityLabel={t("overview.range.custom")}>
              <ChoiceGroup
                label={t("overview.range.custom")}
                value={quick() ?? ""}
                options={[
                  { value: "four-hours", title: t("overview.range.fourHours") },
                  { value: "twenty-four-hours", title: t("overview.range.twentyFourHours") },
                ]}
                onChange={(value) => {
                  if (value === "four-hours") selectQuick("four-hours", 4 * 60 * 60_000);
                  else if (value === "twenty-four-hours") selectQuick("twenty-four-hours", 24 * 60 * 60_000);
                }}
              />
              <Field
                label={t("overview.range.start")}
                value={customStart()}
                placeholder={t("overview.range.startPlaceholder")}
                invalid={customTouchedInvalid()}
                testID="overview-custom-start"
                onChange={(value) => {
                  quick.set(null);
                  customStart.set(value);
                }}
              />
              <Field
                label={t("overview.range.end")}
                value={customEnd()}
                placeholder={t("overview.range.endPlaceholder")}
                invalid={customTouchedInvalid()}
                testID="overview-custom-end"
                onChange={(value) => {
                  quick.set(null);
                  customEnd.set(value);
                }}
              />
              <If when={customTouchedInvalid()}>
                <Text class="text-xs text-destructive">{t("overview.range.invalid")}</Text>
              </If>
              <View class="gap-1.5">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs text-muted-foreground">{t("overview.range.models")}</Text>
                  <If when={selectedModels().length > 0}>
                    <Button
                      variant="ghost"
                      size="sm"
                      label={t("overview.range.clearModels")}
                      onPress={() => selectedModels.set([])}
                    />
                  </If>
                </View>
                <If when={groups().length === 0}>
                  <Text class="text-xs text-muted-foreground">{t("overview.range.modelsEmpty")}</Text>
                </If>
                <If when={groups().length > 0}>
                  <Scroll class="max-h-44" contentClass="gap-2 pr-2">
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
                  </Scroll>
                </If>
              </View>
              <View class="flex-row justify-end gap-1.5">
                <Button size="sm" label={t("common.cancel")} onPress={() => customOpen.set(false)} />
                <Button variant="primary" size="sm" label={t("overview.range.apply")} disabled={!customValid()} testID="overview-custom-apply" onPress={applyCustom} />
              </View>
            </View>
          </Popover>
          <If when={appliedModels().length > 0}>
            <AppliedModelsChip count={appliedModels().length} onClear={clearAppliedModels} />
          </If>
        </View>
        <View class="flex-row items-center gap-2">
          <If when={customRangeSummary()}>
            <Text class="text-xs tabular-nums text-muted-foreground">{customRangeSummary()}</Text>
          </If>
          <IconButton
            size="md"
            variant="outline"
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
        <View class="gap-3">
          <View style={chartReveal.style}>
            <TokenChart
              rows={rows()}
              granularity={overview().tokenUsageGranularity}
              loading={loading()}
            />
          </View>
          <View style={metricsReveal.style}>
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
                divider
                title={t("overview.metrics.calls")}
                explanation={[
                  t("overview.tooltip.callsIntro"),
                  "",
                  t("overview.tooltip.callsTotal", { count: formatMetricValue(metrics().llmCalls) }),
                  t("overview.tooltip.callsSuccess", { count: formatMetricValue(metrics().successfulCalls) }),
                  t("overview.tooltip.callsFailed", { count: formatMetricValue(metrics().failedCalls) }),
                  t("overview.tooltip.callsSuccessRate", { rate: rateLabel(successfulCallRate()) }),
                ].join("\n")}
                value={formatCompactInteger(metrics().llmCalls)}
                secondary={t("overview.metrics.successFailed", {
                  successful: formatCompactInteger(metrics().successfulCalls),
                  failed: formatCompactInteger(metrics().failedCalls),
                })}
              />
              <MetricCard
                divider
                title={t("overview.metrics.tokens")}
                explanation={[
                  t("overview.tooltip.tokensIntro"),
                  "",
                  t("overview.tooltip.tokensTotal", { tokens: formatMetricValue(metrics().tokenUsage) }),
                  t("overview.tooltip.tokensPrompt", { tokens: formatMetricValue(metrics().promptTokens) }),
                  t("overview.tooltip.tokensOutput", { tokens: formatMetricValue(outputTokens()) }),
                  t("overview.tooltip.tokensInput", { tokens: formatMetricValue(inputTokens()) }),
                  t("overview.tooltip.tokensCacheRead", { tokens: formatMetricValue(metrics().cacheReadTokens) }),
                  t("overview.tooltip.tokensCacheWrite", { tokens: formatMetricValue(metrics().cacheWriteTokens) }),
                  "",
                  t("overview.tooltip.tokensCacheNote"),
                ].join("\n")}
                value={formatCompactInteger(metrics().tokenUsage)}
                secondary={t("overview.metrics.prompt", { tokens: formatCompactInteger(metrics().promptTokens) })}
              />
              <MetricCard
                divider
                title={t("overview.metrics.cost")}
                explanation={[
                  t("overview.tooltip.costIntro"),
                  t("overview.tooltip.costStrategy", { rate: rateLabel(cacheHit()) }),
                  "",
                  t("overview.tooltip.costInput", { tokens: formatMetricValue(inputTokens()), price: String(DEFAULT_PRICING.inputPerMillion), cost: formatUSD(costs().input) }),
                  t("overview.tooltip.costOutput", { tokens: formatMetricValue(outputTokens()), price: String(DEFAULT_PRICING.outputPerMillion), cost: formatUSD(costs().output) }),
                  t("overview.tooltip.costCacheRead", { tokens: formatMetricValue(metrics().cacheReadTokens), price: String(DEFAULT_PRICING.cacheReadPerMillion), cost: formatUSD(costs().cacheRead) }),
                  t("overview.tooltip.costCacheWrite", { tokens: formatMetricValue(metrics().cacheWriteTokens), price: String(DEFAULT_PRICING.cacheWritePerMillion), cost: formatUSD(costs().cacheWrite) }),
                  "",
                  t("overview.tooltip.costTotal", { cost: formatUSD(totalCost()) }),
                ].join("\n")}
                value={formatUSD(totalCost())}
                secondary={t("overview.metrics.cacheCost", { cost: formatUSD(costs().cacheRead + costs().cacheWrite) })}
              />
            </Surface>
          </View>
          <View style={calendarReveal.style}>
            <CalendarChart calendar={calendar()} generation={refreshVersion()} />
          </View>
        </View>
      </If>
    </PageScroll>
  );
}
