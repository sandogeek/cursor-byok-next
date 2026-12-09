# Cursor-BYOK-Next

把 **Grok Build**（原 Cursor）接到你自己的模型 API：本地接管层用 Rust 写，界面是 NSH（Native Shell）桌面应用。

> Beta。配置格式、数据目录与本地 CA 在版本之间不保证稳定。
>
> Cursor 已更名为 Grok Build。本项目继续沿用 `Cursor-BYOK-Next` 作为应用名、包名与数据目录名。

<p align="center">
  <img src="apps/desktop/assets/icon.svg" width="128" alt="Cursor-BYOK-Next">
</p>

[English](./README.md) · 中文

## 做什么

Cursor-BYOK-Next 让 Grok Build 不使用内置模型，而是走你配置的模型 API。代理、CA、`settings.json` 与调用记录都在本机；API Key 只留在 `providers.json`。

```text
Grok Build agent-host
      │  经本地代理的 *.cursor.sh
      ▼
harness（Rust）           本地 CA、只 MITM *.cursor.sh、托管 settings.json
      │
      ▼
backend（Rust）           推理流、Bidi append、模型目录
      │
      ▼
providers（Rust）         你配置的供应商、多密钥轮询、协议适配器
      │
      ▼
你的 OpenAI / Anthropic 兼容 API
```

| 模块 | 位置 | 拥有什么 |
|---|---|---|
| 接管 | `apps/desktop/src/harness/` | 代理生命周期、本地 CA、`settings.json`、本地账号缓存 |
| local loop | `apps/desktop/src/loop_service/`、`backend/` | Grok Build 的推理流、模型目录、server config |
| 供应商 | `apps/desktop/src/providers/` | `providers.json`、多密钥轮询、`/models` 拉取、Chat Completions / Responses / Anthropic 适配器、只读的 Local Magpie 同步 |
| 调用记录 | `apps/desktop/src/calls/` | 每次供应商调用的 SQLite 记录 |
| 界面 | `apps/desktop/App.tsx`、`src/screens/`、`src/ui/` | 镜像 Rust 状态的 TSX 屏幕 |
| 调试工具 | `crates/cursor-capture/`、`crates/cursor-protocol-extractor/` | 抓包调试器与 proto 提取器 |

Rust 是代理、CA、Grok Build 设置与数据库的唯一写者；TSX 只持有镜像并调用方法。

## 数据概览

**Overview** 页按所选时间范围汇总：堆叠的 Token 用量图、缓存命中率、LLM 调用次数、Token 用量、预估费用，以及一整年的贡献日历。全部由本机调用记录计算。

![Cursor-BYOK-Next 数据概览](images/overview.png)

## 环境要求

- macOS 14+、Windows 10 1809+，或 GTK 4.14+ 与 glibc 2.39 的 Linux（Ubuntu 24.04 及以后）
- 从源码构建需要 Rust 1.97+ 与 `nsh` CLI 0.8.1

## 安装

发布包由本仓库的 Releases 提供。macOS 包是 ad hoc 签名、未公证，首次启动 Gatekeeper 会要求确认。

## 构建

```sh
curl -fsSL https://nsh.dev/install.sh | sh    # NSH CLI；Windows：irm https://nsh.dev/install.ps1 | iex

cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all

cd apps/desktop
nsh check        # crate + TSX 类型检查
nsh test         # crate 单测 + *.test.tsx
nsh run          # 真实窗口
nsh package --target macos
```

## 使用

1. 打开 **接管页**，初始化本地 CA。
2. 从弹窗复制安装命令，在终端执行并信任证书。应用只复制命令，不执行、不申请密码。
3. 打开接管开关。这会向 Grok Build 的 `settings.json` 写入一条托管代理；Grok Build 正在运行的话需要重启。
4. 在 **Providers** 页添加你的网关：Base URL、API Key、检测协议，再勾选要暴露的模型。
   内置的只读 **Local Magpie** 项不用填地址，它镜像本机 [Magpie](https://github.com/yetone/magpie) 的存储。
5. 在 Grok Build 的模型选择器里选这些模型。

关闭接管时先清 `settings.json` 再停代理，Grok Build 不会指向已关闭的端口；清理只删本应用写过的那一条。

## 数据目录

```text
~/.cursor-byok-next/
├── harness.json            接管意图、首选端口、上次实际端口
├── desktop.json            Dock 图标与静默启动
├── instance.lock           同一数据目录只允许一个实例
├── ca/                     本地 CA 证书与私钥
├── calls.db                调用记录与详细日志开关
├── catalog.json            模型选择器设置
└── providers.json          供应商、密钥与已启用的模型
```

CA 私钥不出本机。API Key 只在 `providers.json`（权限 0600）；调用记录不保存鉴权头。

## 文档

- `docs/protocol/`：Cursor 协议字段的含义与证据
- `docs/cursor-sandbox-mbx.md`：在 Cursor / Grok Build 沙盒中使用 `mbx` 编译缓存的配置说明
- `apps/desktop/docs/`：每一步的移植记录（目录映射、与上游的每一处刻意差异及原因、必须保持的不变量）

## 致谢

Cursor-BYOK-Next 移植 [cursor-byok](https://github.com/hainuoli/cursor-byok) 的本地接管，后者基于
[leookun/cursor-byok](https://github.com/leookun/cursor-byok)。供应商页参照
[Magpie](https://github.com/yetone/magpie)，内置的 Local Magpie 供应商读取本机 Magpie 的存储文件。

以 [MIT License](./LICENSE) 发布；上游版权与许可声明保留在 [Third-Party Licenses](./THIRD-PARTY-LICENSES.md)。

感谢 [LINUX DO](https://linux.do/) 社区。

## 安全

请私下报告漏洞，见 [SECURITY.md](./SECURITY.md)。