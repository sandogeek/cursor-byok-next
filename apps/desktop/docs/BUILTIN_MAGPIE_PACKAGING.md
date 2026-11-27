# 内置 Magpie 的源码与 UI bundle 归属

状态：**已选定方案 A，未实施**（2026-11-27）。

`crates/builtin-magpie/` 拥有 Magpie 源码、打包逻辑和嵌入宿主的 `.byokplugin`。`apps/desktop/` 只消费内置包，不再负责编译 Magpie。UI 使用固定版本的 `nsh build --release` 生成，`bundle.js` 不进 git。

## 1. 现状与实测依据

- `apps/desktop/build.rs` 调 `plugin_compile.rs`，后者既擦除宿主 SDK 的 TS，也编译 Magpie、打 zip、把当次文件哈希写回源树。消费者只有 `src/plugins/catalog/install.rs`，通过 `include!` 读取 `bundled_plugins.rs`，用于播种、升级与校验。
- 本机 `nsh 0.6.1 (2f51d86)`、相同输入下，连续两次 dev 构建均为 6867 B（SHA-256 `a21686d0…d7bfd`），与原 `ui/bundle.js` 一致；连续两次 release 构建均为 4251 B（`7d0951c1…f13121`，`development:false`）。这是本机结果，不是跨平台保证。
- CLI 在 UI 入口旁生成 `.nsh/`，默认产物在 `.nsh/out/`。根 `.gitignore` 已忽略 `.nsh/`。宿主使用 `Bundle::source(code)`，不使用 `.nshc`；缺少 `plugin.json` 声明的 `ui.entry` 会导致安装被拒。
- 移动前，宿主的 `tsconfig.json` 同时覆盖 UI 与后台 TS；迁移后两者必须各自接受类型检查，不能把 oxc 擦除成功当作检查通过。

## 2. 目标目录与迁移边界

```text
crates/builtin-magpie/             内置插件源码与发行包
├── Cargo.toml                    publish = false，继承 workspace lints
├── build.rs                      检查 UI 构建产物，编译后台，生成归档与版本表
├── src/lib.rs                    导出 BUNDLED_PLUGINS、BundledPlugin、BundledPluginVersion
├── src/compile.rs                构建期 TS 擦除，不引入运行时依赖
├── tests/compile.rs              迁入原有三个编译测试
├── plugin.json                   插件身份、版本和入口
├── hashes.json                   经发布包核实的逐文件哈希，只读入库
├── assets/magpie.svg             插件图标
├── magpie/                       后台 main/catalog/provider/resources.ts 与独立 tsconfig
└── ui/                           NSH 子应用 App.tsx、nsh.json、可选 assets/

apps/desktop/                     宿主
├── build.rs                      保留 protos 与 sdk_modules；SDK 是宿主提供的 VM 模块
├── src/plugins/catalog/install.rs 改为导入 builtin_magpie::BUNDLED_PLUGINS
└── tests/lockfile.rs             保留 quickjs-jit-sys 锁版本断言
```

迁移后删除 `apps/desktop/plugins/build-in/` 和 `apps/desktop/plugin_compile.rs`。根 workspace 加入新 crate；宿主把它作为普通路径依赖。Magpie 的 `oxc / serde_json / sha2 / zip / hex` 属于新 crate 的构建依赖；宿主构建依赖保留 `oxc / prost-build / protoc-bin-vendored`。迁移编译测试时保留实际执行测试所需的 dev 依赖。

## 3. 构建与打包

**本地和 CI 使用同一个仓库级构建入口。** 该入口检查后台 TS，在 `ui/` 执行 `nsh check`、`nsh build --release`，成功后记录 UI 输入清单及其摘要、NSH 版本、release 模式和 bundle 摘要。记录与 bundle 同为忽略的构建产物。后台类型配置只映射 `cursor-byok-next:*` 到 `apps/desktop/src/plugins/sdk/`，不继承宿主生成的 `.nsh/tsconfig.json`，也不引入宿主 UI 全局类型。后台检查命令须先在干净检出验证，再接入 CI。

`builtin-magpie/build.rs` 校验这份记录，**缺失、输入过期、工具版本或产物不符均失败**，报错给出同一重建入口。Cargo 应跟踪 UI 输入目录、记录和 bundle，覆盖文件新增、删除和修改；不能只追踪现有的 `bundle.js`。普通 Cargo 构建只写 `OUT_DIR`，不回写源树。

包内容只有以下映射：

- `plugin.json`、`assets/**`、`ui/assets/**` 保持原路径。
- `magpie/*.ts` 擦除为 `magpie/*.js`，不重复添加 `magpie/` 前缀。
- `ui/.nsh/out/bundle.js` 映射到清单声明的 `ui/bundle.js`。不打包 `hashes.json`、TS/TSX 源码、`nsh.json`、source map 或 `.nshc`。

按包内路径排序，以固定时间戳和 Deflated 压缩写 zip，并在 `OUT_DIR` 生成供 `include_bytes!` 使用的归档与版本表。宿主安装流程和包内路径不变。

## 4. 开发与发布的哈希规则

**开发校验回答“是不是这次构建的文件”；发布校验回答“是不是这个版本已经发行的文件”。** 两者不能共用一张先被当前值覆盖、再拿来比对的表。

- 本地构建：把当次包的逐文件哈希注入内存中的当前版本，确保新播种的开发副本可验证；不修改 `hashes.json`。
- 发布构建：解开实际待发布归档，对照已提交的 `hashes.json` 核对完整路径集合和每个文件的摘要。条目缺失或不一致即停止发布。新版本由显式记录命令追加并提交；已有版本不得覆盖。
- dev 切 release 时把 `plugin.json` 与 `ui/nsh.json` 一起升到 `0.2.0`。旧构建曾自动写历史，因此先从真实发布包核实 `0.1.0` 再保留，不把工作树里的条目当作发布证据。合成的 `0.0.1` 不作为发布历史；若仅用于覆盖升级行为，移入测试夹具并保留行为断言。

## 5. 落地顺序与验收

1. 先跑通统一入口与后台类型检查，再迁移源码、打包逻辑和编译测试。在同一迁移中切换宿主导入、移除旧路径，不保留两条打包管线。
2. `.github/workflows/ci.yml` 的 `rust`、`package` 以及 `release.yml` 的 `publish` 在安装固定版本 NSH 后调用统一入口，先于会触发 `build.rs` 的 clippy、deslop、test 和 package 步骤。发布任务额外执行归档哈希校验。
3. 更新 `AGENTS.md` 的目录树、`PLUGIN_UI_EXTENSIONS.md` 的包与历史路径、`GITHUB_CI.md` 的构建顺序；实施后再将本文改为移植记录。

验收：

- [ ] 干净检出可由统一入口完成构建；后台 TS 类型错误会使入口失败。完整构建后工作树无新增改动。
- [ ] 已构建后修改 `App.tsx`，不重建 UI 时 Cargo 拒绝旧 bundle；重建后通过。缺 bundle 或换成 dev bundle 同样被拒。
- [ ] 解包确认含 `assets/magpie.svg`、`magpie/main.js` 和 `ui/bundle.js`，包内路径与 §3 相符。用三个 CI 平台各自生成的发布包核对同一份逐文件哈希。
- [ ] 修改已记录版本的任一文件、添加或移除文件都不能通过发布校验；经核实的旧发布副本仍能正确识别，本地新播种的副本也可验证。
- [ ] 保留 `magpie_bundled_ui_view_persists_notes_and_emits_events`；补测实际 release bundle 通过 `Engine::start` 在 `plugin_view_policy()`（`harden: true`）下渲染。
- [ ] `cargo test -p builtin-magpie`、宿主 catalog/install 与 lockfile 测试、`nsh check`、`nsh test`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`deslop-please --all-features` 通过，CI 与 release 打包顺序验证通过。
