import { host, mount, setColorScheme } from "nsh";
import type { WindowRef } from "nsh/desktop";
import type { CallDetail, CallRecord, CallsSnapshot, HarnessState, PluginPackagePreview, PluginSnapshot, ProvidersSnapshot } from "cursor-byok-next/native";
import { Cursor } from "../src/screens/Cursor";
import { restoreLocale } from "../src/screens/Language";
import trayIcon from "./tray.svg";

if (host.params.colorScheme === "light" || host.params.colorScheme === "dark") {
  setColorScheme(host.params.colorScheme);
}

const state: HarnessState = {
  platform: "macos",
  ca: "untrusted",
  integration: "disabled",
  settingsApplied: false,
  preferredProxyPort: null,
  dataDir: "/Users/test/.cursor-byok-next",
  caInstallCommand: "sudo security add-trusted-cert placeholder-ca.crt",
};
const takeover = {
  status: async () => state,
  initializeCa: async () => state,
  setEnabled: async () => state,
  setPreferredPort: async (_port: number | null) => state,
};
let visualFrames: string[] = [];
let waitingPoll: ((frames: string[]) => void) | null = null;
const pushFrame = (frame: string) => {
  if (waitingPoll) {
    const resolve = waitingPoll;
    waitingPoll = null;
    resolve([frame]);
    return;
  }
  visualFrames.push(frame);
};
const gatewayTree = (state: "connected" | "confirm" | "empty") => {
  const gateways =
    state === "empty"
      ? []
      : [
          {
            type: "ListItem",
            key: "gw-1",
            props: { title: "http://127.0.0.1:3425", subtitle: "可用" },
            children: [
              state === "confirm"
                ? {
                    type: "Stack",
                    key: "confirm",
                    props: { direction: "row", gap: "sm", align: "center" },
                    children: [
                      {
                        type: "Text",
                        key: "warn",
                        props: { variant: "caption", tone: "warning", role: "alert" },
                        children: ["移除这个网关？模型调用会立即停止。"],
                      },
                      { type: "Button", key: "cancel", props: { label: "取消", variant: "secondary", size: "sm" }, events: { onPress: "h_cancel" } },
                      { type: "Button", key: "confirmRemove", props: { label: "移除", variant: "primary", size: "sm" }, events: { onPress: "h_remove" } },
                    ],
                  }
                : {
                    type: "Stack",
                    key: "row",
                    props: { direction: "row", gap: "sm", align: "center" },
                    children: [
                      { type: "Badge", key: "ready", props: { label: "可用", tone: "success" } },
                      { type: "Button", key: "remove", props: { label: "移除", variant: "secondary", size: "sm" }, events: { onPress: "h_ask" } },
                    ],
                  },
            ],
          },
        ];
  return {
    type: "Stack",
    props: { gap: "md" },
    children: [
      {
        type: "Stack",
        key: "titleCard",
        props: { surface: "card", padding: "md", gap: "xs" },
        children: [
          { type: "Text", key: "title", props: { role: "header", variant: "title" }, children: ["Magpie 网关"] },
          { type: "Text", key: "hint", props: { variant: "caption", tone: "muted" }, children: ["连接本地 Magpie 网关，Cursor 的模型选择器会列出网关实时目录。"] },
        ],
      },
      {
        type: "Stack",
        key: "add",
        props: { surface: "card", padding: "md", gap: "sm" },
        children: [
          { type: "Text", key: "addTitle", props: { role: "header", variant: "title" }, children: ["添加上游网关"] },
          {
            type: "Form",
            key: "form",
            events: { onSubmit: "h_submit" },
            children: [
              {
                type: "Field",
                key: "originField",
                props: { label: "网关地址", hint: "只接受 http 或 https 的 origin；路径会被忽略。" },
                children: [
                  {
                    type: "Input",
                    key: "origin",
                    props: { name: "base-url", value: "", placeholder: "http://127.0.0.1:3425", keyboardType: "url" },
                    events: { onChange: "h_origin" },
                  },
                ],
              },
              {
                type: "Field",
                key: "keyField",
                props: { label: "API 密钥", hint: "只保存在本机，不会显示在列表或日志中。" },
                children: [
                  {
                    type: "Input",
                    key: "key",
                    props: { name: "api-key", value: "", placeholder: "magpie-cursor-byok-next", secret: true },
                    events: { onChange: "h_key" },
                  },
                ],
              },
              {
                type: "Stack",
                key: "actions",
                props: { direction: "row", gap: "sm" },
                children: [{ type: "Button", key: "save", props: { label: "保存网关", variant: "primary", submit: true, loading: false } }],
              },
            ],
          },
        ],
      },
      {
        type: "Stack",
        key: "list",
        props: { surface: "card", padding: "md", gap: "sm" },
        children: [
          { type: "Text", key: "listTitle", props: { role: "header", variant: "title" }, children: ["已连接网关"] },
          { type: "List", key: "gateways", props: { emptyText: "还没有网关。填写地址与密钥后保存。" }, children: gateways },
        ],
      },
      {
        type: "Stack",
        key: "models",
        props: { surface: "card", padding: "md", gap: "sm" },
        children: [
          {
            type: "Stack",
            key: "modelsHeader",
            props: { direction: "row", align: "center", justify: "between", gap: "sm" },
            children: [
              { type: "Text", key: "modelsTitle", props: { role: "header", variant: "title" }, children: ["模型目录"] },
              {
                type: "Stack",
                key: "modelsActions",
                props: { direction: "row", align: "center", gap: "sm" },
                children: [
                  { type: "Text", key: "count", props: { variant: "caption", tone: "muted" }, children: ["8 · 已加入 Cursor 模型选择器"] },
                  { type: "Button", key: "refresh", props: { label: "刷新目录", variant: "secondary", size: "sm" }, events: { onPress: "h_refresh" } },
                ],
              },
            ],
          },
          ...(state === "empty"
            ? [{ type: "Text", key: "modelsEmpty", props: { variant: "caption", tone: "muted" }, children: ["网关还没有返回模型。"] }]
            : [
                { type: "Text", key: "catalogError", props: { variant: "caption", tone: "warning", role: "alert" }, children: ["目录刷新失败：网关返回 HTTP 502，仍在使用上次的目录。"] },
                {
                  type: "List",
                  key: "modelsList",
                  children: Array.from({ length: 8 }, (_, i) => ({
                    type: "ListItem",
                    key: `m-${i}`,
                    props: { title: `GPT-${i + 5} Astra · aihub-openai`, subtitle: `resource-1/openai/gpt-${i + 5}` },
                  })),
                },
              ]),
        ],
      },
    ],
  };
};
const gatewayView = (rev: number, state: "connected" | "confirm" | "empty"): string =>
  JSON.stringify({ type: "ui.render", version: 1, viewId: "gateways", rev, tree: gatewayTree(state) });

const plugins = {
  snapshot: async (): Promise<PluginSnapshot> => ({
    runtimeReady: true,
    plugins: [
      {
        id: "dev.cursorbyoknext.plugins.magpie",
        name: "Magpie",
        version: "0.4.0",
        author: "@leookun",
        icon: "",
        runtimeReady: true,
        providers: [
          {
            id: "magpie",
            pluginId: "dev.cursorbyoknext.plugins.magpie",
            displayName: "Magpie",
            description: { "en-US": "Live catalog from a Magpie gateway.", "zh-CN": "从 Magpie 网关实时读取目录。" },
            providerType: "magpie",
            catalog: "live",
            configured: true,
            models: Array.from({ length: 13 }, (_, i) => ({
              id: `plugin:dev.cursorbyoknext.plugins.magpie/magpie/resource-1/openai/gpt-${i + 5}`,
              pluginId: "dev.cursorbyoknext.plugins.magpie",
              pluginName: "Magpie",
              providerId: "magpie",
              modelId: `resource-1/openai/gpt-${i + 5}`,
              displayName: `GPT-${i + 5} Astra · aihub-openai`,
            })),
          },
        ],
        resources: [{
          resourceType: "gateway",
          displayName: { "en-US": "Gateways", "zh-CN": "网关" },
          add: [{
            id: "connect",
            displayName: { "en-US": "Connect Magpie", "zh-CN": "连接 Magpie" },
            fields: [
              { id: "base-url", label: { "en-US": "Gateway URL", "zh-CN": "网关地址" }, fieldType: "url", required: true, placeholder: "http://127.0.0.1:3425" },
              { id: "api-key", label: { "en-US": "API key", "zh-CN": "API 密钥" }, fieldType: "secret", required: true, placeholder: "magpie-cursor-byok-next" },
            ],
          }],
          resources: [{
            id: "gw-1",
            displayName: "http://127.0.0.1:3425",
            description: { "en-US": "Gateway", "zh-CN": "网关" },
            message: "可用",
            status: "ready",
          }],
        }],
        views: [{ id: "gateways", displayName: { "en-US": "Gateways", "zh-CN": "网关管理" } }],
        actions: [{
          id: "open-gateways",
          placement: "action",
          displayName: { "en-US": "Manage gateways…", "zh-CN": "管理网关…" },
          visible: true,
          enabled: true,
          targetType: "view",
          targetId: "gateways",
        }],
      },
      {
        id: "dev.cursorbyoknext.plugins.notes",
        name: "Notes",
        version: "1.2.0",
        author: "@example",
        icon: "",
        runtimeReady: true,
        providers: [{
          id: "notes",
          pluginId: "dev.cursorbyoknext.plugins.notes",
          displayName: "Notes Provider",
          description: { "en-US": "Notes provider.", "zh-CN": "备注提供方。" },
          providerType: "openai",
          catalog: "snapshot",
          configured: false,
          models: [],
        }],
        resources: [],
        views: [],
        actions: [],
      },
    ],
  }),
  invokeCommand: async () => ({ notice: { level: "success", message: { "en-US": "Done", "zh-CN": "已完成" } } }),
  previewPackage: async (): Promise<PluginPackagePreview> => ({
    id: "dev.example.notes",
    name: "Notes",
    version: "0.2.0",
    author: "@example",
    isUpdate: false,
    hasRetainedData: false,
    fingerprint: {
      network: ["api.example.com"],
      methods: ["notes.list", "notes.save"],
      resourceOrigin: false,
      digest: "visual-digest",
    },
    archiveSha256: "deadbeef",
  }),
  installPackage: async (): Promise<PluginSnapshot> => ({ runtimeReady: false, plugins: [] }),
  openView: async () => {
    visualFrames = [gatewayView(1, "connected")];
    return "visual-session-1";
  },
  pollView: async (): Promise<string[]> => {
    const next = visualFrames.shift();
    if (next) return [next];
    return await new Promise<string[]>((resolve) => {
      waitingPoll = resolve;
    });
  },
  dispatchViewEvent: async (_sessionId: string, _rev: number, _nodeId: string, handlerId: string) => {
    if (handlerId === "h_ask") pushFrame(gatewayView(2, "confirm"));
    if (handlerId === "h_cancel") pushFrame(gatewayView(3, "connected"));
  },
  setViewEnv: async () => undefined,
  closeView: async () => {
    waitingPoll = null;
  },
};
const sampleCall: CallRecord = {
  callId: "call-1",
  runId: "run-1",
  conversationId: "conversation-1",
  providerCallIndex: 0,
  modelHash: "plugin:dev.cursorbyoknext.plugins.magpie/magpie/resource-1/openai/gpt-5",
  providerType: "plugin",
  providerUrl: "plugin://dev.cursorbyoknext.plugins.magpie/magpie",
  requestType: "plugin",
  requestUrl: "plugin://dev.cursorbyoknext.plugins.magpie/magpie",
  modelId: "openai/gpt-5",
  displayName: "GPT-5",
  fast: false,
  status: "completed",
  finishReason: "stop",
  createdAtMs: 1_700_000_000_000,
  durationMs: 42,
  inputTokens: 10,
  outputTokens: 4,
  totalTokens: 14,
  messageCount: 1,
  toolCount: 0,
  requestBytes: 12,
  responseBytes: 20,
  responseChunkCount: 1,
  httpStatus: 200,
  detailed: true,
  requestTruncated: false,
  responseTruncated: false,
};
const recordedCalls: CallsSnapshot = {
  calls: [sampleCall],
  detailed: true,
  storage: { callCount: 1, requestCount: 1, chunkCount: 1 },
  degraded: false,
};
const calls = {
  snapshot: async (): Promise<CallsSnapshot> => recordedCalls,
  detail: async (): Promise<CallDetail | null> => ({
    call: sampleCall,
    request: {
      headersJson: "{\"content-type\":\"application/json\"}",
      bodyJson: "{\"model\":\"openai/gpt-5\"}",
      byteCount: 12,
    },
    chunks: [{ seq: 0, receivedOffsetMs: 12, data: "data: [DONE]\\n\\n", byteCount: 14 }],
  }),
  setDetailed: async (): Promise<CallsSnapshot> => recordedCalls,
  clearDetails: async (): Promise<CallsSnapshot> => recordedCalls,
  clearAll: async (): Promise<CallsSnapshot> => recordedCalls,
};

const desktop = {
  snapshot: async () => ({ showDockIcon: true, silentStart: false }),
  restore: async () => {},
  setDockIconVisible: async () => ({ showDockIcon: true, silentStart: false }),
  setSilentStart: async () => ({ showDockIcon: true, silentStart: false }),
  setWindowPresence: async () => {},
  setAppearance: async () => {},
};

const models = {
  snapshot: async () => ({ defaultContext: "200k" as const }),
  setDefaultContext: async () => ({ defaultContext: "200k" as const }),
};

const sampleProviders: ProvidersSnapshot = {
  providers: [
    {
      id: "aihub-openai",
      name: "aihub-openai",
      baseUrl: "https://aihub.dog/v1",
      host: "aihub.dog",
      protocol: "openai-chat",
      enabled: true,
      keys: [
        { id: "key-1", label: "主密钥", maskedSecret: "sk-12...abcd", enabled: true },
        { id: "key-2", label: "备用密钥", maskedSecret: "sk-98...wxyz", enabled: true },
      ],
      models: [
        {
          id: "gpt-5",
          displayName: "GPT-5",
          protocol: null,
          images: true,
          maxOutputTokens: null,
          contextWindow: 1000000,
          price: null,
          efforts: null,
          fast: true,
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "gpt-4.1",
          displayName: "GPT-4.1",
          protocol: "openai-responses",
          images: false,
          maxOutputTokens: 16384,
          contextWindow: 200000,
          price: {
            input: 2,
            output: 8,
            cacheRead: 0.5,
            cacheWrite: 0,
            cacheWrite1h: null,
            tiers: [],
          },
          efforts: ["low", "medium", "high"],
          fast: false,
          systemPrompt: null,
          headers: [{ name: "x-trace", value: "on" }],
          enabled: true,
        },
        {
          id: "claude-sonnet-4",
          displayName: "Claude Sonnet 4",
          protocol: "anthropic",
          images: true,
          maxOutputTokens: null,
          contextWindow: 200000,
          price: null,
          efforts: null,
          fast: true,
          systemPrompt: "Be brief.",
          headers: [],
          enabled: false,
        },
      ],
    },
    {
      id: "run-token",
      name: "runToken",
      baseUrl: "https://www.runtoken.ai/v1",
      host: "www.runtoken.ai",
      protocol: "openai-responses",
      enabled: true,
      keys: [
        { id: "key-1", label: "默认", maskedSecret: "sk-j...m4nX", enabled: true },
      ],
      models: [
        {
          id: "o3",
          displayName: "o3",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: ["low", "medium", "high"],
          fast: false,
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
    {
      id: "copilot",
      name: "Copilot",
      baseUrl: "https://api.githubcopilot.com",
      host: "api.githubcopilot.com",
      protocol: "openai-chat",
      enabled: false,
      keys: [],
      models: [],
    },
  ],
};

const providers = {
  snapshot: async () => sampleProviders,
  createProvider: async () => ({ providerId: "aihub-openai", snapshot: sampleProviders }),
  updateProvider: async () => sampleProviders,
  setProviderEnabled: async () => sampleProviders,
  deleteProvider: async () => sampleProviders,
  addKey: async () => sampleProviders,
  updateKey: async () => sampleProviders,
  setKeyEnabled: async () => sampleProviders,
  removeKey: async () => sampleProviders,
  addModels: async () => sampleProviders,
  updateModels: async () => sampleProviders,
  testModel: async () => ({
    protocol: "openai-chat" as const,
    ok: true,
    status: 200,
    error: "",
    ms: 120,
    base: "",
    model: "",
  }),
  setModelEnabled: async () => sampleProviders,
  setModelsEnabled: async () => sampleProviders,
  removeModel: async () => sampleProviders,
  fetchModels: async () => [],
  previewModels: async () => [],
  testPreviewModel: async () => ({
    protocol: "openai-chat" as const,
    ok: true,
    status: 200,
    error: "",
    ms: 120,
    base: "",
    model: "",
  }),
  detectProtocols: async () => [],
  detectModels: async () => ({ models: [], results: [] }),
};

void restoreLocale().then(() => {
  let window: WindowRef | undefined;
  mount(() => <Cursor takeover={takeover} plugins={plugins} calls={calls} desktop={desktop} models={models} providers={providers} trayIcon={trayIcon} onWindow={(value) => { window = value; }} />);
  window?.focus();
  host.on("tray.open", () => window?.focus());
});