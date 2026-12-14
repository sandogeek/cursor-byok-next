# Cursor-BYOK-Next

<img align="right" src="./apps/desktop/assets/icon.svg" width="72" alt="">

Use your own model API in **Grok Build** (formerly Cursor). Add a provider, select its model in the editor’s model picker, and use it in your next conversation. Supported chat APIs are OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Gemini GenerateContent.

**[Download the desktop app](https://github.com/sandogeek/cursor-byok-next/releases/latest)** · [Quick start](#quick-start) · [简体中文](./README-CN.md)

> Unofficial project, not affiliated with Cursor.

## Install

Download and extract the archive for your platform, then open **Cursor-BYOK-Next**. You don’t need Rust or NSH to run the release build.

- **macOS 14+** — Apple Silicon (`macos-aarch64`) or Intel (`macos-x86_64`). The app is ad hoc signed but not notarized; Gatekeeper may ask for confirmation on first launch.
- **Windows 10 version 1809 or later** — `windows-x86_64`.
- **Linux** — `linux-x86_64` or `linux-aarch64`; requires GTK 4.14+ and glibc 2.39+ (for example, Ubuntu 24.04).

## Quick start

1. **Add a model.** Under **Providers → Add provider**, enter a name, your provider’s base URL, and an API key. Use **Fetch models** or enter a model ID manually. Select the matching API protocol (or use **Detect APIs**) and save. If you already use [Magpie](https://github.com/yetone/magpie), you can enable the built-in **Local Magpie** provider instead; it reads your local model list without modifying it.
2. **Trust the local CA.** Open the **Cursor** status card at the bottom of the sidebar and select **Initialize CA**. Choose **Install local CA…**, review the command, and run it in your terminal. Return to the app and refresh. The app does not execute the command or ask for your administrator password.
3. **Enable takeover.** Once the CA is ready, turn on the switch in the status card. This writes a managed proxy entry to the editor’s `settings.json` and, when a standard Cursor installation is found, adds a proxy hook to its background `agent-host-daemon` (`daemon.cjs`) with a local backup so Agents Window can use the local proxy without injecting proxy environment variables into Cursor’s main process. Turning takeover off removes the hook and preserves changes outside the managed block. **Running Agents Window processes do not automatically switch proxies.** Finish active tasks before toggling takeover, then restart Cursor. If the old background service is still running, restart it too.
4. **Verify the first call.** In Grok Build’s model picker, select the model you added and send a message. Open **Calls** in Cursor-BYOK-Next to check which model handled the request and whether it completed. If the model is missing from the picker, check that the provider, key, and model are all enabled.

Using the native **Grok CLI**? The takeover dialog also offers `grokk`, an optional launcher that uses the local proxy without changing the original `grok` command.

## Usage and cost

**Overview** summarizes the calls recorded on this machine. Filter by model or date range to see call counts, token usage, cache hit rate, and estimated cost. For an individual request, open **Calls** instead.

![Overview showing token usage, cache hit rate, estimated cost, and daily activity](./images/overview.png)

## What stays on your machine

- **Traffic.** The local proxy decrypts HTTPS only for `*.cursor.sh`. Only allowlisted requests are routed to the local service; other hosts are tunneled without decryption. When you use a custom model, its configured API receives the model request, including the prompt and any context sent with it.
- **Files.** Release builds use `~/.cursor-byok-next/` by default. `providers.json` holds custom provider keys; `ca/` contains the local certificate and its private key. Do not share either. `calls.db` holds call records. If you enable detailed logging in **System settings**, it can also contain request and response bodies, even though authentication headers are filtered out.
- **Turning takeover off.** Use the same sidebar switch. The app removes its managed loopback proxy entry **before** stopping the proxy. Cleanup does not remove unrelated proxy settings.

## Build from source

The desktop app uses Rust and Native Shell (NSH). Install [rustup](https://rustup.rs/) and the [NSH CLI 0.9.0](https://github.com/longbridge/nsh/releases/tag/v0.9.0). The repository pins Rust 1.100.0 in [`rust-toolchain.toml`](./rust-toolchain.toml). For Linux build dependencies, see the [desktop packaging workflow](./.github/actions/package-desktop/action.yml).

From the repository root:

```sh
cd apps/desktop
nsh run
```

Development builds use `~/.cursor-byok-next-dev/` by default, separate from release data. For workspace checks, desktop tests, and packaging commands, see the [contributor guide](./AGENTS.md).

## Further reading

- [Custom providers](./apps/desktop/docs/CUSTOM_PROVIDERS.md) and [Local Magpie](./apps/desktop/docs/LOCAL_MAGPIE.md) — API protocols, model discovery, and multi-key rotation.
- [System settings](./apps/desktop/docs/SYSTEM_SETTINGS.md) and [call logging](./apps/desktop/docs/MODEL_CALLS.md) — model picker options, data locations, and log retention.
- [Local takeover](./apps/desktop/docs/CURSOR_TAKEOVER.md), [inference routing](./apps/desktop/docs/LOCAL_LOOP.md), and [protocol notes](./docs/protocol/README.md) — how an editor request reaches a provider.
- [Sandbox build cache](./docs/cursor-sandbox-mbx.md) — using `mbx` when building inside the Grok Build agent sandbox.

## Credits and license

The local takeover is ported from [hainuoli/cursor-byok](https://github.com/hainuoli/cursor-byok), based on [leookun/cursor-byok](https://github.com/leookun/cursor-byok). [Magpie](https://github.com/yetone/magpie) inspired the provider screens. Thanks to the [LINUX DO](https://linux.do/) community.

[MIT License](./LICENSE) · [Third-party notices](./THIRD-PARTY-LICENSES.md) · [Report a vulnerability privately](./SECURITY.md)
