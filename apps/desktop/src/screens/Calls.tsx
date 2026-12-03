import { List, cleanup, createMotion, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type { CallDetail, CallRecord, CallsSnapshot } from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { motion } from "../ui/motion";
import { CallStatus, modelLabel, RowButton } from "../ui/Record";
import { Surface } from "../ui/Surface";
import { SnapshotSync } from "./callSync";
export interface CallLog {
  snapshot(): Promise<CallsSnapshot>;
  detail(callId: string): Promise<CallDetail | null>;
  setDetailed(enabled: boolean): Promise<CallsSnapshot>;
  clearDetails(): Promise<CallsSnapshot>;
  clearAll(): Promise<CallsSnapshot>;
}

const emptySnapshot: CallsSnapshot = {
  calls: [],
  detailed: false,
  storage: { callCount: 0, requestCount: 0, chunkCount: 0 },
  degraded: false,
};

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function formatTime(ms: number) {
  return new Date(ms).toLocaleString();
}

function formatMs(value: number | undefined) {
  return value == null ? t("calls.none") : `${value} ms`;
}

function formatCount(value: number | undefined) {
  return value == null ? t("calls.none") : String(value);
}

export function Calls(props: { log: CallLog; onOpen: (callId: string) => void }) {
  const state = signal(emptySnapshot);
  const loading = signal(true);
  const readError = signal("");
  let active = true;
  const sync = new SnapshotSync();
  let refreshing = false;
  let initialized = false;
  const reveal = createMotion({
    enter: { keyframes: [{ opacity: 0, translateY: motion.distance }, { opacity: 1, translateY: 0 }], duration: motion.base, easing: "easeOut" },
  });
  const calls = () => state().calls;

  const refresh = () => {
    if (refreshing || !active) return;
    const ownRevision = sync.begin();
    refreshing = true;
    loading.set(!initialized);
    readError.set("");
    void props.log.snapshot().then((snapshot) => {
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
    <View class="min-h-0 flex-1 gap-4">
      <If when={readError()}>
        <Surface class="gap-2 p-4">
          <Text role="header" class="text-base font-semibold text-foreground">{t("calls.error.status")}</Text>
          <Text class="text-sm text-muted-foreground">{readError()}</Text>
          <Button label={t("common.retry")} variant="primary" loading={loading()} onPress={refresh} />
        </Surface>
      </If>
      <If when={!readError()}>
        <View class="min-h-0 flex-1 gap-4" style={reveal.style}>
          <Surface class="min-h-0 flex-1 gap-2 p-4">
            <View class="flex-row items-center gap-2 px-3">
              <Text class="w-24 shrink-0 text-xs text-muted-foreground">{t("calls.columns.status")}</Text>
              <Text class="min-w-40 flex-1 text-xs text-muted-foreground">{t("calls.columns.model")}</Text>
              <Text class="w-12 shrink-0 text-end text-xs text-muted-foreground">{t("calls.columns.http")}</Text>
              <Text class="w-16 shrink-0 text-end text-xs text-muted-foreground">{t("calls.columns.duration")}</Text>
              <Text class="w-12 shrink-0 text-end text-xs text-muted-foreground">{t("calls.columns.input")}</Text>
              <Text class="w-12 shrink-0 text-end text-xs text-muted-foreground">{t("calls.columns.output")}</Text>
              <Text class="w-12 shrink-0 text-end text-xs text-muted-foreground">{t("calls.columns.total")}</Text>
              <Text class="w-28 shrink-0 text-xs text-muted-foreground">{t("calls.columns.error")}</Text>
            </View>
            <If when={loading() && calls().length === 0}>
              <Text class="px-3 py-8 text-sm text-muted-foreground">{t("calls.loading")}</Text>
            </If>
            <If when={!loading() && calls().length === 0}>
              <Text class="px-3 py-8 text-sm text-muted-foreground">{t("calls.empty")}</Text>
            </If>
            <If when={calls().length > 0}>
              <List each={calls()} keyExtractor={(call: CallRecord) => call.callId} estimatedItemSize={56} class="min-h-0 flex-1">
                {(call) => (
                  <RowButton
                    accessibilityLabel={t("calls.viewNamed", { name: call().displayName })}
                    onPress={() => props.onOpen(call().callId)}
                  >
                    <View class="w-24 shrink-0 flex-row items-center">
                      <CallStatus status={call().status} />
                    </View>
                    <View class="min-w-40 flex-1 overflow-hidden gap-0.5">
                      <Text class="truncate text-sm text-foreground">{call().displayName}</Text>
                      <Text class="truncate font-mono text-xs text-muted-foreground">{modelLabel(call().modelId)}</Text>
                      <Text class="truncate text-xs text-muted-foreground">{formatTime(call().createdAtMs)}</Text>
                    </View>
                    <Text class="w-12 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">{formatCount(call().httpStatus ?? undefined)}</Text>
                    <Text class="w-16 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">{formatMs(call().durationMs ?? undefined)}</Text>
                    <Text class="w-12 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">{formatCount(call().inputTokens ?? undefined)}</Text>
                    <Text class="w-12 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">{formatCount(call().outputTokens ?? undefined)}</Text>
                    <Text class="w-12 shrink-0 text-end font-mono text-xs tabular-nums text-muted-foreground">{formatCount(call().totalTokens ?? undefined)}</Text>
                    <Text class={`w-28 shrink-0 truncate text-xs ${call().errorMessage ? "text-warning" : "text-muted-foreground"}`}>{call().errorMessage || t("calls.none")}</Text>
                  </RowButton>
                )}
              </List>
            </If>
          </Surface>
        </View>
      </If>
    </View>
  );
}