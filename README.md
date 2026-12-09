# Cursor-BYOK-Next

Bring your own model APIs to **Grok Build** (formerly Cursor), with a local
takeover written in Rust and an NSH (Native Shell) desktop UI.

> Beta. Configuration formats, data directories and the local CA are not stable
> between releases.
>
> Cursor has been renamed Grok Build. This project keeps `Cursor-BYOK-Next` as
> its app, package and data-directory name.

<p align="center">
  <img src="apps/desktop/assets/icon.svg" width="128" alt="Cursor-BYOK-Next">
</p>

English · [中文](./README-CN.md)

## What it does

Cursor-BYOK-Next makes Grok Build talk to a model API you configure instead of
the bundled one. The proxy, CA, `settings.json` and call log all live on this
machine; API keys stay in `providers.json`.

```text
Grok Build agent-host
      │  *.cursor.sh over the local proxy
      ▼
harness (Rust)            local CA, MITM for *.cursor.sh only, managed settings.json
      │
      ▼
backend (Rust)            inference stream, Bidi append, model catalog
      │
      ▼
providers (Rust)          your providers, multi-key rotation, protocol adapters
      │
      ▼
Your OpenAI- / Anthropic-compatible API
```

| Piece | Where | What it owns |
|---|---|---|
| Takeover | `apps/desktop/src/harness/` | Proxy lifecycle, local CA, `settings.json`, local account cache |
| Local loop | `apps/desktop/src/loop_service/`, `backend/` | Grok Build's inference stream, model catalog, server config |
| Providers | `apps/desktop/src/providers/` | `providers.json`, multi-key rotation, `/models` discovery, Chat Completions / Responses / Anthropic adapters, read-only Local Magpie sync |
| Call log | `apps/desktop/src/calls/` | SQLite records of every provider call |
| UI | `apps/desktop/App.tsx`, `src/screens/`, `src/ui/` | TSX screens mirroring Rust state |
| Debug tools | `crates/cursor-capture/`, `crates/cursor-protocol-extractor/` | Traffic capture and protobuf schema extraction |

The Rust side is the only writer of proxy, CA, settings and database state; TSX
holds a mirror and calls methods.

## Data overview

The **Overview** screen summarizes the selected time range: a stacked token-usage
chart, cache hit rate, LLM call counts, token usage, estimated cost, and a
year-long contribution calendar. All of it is computed locally from the call log.

![Cursor-BYOK-Next overview screen](images/overview.png)

## Requirements

- macOS 14+, Windows 10 1809+ or Linux with GTK 4.14+ and glibc 2.39 (Ubuntu 24.04 and later)
- To build: Rust 1.97+ and the `nsh` CLI 0.8.1

## Install

Releases are published from this repository. macOS packages are ad-hoc signed
and not notarized, so Gatekeeper asks for confirmation on the first launch.

## Build

```sh
curl -fsSL https://nsh.dev/install.sh | sh    # NSH CLI; Windows: irm https://nsh.dev/install.ps1 | iex

cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all

cd apps/desktop
nsh check        # crate + TSX type check
nsh test         # crate tests + *.test.tsx
nsh run          # the real window
nsh package --target macos
```

## Using it

1. Open the **takeover** screen and initialize the local CA.
2. Copy the install command from the dialog, run it in a terminal, and trust the CA.
   The app only copies the command; it never runs it or asks for a password itself.
3. Turn on takeover. This writes a managed proxy entry into Grok Build's `settings.json`.
   Restart Grok Build if it was running.
4. Add your gateway on the **Providers** screen: base URL, API key, detected
   protocol, then the models to expose. The built-in read-only **Local Magpie**
   item mirrors a local [Magpie](https://github.com/yetone/magpie) install
   instead, when you run one.
5. Pick one of those models in Grok Build's model picker.

Stopping takeover clears `settings.json` first and then stops the proxy, so Grok
Build is never left pointing at a dead port. Cleanup only removes an entry this app
wrote.

## Where data lives

```text
~/.cursor-byok-next/
├── harness.json            takeover intent, preferred port, last bound port
├── desktop.json            Dock icon and silent start
├── instance.lock           one running instance per data directory
├── ca/                     the local CA certificate and its private key
├── calls.db                call records and the detailed-logging switch
├── catalog.json            model picker settings
└── providers.json          providers, their keys and enabled models
```

The CA private key never leaves the machine. API keys stay in
`providers.json` (mode 0600); the call log stores no authorization headers.

## Documentation

- `docs/protocol/` — what the Cursor protocol fields mean, with evidence
- `docs/cursor-sandbox-mbx.md` — using `mbx` build cache inside Cursor / Grok Build's Agent sandbox
- `apps/desktop/docs/` — port records for each step: directory mapping, every
  intentional difference from upstream and why, and the invariants it must keep

## Acknowledgements

Cursor-BYOK-Next ports the local takeover of
[cursor-byok](https://github.com/hainuoli/cursor-byok), which is based on
[leookun/cursor-byok](https://github.com/leookun/cursor-byok). The Providers
screens follow [Magpie](https://github.com/yetone/magpie), and the built-in Local
Magpie provider reads a local Magpie install's files.

Released under the [MIT License](./LICENSE). Upstream notices are preserved in
[Third-Party Licenses](./THIRD-PARTY-LICENSES.md).

Thanks to the [LINUX DO](https://linux.do/) community.

## Security

Please report vulnerabilities privately; see [SECURITY.md](./SECURITY.md).