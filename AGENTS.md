# AGENTS.md
当前仍是 beta：不考虑向后兼容。破坏性改动直接改，不写兼容层、旧路径回退、数据迁移或双份默认值；旧的配置/CA/数据库需要重建就重建。

## 仓库结构

```text
cursor-byok-nsh/
├── Cargo.toml                     # workspace：apps/desktop + crates/*
├── AGENTS.md                      # 本文件：移植边界与约定
├── .agents/skills/                # nsh / nsh-design-guides 技能（只读参考）；nsh-upgrade 技能：按 pinned 版本同步它们
├── docs/
│   └── protocol/                  # 协议分析：README / agent-v1 / aiserver-v1 / cursor-inference-service / cursor-agent-loop-routing
├── protocols/cursor/              # 提取器产物：agent_v1.proto、aiserver_v1.proto
├── crates/
│   ├── cursor-protocol-extractor/ # 从 Cursor JS bundle 提取 agent.v1 / aiserver.v1
│   └── cursor-capture/            # Cursor API 抓包调试器（Rust 逻辑 + 原版 web）
└── apps/desktop/                  # nsh mixed 应用：App.tsx + 同目录 Rust crate
    ├── nsh.json                   # "rust": "."，无 "root" ⇒ App.tsx 是入口
    ├── App.tsx                    # 入口：先 restoreLocale() 再 mount
    ├── App.test.tsx               # nsh test
    ├── Cargo.toml                 # crate nsh-app-cursor-byok-next
    ├── locales/                   # zh-CN.yml / en-US.yml（nsh/i18n 的文案源）
    ├── docs/
    │   ├── CURSOR_TAKEOVER.md     # 接管（local_app）移植记录
    │   ├── PROTOCOL_EXTRACTOR.md  # 协议提取器移植记录
    │   ├── CURSOR_CAPTURE.md      # 协议调试器移植记录
    │   ├── CURSOR_UI.md           # 接管页 UI
    │   ├── I18N.md                # 界面语言（nsh/i18n）
    │   ├── CUSTOM_PROVIDERS.md    # 自定义供应商与协议适配器
    │   ├── LOCAL_LOOP.md          # local loop 服务端接入
    │   ├── RUN_READY_PARITY.md    # RunReady 字段对齐上游：补/不补清单与落地顺序
    │   ├── MODEL_CALLS.md         # 模型调用记录
    │   └── SYSTEM_SETTINGS.md     # 系统设置：端口 / 调用记录 / 外观 / 语言 / 数据目录
    └── src/
        ├── lib.rs                 # #[native_module("cursor-byok-next/native")]：Harness + Providers + Calls
        ├── harness/               # 上游 server/src/local_app 的移植
        ├── providers/             # 自定义供应商、存储、协议适配器与模型目录拉取
        ├── calls/                 # 调用记录 SQLite 与生命周期
        ├── screens/               # Cursor / Overview / Providers / ProviderDetail / Calls / CallDetails / SystemSettings / Language
        └── ui/                    # 样式控件（Button / Field / NumberField / Select / ChoiceGroup / SettingRow / Surface …）
```

上游参照：`../cursor-byok/server/src/local_app/`（同一工作区里的 `jsProject/cursor-byok`）。
每一步移植都要在 `apps/desktop/docs/` 留下该步的对照文档：目录映射、逐行差异及原因、必须保持的不变量。
协议字段的用途分析（谁写、谁读、取值、证据）统一放 `docs/protocol/`，不写进移植记录。
移植记录不写 Motion inventory（状态变化 / 工具与令牌 / 减少动态效果 表格）；动效只在代码与设计清单里体现，不再单独成文。

## 分工

| 层 | 语言 | 放什么 |
|---|---|---|
| 协议、文件、套接字、数据库、代理 | Rust（`src/harness/` 及后续模块） | 需要精确控制或已在 Rust 实现的能力 |
| 屏幕、表单、列表、状态、文案 | TSX（`App.tsx` / 后续 `src/screens/`、`src/ui/`） | 变化频繁、纯展示与交互 |
| 边界 | `src/lib.rs` 的 `#[native_module]` | `#[class]` / `#[module]` / `#[component]`，TS 类型由此生成 |

规则：
- 一份状态只有一个所有者。Rust 拥有代理、CA、Cursor 文件的真实状态；TSX 只持有镜像 signal，写入一律调方法。
- TSX 读取 Rust 的 getter 不会随变化重绘，必须在 signal 里镜像。
- 不要为了“整齐”新建平行抽象；优先改现有文件。
- Windows 隐藏标题栏后不预留整条顶部空间；系统窗口按钮位于右上角，该区域不得放置 UI。

## 移植不变量（沿用上游，不得违反）

1. **启用前 CA 必须 `Ready`**，否则不写任何 Cursor 文件。
2. **停用顺序：先清 `settings.json`，再停代理。** 反过来会让 Cursor 打到已关闭的端口。
3. **清理残留只认“托管签名 + loopback”**，绝不删用户或企业配置的代理。
4. **真实登录不覆盖。** 只有“本来就是本应用签发的 token”才允许修复会员缓存。
5. **设置文件按 JSONC 读、原子写（temp + rename）**，因为 Cursor 可能正开着。
6. **只 MITM `*.cursor.sh`**，其他主机纯隧道；命中白名单才改写到本地。
7. **状态只读接口不返回错误。** 自愈失败记日志，让 UI 显示 `degraded`，不要抛错。
8. **路径与端口发生变化时必须持久化**，否则 Cursor 的 `http.proxy` 会指向死端口。
9. 不提交任何真实密钥；测试一律指向临时目录，不读 `~/Library/Application Support/Cursor`。
10. **用户可见文案只放 `locales/`**，界面与 Rust 都走 `t()` / `t!`。

## 与上游不同时的处理

允许差异，但必须同时满足：

- 差异写在 `apps/desktop/docs/<步骤>.md` 的差异表里，说明**为什么**，而不只是“不一样”；
- 差异不能削弱上面的不变量；
- 上游有测试覆盖的行为，本仓库要有对应测试。

## 命名（Cursor-BYOK-Next）

| 位置 | 值 |
|---|---|
| 应用名 / 窗口标题 | `Cursor-BYOK-Next`（`nsh.json` `name`） |
| Bundle id | `dev.cursorbyoknext.app`（`nsh.json` `id`） |
| Crate | `nsh-app-cursor-byok-next` |
| TSX 导入 | `cursor-byok-next/native` |
| 应用数据目录 | `~/.cursor-byok-next`（`harness.json`、`ca/`、`providers.json`、`calls.db`） |
| CA 主题 | `Cursor-BYOK-Next Local CA` / `Cursor-BYOK-Next` |
| Linux 锚文件 | `cursor-byok-next-local-ca.crt` |

上游 `cursor-byok` 的名字只作为移植来源出现在对照表里，不作为本应用的标识。

改名带来的唯一运行时后果：数据目录从 `~/.cursor-byok-nsh` 变成 `~/.cursor-byok-next`，旧 CA 与 `harness.json` 不再被读取。升级后需要在接管页重新初始化并信任 CA（系统里旧的 `Cursor BYOK Local CA` 可手动删除），接管开关回到“关”。

## 常用命令

```sh
# 仓库根
npm run preflight # 发版硬性预检：版本/格式/clippy/架构/测试/nsh check+build+test
cargo check --workspace --all-targets
cargo test --workspace
cargo test -p cursor-protocol-extractor
cargo test -p cursor-capture
cargo clippy --workspace --all-targets --all-features # BeautifulRust lint 表，见下方
deslop-please --all-features # 架构检查（需 rust-analyzer 组件），见下方
cargo fmt --all

# 桌面 mixed 应用
cd apps/desktop
nsh check        # crate + TSX 类型检查
nsh test         # crate 单测 + *.test.tsx
nsh run          # 看真实界面
nsh package --target macos
```

打 `v*` 标签前必须在本机跑 `npm run preflight` 并全绿：它要求工作区干净、当前在 `main`、`HEAD` 是 `origin/main` 的后代、目标标签尚不存在，且 `nsh` / Rust 版本与仓库钉住的一致。它只覆盖宿主平台的 clippy，Linux / Windows 的 `cfg` 分支与五平台打包仍由 CI 负责。

改了 Rust 导出签名后 `nsh check` 会重写 `.nsh/types/cursor-byok-next/native.d.ts`，该文件不要手改。

## Lint 配置

仓库根 `Cargo.toml` 的 `[workspace.lints]` 与 `clippy.toml` 是 BeautifulRust 的 lint 表，每个成员用 `[lints] workspace = true` 继承。

- 目标形态已经达成：`cargo clippy --workspace --all-targets --all-features -- -D warnings` 全绿，改动后必须保持全绿。
- 本地与 CI 用同一个 Rust：根 `rust-toolchain.toml` 的 `channel` 与 workflow 的 `RUST_TOOLCHAIN` 都是 `1.100.0`（`.github/workflows/{ci,release}.yml`）。新 stable 会新增 lint，改版本要连同它要求修复一起提；否则同一个提交本地绿、CI 红。
- 关掉一条要写原因：`#[expect(clippy::unwrap_used, reason = "…")]`；`#[allow]` 会被 `allow_attributes` 拦下。`#[expect]` 只在真正还会触发时写，多余的 expectation 本身也是一条告警。
- 生成代码（prost 输出）在 `src/protocol/proto.rs` 的 `include!` 外层统一豁免，不在 crate 根放宽。产物落在 `src/protocol/.generated/`（git 忽略的构建输出），不写 `OUT_DIR`：hash 目录会随重建失效，编辑器标签页跟着变成“文件不存在”。
- 三个成员都是应用（桌面 app + 两个 CLI），所以 BeautifulRust 标注 `[lib]` 的 lint（`missing_docs`、`missing_errors_doc`、`missing_panics_doc`、`unreachable_pub`、`exhaustive_enums`）已按表内说明去掉；哪天真出库 crate 再加回来。
- CLI 入口用 `#![expect(clippy::print_stdout, clippy::print_stderr, reason = …)]` 显式豁免打印。
- `cargo fmt --all` 之后再提交；本仓库没有自定义 `rustfmt.toml`，用默认风格。

## 架构检查（deslop-please）

使用 [`deslop-please`](https://github.com/deterministic-machines/deslop-please) 检查模块边界与代码结构（`module-cycle`、`tangle`、`field-leak`、`shallow-module`、`wide-directory`、`long-file`）。

- 目标形态已经达成：`deslop-please --all-features` 全绿（`deslop-please: ok`），不使用 `.deslop-please.allow` 掩盖结构债务，改动后必须保持全绿；涉及平台 `cfg` 分支时可加 `--target <triple>`（如 `x86_64-unknown-linux-gnu`、`x86_64-pc-windows-msvc`）交叉验证。
- `deslop-please` 报出的错误必须从第一性原理做架构重构，不做机械搬运隐藏问题：
  - `module-cycle` & `tangle`：审视预期的抽象分层与依赖方向，确定每个模块所处的层级。
  - `field-leak` & `shallow-module`：追问这些字段与公开函数为何存在、调用模式是什么，将实现细节整体收敛在窄接口之后，而非逐个打补丁。
  - 较大的结构调整前，先画架构对照图说明重构前后的边界变化。

