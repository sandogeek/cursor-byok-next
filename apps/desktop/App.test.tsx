import { expect, open, test, type OpenOptions } from "nsh/test";
import { Harness } from "cursor-byok-next/native";
import type {
  CallDetail,
  CallRecord,
  CallsSnapshot,
  CustomProviderView,
  DetectionView,
  FetchedModelView,
  HarnessState,
  PluginPackagePreview,
  PluginSnapshot,
  ProtocolKind,
  ProviderModelView,
  ProvidersSnapshot,
} from "cursor-byok-next/native";
import { applyPatch, sanitizeEvents, sanitizeProps, type ViewNode } from "./src/ui/pluginViewProtocol";
import { childSlotKey } from "./src/ui/PluginViewTree";

const missing: HarnessState = {
  platform: "macos",
  ca: "missing",
  integration: "disabled",
  settingsApplied: false,
  preferredProxyPort: null,
  dataDir: "/Users/test/.cursor-byok-next",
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

const shellText = (text: string) => ({ "en-US": text, "zh-CN": text });

const magpieReady: PluginSnapshot = {
  runtimeReady: true,
  plugins: [{
    id: "dev.cursorbyoknext.plugins.magpie",
    name: "Magpie",
    version: "0.1.0",
    author: "@leookun",
    icon: "",
    runtimeReady: true,
    providers: [{
      id: "magpie",
      pluginId: "dev.cursorbyoknext.plugins.magpie",
      displayName: "Magpie",
      description: "从 Magpie 网关实时读取目录。",
      providerType: "magpie",
      resourceType: "gateway",
      catalog: "live",
      configured: true,
      models: [{
        id: "plugin:dev.cursorbyoknext.plugins.magpie/magpie/resource-1/openai/gpt-5",
        pluginId: "dev.cursorbyoknext.plugins.magpie",
        pluginName: "Magpie",
        providerId: "magpie",
        modelId: "resource-1/openai/gpt-5",
        displayName: "GPT-5",
      }],
    }],
    resources: [{
      resourceType: "gateway",
      displayName: shellText("网关"),
      add: [{
        id: "connect",
        displayName: shellText("连接 Magpie"),
        fields: [
          { id: "base-url", label: "网关地址", fieldType: "url", required: true, placeholder: "http://127.0.0.1:3425" },
          { id: "api-key", label: "API 密钥", fieldType: "secret", required: true, placeholder: "magpie-cursor-byok-next" },
        ],
      }],
      resources: [{
        id: "resource-1",
        status: "ready",
        displayName: "http://127.0.0.1:3425",
        description: "",
      }],
    }],
    actions: [{
      id: "open-gateways",
      placement: "action",
      displayName: { "en-US": "Manage gateways…", "zh-CN": "管理网关…" },
      visible: true,
      enabled: true,
      targetType: "view",
      targetId: "gateways",
    }],
    views: [{ id: "gateways", displayName: { "en-US": "Gateways", "zh-CN": "网关管理" } }],
  }],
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
  plugins: PluginSnapshot = { runtimeReady: false, runtimeError: "plugin VM failed", plugins: [] },
  records: CallsSnapshot = emptyCalls,
  initialProviders: CustomProviderView[] = [],
  fetchedCatalog: FetchedModelView[] = [],
) {
  let current = initial;
  let catalog = plugins;
  let log = records;
  let showDockIcon = true;
  let silentStart = false;
  let models = { defaultContext: "200k" as const };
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
        "desktop.snapshot": () => ({ showDockIcon, silentStart }),
        "desktop.restore": () => { },
        "desktop.setDockIconVisible": ({ visible }: { visible: boolean }) => {
          showDockIcon = visible;
          calls.push(visible ? "dock-on" : "dock-off");
          return { showDockIcon, silentStart };
        },
        "desktop.setSilentStart": ({ enabled: next }: { enabled: boolean }) => {
          silentStart = next;
          calls.push(next ? "silent-on" : "silent-off");
          return { showDockIcon, silentStart };
        },
        "desktop.setWindowPresence": ({ presence }: { presence: string }) => {
          calls.push(`window:${presence}`);
        },
        "desktop.setAppearance": ({ appearance }: { appearance: string }) => {
          calls.push(`appearance:${appearance}`);
        },
        "models.snapshot": () => models,
        "models.setDefaultContext": ({ preset }: { preset: string }) => {
          calls.push(`context:${preset}`);
          models = { defaultContext: preset as typeof models.defaultContext };
          return models;
        },
        "plugins.snapshot": () => catalog,
        "plugins.invokeCommand": ({ pluginId, methodId }: { pluginId: string; methodId: string }) => {
          calls.push(`command:${pluginId}:${methodId}`);
          return { notice: { level: "success", message: { "en-US": "Synced", "zh-CN": "已同步" } } };
        },
        "plugins.previewPackage": ({ archivePath }: { archivePath: string }): PluginPackagePreview => {
          calls.push(`preview:${archivePath}`);
          return {
            id: "dev.example.notes",
            name: "WorkspaceNotes",
            version: "1.2.0",
            author: "@example",
            isUpdate: false,
            hasRetainedData: true,
            fingerprint: {
              network: ["api.example.com"],
              methods: ["notes.list", "notes.save"],
              resourceOrigin: false,
              digest: "sha256:abc",
            },
            archiveSha256: "deadbeef",
          };
        },
        "plugins.installPackage": ({ archivePath, restoreRetained, expectedSha256 }: { archivePath: string; restoreRetained: boolean; expectedSha256?: string }) => {
          calls.push(`install:${archivePath}:${restoreRetained}:${expectedSha256 ?? ""}`);
          return catalog;
        },
        "plugins.uninstallPlugin": ({ pluginId, removeData }: { pluginId: string; removeData: boolean }) => {
          calls.push(`uninstall:${pluginId}:${removeData}`);
          catalog = {
            ...catalog,
            plugins: catalog.plugins.filter((plugin) => plugin.id !== pluginId),
          };
          return catalog;
        },
        "plugins.openView": ({ pluginId, viewId }: { pluginId: string; viewId: string; appearance: string; locale: string }): string | Promise<string> => {
          calls.push(`view:${pluginId}:${viewId}`);
          return `${pluginId}:${viewId}:session-1`;
        },
        "plugins.pollView": async ({ sessionId }: { sessionId: string }): Promise<string[]> => {
          const seenKey = `polled:${sessionId}`;
          if (calls.includes(seenKey)) return [];
          calls.push(seenKey);
          const viewId = sessionId.split(":")[1] ?? "gateways";
          return [
            JSON.stringify({
              type: "ui.render",
              version: 1,
              viewId,
              rev: 1,
              tree: {
                type: "Stack",
                props: { gap: "sm" },
                children: [
                  { type: "Text", key: "heading", children: [`Declarative:${viewId}:0`] },
                  {
                    type: "Button",
                    key: "inc",
                    props: { label: "触发增量更新" },
                    events: { onPress: "h_inc" },
                  },
                ],
              },
            }),
          ];
        },
        "plugins.dispatchViewEvent": ({
          sessionId,
          rev,
          nodeId,
          handlerId,
          dataJson,
        }: {
          sessionId: string;
          rev: number;
          nodeId: string;
          handlerId: string;
          dataJson?: string | null;
        }) => {
          calls.push(`viewDispatch:${sessionId}:${rev}:${handlerId}`);
          if (dataJson && dataJson !== "{}") {
            calls.push(`viewDispatchData:${nodeId}:${handlerId}:${dataJson}`);
          }
        },
        "plugins.requestViewResync": ({ sessionId }: { sessionId: string }) => {
          calls.push(`viewResync:${sessionId}`);
        },
        "plugins.setViewEnv": (_payload: { sessionId: string; appearance: string; locale: string }) => undefined,
        "plugins.closeView": ({ sessionId }: { sessionId: string }) => {
          calls.push(`viewClose:${sessionId}`);
        },
        "calls.snapshot": () => log,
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
        "providers.fetchModels": () => fetchedCatalog,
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
  expect(app.texts()).toContain("插件配置");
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

test("代理与设置不一致时显示降级状态", async () => {
  const app = await open("./test-fixtures/App.tsx", options({ ...ready, integration: "degraded", proxyUrl: "http://127.0.0.1:39831" }));
  expect(app.texts()).toContain("Cursor · 状态异常");
  expect(app.texts()).toContain("本地代理与 Cursor 配置不一致，请刷新状态或重新开启接管。");
});

test("侧栏接管状态卡跨页面可查看详情、复制代理并替换弹窗关闭接管", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(enabled, calls));
  await app.press("插件配置");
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

test("插件卡片按状态显示胶囊、计数、作者与声明入口", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready, [], magpieReady));
  await app.press("插件配置");
  expect(app.texts()).toContain("已配置");
  expect(app.texts()).toContain("1 个账号 · 1 个模型");
  expect(app.texts()).toContain("@leookun");
  expect(app.texts()).toContain("管理网关…");
  expect(app.texts()).toContain("更多操作");
  await app.press("更多操作");
  expect(app.texts()).toContain("v0.1.0");
  await app.keyboard.press("Escape");

  const broken = {
    ...magpieReady,
    plugins: [{
      ...magpieReady.plugins[0]!,
      runtimeReady: false,
      runtimeError: "插件虚拟机初始化失败",
      providers: [],
      resources: [],
    }],
  };
  const degraded = await open("./test-fixtures/App.tsx", options(ready, [], broken));
  await degraded.press("插件配置");
  expect(degraded.texts()).toContain("状态异常");
  expect(degraded.texts()).toContain("0 个账号 · 0 个模型");
  expect(degraded.texts()).toContain("插件虚拟机初始化失败");
});

test("插件页按声明动作打开网关视图，卡片不含密钥", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, magpieReady));
  await app.press("插件配置");
  expect(app.texts()).toContain("Magpie");
  expect(app.texts()).toContain("1 个账号 · 1 个模型");
  expect(app.texts().join("\n")).not.toContain("sk-");
  expect(app.texts().join("\n")).not.toContain("privateData");
  await app.press("管理网关…");
  expect(calls).toContain("view:dev.cursorbyoknext.plugins.magpie:gateways");
  await app.waitUntil(() => app.texts().includes("Declarative:gateways:0"));
  expect(app.texts()).toContain("管理网关…");
});

test("未声明视图的插件没有管理入口", async () => {
  const silent: PluginSnapshot = {
    runtimeReady: true,
    plugins: [{
      id: "dev.example.sync",
      name: "ThirdPartySync",
      version: "0.3.0",
      icon: "",
      origin: "user_installed",
      runtimeReady: true,
      providers: [],
      resources: [],
      views: [],
      actions: [],
    }],
  };
  const app = await open("./test-fixtures/App.tsx", options(ready, [], silent));
  await app.press("插件配置");
  expect(app.texts()).toContain("ThirdPartySync");
  expect(app.texts()).toContain("更多操作");
  expect(app.texts()).not.toContain("管理网关…");
  expect(app.texts()).not.toContain("添加账号");
  expect(app.texts()).not.toContain("账号管理");
});

test("返回卡片列表时重新读取一次插件摘要", async () => {
  const setup = options(ready, [], magpieReady);
  let snapshots = 0;
  const snapshot = setup.host.handlers["plugins.snapshot"] as () => PluginSnapshot;
  setup.host.handlers["plugins.snapshot"] = () => {
    snapshots += 1;
    return snapshot();
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("插件配置");
  expect(snapshots).toBe(1);
  await app.press("管理网关…");
  await app.waitUntil(() => app.texts().includes("Declarative:gateways:0"));
  expect(snapshots).toBe(1);
  await app.press("返回");
  await app.waitUntil(() => app.texts().includes("1 个账号 · 1 个模型"));
  expect(snapshots).toBe(2);
});

test("插件虚拟机加载失败可重试", async () => {
  const setup = options(ready, [], { runtimeReady: true, runtimeError: "内置插件加载失败", plugins: [] });
  let loads = 0;
  setup.host.handlers["plugins.snapshot"] = () => ++loads === 1
    ? { runtimeReady: true, runtimeError: "内置插件加载失败", plugins: [] }
    : magpieReady;
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("插件配置");
  expect(app.texts()).toContain("无法加载 Magpie 插件");
  expect(app.texts()).toContain("刷新状态");
  expect(app.shows("安装插件")).toBe(true);
  await app.press("刷新状态");
  expect(app.texts()).toContain("1 个账号 · 1 个模型");
});

test("安装插件入口在标题栏，打开插件视图时隐藏", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready, [], magpieReady));
  await app.press("插件配置");
  expect(app.shows("安装插件")).toBe(true);
  await app.press("管理网关…");
  expect(app.shows("安装插件")).toBe(false);
  await app.press("返回");
  expect(app.shows("安装插件")).toBe(true);
});

test("网关数据读取失败时卡片显示降级且视图入口仍可用", async () => {
  const plugin = magpieReady.plugins[0]!;
  const gatewayType = plugin.resources[0]!;
  const app = await open("./test-fixtures/App.tsx", options(ready, [], {
    ...magpieReady,
    plugins: [{ ...plugin, resources: [{ ...gatewayType, resources: [], storageError: "无法读取已保存的网关" }] }],
  }));
  await app.press("插件配置");
  expect(app.texts()).toContain("状态异常");
  expect(app.texts()).toContain("管理网关…");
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

test("调用详细页显示 Magpie 记录与详情", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, magpieReady, recordedCalls));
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
});

test("找不到调用时显示独立空状态", async () => {
  const setup = options(ready, [], magpieReady, recordedCalls);
  (setup.host.handlers as Record<string, unknown>)["calls.detail"] = (): CallDetail | null => null;
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("调用详细");
  await app.press("查看 GPT-5 的详情");
  expect(app.texts()).toContain("找不到这条调用。");
  expect(app.texts()).not.toContain("暂时无法读取调用详情");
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
  expect(app.texts()).not.toContain("200K");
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

test("系统设置页保存端口与清理存储都走真实边界", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, magpieReady, recordedCalls));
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

test("调用详细空状态与英文文案", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.press("调用详细");
  expect(app.texts()).toContain("还没有 Magpie 调用。Cursor 走本地模型后会出现在这里。");
  await app.press("系统设置");
  expect(app.enabled("清空详情")).toBe(false);
  expect(app.enabled("清空全部")).toBe(false);
  await app.press("id:settings-language");
  await app.press("English");
  await app.press("Calls");
  expect(app.texts()).toContain("No Magpie calls yet. They appear here after Cursor uses a local model.");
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
  setup.host.handlers["desktop.snapshot"] = () => ({ showDockIcon: true, silentStart: true });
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
  setup.host.handlers!["desktop.snapshot"] = () => ({ showDockIcon: true, silentStart: true });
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

test("插件页可打开声明式视图、交互并安全返回卡片", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls, magpieReady);
  const batches: string[][] = [
    [
      JSON.stringify({
        type: "ui.render",
        version: 1,
        viewId: "gateways",
        rev: 1,
        tree: {
          type: "Stack",
          props: { gap: "sm" },
          children: [
            { type: "Text", key: "heading", children: ["Declarative:0"] },
            {
              type: "Button",
              key: "inc",
              props: { label: "增量更新", disabled: true },
              events: { onPress: "h_inc" },
            },
          ],
        },
      }),
    ],
    [
      JSON.stringify({
        type: "ui.patch",
        version: 1,
        viewId: "gateways",
        baseRev: 1,
        rev: 2,
        ops: [
          { op: "text", path: "root/heading/0", value: "Declarative:1" },
          { op: "update", path: "root/inc", props: { label: "增量更新", disabled: false } },
        ],
      }),
    ],
  ];
  setup.host.handlers["plugins.pollView"] = async () => batches.shift() ?? [];

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("插件配置");
  await app.press("管理网关…");
  expect(app.texts()).toContain("管理网关…");
  expect(app.texts()).toContain("Declarative:1");
  expect(app.texts()).not.toContain("Declarative:0");
  await app.press("增量更新");
  expect(calls).toContain("viewDispatch:dev.cursorbyoknext.plugins.magpie:gateways:session-1:2:h_inc");
  await app.press("返回");
  expect(calls).toContain("viewClose:dev.cursorbyoknext.plugins.magpie:gateways:session-1");
  expect(app.texts()).toContain("Magpie");
});

test("handler ID 穿过 TSX 到 host 边界时字段名与取值不被改写", async () => {
  const payloads: Array<Record<string, unknown>> = [];
  const base = options(ready);
  const setup: OpenOptions = {
    ...base,
    host: {
      ...base.host,
      params: { pushPoll: true },
      handlers: {
        ...base.host.handlers,
        "plugins.openView": () => "session-seam-1",
        "plugins.dispatchViewEvent": (payload: Record<string, unknown>) => {
          payloads.push(payload);
        },
      },
    },
  };

  const app = await open("./test-fixtures/PluginViewEnv.tsx", setup);
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.render",
      version: 1,
      viewId: "overview",
      rev: 7,
      tree: {
        type: "Stack",
        children: [
          {
            type: "Button",
            key: "go",
            props: { label: "SeamGo" },
            events: { onPress: "h_seam_7" },
          },
        ],
      },
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("SeamGo"));
  await app.press("SeamGo");

  // Exact payload: the node's handler ID travels as `handlerId`, never as `event`.
  expect(payloads).toEqual([
    {
      sessionId: "session-seam-1",
      rev: 7,
      nodeId: "root/go",
      handlerId: "h_seam_7",
      dataJson: "{}",
    },
  ]);
  expect("event" in payloads[0]).toBe(false);
});

test("第三方插件卡片仅按声明渲染按钮、菜单、条件可见性与命令提示", async () => {
  const calls: string[] = [];
  const thirdParty = {
    ...magpieReady,
    plugins: [
      ...magpieReady.plugins,
      {
        id: "dev.example.sync",
        name: "ThirdPartySync",
        version: "0.3.0",
        author: "@example",
        icon: "",
        origin: "user_installed",
        runtimeReady: true,
        providers: [],
        resources: [],
        views: [],
        actions: [
          {
            id: "sync-now",
            placement: "action",
            displayName: { "en-US": "Sync now", "zh-CN": "立即同步" },
            visible: true,
            enabled: true,
            targetType: "command",
            targetId: "sync.run",
          },
          {
            id: "hidden-btn",
            placement: "action",
            displayName: { "en-US": "Hidden", "zh-CN": "隐藏动作" },
            visible: false,
            enabled: false,
            targetType: "command",
            targetId: "sync.run",
          },
          {
            id: "disabled-menu",
            placement: "menu",
            displayName: { "en-US": "Reset", "zh-CN": "重置缓存" },
            visible: true,
            enabled: false,
            targetType: "command",
            targetId: "sync.reset",
          },
        ],
      },
    ],
  };
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, thirdParty));
  await app.press("插件配置");
  expect(app.texts()).toContain("ThirdPartySync");
  expect(app.texts()).toContain("立即同步");
  expect(app.texts()).not.toContain("隐藏动作");
  await app.press("立即同步");
  expect(calls).toEqual(["command:dev.example.sync:sync.run"]);
  expect(app.texts()).toContain("已同步");
});

test("插件页可预览本地包权限与历史保留数据后再安装", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, magpieReady));
  await app.press("插件配置");
  await app.press("安装插件");
  await app.type("id:plugins-install-path", "/tmp/notes.byokplugin");
  await app.press("查看安装信息…");
  expect(calls).toContain("preview:/tmp/notes.byokplugin");
  expect(app.texts()).toContain("确认安装此插件？");
  expect(app.texts()).toContain("发布者未验证，请仅安装来源可信的插件包。");
  expect(app.texts()).toContain("网络白名单：api.example.com");
  expect(app.texts()).toContain("可调用方法：notes.list, notes.save");
  expect(app.texts()).toContain("检测到曾保留的插件数据，是否恢复？");
  await app.press("安装");
  expect(calls).toContain("install:/tmp/notes.byokplugin:true:deadbeef");
});

test("卸载运行中插件时显示任务警告并尊重保留或删除数据选项", async () => {
  const calls: string[] = [];
  const busyPluginSnapshot: PluginSnapshot = {
    runtimeReady: true,
    plugins: [{
      id: "dev.example.busy",
      name: "BusyPlugin",
      version: "0.9.0",
      icon: "",
      origin: "user_installed",
      runtimeReady: true,
      activeTasks: 2,
      providers: [],
      resources: [],
      views: [{ id: "workspace", displayName: { "en-US": "Workspace", "zh-CN": "工作区" } }],
      actions: [
        {
          id: "open-workspace",
          placement: "action",
          displayName: { "en-US": "Open Workspace", "zh-CN": "打开工作区" },
          visible: true,
          enabled: true,
          targetType: "view",
          targetId: "workspace",
        },
      ],
    }],
  };
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, busyPluginSnapshot));
  await app.press("插件配置");
  await app.press("打开工作区");
  expect(calls).toContain("view:dev.example.busy:workspace");
  expect(app.texts()).toContain("打开工作区");
  await app.press("返回");

  await app.press("更多操作");
  await app.press("卸载");
  expect(app.texts()).toContain("卸载 BusyPlugin？");
  expect(app.texts()).toContain("警告：当前有 2 个运行中的后台任务将被中止并取消。");
  await app.press("id:plugins-remove-data");
  await app.press("确认卸载");
  expect(calls).toContain("uninstall:dev.example.busy:true");
});

test("pluginViewProtocol 过滤未知属性并正确应用增量补丁", () => {
  const cleanButton = sanitizeProps("Button", {
    label: "Save",
    variant: "primary",
    maliciousProp: "drop-me",
    class: "bg-red-500",
  });
  expect(cleanButton).toEqual({ label: "Save", variant: "primary" });

  const clamped = sanitizeProps("Progress", { value: 2.5, label: "x".repeat(5000) });
  expect(clamped.value).toBe(1);
  expect((clamped.label as string).length).toBe(4096);

  expect(sanitizeProps("UnknownWidget", { foo: "bar" })).toEqual({});
  expect(sanitizeEvents({ onPress: "h_1", onHover: "h_2" })).toEqual({ onPress: "h_1" });

  const initial: ViewNode = {
    type: "Stack",
    children: [
      { type: "Text", key: "heading", children: ["Count:0"] },
      {
        type: "Button",
        key: "save",
        props: { label: "Save", disabled: true },
        events: { onPress: "h_save" },
      },
      {
        type: "List",
        key: "list",
        children: [
          { type: "ListItem", key: "a", props: { title: "a" } },
          { type: "ListItem", key: "b", props: { title: "b" } },
        ],
      },
    ],
  };
  const patched = applyPatch(initial, [
    { op: "text", path: "root/heading/0", value: "Count:1" },
    { op: "move", path: "root/list/b", toParentPath: "root/list", toIndex: 0 },
    {
      op: "insert",
      parentPath: "root/list",
      index: 2,
      node: { type: "ListItem", key: "c", props: { title: "c" } },
    },
    { op: "update", path: "root/heading", props: { tone: "success" } },
    { op: "update", path: "root/save", props: { label: "Save", disabled: false } },
    { op: "remove", path: "root/list/a" },
  ]);
  expect((patched.children![0] as ViewNode).children![0]).toBe("Count:1");
  expect((patched.children![0] as ViewNode).props?.tone).toBe("success");
  const saveButton = patched.children![1] as ViewNode;
  expect(saveButton.props).toEqual({ label: "Save", disabled: false });
  expect(saveButton.events).toEqual({ onPress: "h_save" });
  const eventsOnly = applyPatch(patched, [
    { op: "update", path: "root/save", events: { onPress: "h_save_2" } },
  ]);
  expect((eventsOnly.children![1] as ViewNode).props).toEqual({ label: "Save", disabled: false });
  expect((eventsOnly.children![1] as ViewNode).events).toEqual({ onPress: "h_save_2" });
  const listChildren = (patched.children![2] as ViewNode).children as ViewNode[];
  expect(listChildren.map((c) => c.key)).toEqual(["b", "c"]);

  // UTF-8 byte truncation: CJK (3 bytes/char) and emoji (4 bytes/char)
  const cjk = sanitizeProps("Button", { label: "中".repeat(2000) });
  expect((cjk.label as string).length).toBe(1365);
  const emoji = sanitizeProps("Button", { label: "🚀".repeat(1500) });
  expect((emoji.label as string).length).toBe(2048); // 1024 emoji * 2 UTF-16 units = 4096 UTF-8 bytes

  // Event whitelist respects node type when type is provided
  expect(sanitizeEvents({ onPress: "h_1", onChange: "h_2" }, "Button")).toEqual({ onPress: "h_1" });
  expect(sanitizeEvents({ onPress: "h_1" }, "Stack")).toEqual({});
});

test("PluginView patch failure triggers single resync recovery and stops on repeated failure", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls, magpieReady);
  let phase = 0;
  const baseRender = JSON.stringify({
    type: "ui.render",
    version: 1,
    viewId: "overview",
    rev: 1,
    tree: {
      type: "Stack",
      children: [{ type: "Text", key: "heading", children: ["Initial"] }],
    },
  });
  const badPatch = JSON.stringify({
    type: "ui.patch",
    version: 1,
    viewId: "overview",
    baseRev: 1,
    rev: 2,
    ops: [{ op: "text", path: "root/missing/0", value: "Never" }],
  });
  const recoveredRender = JSON.stringify({
    type: "ui.render",
    version: 1,
    viewId: "overview",
    rev: 3,
    tree: {
      type: "Stack",
      children: [{ type: "Text", key: "heading", children: ["Recovered"] }],
    },
  });
  const goodPatch = JSON.stringify({
    type: "ui.patch",
    version: 1,
    viewId: "overview",
    baseRev: 3,
    rev: 4,
    ops: [{ op: "text", path: "root/heading/0", value: "UpdatedAfterResync" }],
  });

  setup.host.handlers["plugins.pollView"] = async () => {
    phase += 1;
    if (phase === 1) return [baseRender, badPatch];
    if (phase === 2) return [recoveredRender, goodPatch];
    return [];
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("插件配置");
  await app.press("管理网关…");
  await app.waitUntil(() => app.texts().includes("UpdatedAfterResync"));
  expect(calls.filter((c) => c.startsWith("viewResync:"))).toHaveLength(1);

  // Repeated patch failure after resync transitions to error without looping
  const failCalls: string[] = [];
  const failSetup = options(ready, failCalls, magpieReady);
  let failPhase = 0;
  failSetup.host.handlers["plugins.pollView"] = async () => {
    failPhase += 1;
    if (failPhase === 1) return [baseRender, badPatch];
    if (failPhase === 2) {
      return [
        recoveredRender,
        JSON.stringify({
          type: "ui.patch",
          version: 1,
          viewId: "overview",
          baseRev: 3,
          rev: 4,
          ops: [{ op: "text", path: "root/still_missing/0", value: "FailAgain" }],
        }),
      ];
    }
    return [];
  };
  const failApp = await open("./test-fixtures/App.tsx", failSetup);
  await failApp.press("插件配置");
  await failApp.press("管理网关…");
  await failApp.waitUntil(() => failApp.texts().includes("插件视图已停止"));
  expect(failCalls.filter((c) => c.startsWith("viewResync:"))).toHaveLength(1);
});

test("Form 提交由 Input Enter 和显式 submit 按钮触发，普通 Button 不重复提交", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls, magpieReady);
  let sentInitial = false;
  setup.host.handlers["plugins.pollView"] = async () => {
    if (sentInitial) return [];
    sentInitial = true;
    return [
      JSON.stringify({
        type: "ui.render",
        version: 1,
        viewId: "overview",
        rev: 1,
        tree: {
          type: "Form",
          key: "form",
          events: { onSubmit: "h_form_submit" },
          children: [
            {
              type: "Input",
              key: "token",
              props: { name: "token", value: "abc", testID: "form-token" },
              events: { onChange: "h_in_change", onSubmit: "h_in_submit" },
            },
            {
              type: "Button",
              key: "plain",
              props: { label: "PlainAction" },
              events: { onPress: "h_plain" },
            },
            {
              type: "Button",
              key: "submitBtn",
              props: { label: "SubmitForm", submit: true },
              events: { onPress: "h_submit_btn" },
            },
            {
              type: "Form",
              key: "noSubmitForm",
              children: [
                {
                  type: "Button",
                  key: "noHandlerBtn",
                  props: { label: "SubmitWithoutHandler", submit: true },
                  events: { onPress: "h_no_handler_btn" },
                },
              ],
            },
          ],
        },
      }),
    ];
  };

  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("插件配置");
  await app.press("管理网关…");
  await app.waitUntil(() => app.texts().includes("SubmitForm"));

  // Plain Button inside Form fires only its own onPress (never Form.onSubmit)
  await app.press("PlainAction");
  expect(calls.filter((c) => c.startsWith("viewDispatch:") && c.includes("h_plain"))).toHaveLength(1);
  expect(calls.filter((c) => c.startsWith("viewDispatch:") && c.includes("h_form_submit"))).toHaveLength(0);

  // Explicit submit Button fires its own onPress once + Form.onSubmit once with form values
  await app.press("SubmitForm");
  expect(calls.filter((c) => c.startsWith("viewDispatch:") && c.includes("h_submit_btn"))).toHaveLength(1);
  expect(calls.filter((c) => c.startsWith("viewDispatch:") && c.includes("h_form_submit"))).toHaveLength(1);
  expect(
    calls.some((c) => c === 'viewDispatchData:root:h_form_submit:{"values":{"token":"abc"}}'),
  ).toBe(true);

  // Submit Button inside Form with no onSubmit handler does not crash or emit Form submit
  await app.press("SubmitWithoutHandler");
  expect(
    calls.filter((c) => c.startsWith("viewDispatch:") && c.includes("h_no_handler_btn")),
  ).toHaveLength(1);
  expect(calls.filter((c) => c.startsWith("viewDispatch:") && c.includes("h_form_submit"))).toHaveLength(1);
});

test("动态表单卸载 Input/Select/Switch 时注销已移除字段，并保留立即提交最新输入", async () => {
  const submittedValues: Array<Record<string, unknown>> = [];
  const setup = options(ready, [], magpieReady);
  setup.host.handlers["plugins.dispatchViewEvent"] = ({
    handlerId,
    dataJson,
  }: {
    handlerId: string;
    dataJson?: string | null;
  }) => {
    if (handlerId === "h_submit" && dataJson) {
      const parsed = JSON.parse(dataJson) as { values: Record<string, unknown> };
      submittedValues.push(parsed.values);
    }
  };

  const app = await open("./test-fixtures/PluginViewTreeForm.tsx", setup);
  await app.host.send("tree.render", {
    type: "Form",
    key: "authForm",
    events: { onSubmit: "h_submit" },
    children: [
      { type: "Text", key: "status", children: ["Mode:apiKey"] },
      {
        type: "Select",
        key: "authMode",
        props: {
          name: "authMode",
          value: "apiKey",
          testID: "form-auth-mode",
          options: [
            { value: "apiKey", label: "API Key" },
            { value: "none", label: "No Key" },
          ],
        },
        events: { onChange: "h_auth_change" },
      },
      {
        type: "Input",
        key: "apiKey",
        props: { name: "apiKey", value: "", testID: "form-api-key" },
        events: { onChange: "h_key_change" },
      },
      {
        type: "Select",
        key: "keyScope",
        props: {
          name: "keyScope",
          value: "read",
          testID: "form-key-scope",
          options: [
            { value: "read", label: "Read Scope" },
            { value: "write", label: "Write Scope" },
          ],
        },
        events: { onChange: "h_scope_change" },
      },
      {
        type: "Switch",
        key: "sendKeyHeader",
        props: { name: "sendKeyHeader", value: true, label: "Header", testID: "form-send-header" },
        events: { onChange: "h_header_change" },
      },
      {
        type: "Button",
        key: "submit",
        props: { label: "SubmitAuth", submit: true },
        events: { onPress: "h_submit_btn" },
      },
    ],
  });
  await app.waitUntil(() => app.texts().includes("SubmitAuth"));

  // Immediate submit before patch arrives must still capture latest Input/Select/Switch edits
  await app.type("id:form-api-key", "sk-secret");
  await app.press("id:form-key-scope");
  await app.press("Write Scope");
  await app.press("id:form-send-header");
  await app.press("id:form-auth-mode");
  await app.press("No Key");
  await app.press("SubmitAuth");

  expect(submittedValues).toHaveLength(1);
  expect(submittedValues[0]).toEqual({
    authMode: "none",
    apiKey: "sk-secret",
    keyScope: "write",
    sendKeyHeader: false,
  });

  // Patch removes Input/Select/Switch for API key auth and switches to no-key mode
  await app.host.send("tree.patch", [
    { op: "text", path: "root/status/0", value: "Mode:none" },
    {
      op: "update",
      path: "root/authMode",
      props: {
        name: "authMode",
        value: "none",
        testID: "form-auth-mode",
        options: [
          { value: "apiKey", label: "API Key" },
          { value: "none", label: "No Key" },
        ],
      },
    },
    { op: "remove", path: "root/apiKey" },
    { op: "remove", path: "root/keyScope" },
    { op: "remove", path: "root/sendKeyHeader" },
  ]);
  await app.waitUntil(() => app.texts().includes("Mode:none"));
  await app.press("SubmitAuth");

  expect(submittedValues).toHaveLength(2);
  const afterUnmount = submittedValues[1]!;
  expect(afterUnmount).toEqual({ authMode: "none" });
  expect("apiKey" in afterUnmount).toBe(false);
  expect("keyScope" in afterUnmount).toBe(false);
  expect("sendKeyHeader" in afterUnmount).toBe(false);
});

test("动态表单字段改名或清空 name 时注销旧键，且同名替换不会误删新字段", async () => {
  const submittedValues: Array<Record<string, unknown>> = [];
  const setup = options(ready, [], magpieReady);
  const selectOptions = [
    { value: "s1", label: "Choice One" },
    { value: "s2", label: "Choice Two" },
  ];
  setup.host.handlers["plugins.dispatchViewEvent"] = ({
    handlerId,
    dataJson,
  }: {
    handlerId: string;
    dataJson?: string | null;
  }) => {
    if (handlerId === "h_submit" && dataJson) {
      const parsed = JSON.parse(dataJson) as { values: Record<string, unknown> };
      submittedValues.push(parsed.values);
    }
  };

  const app = await open("./test-fixtures/PluginViewTreeForm.tsx", setup);
  await app.host.send("tree.render", {
    type: "Form",
    key: "renameForm",
    events: { onSubmit: "h_submit" },
    children: [
      { type: "Text", key: "phase", children: ["Phase:initial"] },
      {
        type: "Input",
        key: "in",
        props: { name: "oldInput", value: "v1", testID: "rename-input" },
      },
      {
        type: "Select",
        key: "sel",
        props: { name: "oldSelect", value: "s1", options: selectOptions, testID: "rename-select" },
      },
      {
        type: "Switch",
        key: "sw",
        props: { name: "oldSwitch", value: true, label: "Toggle", testID: "rename-switch" },
      },
      {
        type: "Button",
        key: "submit",
        props: { label: "SubmitRename", submit: true },
      },
    ],
  });
  await app.waitUntil(() => app.texts().includes("SubmitRename"));

  await app.type("id:rename-input", "v2");
  await app.press("SubmitRename");
  expect(submittedValues[0]).toEqual({
    oldInput: "v1v2",
    oldSelect: "s1",
    oldSwitch: true,
  });

  // Rename all three fields in place
  await app.host.send("tree.patch", [
    { op: "text", path: "root/phase/0", value: "Phase:renamed" },
    { op: "update", path: "root/in", props: { name: "newInput", value: "v1", testID: "rename-input" } },
    {
      op: "update",
      path: "root/sel",
      props: { name: "newSelect", value: "s2", options: selectOptions, testID: "rename-select" },
    },
    {
      op: "update",
      path: "root/sw",
      props: { name: "newSwitch", value: false, label: "Toggle", testID: "rename-switch" },
    },
  ]);
  await app.waitUntil(() => app.texts().includes("Phase:renamed"));
  await app.press("SubmitRename");

  const afterRename = submittedValues[1]!;
  expect(afterRename).toEqual({
    newInput: "v1v2",
    newSelect: "s2",
    newSwitch: false,
  });
  expect("oldInput" in afterRename).toBe(false);
  expect("oldSelect" in afterRename).toBe(false);
  expect("oldSwitch" in afterRename).toBe(false);

  // Clear Input name and replace keyed Select with a new node sharing name="newSelect"
  await app.host.send("tree.patch", [
    { op: "text", path: "root/phase/0", value: "Phase:cleared" },
    { op: "update", path: "root/in", props: { value: "v2", testID: "rename-input" } },
    { op: "remove", path: "root/sel" },
    {
      op: "insert",
      parentPath: "root",
      index: 2,
      node: {
        type: "Select",
        key: "sel2",
        props: { name: "newSelect", value: "s1", options: selectOptions, testID: "rename-select-2" },
      },
    },
  ]);
  await app.waitUntil(() => app.texts().includes("Phase:cleared"));
  await app.press("SubmitRename");

  const afterClearAndReplace = submittedValues[2]!;
  expect(afterClearAndReplace).toEqual({
    newSelect: "s1",
    newSwitch: false,
  });
  expect("newInput" in afterClearAndReplace).toBe(false);
  expect("oldInput" in afterClearAndReplace).toBe(false);
});

test("childSlotKey 区分无 key 下标与显式 #0 key，不碰撞且保持 wire path 不变", async () => {
  const unkeyed: ViewNode = { type: "Input", props: { name: "unkeyed", value: "a", testID: "input-unkeyed" } };
  const keyedHashZero: ViewNode = {
    type: "Input",
    key: "#0",
    props: { name: "hashZero", value: "b", testID: "input-keyed" },
  };
  expect(childSlotKey(unkeyed, 0)).toBe("node:Input:index:0");
  expect(childSlotKey(keyedHashZero, 1)).toBe("node:Input:key:#0");
  expect(childSlotKey(unkeyed, 0)).not.toBe(childSlotKey(keyedHashZero, 1));

  const events: Array<{ nodeId: string; handlerId: string; data: Record<string, unknown> }> = [];
  const setup = options(ready, [], magpieReady);
  setup.host.handlers["plugins.dispatchViewEvent"] = ({
    nodeId,
    handlerId,
    dataJson,
  }: {
    nodeId: string;
    handlerId: string;
    dataJson?: string | null;
  }) => {
    events.push({
      nodeId,
      handlerId,
      data: dataJson ? (JSON.parse(dataJson) as Record<string, unknown>) : {},
    });
  };

  const app = await open("./test-fixtures/PluginViewTreeForm.tsx", setup);
  await app.host.send("tree.render", {
    type: "Form",
    key: "collisionForm",
    events: { onSubmit: "h_submit" },
    children: [
      {
        type: "Input",
        props: { name: "unkeyed", value: "a", testID: "input-unkeyed" },
        events: { onChange: "h_change_unkeyed" },
      },
      {
        type: "Input",
        key: "#0",
        props: { name: "hashZero", value: "b", testID: "input-keyed" },
        events: { onChange: "h_change_keyed" },
      },
      {
        type: "Text",
        key: "phase",
        children: ["Phase:both"],
      },
      {
        type: "Button",
        key: "submit",
        props: { label: "SubmitCollision", submit: true },
      },
    ],
  });
  await app.waitUntil(() => app.texts().includes("SubmitCollision"));

  await app.type("id:input-unkeyed", "1");
  await app.type("id:input-keyed", "2");

  expect(events.some((e) => e.nodeId === "root/0" && e.handlerId === "h_change_unkeyed")).toBe(true);
  expect(events.some((e) => e.nodeId === "root/#0" && e.handlerId === "h_change_keyed")).toBe(true);

  // Remove the unkeyed index-0 Input so key "#0" shifts to index 0; it must keep its own state ("b2")
  await app.host.send("tree.patch", [
    { op: "remove", path: "root/0" },
    { op: "text", path: "root/phase/0", value: "Phase:afterRemove" },
  ]);
  await app.waitUntil(() => app.texts().includes("Phase:afterRemove"));

  await app.type("id:input-keyed", "3");
  await app.press("SubmitCollision");

  const keyedAfterRemove = events.filter((e) => e.handlerId === "h_change_keyed").at(-1);
  expect(keyedAfterRemove).toEqual({
    nodeId: "root/#0",
    handlerId: "h_change_keyed",
    data: { value: "b23" },
  });

  const submitted = events.filter((e) => e.handlerId === "h_submit").at(-1);
  expect(submitted?.data).toEqual({ values: { hashZero: "b23" } });
});

test("PluginView 切换语言和外观时不重载会话，保留输入草稿并通过 setViewEnv 通知插件", async () => {
  const openCalls: Array<{ pluginId: string; viewId: string; appearance: string; locale: string }> = [];
  const envCalls: Array<{ sessionId: string; appearance: string; locale: string }> = [];
  const closeCalls: string[] = [];
  const submittedValues: Array<Record<string, unknown>> = [];
  let currentRev = 1;

  const base = options(ready);
  const setup: OpenOptions = {
    ...base,
    host: {
      ...base.host,
      params: { pushPoll: true },
      handlers: {
        ...base.host.handlers,
        "plugins.openView": ({
          pluginId,
          viewId,
          appearance,
          locale,
        }: {
          pluginId: string;
          viewId: string;
          appearance: string;
          locale: string;
        }) => {
          openCalls.push({ pluginId, viewId, appearance, locale });
          return "session-env-1";
        },
        "plugins.setViewEnv": ({
          sessionId,
          appearance,
          locale,
        }: {
          sessionId: string;
          appearance: string;
          locale: string;
        }) => {
          envCalls.push({ sessionId, appearance, locale });
        },
        "plugins.closeView": ({ sessionId }: { sessionId: string }) => {
          closeCalls.push(sessionId);
        },
        "plugins.dispatchViewEvent": ({
          handlerId,
          dataJson,
        }: {
          handlerId: string;
          dataJson?: string | null;
        }) => {
          if (handlerId === "h_submit" && dataJson) {
            const parsed = JSON.parse(dataJson) as { values: Record<string, unknown> };
            submittedValues.push(parsed.values);
          }
        },
      },
    },
  };

  const app = await open("./test-fixtures/PluginViewEnv.tsx", setup);
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.render",
      version: 1,
      viewId: "overview",
      rev: 1,
      tree: {
        type: "Form",
        key: "envForm",
        events: { onSubmit: "h_submit" },
        children: [
          { type: "Text", key: "env", children: ["Env:light:zh-CN"] },
          {
            type: "Input",
            key: "draft",
            props: { name: "draft", value: "", testID: "env-draft-input" },
          },
          {
            type: "Button",
            key: "submit",
            props: { label: "SubmitDraft", submit: true },
          },
        ],
      },
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("Env:light:zh-CN"));
  expect(openCalls).toEqual([
    { pluginId: "dev.example.env", viewId: "overview", appearance: "light", locale: "zh-CN" },
  ]);
  expect(envCalls).toEqual([]);

  await app.type("id:env-draft-input", "unsaved-draft");

  await app.host.send("test.setLocale", "en-US");
  await app.waitUntil(() => envCalls.length === 1);
  currentRev += 1;
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "overview",
      baseRev: currentRev - 1,
      rev: currentRev,
      ops: [{ op: "text", path: "root/env/0", value: `Env:${envCalls[0]!.appearance}:${envCalls[0]!.locale}` }],
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("Env:light:en-US"));

  await app.setColorScheme("dark");
  await app.waitUntil(() => envCalls.length === 2);
  currentRev += 1;
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "overview",
      baseRev: currentRev - 1,
      rev: currentRev,
      ops: [{ op: "text", path: "root/env/0", value: `Env:${envCalls[1]!.appearance}:${envCalls[1]!.locale}` }],
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("Env:dark:en-US"));

  expect(openCalls).toHaveLength(1);
  expect(closeCalls).toEqual([]);
  expect(envCalls).toEqual([
    { sessionId: "session-env-1", appearance: "light", locale: "en-US" },
    { sessionId: "session-env-1", appearance: "dark", locale: "en-US" },
  ]);

  await app.press("SubmitDraft");
  expect(submittedValues).toEqual([{ draft: "unsaved-draft" }]);
  await app.host.send("test.pushFrames", []);
});

test("PluginView 打开过程中切换语言只打开一次并在就绪后同步新 locale", async () => {
  const openCalls: Array<{ appearance: string; locale: string }> = [];
  const envCalls: Array<{ sessionId: string; appearance: string; locale: string }> = [];

  const base = options(ready);
  const setup: OpenOptions = {
    ...base,
    host: {
      ...base.host,
      params: { deferOpen: true, pushPoll: true },
      handlers: {
        ...base.host.handlers,
        "plugins.openView": ({
          appearance,
          locale,
        }: {
          pluginId: string;
          viewId: string;
          appearance: string;
          locale: string;
        }) => {
          openCalls.push({ appearance, locale });
          return "pending";
        },
        "plugins.setViewEnv": (payload: {
          sessionId: string;
          appearance: string;
          locale: string;
        }) => {
          envCalls.push(payload);
        },
      },
    },
  };

  const app = await open("./test-fixtures/PluginViewEnv.tsx", setup);
  await app.waitUntil(() => openCalls.length === 1);

  await app.host.send("test.setLocale", "en-US");
  expect(openCalls).toEqual([{ appearance: "light", locale: "zh-CN" }]);
  expect(envCalls).toEqual([]);

  await app.host.send("test.resolveOpen", "session-pending-1");
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.render",
      version: 1,
      viewId: "overview",
      rev: 1,
      tree: { type: "Text", key: "ok", children: ["Mounted"] },
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("Mounted"));

  expect(openCalls).toHaveLength(1);
  expect(envCalls).toEqual([
    { sessionId: "session-pending-1", appearance: "light", locale: "en-US" },
  ]);
  await app.host.send("test.pushFrames", []);
});

test("PluginView resync 请求立即拒绝时进入错误态、移除旧树并关闭会话", async () => {
  const closeCalls: string[] = [];
  const resyncCalls: string[] = [];
  const dispatchCalls: string[] = [];
  let openCount = 0;

  const base = options(ready);
  const setup: OpenOptions = {
    ...base,
    host: {
      ...base.host,
      params: { pushPoll: true },
      handlers: {
        ...base.host.handlers,
        "plugins.openView": () => {
          openCount += 1;
          return `session-resync-reject-${openCount}`;
        },
        "plugins.requestViewResync": ({ sessionId }: { sessionId: string }) => {
          resyncCalls.push(sessionId);
          return Promise.reject(new Error("resync refused by host"));
        },
        "plugins.closeView": ({ sessionId }: { sessionId: string }) => {
          closeCalls.push(sessionId);
        },
        "plugins.dispatchViewEvent": ({ handlerId }: { handlerId: string }) => {
          dispatchCalls.push(handlerId);
        },
      },
    },
  };

  const app = await open("./test-fixtures/PluginViewEnv.tsx", setup);
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.render",
      version: 1,
      viewId: "overview",
      rev: 1,
      tree: {
        type: "Stack",
        children: [
          { type: "Text", key: "label", children: ["OldTreeReady"] },
          { type: "Button", key: "btn", props: { label: "OldAction" }, events: { onPress: "h_old" } },
        ],
      },
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("OldAction"));

  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "overview",
      baseRev: 1,
      rev: 2,
      ops: [{ op: "text", path: "root/missing/0", value: "Never" }],
    }),
  ]);

  await app.waitUntil(() => app.texts().includes("插件视图已停止"));
  expect(app.texts()).toContain("resync refused by host");
  expect(app.texts()).toContain("已停止");
  expect(app.texts()).not.toContain("OldAction");
  expect(app.texts()).not.toContain("OldTreeReady");
  expect(resyncCalls).toEqual(["session-resync-reject-1"]);
  expect(closeCalls).toEqual(["session-resync-reject-1"]);
  expect(dispatchCalls).toEqual([]);
});

test("PluginView resync 请求成功但没有任何回帧时在截止时间后收敛到错误态并关闭会话", async () => {
  const closeCalls: string[] = [];
  const resyncCalls: string[] = [];
  const dispatchCalls: string[] = [];

  const base = options(ready);
  const setup: OpenOptions = {
    ...base,
    host: {
      ...base.host,
      params: { pushPoll: true, resyncTimeoutMs: 60 },
      handlers: {
        ...base.host.handlers,
        "plugins.openView": () => "session-resync-timeout-1",
        "plugins.requestViewResync": ({ sessionId }: { sessionId: string }) => {
          resyncCalls.push(sessionId);
        },
        "plugins.closeView": ({ sessionId }: { sessionId: string }) => {
          closeCalls.push(sessionId);
        },
        "plugins.dispatchViewEvent": ({ handlerId }: { handlerId: string }) => {
          dispatchCalls.push(handlerId);
        },
      },
    },
  };

  const app = await open("./test-fixtures/PluginViewEnv.tsx", setup);
  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.render",
      version: 1,
      viewId: "overview",
      rev: 1,
      tree: {
        type: "Stack",
        children: [
          { type: "Text", key: "label", children: ["QuietOldTree"] },
          { type: "Button", key: "btn", props: { label: "QuietOldAction" }, events: { onPress: "h_quiet" } },
        ],
      },
    }),
  ]);
  await app.waitUntil(() => app.texts().includes("QuietOldAction"));

  await app.host.send("test.pushFrames", [
    JSON.stringify({
      type: "ui.patch",
      version: 1,
      viewId: "overview",
      baseRev: 1,
      rev: 2,
      ops: [{ op: "text", path: "root/missing/0", value: "Never" }],
    }),
  ]);

  await app.waitUntil(() => app.texts().includes("插件视图已停止"));
  expect(app.texts()).toContain("UI resync timed out");
  expect(app.texts()).toContain("已停止");
  expect(app.texts()).not.toContain("QuietOldAction");
  expect(app.texts()).not.toContain("QuietOldTree");
  expect(resyncCalls).toEqual(["session-resync-timeout-1"]);
  expect(closeCalls).toEqual(["session-resync-timeout-1"]);
  expect(dispatchCalls).toEqual([]);
});

test("添加自定义供应商时空表单可直接关闭，已输入内容关闭前需确认", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));

  await app.press("id:providers-add-open");
  expect(app.texts()).toContain("检测协议");
  await app.press("id:provider-add-cancel");
  expect(app.texts()).not.toContain("放弃已填写的内容？");
  expect(app.texts()).not.toContain("检测协议");

  await app.press("id:providers-add-open");
  await app.type("id:provider-add-name", "draft-relay");
  await app.press("id:provider-add-cancel");
  expect(app.texts()).toContain("放弃已填写的内容？");
  expect(app.texts()).toContain("检测协议");

  await app.press("id:provider-add-discard-cancel");
  expect(app.texts()).not.toContain("放弃已填写的内容？");
  expect(app.texts()).toContain("检测协议");

  await app.press("id:provider-add-cancel");
  await app.press("id:provider-add-discard");
  expect(app.texts()).not.toContain("放弃已填写的内容？");
  expect(app.texts()).not.toContain("检测协议");
});

test("添加供应商的候选模型右键菜单可测试、复制、暂存图片与模型设置", async () => {
  const calls: string[] = [];
  const clipboard: string[] = [];
  const fetched: FetchedModelView[] = [
    { id: "gpt-5", displayName: "GPT-5" },
    { id: "claude-opus-4", displayName: "Claude Opus 4" },
  ];
  const setup: OpenOptions = options(ready, calls, undefined, emptyCalls, [], fetched);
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
  await app.waitUntil(() => app.texts().includes("图片"));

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
  expect(app.texts()).toContain("图片");
});

test("创建自定义供应商后进入详情页、展示脱敏密钥并支持保存基本配置", async () => {
  const app = await open("./test-fixtures/App.tsx", options(ready));
  await app.waitUntil(() => app.texts().includes("添加自定义供应商"));

  await app.press("id:providers-add-open");
  expect(app.texts()).toContain("自定义供应商");
  expect(app.texts()).toContain("OpenAI 兼容");
  expect(app.texts()).toContain("检测协议");
  expect(app.texts()).toContain("获取模型");
  await app.type("id:provider-add-name", "aihub-openai");
  await app.type("id:provider-add-base-url", "https://aihub.dog/v1");
  await app.type("id:provider-add-key-secret", "sk-real-secret-value-9999");
  await app.press("id:provider-add-submit");

  await app.waitUntil(() => app.texts().includes("基本信息"));
  expect(app.texts()).toContain("aihub-openai");
  expect(app.texts()).toContain("aihub.dog");
  expect(app.texts()).toContain("默认密钥");
  expect(app.texts()).toContain("sk-r...9999");
  expect(app.texts().join("\n")).not.toContain("sk-real-secret-value-9999");

  await app.clear("id:provider-detail-name");
  await app.type("id:provider-detail-name", "aihub-prod");
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => app.texts().includes("已保存"));
  expect(app.texts()).toContain("aihub-prod");
});

test("自定义供应商详情支持多密钥添加、启用开关与移除", async () => {
  const seed: CustomProviderView[] = [
    {
      id: "p-seed",
      name: "runToken",
      baseUrl: "https://www.runtoken.ai/v1",
      host: "www.runtoken.ai",
      protocol: "openai-chat",
      enabled: true,
      keys: [
        { id: "k-1", label: "主密钥", maskedSecret: "sk-1...aaaa", enabled: true },
      ],
      models: [],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], undefined, emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("runToken"));

  await app.press("id:provider-row-p-seed");
  await app.waitUntil(() => app.texts().includes("启用多个密钥时自动按轮询使用"));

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
      baseUrl: "https://gateway.example.com/v1",
      host: "gateway.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-1...zzzz", enabled: true }],
      models: [{ id: "gpt-existing", displayName: "GPT Existing", protocol: null, images: false, maxOutputTokens: null, contextWindow: null, price: null, efforts: null, fast: true, systemPrompt: null, headers: [], enabled: true }],
    },
  ];
  const fetched: FetchedModelView[] = [
    { id: "gpt-existing", displayName: "GPT Existing" },
    { id: "gpt-5", displayName: "GPT-5" },
    { id: "claude-opus-4", displayName: "Claude Opus 4" },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], undefined, emptyCalls, seed, fetched));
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
  expect(app.texts()).toContain("图片");
  expect(app.texts()).toContain("Anthropic");
  expect(app.texts()).toContain("OpenAI");

  await app.rightClick("id:provider-model-row-claude-sonnet-4");
  await app.press("模型设置…");
  await app.press("id:model-settings-protocol");
  await app.press("Anthropic 兼容");
  await app.press("保存模型");
  await app.waitUntil(() => app.texts().includes("未保存"));
  expect(app.texts()).toContain("Anthropic 兼容");
  await app.press("id:provider-detail-save");
  await app.waitUntil(() => !app.texts().includes("未保存"));
  expect(app.texts()).toContain("Anthropic 兼容");
});

test("供应商模型列表按厂商分组，超过上限时折叠并可展开", async () => {
  const models = Array.from({ length: 15 }, (_, index) => ({
    id: `codearts/deepseek-model-${index}`,
    displayName: `DeepSeek Model ${index}`,
    protocol: null,
    images: false,
    maxOutputTokens: null,
    contextWindow: null,
    price: null,
    efforts: null,
    fast: true,
    systemPrompt: null,
    headers: [],
    enabled: true,
  }));
  const seed: CustomProviderView[] = [
    {
      id: "p-fold",
      name: "fold-gateway",
      baseUrl: "https://fold.example.com/v1",
      host: "fold.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "默认", maskedSecret: "sk-f...aaaa", enabled: true }],
      models,
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], undefined, emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("fold-gateway"));
  await app.press("id:provider-row-p-fold");
  await app.waitUntil(() => app.texts().includes("15 / 15 已启用"));
  expect(app.texts()).toContain("DeepSeek");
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
      baseUrl: "https://alpha.example.com/v1",
      host: "alpha.example.com",
      protocol: "openai-chat",
      enabled: true,
      keys: [{ id: "k-1", label: "主密钥", maskedSecret: "sk-a...1111", enabled: true }],
      models: [{ id: "m-1", displayName: "Model 1", protocol: null, images: false, maxOutputTokens: null, contextWindow: null, price: null, efforts: null, fast: true, systemPrompt: null, headers: [], enabled: true }],
    },
    {
      id: "p-off",
      name: "beta-off",
      baseUrl: "https://beta.example.com/v1",
      host: "beta.example.com",
      protocol: "anthropic",
      enabled: false,
      keys: [],
      models: [],
    },
  ];
  const app = await open("./test-fixtures/App.tsx", options(ready, [], undefined, emptyCalls, seed));
  await app.waitUntil(() => app.texts().includes("alpha-ai"));

  expect(app.texts()).toContain("sk-a...1111");
  expect(app.texts()).toContain("已关闭的供应商 1");
  expect(app.texts()).toContain("beta-off");

  await app.press("id:providers-mask-toggle");
  expect(app.texts()).toContain("••••••");
  expect(app.texts()).not.toContain("sk-a...1111");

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

  await app.press("id:provider-row-p-active");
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
        systemPrompt: null,
        headers: [],
        enabled: true,
      }],
    },
  ];
  const setup: OpenOptions = options(ready, calls, undefined, emptyCalls, seed);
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
  await app.press("id:provider-detail-back");
  await app.waitUntil(() => app.texts().includes("放弃未保存的更改？"));
  await app.press("取消");
  expect(app.texts()).toContain("未保存");
  await app.press("id:provider-detail-back");
  await app.press("放弃");
  await app.waitUntil(() => !app.texts().includes("删除供应商"));
});
