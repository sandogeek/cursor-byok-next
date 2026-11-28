import { expect, open, test, type OpenOptions } from "nsh/test";
import type {
  CallDetail,
  CallRecord,
  CallsSnapshot,
  HarnessState,
  PluginPackagePreview,
  PluginSnapshot,
} from "cursor-byok-next/native";
import { applyPatch, sanitizeEvents, sanitizeProps, type ViewNode } from "./src/ui/pluginViewProtocol";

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

const magpieReady: PluginSnapshot = {
  runtimeReady: true,
  plugins: [{
    id: "dev.cursorbyoknext.plugins.magpie",
    name: "Magpie",
    version: "0.1.0",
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
      displayName: "网关",
      add: [{
        id: "connect",
        displayName: "连接 Magpie",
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
      id: "open-overview",
      placement: "action",
      displayName: { "en-US": "Workspace View…", "zh-CN": "工作区视图…" },
      visible: true,
      enabled: true,
      targetType: "view",
      targetId: "overview",
    }],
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

function options(initial: HarnessState, calls: string[] = [], plugins: PluginSnapshot = { runtimeReady: false, runtimeError: "plugin VM failed", plugins: [] }, records: CallsSnapshot = emptyCalls) {
  let current = initial;
  let catalog = plugins;
  let log = records;
  let showDockIcon = true;
  let silentStart = false;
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
        "desktop.restore": () => {},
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
        "plugins.snapshot": () => catalog,
        "plugins.submitForm": () => {
          calls.push("submitForm");
          return { added: 1, updated: 0 };
        },
        "plugins.deleteResource": ({ resourceId }: { resourceId: string }) => {
          calls.push(`delete:${resourceId}`);
          catalog = {
            ...catalog,
            plugins: catalog.plugins.map((plugin) => ({
              ...plugin,
              resources: plugin.resources.map((resource) => ({ ...resource, resources: [] })),
              providers: plugin.providers.map((provider) => ({ ...provider, configured: false, models: [] })),
            })),
          };
          return catalog;
        },
        "plugins.refreshCatalog": () => {
          calls.push("refreshCatalog");
          return catalog;
        },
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
        "plugins.openView": ({ pluginId, viewId }: { pluginId: string; viewId: string }) => {
          calls.push(`view:${pluginId}:${viewId}`);
          return `${pluginId}:${viewId}:session-1`;
        },
        "plugins.pollView": async ({ sessionId }: { sessionId: string }): Promise<string[]> => {
          const seenKey = `polled:${sessionId}`;
          if (calls.includes(seenKey)) return [];
          calls.push(seenKey);
          const viewId = sessionId.split(":")[1] ?? "overview";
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
          event,
        }: {
          sessionId: string;
          rev: number;
          event: string;
        }) => {
          calls.push(`viewEvent:${sessionId}:${rev}:${event}`);
        },
        "plugins.setViewEnv": () => undefined,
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
  expect(app.texts()).toContain("插件配置");
  expect(app.texts()).toContain("需要先初始化本地 CA");
  expect(app.enabled("开启接管 Cursor")).toBe(false);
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
  expect(app.texts()).toContain("已接管");
  expect(app.texts()).toContain("Cursor 接管已生效");
  await app.press("关闭接管 Cursor");
  expect(app.texts()).toContain("关闭接管 Cursor？");
  expect(calls).toEqual([]);
  await app.press("取消");
  expect(calls).toEqual([]);
  await app.press("关闭接管 Cursor");
  await app.press("关闭接管");
  expect(calls).toEqual(["disable"]);
  expect(app.texts()).toContain("本地 CA 已就绪");
});

test("代理与设置不一致时显示降级状态", async () => {
  const app = await open("./test-fixtures/App.tsx", options({ ...ready, integration: "degraded", proxyUrl: "http://127.0.0.1:39831" }));
  expect(app.texts()).toContain("状态异常");
  expect(app.texts()).toContain("本地代理与 Cursor 配置不一致，请刷新状态或重新开启接管。");
});

test("插件页显示 Magpie 目录且不含密钥", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, magpieReady));
  await app.press("插件配置");
  expect(app.texts()).toContain("Magpie");
  expect(app.texts()).toContain("GPT-5");
  expect(app.texts()).toContain("plugin:dev.cursorbyoknext.plugins.magpie/magpie/resource-1/openai/gpt-5");
  expect(app.texts()).toContain("1 个模型 · 已加入 Cursor 模型选择器");
  expect(app.texts().join("\n")).not.toContain("sk-");
  expect(app.texts().join("\n")).not.toContain("privateData");
  await app.press("刷新目录");
  expect(calls).toEqual(["refreshCatalog"]);
});

test("插件页刷新目录进行中时仅刷新按钮显示加载且禁用保存与视图入口", async () => {
  const calls: string[] = [];
  const setup = options(ready, calls, magpieReady);
  let finishRefresh: ((snapshot: PluginSnapshot) => void) | undefined;
  (setup.host.handlers as Record<string, unknown>)["plugins.refreshCatalog"] = () => {
    calls.push("refreshCatalog");
    return new Promise<PluginSnapshot>((resolve) => {
      finishRefresh = resolve;
    });
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("插件配置");
  const pressing = app.press("刷新目录");
  try {
    await app.waitUntil(() => app.texts().includes("处理中…"));
    expect(calls).toEqual(["refreshCatalog"]);
    expect(app.enabled("保存连接")).toBe(false);
    expect(app.enabled("工作区视图…")).toBe(false);
    expect(app.texts()).toContain("保存连接");
    expect(app.texts()).toContain("处理中…");
  } finally {
    finishRefresh?.(magpieReady);
    await pressing;
  }
  await app.waitUntil(() => app.enabled("保存连接"));
  expect(app.enabled("工作区视图…")).toBe(true);
  expect(app.texts()).toContain("刷新目录");
  expect(app.texts()).not.toContain("操作响应超时，已重置状态。");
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
  await app.press("刷新状态");
  expect(app.texts()).toContain("GPT-5");
});

test("网关数据读取失败时不显示首次配置的空状态", async () => {
  const plugin = magpieReady.plugins[0]!;
  const gatewayType = plugin.resources[0]!;
  const app = await open("./test-fixtures/App.tsx", options(ready, [], {
    ...magpieReady,
    plugins: [{ ...plugin, resources: [{ ...gatewayType, resources: [], storageError: "无法读取已保存的网关" }] }],
  }));
  await app.press("插件配置");
  expect(app.texts()).toContain("无法读取已保存的网关");
  expect(app.texts()).not.toContain("还没有 Magpie 网关。填写地址和 API 密钥后保存。");
  expect(app.enabled("保存连接")).toBe(false);
});

test("界面语言跟随设备，切换后立即翻译并记住选择", async () => {
  const app = await open("./test-fixtures/App.tsx", options(missing));
  expect(app.texts()).toContain("数据概览");
  await app.press("系统设置");
  await app.press("id:settings-language");
  await app.press("English");
  expect(app.texts()).toContain("System settings");
  expect(app.texts()).not.toContain("系统设置");
  expect(app.storage()["cursor-byok-next:locale"]).toBe("en-US");
  await app.press("id:settings-language");
  await app.press("中文");
  expect(app.texts()).toContain("系统设置");
  expect(app.storage()["cursor-byok-next:locale"]).toBe("zh-CN");
});

test("调用详细页显示 Magpie 记录、详情和清理确认", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls, magpieReady, recordedCalls));
  await app.press("调用详细");
  expect(app.texts()).toContain("GPT-5");
  expect(app.texts()).toContain("openai/gpt-5");
  expect(app.texts()).toContain("1 条调用 · 1 条请求 · 1 个响应块");
  expect(app.enabled("清空详情")).toBe(true);
  expect(app.enabled("清空全部")).toBe(true);
  expect(app.texts().join("\n")).not.toContain("Bearer");
  expect(app.texts().join("\n")).not.toContain("sk-");
  await app.press("查看 GPT-5 的详情");
  expect(calls).toContain("detail:call-1");
  const detail = app.texts().join("\n");
  expect(detail).toContain("Call ID");
  expect(detail).toContain("call-1");
  expect(detail).toContain("content-type");
  expect(detail).toContain("data: [DONE]");
  expect(detail).not.toContain("secret");
  await app.press("返回");
  await app.press("清空详情");
  expect(app.texts()).toContain("清空请求和响应详情？");
  await app.press("删除已存详情");
  expect(calls).toContain("clear-details");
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
  await app.press("清空全部");
  expect(app.texts()).toContain("清空全部调用记录？");
  await app.press("删除全部记录");
  expect(calls).toContain("clear-all");
});

test("系统设置页的外观与语言选择立即生效并记住", async () => {
  const calls: string[] = [];
  const app = await open("./test-fixtures/App.tsx", options(ready, calls));
  // Following the system needs no native call: it is the window's default.
  expect(calls).toEqual([]);
  await app.press("系统设置");
  await app.press("暗色");
  expect(app.storage()["cursor-byok-next:appearance"]).toBe("dark");
  expect(app.texts()).toContain("跟随系统");
  expect(calls).toEqual(["appearance:dark"]);
  await app.press("亮色");
  expect(calls).toEqual(["appearance:dark", "appearance:light"]);
  await app.press("跟随系统");
  expect(app.storage()["cursor-byok-next:appearance"]).toBeUndefined();
  expect(calls).toEqual(["appearance:dark", "appearance:light", "appearance:system"]);
  expect(app.texts()).toContain("外观");
  await app.press("id:settings-language");
  await app.press("English");
  expect(app.texts()).toContain("Appearance");
  expect(app.texts()).not.toContain("外观");
  expect(app.storage()["cursor-byok-next:locale"]).toBe("en-US");
});

test("原生外观失败时仍保留外观选择", async () => {
  const setup = options(ready);
  setup.host.handlers["desktop.setAppearance"] = () => {
    throw new Error("AppKit 不可用");
  };
  const app = await open("./test-fixtures/App.tsx", setup);
  await app.press("系统设置");
  await app.press("暗色");
  expect(app.storage()["cursor-byok-next:appearance"]).toBe("dark");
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
  expect(app.enabled("清空详情")).toBe(false);
  expect(app.enabled("清空全部")).toBe(false);
  await app.press("系统设置");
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
        viewId: "overview",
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
        viewId: "overview",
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
  await app.press("工作区视图…");
  expect(app.texts()).toContain("工作区视图…");
  expect(app.texts()).toContain("Declarative:1");
  expect(app.texts()).not.toContain("Declarative:0");
  await app.press("增量更新");
  expect(calls).toContain("viewEvent:dev.cursorbyoknext.plugins.magpie:overview:session-1:2:h_inc");
  await app.press("返回");
  expect(calls).toContain("viewClose:dev.cursorbyoknext.plugins.magpie:overview:session-1");
  expect(app.texts()).toContain("Magpie");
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
  await app.type("id:plugins-install-path", "/tmp/notes.byokplugin");
  await app.press("安装插件…");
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
});
