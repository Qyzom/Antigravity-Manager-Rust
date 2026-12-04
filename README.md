<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="96" />

# AMR (Antigravity Manager Rust)

Standalone AI API proxy & multi-account quota balancer in pure Rust + Slint (`Linux` & `Windows`, `x86_64` / `ARM64`).

[![Version](https://img.shields.io/badge/Version-v1.2.3-0ea5e9.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg)](https://www.rust-lang.org/)

</div>

> [!CAUTION]
> **FOR EDUCATIONAL AND RESEARCH PURPOSES ONLY.**  
> Google actively enforces its Terms of Service and anti-fraud systems and **permanently bans or restricts accounts** for aggressive automation, high-concurrency bursts, or unauthorized proxy usage.  
> This software is provided *"AS IS"* without warranty. The authors assume **no liability** for any account bans, suspensions, or data loss. You use it at your own risk.

---

<details>
<summary>Screenshots (click to expand)</summary>

<p align="center">
  <img src="assets/screenshots/dashboard.png" alt="Dashboard" width="760"/><br/>
  <img src="assets/screenshots/accounts.png" alt="Accounts" width="375"/>
  <img src="assets/screenshots/connectors.png" alt="Connectors" width="375"/><br/>
  <img src="assets/screenshots/models.png" alt="Models & MCP" width="375"/>
  <img src="assets/screenshots/balancer.png" alt="Proxy Layer" width="375"/><br/>
  <img src="assets/screenshots/spoofing.png" alt="Spoofing" width="375"/>
  <img src="assets/screenshots/logs.png" alt="Logs" width="375"/><br/>
  <img src="assets/screenshots/stats.png" alt="Stats" width="375"/>
  <img src="assets/screenshots/settings.png" alt="Settings" width="375"/>
</p>

</details>

---

## Endpoints & Core Behavior

- **OpenAI:** `POST /v1/chat/completions`, `GET /v1/models`, `POST /v1/audio/transcriptions`, `POST /v1/search`
- **Anthropic Claude:** `POST /v1/messages` (thinking blocks + parallel `tool_use`)
- **Google Gemini:** `POST /v1beta/models/{model}:generateContent`, `:streamGenerateContent`
- **MCP:** `POST /mcp`, `POST /v1/mcp` (`google_web_search`, SSRF-hardened `fetch_web_page`)
- **Anti-Ban & Safety:** `Failover` routing by default, per-account concurrency limit & jittered pacing, automatic account disable on 401/403/ToS, `wreq 6` BoringSSL TLS, `0o600` config permissions, spoofing controls locked behind a 5s confirmation gate.
- **Clients:** OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline, Roo Code.

---

## Comparison (`AMR v1.2.3` vs `lbjlaq/Antigravity-Manager v5.0.5`)

> [!NOTE]
> **Measured on:** `CachyOS (Linux 7.3.6-1-cachyos x86_64)`

| Parameter | AMR (`v1.2.3`) | `lbjlaq/Antigravity-Manager` (`v5.0.5`) |
| :--- | :--- | :--- |
| **Stack** | Rust + Slint 1.9 (`femtovg`), no WebView/SQLite | Tauri v2 + React + WebView + SQLite |
| **Linux `x86_64` AppImage** | **20.1 MB** | **118.5 MB** |
| **Startup RSS (measured)** | **~18.6 MB** (`19,096 KB` via `ps`) | WebView-based (higher RAM usage) |
| **Local IDE Files** | Never reads or patches `state.vscdb` / Keychain | Supports local IDE account switching |
| **Protocols & Endpoints** | OpenAI chat, Claude messages, Gemini, STT, Search, MCP | Also has `/v1/responses`, `/v1/images/*`, `:countTokens` |
| **Headless / Docker / Web UI** | Desktop GUI only *(server/Docker planned)* | Full Web UI console + official Docker (`x86_64`/`ARM64`) |
| **Platforms** | Linux & Windows (`x86_64` / `ARM64`) | Linux, Windows & **macOS** |
| **UI Languages** | **8** (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`) | Multi-language (EN / ZH / etc.) |
| **Maturity & Community** | Lean codebase (~19k LOC), newer project | ~1 year in production, larger community |

---

## Contributing

> [!NOTE]
> **Have macOS hardware or a \$200 / Enterprise Google AI subscription?**  
> PRs, bug reports, and protocol captures are welcome — without Apple hardware or enterprise-tier accounts locally, we cannot reproduce or test those edge cases ourselves.

---

## TODO

- [ ] **Server Mode & Docker:** Dedicated server architecture, Web UI admin console, and multi-arch Docker image.
- [ ] **macOS Builds:** Native `arm64` / `x86_64` builds and testing.
- [ ] **Image Generation:** `/v1/images/generations` and `/v1/images/edits` endpoints.
- [ ] **MCP Sync Fixes:** Fix OpenCode MCP sync (including auth headers when `master_api_key` is set).

---

## Install & Build

Download prebuilt binaries from [Releases](https://github.com/Qyzom/Antigravity-Manager-Rust/releases).

```bash
amr --port 8045
amr --config /path/to/config.json --port 8045
amr --start-minimized
```

Build from source (`Rust 1.80+`, Linux needs `pkg-config`, `libgtk-3-dev`, `libxdo-dev`, `clang`, `cmake`):

```bash
git clone https://github.com/Qyzom/Antigravity-Manager-Rust.git
cd Antigravity-Manager-Rust
cargo test --locked
cargo build --release
```

MIT License — see [LICENSE](LICENSE).
