# Cursor-BYOK-Next 开发约定

本仓库处于 beta，不保留向后兼容：直接替换旧实现，不加兼容层、旧路径回退、数据迁移或双份默认值。旧配置、CA、数据库需要重建时就重建。安装与使用见 [README-CN.md](README-CN.md)。

## 接管不变量

1. **启用**：CA 状态必须为 `Ready`，否则不写任何 Cursor 文件。
2. **停用**：先从 `settings.json` 清除托管代理，再停代理，避免 Cursor 连到已关闭的端口。
3. **清理**：仅当「托管签名」和「loopback 地址」同时匹配时才清理；不删除用户或企业的代理设置。
4. **登录**：不覆盖真实登录；仅当现有 token 由本应用签发时才可修复会员缓存。
5. **读写**：Cursor 设置按 JSONC 读取，写入用临时文件加原子重命名；路径或端口变更必须持久化。
6. **流量**：只对 `*.cursor.sh` 做 MITM，且仅白名单请求可改写到本地；其他主机只做隧道转发，不解密。
7. **状态**：只读状态接口不向调用方返回错误；自愈失败记日志，UI 显示 `degraded`。
8. **隔离**：不提交真实密钥。测试用临时目录，不读写真实 Cursor 配置、CA 或应用数据。

## 改动入口

```text
apps/desktop/                    # NSH 桌面应用；App.tsx 恢复界面偏好后挂载
├── src/lib.rs                   # Rust → TSX 原生接口：cursor-byok-next/native
├── src/harness/                 # 接管生命周期、CA、代理与 Cursor 文件
├── src/backend/                 # 接管后接收 Cursor 请求的本地 HTTP 服务
├── src/loop_service/            # 将客户端 Agent loop 接到配置的供应商
├── src/protocol/                # Cursor 协议编解码与生成类型入口
├── src/providers/               # 供应商配置、模型发现、协议适配与推理
├── src/calls/                   # 调用记录的生命周期与 SQLite 存储
├── src/screens/、src/ui/        # TSX 页面与共用控件
├── locales/                     # zh-CN / en-US 用户可见文案
└── docs/                        # 按功能查移植记录与实现约束
crates/cursor-protocol-extractor/ # 从 Cursor JS bundle 提取协议
crates/cursor-capture/            # Cursor API 抓包调试器
protocols/cursor/                 # Cursor protobuf 定义
```

- **状态只有一个所有者。** Rust 管协议、文件、套接字、数据库和代理；TSX 管展示与交互。Rust getter 不触发重绘，TSX 用 signal 镜像，写入一律调用原生方法。
- **界面**：用户可见文案只放 `apps/desktop/locales/`，TSX 用 `t()`，Rust 用 `t!`。Windows 隐藏标题栏后不预留整条顶部空间，也不在右上角系统窗口按钮区域放控件。
- **生成物**：改 Rust 导出签名后，在 `apps/desktop/` 运行 `nsh check` 重新生成 `.nsh/types/cursor-byok-next/native.d.ts`，不要手改。prost 产物留在 `src/protocol/.generated/`，不改用 `OUT_DIR`；生成代码的 lint 豁免只放在 `src/protocol/proto.rs` 的 `include!` 外层。
- **技能**：NSH 开发查 [.agents/skills/nsh](.agents/skills/nsh/SKILL.md)，界面改动先读[设计指南](.agents/skills/nsh-design-guides/SKILL.md)。两者是只读参考；升级时用 [nsh-upgrade](.agents/skills/nsh-upgrade/SKILL.md) 按固定版本同步。

## 移植与命名

- 接管的上游参照是同一工作区 `cursor-byok` 仓库中的 `server/src/local_app/`。每一步移植都在 [apps/desktop/docs/](apps/desktop/docs/) 对应文档记录目录映射、不变量，并在差异表中逐行说明与上游不同之处及原因。差异不得削弱不变量；上游已测行为必须有本仓库对应测试。
- 字段由谁写、谁读、可能取值和证据放在 [docs/protocol/](docs/protocol/README.md)，不混入移植记录。动效只体现在代码与设计清单，不另写 Motion inventory。
- 应用名和窗口标题用 `Cursor-BYOK-Next`，Bundle ID 用 `dev.cursorbyoknext.app`，crate 用 `nsh-app-cursor-byok-next`。上游名 `cursor-byok` 只标识移植来源，不作本应用标识。
- 默认数据目录：发布版 `~/.cursor-byok-next/`，开发版 `~/.cursor-byok-next-dev/`，不回退到旧目录。CA 主题为 `CN=Cursor-BYOK-Next Local CA, O=Cursor-BYOK-Next`；Linux 锚文件为 `cursor-byok-next-local-ca.crt`。

## 验证与发布

按改动选验证入口：两个 CLI 用 Cargo 测试；桌面应用用 `nsh test` 覆盖 Rust 和 TSX。Rust 改动提交前格式化，并保持以下 Clippy 和架构检查全绿。

```sh
# 仓库根目录
cargo fmt --all
cargo check --workspace --all-targets
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
deslop-please --all-features
cargo test --locked --workspace --all-targets --exclude nsh-app-cursor-byok-next

# 桌面应用
cd apps/desktop
nsh check                    # Rust 与 TSX 类型检查
nsh test                     # Rust 单测与 *.test.tsx
nsh run                      # 验证实际界面
nsh package --target macos   # 本机 macOS 打包
```

- **Lint**：成员继承根 `Cargo.toml` 的 `[workspace.lints]`，配置见 `clippy.toml`。只对实际触发的 lint 用 `#[expect(..., reason = "…")]`，不用 `#[allow]`；CLI 打印也只在入口豁免。新增对外发布的库时，恢复根配置注明的库专用 lint。
- **架构**：优先修改现有模块，不建平行抽象，不用 `.deslop-please.allow` 或机械搬文件绕过检查。遇到 `module-cycle` / `tangle` 先理顺分层与依赖方向；遇到 `field-leak` / `shallow-module` 按调用方需要收窄接口。较大重构前先画出改动前后的边界；涉及平台 `cfg` 时可用 `deslop-please --all-features --target <triple>` 验证。
- **工具链**：Rust 以 `rust-toolchain.toml` 为准，NSH CLI 与 `apps/desktop/Cargo.toml` 的 `nsh-core` 同版本；升级时同步 CI 与 release workflow 的版本，并一起修复新 lint。
- **发版**：打 `v*` 标签前，在仓库根目录运行 `npm run preflight`。必须在干净的 `main` 上，`HEAD` 包含 `origin/main` 的最新提交，目标标签本地和远端均不存在。本机通过后推送 `main`，等该提交 CI 通过再打标签；跨平台 Clippy 和五种桌面包由 CI 验证。详见[发布流程](apps/desktop/docs/GITHUB_CI.md)。
