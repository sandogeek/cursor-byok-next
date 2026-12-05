# 移植记录：插件模型目录（Magpie）

上游实现：`cursor-byok/server/src/plugin/` + `server/plugins/build-in/magpie/`。
本移植：`apps/desktop/src/plugins/` + `crates/builtin-magpie/` + `src/screens/Plugins.tsx`。

范围只有一件事：**让 Magpie 网关的实时模型目录出现在本应用的插件配置页**。不接入 Cursor `AvailableModels` / `GetUsableModels`，不实现 `provider.invoke` 调用，不在核心 UI 内置通用模型增删改。

## 目录映射

```text
cursor-byok/server/src/plugin/              apps/desktop/src/plugins/
├── registry.rs     插件能力编排              ├── host.rs           生命周期、资源操作与 VM 复用
├── catalog.rs      扫描 plugin.json          ├── catalog.rs        只加载内置 Magpie
├── definition.rs   Deno 收集 descriptor      ├── vm/collect.rs    独立 QuickJS VM 收集 descriptor
├── worker.rs       Deno JSONL IPC            ├── worker.rs        QuickJS session JSON，按 VM 管理调用
│                                             ├── host_calls.rs    worker 可用的能力：fetch / stream / readRequest / 协议适配器
│                                             ├── catalog_cache.rs live 目录的 TTL 缓存与失效
├── state.rs        资源与 snapshot 目录      ├── state.rs         资源记录与持久化
├── data.rs         原子 JSON 文件            ├── data.rs          原子 JSON 文件
├── origin.rs       origin 校验               ├── origin.rs        origin 校验
├── descriptor.rs   稳定 ID / 投影            ├── descriptor.rs    稳定 ID / 投影
├── manifest.rs     plugin.json               ├── manifest.rs      plugin.json
├── protocol.rs     JSONL 消息                ├── protocol.rs      JSONL 消息
├── builtin.rs      预装内置插件              ├── catalog/install.rs 随附 `.byokplugin` 播种到安装目录
└── sdk/            Deno import map           └── sdk/             QuickJS 静态模块映射（oxc 编进二进制）
    ├── plugin.ts / model.ts / resource.ts
    ├── collect.ts / worker.ts
    （`:protocol/*` 已删除，见 PLUGIN_PROTOCOL_ADAPTERS.md）

cursor-byok/server/plugins/build-in/magpie/ crates/builtin-magpie/
├── plugin.json / magpie/*.ts / ui/App.tsx    打包为 `.byokplugin`，首次启动解包到数据目录
└── magpie_test.ts                            生产解析与表单由 QuickJS 集成测试覆盖
```

按 `wc -l` 统计，含测试和空行、不含生成代码：Rust 宿主（不含 adapters）约 5000 行，协议适配器约 2892 行，Magpie 插件 TS 312 行，SDK 核心/worker TS 787 行。nsh 侧由 `src/screens/Plugins.tsx`（卡片）与 Magpie 自己声明的 `gateways` View（资源与目录页面，`crates/builtin-magpie/ui/App.tsx`）组成：管理页面归插件，宿主只渲染声明式树并通过 `plugin.business` 暴露限定的业务方法（`PLUGIN_DECLARATIVE_UI.md` §5.3）。`PluginHost` 的 native 导出仍是后续签名包可复用的边界。协议转发见 `PLUGIN_PROTOCOL_ADAPTERS.md`。

## 本步边界

- Rust 拥有资源凭证、live 目录缓存、worker 生命周期；TSX 只镜像 `PluginHost.snapshot()`。
- Magpie `catalog: "live"`：目录不落盘，按资源短缓存 `models.list`。缓存同时保留旧模型与最近一次刷新错误；资源变更仅失效对应条目。
- 首期只执行随应用分发的 Magpie，不扫描任意第三方插件。QuickJS VM 不提供文件/进程/环境网络能力；origin 权限检查由 Rust SDK 网络接口统一执行。
- 连接表单属于插件自有资源配置，不是核心模型 CRUD；表单由插件在自己的 `gateways` View 里实现，宿主只提供 `plugin.business` 桥。
- Cursor picker 与 local loop 在后续步骤接入：见 `LOCAL_LOOP.md`。本步只保证目录页能列出 Magpie 模型。

## 差异清单

| # | 主题 | 上游 | nsh 版 | 原因 |
|---|---|---|---|---|
| 1 | 运行时 | Deno 子进程 | 进程内独立 QuickJS VM / 插件线程 | 无外部运行时依赖，能力只经 Rust native 边界 |
| 2 | UI 交付 | React 插件页渲染在宿主 TSX | 插件声明 `gateways` View 并自带业务 UI；宿主 `Plugins.tsx` 只有卡片，`PluginView` 渲染插件发来的声明式树 | 页面归属插件；宿主不再维护第二套资源/目录表单，入口由 manifest 决定 |
| 3 | 能力范围 | `models.list` + `provider.invoke` + OAuth/import | form 添加、present、remove、`models.list`、invoke | invoke 接到 `LOCAL_LOOP.md`；协议适配器见 `PLUGIN_PROTOCOL_ADAPTERS.md` |
| 4 | 模型广告 | 追加到 Cursor AvailableModels | 本步只在插件页展示 | 广告接到 `LOCAL_LOOP.md` |
| 5 | 运行时安装 | 下载/校验 Deno | 无外部运行时；Magpie 以 `.byokplugin` 播种到安装目录 | 引擎静态链接；插件包落盘，SDK 模块在构建期编译内嵌 |
| 6 | SDK 协议 helper | Deno import map 含 openai/anthropic | 已删除；`context.protocol.stream` 走 Rust 适配器 | 见 `PLUGIN_PROTOCOL_ADAPTERS.md` |
| 7 | 内置插件加载 | 从安装目录发现插件 | 随附包播种后按安装目录加载；SDK 仍是静态模块表 | Magpie 源码与 UI bundle 在包内，不把 Magpie TS 静态嵌入 worker；SDK specifier 只走表 |
| 8 | 失败反馈 | 通用插件错误 | 按资源保留旧目录和失败信息；存储读失败单独提示；错误文案由宿主措辞，不回显网关响应体 | 让用户区分离线、未配置与本地存储故障；措辞只有一份，见 #18 |
| 9 | 插件源类型检查 | 桌面端单独 `tsconfig.node.json`，`include: ["plugins/**/*.ts"]` | 应用 `tsconfig.json` 纳入 `plugins/**` 并映射五个 SDK specifier（含 `:host`） | NSH 应用只有一份 tsconfig；插件源不再落在任何 TS 工程外，编辑器与 `tsc` 才能解析 `cursor-byok-next:*` |
| 10 | `import` / `actions` 能力 | 资源定义携带导入与动作描述，SDK worker 有 `import.parse` / `resource.action` | 三处一起删除：`ResourceDefinition` 字段、`sdk/plugin.ts` 的 `__descriptor` 输出、`sdk/worker.ts` 的两个 method | beta 不做向后兼容：宿主没有执行路径，保留类型与字段只会让插件以为导入和动作可用。重新移植时按 `resource.ts`/`plugin.ts`/`worker.ts`/`descriptor.rs` 四层一起补 |
| 11 | 宿主能力与进程隔离 | `registry.rs` 兼办进程管理与 SDK 能力 | `worker.rs` 只管 VM 会话与 JSON 帧，能力在 `host_calls.rs`；live 目录缓存在 `catalog_cache.rs` | 进程传输不应决定插件权限：越权检查集中在 `host_calls.rs`，改权限只改一处；`worker.rs` 从 1760 行降到 ~1240 行，缓存单测不需要起 VM |
| 12 | catalog 与表单字段类型 | `catalog` / `methodType` / `fieldType` 是自由字符串，校验时手写 `matches!` | `CatalogMode`、`AddMethodKind`、`FormFieldKind` 枚举，serde 按 `snake_case` 解析，未知值在反序列化时就失败 | 插件声明里只有这三种取值；枚举让“不在列表里”变成解析错误，不用在每个使用点重复校验。边界仍输出字符串，插件协议不变 |
| 13 | 资源的读改写 | `upsert` / `patch` / `remove` 各自 `load` → 改 → `save` | 三者走 `PluginDataStore::mutate`，整个读改写是一次按 `(plugin, key)` 的临界区 | 并发补丁原本会互相覆盖：后面读到的还是补丁前的快照。锁仍按 key 而不是按插件，两个资源互不阻塞 |
| 14 | 写入锁的所有权 | 写文件在持锁的 async 任务里完成 | 锁的 `OwnedMutexGuard` 移进 `spawn_blocking`，写盘结束后才释放 | 调用方 future 被取消会在写盘完成前丢锁，下一次读到旧值；锁必须与真实写入同生命周期 |
| 15 | 写入时的文件权限 | 依赖 OS 默认 | `TemporaryFile` + `create_new` + 显式 mode；未指定 mode 的写保留原文件权限 | 秘密文件（`ca.key`）在 0600 上重写不能变成 0644，也不能因为一次写入失败留下半个临时文件 |
| 16 | 敏感数据与 `Debug` | `ResourceRecord` / `ResourceDraft` / `ResourcePatch` / `StoredModel` 派生 `Debug` | 手写 `Debug`，`private_data` 打印 `[REDACTED]`（补丁未设置时打印 `<unchanged>`） | 私有数据就是网关密钥；`{:?}` 会出现在日志、断言失败和调试器里 |
| 17 | provider 的模型来源 | `hasModels` + `catalog` + `resourceType` 三个可冲突字段 | 校验后转成 `ValidatedProvider { models: ModelSource }`，`None` / `Snapshot { resource_type }` / `Live { resource_type }` | 原始 JSON 形状不变，但宿主只读 `ValidatedProvider`：`Live` 必然带资源类型，`Snapshot` 的绑定是可选的，编译器替每个调用点记住这条约束 |
| 18 | 目录失败由谁判断、由谁措辞 | Magpie `catalog.ts` 请求 `/v1/models` 并自行判非 2xx；宿主只需要把插件抛出的错误字符串转给 UI | 宿主不再识别「`providerType == "magpie"`」或「`GET /v1/models`」：`host_calls::fetch` / `stream_open` 对**每次**响应只记 `observed_status`，正文原样交回插件；插件自行判断哪次请求是目录发现、响应是否有效，并只回一个 `error` 句子 | 原先按品牌与 URL 分派，导致两个后果：插件只改目录路径（如 `/models`）就落回通用「插件调用失败」，另一个实现同一 `models.list` 契约的插件却拿不到相同语义。判断在插件、措辞在宿主，换网关路径不需要改 Rust |
| 19 | 失败文案的优先级 | 直接展示 worker 错误字符串 | `InvocationState::failure(detail)`：宿主亲见的传输/策略失败 → 亲见的 `3xx..5xx`（`plugin.error.http_status`）→ 亲见的 `2xx`（`plugin.error.invalid_response`）→ 插件自述（须过 `safe_detail`：单行、≤160 字符、不含 `/ \ @ { } < > \| ` 与引号、无超 48 字符的整词）→ `plugin.error.failed` | 保留宿主对状态、超时与脱敏的所有权（不把任意插件字符串直接上屏），同时让插件在宿主确实没观察到任何事实时仍能说清楚原因 |
| 20 | 文案位置 | 拆字符串在 Rust 中 | `locales/{en-US,zh-CN}.yml` 的 `plugin.error.*`（`failed` / `http_status` / `invalid_response` / `network_*` / `response_too_large` / `access_denied`），Rust 走 `super::text` / `text_args` | 遵守不变量 10：用户可见文案只在 `locales/`；`invalid_response` 与 `failed` 刻意写成 provider 中性措辞，任何插件都适用 |
| 21 | 删除资源的撤销钩子 | `delete_resource` 在 `can_remove` 时先跑 `resource.remove`，失败只记日志，随后删本地记录；桌面端 `ResourceRow` 始终显示「删除」 | 同上游：钩子先跑、失败不阻塞本地删除。插件 View 不再用 `canRemove` 隐藏移除按钮，已连接网关始终可移除 | `canRemove` 只表示「插件声明了上游撤销」，不表示「本地记录可删」。Magpie 的网关是本地配置、没有上游撤销，旧 View 把 `canRemove === false` 当成不可删除，界面上就没有移除入口；宿主这次补上钩子调用，Magpie 0.4.2 去掉视图里的错误判断 |

## 必须保持的不变量

1. 凭证只出现在 Rust 私有资源存储和对应 worker 调用里；`PluginResourceView` / `PluginBusinessSnapshot` / 日志 / 测试快照不含 API key。
2. Magpie URL 只保留 origin；拒绝凭证、非 http(s)。
3. live catalog 按 `(plugin, provider, resource)` 缓存，TTL 15s；资源变更使缓存失效。缓存实现在 `catalog_cache.rs`，`host.rs` 只决定何时读、何时强制刷新。
4. 稳定模型 ID：`plugin:<plugin>/<provider>/<resource>/<upstream>`；发给 Magpie 的是裸上游 ID。
5. 目录刷新失败时保留旧缓存；无缓存则向 UI 报告错误，不抛给 Cursor。
6. 测试使用临时目录，不读真实 `~/.cursor-byok-next` 或真实 Magpie。
7. 不改 Cursor 代理白名单，不写 Cursor 文件。
8. origin 授权只覆盖当前 worker 请求；结果、取消、超时、停止和 VM 退出都会回收授权。目录失败的文案：宿主只报告自己观察到的传输/策略失败与 HTTP 状态；插件的自述只有「宿主什么都没观察到」且通过 `safe_detail` 脱敏检查时才会保留，网关响应体与密钥永不上屏。
9. 宿主不按 provider 品牌或请求 URL 识别目录发现：`observed_status` 对每次响应都记，正文原样交回；判断哪次请求代表目录、响应是否有效是插件的职责。

## 验证

无需外部运行时。`magpie_catalog_through_quickjs` 使用临时数据目录、实际 QuickJS collector/worker 和两个本地假网关，覆盖添加、去重与媒体过滤、稳定 ID、HTTP 503 回退与脱敏、按资源失效、移除及损坏存储。`a_non_magpie_plugin_gets_the_hosts_status_wording_for_its_own_catalog_path` 用另一个插件从 `/models` 与 `/api/gateway/v1/models` 两个自选路径取目录、网关一律 500：断言两份错误文案都落到同一句 `plugin.error.http_status (status=500)`，且不含密钥或响应体，证明换路径不需要改 Rust。`deleting_a_resource_runs_the_plugins_revoke_hook_and_deletes_anyway` 让同一插件的 `remove` 钩子先请求 `/revoked`（上游 500）：断言钩子确实被调用、失败后本地记录仍然删除。`magpie_bundled_release_ui_offers_removal_without_a_revoke_hook` 验证 `canRemove: false` 的 Magpie 网关行仍渲染「移除」。`invocation.rs` 单测另固定文案优先级与 `safe_detail` 的脱敏边界。NSH 交互测试另覆盖插件加载失败重试和存储异常。

```sh
cargo test -p nsh-app-cursor-byok-next
cd apps/desktop && nsh check && nsh test
nsh test test-fixtures/Visual.test.tsx --target macos
```

运行时编译、native 能力与停止边界完整说明见 [PLUGIN_RUNTIME_VM.md](PLUGIN_RUNTIME_VM.md)。旧迁移统计仅为历史记录。
