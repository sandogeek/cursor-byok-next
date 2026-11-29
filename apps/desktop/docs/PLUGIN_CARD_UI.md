# 移植记录：插件配置页卡片

上游实现：`cursor-byok/apps/desktop/src/features/plugins/PluginManagementPage.tsx` + `.module.scss`，
账号面板 `PluginResourcePanels.tsx` + `.module.scss`。
本移植：`apps/desktop/src/screens/Plugins.tsx`、`src/screens/pluginManifestView.ts`、`src/ui/Sheet.tsx`、`src/ui/Button.tsx`。

范围只有一件事：**把插件页从「一张大 Surface 列出所有插件」改成上游那种等高卡片网格**，
卡片的「添加账号 / 账号管理 / 更多」各自打开独立的表单与目录面板。插件能力本身（资源、目录、命令、视图）不在此步改动。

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
├── PluginResourcePanels.tsx                          ├── screens/pluginManifestView.ts
│   ├── PluginAddPanel        Modal 表单              │   ├── buildManifestFormTree    → ui/Dialog「添加 %{name} 账号」
│   │   ├── FormMethodCard                              │   │
│   │   └── OAuthMethodCard   （无对应）               │   │
│   └── PluginSettingsPanel   Modal fullHeight       │   └── buildManifestCatalogTree → ui/Sheet「%{name} 账号管理」
│       ├── ResourceList / ResourceRow                  │
│       └── ProviderRow / ModelManagementModal          │
└── shared/ui/ActionMenu.tsx                           └── ui/Menu.tsx
```

行数（含空行，不含测试）：上游页面 328 + 195（scss）+ 574 + 237（scss）= 1334；
本版 `Plugins.tsx` 807、`pluginManifestView.ts` 399、`ui/Sheet.tsx` 48。少掉的部分主要是运行时安装门禁、
OAuth 设备码、批量导入/导出、资源 action 卡，见下方差异表。`ui/Button.tsx` 为挤压额外面加了 `min-w-0 shrink` 与 `truncate`。

## 卡片结构（一段对应一个 DOM 行）

```text
┌ card  min-h 150, p-4, justify-between ─────────────────────────────┐
│ [icon 42×42]  Name (14/600)                        [状态胶囊]       │  顶行 items-center gap-3
│               subtitle (provider 显示名 · 连接)                     │
│ 0 个账号 · 0 个模型                                      @author     │  中行 justify-between
│ (runtime 失败时：warning 文案)                                      │
│ [添加账号][账号管理][插件 action…] ............... [更多 ⌄]          │  底行 items-center gap-2（⌄ 是 ui/Icon 的 chevronDown）
└────────────────────────────────────────────────────────────────────┘
```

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
| 3 | 状态胶囊 | `已配置` / `未配置` 两态 + 绿色描边 | 三态：`已配置` / `未配置` / `状态异常` | 存储读失败与 VM 未就绪需要和「没配过」区分，否则用户会去点一个永远失败的「添加账号」 |
| 4 | 「添加账号」入口 | 每张卡都有 | 只有 `resources[].add.length > 0` 才出现 | 不同插件资源形态不同（仅视图、仅目录）；没有 add method 时按钮只会弹空表单 |
| 5 | 「账号管理」入口 | 仅 `configured` | `configured` / 有资源 / `storageError` 任一成立 | 存储坏了也要能进去看错误并重试读取，否则用户只能删数据目录 |
| 6 | 卡片按钮来源 | 无（固定两个按钮） | `plugin.actions` 中 `placement:"action"` 且 `visible` 的项追加在「账号管理」之后 | 上游把插件视图入口写死在页面里；本版 action 由插件声明（`PLUGIN_DECLARATIVE_UI.md`） |
| 7 | `TruncatedButton` | 单独组件，负责 ellipsis | `ui/Button` 的 `min-w-0 shrink` + `Text truncate` | NSH 只有一个 Button；挤压能力放在组件本身，所有调用点受益，不需要平行组件 |
| 8 | 卡片菜单触发器 | `ActionMenu` 自带按钮 | `ui/Menu` + 自定义 trigger View（`accessibilityLabel="更多操作"`） | `ui/Menu` 只接受 `trigger` 节点；trigger 需要和卡片其他按钮同高同圆角 |
| 9 | 添加账号容器 | `Modal fullHeight`，表单是本地 `useState` | `ui/Dialog`（无 confirm 按钮）+ 宿主生成的 `ViewNode` 表单 | Dialog 本身就管焦点与 Escape；表单走 `pluginManifestView.ts`，与插件自绘 UI 共用渲染器与校验 |
| 10 | 帐号管理容器 | `Modal fullHeight` 滚动整页 | `ui/Sheet`（右侧 440pt，`side="right"`） | 目录可能很长（几十个模型）；右侧面板保留卡片上下文，且不需要在页面里再叠一层卡 |
| 10a | 面板内边距 | `.modalBody { padding: 20px }`，滚动条随 body 内缩 | 面板 `p-0`：标题区 `px-5 pt-5 pb-3`，滚动内容 `px-5 pb-5`，滚动视图本身无 padding | 滚动条属于滚动区，必须贴在面板右缘；padding 放在内容上，否则滚动条会被拉到面板中间遮住卡片 |
| 11 | 资源动作 | `resource.action` 子卡、`ResourceActionModal`、批量导入/导出 | 无；只剩「移除」和「重试读取」 | 同差异 2：能力不在本版范围内 |
| 12 | 空态 | `.empty` 虚线卡「还没有安装插件」 | Surface「无法加载 Magpie 插件」+ `runtimeError` + 刷新 | 本版只有内置插件，空态实际含义是「内置插件加载失败」，文案按失败写 |
| 13 | 间距 | 卡片 18px 内边距、12px 卡间距、14px 三段间距 | `p-4`（16）、`gap-3`（12）、`gap-3`（12） | 全部落在 4 的倍数上，和 `SYSTEM_SETTINGS` 的卡片内边距一致；18/14 是本仓库没有的档位 |
| 14 | 安装入口 | 本仓库原为页面底部常驻「从本地包安装插件」Surface（标题 + 路径 Field + 「安装插件…」） | 收进标题栏右侧的「＋ 安装插件」按钮，点击弹出路径 Dialog；校验成功后再弹已有的权限预览确认 | 常驻面板占掉列表底部、且与「更多」菜单里的卸载/更新分裂；安装是页面级动作，放标题栏与 Cursor 页控件同槽位。打开插件 View 时隐藏，避免与无关的 View 抢位置；`installOpen` / 插件 View 目标状态上提到 `Cursor.tsx`（与 `selectedCall` 同一做法），离开插件页即重置 |

## 必须保持的不变量

1. 凭证不出 Rust：卡片与两个面板只读 `PluginInfo`，`PluginResourceView` 不含 API key；「添加账号」表单把 secret 字段原样交给 `submitForm`，不落 signal 之外的任何地方。
2. 文案只走 `t()` / `localized()`：卡片标题、计数、状态、按钮来自 `locales/`；插件自带 displayName 由 `localized()` 在渲染时解析，不在 Rust 边界压平。
3. `addTarget` / `manageTarget` 存 **插件 id**，不存插件对象：`state.mutate()` 换掉 snapshot 后面板不会指向旧对象。
4. 关闭面板只清 signal：`submitResource` 成功后才 `addTarget.set(null)`；失败时保留弹窗与输入，错误显示在弹窗内。
5. 一次只有一件事在跑：`busy` 同时禁用卡片按钮、菜单项、表单与「刷新目录」；`activeManifestAction` 只决定哪一个按钮显示 loading。
6. 卡片不显示插件响应体：`runtimeError` / `storageError` / `catalogError` 都是宿主观察到的错误文案。
7. overlay 计数：`Dialog` / `Sheet` 打开时 `beginHostOverlay()`，关闭后释放，`Escape` 关的是最上层。
8. `ui/Sheet` 面板本身不留内边距（`p-0`），内边距放在标题与滚动内容上：滚动条必须落在面板右缘，被 `p-5` 挤到面板中间会压住右侧卡片。

## 验证

```sh
cd apps/desktop && nsh check && nsh test          # 325 tests: 324 passed, 0 failed, 1 skipped
nsh test App.test.tsx                             # 44 tests
nsh test test-fixtures/Visual.test.tsx --target macos
```

`Visual.test.tsx` 在明暗两态截图核对：两列 250px 卡片（含 `@author`、状态胶囊、收缩的按钮行）、
标题栏右侧「＋ 安装插件」按钮与「从本地包安装插件」路径 Dialog、「确认安装此插件？」权限预览、
「添加账号」Dialog（标题 + 分组标题 + 字段 + 保存连接 + 关闭）、「账号管理」Sheet 的两态：已配置（网关 + 13 个模型的目录，
滚动后核对其滚动条贴在面板右缘、不压在卡片上）与存储异常（错误文案 + 重试）。
`App.test.tsx` 覆盖卡片三态与入口可见性（`插件卡片按状态显示胶囊、计数、作者与入口`）、安装入口在标题栏且打开插件 View 时隐藏（`安装插件入口在标题栏，打开插件视图时隐藏`）、空态、加载失败重试（含空态里的第二个安装入口）、
存储异常、目录刷新进行中、卸载菜单与视图进出。视觉夹具额外放了第二个「已配置」插件，用来核对两列等宽等高与行尾对齐。

## 已知限制

- 卡片图标未做 `objectFit: contain` 之外的处理；上游图标是内联 SVG 数据 URL，本版是 `Image` + `fadeDuration={0}`（避免每次 snapshot 刷新闪烁）。
- 卡片不显示模型名预览（上游也没有）；模型仍在「账号管理」里看。