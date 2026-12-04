# 插件 View：声明式 UI 方案

- 状态：**已实施**（2026-11-28）；2026-11-29 业务页面改为插件自管的 `gateways` View（§5.3）。对应 [PLUGIN_UI_EXTENSIONS_REVIEW.md](PLUGIN_UI_EXTENSIONS_REVIEW.md) §3.1 P0-1 的终态方案，替代「vendor NSH 0.7.2 + `inline_root` + 子 `AppView`」。

## 1. 背景与动机

当前 `plugin-nsh-view` 在宿主 Surface 里嵌一个子 `AppView` 来运行插件的 `mount()`，有三类成本：

| 问题 | 表现 |
| --- | --- |
| 维护 fork | 三端 vendor NSH 0.7.2，补 `inline_root`、`AppOptions::context`；每次升级都要重新合 |
| 隔离是过渡态 | `IsolationGuard` 临时改写进程级 `ui_sets` / `components`，依赖 `new` / `load` 在主线程同步完成且期间主窗口不重建；P0-1 未真正关闭，第三方 View 不能开放 |
| 仍是子窗口 | Windows `window()` 仍返回子 `HWND`；遮挡靠 `ShowWindow(SW_HIDE)` + 半透明遮罩兜底，宿主浮层盖不住（P1-6） |

换成 WebView 只能解决前两条：WebView2 / WKWebView / WebKitGTK 同样是原生子视图，遮挡问题不变；另带来每个 View 数十到上百 MB 内存、Linux 依赖 WebKitGTK、外观与宿主不一致、插件作者换技术栈等代价。不采用。

## 2. 方案概述

插件不再拥有任何原生视图。插件代码只在现有 worker/VM 中运行，通过 `HostChannel` 发送一棵 **JSON 视图树**；宿主 TSX 用自己的组件渲染，用户事件回传给插件。

```text
插件 worker (QuickJS)                       宿主
┌───────────────────────┐   ui.render (首帧)  ┌─────────────────────────┐
│ 插件 TSX (React)      │ ─────────────────▶ │ PluginViewTree (TSX)    │
│  └ react-reconciler   │   ui.patch (增量)   │  └ applyPatch → 宿主组件│
│     → ui.patch/render │ ─────────────────▶ │  用户操作 → dispatch    │
│ onPress={() => ...}   │ ◀───────────────── │                         │
└───────────────────────┘      ui.event       └─────────────────────────┘
```

收益：

- **隔离**：插件拿不到 NSH 的 `nativeModule` / `import`，P0-1 消失；`IsolationGuard`、NSH fork、`inline_root` 可删除。
- **渲染**：无子窗口，遮挡与浮层问题消失；主题、语言、无障碍与宿主天然一致。
- **统一**：Magpie 的资源与目录页面改为插件自己声明的 View（§5.3），宿主只留卡片与通用 View 渲染。
- **开发体验**：插件作者用标准 React（`useState`/`useEffect`/闭包事件）写界面，第一版即走 reconciler，不需要先学一套自定义的命令式 `render`/`on` API（见 §6）。

代价：表达能力受组件白名单限制，自绘画布、复杂动画等不支持。需要时再按 §8 的逃生口评估。

## 3. 协议

### 3.1 视图节点

```ts
type ViewNode = {
  type: NodeType;              // 白名单内的组件名
  key?: string;                // 同级唯一，用于 diff 与事件寻址
  props?: Record<string, Json>; // 仅 JSON 值，不允许函数
  events?: Record<string, HandlerId>; // 宿主事件名 → handler ID，如 { onPress: "h_7" }
  children?: (ViewNode | string)[];
};
```

`events` 的值是 **handler ID**，不是事件名：SDK reconciler 在 commit 阶段把 `onPress={() => …}` 这类闭包登记进 `handlerId → fn` 表，节点上只留不透明 ID（`h_N` 形式），宿主回传时原样带回，插件 VM 用该 ID 找回闭包。`events` 的键是宿主事件名（`onPress` / `onChange` / `onSubmit`），值只有插件 SDK 视图树这一层来源；宿主不生成视图树，只渲染插件发来的树。

wire 字段名统一为 `handlerId`（`ui.event` 消息、Rust 入口参数、`dispatchViewEvent` 边界），避免与「事件名」混淆。

节点 id 由宿主按无损编码的 `key` 路径生成（如 `root/form/submit`）：路径段中的 `%` 转义为 `%25`、`/` 转义为 `%2F`，纯数字 key 对首字符做 `%30`–`%39` 转义，避免与未给 `key` 时的兄弟下标冲突；同级节点 `key` 必须唯一。协议树的根节点固定为 SDK `createRoot` 隐式包裹的 `Stack(gap: "md")`（路径 `"root"`），插件不能替换该根容器，顶层内容受默认 `gap: "md"` 影响。

### 3.2 消息

| 方向 | 方法 | 载荷 | 说明 |
| --- | --- | --- | --- |
| 插件 → 宿主 | `ui.render` | `{ viewId, rev, tree }` | 首帧或 reconciler 判定需要整树重建时发送；`rev` 单调递增 |
| 插件 → 宿主 | `ui.patch` | `{ viewId, rev, baseRev, ops }` | 常规更新，增量 patch；`baseRev` 是上一次成功应用的 `rev`，`ops` 见 §3.3 |
| 宿主 → 插件 | `ui.event` | `{ viewId, rev, nodeId, handlerId, data }` | `handlerId` 是节点 `events` 里的值；`data` 按事件类型裁剪（见 §4）。`rev` 是宿主已应用的 `rev`，见 §5.2 |
| 宿主 → 插件 | `plugin.env` | `{ appearance, locale }` | 沿用评审 §5 的环境通知，不重载 |
| 宿主 → 插件 | `ui.closed` | `{ viewId }` | View 被关闭，插件释放状态 |

第一版即采用 reconciler：插件 SDK 内置 `react-reconciler` host config，产出增量 `ui.patch`；仅在首帧、`baseRev` 不被宿主接受（如重连、`rev` 跳号）时回退为 `ui.render` 整树重建。协议字段 `ui.version = 1` 起即包含两种消息，不再分「简单版/完整版」两套协议。

### 3.3 Patch 操作

```ts
type PatchOp =
  | { op: "insert"; parentPath: string; index: number; node: ViewNode }
  | { op: "remove"; path: string }
  | { op: "update"; path: string; props?: Record<string, Json>; events?: Record<string, HandlerId> }
  | { op: "move"; path: string; toParentPath: string; toIndex: number }
  | { op: "text"; path: string; value: string };
```

- `path` 是节点的无损编码 `key` 路径（如 `root/form/submit`、`root/a%2Fb`），未给 `key` 或文本子节点使用当时兄弟下标；与 `ui.render` 的寻址方式一致，`ui.event` 的 `nodeId` 复用同一路径空间。可变列表子节点缺 `key` 且发生重排时 SDK 输出开发期警告。
- 宿主按 `baseRev` 校验：与本地当前 `rev` 不一致时整批 `ops` 拒绝，回复 `ui.resync`（`{ viewId, expectedRev }`），插件收到后发一次 `ui.render` 整树重建。前端宿主应用 `ui.patch` 失败时同样整批丢弃、保留当前树与 `rev` 并调用 `request_view_resync` 请求单次重建；连续重复失败（不经过成功 patch）即停止为错误状态，避免无限循环。
- 一次 `ui.patch` 的 `ops` 数 ≤ 500；更大的变更宿主拒绝并要求整树重建。

### 3.4 限制

- 单棵树或入站帧序列化后 ≤ 256 KB（262,144 UTF-8 字节），节点数 ≤ 2000，深度 ≤ 32；超限拒绝并 emit `error`。
- `ui.render` / `ui.patch` 频率合并：按约 16 ms 时间窗口合并（`setTimeout` 节流，非屏幕刷新帧同步）。
- 字符串上限统一按 **UTF-8 字节**计算：节点 `props` / `key` 单字符串 ≤ 4 KB（4096 UTF-8 字节，Rust 入站拒绝超限，宿主 `sanitizeProps` 按码点边界截断作最终防御）；`children` 文本节点 ≤ 16 KB（16384 UTF-8 字节，Rust 入站拒绝超限）。

## 4. 组件白名单（第一版）

基于 `crates/builtin-magpie/ui/App.tsx` 与卡片页面的审计，最终核定 **13 个白名单组件**：

| 类型 | 关键 props | 事件 |
| --- | --- | --- |
| `Stack` | `direction`、`gap`、`align`、`justify`、`wrap`、`padding`、`surface` | — |
| `Text` | `variant`（`body`/`caption`/`title`/`mono`）、`tone`（`default`/`muted`/`success`/`warning`/`destructive`）、`selectable`、`role`（`header`/`alert`） | — |

> **协议约束（`Text` 子节点）**：`Text` 仅接受直接文本子节点（wire 层的 `string[]`，JSX 层的 `TextChildren`）；不支持嵌套组件子树或混合文本（如 `<Text>a <Text>b</Text></Text>`、`<Text><Badge ... /></Text>`）。该约束同时由 SDK 类型与 reconciler、Rust `protocol` 校验（`ui.render` 与 `ui.patch` 的 `insert`/`move`）以及宿主 `applyPatch` 强制拒绝。
| `Button` | `label`、`variant`（`primary`/`secondary`/`ghost`）、`size`、`disabled`、`loading`（5s 超时宿主自动复位并提示）、`submit`（为 `true` 时点击除触发自身 `onPress` 外显式提交外层 `Form`）、`testID` | `onPress` |
| `Input` | `value`、`placeholder`、`secret`、`disabled`、`keyboardType`（`default`/`url`）、`name`、`testID` | `onChange(value)`、`onSubmit(value)`（在 `Form` 内回车同时触发外层 `Form.onSubmit`） |
| `Select` | `value`、`options[{value,label}]`、`label`、`disabled`、`name`、`testID` | `onChange(value)` |
| `Switch` | `value`、`label`、`disabled`、`name`、`testID` | `onChange(value)` |
| `List` | `emptyText` | — |
| `ListItem` | `title`、`subtitle`、`accessory`、`disabled`（可带右侧子操作按钮） | `onPress` |
| `Form` | `gap` | `onSubmit(values)` |
| `Field` | `label`、`hint`、`error` | — |
| `Badge` | `label`、`tone`（`neutral`/`success`/`warning`） | — |
| `Progress` | `value`（0..1，缺省为不定长）、`label` | — |
| `Divider` | `orientation`（`horizontal`/`vertical`） | — |

审计缺口与取舍记录：
- `crates/builtin-magpie/ui/App.tsx` 原使用 `Scroll` / `View` / `Text` / `Input` / `Button` / `Each` / `If` 与 `host.*`（`notes.*`、`notes.changed`）；`PluginView` 外层统一提供 `<Scroll>` 容器，不再向插件暴露独立 `Scroll` 组件，`Each` / `If` 由 React JSX 与 `@cursor-byok/plugin-ui` reconciler 直接承担。
- `Stack` 增加 `surface: "none" | "card" | "inset"` 与 `wrap`、`Text` 增加 `variant: "mono"` 与 `role`、`List` 增加 `emptyText`，以覆盖 Magpie 网关卡片、模型列表与插件自绘表单。

规则：

- 每种类型有一份 props schema，`sanitize` 丢弃未知键、校验类型；颜色只接受主题 token，不接受任意 CSS。
- 不提供 `Image` 任意 URL；需要图标时用宿主图标名或包内 `assets/` 相对路径，经 `PluginFs` 校验。
- `Dialog` / `Menu` 由宿主组件实现，自动计入评审 P1-6 的全局浮层计数。
- 新增类型走设计稿评审，不允许插件注册组件。

## 5. 宿主侧实现

### 5.1 渲染器

```tsx
const registry = {
  Stack, Text, Button, Input, Select, Switch, List, ListItem, Form, Field, Badge, Progress, Divider,
} satisfies Record<NodeType, Component<any>>;

// node.events[eventName] 是 handler ID，不是事件名；事件名只决定挂哪个宿主回调。
function Node({ node, path, dispatch }: NodeProps) {
  const C = registry[node.type];
  if (!C) return null;
  const props = sanitize(node.type, node.props);
  const events = sanitizeEvents(node.events, node.type); // Record<eventName, HandlerId>
  const handlers = {
    onPress: () => fire("onPress"),
    onChange: (value: Json) => fire("onChange", { value }),
    onSubmit: (value: Json) => fire("onSubmit", { value }),
  };
  function fire(eventName: string, data?: Json) {
    const handlerId: HandlerId | undefined = events[eventName];
    if (handlerId) dispatch(path, handlerId, data);
  }
  return (
    <C {...props} {...handlers}>
      {node.children?.map((c, i) =>
        typeof c === "string" ? c : <Node node={c} path={`${path}/${c.key ?? i}`} dispatch={dispatch} />,
      )}
    </C>
  );
}

function applyPatch(tree: ViewNode, ops: PatchOp[]): ViewNode {
  // 原子克隆整棵树并按 §3.3 顺序应用 ops，任一 op 失败整批抛出且原树不变。
  return ops.reduce(applyOne, cloneNode(tree));
}
```

- `PluginViewTree` 维护 `{ rev, tree }`：收到 `ui.render` 时整树替换并记录 `rev`；收到 `ui.patch` 时若 `baseRev === rev` 则先通过 `applyPatch` 计算新树，成功后才更新 `tree` 与 `rev`；若 `baseRev` 不匹配或 `applyPatch` 抛错则保留当前树并调 `requestViewResync` 请求一次 `ui.render`（连续重复失败进入错误态）。
- `dispatch` 发 `ui.event` 时带上当前 `rev`、`nodeId` 与 handler ID；Rust 入口与 SDK 侧按 §5.2 的规则校验（handler 绑定即授权，过期 `rev` 可接受，未来 `rev` 丢弃），不满足则静默丢弃。
- 受控输入：`Input` 本地先更新显示值，避免往返延迟导致光标跳动；收到 `update`/`text` patch 时若值与本地一致则不覆盖。
- 表单提交：`Form` 通过显式表单上下文接收内部 `Input` 的 `onSubmit`（回车）及带 `submit: true` 的 `Button` 点击，不依赖事件 ID 字符串比较，普通 `Button.onPress` 不会重复提交外层 `Form`。
- 插件超时（如 5 秒未响应事件）时，按钮 `loading` 自动解除并提示。

### 5.2 Rust 侧

- `protocol.rs` 与 `bridge.rs` 在入站边界对 `ui.render` / `ui.patch` 进行原子校验：帧大小、节点数、深度、`ops` 数、`rev`/`baseRev` 单调性、13 类组件白名单、节点字段与各组件 props schema、`Text` 禁止组件子节点、事件白名单、handler ID 格式与全树唯一性、同级 `key` 唯一性及 UTF-8 字节上限，校验通过后原样转发前端。
- `bridge.rs` 每会话出站队列设 `4 MiB`（`MAX_OUTBOUND_QUEUE_BYTES`）字节预算；前端消费慢导致溢出时，清空未消费积压并发送终态 `error` 帧（`fatal: true`）、关闭会话并停止 UI VM，不丢弃最旧 patch 后继续转发（避免后续 `baseRev` 基线断裂），前端据此进入可重载错误态。
- `bridge.rs` 校验 `ui.event` 的 `rev`、`nodeId` 与绑定 handler ID，并提供有界的 `request_resync` 通道；`plugin.*` 沿用现有权限与限流控制。

  事件授权规则（Rust `validate_event` 与 SDK `handleUiEvent` 两侧一致）：

  | 条件 | 结果 | 理由 |
  | --- | --- | --- |
  | `rev` 大于当前 `rev` | 丢弃 | 宿主只知道自己已应用过的 `rev`，未来 `rev` 声称的树不可能已渲染 |
  | `rev` 等于当前 `rev`，`nodeId` 路径解析失败 | 丢弃 | 同步状态下渲染路径与 `rev` 一致，路径必须成立 |
  | `rev` 等于当前 `rev`，`nodeId` 节点 `events` 不含 `handlerId` | 丢弃 | 防止事件被伪造到错误节点 |
  | `rev` 小于当前 `rev`（宿主尚未拉到最新 patch） | `handlerId` 仍绑定在树中即接受 | 路径可能已过期，但 handler ID 全树唯一（`duplicate_handlers` 校验），绑定本身已定位唯一节点 |
  | `handlerId` 为空或已从树中移除 | 丢弃 | 未绑定的 ID 无法定位节点，也无法在插件 VM 里找回闭包 |

  放宽过期 `rev` 的原因：宿主 `PluginView.tsx` 用本地 `rev()` 发事件，而 VM 侧在同一批次里已经推进了 `rev`；严格相等会让这段时间窗内用户点击的按钮事件静默丢失。Rust 与 SDK 都保留对「未来 `rev`」的拒绝，因此放宽不会引入越权事件。

- `hidden` 没有 wire 表示：`react-reconciler` 的 `hideInstance` / `unhideInstance` / `hideTextInstance` / `unhideTextInstance`（Suspense / Offscreen 可见性）在 SDK 里是空实现。这些 hook 不产生 `ui.patch`，若在其中改写 shadow `props`，后续任何 `update` 都会把该 prop 带进 `ops`，被 Rust 的 props schema 校验整体回滚；整树 `ui.render` 也会与宿主树不一致。Suspense 的可见性因此改为正常的挂载/卸载路径。
- 删除 `view_host/{macos,linux,windows}.rs`、`IsolationGuard`、`plugin-nsh-view` 组件注册；`view_host/mod.rs` 只保留 View 注册与通道管理。

### 5.3 业务页面归属：插件自己声明与实现

宿主不再有任何资源/目录表单。`providers` / `resources` 只作为数据声明用于卡片摘要（账号数、模型数、状态）与模型广告，不再转换成 `ViewNode` 树。

```text
crates/builtin-magpie/
├── plugin.json        ui.views[gateways] + ui.actions[open-gateways → view:gateways]
├── magpie/main.ts     defineProviderPlugin({ providers, resources })：网关协议与目录请求
└── ui/App.tsx         createRoot("gateways")：添加 / 删除确认 / 目录刷新 / 错误与空态

apps/desktop/src/
├── screens/Plugins.tsx        卡片、安装、卸载、命令 action、通用 PluginView（无业务表单）
├── screens/PluginView.tsx     View 会话：open/poll/patch/dispatch/setEnv/close
├── ui/pluginViewProtocol.ts   白名单校验与 applyPatch
└── plugins/view_host/bridge.rs  plugin.business 的入站校验与限流
```

入口只由 manifest 决定：没有 `ui.actions → targetType: "view"` 就没有管理入口，宿主不为 `resources` 自动生成按钮。

View 里的资源与目录操作走桥接的 `plugin.business` 方法，不扩 worker `PluginContext`：

| operation | 宿主路径 | 说明 |
| --- | --- | --- |
| `snapshot` | `PluginHost::business_snapshot` | 当前插件的脱敏业务快照（`runtimeReady` / `runtimeError` / `providers` / `resources`），不含 `privateData` |
| `submit` | `PluginHost::form_submit` | 复用声明校验、origin 处理、持久化与模型目录同步 |
| `remove` | `PluginHost::delete_resource` | 先跑插件声明的上游撤销钩子（失败只记日志），再删本地记录；移除入口始终存在 |
| `refresh` | `PluginHost::refresh_catalog` | 复用「请求失败写 `catalogError`，旧模型仍可用」语义；`catalogError` 的措辞由宿主决定（`PLUGIN_CATALOG.md` 差异 #19） |

数据流：

```text
Magpie ui/App.tsx
  ├─ plugin.sub(["resources.changed"])  先订阅
  ├─ plugin.business("snapshot")        再读取；按 seq 合并期间排队的事件
  ├─ plugin.business("submit" | "remove" | "refresh")
  │     └─ view_host/bridge.rs 校验 operation 与参数 → PluginHost（会话绑定的 plugin id）
  │            ├─ 变更后重新读 business_snapshot
  │            ├─ 向该 View 会话 emit "resources.changed"（脱敏完整快照）
  │            └─ 响应同一个 { ok, seq, snapshot }
  └─ 返回卡片列表时 Plugins.tsx 重新读一次 plugins.snapshot()
```

不可变条件：

1. **插件身份来自会话**：bridge 用 `open_view` 时绑定的 `manifest.id` 调用宿主，请求里不接受 `pluginId`；伪造 `pluginId` 字段按 `invalid_params` 拒绝。
2. **快照脱敏**：响应与事件都只带 `PluginBusinessSnapshot`，已保存的 `privateData`（API key）永不出现；密钥单方向从 View 提交到宿主。
3. **快照是唯一真相**：宿主只读；View 只持表单草稿、校验、忙碌、删除确认与错误文案。
4. **限制沿用 View 通道**：1 MiB 载荷、每 View 并发信号量、90 秒上限、View 关闭即取消、日志不记参数与响应；目录刷新自己的网络超时不被外层超时清空旧目录。
5. **卡片摘要不轮询**：View 打开期间宿主不刷新卡片；只在 View 关闭、回到列表时重读一次 `snapshot()`。
6. **资源状态留在 `state` 里**：`PluginBusinessSnapshot.resources[i].resources[j]` 与卡片里的 `PluginResourceView` 同形，状态是 `{ state: { status: "ready" | "cooling" | "invalid", message? } }`；View 读 `resource.state.status`，不要按扁平 `resource.status` 读。0.4.0 因扁平读取把每个可用网关都显示成「无效」，0.4.1 修正。
7. **删除始终可用**：`canRemove` 只表示插件声明了上游撤销钩子，不表示本地记录可删。宿主删除时先调用它（失败只记日志），再删本地记录；View 不得用 `canRemove` 决定是否显示移除。Magpie 没有上游撤销，0.4.2 之前它误把 `canRemove === false` 当作「不可移除」，已连接网关因此没有移除入口。

SDK 侧（`packages/plugin-ui/test/bridge.test.ts`）覆盖：`plugin.business` 的 operation/params 透传、响应形状、拒绝时抛错，以及「先订阅、再读取」时排队事件以 `seq` 较大者为准。

## 6. 插件侧 SDK

### 6.1 JSX runtime 与 reconciler

插件作者写 TSX，用 `useState` / `useEffect` 管理状态，SDK 内置基于 `react-reconciler` 的 host config，直接输出增量 `ui.patch`：

```ts
// @cursor-byok/plugin-ui/jsx-runtime —— 复用 React 自身的 jsx-runtime
export { jsx, jsxs, Fragment } from "react/jsx-runtime";
```

```json
// tsconfig.json
{ "compilerOptions": { "jsx": "react-jsx", "jsxImportSource": "@cursor-byok/plugin-ui" } }
```

- 宿主类型（`Stack`/`Button`/`Form`/...）是 SDK 导出的函数组件，内部标记为 reconciler 的原生元素类型；白名单外的标签在 TS 层直接不存在，编译不过。
- 事件走普通 React props（`onPress={() => ...}`），reconciler 在 **commit 阶段**把闭包注册进 `handlerId → fn` 表（`createInstance` 与 `prepareUpdate` 仅做纯提取，不改写 handler 表，确保并发 render 被中止时不留副作用），生成的 `ui.patch` 里 `events` 字段放的是 `handlerId`，不序列化函数本身。
- `useEffect`、`useState`、`useRef` 均可用；不支持的 DOM/BOM API（如 `document`、`window`）在 worker 环境里本来就不存在。
- host config 的 `commitUpdate`/`appendChild`/`removeChild` 等直接拼成 §3.3 的 `PatchOp`，按约 16 ms 时间窗口合并后经 `render` 通道发 `ui.patch`；首次 `createRoot().render()` 发 `ui.render` 整树。

### 6.2 使用方式

```tsx
import { useState } from "react";
import { createRoot, Form, Field, Input, Button } from "@cursor-byok/plugin-ui";

function SettingsView() {
  const [apiKey, setApiKey] = useState("");
  const [saving, setSaving] = useState(false);

  async function onSave() {
    setSaving(true);
    await plugin.call("config.set", { apiKey });
    setSaving(false);
  }

  return (
    <Form onSubmit={onSave}>
      <Field label="API Key">
        <Input value={apiKey} secret onChange={setApiKey} />
      </Field>
      <Button label="保存" submit loading={saving} />
    </Form>
  );
}

// 注：createRoot 会在返回内容外隐式包裹不可替换的根级 Stack(gap: "md")。
createRoot(viewId).render(<SettingsView />);
```

reconciler 按微任务批量 commit，同一轮状态更新只产生一次 `ui.patch`。

### 6.3 代价与边界

- worker 多带 `react` + `react-reconciler`，约 100 KB（gzip 后更小），计入插件包体体积提示。
- host config 只实现白名单组件对应的原生元素；没有真实 DOM，`ref` 只能拿到 SDK 包装的句柄（如 `Input` 的 `focus()`），不支持测量布局（`getBoundingClientRect` 等）。
- `useLayoutEffect` 退化为与 `useEffect` 相同的时机（没有真实绘制阶段可区分）。

## 7. 迁移步骤

| 步骤 | 内容 | 门槛 |
| --- | --- | --- |
| 1 | 统计 Magpie `ui/App.tsx` 用到的组件与 NSH 原生调用，定出白名单 | 白名单与缺口清单入本文 §4 |
| 2 | `ViewNode`/`PatchOp` 类型、SDK（`react-reconciler` host config、jsx-runtime） | SDK 单测：组件树 → `ui.render`/`ui.patch`、白名单外标签编译报错 |
| 3 | 宿主 `PluginViewTree`、`applyPatch`、`sanitize`、`bridge.rs` 的 `ui.render`/`ui.patch`/`ui.event`/`ui.resync` | 超限树/非法 `baseRev` 被拒并触发 resync；未知类型/属性被丢弃 |
| 4 | Magpie 迁移：组件换成 SDK 白名单组件、事件改普通 React props、原生调用改走 `plugin.*` 桥 | Magpie 功能回归通过 |
| 5 | 业务页面改为插件 View：Magpie 声明 `gateways` 并自己实现表单、删除确认与目录刷新 | Magpie 端到端增删刷新通过；宿主 TSX 无业务表单 |
| 6 | 删除 `view_host` 平台文件、`IsolationGuard`、`vendor/nsh` 补丁，回到上游 NSH | `cargo test -p desktop` 三端通过；`vendor/nsh` 移除 |

第 6 步完成后，评审 P0-1、P1-6 关闭，第三方 View 可按正常权限流程开放。

## 8. 逃生口：受限 WebView（不在第一版）

如果出现白名单无法覆盖的真实需求（自绘、图表、富编辑器），再评估：

- 新增 `webview` 权限，仅声明该权限的插件可用，确认页单独提示；
- 用 `wry` 统一三端，内容只能来自包内文件，禁止远程导航，通信仍走 `plugin.*` 桥；
- 接受其遮挡限制：WebView 打开时宿主浮层需避让或临时隐藏。

优先考虑把需求提为新的白名单组件（如 `Chart` 接受数据而非代码），WebView 作最后手段。

## 9. 需同步更新的文档

- [PLUGIN_UI_EXTENSIONS.md](PLUGIN_UI_EXTENSIONS.md) §12：记录子引擎隔离的最终方案为本文；View 章节改为声明式 UI。
- [PLUGIN_UI_EXTENSIONS_REVIEW.md](PLUGIN_UI_EXTENSIONS_REVIEW.md) §3.1：候选方案表增加「声明式 UI」并标为采用；P1-6 的遮挡兜底随子窗口一并删除。
- [NSH_UPGRADE_0_7.md](NSH_UPGRADE_0_7.md) §8：`inline_root` 补丁标记为待移除。
- [BUILTIN_MAGPIE_PACKAGING.md](BUILTIN_MAGPIE_PACKAGING.md)：UI 构建改为 `jsxImportSource: @cursor-byok/plugin-ui`。
