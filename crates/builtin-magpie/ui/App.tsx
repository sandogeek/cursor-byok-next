import { useEffect, useRef, useState } from "react";
import {
  Badge,
  Button,
  Divider,
  Field,
  Form,
  Input,
  List,
  ListItem,
  Stack,
  Text,
  createRoot,
  plugin,
  useHostParams,
} from "@cursor-byok/plugin-ui";
import type { BusinessResult, JsonValue } from "@cursor-byok/plugin-ui";

interface LocalizedText {
  [locale: string]: string;
}

interface AddField {
  id: string;
  label: LocalizedText;
  fieldType: "url" | "secret" | "text";
  required: boolean;
  placeholder: LocalizedText;
}

interface AddMethod {
  id: string;
  displayName: LocalizedText;
  fields: AddField[];
}

/** 宿主 `ResourceState` 的线上形状：状态与说明都嵌在 `state` 里。 */
type ResourceState =
  | { status: "ready" }
  | { status: "cooling"; retryAtMs?: number | null; message?: string | null }
  | { status: "invalid"; message?: string | null };

interface ResourceView {
  id: string;
  state: ResourceState;
  displayName: string;
  description?: LocalizedText;
}

interface ResourceType {
  type: string;
  displayName: LocalizedText;
  add: AddMethod[];
  canRefresh: boolean;
  canRemove: boolean;
  storageError?: string | null;
  resources: ResourceView[];
}

interface Provider {
  id: string;
  displayName: LocalizedText;
  catalog: "live" | "snapshot";
  configured: boolean;
  catalogError?: string | null;
  models: Array<{ id: string; displayName: string; modelId: string }>;
}

interface BusinessSnapshot {
  runtimeReady: boolean;
  runtimeError?: string | null;
  providers: Provider[];
  resources: ResourceType[];
}

type Draft = { origin: string; apiKey: string };

const RESOURCE_TYPE = "gateway";
const CONNECT_METHOD = "connect";
const EMPTY_DRAFT: Draft = { origin: "", apiKey: "" };

type Copy = {
  title: string;
  subtitle: string;
  addTitle: string;
  originLabel: string;
  originHint: string;
  keyLabel: string;
  keyHint: string;
  save: string;
  saving: string;
  gateways: string;
  noGateways: string;
  remove: string;
  removeConfirm: string;
  cancel: string;
  statusReady: string;
  statusCooling: string;
  statusInvalid: string;
  models: string;
  refresh: string;
  refreshing: string;
  noModels: string;
  modelsLoaded: string;
  runtimeFailed: string;
  storageFailed: string;
  emptyOrigin: string;
  emptyKey: string;
  badOrigin: string;
  added: string;
  removed: string;
  loading: string;
};

const COPY: { zh: Copy; en: Copy } = {
  zh: {
    title: "Magpie 网关",
    subtitle: "连接本地 Magpie 网关，Cursor 的模型选择器会列出网关实时目录。",
    addTitle: "添加上游网关",
    originLabel: "网关地址",
    originHint: "只接受 http 或 https 的 origin；路径会被忽略。",
    keyLabel: "API 密钥",
    keyHint: "仅保存到本机，不会显示在列表或日志中。",
    save: "保存网关",
    saving: "保存中…",
    gateways: "已连接网关",
    noGateways: "还没有网关。填写地址与密钥后保存。",
    remove: "移除",
    removeConfirm: "移除这个网关？模型调用会立即结束。",
    cancel: "取消",
    statusReady: "可用",
    statusCooling: "冷却中",
    statusInvalid: "无效",
    models: "模型目录",
    refresh: "刷新目录",
    refreshing: "刷新中…",
    noModels: "网关还没有返回模型。",
    modelsLoaded: "已加入 Cursor 模型选择器",
    runtimeFailed: "Magpie 运行环境不可用。",
    storageFailed: "无法读取已保存的网关，请检查插件数据文件后重试。",
    emptyOrigin: "请填写网关地址。",
    emptyKey: "请填写 API 密钥。",
    badOrigin: "地址必须是 http 或 https 的 origin。",
    added: "网关已保存。",
    removed: "网关已移除。",
    loading: "正在读取插件状态…",
  },
  en: {
    title: "Magpie gateways",
    subtitle: "Connect a local Magpie gateway; Cursor's model picker lists its live catalog.",
    addTitle: "Add a gateway",
    originLabel: "Gateway URL",
    originHint: "An http or https origin; any path is ignored.",
    keyLabel: "API key",
    keyHint: "Stored only on this machine; never shown in lists or logs.",
    save: "Save gateway",
    saving: "Saving…",
    gateways: "Connected gateways",
    noGateways: "No gateway yet. Enter an address and key, then save.",
    remove: "Remove",
    removeConfirm: "Remove this gateway? Model calls stop immediately.",
    cancel: "Cancel",
    statusReady: "Ready",
    statusCooling: "Cooling down",
    statusInvalid: "Invalid",
    models: "Model catalog",
    refresh: "Refresh catalog",
    refreshing: "Refreshing…",
    noModels: "The gateway has not returned any models yet.",
    modelsLoaded: "Added to Cursor's model picker",
    runtimeFailed: "The Magpie runtime is unavailable.",
    storageFailed: "Saved gateways could not be read. Check the plugin data file and retry.",
    emptyOrigin: "Enter the gateway URL.",
    emptyKey: "Enter the API key.",
    badOrigin: "The URL must be an http or https origin.",
    added: "Gateway saved.",
    removed: "Gateway removed.",
    loading: "Reading plugin state…",
  },
};

function pick(locale: string | undefined): Copy {
  const language = (locale ?? "").toLowerCase();
  return language.startsWith("zh") ? COPY.zh : COPY.en;
}

function statusLabel(copy: Copy, state: ResourceState): string {
  if (state.status === "ready") return copy.statusReady;
  if (state.status === "cooling") return copy.statusCooling;
  return copy.statusInvalid;
}

function stateMessage(state: ResourceState): string | null {
  return "message" in state ? state.message ?? null : null;
}

function localized(text: LocalizedText | string | null | undefined, locale: string | undefined): string {
  if (typeof text === "string") return text;
  if (!text) return "";
  const language = (locale ?? "").toLowerCase();
  const exact = text[language];
  if (exact) return exact;
  const family = language.split("-")[0] ?? "";
  const match = Object.keys(text).find((key) => key.toLowerCase().startsWith(family));
  if (match) return text[match] ?? "";
  return text["en-US"] ?? Object.values(text)[0] ?? "";
}

function errorMessage(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

function gatewayOrigin(raw: string): string {
  const value = raw.trim();
  if (!value) throw new Error("empty");
  const match = /^(https?):\/\/([^/?#\s@]+)(?::(\d{1,5}))?/i.exec(value);
  if (!match) throw new Error("invalid");
  const scheme = (match[1] ?? "").toLowerCase();
  const host = match[2] ?? "";
  if (!host) throw new Error("invalid");
  if (host.includes("@")) throw new Error("invalid");
  return `${scheme}://${host.toLowerCase()}`;
}

function MagpieGateways() {
  const { locale } = useHostParams();
  const copy = pick(locale);
  const [snapshot, setSnapshot] = useState<BusinessSnapshot | null>(null);
  const [loadError, setLoadError] = useState("");
  const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);
  const [formError, setFormError] = useState("");
  const [notice, setNotice] = useState("");
  const [saving, setSaving] = useState(false);
  const [refreshingId, setRefreshingId] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<string | null>(null);
  const [pendingRemove, setPendingRemove] = useState<string | null>(null);
  const lastSeq = useRef(0);

  useEffect(() => {
    let active = true;
    const queued: Array<{ seq: number; snapshot: BusinessSnapshot }> = [];
    let hydrated = false;

    const apply = (next: BusinessSnapshot, seq: number) => {
      if (seq < lastSeq.current) return;
      lastSeq.current = seq;
      setSnapshot(next);
    };

    const unsubscribe = plugin.on("resources.changed", (frame) => {
      const payload = frame.payload as BusinessSnapshot | null | undefined;
      if (!hydrated) {
        if (payload) queued.push({ seq: frame.seq, snapshot: payload });
        return;
      }
      if (payload) apply(payload, frame.seq);
    });

    void (async () => {
      try {
        await plugin.sub(["resources.changed"]);
        const reply = await plugin.business<BusinessSnapshot>("snapshot");
        if (!active) return;
        let latestSeq = reply.seq;
        let current = reply.snapshot;
        for (const item of queued) {
          if (item.seq > latestSeq) {
            latestSeq = item.seq;
            current = item.snapshot;
          }
        }
        hydrated = true;
        apply(current, latestSeq);
        setLoadError("");
      } catch (error) {
        if (active) setLoadError(errorMessage(error));
      }
    })();

    return () => {
      active = false;
      unsubscribe();
    };
  }, []);

  const gateway = snapshot?.resources.find((item) => item.type === RESOURCE_TYPE);
  const connect = gateway?.add.find((item) => item.id === CONNECT_METHOD);
  const gateways = gateway?.resources ?? [];
  const liveProvider = snapshot?.providers.find((item) => item.catalog === "live");
  const busy = saving || refreshingId !== null || removingId !== null;

  function accept(reply: BusinessResult<BusinessSnapshot>) {
    if (reply.seq < lastSeq.current) return;
    lastSeq.current = reply.seq;
    setSnapshot(reply.snapshot);
  }

  async function submit(values: Record<string, JsonValue>) {
    if (busy) return;
    let origin: string;
    try {
      origin = gatewayOrigin(String(values["base-url"] ?? draft.origin));
    } catch {
      setFormError(copy.badOrigin);
      return;
    }
    const apiKey = String(values["api-key"] ?? draft.apiKey).trim();
    if (!apiKey) {
      setFormError(copy.emptyKey);
      return;
    }
    setFormError("");
    setNotice("");
    setSaving(true);
    try {
      const reply = await plugin.business<BusinessSnapshot>("submit", {
        resourceType: RESOURCE_TYPE,
        methodId: CONNECT_METHOD,
        values: { "base-url": origin, "api-key": apiKey },
      });
      accept(reply);
      setDraft(EMPTY_DRAFT);
      setNotice(copy.added);
    } catch (error) {
      setFormError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  }

  async function remove(resourceId: string) {
    if (busy) return;
    setPendingRemove(null);
    setFormError("");
    setNotice("");
    setRemovingId(resourceId);
    try {
      const reply = await plugin.business<BusinessSnapshot>("remove", {
        resourceType: RESOURCE_TYPE,
        resourceId,
      });
      accept(reply);
      setNotice(copy.removed);
    } catch (error) {
      setNotice(errorMessage(error));
    } finally {
      setRemovingId(null);
    }
  }

  async function refresh(providerId: string) {
    if (busy) return;
    setFormError("");
    setNotice("");
    setRefreshingId(providerId);
    try {
      const reply = await plugin.business<BusinessSnapshot>("refresh", { providerId });
      accept(reply);
    } catch (error) {
      setNotice(errorMessage(error));
    } finally {
      setRefreshingId(null);
    }
  }

  const storageError = gateway?.storageError ?? "";
  const runtimeFailure = snapshot && !snapshot.runtimeReady ? snapshot.runtimeError ?? copy.runtimeFailed : "";
  const models = liveProvider?.models ?? [];
  const catalogNote = liveProvider?.configured
    ? `${models.length} · ${copy.modelsLoaded}`
    : `${models.length}`;

  return (
    <Stack gap="md">
      <Stack surface="card" padding="md" gap="xs">
        <Text variant="title" role="header">
          {copy.title}
        </Text>
        <Text variant="caption" tone="muted">
          {copy.subtitle}
        </Text>
      </Stack>

      {!snapshot && !loadError ? (
        <Stack surface="card" padding="md" gap="sm">
          <Text variant="caption" tone="muted">
            {copy.loading}
          </Text>
        </Stack>
      ) : null}

      {runtimeFailure ? (
        <Text variant="caption" tone="warning" role="alert">
          {runtimeFailure}
        </Text>
      ) : null}

      {loadError || storageError ? (
        <Stack surface="card" padding="md" gap="sm">
          <Text variant="caption" tone="warning" role="alert">
            {loadError || copy.storageFailed}
          </Text>
        </Stack>
      ) : null}

      {connect ? (
        <Stack surface="card" padding="md" gap="sm">
          <Text variant="title" role="header">
            {copy.addTitle}
          </Text>
          <Form
            gap="sm"
            onSubmit={(values) => {
              void submit(values);
            }}
          >
            <Field
              label={copy.originLabel}
              hint={copy.originHint}
              error={formError || undefined}
            >
              <Input
                name="base-url"
                value={draft.origin}
                placeholder="http://127.0.0.1:3425"
                keyboardType="url"
                disabled={busy}
                onChange={(value) => {
                  setDraft((current) => ({ ...current, origin: value }));
                  setFormError("");
                }}
              />
            </Field>
            <Field label={copy.keyLabel} hint={copy.keyHint}>
              <Input
                name="api-key"
                value={draft.apiKey}
                placeholder="magpie-cursor-byok-next"
                secret
                disabled={busy}
                onChange={(value) => {
                  setDraft((current) => ({ ...current, apiKey: value }));
                  setFormError("");
                }}
              />
            </Field>
            <Stack direction="row" gap="sm">
              <Button
                variant="primary"
                label={saving ? copy.saving : copy.save}
                submit
                loading={saving}
                disabled={busy}
              />
            </Stack>
          </Form>
        </Stack>
      ) : null}

      {notice ? (
        <Text variant="caption" tone="muted">
          {notice}
        </Text>
      ) : null}

      <Stack surface="card" padding="md" gap="sm">
        <Text variant="title" role="header">
          {copy.gateways}
        </Text>
        <List emptyText={copy.noGateways}>
          {gateways.map((item) => (
            <ListItem
              key={item.id}
              title={item.displayName}
              subtitle={stateMessage(item.state) ?? undefined}
              accessory={undefined}
            >
              {pendingRemove === item.id ? (
                <Stack direction="row" gap="sm" align="center">
                  <Text variant="caption" tone="warning" role="alert">
                    {copy.removeConfirm}
                  </Text>
                  <Button
                    variant="secondary"
                    size="sm"
                    label={copy.cancel}
                    disabled={busy}
                    onPress={() => setPendingRemove(null)}
                  />
                  <Button
                    variant="primary"
                    size="sm"
                    label={copy.remove}
                    loading={removingId === item.id}
                    disabled={busy}
                    onPress={() => {
                      void remove(item.id);
                    }}
                  />
                </Stack>
              ) : (
                <Stack direction="row" gap="sm" align="center">
                  <Badge
                    label={statusLabel(copy, item.state)}
                    tone={item.state.status === "ready" ? "success" : "warning"}
                  />
                  {gateway?.canRemove === false ? null : (
                    <Button
                      variant="secondary"
                      size="sm"
                      label={copy.remove}
                      disabled={busy}
                      onPress={() => setPendingRemove(item.id)}
                    />
                  )}
                </Stack>
              )}
            </ListItem>
          ))}
        </List>
      </Stack>

      {liveProvider ? (
        <Stack surface="card" padding="md" gap="sm">
          <Stack direction="row" align="center" justify="between" gap="sm">
            <Text variant="title" role="header">
              {copy.models}
            </Text>
            <Stack direction="row" align="center" gap="sm">
              <Text variant="caption" tone="muted">
                {catalogNote}
              </Text>
              <Button
                variant="secondary"
                size="sm"
                label={refreshingId === liveProvider.id ? copy.refreshing : copy.refresh}
                loading={refreshingId === liveProvider.id}
                disabled={busy || !liveProvider.configured}
                onPress={() => {
                  void refresh(liveProvider.id);
                }}
              />
            </Stack>
          </Stack>
          {liveProvider.catalogError ? (
            <Text variant="caption" tone="warning" role="alert">
              {liveProvider.catalogError}
            </Text>
          ) : null}
          {models.length === 0 && !liveProvider.catalogError ? (
            <Text variant="caption" tone="muted">
              {copy.noModels}
            </Text>
          ) : (
            <List>
              {models.map((model) => (
                <ListItem key={model.id} title={model.displayName} subtitle={model.modelId} />
              ))}
            </List>
          )}
        </Stack>
      ) : null}

      <Divider />
    </Stack>
  );
}

createRoot("gateways").render(<MagpieGateways />);