# 未落地：先选定方案 A 或 B

本文件是候选设计，**不要实现**。

必须先在下面两条路之间做出选择：

| | 方案 A | 方案 B |
|---|---|---|
| 推理 | 继续走插件 VM：`provider.invoke` → `context.protocol.stream` | Rust 直连适配器，绕过 QuickJS |
| 目录 | 继续走 JS `models.list` + CatalogCache **15s TTL** | Rust 拉 catalog；刷新不能只靠删 TTL |
| 若单独落地本文件 | 会掏空后台 VM（推理不再进 JS） | 见下 |
| 若只删 TTL | HTTP 网关 catalog 不再自动过期刷新，picker 会停在旧列表 | 必须另接刷新（推送 / 强制 / 周期），不能只删时钟 |

选定前本仓库保持现状：JS catalog / invoke + 15s TTL。不要把本文件当施工单。

---

# 计划：插件模型调用直连（绕过 QuickJS）

状态：设计已收敛（grill 会话 4 轮），未实现。
前置文档：[PLUGIN_PROTOCOL_ADAPTERS.md](PLUGIN_PROTOCOL_ADAPTERS.md)、[PLUGIN_RUNTIME_VM.md](PLUGIN_RUNTIME_VM.md)。

## 目标

每次模型调用不再经过插件 QuickJS VM：`serve_invocation → PluginHost::stream_model → Rust 适配器`，全程 Rust。插件 JS 只在目录拉取与资源管理时运行，不在推理热路径上。

决策（grill 已确认）：

1. 完全绕过 `worker.invoke_streaming("provider.invoke", …)`，不是只省 `protocol.stream` 一跳。
2. 所有插件模型调用无条件走旁路；第三方插件的自定义 `provider.invoke` 推理逻辑不再受支持，必须遵守通用旁路契约。
3. 端点与鉴权来自 resource / model 的持久化快照，静态读取，无每调用 JS。
4. `ProtocolStreamInput`（`protocol`, `url`, `model`, `headers`）形状不变，由 Rust 直接构造。
5. JS `provider.invoke` 保留，但只服务非推理方法；内置 Magpie 的推理实现删除。
6. live catalog 拉取与 `native_endpoints` 解析下沉 Rust，Magpie `catalog.ts` 删除。
7. 401/403 → 置 resource `invalid` 由 Rust 直接执行，不走 `apply_invocation_result` JS 结果链。
8. `stream_model` 对外签名不变，内部换实现。
9. 旁路路径不做 `allowed_origins` 插件网络权限检查（resource origin 由用户填表决定）。

## 现状主路径（要被替换的）

```text
serve_invocation (loop_service/inference/mod.rs:960)
└── PluginHost::stream_model (plugins/host/mod.rs:671)
      ├─ parse_model_id → find_entry → find_provider → provider_models(Cached)
      ├─ invocation_resource → ResourceRecord
      ├─ params = { providerId, model, resource }        ← 无 messages/tools/附件
      └─ worker.invoke_streaming("provider.invoke", params, model: Arc<ModelInvocation>)
           └─ QuickJS Magpie provider.invoke (magpie/provider.ts)
                ├─ gatewayData(resource) → origin + apiKey
                ├─ nativeEndpoints(model) → selectProtocol → endpointFor
                └─ context.protocol.stream({protocol, url, model, headers})
                     └─ adapters::stream (vm/natives.rs → plugins/adapters/mod.rs:66)
                          ├─ invocation.model() 借核心请求（不过 JSON 边界）
                          ├─ build_body：openai-chat / openai-responses / anthropic
                          ├─ host.prepare_request（claim CallRecorder + origins 校验）
                          └─ reqwest POST → SSE → ModelEvent → invocation.emit
```

目录拉取现状：`models.list` 经 QuickJS `network.fetch`（magpie/catalog.ts），
`native_endpoints` 由 TS 写进 `ModelDefinition.privateData`，`StoredModel::from_definition` 存入 state store。

## 目标主路径

```text
推理（每 invocation）：
serve_invocation
└── PluginHost::stream_model
      ├─ parse_model_id → find_entry → find_provider → provider_models(Cached)
      ├─ invocation_resource → ResourceRecord（同今天）
      ├─ adapters::direct::plan(&model_snapshot, &record) → DirectStreamParams
      │     = ProtocolStreamInput { protocol, url, model: upstream_id, headers }
      ├─ adapters::direct::run(params, Arc<ModelInvocation>, cancellation, recorder)
      │     ├─ 借核心请求构造请求体（复用 chat/responses/anthropic build_body）
      │     ├─ 自组 reqwest（不走 HostContext；recorder.response_headers 直记）
      │     ├─ SSE → ModelEvent，写回 ProviderStream
      │     └─ 401/403 → 返回 Err，调用方置 resource invalid + 记失败
      └─ yield Start / 事件 / 终态              ← 无 VM、无 worker 帧

目录（每刷新）：
PluginHost::live_models_for_resource
└── adapters::direct::fetch_catalog(origin, &headers)   ← Rust reqwest
      ├─ GET {origin}/v1/models
      ├─ 解析 data/models 数组 → id, displayName, kind 过滤, maxOutputTokens, native_endpoints
      └─ Vec<StoredModel>                                ← 不再有 models.list JS
```

## 通用旁路契约（所有走旁路的插件必须遵守）

### resource `privateData`（用户填表时写入）

```json
{ "origin": "http://host:port", "apiKey": "…", "headers": { "可选": "额外头" } }
```

- `origin`：仅 scheme + host + port，路径与凭证拒绝。
- `apiKey`：进 `authorization: Bearer` 与 `x-api-key` 两个头。
- `headers`：可选，附加鉴权头，不得覆盖核心三个头。

### model `privateData`（Rust 目录拉取时写入）

```json
{ "nativeEndpoints": ["/v1/responses", "/v1/messages"] }
```

协议选择：

| nativeEndpoints 包含 | ProtocolKind | URL |
|---|---|---|
| `/v1/responses` | OpenAiResponses | `{origin}/v1/responses` |
| `/v1/messages` | Anthropic | `{origin}/v1/messages` |
| （否则） | OpenAiChat | `{origin}/v1/chat/completions` |

缺 `nativeEndpoints` 或为空数组时回退 OpenAiChat，让网关翻译未知模型（同今天语义）。

### 目录响应形状（网关 `/v1/models`）

顶层为 `{ "data": [...] }`、`{ "models": [...] }` 或裸数组。每项字段：

| 字段 | 必填 | 说明 |
|---|---|---|
| `id` | 是 | 模型 ID |
| `magpie_label` / `display_name` / `displayName` | 否 | 显示名，三选一，回退 id |
| `kind` | 否 | `image`/`video` 时跳过 |
| `max_output_tokens` / `maxOutputTokens` | 否 | 写进 `StoredModel::max_output_tokens` |
| `native_endpoints` / `nativeEndpoints` | 否 | 写进 `StoredModel::private_data.nativeEndpoints` |

### 契约违规行为

| 违规 | 行为 |
|---|---|
| resource 缺 `origin` 或 `apiKey` | 本次调用失败，resource 置 `invalid`，message 说明缺哪个字段 |
| `origin` 含路径/凭证 | 解析失败，同上 |
| model 缺 `nativeEndpoints` | 回退 openai-chat，不报错 |

## 目录映射

```text
现在（要删除/改造）                       目标
─────────────────────────────────────────────────────────────
magpie/catalog.ts                         删除（Rust 接管）
magpie/provider.ts invoke() + selectProtocol/endpointFor  删除
plugins/host/mod.rs stream_model          内部路径换成 direct
plugins/host/mod.rs list_models           换成 adapters::direct::fetch_catalog
plugins/adapters/mod.rs stream()          保留（第三方兜底或未来用）

新增
─────────────────────────────────────────────────────────────
plugins/adapters/direct.rs               plan() + run() + fetch_catalog() + 解析逻辑
```

## 差异表

| # | 主题 | 现在（JS 路径） | 目标（Rust 旁路） | 原因 |
|---|---|---|---|---|
| 1 | 推理热路径 JS | `provider.invoke` QuickJS 执行 | 完全跳过 | 每次 inference 启/停 VM 是不必要的延迟与复杂度 |
| 2 | 端点/鉴权 | TS 动态计算，每调用一次 | resource `privateData` 静态读取 | 决策已在 resource 保存时完成，调用时无需重新推断 |
| 3 | 协议选择 | TS `selectProtocol`，从 `model.privateData.nativeEndpoints` 读 | Rust `adapters::direct::plan`，同字段 | 逻辑等价，迁 Rust 便于测试 |
| 4 | 目录拉取 | QuickJS `network.fetch` → `models.list` → TS 解析 | Rust reqwest → `fetch_catalog` → `Vec<StoredModel>` | 目录不需要插件 JS；减少 VM 生命周期依赖 |
| 5 | 401 置 invalid | TS 返回 `resource-error` + `patch`；`apply_invocation_result` 写库 | Rust 直接调 `state.apply_patch` | 路径更短；不再依赖 JS 结果对象形状 |
| 6 | `allowed_origins` 检查 | `host.prepare_request` 做网络权限校验 | 旁路跳过 | origin 由用户填表，不需要清单二次确认 |
| 7 | `WorkerRequest.model` 注册 | 注册 `Arc<ModelInvocation>` 供 VM 侧 `readRequest` | 不需要注册，`direct::run` 直接持有 | VM 不再运行，注册环节消失 |
| 8 | `apply_invocation_result` | 读 JS 结果对象（`status`、`patch`）写库 | 只在 401/403 时直接写库 | 旁路无 JS 结果对象 |

## 必须保持的不变量

1. **协议适配器不变**：`adapters::{chat,responses,anthropic}::build_body` 与 SSE 解析不动，只是不再经过 `HostContext`。
2. **CallRecorder 语义不变**：首个请求认领 recorder，观测失败不阻断推理。
3. **resource invalid 语义不变**：401/403 仍置 `invalid`，`invalidate_live_catalogs` 仍在之后调用。
4. **storeid 格式不变**：live 模型 ID 仍为 `{resource_id}/{upstream_id}`，`live_resource_id`/`live_upstream_id` 不改。
5. **非推理 JS 路径不动**：`plugin.call`、`view.render`、表单提交、`models.list` 覆盖（如有）均不受影响。
6. **文案密钥不硬编码**：resource `privateData` 中的 `apiKey` 不出现在日志、UI、测试快照。
7. **测试隔离**：`fetch_catalog` 与 `run` 的测试用假网关（`mockito`/`wiremock`），不读真实 `~/.cursor-byok-next`。

## 测试要求

| 覆盖点 | 位置（计划） |
|---|---|
| `plan()` 协议选择三种：responses / messages / chat | `plugins/adapters/direct.rs` 单元测试 |
| `plan()` 契约违规：缺 origin / 缺 apiKey / origin 含路径 | 同上 |
| `plan()` 缺 `nativeEndpoints` → 回退 chat | 同上 |
| `fetch_catalog()` 解析三种顶层形状（`data`/`models`/裸数组）| 同上，假网关 |
| `fetch_catalog()` kind 过滤（image/video 跳过）| 同上 |
| `fetch_catalog()` native_endpoints 写入 StoredModel | 同上 |
| `run()` → SSE → ModelEvent 完整流（golden fixture）| 复用 `adapters/{chat,responses,anthropic}.rs` golden |
| 401 → resource invalid（端到端）| `PluginHost::stream_model` 集成测试 |
| 旧 `magpie_invocation_marks_resource_invalid_on_http_401` | 迁移到新路径，确保测试仍绿 |
| 旧 `magpie_catalog_through_quickjs` | 替换为 `magpie_catalog_direct_rust` | 

```sh
cargo test -p nsh-app-cursor-byok-next --lib adapters::direct
cargo test -p nsh-app-cursor-byok-next --lib plugins::host::tests
cd apps/desktop && nsh check && nsh test
```

## 实现步骤（建议顺序）

1. **`adapters/direct.rs`**：实现 `plan()`（从 JSON 值读取 origin/apiKey/nativeEndpoints，推导 `ProtocolStreamInput`）和 `fetch_catalog()`（Rust reqwest 拉 `/v1/models` + 解析）。写齐单元测试。
2. **`host/mod.rs::list_models`**：当 provider 是 `ModelSource::Live` 时，改用 `adapters::direct::fetch_catalog` 而非 `worker.invoke("models.list", …)`。
3. **`host/mod.rs::stream_model`**：用 `adapters::direct::plan` + `adapters::direct::run` 替换 `worker.invoke_streaming`；401/403 路径直接调 `state.apply_patch`。
4. **`magpie/catalog.ts`**：删除文件；`magpie/main.ts` 中去掉对应导出。
5. **`magpie/provider.ts`**：删除 `invoke`、`selectProtocol`、`endpointFor`、`protocolName`、`nativeEndpoints`；保留文件骨架供未来非推理方法使用（或整个删掉若无其他用途）。
6. **更新旧测试**：`magpie_invocation_marks_resource_invalid_on_http_401` → 走新 Rust 路径；`magpie_catalog_through_quickjs` → 替换为 `magpie_catalog_direct_rust`。
7. **文档更新**：在 `PLUGIN_PROTOCOL_ADAPTERS.md` 差异表里追加"不变量 1 已被本文档覆盖"的说明（原不变量"协议选择、端点、鉴权头留在 Magpie TS"与本计划矛盾，以本计划为准）。
