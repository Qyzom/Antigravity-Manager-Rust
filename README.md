<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# AMR (Antigravity Manager Rust)

**Standalone AI API gateway & multi-account quota balancer in pure Rust.**  
*Linux & Windows (`x86_64` & `ARM64`) • BoringSSL (`wreq 6`) • Slint 1.9 Native GUI • Zero Telemetry*

[![Version](https://img.shields.io/badge/Version-v1.3.1-0ea5e9.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![TLS](https://img.shields.io/badge/TLS-BoringSSL_(wreq_6)-10b981.svg)](https://github.com/0x676e67/wreq)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)
[![Platform](https://img.shields.io/badge/Platform-x86__64%20%7C%20ARM64-brightgreen.svg)]()

<br/>

<img src="assets/screenshots/dashboard.png" alt="AMR Dashboard" width="780"/>

</div>

<details>
<summary>More Screenshots (Accounts, Connectors, Models, Proxy, Spoofing, Logs, Stats, Settings)</summary>

<p align="center">
  <img src="assets/screenshots/accounts.png" alt="Accounts & Quotas" width="380"/>
  <img src="assets/screenshots/connectors.png" alt="Agent Connectors" width="380"/><br/>
  <img src="assets/screenshots/models.png" alt="Models & MCP" width="380"/>
  <img src="assets/screenshots/balancer.png" alt="Proxy Layer" width="380"/><br/>
  <img src="assets/screenshots/spoofing.png" alt="Stealth & Spoofing" width="380"/>
  <img src="assets/screenshots/logs.png" alt="Traffic Logs" width="380"/><br/>
  <img src="assets/screenshots/stats.png" alt="Statistics" width="380"/>
  <img src="assets/screenshots/settings.png" alt="Settings" width="380"/>
</p>

</details>

---

## Overview & Supported Endpoints

AMR turns Antigravity OAuth accounts into standard local API endpoints without requiring Antigravity IDE to be installed and without touching IDE files (`state.vscdb`, Keychain, `storage.json`).

- **OpenAI Compatible:** `POST /v1/chat/completions`, `GET /v1/models`, `POST /v1/audio/transcriptions` (`whisper-1` / `stt-1` → `gemini-3.5-transcribe`), `POST /v1/search`
- **Anthropic Claude Compatible:** `POST /v1/messages` (thinking blocks, `signature_delta`, parallel `tool_use` & non-streaming `tool_use` mapping)
- **Google Gemini Native:** `POST /v1beta/models/{model}:generateContent`, `:streamGenerateContent`, `:countTokens`
- **Embedded MCP Server:** `POST /mcp`, `POST /v1/mcp` (`google_web_search` and SSRF-hardened `fetch_web_page` with DNS/IP pinning)
- **Supported Clients:** OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline, Roo Code.

### Stability, Anti-Ban & Security
- **Failover & Burst Control:** Defaults to `Failover` (single active account until exhausted), per-account concurrency semaphore (`max_concurrent_per_account`), and jittered request pacing (`request_pacing_ms`).
- **Unified Auth/Ban Protection:** Automatically disables `ERROR` / `401` / `403` / `TOS_VIOLATION` accounts across OpenAI, Claude, and Gemini endpoints, with singleflight OAuth refresh.
- **Protocol Alignment:** Preserves official JSON key order (`serde_json/preserve_order`), FNV-1a `sessionId`, deterministic UUIDv5-as-v4 `conversationId`, sliding-window image eviction, and markdown-safe prompt sanitization.
- **Security Hygiene:** `0o600` permissions on `config.json`, `stats.json`, and `logs.jsonl` (Unix), mandatory `master_api_key` on non-loopback binds, and spoofing controls locked behind a 5-second confirmation gate.

---

## Comparison (`AMR v1.3.1` vs `lbjlaq/Antigravity-Manager v5.0.5`)

> [!NOTE]
> **Tested on:** `CachyOS (Linux 7.3.6-1-cachyos x86_64)`

| Parameter | AMR (`v1.3.1`) | `lbjlaq/Antigravity-Manager` (`v5.0.5`) |
| :--- | :--- | :--- |
| **Stack** | Rust + Slint 1.9 (`femtovg`), no WebView/SQLite | Tauri v2 + React + WebView + SQLite |
| **Linux `x86_64` AppImage** | **20.1 MB** | **118.5 MB** |
| **Memory (RSS)** | **~18.6 MB** (`19,096 KB` via `ps`) | **~150–400 MB** (WebView-based) |
| **Local IDE Files** | Never reads or patches `state.vscdb` / Keychain | Integrates with local IDE account switching |
| **Protocols & Endpoints** | OpenAI chat, Claude messages, Gemini (`:countTokens`), STT, Search, MCP | Also includes `/v1/responses`, `/v1/images/*` |
| **Platforms** | Linux & Windows (`x86_64` / `ARM64`) | Linux, Windows & **macOS** |
| **UI Languages** | **8** (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`) | **12** (`EN`, `ZH`, `ZH-TW`, `RU`, `ES`, `PT`, `JA`, `KO`, `AR`, `TR`, `VI`, `MY`) |
| **Maturity & Community** | Lean codebase (~19k LOC), newer project | ~1 year in production, larger community |

---

## Contributing

> [!NOTE]
> **Have macOS hardware or a \$200 / Enterprise Google AI subscription?**  
> PRs, bug reports, and protocol captures are welcome — without Apple hardware or enterprise-tier accounts locally, we cannot reproduce or test those edge cases ourselves.

---

## Install & Build

Download prebuilt binaries (`AppImage`, `DEB`, `RPM`, `Windows EXE`) from [GitHub Releases](https://github.com/Qyzom/Antigravity-Manager-Rust/releases).

```bash
amr --port 8045
amr --config /path/to/config.json --port 8045
amr --start-minimized
```

Build from source (`Rust 1.80+`; Linux requires `pkg-config`, `libgtk-3-dev`, `libxdo-dev`, `clang`, `cmake`):

```bash
git clone https://github.com/Qyzom/Antigravity-Manager-Rust.git
cd Antigravity-Manager-Rust
cargo test --locked
cargo build --release
```

Released under the [MIT License](LICENSE).
