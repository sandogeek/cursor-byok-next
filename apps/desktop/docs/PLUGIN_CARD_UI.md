# 移植记录：插件配置页卡片

上游实现：`cursor-byok/apps/desktop/src/features/plugins/PluginManagementPage.tsx` + `.module.scss`，
账号面板 `PluginResourcePanels.tsx` + `.module.scss`。
本移植：`apps/desktop/src/screens/Plugins.tsx`、`src/screens/PluginView.tsx`、`src/ui/Button.tsx`。

范围只有一件事：**把插件页从「一张大 Surface 列出所有插件」改成上游那种等高卡片网格**。
卡片只负责身份、状态、计数、作者和入口；**资源与目录的管理页面由插件自己声明并实现**（`crates/builtin-magpie/ui/App.tsx` 的 `gateways` View，见 [PLUGIN_DECLARATIVE_UI.md](PLUGIN_DECLARATIVE_UI.md) §5.3）。
2026-11-29 起宿主侧不再有添加账号表单、账号管理面板与删除确认弹层，`pluginManifestView.ts` / `ui/Sheet.tsx` 已删除。

## 目录映射

```text
cursor-byok/apps/desktop/src/features/plugins/      apps/desktop/src/
├── PluginManagementPage.tsx      页面 + 卡片网格     ├── screens/Plugins.tsx          页面、卡片网格、PluginCard
│   ├── PluginCards / PluginCard                      │   └── PluginCard               单卡三段布局与卡片菜单
│   ├── RuntimeGate           运行时安装门禁          │       （无对应：VM 内嵌，无需初始化）
│   └── RuntimeProgressModal  下载进度                │       （无对应）
├── PluginManagementPage.module.scss                  ├── （无对应 .scss）
│   ├── .pluginGrid            auto-fill 250px        │   └── style={{ display:"grid", gridTemplateColumns:"repeat(auto-fill, minmax(250px,1fr))" }}
│   ├── .pluginCard            min-height 150, 18px   │   └── class "min-h-[150px] justify-between gap-3 p-4"
│   ├── .stateBadge / ready    状态胶囊               │   └── ui/Surface.tsx StatusBadge
│   ├── .pluginMeta            count + author         │   └── Text ×2 + justify-between 行
│   ├── .cardActions / .moreAction  ml-auto           │   └── 操作行（左侧 flex-1 把「更多」推到行尾）
│   └── .gate / .empty                                 │   └── 空态与错误态 Surface（沿用本仓库写法）
├── PluginResourcePanels.tsx                          ├── （无对应：业务页面在插件自己的 View）
│   ├── PluginAddPanel        Modal 表单              │   └── crates/builtin-magpie/ui/App.tsx「添加上游网关」
│   │   ├── FormMethodCard                              │
│   │   └── OAuthMethodCard   （无对应）               │
│   └── PluginSettingsPanel   Modal fullHeight       │   └── crates/builtin-magpie/ui/App.tsx「已连接网关 + 模型目录」
│       ├── ResourceList / ResourceRow                  │
│       └── ProviderRow / ModelManagementModal          │
└── shared/ui/ActionMenu.tsx                           └── ui/Menu.tsx
```

行数（含空行，不含测试）：上游页面 328 + 195（scss）+ 574 + 237（scss）= 1334；本版 `Plugins.tsx` 633、`PluginView.tsx` 328，插件端 `crates/builtin-magpie/ui/App.tsx` 541。
少掉的部分主要是运行时安装门禁、OAuth 设备码、批量导入/导出、资源 action 卡，见下方差异表；业务表单整体搬进了插件包，用 `plugin.business` 桥接（`PLUGIN_DECLARATIVE_UI.md` §5.3）。
`ui/Button.tsx` 为挤压额外面加了 `min-w-0 shrink` 与 `truncate`。

## 卡片结构（一段对应一个 DOM 行）

```text
┌ card  min-h 150, p-4, justify-between ─────────────────────────────┐
│ [icon 42×42]  Name (14/600)                        [状态胶囊]       │  顶行 items-center gap-3
│               subtitle (provider 显示名 · 连接)                     │
│ 0 个账号 · 0 个模型                                      @author     │  中行 justify-between
│ (runtime 失败时：warning 文案)                                      │
│ [插件 action…] ................................. [更多 ⌄]          │  底行 items-center gap-2（⌄ 是 ui/Icon 的 chevronDown）
└────────────────────────────────────────────────────────────────────┘
```

- 底行左侧只列插件 `ui.actions` 里 `placement:"action"` 且 `visible` 的项（Magpie 是「管理网关…」）；宿主不再自动生成「添加账号 / 账号管理」。
- 如果插件没有声明 action，底行左侧为空，卡片仍然显示身份、状态、计数与「更多」菜单。

- 顶行身份列 `min-w-0 flex-1`，名称与副标题都 `truncate`；右侧徽章列 `shrink-0`。
- 底行 `w-full flex-row gap-2`：左侧 `min-w-0 flex-1 flex-row gap-2` 装所有操作按钮（`flex-1` 把「更多」推到右缘），
  按钮 `shrink`（`ui/Button` 的 `min-w-0 shrink` + 内层 `truncate`），空间不足时按比例收缩而不是溢出卡片；
  「更多」固定 `shrink-0`（对应上游 `.moreAction { margin-left: auto }`）。
- 卡片宽度靠 grid item 的 `w-full`；`min-h-[150px]` + `justify-between` 让三段撑满并让底行贴底，所以同一行卡片等高。

## 差异清单

| # | 主题 | 上游 | nsh 版 | 原因 |
|---|---|---|---|---|
| 1 | 运行时门禁 | 无运行时先卡在 `RuntimeGate`，弹 `RuntimeProgressModal` 下载 Deno | 无门禁：`plugin.runtimeReady` 直接进卡片；未就绪时卡片显示 `状态异常` + `runtimeError` | 本版 VM 内嵌在应用进程（`PLUGIN_RUNTIME_VM.md`），没有可下载/可进度化的安装步骤，失败只能是一个状态 |
| 2 | 「更多」菜单内容 | 批量导入 / 批量导出 / 版本号 | 插件 `placement:"menu"` 的 actions + 「更新插件 · vX」+「卸载」+ 版本号 | 本版没有 `import` / `resource.action` 能力（`PLUGIN_CATALOG.md` 差异 10）；菜单只列真实存在的操作 |
| 3 | 状态胶囊 | `已配置` / `未配置` 两态 + 绿色描边 | 三态：`已配置` / `未配置` / `状态异常` | 存储读失败与 VM 未就绪需要和「没配过」区分；入口交给插件后，卡片不能替插件承诺「有东西可配」 |
| 4 | 业务入口 | 固定「添加账号」「账号管理」两个按钮 | 只有插件 `ui.actions → targetType:"view"` 声明的项；未声明就没有管理入口 | 页面归属插件（`PLUGIN_DECLARATIVE_UI.md` §5.3）。宿主不知道插件的业务形态（纯目录、纯视图、多资源），替它生成按钮只能猜 |
| 5 | 卡片按钮来源 | 无（固定两个按钮） | `plugin.actions` 中 `placement:"action"` 且 `visible` 的项按声明顺序排列 | 上游把插件视图入口写死在页面里；本版 action 由插件声明 |
| 6 | `TruncatedButton` | 单独组件，负责 ellipsis | `ui/Button` 的 `min-w-0 shrink` + `Text truncate` | NSH 只有一个 Button；挤压能力放在组件本身，所有调用点受益，不需要平行组件 |
| 7 | 卡片菜单触发器 | `ActionMenu` 自带按钮 | `ui/Menu` + 自定义 trigger View（`accessibilityLabel="更多操作"`） | `ui/Menu` 只接受 `trigger` 节点；trigger 需要和卡片其他按钮同高同圆角 |
| 8 | 添加 / 管理面板 | `PluginAddPanel` / `PluginSettingsPanel` 两个 `Modal` | 无宿主面板；插件自己的 `gateways` View（`PluginView` + `PluginViewTree`） | 页面归属插件；宿主只提供通用 View 通道、卡片与安全边界，不再维护第二套业务 UI |
| 9 | 删除确认 | `ResourceRow` 内联删除 + `ResourceActionModal` | 插件 View 内的行内确认区（先展开、再移除） | 破坏性操作必须在业务页里紧邻对象；宿主弹层既看不见插件状态，也无法在确认期间禁用插件的其他操作 |
| 10 | 移除后的摘要 | `refresh()` 整个列表 | View 关闭、回到卡片列表时读一次 `plugins.snapshot()` | View 里的变更是插件 VM 发起的；页面打开期间不轮询，返回时一次对齐账号数/模型数/状态 |
| 11 | 资源动作 | `resource.action` 子卡、`ResourceActionModal`、批量导入/导出 | 无；插件在自己的 View 里决定要暴露什么 | 同上游相比能力面收窄：本版只有安装/卸载/更新/命令/视图 |
| 12 | 空态 | `.empty` 虚线卡「还没有安装插件」 | Surface「无法加载 Magpie 插件」+ `runtimeError` + 刷新 | 本版只有内置插件，空态实际含义是「内置插件加载失败」，文案按失败写 |
| 13 | 间距 | 卡片 18px 内边距、12px 卡间距、14px 三段间距 | `p-4`（16）、`gap-3`（12）、`gap-3`（12） | 全部落在 4 的倍数上，和 `SYSTEM_SETTINGS` 的卡片内边距一致；18/14 是本仓库没有的档位 |
| 14 | 安装入口 | 本仓库原为页面底部常驻「从本地包安装插件」Surface（标题 + 路径 Field + 「安装插件…」） | 收进标题栏右侧的「＋ 安装插件」按钮，点击弹出路径 Dialog；校验成功后再弹已有的权限预览确认 | 常驻面板占掉列表底部、且与「更多」菜单里的卸载/更新分裂；安装是页面级动作，放标题栏与 Cursor 页控件同槽位。打开插件 View 时隐藏，避免与无关的 View 抢位置；`installOpen` / 插件 View 目标状态上提到 `Cursor.tsx`（与 `selectedCall` 同一做法），离开插件页即重置 |

## 必须保持的不变量

1. 卡片只读：`PluginCard` 只读 `PluginInfo` 的脱敏字段（显示名、状态、计数、`storageError` / `catalogError`），不持有资源内容，也不缓存业务快照。
2. 文案只走 `t()` / `localized()`：卡片标题、计数、状态、按钮来自 `locales/`；插件自带 displayName 由 `localized()` 在渲染时解析，不在 Rust 边界压平。
3. 一次只有一件事在跑：`busy` 同时禁用安装、卸载、更新与命令 action；`running` 只决定哪一个 action 按钮显示 loading。
4. 卡片不显示插件响应体：`runtimeError` / `storageError` / `catalogError` 都是宿主措辞的文案，措辞见 `PLUGIN_CATALOG.md` 差异 #18–#20。
5. 离开插件页就清 View：`Cursor.tsx` 的 `go()` 在切走时把 `pluginView` / `installOpen` 置空，插件 View 会话随之关闭。
6. 插件 View 声明即入口：没有 `ui.actions → targetType:"view"` 的插件没有管理按钮，也不为 `resources` 自动生成入口。
7. 返回列表必须重读一次 `plugins.snapshot()`：卡片计数与 configured/degraded 状态跟 View 里的真实写入保持一致；页面打开期间不轮询。

## 验证

```sh
cd apps/desktop && nsh check && nsh test          # 327 tests: 326 passed, 0 failed, 1 skipped
nsh test test-fixtures/Visual.test.tsx --target macos
```

`Visual.test.tsx` 在明暗两态截图核对：两列 250px 卡片（含 `@author`、状态胶囊、收缩的按钮行）、
标题栏右侧「＋ 安装插件」按钮与「从本地包安装插件」路径 Dialog、「确认安装此插件？」权限预览、
「管理网关…」打开的插件自带网关页（添加表单 + 已连接网关 + `目录刷新失败…` 的失败提示 + 8 条模型、
滚动后核对滚动条贴在右缘）、行内删除确认区与取消后的回退，以及返回后卡片摘要（`1 个账号 · 13 个模型`）。
`App.test.tsx` 覆盖卡片三态与声明入口（`插件卡片按状态显示胶囊、计数、作者与声明入口`）、
卡片方向键入口与密钥不外泄（`插件页按声明动作打开网关视图，卡片不含密钥`）、
未声明视图的插件没有管理入口（`未声明视图的插件没有管理入口`）、
返回列表重读一次摘要（`返回卡片列表时重新读取一次插件摘要`）、
安装入口在标题栏且打开插件 View 时隐藏、空态、加载失败重试、存储异常降级、卸载菜单与视图进出。
视觉夹具额外放了第二个没有 View 声明的插件，用来核对「无声明即无入口」。

## 已知限制

- 卡片图标未做 `objectFit: contain` 之外的处理；上游图标是内联 SVG 数据 URL，本版是 `Image` + `fadeDuration={0}`（避免每次 snapshot 刷新闪烁）。
- 卡片不显示模型名预览（上游也没有）；模型名在插件自己的 `gateways` View 里看。