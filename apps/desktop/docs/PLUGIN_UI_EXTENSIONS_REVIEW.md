# 插件界面扩展：Code Review 结论与优化计划

状态：**已实施**（2026-11-27）。依据 [PLUGIN_UI_EXTENSIONS.md](PLUGIN_UI_EXTENSIONS.md) 对实现做的安全/正确性/设计修订。P0-1 过渡方案只留 `IsolationGuard`：`AppView::new` / `load()` 期间把进程级 `ui_sets`/`components` 换成 `nsh_base` + 空组件表，子引擎在创建当刻按值快照进私有 `ModuleTable`，之后同步与异步都看不到宿主模块。NSH 0.6.1 的 `AppView::load` 写死 `context: Default::default()`，按调用方 `EngineContext` 拒绝宿主 `#[class]` 在真实窗口里接不上，已删除。NSH per-view `ui_sets` 仍未落地，第三方 View 的异步隔离验收见设计稿 §11.2。

## 1. 范围

| 已审阅 | 说明 |
| --- | --- |
| `src/plugins/catalog/install.rs` | 解包、落盘、恢复、随附播种、完整性校验 |
| `src/plugins/plugin_fs.rs` | `context.fs` 沙箱 |
| `src/plugins/view_host/{mod,bridge,macos}.rs` | 子引擎、Policy、`HostChannel` 桥；Linux/Windows 仅结构对照 |
| `src/plugins/manifest.rs` | 方法校验、权限指纹、`when` |
| `src/plugins/vm/loader.rs` | 按包解析模块 |
| `src/plugins/host/mod.rs` | 安装、更新、卸载、命令、View 入口 |
| `src/screens/{Plugins,PluginView}.tsx` | 卡片动作、确认页、View 容器 |

未审阅：`host/tests.rs`、`worker.rs` 改动、`sdk/*.ts`、`linux.rs`/`windows.rs` 细节、Magpie `ui/App.tsx`。

## 2. 修复优先级总表

| # | 级别 | 问题 | 位置 | 依赖决策 |
| --- | --- | --- | --- | --- |
| P0-1 | 安全 | 子引擎隔离仍靠临时改写进程级 `UI_SETS` / `COMPONENTS`；`AppView::load` 不能按实例覆盖 | `view_host/{macos,linux,windows}.rs` `IsolationGuard` | 是（§3.1） |
| P0-2 | 安全 | loader 可 import 插件运行时写入的 `.js` | `vm/loader.rs:134` | 否 |
| P0-3 | 安全 | 随附包篡改检测依赖用户可写 `.state.json` | `install.rs:371` | 否 |
| P0-4 | 安全 | 包文件只读保护区分大小写 | `plugin_fs.rs:252` | 否 |
| P1-1 | 正确性 | 更新前未停旧运行环境、未处理运行中任务 | `host/mod.rs:238` | 否 |
| P1-2 | 安全 | 注册失败/`viewId == "prototype"` 回退到 demo 通道 | `view_host/mod.rs` `attach_channel` | 否 |
| P1-3 | 安全 | 预览与安装分别读盘（TOCTOU） | `install.rs:153,183` | 否 |
| P1-4 | 安全 | `uninstall_plugin` 未校验 `plugin_id` | `install.rs:207` | 否 |
| P1-5 | 设计 | 宿主 TSX 按 Magpie id 特判 | `Plugins.tsx:115` | 否 |
| P1-6 | 设计 | 原型代码与正式 View 混用；遮挡兜底未接全局浮层 | `PluginView.tsx` | 否 |

P2/P3 见 §5、§6。

## 3. P0：安全边界

### 3.1 子引擎隔离（P0-1）

现状：`IsolationGuard::enter` 在 `AppView::new` 与 `child.load()` 期间把进程级 `ui_sets`/`components` 换成 `nsh_base::registry()` + 空组件表。NSH 0.6.1 的 `AppView::load` 在返回前把当时的 `ui_sets()` **按值**克隆进 `EngineConfig`，再 `move` 进子引擎线程；`state::install` 用这份快照建私有 `ModuleTable`，之后静态 `import`、动态 `import()`、`nativeModule(...)` 都只查该表。因此 `load()` 返回后恢复全局表，**不会**让插件在 `setTimeout` / 事件回调里看到 `cursor-byok-next/native`。headless 测试 `isolated_vm_blocks_host_native_import_and_native_module` 与 `isolated_vm_blocks_async_native_module_and_dynamic_import` 覆盖这条链；平台 `IsolationGuard` 路径仍未在真实 `AppView` 上自动化。

按调用方 `EngineContext` 拒绝宿主 `#[class]` **不是**纵深防御：0.7.2 三端 `AppView::load` 仍把 `context` 写成默认值，除非宿主走本次 vendor 的 `AppOptions::context` / `inline_root`。模块不在子 `ModuleTable` 里时构造器根本不会被调到；Guard 失效时门禁也放行。该门禁已从 `lib.rs` / `view_host` 删除，不再为「以后加自由函数」预留空壳。第三方 View 在 §11.2 异步验收通过前不开放。

0.7 窗口模型让嵌入式 plain `mount()` 另开窗口：`plugin-nsh-view` 现在对子 `AppView` 设 `inline_root: true`（见 `vendor/nsh/` 与 `NSH_UPGRADE_0_7.md` §8）。

`IsolationGuard` 仍只是过渡：它改的是进程级全局，依赖 `AppView::new` / `load()` 在主线程同步完成且期间不发生主窗口重建。终态仍是 NSH 在 `AppOptions` 上支持 per-`AppView` 的 `ui_sets` / `components`（设计稿 §12 方案 ①）。

子引擎 `plugin_view_policy()` 额外授予 `statusBar`（macOS/Linux/Windows 桌面端 `Command::StatusBar` 是空操作），用来消掉 NSH 每轮 commit 的 housekeeping deny。不授予 `application`：嵌入式 `AppView` 的 `SetMenu` 会 `NSApplication.setMainMenu`，插件就能换掉宿主菜单。NSH 0.6.1 在首次 `set_environment` 时仍会发 `SetMenuLabels`，因此打开 View 还会剩一条 `application` 未授予的 warn；宿主 `nsh.json` 已经有 `"application": true`，改宿主清单无效。启动参数改为一次 `source` prop，避免 `code`/`params`/`assetDir` 拆成三次 `load` 把同一对 warn 打三遍。

候选方案（需作者拍板，对应设计稿 §12）：

| 方案 | 做法 | 代价 |
| --- | --- | --- |
| ① NSH 补丁 | `AppOptions` 支持 per-`AppView` `ui_sets`/`components`，去掉进程级切换 | 维护 NSH fork 或推上游 |
| 退回 | 进程外视图或 WebView | 推翻当前设计 |

推荐 ①。构造器身份门禁（原方案 ③）在 NSH 0.6.1 的 `AppView` 上接不上，不保留。

验收（三端）：

- 加载后 `setTimeout(() => nativeModule("cursor-byok-next/native"))` 被拒绝；
- 事件回调中动态 `import("cursor-byok-next/native")` 被拒绝；
- 挂载 `nativeComponent("plugin-nsh-view")` 被拒绝；
- 宿主自身在子视图存在期间仍能正常使用原生模块。

### 3.2 运行时写入代码（P0-2）

现状：`resolve_package_file` 接受包目录内任意 `.js`；后台可经 `context.fs` 写 `data/x.js` 后 `import`，绕过 §8.2 更新确认与 §5.1 哈希校验。

修复：

1. `Modules::package` 接收安装记录中的 `package_files` 集合，只解析集合内的文件；
2. `PluginFs` 拒绝写入 `.js`/`.mjs`/`.cjs`（纵深防御）。

测试：`context.fs` 写 `a.js` 后 `import("./a.js")` 失败；包内原有模块不受影响。

### 3.3 随附包完整性（P0-3）

现状：已装版本低于随附版本时，用 `.state.json` 中的 `file_hashes` 校验；攻击者可同步篡改文件与哈希。测试 `bundled_update_prompt_when_installed_bundled_version_is_older` 即演示该路径。

修复：构建时为随附包历史各版本内嵌哈希表（`plugins/build-in/magpie/hashes.json` → `BUNDLED_PLUGINS[].history`）。版本不在内嵌表中或哈希不一致 → 降级为「用户安装 + 未验证」。`.state.json` 的哈希只用于判断数据文件边界，不作信任依据。`bundled_update_prompt_when_installed_bundled_version_is_older` 断言旧版仍显示更新提示；篡改包文件后即使 state 哈希同步也判未验证。

### 3.4 只读保护大小写（P0-4）

现状：`is_readonly`/`directory_contains_readonly` 精确比较；macOS/Windows 默认不区分大小写，`Plugin.json`、`UI/bundle.js` 可覆盖包文件。

修复：`readonly_paths`/`readonly_prefixes` 构造时统一 `to_ascii_lowercase`，比较前对输入同样处理（安装时已拒绝仅大小写不同的路径，不会误伤）。同样规则用于 P0-2 的 loader 白名单。

测试：`write_text("PLUGIN.JSON")`、`remove("Ui/Bundle.js")`、`write_text("UI/ASSETS/x")` 均失败。

## 4. P1：正确性与设计偏差

### 4.1 更新顺序（P1-1）

`install_package` 先 `install_archive`（含 rename）再 `reset_plugin_runtime`。改为：

```text
校验并解压到 staging
  → active_task_count > 0 时按 §8.4 返回 busy（或等待/用户取消）
  → view_registry.close_plugin + stop_worker
  → rename 旧目录 → backup，复制数据，rename staging → 目标
  → 成功：register 新 manifest，按需启动 worker
  → 失败：恢复 backup，重启旧 worker
```

需把 `catalog.install_archive` 拆为 `stage` 与 `commit` 两步，`host` 在两步之间停运行环境。

### 4.2 demo 通道回退（P1-2）

`attach_channel` 找不到注册或 `viewId == "prototype"` 时挂 `configure_host_channel`（`demo.ping`/`demo.notify`）。

修复：

- `configure_host_channel` 与 prototype 分支放到 `#[cfg(any(test, feature = "plugin-view-prototype"))]`；
- 正式路径未注册时所有 `plugin.*` 调用 reject `closed: unknown_view`，并 emit `error` 让容器显示错误态；
- 清单校验禁止保留 id `prototype`，或彻底移除该特例。

### 4.3 预览/安装 TOCTOU（P1-3）

`PackagePreview` 增加 `archive_sha256`；`install_archive_path` 接收期望哈希，读盘后不一致即拒绝（`package_changed`）。TSX 透传该值。

### 4.4 卸载 id 校验（P1-4）

`uninstall_plugin`、`update_bundled_plugin`、`preview` 的目标 id 入口统一调用 `validate_id`；拒绝 `.`、`..`、含分隔符的值。

### 4.5 Magpie 特判（P1-5）

`Plugins.tsx` 的 `magpie()`/`otherPlugins()` 与 311–440 行写死表单违反设计稿 §5.1、§11.4。

修复：抽出 `PluginCard`，按 `providers`/`resources` 声明统一渲染表单、资源列表、模型列表；所有插件共用。Magpie 专属交互迁入其 View。验收：`grep -n "plugins.magpie" src/` 在宿主 TSX 中无结果。

### 4.6 原型代码拆分与遮挡（P1-6）

- 场景按钮、「测试遮挡」按钮、`plugins.prototype.*` 文案移入开发路由（如 `PluginViewPrototype.tsx`），正式 `PluginView` 只保留返回、标题、加载/错误/重新加载；
- `occluded` 改为订阅宿主全局浮层计数（`Dialog` / `Menu` / `Select` 打开时递增），不由页面内按钮驱动；Button tooltip 是短暂 hint，不计入；
- 新增 `plugins.view.*` 文案替换正式路径中的 `plugins.prototype.*`。

## 5. P2：健壮性

| 问题 | 位置 | 修复 |
| --- | --- | --- |
| 崩溃在 rename 后、`save_state` 前：新增包文件不在只读集合中 | `install.rs:308-341` | staging 内写 `.package-files.json`，只读集合与 loader 白名单以其为准；恢复时据此重建 state |
| `plugin.openUrl` 打开 `raw_url` 而非规范化 URL；无频率限制 | `bridge.rs:547` | 打开 `parsed.as_str()`；每插件令牌桶（如 1 次/秒，突发 3） |
| 旧 `plugin.json` 解析失败时 `diff = None`，确认页不显示差异 | `install.rs:161`、`Plugins.tsx:594` | 解析失败视为空权限，所有项按「扩大」展示 |
| 确认页不显示 `removed*` | `Plugins.tsx:603-618` | 渲染 `removedNetwork`/`removedMethods`（§4.1「已移除」） |
| `emit` 在锁内分配 seq、锁外 `send`，可乱序 | `bridge.rs:228-237` | 在同一锁内 `send`，或每插件串行队列 |
| 配额每次写全量遍历；并发写可共同超额 | `plugin_fs.rs:112` | 缓存已用字节 + 每插件写锁；启动/安装时校准 |
| View 外观/语言变化触发整页重载、丢状态 | `view_host/mod.rs:351-370` | `params` 只在首次加载使用；之后 `set_theme_overrides`/`set_locale` + `host.send("plugin.env", …)` |
| `ready` 在 `load()` 返回即发出 | `macos.rs:161-163` 等 | 在 `Trial::healthy` 中发 `ready` |
| `assetDir` 未经沙箱检查 | `host/mod.rs:182-185` | 复用 `PluginFs` 校验：存在、目录、非符号链接、canonical 在包内 |
| 卸载中途失败后 manifest 已注销、`scan` 未清 | `host/mod.rs:336-356` | 失败时恢复注册；无论成败清 `scan` |
| 卡片命令不可取消、无并发上限 | `host/mod.rs:291-308` | 每插件 `CancellationToken`（卸载/更新时取消）+ 复用 16 并发信号量 |
| `notice` 格式错误导致成功的命令显示为失败 | `host/mod.rs:300-306` | 解析失败记 warn，显示默认成功文案 |
| 命令成功后快照刷新失败覆盖成功提示 | `Plugins.tsx:154` | 快照刷新单独 `try` |

## 6. P3：清理与一致性

- `plugin_fs.rs:172` 删除死代码 `let _full`；
- `uninstall` Keep 时先删旧 `.retained/<id>` 再 rename，改为 rename 到临时名后再交换；启动时清理 `.retained/.keep-*`；
- `.backup/<id>` 与设计稿 `<id>-<rand>` 不一致：二选一并同步文档；
- 大小写冲突检测补 Unicode NFC 规范化（macOS）；
- 超时判断从 `to_string().starts_with("timeout:")` 改为 `Error::Timeout` 变体；错误码前缀整体改为结构化 `code`；
- `format_bridge_error` 对插件页面只暴露错误码与安全消息，不泄露宿主路径；
- `plugin.sub` 为整体替换语义，写入设计稿 §6.3，并限制订阅数（如 64）；
- 临时文件 rename 前 `sync_all`；
- `install_package` Discard 分支 `remove_plugin_data` 失败时仍需 `reset_plugin_runtime`；
- `runningAction` 改为按插件区分；`invokeCommand` 缺失时给出提示；
- `eval_when_expr` 结果在 descriptor 构建时缓存解析；
- `network` 主机在清单解析时一次性规范化为小写，删除各处重复 `to_ascii_lowercase`；
- `validate_method_call` 为 string 参数增加宿主默认长度上限；
- 权限指纹不含方法级 `network`，在设计稿 §4.1 注明。

## 7. 建议实施顺序

| 批次 | 内容 | 门槛 |
| --- | --- | --- |
| 1 | P0-2、P0-3、P0-4、P1-4 | 各补对应失败用例；`cargo test -p desktop` 通过 |
| 2 | P1-1、P1-3、§5 中安装/卸载相关项 | §11.1 原位更新、崩溃恢复用例通过 |
| 3 | P1-2、P1-6、§5 中 View 相关项 | 正式构建中无 demo 通道与 prototype 文案 |
| 4 | P0-1（按决策方案） | §3.1 验收三端通过；不通过则按设计稿 §10.1 停下重新决策 |
| 5 | P1-5、§6 | §11.4 两个样例通过，宿主 TSX 无插件 id 特判 |

批次 1–3 不依赖 P0-1 方案，可并行推进；在 P0-1 落地前，不应向用户开放第三方 View。

## 8. 需同步更新的设计稿条目

- §5：落盘顺序改为 stage/停运行环境/commit 两段；`.backup` 命名；`.package-files.json`。
- §5.1：内嵌哈希包含历史版本；state 哈希不作信任依据。
- §6.3：`plugin.sub` 替换语义与上限；新增 `plugin.env` 通知。
- §7.1：`context.fs` 禁止写可执行脚本扩展名；路径大小写不敏感比较。
- §12：记录子引擎隔离的最终方案。
