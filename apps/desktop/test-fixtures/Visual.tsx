import { host, mount, setColorScheme } from "nsh";
import type { WindowRef } from "nsh/desktop";
import type { CallDetail, CallRecord, CallsSnapshot, HarnessState, Overview, ProvidersSnapshot } from "cursor-byok-next/native";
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
const sampleCall: CallRecord = {
  callId: "call-1",
  runId: "run-1",
  conversationId: "conversation-1",
  providerCallIndex: 0,
  modelHash: "custom:aihub-openai/openai/gpt-5",
  providerType: "custom",
  providerUrl: "custom://aihub-openai",
  requestType: "custom",
  requestUrl: "custom://aihub-openai",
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
const sampleOverview: Overview = {
  metrics: {
    llmCalls: 4,
    successfulCalls: 3,
    failedCalls: 1,
    tokenUsage: 1200,
    promptTokens: 900,
    inputTokens: 700,
    cacheReadTokens: 150,
    cacheWriteTokens: 50,
    outputTokens: 300,
  },
  tokenUsageGranularity: "day",
  tokenUsageSeries: [
    { bucketStartMs: 1_700_000_000_000, inputTokens: 700, cacheReadTokens: 150, cacheWriteTokens: 50, outputTokens: 300 },
  ],
};
const calls = {
  snapshot: async (): Promise<CallsSnapshot> => recordedCalls,
  overview: async (): Promise<Overview> => sampleOverview,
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
      kind: "custom",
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
      kind: "custom",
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
      id: "local-magpie",
      name: "Local Magpie",
      kind: "local-magpie",
      baseUrl: "http://127.0.0.1:3425",
      host: "127.0.0.1:3425",
      protocol: "openai-chat",
      enabled: false,
      keys: [],
      models: [],
      localMagpie: {
        configDir: "/Users/test/.config/magpie",
        cacheDir: "/Users/test/.cache/magpie",
        gatewayUrl: "http://127.0.0.1:3425",
        syncedAtMs: 1_700_000_000_000,
        error: null,
      },
    },
    {
      id: "copilot",
      name: "Copilot",
      kind: "custom",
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
  updateLocalMagpie: async () => sampleProviders,
  syncLocalMagpie: async () => sampleProviders,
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
  mount(() => <Cursor takeover={takeover} calls={calls} desktop={desktop} models={models} providers={providers} trayIcon={trayIcon} onWindow={(value) => { window = value; }} />);
  window?.focus();
  host.on("tray.open", () => window?.focus());
});