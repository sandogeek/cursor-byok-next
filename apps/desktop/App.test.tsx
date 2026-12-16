import { expect, open, test, type OpenOptions } from "nsh/test";
import { Harness } from "cursor-byok-next/native";
import type {
  AskQuestionSettings,
  BackupExportRequest,
  BackupExportResult,
  BackupImportRequest,
  BackupImportResult,
  BackupInspectResult,
  CallDetail,
  CallRecord,
  CallsSnapshot,
  CustomProviderView,
  DetectionView,
  FetchedModelView,
  HarnessState,
  ImageGenPatch,
  ImageGenState,
  ModelsState,
  ProtocolKind,
  ProviderModelView,
  ProvidersSnapshot,
  WebToolsPatch,
  WebToolsState,
} from "cursor-byok-next/native";

const missing: HarnessState = {
  platform: "macos",
  ca: "missing",
  integration: "disabled",
  settingsApplied: false,
  preferredProxyPort: null,
  dataDir: "/Users/test/.cursor-byok-next",
  agentsWindow: {
    state: "disabled",
    targetPaths: ["/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs"],
    pendingAction: null,
    manualCommand: null,
    canRunInTerminal: false,
    canOpenAppManagement: true,
  },
  grokCli: {
    supported: true,
    installed: false,
    rcPath: "~/.zshrc",
    command: "HTTPS_PROXY='http://127.0.0.1:39831' grok",
    directOverride: false,
    settings: {
      promptSuggestions: true,
      promptSuggestionsModel: null,
      promptSuggestionsReasoningEffort: null,
      turnSummary: true,
      titleRefresh: true,
      sessionRecap: true,
      sessionSummaryModel: null,
      sessionSummaryReasoningEffort: null,
    },
  },
};
const untrusted: HarnessState = {
  ...missing,
  ca: "untrusted",
  caInstallCommand: "sudo security add-trusted-cert placeholder-ca.crt",
};
const ready: HarnessState = { ...missing, ca: "ready" };
const enabled: HarnessState = {
  ...ready,
  integration: "enabled",
  settingsApplied: true,
  proxyUrl: "http://127.0.0.1:39831",
  proxyPort: 39831,
};

const sampleCall: CallRecord = {
  callId: "call-1",
  runId: "run-1",
  conversationId: "conversation-1",
  providerCallIndex: 0,
  modelHash: "custom:acme-openai/openai/gpt-5",
  providerType: "custom",
  providerUrl: "custom://acme-openai",
  requestType: "custom",
  requestUrl: "custom://acme-openai",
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

const emptyOverview = {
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
  tokenUsageGranularity: "day" as const,
  tokenUsageSeries: [],
};

const sampleOverview = {
  ...emptyOverview,
  metrics: {
    ...emptyOverview.metrics,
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
  tokenUsageSeries: [
    { bucketStartMs: 1_700_000_000_000, inputTokens: 700, cacheReadTokens: 150, cacheWriteTokens: 50, outputTokens: 300 },
  ],
};

const emptyCalls: CallsSnapshot = {
  calls: [],
  detailed: false,
  storage: { callCount: 0, requestCount: 0, chunkCount: 0 },
  degraded: false,
};

const recordedCalls: CallsSnapshot = {
  calls: [sampleCall],
  detailed: true,
  storage: { callCount: 1, requestCount: 1, chunkCount: 1 },
  degraded: false,
};

const sampleDetail: CallDetail = {
  call: sampleCall,
  request: {
    headersJson: "{\"content-type\":\"application/json\"}",
    bodyJson: "{\"model\":\"openai/gpt-5\"}",
    byteCount: 12,
  },
  chunks: [{ seq: 0, receivedOffsetMs: 12, data: "data: [DONE]\\n\\n", byteCount: 14 }],
};

const maskTestSecret = (secret: string): string => {
  const trimmed = secret.trim();
  if (trimmed.length <= 8) return "****";
  return `${trimmed.slice(0, 4)}...${trimmed.slice(-4)}`;
};

const hostOf = (baseUrl: string): string => {
  const withoutScheme = baseUrl.replace(/^https?:\/\//i, "");
  return withoutScheme.split("/")[0] || baseUrl;
};

function options(
  initial: HarnessState,
  calls: string[] = [],
  records: CallsSnapshot = emptyCalls,
  initialProviders: CustomProviderView[] = [],
  fetchedCatalog: FetchedModelView[] = [],
) {
  let current = initial;
  let log = records;
  let showDockIcon = true;
  let silentStart = false;
  let interfaceFont: "system" | "enhanced" = "system";
  let enhancedFontCached = false;
  let enhancedFontBytes = 0;
  const desktopSnap = () => ({
    showDockIcon,
    silentStart,
    interfaceFont,
    enhancedFontCached,
    enhancedFontBytes,
  });
  let models: ModelsState = {
    defaultContext: "200k",
    autoReviewModel: null,
    autoReviewReasoningEffort: null,
    commitMessageModel: null,
    commitMessageReasoningEffort: null,
    askQuestion: {
      enabledModes: ["agent", "plan"],
      antiToolDescription: true,
      guidance: "decisions",
      antiUserRule: false,
      antiSystemReminder: false,
      autoRejectFirst: false,
    },
    subagentMode: "sync",
    hideOfficialModels: false,
  };
  let webTools: WebToolsState = {
    searchMode: "local",
    searchProviders: [
      { kind: "byok-model", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "duckduckgo", enabled: true, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "andi", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "grok", enabled: false, hasApiKey: false, maskedApiKey: "", grokProtocol: "responses", grokXSearch: false },
      { kind: "exa", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "tavily", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "brave", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "jina", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
      { kind: "firecrawl", enabled: false, hasApiKey: false, maskedApiKey: "", grokXSearch: false },
    ],
    searchParallel: false,
    searchMaxResults: 10,
    fetchMode: "local",
    fetchProvider: "builtin",
    fetchAndiHasKey: false,
    fetchAndiMaskedKey: "",
    fetchJinaHasKey: false,
    fetchJinaMaskedKey: "",
    fetchFirecrawlHasKey: false,
    fetchFirecrawlMaskedKey: "",
  };
  let imageGen: ImageGenState = {
    mode: "upstream",
    protocol: "openai-images",
    credentialSource: "provider",
    providerId: null,
    model: null,
    baseUrl: null,
    hasApiKey: false,
    maskedApiKey: "",
  };
  let providerList: CustomProviderView[] = initialProviders.map((p) => ({
    ...p,
    keys: p.keys.map((k) => ({ ...k })),
    models: p.models.map((m) => ({ ...m })),
  }));
  let nextProviderSeq = 100;
  let nextKeySeq = 100;
  const providerSnap = (): ProvidersSnapshot => ({ providers: providerList });
  return {
    width: 1100,
    height: 720,
    platform: "macos" as const,
    locale: "zh-CN" as const,
    host: {
      handlers: {
        "cursor.status": () => current,
        "cursor.initializeCa": () => {
          calls.push("initializeCa");
          current = untrusted;
          return current;
        },
        "cursor.setEnabled": ({ enabled: next }: { enabled: boolean }) => {
          calls.push(next ? "enable" : "disable");
          current = next ? enabled : ready;
          return current;
        },
        "cursor.setPreferredPort": ({ port }: { port: number | null }) => {
          calls.push(`port:${port}`);
          current = { ...current, preferredProxyPort: port };
          return current;
        },
        "cursor.setAgentsWindowEnabled": ({ enabled: next }: { enabled: boolean }) => {
          calls.push(next ? "agents-window-on" : "agents-window-off");
          current = {
            ...current,
            agentsWindow: {
              ...current.agentsWindow,
              state: next ? "enabled" : "disabled",
              pendingAction: null,
              manualCommand: null,
              canRunInTerminal: false,
            },
          };
          return current;
        },
        "cursor.runAgentsWindowCommand": () => {
          calls.push("agents-window-run");
          const applied = current.agentsWindow.pendingAction === "apply";
          current = {
            ...current,
            agentsWindow: {
              ...current.agentsWindow,
              state: applied ? "enabled" : "disabled",
              pendingAction: null,
              manualCommand: null,
              canRunInTerminal: false,
            },
          };
          return current;
        },
        "cursor.openAppManagementSettings": () => {
          calls.push("agents-window-permissions");
        },
        "cursor.setGrokCliEnabled": ({ enabled: next }: { enabled: boolean }) => {
          calls.push(next ? "grok-cli-on" : "grok-cli-off");
          current = {
            ...current,
            grokCli: {
              ...current.grokCli,
              installed: next,
              command: next
                ? "export PATH='/Users/test/.cursor-byok-next/cli/bin':\"$PATH\""
                : "HTTPS_PROXY='http://127.0.0.1:39831' grok",
            },
          };
          return current;
        },
        "cursor.setGrokCliSettings": ({
          settings,
        }: {
          settings: HarnessState["grokCli"]["settings"];
        }) => {
          calls.push(
            `grok-cli-settings:${settings.promptSuggestions ? 1 : 0}:${settings.turnSummary ? 1 : 0}:${settings.titleRefresh ? 1 : 0}:${settings.sessionRecap ? 1 : 0}:${settings.promptSuggestionsModel ?? ""}:${settings.promptSuggestionsReasoningEffort ?? ""}:${settings.sessionSummaryModel ?? ""}:${settings.sessionSummaryReasoningEffort ?? ""}`,
          );
          current = {
            ...current,
            grokCli: {
              ...current.grokCli,
              settings,
            },
          };
          return current;
        },
        "desktop.snapshot": () => desktopSnap(),
        "desktop.restore": () => { },
        "desktop.setDockIconVisible": ({ visible }: { visible: boolean }) => {
          showDockIcon = visible;
          calls.push(visible ? "dock-on" : "dock-off");
          return desktopSnap();
        },
        "desktop.setSilentStart": ({ enabled: next }: { enabled: boolean }) => {
          silentStart = next;
          calls.push(next ? "silent-on" : "silent-off");
          return desktopSnap();
        },
        "desktop.setInterfaceFont": ({ font }: { font: "system" | "enhanced" }) => {
          interfaceFont = font;
          calls.push(`font:${font}`);
          return desktopSnap();
        },
        "desktop.readCachedFont": () => null,
        "desktop.installEnhancedFont": () => {
          calls.push("font:install");
          interfaceFont = "enhanced";
          enhancedFontCached = true;
          enhancedFontBytes = 17_825_792;
          return minimalTtf("Noto Sans SC");
        },
        "desktop.clearEnhancedFontCache": () => {
          calls.push("font:clear");
          enhancedFontCached = false;
          enhancedFontBytes = 0;
          interfaceFont = "system";
          return desktopSnap();
        },
        "desktop.setWindowPresence": ({ presence }: { presence: string }) => {
          calls.push(`window:${presence}`);
        },
        "desktop.setAppearance": ({ appearance }: { appearance: string }) => {
          calls.push(`appearance:${appearance}`);
        },
        "desktop.pickDirectory": () => {
          calls.push("pickDirectory");
          return null;
        },
        "models.snapshot": () => models,
        "models.setDefaultContext": ({ preset }: { preset: string }) => {
          calls.push(`context:${preset}`);
          models = { ...models, defaultContext: preset as ModelsState["defaultContext"] };
          return models;
        },
        "models.setAutoReviewModel": ({ modelId }: { modelId: string | null }) => {
          calls.push(`auto-review:${modelId ?? "off"}`);
          models = { ...models, autoReviewModel: modelId };
          return models;
        },
        "models.setAutoReviewReasoningEffort": ({ effort }: { effort: string | null }) => {
          calls.push(`auto-review-effort:${effort ?? "default"}`);
          models = { ...models, autoReviewReasoningEffort: effort };
          return models;
        },
        "models.setCommitMessageModel": ({ modelId }: { modelId: string | null }) => {
          calls.push(`commit-message:${modelId ?? "off"}`);
          models = { ...models, commitMessageModel: modelId };
          return models;
        },
        "models.setCommitMessageReasoningEffort": ({ effort }: { effort: string | null }) => {
          calls.push(`commit-message-effort:${effort ?? "default"}`);
          models = { ...models, commitMessageReasoningEffort: effort };
          return models;
        },
        "models.setAskQuestion": ({ config }: { config: AskQuestionSettings }) => {
          calls.push(`ask-question:${config.enabledModes.join(",")}:${config.guidance}:${config.antiToolDescription}:${config.antiUserRule}:${config.antiSystemReminder}:${config.autoRejectFirst}`);
          models = { ...models, askQuestion: config };
          return models;
        },
        "models.setSubagentMode": ({ mode }: { mode: ModelsState["subagentMode"] }) => {
          calls.push(`subagent-mode:${mode}`);
          models = { ...models, subagentMode: mode };
          return models;
        },
        "models.setHideOfficialModels": ({ hide }: { hide: boolean }) => {
          calls.push(`hide-official:${hide ? "on" : "off"}`);
          models = { ...models, hideOfficialModels: hide };
          return models;
        },
        "webTools.snapshot": () => webTools,
        "webTools.update": ({ patch }: { patch: WebToolsPatch }) => {
          calls.push(`web-tools:${patch.searchMode}:${patch.fetchMode}:${patch.fetchProvider}`);
          webTools = {
            ...webTools,
            searchMode: patch.searchMode,
            searchParallel: patch.searchParallel,
            searchMaxResults: patch.searchMaxResults,
            fetchMode: patch.fetchMode,
            fetchProvider: patch.fetchProvider,
            searchProviders: webTools.searchProviders.map((existing) => {
              const incoming = patch.searchProviders.find((item) => item.kind === existing.kind);
              if (!incoming) return existing;
              const nextHasKey = incoming.apiKey === ""
                ? false
                : incoming.apiKey
                  ? true
                  : existing.hasApiKey;
              return {
                ...existing,
                enabled: incoming.enabled,
                hasApiKey: nextHasKey,
                maskedApiKey: incoming.apiKey ? maskTestSecret(incoming.apiKey) : nextHasKey ? existing.maskedApiKey : "",
                baseUrl: incoming.baseUrl ?? null,
                modelId: incoming.modelId ?? null,
                reasoningEffort: incoming.reasoningEffort ?? null,
                grokProtocol: incoming.grokProtocol ?? existing.grokProtocol ?? null,
                grokXSearch: incoming.grokXSearch ?? existing.grokXSearch,
              };
            }),
            fetchAndiHasKey: patch.fetchAndiApiKey === ""
              ? false
              : patch.fetchAndiApiKey
                ? true
                : webTools.fetchAndiHasKey,
            fetchAndiBaseUrl: patch.fetchAndiBaseUrl ?? null,
            fetchJinaHasKey: patch.fetchJinaApiKey === ""
              ? false
              : patch.fetchJinaApiKey
                ? true
                : webTools.fetchJinaHasKey,
            fetchFirecrawlHasKey: patch.fetchFirecrawlApiKey === ""
              ? false
              : patch.fetchFirecrawlApiKey
                ? true
                : webTools.fetchFirecrawlHasKey,
            fetchFirecrawlBaseUrl: patch.fetchFirecrawlBaseUrl ?? null,
          };
          return webTools;
        },
        "imageGen.snapshot": () => imageGen,
        "imageGen.update": ({ patch }: { patch: ImageGenPatch }) => {
          calls.push(`image-gen:${patch.mode}:${patch.protocol}:${patch.credentialSource}`);
          const nextHasKey = patch.apiKey === ""
            ? false
            : patch.apiKey
              ? true
              : imageGen.hasApiKey;
          imageGen = {
            mode: patch.mode,
            protocol: patch.protocol,
            credentialSource: patch.credentialSource,
            providerId: patch.providerId ?? null,
            model: patch.model ?? null,
            baseUrl: patch.baseUrl ?? null,
            hasApiKey: nextHasKey,
            maskedApiKey: patch.apiKey
              ? maskTestSecret(patch.apiKey)
              : nextHasKey
                ? imageGen.maskedApiKey
                : "",
          };
          return imageGen;
        },
        "backup.pickExportPath": ({ suggestedName }: { suggestedName: string }): string | null | Promise<string | null> => {
          calls.push(`backup-pick-export:${suggestedName}`);
          return "/tmp/exported-backup.json";
        },
        "backup.pickImportPath": (): string | null => {
          calls.push("backup-pick-import");
          return "/tmp/incoming-backup.json";
        },
        "backup.exportBackup": ({ request }: { request: BackupExportRequest }): BackupExportResult => {
          calls.push(
            `backup-export:${request.path}:secrets=${request.includeSecrets ? 1 : 0}:enc=${request.password ? 1 : 0}:port=${request.clientState.preferredProxyPort ?? "null"}:appearance=${request.clientState.ui.appearance}:locale=${request.clientState.ui.locale ?? "system"}:autoUpdate=${request.clientState.ui.autoUpdateCheck ? 1 : 0}`,
          );
          return {
            path: request.path,
            fileName: request.path.split("/").pop() ?? request.path,
            encrypted: Boolean(request.password),
            includesSecrets: request.includeSecrets,
            customProviderCount: providerList.filter((p) => p.kind === "custom").length,
            modelCount: providerList.reduce((acc, p) => acc + p.models.length, 0),
            keyCount: request.includeSecrets
              ? providerList.reduce((acc, p) => acc + p.keys.length, 0)
              : 0,
          };
        },
        "backup.inspectBackup": ({
          path,
          password,
        }: {
          path: string;
          password: string | null;
        }): BackupInspectResult => {
          calls.push(`backup-inspect:${path}:${password ?? ""}`);
          return {
            status: "ready",
            fileName: path.split("/").pop() ?? path,
            contentDigest: "digest-mock-1",
            formatVersion: 1,
            exportedAt: "2026-12-16T10:00:00Z",
            appVersion: "0.1.6",
            encrypted: false,
            includesSecrets: true,
            preview: {
              customProviderCount: 2,
              modelCount: 4,
              keyCount: 3,
              sections: [
                "providers",
                "catalog",
                "web-tools",
                "image-gen",
                "grok-cli",
                "preferred-port",
                "desktop",
                "ui",
              ],
            },
          };
        },
        "backup.importBackup": ({ request }: { request: BackupImportRequest }): BackupImportResult => {
          calls.push(
            `backup-import:${request.path}:${request.scope}:${request.mode}:pw=${request.password ? 1 : 0}`,
          );
          calls.push(`backup-import-digest:${request.expectedDigest}`);
          return {
            scope: request.scope,
            mode: request.mode,
            includesSecrets: true,
            providersIncluded: true,
            customProviderCount: 2,
            addedProviders: 1,
            updatedProviders: 1,
            preservedProviders: request.mode === "merge" ? 1 : 0,
            modelCount: 4,
            importedClientState:
              request.scope === "providers-only"
                ? {}
                : {
                    harness: { preferredProxyPort: 41234 },
                    grokCli: {
                      promptSuggestions: false,
                      promptSuggestionsModel: null,
                      promptSuggestionsReasoningEffort: null,
                      turnSummary: true,
                      titleRefresh: true,
                      sessionRecap: true,
                      sessionSummaryModel: null,
                      sessionSummaryReasoningEffort: null,
                    },
                    desktop: {
                      showDockIcon: false,
                      silentStart: true,
                      interfaceFont: "system",
                    },
                    ui: {
                      appearance: "dark",
                      locale: "en-US",
                      autoUpdateCheck: false,
                    },
                  },
          };
        },
        "calls.snapshot": () => log,
        "calls.overview": () => sampleOverview,
        "calls.detail": ({ callId }: { callId: string }) => {
          calls.push(`detail:${callId}`);
          return sampleDetail;
        },
        "calls.setDetailed": ({ enabled: next }: { enabled: boolean }) => {
          calls.push(next ? "detailed-on" : "detailed-off");
          log = { ...log, detailed: next };
          return log;
        },
        "calls.clearDetails": () => {
          calls.push("clear-details");
          log = { ...log, storage: { ...log.storage, requestCount: 0, chunkCount: 0 } };
          return log;
        },
        "calls.clearAll": () => {
          calls.push("clear-all");
          log = emptyCalls;
          return log;
        },
        "providers.snapshot": () => providerSnap(),
        "providers.createProvider": ({
          name,
          baseUrl,
          protocol,
          initialKeyLabel,
          initialKeySecret,
        }: {
          name: string;
          baseUrl: string;
          protocol: ProtocolKind;
          initialKeyLabel?: string | null;
          initialKeySecret?: string | null;
        }) => {
          const providerId = `p-${nextProviderSeq++}`;
          const keys = initialKeySecret?.trim()
            ? [
              {
                id: `k-${nextKeySeq++}`,
                label: initialKeyLabel?.trim() || "默认密钥",
                maskedSecret: maskTestSecret(initialKeySecret),
                enabled: true,
              },
            ]
            : [];
          providerList = [
            ...providerList,
            {
              id: providerId,
              name,
              kind: "custom",
              baseUrl,
              host: hostOf(baseUrl),
              protocol,
              enabled: true,
              keys,
              models: [],
            },
          ];
          return { providerId, snapshot: providerSnap() };
        },
        "providers.updateLocalMagpie": ({
          providerId,
          name,
          configDir,
          cacheDir,
        }: {
          providerId: string;
          name: string;
          configDir?: string | null;
          cacheDir?: string | null;
        }) => {
          calls.push(`updateLocalMagpie:${providerId}`);
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                name,
                localMagpie: p.localMagpie
                  ? {
                    ...p.localMagpie,
                    configDir: configDir?.trim() || p.localMagpie.configDir,
                    cacheDir: cacheDir?.trim() || p.localMagpie.cacheDir,
                  }
                  : null,
              }
              : p,
          );
          return providerSnap();
        },
        "providers.syncLocalMagpie": () => {
          calls.push("syncLocalMagpie");
          return providerSnap();
        },
        "providers.updateProvider": ({
          providerId,
          name,
          baseUrl,
          protocol,
        }: {
          providerId: string;
          name: string;
          baseUrl: string;
          protocol: ProtocolKind;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId
              ? { ...p, name, baseUrl, host: hostOf(baseUrl), protocol }
              : p,
          );
          return providerSnap();
        },
        "providers.setProviderEnabled": ({
          providerId,
          enabled,
        }: {
          providerId: string;
          enabled: boolean;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId ? { ...p, enabled } : p,
          );
          return providerSnap();
        },
        "providers.deleteProvider": ({ providerId }: { providerId: string }) => {
          providerList = providerList.filter((p) => p.id !== providerId);
          return providerSnap();
        },
        "providers.addKey": ({
          providerId,
          label,
          secret,
        }: {
          providerId: string;
          label: string;
          secret: string;
        }) => {
          const keyId = `k-${nextKeySeq++}`;
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                keys: [
                  ...p.keys,
                  {
                    id: keyId,
                    label: label.trim() || "默认密钥",
                    maskedSecret: maskTestSecret(secret),
                    enabled: true,
                  },
                ],
              }
              : p,
          );
          return providerSnap();
        },
        "providers.updateKey": ({
          providerId,
          keyId,
          label,
          secret,
        }: {
          providerId: string;
          keyId: string;
          label: string;
          secret?: string | null;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                keys: p.keys.map((k) =>
                  k.id === keyId
                    ? {
                      ...k,
                      label,
                      maskedSecret: secret ? maskTestSecret(secret) : k.maskedSecret,
                    }
                    : k,
                ),
              }
              : p,
          );
          return providerSnap();
        },
        "providers.setKeyEnabled": ({
          providerId,
          keyId,
          enabled,
        }: {
          providerId: string;
          keyId: string;
          enabled: boolean;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                keys: p.keys.map((k) => (k.id === keyId ? { ...k, enabled } : k)),
              }
              : p,
          );
          return providerSnap();
        },
        "providers.removeKey": ({
          providerId,
          keyId,
        }: {
          providerId: string;
          keyId: string;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId
              ? { ...p, keys: p.keys.filter((k) => k.id !== keyId) }
              : p,
          );
          return providerSnap();
        },
        "providers.addModels": ({
          providerId,
          modelsJson,
        }: {
          providerId: string;
          modelsJson: string;
        }) => {
          const incoming = JSON.parse(modelsJson) as Array<{
            id: string;
            displayName?: string | null;
            protocol?: ProtocolKind | null;
            images?: boolean;
            maxOutputTokens?: number | null;
            contextWindow?: number | null;
            price?: ProviderModelView["price"];
            efforts?: string[] | null;
            fast?: boolean;
            callIdPolicy?: ProviderModelView["callIdPolicy"];
            systemPrompt?: string | null;
            headers?: ProviderModelView["headers"];
          }>;
          providerList = providerList.map((p) => {
            if (p.id !== providerId) return p;
            const nextModels: ProviderModelView[] = [...p.models];
            for (const item of incoming) {
              if (!nextModels.some((m) => m.id === item.id)) {
                nextModels.push({
                  id: item.id,
                  displayName: item.displayName?.trim() || item.id,
                  protocol: item.protocol ?? null,
                  images: Boolean(item.images),
                  maxOutputTokens: item.maxOutputTokens ?? null,
                  contextWindow: item.contextWindow ?? null,
                  price: item.price ?? null,
                  efforts: item.efforts ?? null,
                  fast: item.fast ?? true,
                  callIdPolicy: item.callIdPolicy ?? "preserve",
                  systemPrompt: item.systemPrompt ?? null,
                  headers: item.headers ?? [],
                  enabled: true,
                });
              }
            }
            return { ...p, models: nextModels };
          });
          return providerSnap();
        },
        "providers.updateModels": ({
          providerId,
          updatesJson,
        }: {
          providerId: string;
          updatesJson: string;
        }) => {
          calls.push(`updateModels:${providerId}`);
          const updates = JSON.parse(updatesJson) as ProviderModelView[];
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                models: p.models.map((m) => {
                  const update = updates.find((item) => item.id === m.id);
                  return update ? { ...m, ...update } : m;
                }),
              }
              : p,
          );
          return providerSnap();
        },
        "providers.testModel": ({
          providerId,
          modelId,
        }: {
          providerId: string;
          modelId: string;
        }) => {
          calls.push(`testModel:${providerId}:${modelId}`);
          return {
            protocol: "openai-chat",
            ok: true,
            status: 200,
            error: "",
            ms: 120,
            base: "",
            model: modelId,
          } as DetectionView;
        },
        "providers.setModelEnabled": ({
          providerId,
          modelId,
          enabled,
        }: {
          providerId: string;
          modelId: string;
          enabled: boolean;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                models: p.models.map((m) =>
                  m.id === modelId ? { ...m, enabled } : m,
                ),
              }
              : p,
          );
          return providerSnap();
        },
        "providers.setModelsEnabled": ({
          providerId,
          modelIdsJson,
          enabled,
        }: {
          providerId: string;
          modelIdsJson: string;
          enabled: boolean;
        }) => {
          const ids = new Set(JSON.parse(modelIdsJson) as string[]);
          providerList = providerList.map((p) =>
            p.id === providerId
              ? {
                ...p,
                models: p.models.map((m) => (ids.has(m.id) ? { ...m, enabled } : m)),
              }
              : p,
          );
          return providerSnap();
        },
        "providers.removeModel": ({
          providerId,
          modelId,
        }: {
          providerId: string;
          modelId: string;
        }) => {
          providerList = providerList.map((p) =>
            p.id === providerId
              ? { ...p, models: p.models.filter((m) => m.id !== modelId) }
              : p,
          );
          return providerSnap();
        },
        "providers.fetchModels": ({
          providerId,
          baseUrl,
          protocol,
        }: {
          providerId: string;
          baseUrl?: string | null;
          protocol?: ProtocolKind | null;
        }) => {
          calls.push(`fetchModels:${providerId}:${baseUrl ?? ""}:${protocol ?? ""}`);
          return fetchedCatalog;
        },
        "providers.testPreviewModel": ({
          model,
        }: {
          baseUrl: string;
          apiKey: string;
          protocol: ProtocolKind;
          model: string;
        }) => {
          calls.push(`testPreviewModel:${model}`);
          return {
            protocol: "openai-chat",
            ok: true,
            status: 200,
            error: "",
            ms: 120,
            base: "",
            model,
          } as DetectionView;
        },
        "providers.previewModels": () => fetchedCatalog,
        "providers.detectProtocols": () => [],
        "providers.detectModels": () => ({ models: [], results: [] }),
      },
    },
    modules: {
      "nsh": {
        "Clipboard.writeText": async (text: string) => { calls.push(`copy:${text}`); },
      },
    },
  };
}

test("复刻接管壳，CA 未信任时不能开启接管", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(missing, calls));
  expect(app.texts()).toContain("数据概览");
  expect(app.texts()).toContain("调用详细");
  expect(app.texts()).toContain("模型配置");
  expect(app.texts()).toContain("供应商");
  expect(app.texts()).toContain("Cursor · 需配置 CA");
  expect(app.texts()).toContain("需要先初始化本地 CA");
  await app.press("id:takeover-dock-button");
  expect(app.texts()).toContain("Cursor 接管");
  expect(app.enabled("开启接管 Cursor")).toBe(false);
  await app.press("关闭");
  await app.press("初始化 CA");
  expect(app.texts()).toContain("安装本地 CA");
  expect(calls).toEqual(["initializeCa"]);
  await app.press("复制命令");
  expect(app.texts()).toContain("命令已复制");
  expect(calls[1]?.startsWith("copy:sudo security")).toBe(true);
});

test("剪贴板拒绝写入时报告失败，平台不回传结果时仍视为已复制", async () => {
  for (const [outcome, copied] of [["failed", false], ["requested", true]] as const) {
    const setup: OpenOptions = options(missing, []);
    setup.modules = {
      nsh: {
        "Clipboard.writeText": async () => outcome,
      },
    };
    const app = await open("./test-fixtures/App.tsx", setup);
    await app.press("初始化 CA");
    await app.press("复制命令");
    expect(app.texts().includes("命令已复制")).toBe(copied);
    expect(app.texts().includes("复制失败：系统拒绝写入剪贴板")).toBe(!copied);
  }
});

test("关闭接管先确认，再调用真实状态边界", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(enabled, calls));
  expect(app.texts()).toContain("Cursor · 已接管");
  expect(app.texts()).toContain("127.0.0.1:39831");
  expect(app.texts()).not.toContain("本地 CA 已就绪");
  await app.press("id:takeover-dock-switch");
  expect(app.texts()).toContain("关闭接管 Cursor？");
  expect(calls).toEqual([]);
  await app.press("取消");
  expect(calls).toEqual([]);
  await app.press("id:takeover-dock-switch");
  await app.press("关闭接管");
  expect(calls).toEqual(["disable"]);
  expect(app.texts()).toContain("Cursor · 未接管");
  expect(app.texts()).toContain("本地 CA 已就绪");
});

test("降级时仍能从侧栏关闭正在运行的代理", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options({ ...enabled, integration: "degraded" }, calls));
  expect(app.texts()).toContain("Cursor · 状态异常");
  expect(app.texts()).toContain("本地代理仍在运行，但接管未完全生效。可以刷新状态或关闭接管。");
  await app.press("id:takeover-dock-switch");
  expect(calls).toEqual([]);
  expect(app.texts().some((text) => text.includes("Agents Window"))).toBe(true);
  await app.press("关闭接管");
  expect(calls).toEqual(["disable"]);
});

test("CA 失效不阻止从详情关闭代理", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options({ ...enabled, integration: "degraded", ca: "invalid" }, calls));
  await app.press("id:takeover-dock-button");
  await app.press("id:takeover-dialog-switch");
  await app.press("关闭接管");
  expect(calls).toEqual(["disable"]);
});

test("代理已停但文件恢复失败时，可以在没有 CA 的情况下重试清理", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options({ ...missing, integration: "degraded" }, calls));
  await app.press("id:takeover-dock-button");
  await app.press("重试清理");
  expect(calls).toEqual([]);
  await app.press("关闭接管");
  expect(calls).toEqual(["disable"]);
});

test("侧栏接管状态卡跨页面可查看详情、复制代理并替换弹窗关闭接管", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(enabled, calls));
  await app.press("供应商");
  expect(app.texts()).toContain("Cursor · 已接管");
  await app.press("id:takeover-dock-button");
  expect(app.texts()).toContain("Cursor 接管");
  expect(app.texts()).toContain("http://127.0.0.1:39831");
  await app.press("复制");
  expect(calls).toContain("copy:http://127.0.0.1:39831");
  expect(app.texts()).toContain("已复制");
  await app.press("id:takeover-dialog-switch");
  expect(app.texts()).toContain("关闭接管 Cursor？");
  expect(app.texts()).not.toContain("Cursor 接管");
  await app.press("关闭接管");
  expect(calls).toContain("disable");
  expect(app.texts()).toContain("Cursor · 未接管");
});

test("Agents Window 接管在详情弹窗中有独立开关与状态，不触发主接管降级", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(enabled, calls));
  expect(app.texts()).toContain("Cursor · 已接管");
  await app.press("id:takeover-dock-button");
  expect(app.texts()).toContain("Agents Window");
  expect(app.texts()).toContain("未开启");
  await app.press("id:takeover-agents-window-switch");
  expect(calls).toContain("agents-window-on");
  expect(app.texts()).toContain("已开启");
  await app.press("id:takeover-agents-window-switch");
  expect(calls).toContain("agents-window-off");
  expect(app.texts()).toContain("未开启");
});

test("Agents Window 权限受限时在 macOS 引导 App 管理授权并支持重试与复制命令", async () => {
  const calls: string[] = [];
  const staged: HarnessState = {
    ...enabled,
    agentsWindow: {
      state: "disabled",
      targetPaths: ["/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs"],
      pendingAction: "apply",
      manualCommand: "sh '/Users/test/.cursor-byok-next/daemon-patch/apply.sh'",
      canRunInTerminal: false,
      canOpenAppManagement: true,
    },
  };
  const app = await open("./test-fixtures/App.tsx", options(staged, calls));
  expect(app.texts()).toContain("Cursor · 已接管");
  await app.press("id:takeover-dock-button");
  expect(app.texts()).toContain("等待应用");
  expect(app.texts()).toContain("sh '/Users/test/.cursor-byok-next/daemon-patch/apply.sh'");
  await app.press("id:takeover-agents-window-copy");
  expect(calls).toContain("copy:sh '/Users/test/.cursor-byok-next/daemon-patch/apply.sh'");
  await app.press("id:takeover-agents-window-permissions");
  expect(calls).toContain("agents-window-permissions");
  await app.press("id:takeover-agents-window-retry");
  expect(calls).toContain("agents-window-on");
  expect(app.texts()).toContain("已开启");
});

test("Agents Window 在 Windows/Linux 权限受限时支持直接授权执行", async () => {
  const calls: string[] = [];
  const staged: HarnessState = {
    ...enabled,
    platform: "windows",
    agentsWindow: {
      state: "disabled",
      targetPaths: ["C:\\Program Files\\cursor\\resources\\app\\extensions\\cursor-agent-host\\dist\\agent-host-daemon\\dist\\bin\\daemon.cjs"],
      pendingAction: "apply",
      manualCommand: "powershell -NoProfile -ExecutionPolicy Bypass -File 'C:\\Users\\test\\.cursor-byok-next\\daemon-patch\\apply.ps1'",
      canRunInTerminal: true,
      canOpenAppManagement: false,
    },
  };
  const app = await open("./test-fixtures/App.tsx", options(staged, calls));
  await app.press("id:takeover-dock-button");
  await app.press("id:takeover-agents-window-run");
  expect(calls).toContain("agents-window-run");
  expect(app.texts()).toContain("已开启");
});

test("接管详情与系统设置共享代理端口状态", async () => {
  const app = await open("./test-fixtures/App.tsx", options(enabled));
  await app.press("id:takeover-dock-button");
  await app.press("前往设置");
  expect(app.texts()).toContain("代理端口");
  expect(app.texts()).not.toContain("Cursor 接管");
  await app.clear("id:settings-port");
  await app.type("id:settings-port", "41234");
  await app.press("保存端口");
  await app.press("id:takeover-dock-button");
  expect(app.texts()).toContain("指定端口 41234");
});

test("界面语言跟随设备，切换后立即翻译并记住选择", async () => {
  const app = await open("./test-fixtures/App.tsx", options(missing));
  expect(app.texts()).toContain("数据概览");
  await app.press("系统设置");
  await app.press("id:settings-language");
  await app.press("English");
  expect(app.texts()).toContain("System settings");
  expect(app.texts()).not.toContain("系统设置");
  expect(app.storage()["cursor-byok-next:locale:dev"]).toBe("en-US");
  expect(app.storage()["cursor-byok-next:locale"]).toBeUndefined();
  await app.press("id:settings-language");
  await app.press("中文");
  expect(app.texts()).toContain("系统设置");
  expect(app.storage()["cursor-byok-next:locale:dev"]).toBe("zh-CN");
  expect(app.storage()["cursor-byok-next:locale"]).toBeUndefined();
});

test("调用详细页显示调用记录与详情", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, recordedCalls));
  await app.press("调用详细");
  expect(app.texts()).toContain("GPT-5");
  expect(app.texts()).not.toContain("清空全部");
  expect(app.texts().join("\n")).not.toContain("Bearer");
  expect(app.texts().join("\n")).not.toContain("sk-");
  await app.press("查看 GPT-5 的详情");
  expect(calls).toContain("detail:call-1");
  const detail = app.texts().join("\n");
  expect(detail).toContain("Call ID");
  expect(detail).toContain("call-1");
  expect(detail).toContain("openai/gpt-5");
  expect(detail).toContain("content-type");
  expect(detail).toContain("data: [DONE]");
  expect(detail).not.toContain("secret");

  await app.press("返回");
  await app.waitUntil(() => !app.texts().includes("Call ID"));
  expect(app.texts()).toContain("GPT-5");
});

test("找不到调用时显示独立空状态", async () => {
  const setup = options(ready, [], recordedCalls);
  (setup.host.handlers as Record<string, unknown>)["calls.detail"] = (): CallDetail | null => null;
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("调用详细");
  await app.press("查看 GPT-5 的详情");
  expect(app.texts()).toContain("找不到这条调用。");
  expect(app.texts()).not.toContain("暂时无法读取调用详情");
});

test("调用详细页支持按状态筛选与关键字搜索", async () => {
  const multiCalls: CallsSnapshot = {
    calls: [
      { ...sampleCall, callId: "c-run", displayName: "DeepSeek V4.1 · CodeArts", status: "running", httpStatus: null, durationMs: null, inputTokens: null, outputTokens: null, totalTokens: null },
      { ...sampleCall, callId: "c-ok", displayName: "Claude Sonnet · Anthropic", status: "completed", durationMs: 2450, inputTokens: 12000, outputTokens: 320, totalTokens: 12320, cacheReadTokens: 8000 },
      { ...sampleCall, callId: "c-err", displayName: "GPT-5 · OpenAI", status: "error", httpStatus: 502, errorKind: "upstream_502", durationMs: 850 },
    ],
    detailed: true,
    storage: { callCount: 3, requestCount: 3, chunkCount: 3 },
    degraded: false,
  };
  const app = await open("./test-fixtures/App.tsx", options(ready, [], multiCalls));
  await app.press("调用详细");
  expect(app.texts()).toContain("DeepSeek V4.1");
  expect(app.texts()).toContain("CodeArts");
  expect(app.texts()).toContain("Claude Sonnet");
  expect(app.texts()).toContain("GPT-5");

  await app.press("id:calls-filter-issue");
  expect(app.texts()).toContain("GPT-5");
  expect(app.texts()).not.toContain("Claude Sonnet");
  expect(app.texts()).toContain("1 / 3");

  await app.press("id:calls-filter-all");
  await app.type("id:calls-search", "CodeArts");
  expect(app.texts()).toContain("DeepSeek V4.1");
  expect(app.texts()).not.toContain("GPT-5");

  await app.type("id:calls-search", "no-such-model");
  expect(app.texts()).toContain("没有符合当前筛选条件的调用记录。");
  await app.press("重置筛选");
  expect(app.texts()).toContain("Claude Sonnet");
});

test("系统设置页的默认上下文档位立即保存并回读到选择器", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  expect(app.texts()).toContain("模型选择器");
  expect(app.texts()).toContain("默认上下文大小");
  expect(app.texts()).toContain("200K");
  await app.press("id:settings-default-context");
  await app.press("500K");
  expect(calls).toEqual(["context:500k"]);
  expect(app.texts()).toContain("500K");
  await app.waitUntil(() => !app.texts().includes("200K"));
});

test("系统设置页的不显示官方模型开关立即切换并保留真实返回值", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  expect(app.texts()).toContain("不显示官方模型");
  await app.press("id:settings-hide-official-models");
  expect(calls).toEqual(["hide-official:on"]);
  await app.press("id:settings-hide-official-models");
  expect(calls).toEqual(["hide-official:on", "hide-official:off"]);
});

test("不显示官方模型保存失败时显示错误并保留已确认的状态", async () => {
  const setup = options(ready);
  setup.host.handlers["models.setHideOfficialModels"] = () => {
    throw new Error("模型设置保存失败");
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("id:settings-hide-official-models");
  expect(app.texts()).toContain("模型设置保存失败");
  expect(app.texts()).toContain("不显示官方模型");
});

test("默认上下文档位保存失败时显示错误并保留已确认值", async () => {
  const setup = options(ready);
  setup.host.handlers["models.setDefaultContext"] = () => {
    throw new Error("模型设置保存失败");
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("id:settings-default-context");
  await app.press("1M");
  expect(app.texts()).toContain("模型设置保存失败");
  expect(app.texts()).toContain("200K");
});

test("系统设置页支持选择可用的 Auto-Review 模型并切回关闭", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "acme",
      name: "acme",
      kind: "custom",
      baseUrl: "https://acme.test/v1",
      host: "acme.test",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-1...abcd", enabled: true }],
      models: [
        {
          id: "gpt-4o-mini",
          displayName: "GPT-4o Mini",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "disabled-model",
          displayName: "Disabled Model",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: false,
        },
      ],
    },
    {
      id: "nokey",
      name: "nokey",
      kind: "custom",
      baseUrl: "https://nokey.test/v1",
      host: "nokey.test",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k2", label: "停用密钥", maskedSecret: "sk-2...efgh", enabled: false }],
      models: [
        {
          id: "orphan",
          displayName: "Orphan Model",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  expect(app.texts()).toContain("Auto-Review");
  expect(app.texts()).toContain("分类器模型");
  expect(app.texts()).toContain("关闭（转发官方）");

  await app.press("id:settings-auto-review-model");
  expect(app.texts()).not.toContain("Disabled Model · acme");
  expect(app.texts()).not.toContain("Orphan Model · nokey");
  await app.press("GPT-4o Mini · acme");
  expect(calls).toEqual(["auto-review:custom:acme/gpt-4o-mini"]);
  expect(app.texts()).toContain("GPT-4o Mini · acme");

  await app.press("id:settings-auto-review-model");
  await app.press("关闭（转发官方）");
  expect(calls).toEqual(["auto-review:custom:acme/gpt-4o-mini", "auto-review:off"]);
  expect(app.texts()).toContain("关闭（转发官方）");
});

test("已保存的 Auto-Review 模型不可用时在设置页展示警告", async () => {
  const setup = options(ready);
  setup.host.handlers["models.snapshot"] = () => ({
    defaultContext: "200k" as const,
    autoReviewModel: "custom:removed/model",
    commitMessageModel: null,
    askQuestion: {
      enabledModes: ["agent", "plan"],
      antiToolDescription: true,
      guidance: "decisions",
      antiUserRule: false,
      antiSystemReminder: false,
      autoRejectFirst: false,
    },
    subagentMode: "sync" as const,
    hideOfficialModels: false,
  });
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  expect(app.texts()).toContain("custom:removed/model (不可用)");
  expect(app.texts()).toContain("当前保存的模型已禁用或缺少可用密钥，Auto-Review 将默认拒绝自动执行，请改选模型或设为关闭。");
});

test("系统设置页可选择并关闭 Commit Message 模型", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "acme",
      name: "acme",
      kind: "custom",
      baseUrl: "https://acme.test/v1",
      host: "acme.test",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-1...abcd", enabled: true }],
      models: [
        {
          id: "gpt-4o-mini",
          displayName: "GPT-4o Mini",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "decider",
          displayName: "System One Decider",
          protocol: "system-one",
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  expect(app.texts()).toContain("Commit Message");
  expect(app.texts()).toContain("生成模型");

  await app.press("id:settings-commit-message-model");
  expect(app.texts()).toContain("GPT-4o Mini · acme");
  expect(app.texts()).not.toContain("System One Decider · acme");
  await app.press("GPT-4o Mini · acme");
  expect(calls).toEqual(["commit-message:custom:acme/gpt-4o-mini"]);

  await app.press("id:settings-commit-message-model");
  await app.press("关闭（转发官方）");
  expect(calls).toEqual(["commit-message:custom:acme/gpt-4o-mini", "commit-message:off"]);
});

test("已保存的 Commit Message 模型不可用时在设置页展示警告", async () => {
  const setup = options(ready);
  setup.host.handlers["models.snapshot"] = () => ({
    defaultContext: "200k" as const,
    autoReviewModel: null,
    commitMessageModel: "custom:removed/commit-model",
    askQuestion: {
      enabledModes: ["agent", "plan"],
      antiToolDescription: true,
      guidance: "decisions",
      antiUserRule: false,
      antiSystemReminder: false,
      autoRejectFirst: false,
    },
    subagentMode: "sync" as const,
    hideOfficialModels: false,
  });
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  expect(app.texts()).toContain("custom:removed/commit-model (不可用)");
  expect(app.texts()).toContain("当前保存的模型已禁用或缺少可用密钥，生成提交信息将失败，请改选模型或设为关闭。");
});

test("系统设置页可配置 AskQuestion 模式与防滥用选项，默认开启 Plan 与 Agent", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  expect(app.texts()).toContain("AskQuestion 工具");
  expect(app.texts()).toContain("已开启：Plan · Agent");
  expect(app.texts()).toContain("高级选项");
  expect(app.texts()).toContain("引导：仅决策 · 约束 1/4");
  expect(app.texts()).not.toContain("提示词引导");
  expect(app.texts()).not.toContain("严格工具描述");

  // 修改可能破坏前缀缓存的项会弹出二次确认；取消后不写入
  await app.press("id:settings-ask-question-mode-debug");
  expect(app.texts()).toContain("修改此项将重建提示词缓存？");
  await app.press("id:settings-ask-question-cache-cancel");
  expect(calls).toEqual([]);
  expect(app.texts()).toContain("已开启：Plan · Agent");

  // 确认后生效
  await app.press("id:settings-ask-question-mode-debug");
  await app.press("id:settings-ask-question-cache-confirm");
  expect(calls).toEqual(["ask-question:plan,agent,debug:decisions:true:false:false:false"]);
  expect(app.texts()).toContain("已开启：Plan · Agent · Debug");

  // 点击高级选项展开提示词引导与防滥用开关
  await app.press("id:settings-ask-question-advanced-toggle");
  expect(app.texts()).toContain("提示词引导");
  expect(app.enabled("id:settings-ask-question-anti-description")).toBe(true);

  await app.press("id:settings-ask-question-guidance-full");
  await app.press("id:settings-ask-question-cache-confirm");
  await app.press("id:settings-ask-question-anti-description");
  await app.press("id:settings-ask-question-cache-confirm");
  await app.press("id:settings-ask-question-anti-user-rule");
  await app.press("id:settings-ask-question-cache-confirm");

  // 不破坏历史前缀的项直接生效，不弹出确认框
  await app.press("id:settings-ask-question-anti-sys-reminder");
  expect(app.texts()).not.toContain("修改此项将重建提示词缓存？");
  await app.press("id:settings-ask-question-auto-reject-first");
  expect(app.texts()).not.toContain("修改此项将重建提示词缓存？");
  expect(calls.at(-1)).toBe("ask-question:plan,agent,debug:full:false:true:true:true");
  expect(app.texts()).toContain("引导：完整 · 约束 3/4");

  // 关闭所有模式后，标题摘要显示已关闭且提示词/强约束选项禁用
  await app.press("id:settings-ask-question-mode-plan");
  await app.press("id:settings-ask-question-cache-confirm");
  await app.press("id:settings-ask-question-mode-agent");
  await app.press("id:settings-ask-question-cache-confirm");
  await app.press("id:settings-ask-question-mode-debug");
  await app.press("id:settings-ask-question-cache-confirm");
  expect(app.texts()).toContain("已关闭");
  expect(app.enabled("id:settings-ask-question-anti-description")).toBe(false);
  expect(app.enabled("id:settings-ask-question-auto-reject-first")).toBe(false);

  // 再次点击可折叠高级选项
  await app.press("id:settings-ask-question-advanced-toggle");
  expect(app.texts()).not.toContain("提示词引导");
});

test("系统设置页可切换子代理执行模式（同步阻塞 / 异步后台）", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  expect(app.texts()).toContain("子代理（Task）");
  expect(app.texts()).toContain("同步阻塞：隐藏并忽略后台参数，等待子代理完成后直接返回结果（下一轮生效）。");

  await app.press("id:settings-subagent-mode-async");
  expect(calls).toEqual(["subagent-mode:async"]);
  expect(app.texts()).toContain("异步后台：默认在后台运行子代理，完成后自动通知主代理（下一轮生效）。");

  await app.press("id:settings-subagent-mode-sync");
  expect(calls).toEqual(["subagent-mode:async", "subagent-mode:sync"]);
  expect(app.texts()).toContain("同步阻塞：隐藏并忽略后台参数，等待子代理完成后直接返回结果（下一轮生效）。");
});

test("系统设置页保存端口与清理存储都走真实边界", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, recordedCalls));
  await app.press("系统设置");
  expect(app.texts()).toContain("代理端口");
  expect(app.texts()).toContain("/Users/test/.cursor-byok-next");
  expect(app.texts()).toContain("1 条调用 · 1 条请求 · 1 个响应块");
  expect(app.enabled("保存端口")).toBe(false);
  await app.clear("id:settings-port");
  await app.type("id:settings-port", "41234");
  expect(app.enabled("保存端口")).toBe(true);
  await app.press("保存端口");
  expect(calls).toEqual(["port:41234"]);
  expect(app.texts()).toContain("端口已保存，下次开启接管时生效。");
  await app.press("清空详情");
  expect(app.texts()).toContain("清空请求和响应详情？");
  await app.press("删除已存详情");
  expect(calls).toContain("clear-details");
  expect(app.texts()).toContain("详细记录已清理。");
  await app.press("清空全部");
  expect(app.texts()).toContain("清空全部调用记录？");
  await app.press("删除全部记录");
  expect(calls).toContain("clear-all");
});

test("系统设置页 Debug 分组随实例抓包绑定出现或隐藏", async () => {
  // 1. 实际生成的 NSH Harness.prototype 上四个抓包实例方法必须同在或同无（防止某个方法误写为 static）
  const proto = Harness.prototype as unknown as Record<string, unknown>;
  const captureMethods = [
    typeof proto.captureEnabled,
    typeof proto.setCaptureEnabled,
    typeof proto.clearCaptures,
    typeof proto.debuggerUrl,
  ];
  const allPresent = captureMethods.every((kind) => kind === "function");
  const allAbsent = captureMethods.every((kind) => kind === "undefined");
  expect(allPresent || allAbsent).toBe(true);

  const nativeApp = await open("./test-fixtures/App.tsx", {
    ...options(ready),
    host: {
      ...options(ready).host,
      params: { capture: "native" },
    },
  });
  await nativeApp.press("系统设置");
  expect(nativeApp.texts().includes("捕获 upstream 流量")).toBe(allPresent);
  expect(nativeApp.texts().includes("清空捕获")).toBe(allPresent);

  // 2. feature 关闭（四个方法均不存在）时隐藏 Debug 分组
  const disabledApp = await open("./test-fixtures/App.tsx", options(ready));
  await disabledApp.press("系统设置");
  expect(disabledApp.texts()).not.toContain("捕获 upstream 流量");
  expect(disabledApp.texts()).not.toContain("清空捕获");

  // 3. 缺少实例 clearCaptures（例如误写为静态方法）时同样隐藏 Debug 分组
  const brokenApp = await open("./test-fixtures/App.tsx", {
    ...options(ready),
    host: {
      ...options(ready).host,
      params: { capture: "missingClearCaptures" },
    },
  });
  await brokenApp.press("系统设置");
  expect(brokenApp.texts()).not.toContain("捕获 upstream 流量");

  // 4. 四个方法均在实例上时，显示 Debug 分组并可开关与清空
  const captureCalls: string[] = [];
  const base = options(ready, captureCalls);
  const enabledApp = await open("./test-fixtures/App.tsx", {
    ...base,
    host: {
      ...base.host,
      params: { capture: "instance", debuggerUrl: "http://127.0.0.1:45678/__debuger__/" },
      handlers: {
        ...base.host.handlers,
        "cursor.setCaptureEnabled": ({ enabled }: { enabled: boolean }) => {
          captureCalls.push(enabled ? "capture-on" : "capture-off");
          return enabled;
        },
        "cursor.clearCaptures": () => {
          captureCalls.push("clear-captures");
        },
      },
    },
  });
  await enabledApp.press("系统设置");
  expect(enabledApp.texts()).toContain("调试");
  expect(enabledApp.texts()).toContain("捕获 upstream 流量");
  expect(enabledApp.enabled("id:settings-open-debugger")).toBe(false);

  await enabledApp.press("id:settings-capture");
  expect(captureCalls).toContain("capture-on");
  expect(enabledApp.enabled("id:settings-open-debugger")).toBe(true);

  // 打开调试页通过 openUrl 打开 backend 的 /__debuger__/（能力由 nsh.json 授予）
  await enabledApp.press("id:settings-open-debugger");
  expect(enabledApp.openedUrls()).toContain("http://127.0.0.1:45678/__debuger__/");

  await enabledApp.press("id:settings-clear-captures");
  expect(enabledApp.texts()).toContain("确认清空所有已录制的请求？");
  await enabledApp.press("role:alertdialog >> 清空捕获");
  expect(captureCalls).toContain("clear-captures");
});

test("调试页未就绪时点击打开调试页显示提示而不是静默", async () => {
  const base = options(ready);
  const app = await open("./test-fixtures/App.tsx", {
    ...base,
    host: {
      ...base.host,
      params: { capture: "instance" },
      handlers: {
        ...base.host.handlers,
        "cursor.setCaptureEnabled": ({ enabled }: { enabled: boolean }) => enabled,
      },
    },
  });
  await app.press("系统设置");
  await app.press("id:settings-capture");
  expect(app.enabled("id:settings-open-debugger")).toBe(true);

  // debuggerUrl() 为 null（backend 尚未监听）时点击应提示，而非什么都不发生
  await app.press("id:settings-open-debugger");
  expect(app.texts().join("\n")).toContain("调试页尚未就绪");
  expect(app.openedUrls()).toEqual([]);
});

test("系统设置页的外观与语言选择立即生效并记住", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  // Following the system needs no native call: it is the window's default.
  expect(calls).toEqual([]);
  await app.press("系统设置");
  await app.press("暗色");
  expect(app.storage()["cursor-byok-next:appearance:dev"]).toBe("dark");
  expect(app.storage()["cursor-byok-next:appearance"]).toBeUndefined();
  expect(app.texts()).toContain("跟随系统");
  expect(calls).toEqual(["appearance:dark"]);
  await app.press("亮色");
  expect(calls).toEqual(["appearance:dark", "appearance:light"]);
  await app.press("跟随系统");
  expect(app.storage()["cursor-byok-next:appearance:dev"]).toBeUndefined();
  expect(calls).toEqual(["appearance:dark", "appearance:light", "appearance:system"]);
  expect(app.texts()).toContain("外观");
  await app.press("id:settings-language");
  await app.press("English");
  expect(app.texts()).toContain("Appearance");
  expect(app.texts()).not.toContain("外观");
  expect(app.storage()["cursor-byok-next:locale:dev"]).toBe("en-US");
  expect(app.storage()["cursor-byok-next:locale"]).toBeUndefined();
});

test("打包模式下外观与语言写入生产存储键", async () => {
  const setup: OpenOptions = options(ready);
  setup.modules = {
    ...setup.modules,
    nsh: {
      ...setup.modules?.nsh,
      appInfo: () => ({ id: "dev.cursorbyoknext.app", name: "Cursor-BYOK-Next", version: "0.0.1", build: 1, development: false }),
    },
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("暗色");
  expect(app.storage()["cursor-byok-next:appearance"]).toBe("dark");
  expect(app.storage()["cursor-byok-next:appearance:dev"]).toBeUndefined();
  await app.press("id:settings-language");
  await app.press("English");
  expect(app.storage()["cursor-byok-next:locale"]).toBe("en-US");
  expect(app.storage()["cursor-byok-next:locale:dev"]).toBeUndefined();
});

test("检查到更新时弹出带 Markdown 的对话框", async () => {
  const setup: OpenOptions = options(ready);
  setup.modules = {
    ...setup.modules,
    "nsh/updater": {
      checkForUpdate: async () => ({
        version: "1.1.0",
        notes: "## 新功能\n\n- **Markdown** 渲染\n- 普通列表项",
        url: "https://example.com/app.zip",
        canInstall: true,
        shell: false,
      }),
      shellInfo: () => ({ version: "0.1.0", nshVersion: "0.9.0", packages: false }),
      downloadUpdate: async () => {},
      installAndRestart: async () => {},
    },
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("id:settings-check-update");
  await app.waitUntil(() => app.texts().includes("更新到 v1.1.0"));
  expect(app.texts().some((line) => line.includes("以来的更新内容"))).toBe(true);
  expect(app.texts()).toContain("新功能");
  expect(app.texts()).toContain("Markdown 渲染");
  expect(app.texts()).toContain("普通列表项");
  expect(app.texts()).toContain("重启以更新");
  expect(app.texts().some((line) => line.includes("##"))).toBe(false);
  expect(app.texts().some((line) => line.includes("**"))).toBe(false);

  await app.press("id:update-dialog-later");
  await app.waitUntil(() => !app.texts().includes("更新到 v1.1.0"));
  expect(app.texts()).toContain("有新版本 1.1.0。");

  await app.press("id:settings-view-update");
  await app.waitUntil(() => app.texts().includes("更新到 v1.1.0"));
  expect(app.texts()).toContain("新功能");
});

test("点击重启以更新后在弹窗底部固定展示实时下载进度，失败后可重试", async () => {
  let attempt = 0;

  const longNotes = [
    "## 更新内容",
    ...Array.from({ length: 40 }, (_, i) => `- 第 ${i + 1} 项长更新说明，用于撑开滚动区域`),
  ].join("\n");

  const setup: OpenOptions = options(ready);
  setup.modules = {
    ...setup.modules,
    "nsh/updater": {
      checkForUpdate: async () => ({
        version: "1.2.0",
        notes: longNotes,
        url: "https://example.com/app.zip",
        canInstall: true,
        shell: false,
      }),
      shellInfo: () => ({ version: "0.1.0", nshVersion: "0.9.0", packages: false }),
      downloadUpdate: async () => {
        attempt += 1;
        if (attempt === 1) {
          throw new Error("connection reset");
        }
      },
      installAndRestart: async () => {},
    },
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("id:settings-check-update");
  await app.waitUntil(() => app.texts().includes("更新到 v1.2.0"));

  // First attempt fails: surfaces the install-specific error above the footer and keeps retry enabled.
  await app.press("id:update-dialog-install");
  await app.waitUntil(() => app.texts().includes("下载或安装更新失败：connection reset"));
  expect(app.texts()).toContain("重启以更新");

  // Retry succeeds and transitions to 100% / restarting with the pinned progress bar.
  await app.press("id:update-dialog-install");
  await app.waitUntil(() => app.texts().includes("正在重启以安装更新。"));
  expect(attempt).toBe(2);
  expect(app.shows("id:update-dialog-progress")).toBe(true);
  expect(app.texts()).toContain("100%");
  expect(app.texts()).toContain("正在重启…");
});

test("启动或后台发现更新时仅在侧栏与托盘亮红点不弹窗，进入设置页后消隐红点并保留更新卡片", async () => {
  const trayStates: Array<{ tooltip?: string; title?: ReadonlyArray<{ text: string; color?: string }>; menuLabels: string[] }> = [];
  const setup: OpenOptions = options(ready);
  setup.host = { ...setup.host, params: { startUpdateScheduler: true } };
  setup.modules = {
    ...setup.modules,
    "nsh/updater": {
      checkForUpdate: async () => ({
        version: "1.1.0",
        notes: "## 新功能\n\n- 后台静默更新提示",
        url: "https://example.com/app.zip",
        canInstall: true,
        shell: false,
      }),
      shellInfo: () => ({ version: "0.1.0", nshVersion: "0.9.0", packages: false }),
      downloadUpdate: async () => {},
      installAndRestart: async () => {},
    },
    "nsh/desktop": {
      "Tray.set": (opts: {
        tooltip?: string;
        title?: ReadonlyArray<{ text: string; color?: string }>;
        menu?: ReadonlyArray<{ label?: string }>;
      } | null) => {
        if (!opts) return;
        trayStates.push({
          tooltip: opts.tooltip,
          title: opts.title,
          menuLabels: (opts.menu ?? []).map((item) => item.label ?? "").filter(Boolean),
        });
      },
    },
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.waitFor("id:nav-settings-update-dot");
  expect(app.texts()).not.toContain("更新到 v1.1.0");
  expect(app.accessibility("id:nav-settings")?.label).toBe("系统设置（有新版本 1.1.0）");
  expect(trayStates.at(-1)?.title?.map((run) => run.text)).toEqual(["•"]);
  expect(trayStates.at(-1)?.menuLabels).toContain("发现新版本 v1.1.0…");

  await app.press("id:nav-settings");
  await app.waitUntil(() => !app.shows("id:nav-settings-update-dot"));
  expect(app.storage()["cursor-byok-next:updates:acknowledgedVersion:dev"]).toBe("1.1.0");
  expect(app.accessibility("id:settings-tab-about")?.selected).toBe(true);
  expect(app.texts()).not.toContain("界面");
  expect(app.texts()).toContain("有新版本 1.1.0。");
  expect(app.texts()).toContain("重启以更新");
  expect(trayStates.at(-1)?.title).toBeUndefined();
  expect(trayStates.at(-1)?.menuLabels).toContain("发现新版本 v1.1.0…");

  await app.press("id:settings-auto-update");
  expect(app.storage()["cursor-byok-next:updates:autoCheck:dev"]).toBe("false");
  await app.press("id:settings-auto-update");
  expect(app.storage()["cursor-byok-next:updates:autoCheck:dev"]).toBeUndefined();

  await app.press("供应商");
  await app.press("id:nav-settings");
  expect(app.accessibility("id:settings-tab-all")?.selected).toBe(true);
  expect(app.texts()).toContain("界面");
});

test("原生外观失败时仍保留外观选择", async () => {
  const setup = options(ready);
  setup.host.handlers["desktop.setAppearance"] = () => {
    throw new Error("AppKit 不可用");
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("暗色");
  expect(app.storage()["cursor-byok-next:appearance:dev"]).toBe("dark");
  expect(app.texts()).toContain("外观");
  expect(app.texts()).toContain("暗色");
});

test("系统设置页的 Dock 开关立即切换并保留真实返回值", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  expect(app.texts()).toContain("在 Dock 栏显示");
  await app.press("id:settings-dock");
  expect(calls).toEqual(["dock-off"]);
  await app.press("id:settings-dock");
  expect(calls).toEqual(["dock-off", "dock-on"]);
});

test("Dock 设置保存失败时显示错误并保留已确认的状态", async () => {
  const setup = options(ready);
  setup.host.handlers["desktop.setDockIconVisible"] = () => {
    throw new Error("Dock 设置保存失败");
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("id:settings-dock");
  expect(app.texts()).toContain("Dock 设置保存失败");
  await app.press("id:settings-dock");
  expect(app.texts()).toContain("在 Dock 栏显示");
});

test("非 macOS 平台不显示 Dock 设置", async () => {
  const setup = { ...options({ ...ready, platform: "windows" }), platform: "windows" as const };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  expect(app.texts()).not.toContain("在 Dock 栏显示");
});

test("系统设置页在端口越界时给出错误文案", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.press("系统设置");
  await app.type("id:settings-port", "70000");
  expect(app.texts()).toContain("请填写 0–65535 之间的整数");
  expect(app.enabled("保存端口")).toBe(false);
});

test("清空端口字段表示沿用上次绑定的端口", async () => {
  const calls: string[] = [];
  const chosen = { ...ready, preferredProxyPort: 41234 };
  const app = await open("./test-fixtures/App.tsx", options(chosen, calls));
  await app.press("系统设置");
  expect(app.enabled("保存端口")).toBe(false);
  await app.clear("id:settings-port");
  expect(app.enabled("保存端口")).toBe(true);
  await app.press("保存端口");
  expect(calls).toEqual(["port:null"]);
});

test("数据概览页显示用量与时间范围", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.press("数据概览");
  expect(app.texts()).toContain("Token 用量");
  expect(app.texts()).toContain("LLM 调用");
  expect(app.texts()).toContain("缓存命中率");
  expect(app.texts()).toContain("价值估算");
  expect(app.texts()).toContain("过去一年的 Token 用量");
  await app.press("id:overview-preset-week");
  expect(app.texts()).toContain("近一周");
  await app.press("id:overview-custom");
  expect(app.texts()).toContain("开始时间");
  await app.press("近4小时");
  expect(app.texts()).not.toContain("开始时间");
  await app.press("id:overview-custom");
  await app.press("应用");
});

test("数据概览页分别查询时间范围与过去一年日历，零用量桶时显示空状态", async () => {
  const overviewRequests: Array<{ startMs: number | null; endMs: number | null; modelHashes: string[] }> = [];
  const setup = options(ready);
  (setup.host.handlers as Record<string, unknown>)["calls.overview"] = ({
    startMs,
    endMs,
    modelHashes,
  }: {
    startMs: number | null;
    endMs: number | null;
    modelHashes: string[];
  }) => {
    overviewRequests.push({ startMs, endMs, modelHashes });
    return {
      ...emptyOverview,
      tokenUsageSeries: [
        { bucketStartMs: 1_700_000_000_000, inputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 },
      ],
    };
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("数据概览");
  await app.waitUntil(() => overviewRequests.length >= 2);
  expect(app.texts()).toContain("这段时间没有 Token 用量。");
  expect(overviewRequests.some((req) => req.startMs !== null && req.endMs !== null)).toBe(true);
  expect(overviewRequests.some((req) => req.startMs === null && req.endMs === null)).toBe(true);

  const yearCountBefore = overviewRequests.filter((req) => req.startMs === null && req.endMs === null).length;
  await app.press("id:overview-preset-week");
  await app.waitUntil(() => overviewRequests.length >= 3);
  const yearCountAfter = overviewRequests.filter((req) => req.startMs === null && req.endMs === null).length;
  expect(yearCountAfter).toBe(yearCountBefore);
});

test("数据概览页支持按模型筛选并一键清除筛选", async () => {
  const overviewRequests: Array<{ startMs: number | null; endMs: number | null; modelHashes: string[] }> = [];
  const seed: CustomProviderView[] = [
    {
      id: "acme-openai",
      name: "acme-openai",
      kind: "custom",
      baseUrl: "https://acme.test/v1",
      host: "acme.test",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "主密钥", maskedSecret: "sk-1...abcd", enabled: true }],
      models: [
        {
          id: "gpt-5",
          displayName: "GPT-5",
          protocol: null,
          images: true,
          maxOutputTokens: null,
          contextWindow: 1_000_000,
          price: null,
          efforts: null,
          fast: true,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];
  const setup = options(ready, [], emptyCalls, seed);
  (setup.host.handlers as Record<string, unknown>)["calls.overview"] = ({
    startMs,
    endMs,
    modelHashes,
  }: {
    startMs: number | null;
    endMs: number | null;
    modelHashes: string[];
  }) => {
    overviewRequests.push({ startMs, endMs, modelHashes });
    return sampleOverview;
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("数据概览");
  await app.waitUntil(() => overviewRequests.length >= 2);

  await app.press("id:overview-custom");
  await app.waitUntil(() => app.texts().includes("GPT-5"));
  await app.press("GPT-5");
  await app.press("id:overview-custom-apply");
  await app.waitUntil(() => app.texts().includes("已筛选 1 个模型"));
  expect(overviewRequests.some((req) => req.modelHashes.includes("custom:acme-openai/gpt-5"))).toBe(true);

  const countBeforeClear = overviewRequests.length;
  await app.press("id:overview-clear-models");
  await app.waitUntil(() => !app.texts().includes("已筛选 1 个模型"));
  await app.waitUntil(() => overviewRequests.length > countBeforeClear);
  expect(overviewRequests.at(-1)?.modelHashes).toEqual([]);
});

test("调用详细空状态与英文文案", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.press("调用详细");
  expect(app.texts()).toContain("还没有调用记录。Cursor 通过本应用调用模型后，每次调用都会显示在这里。");
  await app.press("系统设置");
  expect(app.enabled("清空详情")).toBe(false);
  expect(app.enabled("清空全部")).toBe(false);
  await app.press("id:settings-language");
  await app.press("English");
  await app.press("Calls");
  expect(app.texts()).toContain("No call records yet. Each call appears here once Cursor makes model requests through this app.");
});

test("macOS 关闭最后一个窗口时自动隐藏 Dock 图标，最小化保留且重开恢复", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.host.send("window.minimize", {});
  expect(app.window("main").state()?.minimized).toBe(true);
  expect(calls).toEqual([]);
  await app.host.send("tray.open", {});
  expect(app.window("main").state()?.visible).toBe(true);
  expect(calls).toEqual([]);
  await app.window("main").pressClose();
  expect(app.window("main").state()?.visible).toBe(false);
  expect(calls).toEqual(["window:closed"]);
  await app.host.send("tray.open", {});
  expect(app.window("main").state()?.visible).toBe(true);
  expect(calls).toEqual(["window:closed", "window:open"]);
});

test("开发模式下禁用开机自启开关并显示说明", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.press("系统设置");
  expect(app.texts()).toContain("开机自启");
  expect(app.texts()).toContain("仅打包后的独立应用支持开机自启（当前为开发运行模式）。");
  expect(app.enabled("id:settings-autostart")).toBe(false);
});

test("打包模式下开机自启同步系统状态、支持待批准提示与失败回显", async () => {
  const calls: string[] = [];
  let launchAtLogin = true;
  let pendingApproval = false;
  let failNext = false;
  const setup: OpenOptions = options(ready, calls);
  setup.modules = {
    ...setup.modules,
    nsh: {
      ...setup.modules?.nsh,
      appInfo: () => ({ id: "dev.cursorbyoknext.app", name: "Cursor-BYOK-Next", version: "0.0.1", build: 1, development: false }),
    },
    "nsh/desktop": {
      "Application.launchAtLogin": async () => launchAtLogin,
      "Application.setLaunchAtLogin": async (next: boolean) => {
        calls.push(next ? "autostart-on" : "autostart-off");
        if (failNext) {
          failNext = false;
          throw new Error("系统拒绝更改登录项");
        }
        launchAtLogin = pendingApproval ? false : next;
      },
    },
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  expect(app.enabled("id:settings-autostart")).toBe(true);
  expect(app.texts()).toContain("登录系统时自动启动 Cursor-BYOK-Next。");
  await app.press("id:settings-autostart");
  expect(calls).toEqual(["autostart-off"]);

  pendingApproval = true;
  await app.press("id:settings-autostart");
  expect(calls).toEqual(["autostart-off", "autostart-on"]);
  expect(app.texts()).toContain("已请求开启自启，但系统尚未允许。请在系统设置的「登录项」或「启动应用」中允许 Cursor-BYOK-Next。");

  failNext = true;
  await app.press("id:settings-autostart");
  expect(app.texts()).toContain("系统拒绝更改登录项");
});

test("静默启动开关立即保存并独立于开机自启显示", async () => {
  const calls: string[] = [];
  const setup = { ...options({ ...ready, platform: "windows" }, calls), platform: "windows" as const };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  expect(app.texts()).toContain("静默启动");
  expect(app.texts()).not.toContain("在 Dock 栏显示");
  await app.press("id:settings-silent-start");
  expect(calls).toEqual(["silent-on"]);
  await app.press("id:settings-silent-start");
  expect(calls).toEqual(["silent-on", "silent-off"]);
});

test("静默启动保存失败时显示错误并保留已确认状态", async () => {
  const setup = options(ready);
  setup.host.handlers["desktop.setSilentStart"] = () => {
    throw new Error("静默启动保存失败");
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("id:settings-silent-start");
  expect(app.texts()).toContain("静默启动保存失败");
});

test("静默启动时初始隐藏窗口并在托盘打开后恢复 Dock 状态", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  setup.host.handlers["desktop.snapshot"] = () => ({
    showDockIcon: true,
    silentStart: true,
    interfaceFont: "system",
    enhancedFontCached: false,
    enhancedFontBytes: 0,
  });
  const app = await open("./test-fixtures/App.tsx", setup);
  expect(app.window("main").state()?.visible).toBe(false);
  await app.host.send("tray.open", {});
  expect(app.window("main").state()?.visible).toBe(true);
  expect(calls).toEqual(["window:open"]);
});

test("开发模式下忽略静默启动且关闭窗口直接关闭而非隐藏到托盘", async () => {
  const calls: string[] = [];
  const setup: OpenOptions = options(ready, calls);
  setup.host = { ...setup.host, params: { development: true } };
  setup.host.handlers!["desktop.snapshot"] = () => ({
    showDockIcon: true,
    silentStart: true,
    interfaceFont: "system",
    enhancedFontCached: false,
    enhancedFontBytes: 0,
  });
  const app = await open("./test-fixtures/App.tsx", setup);
  expect(app.window("main").state()?.visible).toBe(true);
  await app.window("main").pressClose();
  expect(app.window("main").state()).toBeNull();
  expect(calls).toEqual([]);
});

test("Windows 与 Linux 关闭窗口隐藏到托盘且可重新打开", async () => {
  for (const os of ["windows", "linux"] as const) {
    const app = await open("./test-fixtures/App.tsx", {
      ...options({ ...ready, platform: os }),
      platform: os,
    });
    expect(app.window("main").state()?.visible).toBe(true);
    await app.window("main").pressClose();
    expect(app.window("main").state()?.visible).toBe(false);
    await app.host.send("tray.open", {});
    expect(app.window("main").state()?.visible).toBe(true);
  }
});

test("macOS 收到系统 reopen 时从隐藏或最小化恢复窗口且只同步一次 Dock 状态", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  expect(calls).toEqual([]);

  await app.host.send("window.minimize", {});
  expect(app.window("main").state()?.minimized).toBe(true);
  await app.reopen();
  expect(app.window("main").state()?.visible).toBe(true);
  expect(app.window("main").state()?.minimized).toBe(false);
  expect(calls).toEqual([]);

  await app.window("main").pressClose();
  expect(app.window("main").state()?.visible).toBe(false);
  expect(calls).toEqual(["window:closed"]);

  await app.reopen();
  expect(app.window("main").state()?.visible).toBe(true);
  expect(calls).toEqual(["window:closed", "window:open"]);
});

test("静默启动时收到系统 reopen 会显示主窗口并只同步一次 Dock 状态", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  setup.host.handlers["desktop.snapshot"] = () => ({
    showDockIcon: true,
    silentStart: true,
    interfaceFont: "system",
    enhancedFontCached: false,
    enhancedFontBytes: 0,
  });
  const app = await open("./test-fixtures/App.tsx", setup);
  expect(app.window("main").state()?.visible).toBe(false);
  await app.reopen();
  expect(app.window("main").state()?.visible).toBe(true);
  expect(calls).toEqual(["window:open"]);
});

test("Windows 与 Linux 关闭窗口后收到系统 reopen 会重新显示窗口", async () => {
  for (const os of ["windows", "linux"] as const) {
    const app = await open("./test-fixtures/App.tsx", {
      ...options({ ...ready, platform: os }),
      platform: os,
    });
    expect(app.window("main").state()?.visible).toBe(true);
    await app.window("main").pressClose();
    expect(app.window("main").state()?.visible).toBe(false);
    await app.reopen();
    expect(app.window("main").state()?.visible).toBe(true);
  }
});

test("添加自定义供应商时空表单可直接关闭，已输入内容关闭前需确认", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));

  const formVisible = () => app.texts().includes("检测协议");
  const confirmVisible = () => app.texts().includes("放弃已填写的内容？");
  await app.press("id:providers-add-open");
  await app.waitUntil(formVisible);
  await app.press("id:provider-add-cancel");
  await app.waitUntil(() => !formVisible());
  expect(confirmVisible()).toBe(false);

  await app.press("id:providers-add-open");
  await app.waitUntil(formVisible);
  await app.type("id:provider-add-name", "draft-relay");
  await app.press("id:provider-add-cancel");
  await app.waitUntil(confirmVisible);
  expect(formVisible()).toBe(true);

  await app.press("id:provider-add-discard-cancel");
  await app.waitUntil(() => !confirmVisible());
  expect(formVisible()).toBe(true);

  await app.press("id:provider-add-cancel");
  await app.waitUntil(confirmVisible);
  await app.press("id:provider-add-discard");
  await app.waitUntil(() => !confirmVisible() && !formVisible());
});

test("添加供应商的候选模型右键菜单可测试、复制、暂存图片与模型设置", async () => {
  const calls: string[] = [];
  const clipboard: string[] = [];
  const fetched: FetchedModelView[] = [
    { id: "gpt-5", displayName: "GPT-5", images: false, fast: true },
    { id: "claude-opus-4", displayName: "Claude Opus 4", images: false, fast: true },
  ];
  const setup: OpenOptions = options(ready, calls, emptyCalls, [], fetched);
  setup.modules = {
    nsh: {
      "Clipboard.writeText": async (text: string) => {
        clipboard.push(text);
        return "requested";
      },
    },
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));
  await app.press("id:providers-add-open");
  await app.type("id:provider-add-name", "menu-add");
  await app.type("id:provider-add-base-url", "https://menu.example.com/v1");
  await app.press("id:provider-add-fetch-models");
  await app.waitUntil(() => app.texts().includes("已选 0 / 2"));

  await app.rightClick("id:provider-add-fetch-chip-gpt-5");
  await app.waitUntil(() => app.texts().includes("测试此模型"));
  expect(app.texts()).toContain("复制模型 ID");
  expect(app.texts()).toContain("开启图片输入");
  expect(app.texts()).toContain("模型设置…");
  await app.press("复制模型 ID");
  expect(clipboard).toEqual(["gpt-5"]);

  await app.rightClick("id:provider-add-fetch-chip-gpt-5");
  await app.press("测试此模型");
  await app.waitUntil(() => app.texts().includes("120 ms"));
  expect(calls).toContain("testPreviewModel:gpt-5");

  await app.rightClick("id:provider-add-fetch-chip-gpt-5");
  await app.press("开启图片输入");

  await app.rightClick("id:provider-add-fetch-chip-gpt-5");
  await app.press("模型设置…");
  await app.waitUntil(() => app.texts().includes("模型设置"));
  await app.clear("id:model-settings-name");
  await app.type("id:model-settings-name", "GPT-5 Custom");
  await app.type("id:model-settings-price-input", "1");
  await app.press("保存模型");
  await app.waitUntil(() => !app.texts().includes("模型设置"));

  await app.press("id:provider-add-fetch-chip-gpt-5");
  await app.waitUntil(() => app.texts().includes("已选 1 / 2"));
  await app.press("id:provider-add-submit");
  await app.waitUntil(() => app.texts().includes("基本信息"));
  expect(app.texts()).toContain("GPT-5 Custom");
});

test("添加供应商时把 /models 的上下文与显示名预填进模型", async () => {
  const fetched: FetchedModelView[] = [
    {
      id: "tokensmith/claude-opus-5-5",
      displayName: "Claude Opus 5.5",
      contextWindow: 1_000_000,
      maxOutputTokens: 128_000,
      images: true,
      efforts: null,
      fast: false,
      price: {
        input: 4,
        output: 20,
        cacheRead: 0.2,
        cacheWrite: 5,
        cacheWrite1h: null,
        tiers: [],
      },
      protocol: "anthropic",
    },
  ];
  const app = await open(
    "./test-fixtures/App.tsx",
    options(ready, [], emptyCalls, [], fetched),
  );
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));
  await app.press("id:providers-add-open");
  await app.type("id:provider-add-name", "tokensmith");
  await app.type("id:provider-add-base-url", "https://www.tokensmith.test/v1");
  await app.press("id:provider-add-fetch-models");
  await app.waitUntil(() => app.texts().includes("已选 0 / 1"));
  // The chip names the model and carries its advertised context window.
  expect(app.texts()).toContain("Claude Opus 5.5 · 1.0M");
  await app.press("id:provider-add-fetch-chip-tokensmith/claude-opus-5-5");
  await app.press("id:provider-add-submit");
  await app.waitUntil(() => app.texts().includes("基本信息"));
  // The added model keeps what the response told us, not blanks.
  expect(app.texts()).toContain("Claude Opus 5.5");
  expect(app.texts()).toContain("1.0M");
});

test("添加供应商的候选模型可按前缀分组全选与全不选", async () => {
  const fetched: FetchedModelView[] = [
    { id: "acme-openai/gpt-6-astra", displayName: "GPT-6 Astra", images: false, fast: true },
    { id: "acme-openai/gpt-6.2-sol", displayName: "GPT-6.2 Sol", images: false, fast: true },
    { id: "northwind/glm-5.3", displayName: "GLM-5.3", images: false, fast: true },
    { id: "northwind/kimi-k3.1-pro", displayName: "Kimi-K3.1 Pro", images: false, fast: true },
  ];
  const app = await open(
    "./test-fixtures/App.tsx",
    options(ready, [], emptyCalls, [], fetched),
  );
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));
  await app.press("id:providers-add-open");
  await app.type("id:provider-add-name", "group-test");
  await app.type("id:provider-add-base-url", "https://group.example.com/v1");
  await app.press("id:provider-add-fetch-models");
  await app.waitUntil(() => app.texts().includes("已选 0 / 4"));

  // Not all picked: the group name selects the whole group.
  await app.press("id:provider-add-group-toggle-acme-openai");
  await app.waitUntil(() => app.texts().includes("已选 2 / 4"));
  // All picked: the same click clears the group.
  await app.press("id:provider-add-group-toggle-acme-openai");
  await app.waitUntil(() => app.texts().includes("已选 0 / 4"));

  // One of two picked is still "not all": the group name completes it.
  await app.press("id:provider-add-fetch-chip-acme-openai/gpt-6-astra");
  await app.waitUntil(() => app.texts().includes("已选 1 / 4"));
  await app.press("id:provider-add-group-toggle-acme-openai");
  await app.waitUntil(() => app.texts().includes("已选 2 / 4"));

  await app.press("id:provider-add-group-toggle-northwind");
  await app.waitUntil(() => app.texts().includes("已选 4 / 4"));
  await app.press("id:provider-add-group-toggle-northwind");
  await app.waitUntil(() => app.texts().includes("已选 2 / 4"));
});

test("添加供应商支持协议探测、逐模型矩阵、全选与图标模式切换", async () => {
  const fetched: FetchedModelView[] = [
    { id: "gpt-5", displayName: "GPT-5", images: false, fast: true },
    { id: "claude-sonnet-4", displayName: "Claude Sonnet 4", images: false, fast: true },
  ];
  const setup: OpenOptions = options(ready, [], emptyCalls, [], fetched);
  setup.host!.handlers!["providers.detectProtocols"] = () => [
    {
      protocol: "openai-chat",
      ok: false,
      status: 404,
      error: "not found",
      ms: 85,
      base: "https://relay.example.com/v1",
      model: "gpt-5",
    },
    {
      protocol: "openai-responses",
      ok: true,
      status: 200,
      error: "",
      ms: 42,
      base: "https://relay.example.com/v1",
      model: "gpt-5",
    },
  ];
  setup.host!.handlers!["providers.detectModels"] = () => ({
    results: [
      {
        protocol: "openai-responses",
        ok: true,
        status: 200,
        error: "",
        ms: 42,
        base: "https://relay.example.com/v1",
        model: "gpt-5",
      },
    ],
    models: [
      {
        model: "gpt-5",
        results: [
          { protocol: "openai-chat", ok: false, status: 404, error: "not found", ms: 85, base: "", model: "gpt-5" },
          { protocol: "openai-responses", ok: true, status: 200, error: "", ms: 42, base: "", model: "gpt-5" },
          { protocol: "anthropic", ok: false, status: 400, error: "bad", ms: 30, base: "", model: "gpt-5" },
          { protocol: "gemini", ok: false, status: 404, error: "no", ms: 25, base: "", model: "gpt-5" },
        ],
      },
    ],
  });

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));
  await app.press("id:providers-add-open");
  await app.waitUntil(() => app.texts().includes("自定义供应商"));

  await app.type("id:provider-add-name", "Relay");
  await app.type("id:provider-add-base-url", "https://relay.example.com");

  await app.press("id:provider-add-icon-trigger");
  await app.waitUntil(() => app.texts().includes("自动"));
  await app.press("自动");
  await app.waitUntil(() => app.texts().includes("RE"));

  await app.press("id:provider-add-detect");
  await app.waitUntil(() => app.texts().includes("1 / 2 个协议可用"));
  await app.press("id:provider-add-use-detected");
  expect(app.texts()).toContain("https://relay.example.com/v1");

  await app.press("id:provider-add-fetch-models");
  await app.waitUntil(() => app.texts().includes("已选 0 / 2"));
  await app.press("id:provider-add-select-all");
  await app.waitUntil(() => app.texts().includes("已选 2 / 2"));
  await app.press("id:provider-add-select-none");
  await app.waitUntil(() => app.texts().includes("已选 0 / 2"));
  await app.press("id:provider-add-fetch-chip-gpt-5");
  await app.waitUntil(() => app.texts().includes("已选 1 / 2"));

  await app.press("id:provider-add-detect-each");
  await app.waitUntil(() => app.texts().includes("42ms"));
  expect(app.texts()).toContain("Chat");
  expect(app.texts()).toContain("Responses");
  expect(app.texts()).toContain("Anthropic");
  expect(app.texts()).toContain("Gemini");

  await app.press("id:provider-add-submit");
  await app.waitUntil(() => app.texts().includes("基本信息"));
  expect(app.texts()).toContain("OpenAI Responses");
});

test("可选择并保存 Gemini 原生协议", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));
  await app.press("id:providers-add-open");
  await app.type("id:provider-add-name", "google");
  await app.type("id:provider-add-base-url", "https://generativelanguage.googleapis.com/v1beta");
  await app.type("id:provider-add-key-secret", "gemini-test-key");
  await app.press("Gemini GenerateContent");
  await app.press("id:provider-add-submit");
  await app.waitUntil(() => app.texts().includes("基本信息"));
  expect(app.texts()).toContain("Gemini GenerateContent");
});

test("创建自定义供应商后进入详情页、展示脱敏密钥并支持保存基本配置", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));

  await app.press("id:providers-add-open");
  expect(app.texts()).toContain("自定义供应商");
  expect(app.texts()).toContain("OpenAI 兼容");
  expect(app.texts()).toContain("检测协议");
  expect(app.texts()).toContain("获取模型");
  await app.type("id:provider-add-name", "acme-openai");
  await app.type("id:provider-add-base-url", "https://acme.test/v1");
  await app.type("id:provider-add-key-secret", "sk-real-secret-value-9999");
  await app.press("id:provider-add-submit");

  await app.waitUntil(() => app.texts().includes("基本信息"));
  expect(app.texts()).toContain("acme-openai");
  expect(app.texts()).toContain("acme.test");
  expect(app.texts()).toContain("默认密钥");
  expect(app.texts()).toContain("sk-r...9999");
  expect(app.texts().join("\n")).not.toContain("sk-real-secret-value-9999");

  await app.clear("id:provider-detail-name");
  await app.type("id:provider-detail-name", "acme-prod");
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => app.texts().includes("已保存"));
  expect(app.texts()).toContain("acme-prod");
});

test("自定义供应商详情支持多密钥添加、启用开关与移除", async () => {
  const seed: CustomProviderView[] = [
    {
      id: "p-seed",
      name: "TokenSmith",
      kind: "custom",
      baseUrl: "https://www.tokensmith.test/v1",
      host: "www.tokensmith.test",
      protocol: "openai-chat",
      enabled: true,
      keys: [
        { id: "k-1", label: "主密钥", maskedSecret: "sk-1...aaaa", enabled: true },
      ],
      models: [],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("TokenSmith"));

  await app.press("id:provider-row-p-seed");
  await app.waitUntil(() => app.texts().includes("启用多个密钥时自动按轮询使用"));
  // 详情现在是对话框：它的关闭按钮在对话框底部，列表页仍在背后。
  expect(app.shows("id:provider-detail-close")).toBe(true);
  expect(app.shows("id:provider-detail-name")).toBe(true);

  await app.press("id:provider-keys-add");
  await app.type("id:provider-key-label", "备用密钥");
  await app.type("id:provider-key-secret", "sk-second-secret-8888");
  await app.press("保存密钥");

  await app.waitUntil(() => app.texts().includes("备用密钥"));
  expect(app.texts()).toContain("sk-s...8888");

  await app.press("id:provider-key-switch-k-1");
  await app.press("id:provider-key-remove-k-1");
  await app.waitUntil(() => !app.texts().includes("sk-1...aaaa"));
  expect(app.texts()).toContain("备用密钥");
});

test("自定义供应商支持拉取并搜索勾选 /models 以及手动添加和编辑协议覆盖", async () => {
  const seed: CustomProviderView[] = [
    {
      id: "p-fetch",
      name: "multi-gateway",
      kind: "custom",
      baseUrl: "https://gateway.example.com/v1",
      host: "gateway.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-1...zzzz", enabled: true }],
      models: [{ id: "gpt-existing", displayName: "GPT Existing", protocol: null, images: false, maxOutputTokens: null, contextWindow: null, price: null, efforts: null, fast: true, callIdPolicy: "preserve", systemPrompt: null, headers: [], enabled: true }],
    },
  ];
  const fetched: FetchedModelView[] = [
    { id: "gpt-existing", displayName: "GPT Existing", images: false, fast: true },
    { id: "gpt-5", displayName: "GPT-5", images: false, fast: true },
    { id: "claude-opus-4", displayName: "Claude Opus 4", images: false, fast: true },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, seed, fetched));
  await app.waitUntil(() => app.texts().includes("multi-gateway"));

  await app.press("id:provider-row-p-fetch");
  await app.waitUntil(() => app.texts().includes("1 / 1 已启用"));

  await app.press("id:provider-models-fetch");
  await app.waitUntil(() => app.texts().includes("从接口拉取模型"));
  expect(app.texts()).toContain("已添加");

  await app.type("id:provider-fetch-search", "gpt-5");
  expect(app.texts()).toContain("GPT-5");
  expect(app.texts()).not.toContain("Claude Opus 4");

  await app.press("id:provider-fetch-item-gpt-5");
  await app.press("添加所选 (1)");
  await app.waitUntil(() => app.texts().includes("2 / 2 已启用"));

  await app.press("id:provider-models-add");
  await app.type("id:provider-model-id", "claude-sonnet-4");
  await app.type("id:provider-model-display-name", "Claude Sonnet 4");
  await app.press("id:provider-model-images");
  await app.type("id:provider-model-max-tokens", "8192");
  await app.press("保存模型");

  await app.waitUntil(() => app.texts().includes("3 / 3 已启用"));
  expect(app.texts()).toContain("其他");

  await app.rightClick("id:provider-model-row-claude-sonnet-4");
  await app.press("模型设置…");
  await app.press("id:model-settings-protocol");
  await app.press("Anthropic 兼容");
  expect(app.accessibility("id:model-settings-truncate-call-id")?.checked).toBe("false");
  await app.press("id:model-settings-truncate-call-id");
  expect(app.accessibility("id:model-settings-truncate-call-id")?.checked).toBe("true");
  await app.press("保存模型");
  await app.waitUntil(() => app.texts().includes("未保存"));
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => !app.texts().includes("未保存"));
  await app.rightClick("id:provider-model-row-claude-sonnet-4");
  await app.press("模型设置…");
  await app.waitUntil(() => app.texts().includes("模型设置"));
  expect(app.accessibility("id:model-settings-truncate-call-id")?.checked).toBe("true");
  await app.press("id:model-settings-protocol");
  await app.press("Gemini GenerateContent");
  await app.press("保存模型");
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => !app.texts().includes("未保存"));
  await app.rightClick("id:provider-model-row-claude-sonnet-4");
  await app.press("模型设置…");
  expect(app.texts()).toContain("Gemini GenerateContent");
  await app.press("取消");
});

test("已保存的供应商修改 URL 或协议后未保存直接拉取模型时使用修改后的配置", async () => {
  const seed: CustomProviderView[] = [
    {
      id: "p-edit-fetch",
      name: "saved-gateway",
      kind: "custom",
      baseUrl: "https://old.example.com/v1",
      host: "old.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-1...zzzz", enabled: true }],
      models: [],
    },
  ];
  const fetched: FetchedModelView[] = [
    { id: "claude-4", displayName: "Claude 4", images: false, fast: false },
  ];
  const calls: string[] = [];
  const app = await open(
    "./test-fixtures/App.tsx",
    options(ready, calls, emptyCalls, seed, fetched),
  );
  await app.waitUntil(() => app.texts().includes("saved-gateway"));

  await app.press("id:provider-row-p-edit-fetch");
  await app.waitUntil(() => app.texts().includes("0 / 0 已启用"));

  await app.clear("id:provider-detail-base-url");
  await app.type("id:provider-detail-base-url", "https://new.example.com/v1");
  await app.press("id:provider-detail-protocol");
  await app.press("Anthropic 兼容");
  await app.waitUntil(() => app.texts().includes("有未保存的更改"));

  await app.press("id:provider-models-fetch");
  await app.waitUntil(() => app.texts().includes("从接口拉取模型"));
  expect(calls).toContain("fetchModels:p-edit-fetch:https://new.example.com/v1:anthropic");
});

test("供应商模型目录点组名可整组启用与停用", async () => {
  const baseModel = (id: string, displayName: string, enabled: boolean): ProviderModelView => ({
    id,
    displayName,
    protocol: null,
    images: false,
    maxOutputTokens: null,
    contextWindow: null,
    price: null,
    efforts: null,
    fast: true,
    callIdPolicy: "preserve",
    systemPrompt: null,
    headers: [],
    enabled,
  });
  const seed: CustomProviderView[] = [
    {
      id: "p-group",
      name: "group-gateway",
      kind: "custom",
      baseUrl: "https://group.example.com/v1",
      host: "group.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-g...aaaa", enabled: true }],
      models: [
        baseModel("acme-openai/a", "A", true),
        baseModel("acme-openai/b", "B", true),
        baseModel("northwind/x", "X", false),
        baseModel("northwind/y", "Y", false),
      ],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("group-gateway"));
  await app.press("id:provider-row-p-group");
  await app.waitUntil(() => app.texts().includes("2 / 4 已启用"));

  // The whole group is on: the heading switches it off.
  await app.press("id:provider-model-group-toggle-acme-openai");
  await app.waitUntil(() => app.texts().includes("0 / 4 已启用"));
  // Not all on: the heading switches the group on.
  await app.press("id:provider-model-group-toggle-northwind");
  await app.waitUntil(() => app.texts().includes("2 / 4 已启用"));
  // All on again: another click clears it.
  await app.press("id:provider-model-group-toggle-northwind");
  await app.waitUntil(() => app.texts().includes("0 / 4 已启用"));
});

test("供应商模型列表按 id 前缀分组，超过上限时折叠并可展开", async () => {
  const models: ProviderModelView[] = Array.from({ length: 15 }, (_, index) => ({
    id: `northwind/deepseek-model-${index}`,
    displayName: `DeepSeek Model ${index}`,
    protocol: null,
    images: false,
    maxOutputTokens: null,
    contextWindow: null,
    price: null,
    efforts: null,
    fast: true,
    callIdPolicy: "preserve",
    systemPrompt: null,
    headers: [],
    enabled: true,
  }));
  const seed: CustomProviderView[] = [
    {
      id: "p-fold",
      name: "fold-gateway",
      kind: "custom",
      baseUrl: "https://fold.example.com/v1",
      host: "fold.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-f...aaaa", enabled: true }],
      models,
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("fold-gateway"));
  await app.press("id:provider-row-p-fold");
  await app.waitUntil(() => app.texts().includes("15 / 15 已启用"));
  expect(app.texts()).toContain("northwind");
  expect(app.texts()).toContain("显示其余 3 个");
  expect(app.texts()).not.toContain("DeepSeek Model 14");

  await app.press("id:provider-models-expand");
  await app.waitUntil(() => app.texts().includes("DeepSeek Model 14"));
  expect(app.texts()).toContain("收起");
  expect(app.texts()).not.toContain("显示其余 3 个");

  await app.press("id:provider-models-collapse");
  await app.waitUntil(() => app.texts().includes("显示其余 3 个"));
  expect(app.texts()).not.toContain("DeepSeek Model 14");
});

test("供应商列表支持搜索、打码、折叠已关闭分区与删除确认", async () => {
  const seed: CustomProviderView[] = [
    {
      id: "p-active",
      name: "alpha-ai",
      kind: "custom",
      baseUrl: "https://alpha.example.com/v1",
      host: "alpha.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "主密钥", maskedSecret: "sk-a...1111", enabled: true }],
      models: [{ id: "m-1", displayName: "Model 1", protocol: null, images: false, maxOutputTokens: null, contextWindow: null, price: null, efforts: null, fast: true, callIdPolicy: "preserve", systemPrompt: null, headers: [], enabled: true }],
    },
    {
      id: "p-off",
      name: "beta-off",
      kind: "custom",
      baseUrl: "https://beta.example.com/v1",
      host: "beta.example.com",
      protocol: "anthropic",
      enabled: false,
      keys: [],
      models: [],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("alpha-ai"));

  expect(app.texts()).toContain("sk-a...1111");
  expect(app.texts()).toContain("已关闭的供应商 1");
  expect(app.texts()).toContain("beta-off");

  await app.press("id:providers-disabled-toggle");
  expect(app.texts()).not.toContain("beta-off");
  await app.press("id:providers-disabled-toggle");
  expect(app.texts()).toContain("beta-off");

  await app.type("id:providers-search", "alpha");
  expect(app.texts()).toContain("alpha-ai");
  expect(app.texts()).not.toContain("beta-off");
  await app.clear("id:providers-search");

  await app.press("id:provider-switch-p-active");
  await app.waitUntil(() => app.texts().includes("已关闭的供应商 2"));

  const rowLayout = app.layout("id:provider-row-p-active");
  const switchLayout = app.layout("id:provider-switch-p-active");
  expect(rowLayout).not.toBeNull();
  expect(switchLayout).not.toBeNull();
  expect(rowLayout!.x + rowLayout!.width).toBeGreaterThan(
    switchLayout!.x + switchLayout!.width,
  );

  // 点击横条左上角内边距区域即可打开详情，且背景列表不发生位移
  await app.press("id:provider-row-p-active", { position: { x: 4, y: 4 } });
  await app.waitUntil(() => app.texts().includes("删除供应商"));
  const rowLayoutWhileOpen = app.layout("id:provider-row-p-active");
  expect(rowLayoutWhileOpen?.y).toBe(rowLayout!.y);
  await app.press("关闭");
  await app.waitUntil(() => !app.texts().includes("删除供应商"));

  // 点击横条最右侧箭头区域同样可打开详情
  await app.press("id:provider-row-p-active", {
    position: { x: rowLayout!.width - 8, y: rowLayout!.height / 2 },
  });
  await app.waitUntil(() => app.texts().includes("删除供应商"));
  await app.press("id:provider-detail-delete");
  await app.press("确认删除");
  await app.waitUntil(() => app.texts().includes("已关闭的供应商 1"));
  expect(app.texts()).not.toContain("alpha-ai");
});

test("模型行右键菜单提供测试、复制、图片开关与模型设置，改动先暂存再一次性保存", async () => {
  const calls: string[] = [];
  const clipboard: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "p-menu",
      name: "menu-gateway",
      kind: "custom",
      baseUrl: "https://menu.example.com/v1",
      host: "menu.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-m...aaaa", enabled: true }],
      models: [{
        id: "gpt-5",
        displayName: "GPT-5",
        protocol: null,
        images: true,
        maxOutputTokens: null,
        contextWindow: 1_000_000,
        price: null,
        efforts: null,
        fast: true,
        callIdPolicy: "preserve",
        systemPrompt: null,
        headers: [],
        enabled: true,
      }],
    },
  ];
  const setup: OpenOptions = options(ready, calls, emptyCalls, seed);
  setup.modules = {
    nsh: {
      "Clipboard.writeText": async (text: string) => {
        clipboard.push(text);
        return "requested";
      },
    },
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.waitUntil(() => app.texts().includes("menu-gateway"));
  await app.press("id:provider-row-p-menu");
  await app.waitUntil(() => app.texts().includes("1 / 1 已启用"));
  expect(app.texts()).toContain("1.0M");

  await app.rightClick("id:provider-model-row-gpt-5");
  await app.waitUntil(() => app.texts().includes("关闭图片输入"));
  expect(app.texts()).toContain("测试此模型");
  expect(app.texts()).toContain("复制模型 ID");
  expect(app.texts()).toContain("模型设置…");
  expect(app.texts()).toContain("移除模型");

  await app.press("复制模型 ID");
  expect(clipboard).toEqual(["gpt-5"]);

  await app.rightClick("id:provider-model-row-gpt-5");
  await app.press("关闭图片输入");
  await app.waitUntil(() => app.texts().includes("未保存"));
  expect(app.texts()).not.toContain("图片");
  expect(calls).not.toContain("updateModels:p-menu");

  await app.press("id:provider-detail-save");
  await app.waitUntil(() => calls.includes("updateModels:p-menu"));
  await app.waitUntil(() => !app.texts().includes("未保存"));
  expect(app.texts()).not.toContain("图片");

  await app.rightClick("id:provider-model-row-gpt-5");
  await app.press("测试此模型");
  await app.waitUntil(() => app.texts().includes("120 ms"));
  expect(calls).toContain("testModel:p-menu:gpt-5");

  await app.rightClick("id:provider-model-row-gpt-5");
  await app.press("模型设置…");
  await app.waitUntil(() => app.texts().includes("模型设置"));
  await app.clear("id:model-settings-name");
  await app.type("id:model-settings-name", "GPT-5 Turbo");
  await app.press("保存模型");
  await app.waitUntil(() => app.texts().includes("未保存"));
  expect(app.texts()).toContain("GPT-5 Turbo");
  expect(calls.filter((call) => call === "updateModels:p-menu").length).toBe(1);

  await app.press("id:provider-detail-discard");
  await app.waitUntil(() => !app.texts().includes("未保存"));
  expect(app.texts()).toContain("GPT-5");
  expect(app.texts()).not.toContain("GPT-5 Turbo");

  await app.rightClick("id:provider-model-row-gpt-5");
  await app.press("开启图片输入");
  await app.waitUntil(() => app.texts().includes("未保存"));
  await app.press("id:provider-detail-close");
  await app.waitUntil(() => app.texts().includes("放弃未保存的更改？"));
  await app.press("取消");
  expect(app.texts()).toContain("未保存");
  await app.press("id:provider-detail-close");
  await app.press("放弃");
  await app.waitUntil(() => !app.texts().includes("删除供应商"));
});

test("内置 Local Magpie 默认关闭，可从列表启用并查看只读模型，不在添加弹窗中出现", async () => {
  const calls: string[] = [];
  const clipboard: string[] = [];
  const setup: OpenOptions = options(ready, calls, emptyCalls, [{
    id: "local-magpie",
    name: "Local Magpie",
    kind: "local-magpie",
    baseUrl: "http://127.0.0.1:3425",
    host: "127.0.0.1:3425",
    protocol: "openai-chat",
    enabled: false,
    keys: [],
    models: [{
      id: "acme-openai/gpt-6-astra",
      displayName: "GPT-6 Astra · acme-openai",
      protocol: "openai-responses",
      images: true,
      maxOutputTokens: 128_000,
      contextWindow: 922_000,
      price: null,
      efforts: null,
      fast: true,
      callIdPolicy: "preserve",
      systemPrompt: null,
      headers: [],
      enabled: true,
    }],
    localMagpie: {
      configDir: "/Users/test/.config/magpie",
      cacheDir: "/Users/test/.cache/magpie",
      gatewayUrl: "http://127.0.0.1:3425",
      syncedAtMs: 1_700_000_000_000,
      error: null,
      imageModels: [],
    },
  }]);
  setup.modules = {
    nsh: {
      "Clipboard.writeText": async (text: string) => {
        clipboard.push(text);
        return "requested";
      },
    },
  };
  setup.host!.handlers!["desktop.pickDirectory"] = () => {
    calls.push("pickDirectory");
    return "/tmp/custom-magpie-config";
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.waitUntil(() => app.texts().includes("Local Magpie"));
  expect(app.texts()).toContain("已关闭的供应商 1");
  expect(app.texts()).toContain("127.0.0.1:3425 · 1 个模型 · 只读同步");
  expect(app.texts()).toContain("已同步");

  await app.press("id:providers-add-open");
  await app.waitUntil(() => app.texts().includes("自定义供应商"));
  expect(app.texts()).not.toContain("类型");
  await app.press("id:provider-add-cancel");

  await app.press("id:provider-switch-local-magpie");
  await app.waitUntil(() => !app.texts().includes("已关闭的供应商 1"));
  await app.press("id:provider-row-local-magpie");
  await app.waitUntil(() => app.texts().includes("模型由本地 Magpie 实时同步到内存，不支持修改、开关或删除。"));
  expect(app.texts()).toContain("GPT-6 Astra");
  expect(app.texts()).not.toContain("GPT-6 Astra · acme-openai");
  expect(app.texts()).not.toContain("删除供应商");
  expect(app.texts()).not.toContain("API 密钥");
  expect(app.texts()).not.toContain("拉取模型");
  expect(app.texts()).not.toContain("手动添加");
  expect(app.shows("id:local-magpie-detail-config-dir")).toBe(true);
  expect(app.shows("id:local-magpie-detail-cache-dir")).toBe(true);
  expect(app.shows("id:local-magpie-detail-config-dir-browse")).toBe(true);
  expect(app.shows("id:local-magpie-detail-cache-dir-browse")).toBe(true);
  expect(app.texts()).toContain("配置目录");
  expect(app.texts()).toContain("缓存目录");

  await app.press("id:local-magpie-detail-config-dir-browse");
  await app.waitUntil(() => calls.includes("pickDirectory"));
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => calls.some((call) => call.startsWith("updateLocalMagpie")));

  // 单击目录查看文本进入编辑模式，可输入自定义路径并保存。
  await app.press("id:local-magpie-detail-cache-dir");
  await app.type("id:local-magpie-detail-cache-dir", "/tmp/custom-magpie-cache");
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => app.texts().includes("已保存"));
  expect(app.texts()).toContain("/tmp/custom-magpie-cache");

  // 点击芯片不触发启停修改；右键菜单只保留测试与复制 ID。
  await app.press("id:provider-model-row-acme-openai/gpt-6-astra");
  expect(calls.filter((call) => call.startsWith("setModelEnabled"))).toEqual([]);

  await app.rightClick("id:provider-model-row-acme-openai/gpt-6-astra");
  await app.waitUntil(() => app.texts().includes("测试此模型"));
  expect(app.texts()).toContain("复制模型 ID");
  expect(app.texts()).not.toContain("模型设置…");
  expect(app.texts()).not.toContain("移除模型");
  expect(app.texts()).not.toContain("关闭图片输入");

  await app.press("复制模型 ID");
  expect(clipboard).toEqual(["acme-openai/gpt-6-astra"]);

  await app.press("id:local-magpie-sync-now");
  await app.waitUntil(() => calls.includes("syncLocalMagpie"));

  await app.press("id:provider-detail-close");
  await app.waitUntil(() => app.texts().includes("已同步"));
  await app.press("id:provider-switch-local-magpie");
  await app.waitUntil(() => app.texts().includes("已关闭的供应商 1"));
});

test("Local Magpie 空模型目录不提示拉取或手动添加", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, [{
    id: "local-magpie",
    name: "Local Magpie",
    kind: "local-magpie",
    baseUrl: "http://127.0.0.1:3425",
    host: "127.0.0.1:3425",
    protocol: "openai-chat",
    enabled: true,
    keys: [],
    models: [],
    localMagpie: {
      configDir: "/Users/test/.config/magpie",
      cacheDir: "/Users/test/.cache/magpie",
      gatewayUrl: "http://127.0.0.1:3425",
      syncedAtMs: 1_700_000_000_000,
      error: null,
      imageModels: [],
    },
  }]));
  await app.press("id:provider-row-local-magpie");
  await app.waitUntil(() => app.texts().includes("模型由本地 Magpie 实时同步到内存，不支持修改、开关或删除。"));
  expect(app.texts()).toContain("还没有同步到模型。请先在本机 Magpie 中启用模型。");
  expect(app.texts()).not.toContain("还没有配置模型。可以从 /models 拉取，或手动添加模型 ID。");
  expect(app.texts()).not.toContain("拉取模型");
  expect(app.texts()).not.toContain("手动添加");
});

test("系统设置页可配置联网搜索与网页抓取后端（含 BYOK 模型原生搜索）", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls));
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("联网工具"));
  expect(app.texts()).toContain("本地执行 · DuckDuckGo · 最多 10 条结果");
  expect(app.texts()).toContain("本地执行 · 内置抓取（HTML → Markdown）");

  await app.press("id:settings-web-search-configure");
  await app.waitUntil(() => app.texts().includes("配置联网工具"));

  const searchTabNode = app.accessibility("id:web-tools-tab-search");
  const fetchTabNode = app.accessibility("id:web-tools-tab-fetch");
  expect(searchTabNode?.role).toBe("tab");
  expect(searchTabNode?.selected).toBe(true);
  expect(fetchTabNode?.role).toBe("tab");
  expect(fetchTabNode?.selected).toBe(false);

  const searchTabLayout = app.layout("id:web-tools-tab-search");
  const fetchTabLayout = app.layout("id:web-tools-tab-fetch");
  expect(searchTabLayout).not.toBeNull();
  expect(fetchTabLayout).not.toBeNull();
  if (searchTabLayout && fetchTabLayout) {
    expect(Math.abs(searchTabLayout.width - fetchTabLayout.width)).toBeLessThanOrEqual(2);
    expect(searchTabLayout.width).toBeGreaterThan(200);
  }

  await app.press("id:web-search-provider-byok-model");
  await app.press("id:web-search-provider-andi");
  expect(app.shows("id:web-search-key-andi")).toBe(true);
  expect(app.shows("id:web-search-base-url-andi")).toBe(true);

  await app.press("id:web-search-provider-grok");
  expect(app.shows("id:web-search-key-grok")).toBe(true);
  expect(app.shows("id:web-search-base-url-grok")).toBe(true);
  expect(app.shows("id:web-search-grok-model")).toBe(true);
  expect(app.shows("id:web-search-grok-x-search")).toBe(true);

  await app.press("id:web-search-grok-protocol-chat-completions");
  expect(app.shows("id:web-search-grok-x-search")).toBe(false);
  await app.press("id:web-search-grok-protocol-responses");
  expect(app.shows("id:web-search-grok-x-search")).toBe(true);

  await app.press("id:web-search-parallel");
  await app.press("id:web-tools-tab-fetch");
  await app.waitUntil(() => app.texts().includes("Jina Reader"));

  expect(app.accessibility("id:web-tools-tab-search")?.selected).toBe(false);
  expect(app.accessibility("id:web-tools-tab-fetch")?.selected).toBe(true);
  expect(app.count("role:alertdialog >> role:switch")).toBe(0);
  expect(app.count("role:alertdialog >> role:radiogroup >> role:radio")).toBe(4);
  expect(app.accessibility("id:web-fetch-provider-builtin")?.role).toBe("radio");
  expect(app.accessibility("id:web-fetch-provider-builtin")?.checked).toBe("true");
  expect(app.accessibility("id:web-fetch-provider-andi")?.role).toBe("radio");
  expect(app.accessibility("id:web-fetch-provider-jina")?.role).toBe("radio");
  expect(app.accessibility("id:web-fetch-provider-firecrawl")?.role).toBe("radio");

  await app.press("id:web-fetch-provider-andi");
  expect(app.accessibility("id:web-fetch-provider-andi")?.checked).toBe("true");
  expect(app.shows("id:web-fetch-key-andi")).toBe(true);
  expect(app.shows("id:web-fetch-base-url-andi")).toBe(true);

  await app.press("id:web-fetch-provider-jina");
  expect(app.accessibility("id:web-fetch-provider-jina")?.checked).toBe("true");
  expect(app.accessibility("id:web-fetch-provider-builtin")?.checked).toBe("false");
  expect(app.shows("id:web-fetch-key-andi")).toBe(false);
  expect(app.shows("id:web-fetch-key-jina")).toBe(true);

  await app.press("id:web-fetch-provider-jina");
  expect(app.accessibility("id:web-fetch-provider-jina")?.checked).toBe("true");

  await app.press("id:web-fetch-provider-firecrawl");
  expect(app.accessibility("id:web-fetch-provider-firecrawl")?.checked).toBe("true");
  expect(app.accessibility("id:web-fetch-provider-jina")?.checked).toBe("false");
  expect(app.shows("id:web-fetch-key-jina")).toBe(false);
  expect(app.shows("id:web-fetch-key-firecrawl")).toBe(true);

  await app.press("role:radio[Jina Reader]");
  expect(app.accessibility("id:web-fetch-provider-jina")?.checked).toBe("true");
  expect(app.accessibility("id:web-fetch-provider-firecrawl")?.checked).toBe("false");

  await app.press("id:web-tools-save");

  await app.waitUntil(() => app.texts().includes("联网工具配置已保存。"));
  expect(calls).toContain("web-tools:local:local:jina");
  expect(app.texts()).toContain("本地执行 · BYOK 模型原生搜索 + DuckDuckGo + Andi Search + Grok (并行) · 最多 10 条结果");
  expect(app.texts()).toContain("本地执行 · Jina Reader");
});

test("System One 决策模型仅出现在 Auto-Review 选择器，不进入联网搜索模型列表", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "openrouter",
      name: "OpenRouter",
      kind: "custom",
      baseUrl: "https://openrouter.ai/api/v1",
      host: "openrouter.ai",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-or-1...abcd", enabled: true }],
      models: [
        {
          id: "openai/gpt-5",
          displayName: "GPT-5",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "perplexity/pplx-decider-flash-v1.3:free",
          displayName: "Decider Flash v1.3",
          protocol: "system-one",
          images: false,
          maxOutputTokens: null,
          contextWindow: 262144,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];

  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("Auto-Review"));

  await app.press("id:settings-web-search-configure");
  await app.waitUntil(() => app.texts().includes("配置联网工具"));
  await app.press("id:web-search-provider-byok-model");
  await app.press("id:web-search-byok-model");
  expect(app.texts()).toContain("GPT-5 · OpenRouter");
  expect(app.texts()).not.toContain("Decider Flash v1.3 · OpenRouter");
  await app.press("取消");

  await app.press("id:settings-auto-review-model");
  expect(app.texts()).toContain("Decider Flash v1.3 · OpenRouter");
  await app.press("Decider Flash v1.3 · OpenRouter");
  expect(calls).toEqual([
    "auto-review:custom:openrouter/perplexity/pplx-decider-flash-v1.3:free",
  ]);
});

test("系统设置页支持为 Auto-Review、Commit Message 与 BYOK 联网搜索设置思考强度", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "acme",
      name: "acme",
      kind: "custom",
      baseUrl: "https://acme.test/v1",
      host: "acme.test",
      protocol: "openai-responses",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-1...abcd", enabled: true }],
      models: [
        {
          id: "gpt-5",
          displayName: "GPT-5",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: ["low", "high"],
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "decider",
          displayName: "Decider",
          protocol: "system-one",
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];
  const setup = options(ready, calls, undefined, seed);
  let lastByokEffort: string | null | undefined;
  const origWebToolsUpdate = setup.host.handlers["webTools.update"];
  setup.host.handlers["webTools.update"] = (args: { patch: WebToolsPatch }) => {
    lastByokEffort = args.patch.searchProviders.find((p) => p.kind === "byok-model")?.reasoningEffort;
    return origWebToolsUpdate(args);
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("Auto-Review"));

  // Auto-Review: 选择对话模型后显示思考强度下拉，按模型 efforts 过滤
  await app.press("id:settings-auto-review-model");
  await app.press("GPT-5 · acme");
  await app.press("id:settings-auto-review-effort");
  expect(app.texts()).toContain("思考：低");
  expect(app.texts()).toContain("思考：高");
  expect(app.texts()).not.toContain("思考：中");
  await app.press("思考：低");
  expect(calls).toEqual(["auto-review:custom:acme/gpt-5", "auto-review-effort:low"]);

  // 切换到 system-one 决策模型后清空思考强度
  await app.press("id:settings-auto-review-model");
  await app.press("Decider · acme");
  expect(calls).toEqual([
    "auto-review:custom:acme/gpt-5",
    "auto-review-effort:low",
    "auto-review:custom:acme/decider",
    "auto-review-effort:default",
  ]);

  // Commit Message: 选择模型并设置思考强度
  await app.press("id:settings-commit-message-model");
  await app.press("GPT-5 · acme");
  await app.press("id:settings-commit-message-effort");
  await app.press("思考：高");
  expect(calls).toContain("commit-message-effort:high");

  // 联网搜索 BYOK 模型：设置思考强度并保存
  await app.press("id:settings-web-search-configure");
  await app.waitUntil(() => app.texts().includes("配置联网工具"));
  await app.press("id:web-search-provider-byok-model");
  await app.press("id:web-search-byok-effort");
  await app.press("思考：低");
  await app.press("保存");
  expect(lastByokEffort).toBe("low");
});

test("Auto-Review 下拉列表优先排列分类器模型与 Flash 模型", async () => {
  const seed: CustomProviderView[] = [
    {
      id: "openrouter",
      name: "OpenRouter",
      kind: "custom",
      baseUrl: "https://openrouter.ai/api/v1",
      host: "openrouter.ai",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-or-1...abcd", enabled: true }],
      models: [
        {
          id: "openai/gpt-5",
          displayName: "GPT-5",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "google/gemini-2.5-flash",
          displayName: "Gemini 2.5 Flash",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
        {
          id: "typesafe/jev-1.14",
          displayName: "Jev 1.14",
          protocol: "system-one",
          images: false,
          maxOutputTokens: null,
          contextWindow: 262144,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];

  const app = await open("./test-fixtures/App.tsx", options(ready, [], emptyCalls, seed));
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("Auto-Review"));

  await app.press("id:settings-auto-review-model");
  const texts = app.texts();
  const offIndex = texts.indexOf("关闭（转发官方）");
  const jevIndex = texts.indexOf("Jev 1.14 · OpenRouter");
  const flashIndex = texts.indexOf("Gemini 2.5 Flash · OpenRouter");
  const gptIndex = texts.indexOf("GPT-5 · OpenRouter");
  expect(offIndex).toBeGreaterThanOrEqual(0);
  expect(jevIndex).toBeGreaterThan(offIndex);
  expect(flashIndex).toBeGreaterThan(jevIndex);
  expect(gptIndex).toBeGreaterThan(flashIndex);
});

test("系统设置页可配置图片生成（切换模式、协议与凭证来源）", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "openai-main",
      name: "OpenAI Main",
      kind: "custom",
      baseUrl: "https://api.openai.com/v1",
      host: "api.openai.com",
      protocol: "openai-responses",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-main...1234", enabled: true }],
      models: [],
    },
  ];

  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("图片生成"));
  expect(app.texts()).toContain("当前转发到 Cursor 官方服务。");

  await app.press("id:settings-image-gen-mode");
  await app.press("本地执行");
  await app.waitUntil(() => app.texts().some((line) => line.includes("本地执行 · OpenAI Images · gpt-image-1")));
  expect(calls).toContain("image-gen:local:openai-images:provider");

  await app.press("id:settings-image-gen-configure");
  await app.waitUntil(() => app.texts().includes("配置图片生成"));

  expect(app.accessibility("id:image-gen-protocol-openai-images")?.checked).toBe("true");
  expect(app.shows("id:image-gen-provider")).toBe(true);
  expect(app.shows("id:image-gen-api-key")).toBe(false);

  await app.press("id:image-gen-protocol-gemini");
  expect(app.accessibility("id:image-gen-protocol-gemini")?.checked).toBe("true");

  await app.press("id:image-gen-provider");
  await app.press("OpenAI Main");

  await app.type("id:image-gen-model", "gemini-3-pro-image-preview");

  await app.press("id:image-gen-save");
  await app.waitUntil(() => app.texts().includes("图片生成配置已保存。"));
  expect(app.texts()).toContain(
    "本地执行 · Gemini 原生（IMAGE 模态） · gemini-3-pro-image-preview · OpenAI Main",
  );

  await app.press("id:settings-image-gen-configure");
  await app.waitUntil(() => app.texts().includes("配置图片生成"));
  await app.press("id:image-gen-source-custom");
  expect(app.shows("id:image-gen-api-key")).toBe(true);
  expect(app.shows("id:image-gen-base-url")).toBe(true);
  await app.type("id:image-gen-api-key", "AIzaTestKey123456");
  await app.press("id:image-gen-save");
  await app.waitUntil(() => app.texts().includes("图片生成配置已保存。"));

  await app.press("id:settings-image-gen-configure");
  await app.waitUntil(() => app.texts().includes("配置图片生成"));
  expect(app.shows("id:image-gen-clear-key")).toBe(true);
  await app.press("id:image-gen-clear-key");
  await app.press("id:image-gen-save");
  await app.waitUntil(() =>
    app.texts().includes("使用默认官方端点需要填写 API Key，或填写自建代理 Base URL。"),
  );
});

test("系统设置页支持快捷选择 Local Magpie 图像模型并在弹窗中一键填充", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "local-magpie",
      name: "Local Magpie",
      kind: "local-magpie",
      baseUrl: "http://127.0.0.1:3425",
      host: "127.0.0.1:3425",
      protocol: "openai-chat",
      enabled: true,
      keys: [],
      models: [{
        id: "grok/grok-4.7",
        displayName: "Grok 4.7 · Grok",
        protocol: "openai-responses",
        images: true,
        maxOutputTokens: null,
        contextWindow: null,
        price: null,
        efforts: null,
        fast: false,
        callIdPolicy: "preserve",
        systemPrompt: null,
        headers: [],
        enabled: true,
      }],
      localMagpie: {
        configDir: "/Users/test/.config/magpie",
        cacheDir: "/Users/test/.cache/magpie",
        gatewayUrl: "http://127.0.0.1:3425",
        syncedAtMs: 1_700_000_000_000,
        error: null,
        imageModels: [
          { id: "grok/grok-imagine-image", displayName: "Grok Imagine · Grok" },
          { id: "grok/grok-imagine-image-pro", displayName: "Grok Imagine Quality · Grok" },
        ],
      },
    },
  ];

  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-image-gen-magpie-model"));

  // Quick-selecting a Magpie image model immediately enables local OpenAI Images via Local Magpie.
  await app.press("id:settings-image-gen-magpie-model");
  await app.press("Grok Imagine · Grok");
  await app.waitUntil(() =>
    app.texts().includes("本地执行 · OpenAI Images · Grok Imagine · Grok · Local Magpie"),
  );
  expect(calls).toContain("image-gen:local:openai-images:provider");

  // Also works from the Configure dialog via quick-pick chips (auto-switches protocol to OpenAI Images).
  await app.press("id:settings-image-gen-configure");
  await app.waitUntil(() => app.shows("id:image-gen-magpie-model-grok/grok-imagine-image-pro"));
  await app.press("id:image-gen-protocol-gemini");
  expect(app.accessibility("id:image-gen-protocol-gemini")?.checked).toBe("true");
  await app.press("id:image-gen-magpie-model-grok/grok-imagine-image-pro");
  expect(app.accessibility("id:image-gen-protocol-openai-images")?.checked).toBe("true");
  await app.press("id:image-gen-save");
  await app.waitUntil(() =>
    app.texts().includes("本地执行 · OpenAI Images · Grok Imagine Quality · Grok · Local Magpie"),
  );
});

test("Local Magpie 未启用或无图像模型时不显示快捷生图选择器", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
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
        imageModels: [{ id: "grok/grok-imagine-image", displayName: "Grok Imagine · Grok" }],
      },
    },
  ];

  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("图片生成"));
  expect(app.shows("id:settings-image-gen-magpie-model")).toBe(false);
});

test("系统设置顶部分类标签可按分类筛选并在切回全部时恢复", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.press("系统设置");
  await app.waitUntil(() => app.texts().includes("Auto-Review"));
  expect(app.accessibility("id:settings-tab-all")?.selected).toBe(true);
  expect(app.texts()).toContain("界面");
  expect(app.texts()).toContain("联网工具");

  await app.press("id:settings-tab-tools");
  expect(app.accessibility("id:settings-tab-tools")?.selected).toBe(true);
  expect(app.texts()).toContain("联网工具");
  expect(app.texts()).toContain("图片生成");
  expect(app.texts()).not.toContain("Auto-Review");
  expect(app.texts()).not.toContain("界面");

  await app.press("id:settings-tab-models");
  expect(app.accessibility("id:settings-tab-models")?.selected).toBe(true);
  expect(app.texts()).toContain("Auto-Review");
  expect(app.texts()).toContain("Commit Message");
  expect(app.texts()).not.toContain("联网工具");

  await app.press("id:settings-tab-all");
  expect(app.accessibility("id:settings-tab-all")?.selected).toBe(true);
  expect(app.texts()).toContain("界面");
  expect(app.texts()).toContain("Auto-Review");
  expect(app.texts()).toContain("联网工具");
});

function minimalTtf(family: string): Uint8Array {
  const utf16: number[] = [];
  for (let i = 0; i < family.length; i += 1) {
    const code = family.charCodeAt(i);
    utf16.push((code >> 8) & 0xff, code & 0xff);
  }
  const headLen = 54;
  const nameLen = 6 + 12 + utf16.length;
  const headOffset = 12 + 32;
  const nameOffset = (headOffset + headLen + 3) & ~3;
  const buf = new Uint8Array(nameOffset + nameLen);
  const view = new DataView(buf.buffer);
  view.setUint32(0, 0x00010000);
  view.setUint16(4, 2);
  view.setUint16(6, 32);
  view.setUint16(8, 1);
  view.setUint16(10, 0);

  buf.set([0x68, 0x65, 0x61, 0x64], 12);
  view.setUint32(20, headOffset);
  view.setUint32(24, headLen);

  buf.set([0x6e, 0x61, 0x6d, 0x65], 28);
  view.setUint32(36, nameOffset);
  view.setUint32(40, nameLen);

  view.setUint32(headOffset, 0x00010000);
  view.setUint32(headOffset + 12, 0x5f0f3cf5);
  view.setUint16(headOffset + 18, 1000);

  view.setUint16(nameOffset, 0);
  view.setUint16(nameOffset + 2, 1);
  view.setUint16(nameOffset + 4, 18);
  view.setUint16(nameOffset + 6, 3);
  view.setUint16(nameOffset + 8, 1);
  view.setUint16(nameOffset + 10, 0x0409);
  view.setUint16(nameOffset + 12, 1);
  view.setUint16(nameOffset + 14, utf16.length);
  view.setUint16(nameOffset + 16, 0);
  buf.set(utf16, nameOffset + 18);
  return buf;
}

test("Windows 平台在界面分组展示字体选项并支持按需缓存、切换与清理", async () => {
  const calls: string[] = [];
  const winSetup = options({ ...ready, platform: "windows" }, calls);
  const macSetup = options(ready, []);

  const macApp = await open("./test-fixtures/App.tsx", macSetup);
  await macApp.press("系统设置");
  await macApp.waitUntil(() => macApp.texts().includes("界面语言"));
  expect(macApp.texts()).not.toContain("界面字体");

  const winApp = await open("./test-fixtures/App.tsx", winSetup);
  await winApp.press("系统设置");
  await winApp.waitUntil(() => winApp.texts().includes("界面字体"));
  expect(winApp.shows("id:settings-font-clear-cache")).toBe(false);

  await winApp.press("id:settings-font-enhanced");
  await winApp.waitUntil(() => winApp.shows("id:settings-font-clear-cache"));
  expect(calls).toContain("font:install");
  expect(winApp.texts().some((text) => text.includes("已缓存 Noto Sans SC"))).toBe(true);

  await winApp.press("id:settings-font-system");
  await winApp.waitUntil(() => calls.includes("font:system"));
  expect(winApp.shows("id:settings-font-clear-cache")).toBe(true);

  await winApp.press("id:settings-font-clear-cache");
  await winApp.waitUntil(() => !winApp.shows("id:settings-font-clear-cache"));
  expect(calls).toContain("font:clear");
});

test("Windows 增强字体下载失败时显示内联提示并保留系统字体", async () => {
  const calls: string[] = [];
  const winSetup = options({ ...ready, platform: "windows" }, calls);
  winSetup.host.handlers["desktop.installEnhancedFont"] = () => {
    throw new Error("镜像连接超时");
  };
  const winApp = await open("./test-fixtures/App.tsx", winSetup);
  await winApp.press("系统设置");
  await winApp.waitUntil(() => winApp.texts().includes("界面字体"));

  await winApp.press("id:settings-font-enhanced");
  await winApp.waitUntil(() => winApp.texts().some((text) => text.includes("镜像连接超时")));
  expect(winApp.shows("id:settings-font-clear-cache")).toBe(false);
});

test("系统设置中可配置 Grok CLI 辅助调用开关与模型", async () => {
  const calls: string[] = [];
  const seed: CustomProviderView[] = [
    {
      id: "acme",
      name: "acme",
      kind: "custom",
      baseUrl: "https://acme.test/v1",
      host: "acme.test",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k1", label: "主密钥", maskedSecret: "sk-1...abcd", enabled: true }],
      models: [
        {
          id: "gpt-4o-mini",
          displayName: "GPT-4o Mini",
          protocol: null,
          images: false,
          maxOutputTokens: null,
          contextWindow: null,
          price: null,
          efforts: null,
          fast: false,
          callIdPolicy: "preserve",
          systemPrompt: null,
          headers: [],
          enabled: true,
        },
      ],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, emptyCalls, seed));
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-cli"));
  await app.press("id:settings-tab-cli");
  expect(app.accessibility("id:settings-tab-cli")?.selected).toBe(true);
  await app.waitUntil(() => app.shows("id:settings-grok-prompt-suggestions"));
  expect(app.texts()).not.toContain("模型选择器");
  expect(app.texts()).not.toContain("代理端口");

  await app.press("id:settings-grok-prompt-suggestions");
  await app.waitUntil(() => calls.includes("grok-cli-settings:0:1:1:1::::"));

  await app.press("id:settings-grok-turn-summary");
  await app.waitUntil(() => calls.includes("grok-cli-settings:0:0:1:1::::"));

  expect(app.shows("id:settings-grok-session-summary-effort")).toBe(false);
  await app.press("id:settings-grok-session-summary-model");
  await app.waitUntil(() => app.texts().includes("GPT-4o Mini · acme"));
  await app.press("GPT-4o Mini · acme");
  await app.waitUntil(() =>
    calls.includes("grok-cli-settings:0:0:1:1:::custom:acme/gpt-4o-mini:"),
  );

  await app.waitUntil(() => app.shows("id:settings-grok-session-summary-effort"));
  await app.press("id:settings-grok-session-summary-effort");
  await app.waitUntil(() => app.texts().includes("思考：低"));
  await app.press("思考：低");
  await app.waitUntil(() =>
    calls.includes("grok-cli-settings:0:0:1:1:::custom:acme/gpt-4o-mini:low"),
  );

  await app.press("id:settings-grok-session-summary-model");
  await app.waitUntil(() => app.texts().includes("跟随当前会话模型"));
  await app.press("跟随当前会话模型");
  await app.waitUntil(() => calls.includes("grok-cli-settings:0:0:1:1::::"));
  await app.waitUntil(() => !app.shows("id:settings-grok-session-summary-effort"));
});

test("配置备份导出支持含密钥与密码加密校验", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-export"));

  await app.press("id:settings-backup-export");
  await app.waitUntil(() => app.shows("id:backup-export-confirm"));

  // 开启加密后，空密码与两次密码不一致都会阻止提交
  await app.press("id:backup-export-encrypt");
  await app.waitUntil(() => app.shows("id:backup-export-password"));
  await app.type("id:backup-export-password", "secret-123");
  await app.type("id:backup-export-password-confirm", "secret-456");
  await app.waitUntil(() => app.texts().includes("两次输入的密码不一致。"));

  // 修正确认密码并关闭包含密钥开关后导出
  await app.press("id:backup-export-include-secrets");
  await app.clear("id:backup-export-password-confirm");
  await app.type("id:backup-export-password-confirm", "secret-123");
  await app.press("id:backup-export-confirm");

  await app.waitUntil(() =>
    calls.some((entry) =>
      entry.startsWith("backup-export:/tmp/exported-backup.json:secrets=0:enc=1:"),
    ),
  );
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("已加密导出至 exported-backup.json")),
  );
});

test("配置备份导入支持仅导入合并供应商与模型且不改动其他系统设置", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => app.shows("id:backup-import-confirm"));
  expect(app.texts()).toContain("2 个自定义供应商 · 4 个模型 · 3 个密钥");

  await app.press("id:backup-import-scope-providers-only");
  await app.waitUntil(() =>
    app.texts().includes("仅恢复供应商与模型，其余配置项将被跳过。"),
  );

  await app.press("id:backup-import-confirm");
  await app.waitUntil(() =>
    calls.includes("backup-import:/tmp/incoming-backup.json:providers-only:merge:pw=0"),
  );
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("已仅恢复供应商与模型")),
  );

  expect(calls.some((entry) => entry.startsWith("port:"))).toBe(false);
  expect(calls.some((entry) => entry.startsWith("grok-cli-settings:"))).toBe(false);
  expect(calls.some((entry) => entry.startsWith("dock-"))).toBe(false);
  expect(calls.some((entry) => entry.startsWith("silent-"))).toBe(false);
});

test("配置备份全量覆盖导入同步应用端口、Grok CLI、桌面与界面偏好", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => app.shows("id:backup-import-mode-replace"));
  await app.press("id:backup-import-mode-replace");
  await app.press("id:backup-import-confirm");

  await app.waitUntil(() =>
    calls.includes("backup-import:/tmp/incoming-backup.json:all:replace:pw=0"),
  );
  await app.waitUntil(() => calls.includes("port:41234"));
  await app.waitUntil(() => calls.includes("dock-off"));
  await app.waitUntil(() => calls.includes("silent-on"));
  await app.waitUntil(() => calls.includes("appearance:dark"));
  await app.waitUntil(() => app.texts().includes("System settings"));
  expect(calls).toContain("grok-cli-settings:0:1:1:1::::");
});

test("加密备份导入在密码错误时保留弹窗提示，输入正确密码后解锁预览并完成导入", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  setup.host.handlers["backup.inspectBackup"] = ({
    path,
    password,
  }: {
    path: string;
    password: string | null;
  }): BackupInspectResult => {
    calls.push(`backup-inspect:${path}:${password ?? ""}`);
    if (!password) {
      return {
        status: "needs-password",
        fileName: "secret-backup.json",
        contentDigest: "digest-secret-1",
        formatVersion: 1,
        exportedAt: "2026-12-16T10:00:00Z",
        appVersion: "0.1.6",
        encrypted: true,
        includesSecrets: true,
        preview: null,
      };
    }
    if (password !== "open-sesame") {
      return {
        status: "wrong-password",
        fileName: "secret-backup.json",
        contentDigest: "digest-secret-1",
        formatVersion: 1,
        exportedAt: "2026-12-16T10:00:00Z",
        appVersion: "0.1.6",
        encrypted: true,
        includesSecrets: true,
        preview: null,
      };
    }
    return {
      status: "ready",
      fileName: "secret-backup.json",
      contentDigest: "digest-secret-1",
      formatVersion: 1,
      exportedAt: "2026-12-16T10:00:00Z",
      appVersion: "0.1.6",
      encrypted: true,
      includesSecrets: true,
      preview: {
        customProviderCount: 1,
        modelCount: 2,
        keyCount: 1,
        sections: ["providers", "catalog"],
      },
    };
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => app.shows("id:backup-import-password"));

  await app.type("id:backup-import-password", "wrong");
  await app.press("id:backup-import-decrypt");
  await app.waitUntil(() =>
    app.texts().includes("密码错误或备份文件已损坏，请重新输入。"),
  );
  expect(app.shows("id:backup-import-password")).toBe(true);

  await app.clear("id:backup-import-password");
  await app.type("id:backup-import-password", "open-sesame");
  await app.press("id:backup-import-decrypt");
  await app.waitUntil(() => app.shows("id:backup-import-confirm"));

  await app.press("id:backup-import-confirm");
  await app.waitUntil(() =>
    calls.includes("backup-import:/tmp/incoming-backup.json:all:merge:pw=1"),
  );
});

test("取消系统文件选择对话框时配置备份导入静默返回且不报错", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  setup.host.handlers["backup.pickImportPath"] = () => {
    calls.push("backup-pick-import:cancel");
    return null;
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => calls.includes("backup-pick-import:cancel"));
  expect(app.shows("id:backup-import-confirm")).toBe(false);
  expect(app.shows("id:backup-import-password")).toBe(false);
});

test("加密导出执行期间忽略取消并保持提交时的加密密码不退化为明文", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  let resolvePick!: (path: string | null) => void;
  setup.host.handlers["backup.pickExportPath"] = () =>
    new Promise<string | null>((resolve) => {
      calls.push("backup-pick-export:pending");
      resolvePick = resolve;
    });

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-export"));

  await app.press("id:settings-backup-export");
  await app.waitUntil(() => app.shows("id:backup-export-encrypt"));
  await app.press("id:backup-export-encrypt");
  await app.waitUntil(() => app.shows("id:backup-export-password"));
  await app.type("id:backup-export-password", "keep-encrypted-pw");
  await app.type("id:backup-export-password-confirm", "keep-encrypted-pw");

  const submitPromise = app.press("id:backup-export-confirm");
  await app.waitUntil(() => calls.includes("backup-pick-export:pending"));

  // Try dismissing with Escape while export is in-flight: dialog must stay open and password intact.
  await app.keyboard.press("Escape");
  expect(app.shows("id:backup-export-confirm")).toBe(true);

  resolvePick("/tmp/in-flight-encrypted.json");
  await submitPromise;
  await app.waitUntil(() =>
    calls.some((entry) => entry.startsWith("backup-export:/tmp/in-flight-encrypted.json:")),
  );
  expect(
    calls.some((entry) =>
      entry.startsWith("backup-export:/tmp/in-flight-encrypted.json:secrets=1:enc=1:"),
    ),
  ).toBe(true);
});

test("配置备份导入会将预览阶段的文件摘要透传至确认导入请求", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => app.shows("id:backup-import-confirm"));
  await app.press("id:backup-import-confirm");

  await app.waitUntil(() => calls.includes("backup-import-digest:digest-mock-1"));
});

test("Windows 导入增强字体偏好时会触发字体安装，失败时纳入部分警告", async () => {
  const calls: string[] = [];
  const winSetup = options({ ...ready, platform: "windows" }, calls);
  winSetup.host.handlers["backup.importBackup"] = ({
    request,
  }: {
    request: BackupImportRequest;
  }): BackupImportResult => {
    calls.push(`backup-import-win:${request.expectedDigest}`);
    return {
      scope: request.scope,
      mode: request.mode,
      includesSecrets: true,
      providersIncluded: true,
      customProviderCount: 1,
      addedProviders: 1,
      updatedProviders: 0,
      preservedProviders: 0,
      modelCount: 1,
      importedClientState: {
        desktop: {
          showDockIcon: true,
          silentStart: false,
          interfaceFont: "enhanced",
        },
      },
    };
  };
  winSetup.host.handlers["desktop.installEnhancedFont"] = () => {
    calls.push("font:install-fail");
    throw new Error("字体镜像不可达");
  };

  const winApp = await open("./test-fixtures/App.tsx", winSetup);
  await winApp.press("系统设置");
  await winApp.waitUntil(() => winApp.shows("id:settings-tab-network"));
  await winApp.press("id:settings-tab-network");
  await winApp.waitUntil(() => winApp.shows("id:settings-backup-import"));

  await winApp.press("id:settings-backup-import");
  await winApp.waitUntil(() => winApp.shows("id:backup-import-confirm"));
  await winApp.press("id:backup-import-confirm");

  await winApp.waitUntil(() => calls.includes("font:install-fail"));
  await winApp.waitUntil(() =>
    winApp.texts().some((text) => text.includes("字体镜像不可达")),
  );
  expect(calls).not.toContain("font:enhanced");
});

test("配置备份导入时界面偏好持久化失败会纳入部分警告而不报告静默成功", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  (setup.modules.nsh as Record<string, unknown>)["Storage.setItem"] = async () => {
    calls.push("storage-set-fail");
    throw new Error("偏好存储不可写");
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => app.shows("id:backup-import-confirm"));
  await app.press("id:backup-import-confirm");

  await app.waitUntil(() => calls.includes("storage-set-fail"));
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("偏好存储不可写")),
  );
});

test("导出备份时读取桌面偏好失败会中止导出并在弹窗报错，不写入占位默认值", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  let desktopCalls = 0;
  const originalSnapshot = setup.host.handlers["desktop.snapshot"];
  setup.host.handlers["desktop.snapshot"] = () => {
    desktopCalls += 1;
    if (desktopCalls >= 2) {
      calls.push("desktop-snapshot-fail");
      throw new Error("无法读取桌面偏好");
    }
    return originalSnapshot();
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-export"));

  await app.press("id:settings-backup-export");
  await app.waitUntil(() => app.shows("id:backup-export-confirm"));
  await app.press("id:backup-export-confirm");

  await app.waitUntil(() => calls.includes("desktop-snapshot-fail"));
  await app.waitUntil(() => app.texts().includes("无法读取桌面偏好"));
  expect(calls.some((entry) => entry.startsWith("backup-export:"))).toBe(false);
});

test("不含供应商模块的部分备份导入后显示系统设置恢复文案而非零供应商统计", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls);
  setup.host.handlers["backup.inspectBackup"] = ({ path }: { path: string }): BackupInspectResult => ({
    status: "ready",
    fileName: path.split("/").pop() ?? path,
    contentDigest: "digest-settings-only",
    formatVersion: 1,
    exportedAt: "2026-12-16T10:00:00Z",
    appVersion: "0.1.6",
    encrypted: false,
    includesSecrets: false,
    preview: {
      customProviderCount: 0,
      modelCount: 0,
      keyCount: 0,
      sections: ["catalog"],
    },
  });
  setup.host.handlers["backup.importBackup"] = ({
    request,
  }: {
    request: BackupImportRequest;
  }): BackupImportResult => ({
    scope: request.scope,
    mode: request.mode,
    includesSecrets: false,
    providersIncluded: false,
    customProviderCount: 0,
    addedProviders: 0,
    updatedProviders: 0,
    preservedProviders: 0,
    modelCount: 0,
    importedClientState: {},
  });

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.waitUntil(() => app.shows("id:settings-tab-network"));
  await app.press("id:settings-tab-network");
  await app.waitUntil(() => app.shows("id:settings-backup-import"));

  await app.press("id:settings-backup-import");
  await app.waitUntil(() => app.shows("id:backup-import-confirm"));
  await app.press("id:backup-import-confirm");

  await app.waitUntil(() =>
    app.texts().includes("已恢复备份中包含的系统设置，未修改本地供应商与模型。"),
  );
});
