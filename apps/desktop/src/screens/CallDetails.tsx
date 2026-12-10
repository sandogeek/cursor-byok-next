import { createMotion, effect, reduceMotion, resource, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type { CallDetail as CallDetailRecord, CallRecord } from "cursor-byok-next/native";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { continuityEase, motion } from "../ui/motion";
import { CallStatus, CodeBlock, FieldRow, modelLabel } from "../ui/Record";
import { PageScroll } from "../ui/ScrollArea";
import { Surface } from "../ui/Surface";
import { useAppServices } from "./services";

export interface CallInspector {
  detail(callId: string): Promise<CallDetailRecord | null>;
}

function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

function show(value: string | number | undefined | null) {
  if (value == null || value === "") return t("calls.none");
  return String(value);
}

function timing(value: number | undefined | null) {
  return value == null ? t("calls.none") : `${value} ms`;
}

function pretty(value: string) {
  try {
    return JSON.stringify(JSON.parse(value), null, 2);
  } catch {
    return value;
  }
}

function yesNo(value: boolean) {
  return value ? t("common.yes") : t("common.no");
}

function usd(value: number | null | undefined) {
  if (value == null) return t("calls.none");
  return `$${value.toFixed(value < 0.01 ? 4 : 2)}`;
}

function CallFields(props: { call: CallRecord }) {
  const current = () => props.call;
  return (
    <Surface class="gap-3 p-4">
      <View class="flex-row items-center justify-between gap-3">
        <View class="gap-1">
          <Text role="header" class="text-base font-semibold text-foreground">{current().displayName}</Text>
          <Text class="select-text font-mono text-xs text-muted-foreground">{modelLabel(current().modelId)}</Text>
        </View>
        <CallStatus status={current().status} />
      </View>
      <FieldRow label={t("calls.detail.fields.callId")} value={show(current().callId)} mono />
      <FieldRow label={t("calls.detail.fields.runId")} value={show(current().runId)} mono />
      <FieldRow label={t("calls.detail.fields.conversationId")} value={show(current().conversationId)} mono />
      <FieldRow label={t("calls.detail.fields.index")} value={show(current().providerCallIndex)} />
      <FieldRow label={t("calls.detail.fields.modelHash")} value={show(current().modelHash)} mono />
      <FieldRow label={t("calls.detail.fields.providerType")} value={show(current().providerType)} />
      <FieldRow label={t("calls.detail.fields.providerUrl")} value={show(current().providerUrl)} mono />
      <FieldRow label={t("calls.detail.fields.requestType")} value={show(current().requestType)} />
      <FieldRow label={t("calls.detail.fields.requestUrl")} value={show(current().requestUrl)} mono />
      <FieldRow label={t("calls.detail.fields.reasoning")} value={show(current().reasoningEffort)} />
      <FieldRow label={t("calls.detail.fields.fast")} value={yesNo(current().fast)} />
      <FieldRow label={t("calls.detail.fields.finish")} value={show(current().finishReason)} />
      <FieldRow label={t("calls.detail.fields.http")} value={show(current().httpStatus)} />
      <FieldRow label={t("calls.detail.fields.created")} value={`${current().createdAtMs} · ${new Date(current().createdAtMs).toLocaleString()}`} />
      <FieldRow label={t("calls.detail.fields.duration")} value={timing(current().durationMs)} />
      <FieldRow label={t("calls.detail.fields.responseHeaders")} value={timing(current().responseHeadersMs)} />
      <FieldRow label={t("calls.detail.fields.ttfr")} value={timing(current().ttfrMs)} />
      <FieldRow label={t("calls.detail.fields.ttft")} value={timing(current().ttftMs)} />
      <FieldRow label={t("calls.detail.fields.input")} value={show(current().inputTokens)} />
      <FieldRow label={t("calls.detail.fields.output")} value={show(current().outputTokens)} />
      <FieldRow label={t("calls.detail.fields.total")} value={show(current().totalTokens)} />
      <FieldRow label={t("calls.detail.fields.cacheRead")} value={show(current().cacheReadTokens)} />
      <FieldRow label={t("calls.detail.fields.cacheWrite")} value={show(current().cacheWriteTokens)} />
      <FieldRow label={t("calls.detail.fields.estimatedCost")} value={usd(current().estimatedCostUsd)} />
      <FieldRow label={t("calls.detail.fields.reasoningTokens")} value={show(current().reasoningTokens)} />
      <FieldRow label={t("calls.detail.fields.messages")} value={show(current().messageCount)} />
      <FieldRow label={t("calls.detail.fields.tools")} value={show(current().toolCount)} />
      <FieldRow label={t("calls.detail.fields.requestBytes")} value={show(current().requestBytes)} />
      <FieldRow label={t("calls.detail.fields.responseBytes")} value={show(current().responseBytes)} />
      <FieldRow label={t("calls.detail.fields.responseChunks")} value={show(current().responseChunkCount)} />
      <FieldRow label={t("calls.detail.fields.detailed")} value={yesNo(current().detailed)} />
      <FieldRow label={t("calls.detail.fields.errorKind")} value={show(current().errorKind)} />
      <FieldRow label={t("calls.detail.fields.errorMessage")} value={show(current().errorMessage)} />
    </Surface>
  );
}

export function CallDetails(props: {
  callId: string;
  preview?: CallRecord | null;
  closing?: () => boolean;
  onExited?: () => void;
  onBack: () => void;
}) {
  const { calls } = useAppServices();
  const state = resource(() => calls.detail(props.callId));
  const detail = () => state();
  const summaryCall = () => detail()?.call ?? props.preview ?? null;
  const request = () => detail()?.request;
  const chunks = () => detail()?.chunks ?? [];
  const response = () => chunks().map((chunk) => chunk.data).join("");
  const responseBytes = () => chunks().reduce((total, chunk) => total + chunk.byteCount, 0);

  const shellMotion = createMotion({
    enter: reduceMotion()
      ? {
          keyframes: [{ opacity: 0 }, { opacity: 1 }],
          duration: motion.reducedFadeDuration,
          easing: "easeOut",
          ignoreReduceMotion: true,
        }
      : {
          keyframes: {
            opacity: [
              { offset: 0, value: 0, easing: "easeOut" },
              { offset: 0.4, value: 1 },
              { offset: 1, value: 1 },
            ],
            translateX: [
              { offset: 0, value: 26, easing: continuityEase },
              { offset: 1, value: 0 },
            ],
          },
          duration: 300,
        },
  });

  const bodyMotion = createMotion({
    enter: reduceMotion()
      ? {
          keyframes: [{ opacity: 0 }, { opacity: 1 }],
          duration: motion.reducedFadeDuration,
          easing: "easeOut",
          ignoreReduceMotion: true,
        }
      : {
          keyframes: {
            opacity: [
              { offset: 0, value: 0 },
              { offset: 0.45, value: 0, easing: "easeOut" },
              { offset: 1, value: 1 },
            ],
          },
          duration: 300,
        },
  });

  const exitMotion = createMotion();
  let exiting = false;
  effect(() => {
    const closing = Boolean(props.closing?.());
    if (closing && !exiting) {
      exiting = true;
      const exitPromise = reduceMotion()
        ? exitMotion.play({
            keyframes: [{ opacity: 1 }, { opacity: 0 }],
            duration: motion.reducedFadeDuration,
            easing: "easeOut",
            ignoreReduceMotion: true,
          })
        : exitMotion.play({
            keyframes: {
              opacity: [
                { offset: 0, value: 1, easing: "easeIn" },
                { offset: 1, value: 0 },
              ],
              translateX: [
                { offset: 0, value: 0, easing: continuityEase },
                { offset: 1, value: 26 },
              ],
            },
            duration: 200,
          });
      void exitPromise.finally(() => {
        props.onExited?.();
      });
    } else if (!closing && exiting) {
      exiting = false;
      exitMotion.reset();
    }
  });

  return (
    <View class="min-h-0 flex-1" style={exitMotion.style}>
      <View class="min-h-0 flex-1 gap-4 bg-background" style={shellMotion.style}>
      <View class="flex-row items-center justify-between gap-3 px-4">
        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
          <Button size="sm" accessibilityLabel={t("common.back")} onPress={props.onBack}>
            <Icon name="arrowLeft" size="xs" tone="foreground" />
            <Text class="text-xs font-medium text-foreground">{t("common.back")}</Text>
          </Button>
          <If when={summaryCall()}>
            {(call) => (
              <View class="min-w-0 flex-1 flex-row items-center gap-2">
                <Text class="min-w-0 truncate text-sm font-semibold text-foreground">
                  {call().displayName}
                </Text>
                <CallStatus status={call().status} />
              </View>
            )}
          </If>
        </View>
      </View>
      <If when={state.error()}>
        <Surface class="mx-4 gap-2 p-4">
          <Text role="header" class="text-base font-semibold text-foreground">{t("calls.error.detail")}</Text>
          <Text class="text-sm text-muted-foreground">{errorText(state.error())}</Text>
          <Button label={t("common.retry")} variant="primary" loading={state.loading()} onPress={() => state.refetch()} />
        </Surface>
      </If>
      <If when={state.loading() && !detail()}>
        <Surface class="mx-4 items-center gap-2 p-8">
          <Text class="text-sm text-muted-foreground">{t("calls.loading")}</Text>
        </Surface>
      </If>
      <If when={!state.error() && !state.loading() && !detail()}>
        <Surface class="mx-4 items-center gap-2 p-8">
          <Text class="text-sm text-muted-foreground">{t("calls.detail.missing")}</Text>
        </Surface>
      </If>
      <If when={detail()}>
        {(current) => (
          <PageScroll contentClass="gap-4">
            <View class="gap-4" style={bodyMotion.style}>
              <CallFields call={current().call} />
              <Surface class="gap-3 p-4">
                <Text role="header" class="text-sm font-semibold text-foreground">{t("calls.detail.request")}</Text>
                <If when={request()}>
                  <Text class="text-xs text-muted-foreground">{t("calls.detail.bytes", { count: request()?.byteCount ?? 0 })}</Text>
                  <If when={current().call.requestTruncated}>
                    <Text role="alert" class="text-sm text-warning">{t("calls.detail.requestTruncated")}</Text>
                  </If>
                  <CodeBlock label={t("calls.detail.fields.headers")} value={pretty(request()?.headersJson ?? "")} />
                  <CodeBlock label={t("calls.detail.fields.body")} value={pretty(request()?.bodyJson ?? "")} />
                </If>
                <If when={!request()}>
                  <Text class="text-sm text-muted-foreground">{t("calls.detail.noRequest")}</Text>
                </If>
              </Surface>
              <Surface class="gap-3 p-4">
                <Text role="header" class="text-sm font-semibold text-foreground">{t("calls.detail.response")}</Text>
                <If when={current().call.responseTruncated}>
                  <Text role="alert" class="text-sm text-warning">{t("calls.detail.responseTruncated")}</Text>
                </If>
                <If when={chunks().length > 0}>
                  <Text class="text-xs text-muted-foreground">{t("calls.detail.chunks", { count: chunks().length, bytes: responseBytes() })}</Text>
                  <CodeBlock label={t("calls.detail.response")} value={response()} />
                </If>
                <If when={chunks().length === 0}>
                  <Text class="text-sm text-muted-foreground">{t("calls.detail.noResponse")}</Text>
                </If>
              </Surface>
            </View>
          </PageScroll>
        )}
      </If>
      </View>
    </View>
  );
}
