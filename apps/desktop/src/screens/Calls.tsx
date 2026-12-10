import { List, cleanup, computed, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type { CallDetail, CallRecord, CallsSnapshot, Overview } from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { ChoiceGroup } from "../ui/ChoiceGroup";
import { SearchField } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { configureReflowLayout } from "../ui/motion";
import { CallStatus, RowButton } from "../ui/Record";
import { Surface } from "../ui/Surface";
import { SnapshotSync } from "./callSync";
import { formatCompactInteger, formatInteger } from "./overviewTime";
import { useAppServices } from "./services";

export interface CallLog {
  snapshot(): Promise<CallsSnapshot>;
  overview(
    startMs: number | null,
    endMs: number | null,
    modelHashes: string[],
    bucketMs: number | null,
  ): Promise<Overview>;
  detail(callId: string): Promise<CallDetail | null>;
  setDetailed(enabled: boolean): Promise<CallsSnapshot>;
  clearDetails(): Promise<CallsSnapshot>;
  clearAll(): Promise<CallsSnapshot>;
}

type StatusFilter = "all" | "running" | "completed" | "issue";

const emptySnapshot: CallsSnapshot = {
  calls: [],
  detailed: false,
  storage: { callCount: 0, requestCount: 0, chunkCount: 0 },
  degraded: false,
};

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function pad2(value: number) {
  return String(value).padStart(2, "0");
}

function formatTimestamp(ms: number) {
  const date = new Date(ms);
  const now = new Date();
  const time = `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  if (sameDay) return time;
  return `${pad2(date.getMonth() + 1)}/${pad2(date.getDate())} ${time}`;
}

function formatDuration(value: number | null | undefined) {
  if (value == null) return t("calls.none");
  if (value < 1000) return `${Math.round(value)} ms`;
  if (value < 10_000) return `${(value / 1000).toFixed(2)} s`;
  if (value < 60_000) return `${(value / 1000).toFixed(1)} s`;
  const mins = Math.floor(value / 60_000);
  const secs = Math.round((value % 60_000) / 1000);
  return `${mins}m ${secs}s`;
}

function formatTokenCount(value: number | null | undefined) {
  if (value == null) return t("calls.none");
  if (value >= 100_000) return formatCompactInteger(value);
  return formatInteger(value);
}

function formatCost(value: number | null | undefined) {
  if (value == null || value <= 0) return null;
  if (value < 0.0001) return "<$0.0001";
  return `$${value.toFixed(value < 0.01 ? 4 : 2)}`;
}

function splitDisplayName(displayName: string): { model: string; provider: string | null } {
  const idx = displayName.lastIndexOf(" · ");
  if (idx <= 0 || idx >= displayName.length - 3) {
    return { model: displayName, provider: null };
  }
  return {
    model: displayName.slice(0, idx),
    provider: displayName.slice(idx + 3),
  };
}

function httpToneClass(status: number | null | undefined) {
  if (status == null) return "text-muted-foreground";
  if (status >= 500) return "font-medium text-destructive";
  if (status >= 400) return "font-medium text-warning";
  return "text-muted-foreground";
}

function callCachePct(call: CallRecord): number | null {
  const cacheRead = call.cacheReadTokens ?? 0;
  const input = call.inputTokens ?? 0;
  if (cacheRead <= 0) return null;
  const denom = Math.max(input, cacheRead);
  if (denom <= 0) return null;
  return Math.round(Math.min(1, cacheRead / denom) * 100);
}

function matchesFilter(call: CallRecord, status: StatusFilter, query: string): boolean {
  if (status === "running" && call.status !== "running") return false;
  if (status === "completed" && call.status !== "completed") return false;
  if (status === "issue" && call.status !== "error" && call.status !== "cancelled") return false;
  if (!query) return true;
  const q = query.toLowerCase();
  return (
    call.displayName.toLowerCase().includes(q) ||
    call.modelId.toLowerCase().includes(q) ||
    (call.httpStatus != null && String(call.httpStatus).includes(q)) ||
    (call.errorKind != null && call.errorKind.toLowerCase().includes(q))
  );
}

function TokenBar(props: { call: CallRecord }) {
  const output = () => Math.max(0, props.call.outputTokens ?? 0);
  const cacheRead = () => Math.max(0, props.call.cacheReadTokens ?? 0);
  const rawInput = () => Math.max(0, props.call.inputTokens ?? 0);
  const uncachedInput = () => Math.max(0, rawInput() - cacheRead());
  const sum = () => uncachedInput() + cacheRead() + output();
  return (
    <If when={sum() > 0}>
      <View
        accessibilityElementsHidden
        importantForAccessibility="no"
        class="h-1 w-12 flex-row overflow-hidden rounded-full bg-muted"
      >
        <If when={uncachedInput() > 0}>
          <View class="h-full bg-chart-input" style={{ flexGrow: uncachedInput() }} />
        </If>
        <If when={cacheRead() > 0}>
          <View class="h-full bg-chart-cache-read" style={{ flexGrow: cacheRead() }} />
        </If>
        <If when={output() > 0}>
          <View class="h-full bg-chart-output" style={{ flexGrow: output() }} />
        </If>
      </View>
    </If>
  );
}

function SummaryCell(props: {
  label: string;
  value: string;
  secondary?: string;
  secondaryClass?: string;
  divider?: boolean;
}) {
  return (
    <View class={`min-w-0 flex-1 gap-0.5 px-4 py-2.5 ${props.divider ? "border-l border-border/60" : ""}`}>
      <Text class="truncate text-xs text-muted-foreground">{props.label}</Text>
      <View class="flex-row items-baseline gap-2">
        <Text class="truncate text-base font-semibold tabular-nums text-foreground">{props.value}</Text>
        <If when={props.secondary}>
          <Text class={`min-w-0 truncate text-xs tabular-nums ${props.secondaryClass ?? "text-muted-foreground"}`}>
            {props.secondary}
          </Text>
        </If>
      </View>
    </View>
  );
}

function SummaryStrip(props: { calls: CallRecord[] }) {
  const stats = computed(() => {
    const items = props.calls;
    let running = 0;
    let completed = 0;
    let finished = 0;
    let durationSum = 0;
    let durationCount = 0;
    let ttftSum = 0;
    let ttftCount = 0;
    let inputSum = 0;
    let outputSum = 0;
    let totalSum = 0;
    let cacheReadSum = 0;
    let costSum = 0;
    let hasCost = false;

    for (const item of items) {
      if (item.status === "running") {
        running += 1;
      } else {
        finished += 1;
        if (item.status === "completed") completed += 1;
      }
      if (item.durationMs != null) {
        durationSum += item.durationMs;
        durationCount += 1;
      }
      if (item.ttftMs != null) {
        ttftSum += item.ttftMs;
        ttftCount += 1;
      }
      inputSum += item.inputTokens ?? 0;
      outputSum += item.outputTokens ?? 0;
      totalSum += item.totalTokens ?? 0;
      cacheReadSum += item.cacheReadTokens ?? 0;
      if (item.estimatedCostUsd != null && item.estimatedCostUsd > 0) {
        costSum += item.estimatedCostUsd;
        hasCost = true;
      }
    }

    const successRate = finished > 0 ? `${Math.round((completed / finished) * 100)}%` : null;
    const avgDuration = durationCount > 0 ? formatDuration(durationSum / durationCount) : t("calls.none");
    const avgTtft = ttftCount > 0 ? t("calls.summary.avgTtft", { value: formatDuration(ttftSum / ttftCount) }) : undefined;
    const cacheDenom = Math.max(inputSum, cacheReadSum);
    const cacheRate = cacheReadSum > 0 && cacheDenom > 0 ? `${Math.round((cacheReadSum / cacheDenom) * 100)}%` : null;

    return {
      count: formatInteger(items.length),
      countSecondary: running > 0
        ? t("calls.summary.running", { count: running })
        : successRate
          ? t("calls.summary.successRate", { rate: successRate })
          : undefined,
      countSecondaryClass: running > 0 ? "font-medium text-primary" : "text-muted-foreground",
      avgDuration,
      avgTtft,
      totalTokens: totalSum > 0 ? formatCompactInteger(totalSum) : t("calls.none"),
      ioTokens: totalSum > 0
        ? t("calls.summary.ioTokens", {
            input: formatCompactInteger(inputSum),
            output: formatCompactInteger(outputSum),
          })
        : undefined,
      fourthLabel: hasCost ? t("calls.summary.cost") : t("calls.summary.cacheHit"),
      fourthValue: hasCost
        ? (formatCost(costSum) ?? t("calls.none"))
        : (cacheRate ?? t("calls.none")),
      fourthSecondary: hasCost
        ? (cacheRate ? t("calls.row.cache", { rate: cacheRate }) : undefined)
        : (cacheReadSum > 0 ? t("calls.summary.cacheRead", { tokens: formatCompactInteger(cacheReadSum) }) : undefined),
    };
  });

  return (
    <Surface class="flex-row items-stretch overflow-hidden">
      <SummaryCell
        label={t("calls.summary.calls")}
        value={stats().count}
        secondary={stats().countSecondary}
        secondaryClass={stats().countSecondaryClass}
      />
      <SummaryCell
        label={t("calls.summary.avgDuration")}
        value={stats().avgDuration}
        secondary={stats().avgTtft}
        divider
      />
      <SummaryCell
        label={t("calls.summary.tokens")}
        value={stats().totalTokens}
        secondary={stats().ioTokens}
        divider
      />
      <SummaryCell
        label={stats().fourthLabel}
        value={stats().fourthValue}
        secondary={stats().fourthSecondary}
        divider
      />
    </Surface>
  );
}

function CallListRow(props: { call: CallRecord; onOpen: (callId: string, preview?: CallRecord) => void }) {
  const parts = () => splitDisplayName(props.call.displayName);
  const cachePct = () => callCachePct(props.call);
  const cost = () => formatCost(props.call.estimatedCostUsd);

  return (
    <RowButton
      accessibilityLabel={t("calls.viewNamed", { name: props.call.displayName })}
      onPress={() => props.onOpen(props.call.callId, props.call)}
    >
      <View class="w-[5.5rem] shrink-0 flex-row items-center">
        <CallStatus status={props.call.status} />
      </View>

      <View class="min-w-44 flex-1 overflow-hidden gap-1">
        <View class="min-w-0 flex-row items-center gap-1.5">
          <Text class="min-w-0 truncate text-sm font-medium text-foreground">{parts().model}</Text>
          <If when={parts().provider}>
            {(provider) => (
              <View class="shrink-0 rounded-sm border border-border/70 bg-muted/60 px-1.5 py-0.5">
                <Text class="text-xs text-muted-foreground">{provider()}</Text>
              </View>
            )}
          </If>
          <If when={props.call.fast}>
            <Icon name="zap" size="xs" tone="warning" />
          </If>
        </View>

        <View class="min-w-0 flex-row items-center gap-2">
          <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">
            {formatTimestamp(props.call.createdAtMs)}
          </Text>
          <If when={props.call.status === "error" && props.call.errorKind}>
            <Text class="min-w-0 truncate text-xs text-destructive">{props.call.errorKind}</Text>
          </If>
          <If when={props.call.status !== "error" && cachePct() != null}>
            <Text class="shrink-0 text-xs tabular-nums text-chart-cache-read">
              {t("calls.row.cache", { rate: `${cachePct()}%` })}
            </Text>
          </If>
          <If when={cost()}>
            {(value) => (
              <Text class="shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{value()}</Text>
            )}
          </If>
        </View>
      </View>

      <View class="w-11 shrink-0 items-end">
        <Text class={`font-mono text-xs tabular-nums ${httpToneClass(props.call.httpStatus)}`}>
          {props.call.httpStatus == null ? t("calls.none") : String(props.call.httpStatus)}
        </Text>
      </View>

      <View class="w-[4.75rem] shrink-0 items-end gap-0.5">
        <Text
          class={`font-mono text-xs tabular-nums ${
            props.call.durationMs == null ? "text-muted-foreground" : "text-foreground"
          }`}
        >
          {formatDuration(props.call.durationMs)}
        </Text>
        <If when={props.call.ttftMs != null}>
          <Text class="font-mono text-xs tabular-nums text-muted-foreground">
            {t("calls.row.ttft", { value: formatDuration(props.call.ttftMs) })}
          </Text>
        </If>
      </View>

      <Text class="w-16 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">
        {formatTokenCount(props.call.inputTokens)}
      </Text>

      <Text class="w-14 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">
        {formatTokenCount(props.call.outputTokens)}
      </Text>

      <View class="w-16 shrink-0 items-end gap-1">
        <Text
          class={`font-mono text-xs tabular-nums ${
            props.call.totalTokens == null ? "text-muted-foreground" : "font-medium text-foreground"
          }`}
        >
          {formatTokenCount(props.call.totalTokens)}
        </Text>
        <TokenBar call={props.call} />
      </View>

      <View class="w-4 shrink-0 items-center justify-center opacity-35 transition duration-120 ease-out group-hover:translate-x-0.5 group-hover:opacity-100 motion-reduce:transition-none motion-reduce:group-hover:translate-x-0">
        <Icon name="chevronRight" size="xs" tone="muted" />
      </View>
    </RowButton>
  );
}

export function Calls(props: { onOpen: (callId: string, preview?: CallRecord) => void }) {
  const { calls: callLog } = useAppServices();
  const state = signal(emptySnapshot);
  const loading = signal(true);
  const readError = signal("");
  const statusFilter = signal<StatusFilter>("all");
  const searchQuery = signal("");
  let active = true;
  const sync = new SnapshotSync();
  let refreshing = false;
  let initialized = false;

  const calls = () => state().calls;
  const isFiltered = () => statusFilter() !== "all" || searchQuery().trim().length > 0;
  const filteredCalls = computed(() => {
    const status = statusFilter();
    const query = searchQuery().trim();
    if (status === "all" && !query) return calls();
    return calls().filter((item) => matchesFilter(item, status, query));
  });

  const resetFilters = () => {
    configureReflowLayout(220);
    statusFilter.set("all");
    searchQuery.set("");
  };

  const refresh = () => {
    if (refreshing || !active) return;
    const ownRevision = sync.begin();
    refreshing = true;
    loading.set(!initialized);
    readError.set("");
    void callLog.snapshot().then((snapshot) => {
      if (active && sync.isLatest(ownRevision)) state.set(snapshot);
    }).catch((cause: unknown) => {
      if (active && sync.isLatest(ownRevision)) readError.set(errorText(cause));
    }).finally(() => {
      refreshing = false;
      if (active && sync.isLatest(ownRevision)) {
        loading.set(false);
        initialized = true;
      }
    });
  };
  void refresh();
  const id = setInterval(() => void refresh(), 2000);
  cleanup(() => {
    active = false;
    sync.invalidate();
    clearInterval(id);
  });

  return (
    <View class="min-h-0 flex-1 gap-3 px-4 pb-4">
      <If when={readError()}>
        <Surface class="gap-2 p-4">
          <Text role="header" class="text-base font-semibold text-foreground">{t("calls.error.status")}</Text>
          <Text class="text-sm text-muted-foreground">{readError()}</Text>
          <Button label={t("common.retry")} variant="primary" loading={loading()} onPress={refresh} />
        </Surface>
      </If>

      <If when={!readError()}>
        <View class="min-h-0 flex-1 gap-3">
          <If when={calls().length > 0}>
            <SummaryStrip calls={filteredCalls()} />

            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <ChoiceGroup
                label={t("calls.filter.label")}
                value={statusFilter()}
                options={[
                  { value: "all", title: t("calls.filter.all"), testID: "calls-filter-all" },
                  { value: "running", title: t("calls.filter.running"), testID: "calls-filter-running" },
                  { value: "completed", title: t("calls.filter.completed"), testID: "calls-filter-completed" },
                  { value: "issue", title: t("calls.filter.issue"), testID: "calls-filter-issue" },
                ]}
                onChange={(value) => {
                  configureReflowLayout(220);
                  statusFilter.set(value as StatusFilter);
                }}
              />

              <View class="flex-row items-center gap-2">
                <If when={isFiltered()}>
                  <Text class="font-mono text-xs tabular-nums text-muted-foreground">
                    {t("calls.filter.count", {
                      shown: filteredCalls().length,
                      total: calls().length,
                    })}
                  </Text>
                </If>
                <View class="w-56">
                  <SearchField
                    value={searchQuery()}
                    placeholder={t("calls.filter.search")}
                    accessibilityLabel={t("calls.filter.search")}
                    testID="calls-search"
                    onChange={(value) => {
                      configureReflowLayout(220);
                      searchQuery.set(value);
                    }}
                  />
                </View>
              </View>
            </View>
          </If>

          <Surface class="min-h-0 flex-1 overflow-hidden">
            <View class="flex-row items-center gap-2.5 border-b border-border/80 bg-muted/35 px-4 py-2">
              <Text class="w-[5.5rem] shrink-0 text-xs font-medium text-muted-foreground">{t("calls.columns.status")}</Text>
              <Text class="min-w-44 flex-1 text-xs font-medium text-muted-foreground">{t("calls.columns.model")}</Text>
              <Text class="w-11 shrink-0 text-end text-xs font-medium text-muted-foreground">{t("calls.columns.http")}</Text>
              <Text class="w-[4.75rem] shrink-0 text-end text-xs font-medium text-muted-foreground">{t("calls.columns.duration")}</Text>
              <Text class="w-16 shrink-0 text-end text-xs font-medium text-muted-foreground">{t("calls.columns.input")}</Text>
              <Text class="w-14 shrink-0 text-end text-xs font-medium text-muted-foreground">{t("calls.columns.output")}</Text>
              <Text class="w-16 shrink-0 text-end text-xs font-medium text-muted-foreground">{t("calls.columns.total")}</Text>
              <View class="w-4 shrink-0" />
            </View>

            <If when={loading() && calls().length === 0}>
              <View class="flex-1 items-center justify-center gap-3 px-6 py-12">
                <View class="size-10 items-center justify-center rounded-(--radius-lg) border border-border/70 bg-muted/40">
                  <Icon name="list" size="lg" tone="muted" />
                </View>
                <Text class="text-sm text-muted-foreground">{t("calls.loading")}</Text>
              </View>
            </If>

            <If when={!loading() && calls().length === 0}>
              <View class="flex-1 items-center justify-center gap-3 px-6 py-12">
                <View class="size-10 items-center justify-center rounded-(--radius-lg) border border-border/70 bg-muted/40">
                  <Icon name="list" size="lg" tone="muted" />
                </View>
                <Text class="max-w-md text-center text-sm text-muted-foreground">{t("calls.empty")}</Text>
              </View>
            </If>

            <If when={calls().length > 0 && filteredCalls().length === 0}>
              <View class="flex-1 items-center justify-center gap-3 px-6 py-12">
                <View class="size-10 items-center justify-center rounded-(--radius-lg) border border-border/70 bg-muted/40">
                  <Icon name="search" size="lg" tone="muted" />
                </View>
                <Text class="text-sm text-muted-foreground">{t("calls.filter.empty")}</Text>
                <Button size="sm" label={t("calls.filter.reset")} onPress={resetFilters} />
              </View>
            </If>

            <If when={filteredCalls().length > 0}>
              <List
                each={filteredCalls()}
                keyExtractor={(call: CallRecord) => call.callId}
                estimatedItemSize={60}
                class="min-h-0 flex-1"
              >
                {(call) => <CallListRow call={call()} onOpen={props.onOpen} />}
              </List>
            </If>
          </Surface>
        </View>
      </If>
    </View>
  );
}
