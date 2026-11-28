# 插件 View：声明式 UI 方案

状态：**已实施**（2026-11-28）。对应 [PLUGIN_UI_EXTENSIONS_REVIEW.md](PLUGIN_UI_EXTENSIONS_REVIEW.md) §3.1 P0-1 的终态方案，替代「vendor NSH 0.7.2 + `inline_root` + 子 `AppView`」。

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
- **统一**：`Plugins.tsx` 里 Magpie 的写死表单可改为同一套 schema 渲染（P1-5）。
- **开发体验**：插件作者用标准 React（`useState`/`useEffect`/闭包事件）写界面，第一版即走 reconciler，不需要先学一套自定义的命令式 `render`/`on` API（见 §6）。

代价：表达能力受组件白名单限制，自绘画布、复杂动画等不支持。需要时再按 §8 的逃生口评估。

## 3. 协议

### 3.1 视图节点

```ts
type ViewNode = {
  type: NodeType;              // 白名单内的组件名
  key?: string;                // 同级唯一，用于 diff 与事件寻址
  props?: Record<string, Json>; // 仅 JSON 值，不允许函数
  events?: Record<string, string>; // 宿主事件名 → 插件事件名，如 { onPress: "save" }
  children?: (ViewNode | string)[];
};
```

节点 id 由宿主按 `key` 路径生成（如 `root/form/submit`），未给 `key` 时用下标，插件不直接指定。

### 3.2 消息

| 方向 | 方法 | 载荷 | 说明 |
| --- | --- | --- | --- |
| 插件 → 宿主 | `ui.render` | `{ viewId, rev, tree }` | 首帧或 reconciler 判定需要整树重建时发送；`rev` 单调递增 |
| 插件 → 宿主 | `ui.patch` | `{ viewId, rev, baseRev, ops }` | 常规更新，增量 patch；`baseRev` 是上一次成功应用的 `rev`，`ops` 见 §3.3 |
| 宿主 → 插件 | `ui.event` | `{ viewId, rev, nodeId, event, data }` | `data` 按事件类型裁剪（见 §4） |
| 宿主 → 插件 | `plugin.env` | `{ appearance, locale }` | 沿用评审 §5 的环境通知，不重载 |
| 宿主 → 插件 | `ui.closed` | `{ viewId }` | View 被关闭，插件释放状态 |

第一版即采用 reconciler：插件 SDK 内置 `react-reconciler` host config，产出增量 `ui.patch`；仅在首帧、`baseRev` 不被宿主接受（如重连、`rev` 跳号）时回退为 `ui.render` 整树重建。协议字段 `ui.version = 1` 起即包含两种消息，不再分「简单版/完整版」两套协议。

### 3.3 Patch 操作

```ts
type PatchOp =
  | { op: "insert"; parentPath: string; index: number; node: ViewNode }
  | { op: "remove"; path: string }
  | { op: "update"; path: string; props?: Record<string, Json>; events?: Record<string, string> }
  | { op: "move"; path: string; toParentPath: string; toIndex: number }
  | { op: "text"; path: string; value: string };
```

- `path` 是节点的 `key` 路径（如 `root/form/submit`），与 `ui.render` 的寻址方式一致，`ui.event` 的 `nodeId` 复用同一路径空间。
- 宿主按 `baseRev` 校验：与本地当前 `rev` 不一致时整批 `ops` 拒绝，回复 `ui.resync`（`{ viewId, expectedRev }`），插件收到后发一次 `ui.render` 整树重建。
- 一次 `ui.patch` 的 `ops` 数 ≤ 500；更大的变更宿主拒绝并要求整树重建。

### 3.4 限制

- 单棵树序列化后 ≤ 256 KB，节点数 ≤ 2000，深度 ≤ 32；超限拒绝并 emit `error`。
- `ui.render` / `ui.patch` 频率限制：每 View 每帧最多各一次，超出合并到下一帧。
- 字符串属性默认长度上限 4 KB（与评审 §6 `validate_method_call` 一致）。

## 4. 组件白名单（第一版）

基于 `crates/builtin-magpie/ui/App.tsx` 与 `Plugins.tsx` 清单表单的审计，最终核定 **13 个白名单组件**：

| 类型 | 关键 props | 事件 |
| --- | --- | --- |
| `Stack` | `direction`、`gap`、`align`、`justify`、`wrap`、`padding`、`surface` | — |
| `Text` | `variant`（`body`/`caption`/`title`/`mono`）、`tone`（`default`/`muted`/`success`/`warning`/`destructive`）、`selectable`、`role`（`header`/`alert`） | — |
| `Button` | `label`、`variant`（`primary`/`secondary`/`ghost`）、`size`、`disabled`、`loading`（5s 超时宿主自动复位并提示）、`testID` | `onPress` |
| `Input` | `value`、`placeholder`、`secret`、`disabled`、`keyboardType`（`default`/`url`）、`name`、`testID` | `onChange(value)`、`onSubmit(value)` |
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
- `Stack` 增加 `surface: "none" | "card" | "inset"` 与 `wrap`、`Text` 增加 `variant: "mono"` 与 `role`、`List` 增加 `emptyText`，以覆盖 Magpie 备注卡片、模型列表与 `Plugins.tsx` 清单声明视图。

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

function Node({ node, path, dispatch }: NodeProps) {
  const C = registry[node.type];
  if (!C) return null;
  const props = sanitize(node.type, node.props);
  const handlers = bindEvents(node.type, node.events, (event, data) => dispatch(path, event, data));
  return (
    <C {...props} {...handlers}>
      {node.children?.map((c, i) =>
        typeof c === "string" ? c : <Node node={c} path={`${path}/${c.key ?? i}`} dispatch={dispatch} />,
      )}
    </C>
  );
}

function applyPatch(tree: ViewNode, ops: PatchOp[]): ViewNode {
  // 按 §3.3 的 op 类型在不可变树上做结构共享更新；move/insert/remove 操作兄弟节点数组，
  // update/text 只替换命中路径上的单个节点。
  return ops.reduce(applyOne, tree);
}
```

- `PluginViewTree` 维护 `{ rev, tree }`：收到 `ui.render` 时整树替换并记录 `rev`；收到 `ui.patch` 时若 `baseRev === rev` 则 `applyPatch` 得到新树并把 `rev` 更新为 patch 的 `rev`，否则丢弃该 patch 并回 `ui.resync`。
- `dispatch` 发 `ui.event` 时带上当前 `rev`，供宿主侧校验事件是否仍对应最新树（过期事件直接丢弃，不报错）。
- 受控输入：`Input` 本地先更新显示值，避免往返延迟导致光标跳动；收到 `update`/`text` patch 时若值与本地一致则不覆盖。
- 插件超时（如 5 秒未响应事件）时，按钮 `loading` 自动解除并提示。

### 5.2 Rust 侧

- `bridge.rs` 增加 `ui.render`/`ui.patch` 校验（大小、深度、`ops` 数、`rev`/`baseRev` 单调性）后原样转发到前端，不在 Rust 侧解释节点或应用 patch。
- `ui.event` 走现有 `plugin.*` 权限与限流通道。
- 删除 `view_host/{macos,linux,windows}.rs`、`IsolationGuard`、`plugin-nsh-view` 组件注册；`view_host/mod.rs` 只保留 View 注册与通道管理。

### 5.3 清单表单统一（P1-5）

`providers` / `resources` 声明在宿主侧先转换成 `ViewNode` 树，再交给 `PluginViewTree`。`Plugins.tsx` 中的 `magpie()` / `otherPlugins()` 特判删除；验收：`grep -n "plugins.magpie" src/` 在宿主 TSX 中无结果。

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
- 事件走普通 React props（`onPress={() => ...}`），reconciler 在 commit 阶段把闭包注册进一张 `handlerId → fn` 表，生成的 `ui.patch` 里 `events` 字段放的是 `handlerId`，不序列化函数本身。
- `useEffect`、`useState`、`useRef` 均可用；不支持的 DOM/BOM API（如 `document`、`window`）在 worker 环境里本来就不存在。
- host config 的 `commitUpdate`/`appendChild`/`removeChild` 等直接拼成 §3.3 的 `PatchOp`，按一帧合并后经 `render` 通道发 `ui.patch`；首次 `createRoot().render()` 发 `ui.render` 整树。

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
      <Button label="保存" loading={saving} onPress={onSave} />
    </Form>
  );
}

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
| 5 | 清单表单改为视图树渲染，删除 `Plugins.tsx` 特判 | 评审 §11.4 两个样例通过 |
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
