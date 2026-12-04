# Third-Party Licenses

## Cursor BYOK

Cursor-BYOK-Next ports the local takeover of [cursor-byok](https://github.com/hainuoli/cursor-byok), which is based on [leookun/cursor-byok](https://github.com/leookun/cursor-byok). That code remains subject to the following MIT License.

```text
MIT License

Copyright (c) 2026 leehainuo
Copyright (c) 2026 leookun

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Agent skills

`.agents/skills/` vendors five skills for coding agents working in this repository:

| Directory | Source | License |
|---|---|---|
| `nsh/`, `nsh-design-guides/` | [longbridge/nsh](https://github.com/longbridge/nsh) | Apache-2.0 |
| `rust-best-practices/`, `rust-port/`, `rust-review/` | [morganlinton/BeautifulRust](https://github.com/morganlinton/BeautifulRust) | MIT |

They are reference material for agents and are not part of the application build.

## Runtime dependencies

The remaining dependencies are crates from crates.io and NSH (MIT/Apache-2.0); `cargo install cargo-about` can list them with their licenses when a notice is required.

## Development / build-time icon sources

Standard UI icons in `apps/desktop/src/ui/icons.generated.ts` are synced from [`lucide-static`](https://github.com/lucide-icons/lucide) (ISC License) via `scripts/sync-icons.mjs`.