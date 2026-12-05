# 内置 Magpie 的源码与 UI bundle 归属

状态：**已实施**（2026-11-28，声明式 UI `esbuild` 管线；2026-11-29 业务页面归插件，Magpie 0.4.0 声明 `gateways` View；2026-11-30 0.4.1 修正 View 读取资源 `state.status`；2026-12-04 0.4.2 已连接网关始终可移除；2026-12-05 0.4.3 表单消费 `connect.fields`，URL 校验只走 Magpie `submit`）。

`crates/builtin-magpie/` 拥有 Magpie 源码、打包逻辑和嵌入宿主的 `.byokplugin`。`apps/desktop/` 只消费内置包，不再负责编译 Magpie。UI 改为基于 `@cursor-byok/plugin-ui`（`jsxImportSource: "@cursor-byok/plugin-ui"`）编写 React TSX，经 `tsc --noEmit` 与 `esbuild`（production ESM，`NODE_ENV="production"`）生成 `ui/dist/bundle.js`，打包成品与 `dist/` 不进 git。

## 1. 现状与实测依据

- `apps/desktop/build.rs` 调 `plugin_compile.rs`，后者既擦除宿主 SDK 的 TS，也编译 Magpie、打 zip、把当次文件哈希写回源树。消费者只有 `src/plugins/catalog/install.rs`，通过 `include!` 读取 `bundled_plugins.rs`，用于播种、升级与校验。
- 本机 `nsh 0.6.1 (2f51d86)`、相同输入下，连续两次 dev 构建均为 6867 B（SHA-256 `a21686d0…d7bfd`），与原 `ui/bundle.js` 一致；连续两次 release 构建均为 4251 B（`7d0951c1…f13121`，`development:false`）。这是本机结果，不是跨平台保证。
- CLI 在 UI 入口旁生成 `.nsh/`，默认产物在 `.nsh/out/`。根 `.gitignore` 已忽略 `.nsh/`。宿主使用 `Bundle::source(code)`，不使用 `.nshc`；缺少 `plugin.json` 声明的 `ui.entry` 会导致安装被拒。
- 移动前，宿主的 `tsconfig.json` 同时覆盖 UI 与后台 TS；迁移后两者必须各自接受类型检查，不能把 oxc 擦除成功当作检查通过。

## 2. 目标目录与迁移边界

```text
crates/builtin-magpie/             内置插件源码与发行包
├── Cargo.toml                    publish = false，继承 workspace lints（无运行时依赖）
├── .gitattributes                强制 LF 行尾，保证三平台输入字节一致
├── build.rs                      检查 UI 构建回执与 release bundle，编译后台，生成归档与版本表
├── src/lib.rs                    导出 BUNDLED_PLUGINS、BundledPlugin、BundledPluginVersion
├── src/compile.rs                构建期 TS 擦除（由 build.rs 与 tests/compile.rs 通过 #[path] 复用）
├── tests/compile.rs              迁入原有三个编译测试 + 包布局/哈希校验/release 核对测试
├── plugin.json                   插件身份、版本（0.4.3）、`gateways` View 与卡片 action
├── hashes.json                   经发布包核实的逐文件哈希（保留 0.2.0 / 0.3.0 / 0.4.0 / 0.4.1 / 0.4.2 / 0.4.3），只读入库
├── assets/magpie.svg             插件图标
├── magpie/                       后台 main/catalog/provider/resources.ts、globals.d.ts 与独立 tsconfig.json
└── ui/                           声明式 React TSX（jsxImportSource: @cursor-byok/plugin-ui）、tsconfig.json、dist/（被忽略）

apps/desktop/                     宿主
├── build.rs                      保留 protos 与 sdk_modules；SDK 是宿主提供的 VM 模块
├── src/plugins/catalog/install.rs 改为导入 builtin_magpie::BUNDLED_PLUGINS
└── tests/lockfile.rs             保留 quickjs-jit-sys 锁版本断言

.github/scripts/builtin-magpie.mjs
├── build                         统一构建入口：SDK/UI/后台 tsc 类型检查 → esbuild release 打包 → 写 ui/dist/build-receipt.json
├── verify                        解包实际 .byokplugin 归档对照 committed hashes.json 校验
└── record                        显式记录新版本逐文件哈希到 hashes.json（拒绝覆盖已有版本）
```

迁移后删除 `apps/desktop/plugins/build-in/`、`apps/desktop/plugin_compile.rs` 与 `ui/nsh.json`。根 workspace 加入 `packages/plugin-ui/`（npm workspaces）。Magpie 的 `oxc / serde_json / sha2 / zip / hex` 属于 `builtin-magpie` 构建依赖；宿主构建依赖保留 `oxc / prost-build / protoc-bin-vendored`。

## 3. 构建与打包

**本地和 CI 使用同一个仓库级构建入口。** 该入口依次执行 `@cursor-byok/plugin-ui`、Magpie UI 与 Magpie 后台的 `tsc --noEmit` 类型检查，并以 `esbuild`（`NODE_ENV="production"`、`jsxImportSource: "@cursor-byok/plugin-ui"`、production ESM）输出 `crates/builtin-magpie/ui/dist/bundle.js` 与 `ui/dist/build-receipt.json`（记录 `schema: 1`、`bundler: "esbuild"`、`release: true`、`bundlePath: "dist/bundle.js"`、`bundleSha256` 与 `ui/` + `packages/plugin-ui/src/` 输入清单）。后台类型配置只映射 `cursor-byok-next:*` 到 `apps/desktop/src/plugins/sdk/`，不继承宿主生成的 `.nsh/tsconfig.json`。

`builtin-magpie/build.rs` 校验这份记录，**缺失、输入过期（含 `packages/plugin-ui/src` 与 `ui/`）、bundler/release/路径或摘要不符，以及检测到开发模式 `jsxDEV` 均失败**，报错给出同一重建入口。普通 Cargo 构建只写 `OUT_DIR`，不回写源树。

包内容只有以下映射：

- `plugin.json`、`assets/**`、`ui/assets/**` 保持原路径。
- `magpie/*.ts` 擦除为 `magpie/*.js`，不重复添加 `magpie/` 前缀。
- `ui/dist/bundle.js` 映射到清单声明的 `ui/bundle.js`。不打包 `hashes.json`、TS/TSX 源码、`tsconfig.json`、source map。

按包内路径排序，以固定时间戳和 Deflated 压缩写 zip，并在 `OUT_DIR` 生成供 `include_bytes!` 使用的归档与版本表。宿主安装流程和包内路径不变。

## 4. 开发与发布的哈希规则

**开发校验回答“是不是这次构建的文件”；发布校验回答“是不是这个版本已经发行的文件”。** 两者不能共用一张先被当前值覆盖、再拿来比对的表。

- 本地构建：把当次包的逐文件哈希注入内存中的当前版本，确保新播种的开发副本可验证；不修改 `hashes.json`。
- 发布构建：解开实际待发布归档，对照已提交的 `hashes.json` 核对完整路径集合和每个文件的摘要。条目缺失或不一致即停止发布。新版本由显式记录命令追加并提交；已有版本不得覆盖。
- dev 切 release 时把 `plugin.json` 与 `ui/nsh.json` 一起升到 `0.2.0`。旧构建曾自动写历史，因此先从真实发布包核实 `0.1.0` 再保留，不把工作树里的条目当作发布证据。合成的 `0.0.1` 不作为发布历史；若仅用于覆盖升级行为，移入测试夹具并保留行为断言。

## 5. 实施对照与验收

落地细节与差异：

1. 统一仓库入口为 `.github/scripts/builtin-magpie.mjs`（`build` / `verify` / `record`），附单测 `.github/scripts/builtin-magpie.test.mjs`。后台 TS 检查通过 `nsh check crates/builtin-magpie/ui -- -p <abs>/magpie/tsconfig.json` 复用固定版本的 TypeScript 7（`tsgo`），不继承 `.nsh/tsconfig.json`，由 `magpie/globals.d.ts` 精确匹配 `vm/{globals,timers}.rs` 暴露的最小全局符号。
2. UI 构建回执写为 `crates/builtin-magpie/ui/.nsh/build-receipt.json`（已被 `.gitignore` 的 `.nsh/` 忽略），记录 `schema`、`nshVersion`、`release: true`、`bundlePath`、`bundleSha256` 与 `inputs` 清单；`build.rs` 同时校验 `bundle.js` 含 `"development":false` 且不含 `"development":true`。
3. `plugin.json` 与 `ui/nsh.json` 升至 `0.2.0`；`hashes.json` 通过 `record` 命令记录 `0.2.0` 真实解包哈希（移除合成的 `0.0.1` 与未核实的旧开发 `0.1.0`），`install.rs` 的升级提示单测 `bundled_update_prompt_when_installed_bundled_version_is_older` 改为构造测试夹具验证。
4. `.github/workflows/ci.yml` 的 `rust` / `package` 与 `release.yml` 的 `publish` 均在 `install-nsh` 后运行 `node .github/scripts/builtin-magpie.mjs build`；`release.yml` 的 `publish` 额外执行 `node .github/scripts/builtin-magpie.mjs verify` 并在 `nsh package` 时设置 `BUILTIN_MAGPIE_VERIFY_RELEASE=1`。
5. 已更新 `AGENTS.md` 目录树、`PLUGIN_UI_EXTENSIONS.md` 包与历史路径、`GITHUB_CI.md` 构建顺序。

验收（本机 macOS arm64 + `nsh 0.7.2` 实测，2026-11-27）：

- [x] 统一入口 `node .github/scripts/builtin-magpie.mjs build` 通过；后台 TS 类型错误使入口失败；完整构建后 `git status` 无多余未忽略改动。
- [x] 修改 `App.tsx` 不重建 UI 时 `cargo check -p builtin-magpie` 拒绝旧 bundle；重建后通过；dev bundle 与缺失 bundle 均被拒。
- [x] 解包确认含 `assets/magpie.svg`、`magpie/{main,provider,resources}.js`、`plugin.json`、`ui/bundle.js`（v0.4.1，`development:false`），不含源码、`hashes.json`、`nsh.json`、source map 或 `.nshc`；`record` 与 `verify` 核对通过。（Linux / Windows CI runner 三平台一致性待 PR 触发 CI 后由 runner 验证。）
- [x] `release_hash_verification_rejects_modified_added_or_removed_entries` 验证修改、新增、移除文件或未记录版本均不通过发布校验；测试夹具验证旧已核实版本与本地新播种副本均可识别。
- [x] `magpie_bundled_ui_view_drives_gateway_business_through_view_bridge` 验证实际 UI bundle 经 `plugin.business` 完成 snapshot / submit / refresh / remove，事件与响应均不含密钥；`magpie_bundled_release_ui_renders_gateway_view_under_declarative_vm` 验证 release bundle 通过 `Engine::start` 在 `plugin_view_policy()`（`harden: true`）下渲染 `gateways` View（加载态 → 添加表单 + 模型目录）。
- [x] `cargo test -p builtin-magpie`、`cargo test --workspace --all-targets`、`nsh check`、`nsh build`、`nsh test`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`deslop-please --all-features`、`node --test .github/scripts/*.test.mjs`、`node .github/scripts/check-release.mjs` 全部通过（注：含回环网络或访问 `~/.nsh` 的测试与脚本在沙箱外执行）。
