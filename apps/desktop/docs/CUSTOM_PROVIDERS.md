# 自定义供应商（Standalone Custom Providers）

参考界面：Magpie「模型 / 供应商」主列表与自定义供应商详情页；架构上完全独立于 QuickJS 插件宿主与 `.byokplugin` 包目录，由原生 Rust 存储与共享协议适配器直接驱动。

## 模块结构

```text
apps/desktop/src/
├── storage/
│   ├── mod.rs                # 原生共享原子写边界（供 providers/plugins/harness/calls 等复用）
│   └── atomic.rs             # temp + rename 原子落盘（含 write_with_mode）
├── model/
│   ├── mod.rs                # CatalogModel 统一模型目录描述符与调度元信息
│   └── id.rs                 # CUSTOM_MODEL_ID_PREFIX ("custom:") 与 ADAPTER_ID_PREFIX ("plugin:")
├── providers/
│   ├── mod.rs                # 对外入口：shared_store() / stream_model() / Bridge 类型重导出
│   ├── store.rs              # Store：providers.json 持久化、多密钥轮询、脱敏快照、CRUD
│   ├── client.rs             # resolve_endpoint / resolve_models_url / auth_headers / stream_model
│   ├── fetch.rs              # GET /models 拉取与有界 JSON 解析（4 MiB / 30s）
│   ├── detect.rs             # 添加表单的协议探测：最小请求问 Chat / Responses / Anthropic
│   ├── bridge.rs             # #[class] Providers 异步桥接（仅暴露脱敏视图）
│   └── adapters/             # 原先 plugins/adapters/* 下沉后的共享协议适配器
│       ├── mod.rs            # ProtocolKind + PreparedBody + prepare_stream_request / execute_stream
│       ├── openai_chat.rs    # OpenAI Chat Completions 流式适配器
│       ├── openai_responses.rs # OpenAI Responses 流式适配器
│       └── anthropic.rs      # Anthropic Messages 流式适配器
└── screens/
    ├── Providers.tsx         # 供应商列表页（搜索/打码工具栏、启用列表、可折叠已关闭区）
    ├── ProviderAddDialog.tsx # Magpie 式添加表单：两列、协议芯片、检测协议、字母图标、获取模型
    ├── providerForm.ts       # Base URL 按协议改写、模型 ID 拆分
    └── ProviderDetail.tsx    # 供应商详情页（基本信息、多密钥轮询、拉取与手动管理模型）
```

同时已接入以下宿主模块：

- `src/backend/{mod.rs,catalog.rs}`：合并已启用自定义供应商（且至少有一个已启用密钥与已启用模型）到 `available_models()`。
- `src/loop_service/inference/mod.rs`：根据 `custom:` 前缀把本地循环推理分发到 `providers::stream_model`。
- `src/calls/mod.rs`：按 `custom://<provider>` 记录自定义供应商调用，保持 `CallRecorder` 与凭据脱敏链路一致。

## 与 Magpie 供应商系统的对照与差异

| 维度 | Magpie 原版对照 | Cursor-BYOK-Next 实现 | 原因 |
|---|---|---|---|
| 宿主归属 | 通过插件网关与套餐视图统一展示 | 独立 Rust `ProviderStore` 与 `Providers` 页面，与 `Plugins` 解耦 | 本阶段优先落地纯自定义供应商，避免与插件 VM 状态耦合 |
| 协议适配 | 插件 JS 侧或独立适配器处理 | 共享 `providers/adapters/` 原生适配器（`openai-chat` / `openai-responses` / `anthropic`） | 与插件复用同一套请求编码、SSE 解析与敏感头过滤，消除重复逻辑 |
| 协议选择 | 供应商协议选择 | 供应商默认协议 + 可选单模型协议覆盖（`protocol: Option<ProtocolKind>`） | 同一兼容网关常混合路由 OpenAI 与 Claude 系列模型 |
| 密钥管理 | 多密钥管理与列表页「账号打码」切换 | 每供应商维护多个密钥（备注 / 启停 / 轮询索引），`账号打码` 控制列表与详情脱敏显示 | 支持多 key 负载均衡，同时保护录屏或共享屏幕时的片段预览 |
| 模型目录 | 同步 `/models`、手动配置 | `GET /models` 拉取 + 搜索多选弹窗 + 手动新增/编辑（显示名、协议覆盖、图片、最大输出 Token） | 同时兼容提供标准 `/models` 与仅文档给出模型 ID 的上游 |
| 添加表单 | 两列编辑器：协议芯片、检测协议、字母图标、逗号分隔模型；framed sheet 给标题栏 / 字段区 / 按钮栏划定高度，字段区滚动；有未保存输入时 Cancel / Escape / 点遮罩先问 Discard | 同布局（不含高级 / 更多端点分组）；`Dialog size="xl"` 用 `h-[640px] max-h-screen` 给 NSH `Scroll` 一块确定高度（`flex-1 min-h-0` 在 shrink-to-fit 的弹层里会塌成 0，只剩标题和按钮）；协议只有 Chat / Responses / Anthropic（无 Gemini、System One）；图标只做字母块（不存图）；名称 / Base URL / 密钥 / 模型 / 试用模型任一有内容时，关闭前弹出放弃确认（空表单直接关） | 本阶段适配器没有 Gemini / System One；图标持久化会改 `providers.json` 形状，留给有真实调用需求时再加；高级与多端点预览无实际调用价值，直接去掉以减少噪声；NSH 的 `closeOnEscape` / `closeOnBackdropPress` 必须在 dirty 时预先关掉，handler 不能否决已发生的关闭 |
| 协议探测 | `Detect APIs` 对每个协议发最小请求 | `providers.detectProtocols` / `detectModels`，12s 超时，最多 8 个模型 | 添加时就能知道中转站讲哪种协议，不必先保存再试 |
| 未保存就拉模型 | 添加表单 `Fetch models` 用当前 URL+密钥问 `/models` | `providers.previewModels`，保存前不写盘；拉取后以芯片展示候选模型，带实时「已选 n / all」计数与「全选 / 全不选」按钮 | 与 Magpie 一样：先挑模型再添加；一键全选 / 全不选避免逐个点选 |
| 余额查询与批量模式 | 行内显示余额、工具栏「选择」批量编辑 | v1 暂不包含余额查询与批量选择模式 | 先收敛核心配置、多密钥轮询与 Cursor 端到端推理闭环 |

## 关键不变量

1. **凭据原子持久化与 `0o600` 权限**：自定义供应商配置落盘到 `~/.cursor-byok-next/providers.json`，经 `storage::write_with_mode(..., 0o600)` 临时文件写入后原子替换；文件大小上限 16 MiB。
2. **明文密钥不跨边界**：
   - `ProviderKeyRecord` 手写脱敏 `Debug`（不打印 `secret` 明文）。
   - `#[class] Providers` 返回的 `ProviderKeyView` 仅含 `maskedSecret`（不超过 8 个字符返回 `••••`，否则为前 4 + `…` + 后 4 个字符）；TSX 列表开启「账号打码」时进一步统一显示 `••••••`。
   - `stream_model` 通过 `CallRecorder` 与 `is_sensitive_header` 过滤 `authorization` / `x-api-key` 等敏感请求头。
3. **仅「三者同时启用」才暴露给 Cursor**：只有当供应商本身 `enabled`、至少存在一个 `enabled` 密钥且模型本身 `enabled` 时，模型才进入 `CatalogModel` 目录与 Cursor 模型选择器，模型 ID 规范为 `custom:<provider_id>/<upstream_model_id>`。
4. **多密钥轮询**：每个供应商维护独立的原子/锁内轮询游标，在当前所有 `enabled` 的密钥之间循环选取；没有可用密钥时拒绝进入选择器并在推理前显式报错。
5. **URL 与 `/models` 推导规则**：
   - 推理端点（`resolve_endpoint`）：若 `base_url` 已以协议后缀（`/chat/completions`、`/responses`、`/messages`）结尾则直接使用；若路径为空则自动补 `/v1<suffix>`，否则拼接 `<suffix>`。
   - 模型目录（`resolve_models_url`）：若已以 `/models` 结尾则直接使用；若以已知协议后缀结尾则替换为 `/models`；若路径为空则补 `/v1/models`，否则拼接 `/models`。
   - 对环回地址（`localhost` / loopback IP）禁用环境代理（`no_proxy`），并统一禁止自动 HTTP 重定向以免泄露认证头；拉取 `/models` 限制 30 秒超时与 4 MiB 响应体积上限。

## 验证命令

```sh
cargo fmt --all
cargo clippy --workspace --all-targets --all-features -- -D warnings
deslop-please --all-features
cargo test --workspace

cd apps/desktop
nsh check
nsh test
```
