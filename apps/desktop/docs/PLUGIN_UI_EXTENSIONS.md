# 插件界面扩展：卡片动作与动态 NSH 页面

状态：**设计稿**。界面扩展机制已从「WebView + 包内网页」切换为「动态加载预编译的 NSH 页面」；带「待验证」标记的条目依赖 NSH 跨平台嵌入能力与进程内 `ui_sets` 隔离，尚未在本仓库实测。

## 1. 目标与非目标

| 范围 | 内容 |
| --- | --- |
| 目标 | Magpie 与本地安装的第三方插件走同一条运行时加载路径、同一组界面接口；任何插件都无需重编或重启应用即可安装；插件自定义页面使用 NSH TSX 预编译产物，由宿主在独立沙箱 NSH 引擎中动态渲染 |
| 非目标 | 插件市场、URL 安装、插件新增一级导航、版本历史与回滚、运行时直接编译未预处理的 `.tsx` 源码、加载远程页面、插件与宿主共享组件树或信号状态 |

两种界面扩展机制：

1. **宿主渲染扩展点**：插件只**声明**自己卡片上的按钮与「更多」菜单项，宿主 TSX 统一绘制。
2. **自定义 View（动态 NSH 页面）**：插件提供 `nsh build` / `nsh publish` 预编译的 NSH UI bundle 与静态资源；宿主在独立 NSH 引擎与 QuickJS VM 中动态加载，通过受限的 `HostChannel`（`nsh/host`）与插件后台通信。

## 2. 现状对照

| 位置 | 现在 | 本次变化 |
| --- | --- | --- |
| `src/screens/Plugins.tsx` | 写死 Magpie 的表单、网关列表与模型列表 | 改为按插件快照渲染卡片网格；卡片动作来自插件声明 |
| `src/plugins/manifest.rs` | `apiVersion/id/name/version/author/minAppVersion/icon/entry/permissions{network,resourceOrigin}` | 增加 `ui` 与 `methods` 两节；`icon` 现在写死为 `assets/magpie.svg`，需改为包内相对路径校验 |
| `src/plugins/descriptor.rs` | `PluginDescriptor` 只含 providers 与 resources | 增加卡片动作与 View 声明 |
| `src/plugins/builtin.rs` | 用 `include_str!` 内嵌 Magpie 的模块表、manifest 与图标 | 删除：Magpie 改为随应用分发的普通包，不再有编译期专属入口 |
| `build.rs` + `plugin_compile.rs` | 构建期用 oxc 编译 Magpie 的 TS 并生成模块表 | 构建期不再内嵌插件；后台 TS 与界面 TSX 的预编译均移到打包 Magpie 时执行 |
| `src/plugins/catalog/mod.rs` | `managed()` 只打开内嵌目录，`load_manifest()` 只读 `builtin::MANIFEST` | 扫描已安装目录，对每个包走相同的清单校验与收集 |
| `src/plugins/vm/loader.rs` | `Modules` 持有 `'static` 模块表，永不读盘；SDK 五个模块也在表内 | 改为按包解析模块：插件代码来自包内，SDK 模块仍由宿主提供 |
| `src/plugins/vm/` | 每个活跃插件一个 QuickJS 运行环境 | 不变；新增面向 View 的方法调用入口与通知 |
| `nsh.json` | 无 `webview` 能力 | 保持不变：不再引入 `webview`，插件页面由宿主原生嵌入 NSH 引擎承载 |
| `Cargo.toml` + `src/lib.rs` | 仅导出 `#[native_module("cursor-byok-next/native")]` | 新增 `#[native_components(...)]` 原生组件 `plugin-nsh-view`，按平台封装嵌入式 NSH 视图（各端待验证） |

现状细节见 [模型目录](PLUGIN_CATALOG.md) 与 [VM 移植记录](PLUGIN_RUNTIME_VM.md)。

## 3. 作者模型

### 3.1 宿主渲染扩展点

插件向自己的卡片声明入口。两种位置、两种目标：

```text
位置 ─┬─ action（卡片按钮）
      └─ menu（「更多」菜单项）
目标 ─┬─ command：执行本插件已声明的后台方法，留在列表页，按钮进入 loading，结束显示结果提示
      └─ view：打开本插件已声明的 View
```

规则：

- 每个插件最多 3 个 `action`、10 个 `menu`，id 在插件内唯一；重复或超限时整包拒绝。
- 不能向其他插件卡片、系统设置或主侧栏插入控件。
- 文案使用与现有 `displayName` 相同的 locale map（如 `{ "en-US": "Refresh", "zh-CN": "刷新" }`），由 `localized()` 运行时解析。
- `when` 可用条件：受限表达式，由宿主求值，不是 JS。

```text
when := term ("&&" term)*
term := "!"? key
key  := configured | hasError | runtimeReady
```

所有 key 都是宿主快照里的布尔值，不支持字符串比较、`||` 或括号。省略 `when` 表示恒可用。求值为假的 `action` **隐藏**；求值为假的 `menu` 项**置灰**，这样菜单结构稳定。

`command` 目标的结果提示：后台方法可返回 `{ notice?: { level: "info" | "success" | "warning" | "error", message: LocaleMap } }`；宿主据此显示提示。未返回 `notice` 时，成功显示宿主默认文案，失败显示宿主按错误码映射的文案。方法的其余返回值不展示。

扩展点在实现上只是宿主 TSX 里按声明走的固定分支，不执行插件提供的任何 TSX。

### 3.2 自定义 View（预编译 NSH 页面）

- 插件 UI 使用 NSH TSX（`nsh` / `nsh/base`）编写，打包前通过 `nsh build`（或 `nsh publish`）预编译为 NSH JS bundle（以及可选 `asset:/` 资源）。**宿主不在运行时编译 `.tsx` 源码**。
- 同一插件的多个 View 共用同一个预编译 UI 入口（`ui.entry`）。打开 View 时，宿主通过 `host.params` 传入 `{ viewId, pluginId, instanceId, locale, appearance }`，由插件根组件按 `viewId` 分发页面。
- 页面运行在独立的 NSH 引擎与 QuickJS VM 中，与宿主 VM 内存、组件树、信号图完全隔离；受 `nsh_core::js::Limits` 约束。宿主统一设定为 64 MB 堆、10 s 加载、2 s 单次调用、50,000 节点，插件不能修改（NSH 默认的 256 MB / 200,000 节点对设置页过宽）。
- 每个插件同一时间至多一个 View 实例：打开同插件的另一个 View 会先关闭当前实例。
- 页面禁止直接联网或访问系统能力：子引擎 `Bundle::policy` 只授予 `host: ["plugin.*"]` 与 `statusBar`（桌面端空操作，用来吞掉 NSH 每轮 commit 的 housekeeping `Command::StatusBar`）。不授予 `network`、`fs`、`clipboard`、`picker`、`speech`、`notifications`、`process`、`webview`、`openUrl`、`application`；唯一通道是 `nsh/host`（`HostChannel`）：调用本插件后台方法、接收后台通知、请求宿主代开外部链接。`application` 一旦授予，子引擎的 `SetMenu` / `Quit` / `SetTray` 会改宿主菜单、退出和托盘，所以保持拒绝；NSH 0.6.1 仍会因 locale housekeeping 打一条 `application` 未授予的 warn，这是嵌入式 surface 的引擎噪音，不是宿主 `nsh.json` 缺能力。
- 宿主拥有页面容器：外层标题栏、返回按钮、加载态、超时/崩溃错误态。插件不能修改容器外框。

## 4. 清单（manifest）

以下字段名是**建议稿**，实现时以 `manifest.rs` 的 serde 结构为准。`denyUnknownFields` 保持开启：旧宿主遇到不认识的字段会拒绝整个包，而不是忽略。演进规则：新增清单字段必须同时提高 `apiVersion`，宿主先检查 `apiVersion` 与 `minAppVersion`，不满足时报「需要升级应用」，而不是笼统的「清单无效」。

```json
{
  "apiVersion": 1,
  "id": "dev.example.plugin",
  "name": "Example",
  "author": "@someone",
  "version": "1.2.0",
  "minAppVersion": "0.0.1",
  "icon": "assets/icon.svg",
  "entry": "dist/main.js",
  "permissions": {
    "network": ["api.example.com"],
    "resourceOrigin": true
  },
  "ui": {
    "entry": "ui/bundle.js",
    "assetsDir": "ui/assets",
    "views": [
      {
        "id": "accounts",
        "displayName": { "en-US": "Accounts", "zh-CN": "账号管理" }
      }
    ],
    "actions": [
      {
        "id": "open-accounts",
        "placement": "action",
        "displayName": { "en-US": "Accounts", "zh-CN": "账号管理" },
        "target": { "type": "view", "view": "accounts" }
      },
      {
        "id": "refresh",
        "placement": "action",
        "displayName": { "en-US": "Refresh", "zh-CN": "刷新模型" },
        "when": "configured && !hasError",
        "target": { "type": "command", "method": "models.list" }
      }
    ]
  },
  "methods": [
    { "id": "accounts.list" },
    {
      "id": "accounts.add",
      "params": { "label": "string", "key": "string" }
    },
    {
      "id": "usage.query",
      "params": { "accountId": "string" },
      "network": ["api.example.com"]
    }
  ]
}
```

`ui` 与 `methods` 都可省略：省略的插件只有宿主按现有 providers/resources 规则绘制的表单与列表，行为与今天一致。

安装时逐项校验，任一失败则整包拒绝，不部分启用：

| 检查 | 规则 |
| --- | --- |
| `ui.entry` | 声明了 `ui.views` 时必填；相对路径，不以 `/` 开头，无 `..` 或 `.` 段，以 `.js` 结尾，文件必须存在于包内 |
| `ui.assetsDir` | 可选；相对路径，不以 `/` 开头，无 `..` 或 `.` 段，若声明则目录必须存在于包内 |
| `ui.views[].id` | 插件内唯一；与 `methods[].id` 同一格式规则 |
| `ui.actions[].id` | 插件内唯一，与 `methods[].id` 同一格式规则；`action` 最多 3 个，`menu` 最多 10 个 |
| `target.view` | 必须指向本插件 `ui.views` 的 id |
| `target.method` | 必须指向本插件 `methods` 的 id |
| `methods[].id` | 点号分隔的 `[a-z0-9]+` 段，与现有 `validate_id` 同规则 |
| `methods[].network` | 必须是 `permissions.network` 的子集 |
| `when` | 必须可解析；未知 key 或写法拒绝 |

### 4.1 权限差异的计算

权限指纹只含插件级 `permissions.network` 与声明的 `methods`，不含方法级 `network` 覆盖。方法级主机仍在调用时单独校验。

更新时宿主对旧包与新包各算一份权限指纹，逐项比较后分成三类：

| 类别 | 判定 | 确认页 |
| --- | --- | --- |
| 扩大 | 新增 `methods`、新增 `network` 主机 | 展示逐项差异，必须确认 |
| 缩小 | 删除以上任一项 | 展示为「已移除」，不需单独确认 |
| 不变 | 其余 | 只显示「权限无变化」 |

界面 bundle（`ui.entry`）或资源变化不算权限变化，但仍属于代码被替换，见 §8.2。

## 5. 包格式与加载

核查 `nsh-package`（0.6.1）源码后，已确认两个硬边界：

1. `nsh-package::TrustStore::verify` **强制要求** `.nshpkg` 由 `TrustStore` 受信任根证书签名，`header()` 与解包接口不对未签名/非受信任根签名的包开放。
2. QuickJS 不校验字节码，因此 `Bundle::bytecode` 为 `unsafe`；只有通过 `TrustStore::verify` 校验签名的 `.nshpkg` 才允许加载 `bundle.nshc` 字节码，**未签名或第三方本地包一律只能加载 JS 源码（`Bundle::source`）**。

**定案：插件容器采用 ZIP（原路径 A）。** 不使用 `.nshpkg` 作为插件容器。理由：`.nshpkg` 只能装受信任根签名的包，与 §8.1「允许未签名本地包」冲突；其字节码优势对未签名包本就不可用；自解析非公开 `NSHP` 头维护成本高。若将来开放官方签名渠道并取消未签名安装，再重新评估 `.nshpkg`（签名校验 + 字节码）。

容器约定：

| 项 | 规则 |
| --- | --- |
| 扩展名 | `.byokplugin`，内容为标准 ZIP；不接受其他扩展名 |
| 布局 | `plugin.json` 必须位于根目录；典型内容为后台 `dist/main.js`、界面 `ui/bundle.js`、`ui/assets/`、`assets/icon.svg` |
| 压缩 | 只接受 store 与 deflate；拒绝加密条目、分卷包、ZIP64 之外的非常规扩展 |
| 界面加载 | 一律 `Bundle::source`；包内出现 `*.nshc` 字节码直接拒绝 |
| 解包实现 | Rust `zip` crate，在线程池中执行，叠加下方解包防护 |
| Magpie | 构建时打成同样的 `.byokplugin` 随应用分发，加载路径完全一致；应用二进制内嵌其内容哈希（§5.1） |

加载管线（不因容器选型改变主流程）：

```text
用户选择本地包
  → 读取并校验容器（在线程池中，不阻塞 UI）
  → 解析 plugin.json，执行 §4 的清单校验
  → 比对已安装插件：id 相同走更新（§8.2）
  → 计算权限指纹，展示安装确认页（§8.1）
  → 用户确认后进入两段落盘：先 stage 到 `.staging/<id>-<rand>/`，再停运行环境后 commit
  → 注册到 catalog，为该插件创建后台 QuickJS 运行环境
  → TSX 收到 snapshot 变更，卡片出现
```

任一步失败都不留半安装状态，与现有 `state/data.rs` 的原子写约定一致。

解包防护（读取容器阶段执行，任一命中即拒绝，磁盘无写入）：

- 拒绝 `..`、绝对路径、盘符路径与反斜杠路径；
- 拒绝符号链接、硬链接与设备文件；
- 限制单文件大小、解压总大小与文件数（防压缩炸弹），具体阈值实现时定；
- 拒绝仅大小写不同的路径（macOS / Windows 默认不区分大小写）。

原位更新的落盘顺序（`rename` 不能覆盖非空目录）拆成 **stage / 停运行环境 / commit** 两段：

```text
新包解压到 plugins/.staging/<id>-<rand>/ 并完成校验
  → 写入 .package-files.json（包文件清单；只读集合与 loader 白名单以其为准）
  → 按 §8.4 规则处理运行中的任务（active_task_count > 0 则返回 busy）
  → 停止旧的后台运行环境，关闭其 View
  → rename plugins/<id>/ → plugins/.backup/<id>-<rand>/
  → 把旧目录中非包文件（插件新增的数据）复制进 staging
  → rename staging → plugins/<id>/
  → 成功：删除备份并注册新 manifest；失败：把备份 rename 回原位并重启旧运行环境
```

启动时清理残留的 `.staging/` 与 `.retained/.keep-*` / `.swap-*`；若发现 `.backup/<id>-<rand>/` 而 `plugins/<id>/` 缺失，先恢复备份。`.state.json` 的哈希只用于判断数据文件边界，**不作信任依据**。`plugins/data/` 是宿主 `PluginDataStore` 的根，扫描包目录时跳过；插件 id 不得为 `data`。

### 5.1 Magpie 走同一条路径

Magpie 与第三方包没有加载上的差别，只有来源上的一个差别：它随应用分发。具体约定：

- **首次启动安装**：是否「首次」只看持久化标记 `bundledSeeded`（记录已播种过的随附包 id），不看目录里有没有 Magpie。标记中没有 Magpie 时，把随包分发的 Magpie 装进 `~/.cursor-byok-next/plugins/`，不弹确认页，并写入标记。这是 Magpie 唯一的特权，只发生一次；之后卸载不会清除标记，因此不会装回。
- **之后完全一样**：Magpie 被卸载后不会再自动装回；用户可以手动安装同 id 的包，走 §8.1 的确认页和 §8.2 的更新规则；也可以安装其他版本的 Magpie 包。
- **应用升级不覆盖**：新版本应用带着新版本 Magpie 时，不自动替换已安装的那份，否则会绕过 §8.2 的确认。如何提示用户有新版，是尚未决定的问题（§12）。
- **没有内置 id 名单**：`builtin.rs` 与 `MAGPIE_PLUGIN_ID` 删除后，宿主不再按 id 给任何插件特殊待遇。

来源信息需要保留一项：安装记录里标记该包是「随应用分发」还是「用户安装」，用来决定是否显示「发布者未验证」。

该标记位于用户可写目录，不能单独作为信任依据。应用二进制内嵌随附 Magpie **历史各版本**的内容哈希（`crates/builtin-magpie/hashes.json`，发版时由显式记录命令追加，构建时全部内嵌）；每次加载时用已安装版本对应的内嵌表比对**包文件**哈希（插件新增的数据文件不计入）。版本不在内嵌表中或哈希不一致，则把来源降级为「用户安装」并显示「发布者未验证」。`.state.json` 中的 `file_hashes` 不参与这项判定。

## 6. 通信桥（基于 `HostChannel` / `nsh/host`）

### 6.1 传输层

不再使用 `WebView.postMessage` 和手写 JSON 帧分发，直接复用 NSH 原生 `HostChannel`（插件 UI 侧通过标准导入 `import host from "nsh/host"`）：

```text
初始化参数     host.params                          → { pluginId, viewId, instanceId, locale, appearance }
页面 → 宿主    await host.call("plugin.call", …)    → { method: "usage.query", params: { accountId: "r1" } }
宿主 → 页面    Promise resolve / reject             → { ok: true, result, seq } | reject(code + message)
页面 → 宿主    await host.call("plugin.sub", …)     → { events: ["accounts.changed"] }
宿主 → 页面    host.on("plugin.event", …)           → { event: "accounts.changed", seq: 7, payload: { … } }（仅投递已订阅事件）
页面 → 宿主    await host.call("plugin.openUrl", …) → { url: "https://…" }
```

- 子引擎 `Bundle::policy` 的能力声明固定为 `host: ["plugin.*"]` + `statusBar`（拒绝其他未知 `host` 名称、`application` 及全部网络/系统能力）。宿主把 `code` / `params` / `assetDir` 合成一次 `source` 下发，避免 NSH `ComponentProps` 拆成多次 `load`。
- 单条调用/通知负载上限 1 MiB，超出在宿主处理器拒绝。页面应分页请求，不一次拉取大列表。
- 子引擎实例与 `HostChannel` 一对一绑定，实例销毁时通道随之释放，**无需额外生成 `authority` 令牌**。

### 6.2 宿主侧校验顺序

每次 `plugin.call` 在宿主 `HostChannel` 处理器中依次检查，任一失败即拒绝 Promise，**不调用后台**：

| 顺序 | 检查 | 失败码 |
| --- | --- | --- |
| 1 | 实例仍然存活（未被关闭或替换） | `closed` |
| 2 | `method` 在本插件 `methods` 中 | `unknown_method` |
| 3 | `params` 符合声明：类型、必填、无未知键 | `invalid_params` |
| 4 | 方法声明的 `network` 仍在当前包的 `permissions.network` 内 | `denied` |
| 5 | 该插件的并发调用未满（沿用每插件 16 个的上限） | `busy` |

每次调用有宿主统一的超时上限（建议 30 s，联网方法可单独声明但不超过宿主上限），超时返回 `timeout` 并通知后台取消。View 关闭时，宿主对该实例的在途调用发出取消信号（后台 SDK 可感知 `signal.aborted`），并立即释放并发名额；后台未响应取消的，结果到达后丢弃。用户主动启动、需跨页面继续的长任务（如登录）应由后台方法立即返回任务 id，后续进度走 §6.3 通知，而不是挂住一次调用。

校验通过的调用进入该插件的后台 QuickJS 运行环境，复用现有 `host_calls.rs` 的网络策略：manifest 主机白名单、拒绝带凭证的 URL、不跟随重定向。联网动作的目标由清单固定，页面不能改成任意 URL。

### 6.3 后台通知

插件后台用新增的 SDK 能力 `context.view.emit(event, payload)` 向当前打开的本插件 View 发通知。它只带事件名和负载，不指定目标实例：宿主按插件 id 找到该插件唯一的活跃 `HostChannel`（§3.2），且仅当页面订阅了该事件时调用 `send("plugin.event", …)` 投递；没有实例或未订阅则丢弃。

`plugin.sub({ events })` 为**整体替换**语义：新列表覆盖旧订阅，未出现的事件立即停止投递。单次订阅上限 64 个事件名。View 关闭时订阅随子引擎销毁。重开时顺序固定为**先订阅、再读取**：

```text
plugin.sub(events)          → 之后的通知开始投递，页面先缓存
plugin.call(读取状态方法)    → 响应附带 seq₀
应用读取结果，再按序应用缓存中 seq > seq₀ 的通知，丢弃其余
```

`seq` 由宿主按插件单调递增分配给每条通知。读取响应中的 `seq₀` 是宿主在**把调用交给后台之前**记下的当前值，因此读取期间发生的变化必然以 `seq > seq₀` 的通知到达，不会丢失；重复的旧通知被丢弃。代价是某些通知可能被应用两次（已体现在读取结果中又再到达），因此通知负载应设计成幂等的状态快照或可重复应用的变更。

外观、语言或 `params` 在首次 `load` 之后变化时，宿主不重载整页：调用 `set_theme_overrides` / `set_locale`，并向页面 `send("plugin.env", { params, appearance })`。

### 6.4 打开外部链接

子引擎关闭了 `openUrl` 能力，页面不能直接唤起浏览器。`plugin.openUrl` 请求由宿主校验：`scheme` 为 `http` 或 `https`，且主机在该插件 `permissions.network` 内；通过后打开规范化后的 `parsed.as_str()`，并由每插件令牌桶限流（约 1 次/秒，突发 3）。

### 6.5 审计

每次 `plugin.call` 记录时间、插件 id、方法名、结果码、耗时。不记录参数与响应正文（其中可能含插件自管的凭证）。

## 7. 凭证与插件文件

**插件自行管理凭证。** 宿主不提供凭证库、账号授权表或「已保存账号」界面；账号、API Key 等由插件存放在自己的插件目录中，读写、格式与加密方式由插件决定。宿主只负责两件事：限定插件能写哪里（§7.1），以及在安装页如实告知风险（§8.1）。

### 7.1 插件目录写权限

后台 SDK 新增 `context.fs`（View 不直接拥有，需要时经 `plugin.call` 交给后台）：

| 接口 | 说明 |
| --- | --- |
| `readText` / `writeText` / `readBytes` / `writeBytes` | 路径相对 `plugins/<id>/`；写入为原子写（temp + rename） |
| `list` / `remove` / `mkdir` / `exists` | 同上 |

规则：

- 路径只能落在本插件目录内：拒绝绝对路径、`..`、符号链接（含解析后逃逸），不能访问其他插件或宿主数据。比较路径时先做 Unicode NFC 规范化，再按 ASCII 小写比较（安装时已拒绝仅大小写不同的路径）。
- **包文件只读**：安装时宿主记录包内文件清单（`.package-files.json` 与 state 同步）；`plugin.json`、`entry`、`ui.entry`、`ui.assetsDir`、`icon` 及清单中的其他包文件不能被改写或删除。
- **禁止写入可执行脚本扩展名**：`.js` / `.mjs` / `.cjs` 一律拒绝，即使目标不在只读清单中。
- 配额：每插件目录可写数据设上限（建议 100 MB），超出返回 `quota_exceeded`；写入串行化并缓存已用字节。
- 插件写入的文件明文与否由插件负责；宿主不加密、不读取、不备份。

### 7.2 凭证处理约定

- 页面可以读到用户输入的 Key，并经 `plugin.call` 交给后台保存；参数与响应不进日志和审计（§6.5）。
- 后台联网仍受 `permissions.network` 白名单约束，凭证只能发往清单声明的主机。
- 同 id 的新包原位更新后能读到旧版写入的文件（含凭证）。由于未签名包 id 相同不代表发布者相同，更新确认页必须写明「新版本将可以读取旧版本保存的账号与数据」。

## 8. 生命周期

### 8.1 安装

- 普通用户可选择未签名本地包。宿主显示「发布者未验证」、权限清单、网络目标，并提示「该插件会自行保存你输入的账号与密钥」，确认后才启用。随应用分发的 Magpie 首次安装不经过此页（§5.1）。
- 安装后卡片立即可用，不重启应用。

### 8.2 原位更新

- 新旧包 id 相同不证明发布者相同。即使权限无变化，也要显示旧版到新版、发布者验证状态、「权限无变化」，由用户确认替换。
- 权限扩大时展示 §4.1 的差异并确认；缩小的项只展示，不需单独确认。
- 插件新增的数据文件原样保留给新版（§7.2），确认页明确提示这一点。
- 有运行中的任务时，与卸载（§8.4）同一规则：提示并等待结束或由用户取消，再按 §5 的落盘顺序替换。
- 首版不提供自动回滚或一键切换。退回旧版可直接安装旧版本包，同样走更新确认并保留数据文件。

### 8.3 View 的打开与关闭

```text
打开  用户点卡片入口 → 挂载 PluginView（nativeComponent "plugin-nsh-view"）
      → 宿主创建子 NSH 引擎实例（绑定 HostChannel、Limits、空网络 Policy、AssetBase）
      → 注入 host.params（pluginId / viewId / instanceId / locale / appearance）
      → load(Bundle::source)
运行  页面 host.call / host.on；后台 context.view.emit；后台任务与页面生命周期无关
关闭  用户点返回 → 卸载组件，调用子视图 stop() 销毁引擎与 QuickJS VM → 回到来源卡片
重开  新实例 → 页面重新读取当前状态 → 再订阅
```

- 返回不等于取消。用户已启动的登录等后台操作继续，除非用明确的取消操作。
- 关闭期间迟到的响应不能投递给新实例：实例销毁时 `HostChannel` 断开，宿主向在途调用发出取消信号并释放并发名额，迟到结果直接丢弃（§6.2）。
- 子引擎因超预算（超时、内存超限）或未捕获异常终止时，宿主收到错误通知并显示错误态和「重新加载」，不自动重试。

### 8.4 卸载

- 有模型调用或登录任务在运行时，提示正在运行的任务；等任务结束或由用户主动取消后再卸载，不强制中断。
- 用户选择是否保留插件数据：保留则把插件新增的文件移到 `plugins/.retained/<id>/`，之后安装同 id 包时由宿主询问是否恢复；不保留则整个插件目录删除，包括其中保存的凭证。

## 9. 平台差异与隔离约束（待验证）

本方案不再依赖系统 WebView，但需要在三端宿主内嵌入独立 NSH 子引擎（macOS 为 `nsh_platform_macos::AppView`），核查 NSH 0.6.1 源码后存在以下**关键约束与待验证项**：

| 事项 | 现状（来自 NSH 0.6.1 源码与文档） | 影响与应对方向 |
| --- | --- | --- |
| **进程级 `UI_SETS` 泄漏风险（关键阻塞）** | `nsh-platform-macos` 的 `UI_SETS` 与 `COMPONENTS` 是**进程级全局静态变量**，`AppView::load` 固定把全局 `ui_sets()` 传给 `EngineConfig::ui_sets`。而主应用生成的 `main.rs` 会注册 `cursor-byok-next/native` | 若不隔离，子 `AppView` 中的插件代码可通过 `import` 或 `nativeModule("cursor-byok-" + "next/native")` 访问宿主原生导出（`Harness`/`Plugins`/`Calls`/`Desktop`）。**必须验证并解决**：① 推动 NSH 在 `AppOptions` 支持按实例覆盖 `ui_sets`（子视图仅传 `nsh_base::registry()`）；或 ② 在宿主的 `#[native_module]` 类构造/调用上加主实例权限门禁；或 ③ 对子引擎采用进程隔离。注意 `COMPONENTS` 同为进程级：只做 ② 时，子页面仍能挂载 `plugin-nsh-view`（无限嵌套）及宿主其他原生组件，门禁必须同时覆盖原生模块与原生组件。只接受 ① 或 ③ 作为终态，② 仅作过渡；此项不解决不进入阶段 2（§10.1） |
| **跨平台嵌入式 `AppView` API 对齐** | macOS 侧已确认 `nsh-platform-macos::AppView`（`view()` 返回 `Retained<NSView>`，`NativeComponent` 也直接接 `Retained<NSView>`）；Linux（`nsh-platform-linux`）与 Windows（`nsh-platform-windows`）侧嵌入式 `AppView` 符号与 feature 依赖尚未在本机核验 | 需要分别在 Linux / Windows 实测 `#[native_components(linux)]` 与 `#[native_components(windows)]` 嵌入子 NSH 视图的可行性；若某端未公开对应嵌入组件，需确认替代方案 |
| **crate 依赖与 `nsh test` 兼容** | `apps/desktop/Cargo.toml` 当前未直接依赖 `nsh-platform-*`，仅由 `.nsh/rust/<target>-app` 引入；且 `cargo check --workspace` 与 `nsh test`（无平台视图的 headless runner）不链接平台 UI crate | `#[native_components(...)]` 实现必须通过 `#[cfg(target_os = ...)]` 隔离，确保 `cargo test --workspace` 与 `nsh test` 下无条件编译错误（`nsh test` 中 `nativeComponent` 渲染为空视图） |
| **子页面外观与主题同步** | 子 `AppView` 运行自己的 NSH 核心与默认主题，不自动继承宿主 `nsh.json` 的 `theme` cssVars | 需验证如何通过 `AppOptions::appearance` + `host.params` / `setTheme`（或约定 token）让插件页面与宿主浅/深色、主色和圆角对齐 |
| **原生子视图遮挡宿主弹窗** | 原生嵌入视图通常位于宿主绘制层之上，宿主菜单、Dialog 可能被遮住 | 兜底设计：宿主任何浮层打开时，`PluginView` 隐藏子视图并显示其最后一帧截图（取不到截图则显示占位底色），浮层关闭后恢复；子引擎期间继续运行。`Dialog`、`Menu`、`Select` 走 `beginHostOverlay` / `hostOverlayBindings`；Button tooltip 是短暂 hint，不计入。原型验证不需兜底的平台可关闭此行为 |
| **插件侧热更新与开发体验** | 插件作者开发 UI 时需运行 `nsh build` 产出 `ui/bundle.js` 再打进插件包 | 需提供开发期加载本地解压目录或快速重打包的开发辅助命令 |

上述第 1、2 条是本设计最大的技术不确定性，验证方法见 §11.2。原型不通过时需要回到作者重新决策（例如改回 WebView 方案或采用进程外宿主视图）。

## 10. 分阶段实施

### 10.1 阶段与门槛

| 阶段 | 内容 | 进入下一阶段的门槛 |
| --- | --- | --- |
| 1. 原型 | 在独立分支上三端各嵌入一个子 NSH 视图，加载预编译 bundle；实现 `ui_sets` 隔离（过渡：`IsolationGuard` 快照；终态：§9 方案 ①）；验证弹窗遮挡兜底 | §11.2 中隔离、资源上限、遮挡三类用例三端全部通过；否则停下重新决策，不动主干 |
| 2. 统一加载路径 | `.byokplugin` 解包（§5）；`install.rs`、目录扫描、`loader.rs` 按包解析；Magpie 改为随附普通包；删除 `builtin.rs`；迁移测试 | §11.1 全部通过；Magpie 现有表单行为不变 |
| 3. 卡片动作 | `ui.actions` 的 `command` 目标、`when`、结果提示、`methods` 校验与权限指纹 | 第三方测试包可只靠清单增加按钮与菜单 |
| 4. View 与插件文件 | `plugin-nsh-view`、`bridge.rs`、`context.fs`（§7.1）、Magpie 账号管理 View | §11.2、§11.3、§11.4 全部通过 |

阶段 2、3 不依赖子视图，即使阶段 1 结论是改回 WebView，也可保留。

### 10.2 代码落点（建议）

```text
crates/builtin-magpie/               # Magpie 源码与独立打包 crate（UI release bundle + oxc 擦除后台 TS）
├── plugin.json                      # ui / methods，声明「工作区备注」View
├── hashes.json                      # 已发布版本逐文件哈希，只读入库
├── magpie/                          # 后台 TS + 独立 tsconfig
└── ui/App.tsx                       # Magpie View NSH TSX 入口（nsh build --release 产出 .nsh/out/bundle.js）

apps/desktop/
├── Cargo.toml                       # 引入 builtin-magpie 与按目标平台引入 nsh-platform-{macos,linux,windows}
├── src/
│   ├── lib.rs                       # 注册 #[native_components(...)] 暴露 plugin-nsh-view
│   ├── plugins/
│   │   ├── manifest.rs              # 解析与校验 ui / methods / when；权限指纹
│   │   ├── descriptor.rs            # PluginDescriptor 增加卡片动作与 View
│   │   ├── catalog/mod.rs           # 扫描已安装目录，替代只读内嵌目录
│   │   ├── vm/loader.rs             # 按包解析模块；SDK 模块仍由宿主提供
│   │   ├── install.rs               # 新增：容器读取、清单校验、原子落盘、更新比对、首次启动安装
│   │   ├── plugin_fs.rs             # 新增：context.fs 的路径约束、包文件只读、配额
│   │   ├── bridge.rs                # 新增：HostChannel 处理器、校验顺序、seq、错误映射
│   │   ├── view_host/               # 新增：三端嵌入式 AppView 封装（plugin-nsh-view）与 Limits/Policy 构造
│   │   ├── host.rs                  # 增加 install / uninstall / openView / call / emit 入口
│   │   └── sdk/view.ts              # 新增：context.view.emit 的类型与实现
│   └── screens/
│       ├── Plugins.tsx              # 卡片网格，动作来自快照
│       └── PluginView.tsx           # 新增：nativeComponent("plugin-nsh-view") 容器、返回、错误态
└── locales/{zh-CN,en-US}.yml        # 所有新增文案
```

删除：`src/plugins/builtin.rs`、`apps/desktop/plugin_compile.rs`、`apps/desktop/plugins/build-in/`。宿主 `build.rs` 只负责 protos 与宿主 `sdk_modules`，Magpie 的编译、打包与已核实哈希表全部由 `crates/builtin-magpie/` 与仓库级构建入口 `.github/scripts/builtin-magpie.mjs` 承载。

边界遵守仓库约定：Rust 拥有安装状态、插件目录访问约束、子引擎生命周期与桥校验；TSX 只镜像 `PluginHost.snapshot()` 并调方法。页面文案在插件自己的 locale map 里，宿主文案只放 `locales/`。`install.rs`、`plugin_fs.rs`、`bridge.rs`、`view_host/` 是新增模块，实现时需通过 `deslop-please` 的边界检查，不为此引入循环依赖。

## 11. 验证清单

### 11.1 包格式

| 验证 | 通过标准 |
| --- | --- |
| 打一个含 `plugin.json`、后台 JS 和预编译 `ui/bundle.js` 的 `.byokplugin` | 宿主成功安装并加载，无需重启 |
| `.byokplugin` 根目录缺 `plugin.json`、含加密条目或使用非 store/deflate 压缩 | 安装被拒绝，给出明确原因 |
| 包内路径含 `..`、绝对路径、符号链接、仅大小写不同的路径，或超出大小/文件数上限 | 安装被拒绝，磁盘无写入 |
| 原位更新中途失败（模拟 rename 失败或进程被杀） | 旧版完整恢复并可用 |
| 篡改已安装的 Magpie 文件后启动 | 来源降级为「用户安装」并显示「发布者未验证」 |
| 未签名包包含 `bundle.nshc` 字节码或要求加载字节码 | 拒绝加载（仅受信任签名包允许字节码） |
| 全新数据目录启动应用 | Magpie 被自动安装，无确认页，卡片可用 |
| Magpie 已安装时再启动应用 | 已安装的那份不被改动 |
| 卸载 Magpie 后重启应用 | 不会被自动装回 |
| 手动安装与已安装 Magpie 同 id 的包 | 走更新确认页，与任何其他插件一致 |

### 11.2 NSH 子视图隔离（三端分别做）

| 验证 | 通过标准 |
| --- | --- |
| 宿主主窗体内嵌 `plugin-nsh-view` 加载预编译 `ui/bundle.js` 与 `asset:/` 资源 | 页面完整渲染，大小随窗口自适应，焦点/键盘输入正常 |
| 插件 UI 尝试 `fetch("https://example.com")` | 拒绝并抛 `ERR_ACCESS_DENIED` |
| 插件 UI 尝试 `openUrl("https://…")`、`clipboard`、`fs` | 均拒绝并抛 `ERR_ACCESS_DENIED` |
| 插件 UI 尝试 `import` 或 `nativeModule("cursor-byok-next/native")` | 无法访问宿主原生能力（拒绝加载或被门禁拦截） |
| 插件 UI 死循环（`while (true) {}`）或超大内存分配 | 超出 `call_budget`（2 s）或堆上限后引擎终止，宿主展示错误态和「重新加载」，主界面不卡死 |
| 插件 UI 调 `host.call("plugin.call", …)` 指向其他插件的方法 | 返回 `unknown_method` |
| 后台 `context.fs` 写 `../other`、绝对路径或经符号链接逃逸 | 拒绝，目录外无写入 |
| 后台 `context.fs` 改写或删除 `plugin.json`、`entry`、`ui/bundle.js` 等包文件 | 拒绝；新增和修改自建文件正常 |
| 写入超出配额 | 返回 `quota_exceeded` |
| 关闭 View 后后台任务完成 | 新实例能读到新状态，旧实例无响应投递，旧 VM 正常释放 |
| 宿主打开菜单 / Dialog 叠在 `plugin-nsh-view` 上方 | 弹窗不被原生子视图遮挡（或兜底截图生效） |
| 插件 UI 挂载 `nativeComponent("plugin-nsh-view")` 或宿主其他原生组件 | 拒绝挂载，不产生嵌套子引擎 |
| 读取状态期间后台 `emit` 了变化 | 页面按「先订阅再读取」流程最终显示新状态 |

### 11.3 功能验收

三端均跑通：安装本地包后无需重启 → 卡片出现 → 进入 View → 调用后台方法 → 收到主动通知 → 返回原卡片。另测不打开 View 的菜单动作、登录期间关页后重开、原位更新后插件数据文件仍在、卸载时选择保留数据后重装可恢复。

### 11.4 两个样例

- Magpie：作为随应用分发的包，走与第三方完全相同的加载路径和公共扩展接口，用 NSH TSX 编写账号与模型管理 View，完成现有账号和模型流程。宿主代码中不出现按插件 id 的界面特判。
- 独立第三方测试包：验证与 Magpie 同等的能力，证明不需要改宿主 TSX。

只在临时目录使用模拟凭证，不读取用户真实账号（仓库不变量 9）。

## 12. 这条决定带来的待决问题

采用「统一加载路径 + 动态 NSH 页面」后，下列问题需要作者拍板或原型验证：

| 问题 | 说明 |
| --- | --- |
| 子引擎如何隔离 `cursor-byok-next/native` | **当前方案（过渡）**：`IsolationGuard` 在 `AppView::new` 与 `load()` 期间把进程级 `ui_sets`/`components` 换成 `nsh_base::registry()` + 空组件表。`AppView::load` 把当时的 `ui_sets()` 按值克隆进 `EngineConfig`，子 VM 用这份快照建私有 `ModuleTable`，之后同步与异步的 `import` / `nativeModule` 都查该表，看不到宿主模块。NSH 0.6.1 的 `AppOptions` 不能按实例覆盖 `ui_sets`，也不能转发 `EngineConfig.context`，所以活的 `plugin-nsh-view` 仍依赖这段进程级切换；按调用方引擎身份拒绝 `#[class]` 在真实窗口里接不上，不作为纵深防御。正式开放第三方 View 前须覆盖 §11.2 的异步 `nativeModule` / 动态 import / `plugin-nsh-view` 嵌套验收。终态仍是 NSH 补丁支持 per-view `ui_sets`。 |
| 应用升级携带新版 Magpie 时怎么办 | 自动替换会绕过 §8.2 的更新确认；不替换则用户可能长期停在旧版。可选：仅提示、仅对随应用分发来源自动更新、或把 Magpie 的权限视为应用自身的延伸 |
| `~/.cursor-byok-next/plugins/` 中被篡改的 Magpie | 已由 §5.1 的内嵌哈希校验处理：哈希不符即降级为「用户安装」并提示未验证。剩余待定：降级后是否还需阻止加载 |
| 现有测试的迁移 | `catalog::tests::embedded_magpie_ignores_installed_manifests_and_source` 等用例断言的正是「只读内嵌、不读盘」，与统一加载相反，需要重写而非保留 |
