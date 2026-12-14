# Cursor-BYOK-Next

<img align="right" src="./apps/desktop/assets/icon.svg" width="72" alt="">

在 **Grok Build**（原 Cursor）里使用你自己的模型 API。添加供应商后，就能在编辑器的模型选择器里选中它，直接开始对话。支持 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 和 Gemini GenerateContent 四种对话协议。

**[下载桌面版](https://github.com/sandogeek/cursor-byok-next/releases/latest)** · [快速上手](#快速上手) · [English](./README.md)

> 本项目为非官方项目，与 Cursor 无关。

## 安装

下载对应系统和架构的压缩包，解压后打开 **Cursor-BYOK-Next**。使用发布版不需要安装 Rust 或 NSH。

- **macOS 14 及以上**：Apple 芯片选 `macos-aarch64`，Intel 芯片选 `macos-x86_64`。应用采用 ad hoc 签名，未经 Apple 公证，首次打开时 Gatekeeper 可能要求确认。
- **Windows 10 1809 及以上**：选 `windows-x86_64`。
- **Linux**：按架构选 `linux-x86_64` 或 `linux-aarch64`。需要 GTK 4.14+ 和 glibc 2.39+，例如 Ubuntu 24.04。

## 快速上手

1. **添加模型。** 打开「供应商 → 添加供应商」，填写名称、供应商的 Base URL 和 API Key。点击「获取模型」勾选模型，或手动输入模型 ID；选好协议（不确定可点「检测协议」）后保存。已经在用 [Magpie](https://github.com/yetone/magpie) 的话，也可以直接启用内置的 **Local Magpie**，只读同步本机模型，不必重复配置。
2. **信任本地 CA。** 点击侧栏底部的「Cursor」状态卡，选择「初始化 CA」，再点「安装本地 CA…」。核对命令后，在终端中执行，回到应用刷新状态。应用不会代为执行命令，也不会索要管理员密码。
3. **开启接管。** CA 就绪后打开状态卡上的接管开关。应用会向编辑器的 `settings.json` 写入托管代理配置；若检测到标准安装目录中的后台 `agent-host-daemon`（`daemon.cjs`），会在本地备份原文件后为其追加代理钩子，使 Agents Window 无需向 Cursor 主进程注入代理环境变量即可走本地代理。停用时会移除钩子并保留托管块之外的改动。**已经运行的 Agents Window 后台进程不会自动切换代理**，请先完成在途任务，切换接管后重启 Cursor；如果旧进程仍在运行，还需重启对应的后台服务。
4. **验证第一次调用。** 在 Grok Build 的模型选择器里选中刚添加的模型，发一条消息。回到 Cursor-BYOK-Next 的「调用详细」，查看实际调用的模型和完成状态。若选择器里没有该模型，先确认供应商、密钥和模型都已启用。

如果你用的是原生 **Grok CLI**，接管详情里还提供可选的 `grokk` 启动器：通过本地代理启动 CLI，不改变原有的 `grok` 命令。

## 查看用量和费用

「数据概览」根据本机调用记录统计。按模型或时间范围筛选，可查看调用次数、Token 用量、缓存命中率和预估费用；要排查某一次请求，则看「调用详细」。

![数据概览：Token 用量、缓存命中率、预估费用和每日活动](./images/overview.png)

## 接管范围与本地数据

- **哪些流量会被处理？** 本地代理只解密 `*.cursor.sh` 的 HTTPS 流量，只有白名单内的请求才会被转到本地服务；其他主机的流量只做隧道转发，不解密。使用自定义模型时，提示词和随请求附带的上下文会发给你配置的模型 API。
- **哪些文件不应分享？** 发布版默认使用 `~/.cursor-byok-next/`。`providers.json` 保存自定义供应商的密钥，`ca/` 存放本地证书和私钥，两者都不要分享。`calls.db` 保存调用记录；在「系统设置」开启详细记录后，鉴权头虽然会被过滤，请求和响应正文仍可能保存在库中。
- **如何关闭？** 关闭侧栏的接管开关即可。应用会**先移除自己写入的本地回环代理配置，再停止代理**；清理时不会删除其他代理设置。

## 从源码运行

桌面应用使用 Rust 和 Native Shell（NSH）。先安装 [rustup](https://rustup.rs/) 和 [NSH CLI 0.9.0](https://github.com/longbridge/nsh/releases/tag/v0.9.0)。仓库通过 [`rust-toolchain.toml`](./rust-toolchain.toml) 固定使用 Rust 1.100.0；Linux 编译依赖见[桌面打包流程](./.github/actions/package-desktop/action.yml)。

从仓库根目录运行：

```sh
cd apps/desktop
nsh run
```

开发版默认使用 `~/.cursor-byok-next-dev/`，与发布版数据隔离。工作区检查、桌面测试和打包命令见[开发指南](./AGENTS.md)。

## 延伸阅读

- [自定义供应商](./apps/desktop/docs/CUSTOM_PROVIDERS.md)与 [Local Magpie](./apps/desktop/docs/LOCAL_MAGPIE.md)：协议选择、模型发现与多密钥轮询。
- [系统设置](./apps/desktop/docs/SYSTEM_SETTINGS.md)与[调用记录](./apps/desktop/docs/MODEL_CALLS.md)：模型选择器选项、数据位置与日志保留策略。
- [本地接管](./apps/desktop/docs/CURSOR_TAKEOVER.md)、[推理路由](./apps/desktop/docs/LOCAL_LOOP.md)与[协议笔记](./docs/protocol/README.md)：从编辑器请求到供应商调用的完整路径。
- [沙盒构建缓存](./docs/cursor-sandbox-mbx.md)：在 Grok Build 的 Agent 沙盒内使用 `mbx` 加速编译。

## 致谢与许可

本地接管移植自 [hainuoli/cursor-byok](https://github.com/hainuoli/cursor-byok)，其上游为 [leookun/cursor-byok](https://github.com/leookun/cursor-byok)。供应商界面参考了 [Magpie](https://github.com/yetone/magpie)。感谢 [LINUX DO](https://linux.do/) 社区。

[MIT 许可证](./LICENSE) · [第三方许可声明](./THIRD-PARTY-LICENSES.md) · [私下报告安全漏洞](./SECURITY.md)
