<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# Antigravity-Manager-Rust (AMR)

[![Version](https://img.shields.io/badge/Version-v1.3.0-blue.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)
[![Tokio](https://img.shields.io/badge/Async-Tokio_1-black.svg?logo=rust)](https://tokio.rs/)
[![Axum](https://img.shields.io/badge/HTTP-Axum_0.8-teal.svg)](https://github.com/tokio-rs/axum)
[![BoringSSL](https://img.shields.io/badge/TLS-BoringSSL_(wreq)-success.svg)](https://github.com/0x676e67/wreq)
[![Platforms](https://img.shields.io/badge/Platform-Linux_%7C_Windows_(x86__64_%2F_ARM64)-lightgrey.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)

Standalone, zero-invasion AI API gateway & multi-account quota balancer in pure Rust for Linux and Windows (`x86_64` & `ARM64`).

<br/>

<img src="assets/screenshots/dashboard.png" alt="AMR Dashboard" width="780"/>

<details>
<summary>📸 View all screenshots (Accounts, Models &amp; MCP, Proxy Layer, Spoofing, Logs, Stats, Settings, Connectors)</summary>
<br/>

<table>
  <tr>
    <td align="center"><b>Accounts</b><br/><img src="assets/screenshots/accounts.png" alt="Accounts" width="380"/></td>
    <td align="center"><b>Models &amp; MCP</b><br/><img src="assets/screenshots/models.png" alt="Models &amp; MCP" width="380"/></td>
  </tr>
  <tr>
    <td align="center"><b>Proxy Layer &amp; Balancer</b><br/><img src="assets/screenshots/balancer.png" alt="Proxy Layer" width="380"/></td>
    <td align="center"><b>Spoofing &amp; Anti-Detection</b><br/><img src="assets/screenshots/spoofing.png" alt="Spoofing" width="380"/></td>
  </tr>
  <tr>
    <td align="center"><b>Traffic Logs</b><br/><img src="assets/screenshots/logs.png" alt="Traffic Logs" width="380"/></td>
    <td align="center"><b>Statistics</b><br/><img src="assets/screenshots/stats.png" alt="Statistics" width="380"/></td>
  </tr>
  <tr>
    <td align="center"><b>Settings</b><br/><img src="assets/screenshots/settings.png" alt="Settings" width="380"/></td>
    <td align="center"><b>Agent Connectors</b><br/><img src="assets/screenshots/connectors.png" alt="Connectors" width="380"/></td>
  </tr>
</table>

</details>

</div>

---

## Overview

**Antigravity-Manager-Rust (AMR)** is a single-purpose, standalone local API gateway that turns Antigravity OAuth accounts into standard OpenAI, Anthropic Claude, Google Gemini, STT, and MCP endpoints. Unlike IDE-coupled account switchers, AMR is **100% autonomous**: it never requires Antigravity IDE to be installed and never reads, patches, or injects tokens into third-party IDE files (`state.vscdb`, system Keychain, or `storage.json`).

Built end-to-end in **Rust** with a native **Slint 1.9 (`femtovg`)** desktop UI, **Axum 0.8**, and **BoringSSL (`wreq`)**, AMR ships without WebViews, Electron, Node.js, React, SQLite, or telemetry—keeping the runtime minimal, predictable, and easy to audit under the **MIT** license.

---

## Comparison vs. Antigravity-Manager (`lbjlaq/Antigravity-Manager`)

| Parameter | Antigravity-Manager-Rust (AMR) | [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) (Antigravity Tools v5.0.5) |
| :--- | :--- | :--- |
| **Scope** | Standalone API proxy & multi-account quota balancer | IDE account switcher + local API relay gateway |
| **License** | `MIT` (permissive, commercial use allowed) | `CC-BY-NC-SA-4.0` (non-commercial, ShareAlike) |
| **UI & Runtime** | Pure Rust + `Slint 1.9` (`femtovg`), no WebView or JS/Node.js | `Tauri v2` + `React` (OS WebView) + Rust backend |
| **HTTP Server & TLS** | `Axum 0.8` + unified `wreq 6` (BoringSSL) | `Axum 0.7` + mixed `reqwest` (`rustls`) & `rquest 5.1` (BoringSSL) |
| **IDE Integration** | None — never requires Antigravity IDE or touches `state.vscdb`, Keychain, or `storage.json` | Reads/writes Antigravity IDE `state.vscdb` and OS credential stores for one-click IDE switching |
| **Storage** | Atomic JSON files (`NamedTempFile` + `persist`, `0o600` config); no SQLite | Bundled SQLite (`rusqlite 0.32`) + local app config (`~/.antigravity_tools/`) |
| **API Endpoints** | OpenAI (`/v1/chat/completions`, `/v1/models`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), STT (`/v1/audio/transcriptions`), Search (`/v1/search`) | OpenAI (`/v1/chat/completions`, Imagen 3 `size`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), Admin API |
| **MCP Support** | Built-in `/mcp` & `/v1/mcp` server (`google_web_search`, SSRF-hardened `fetch_web_page`) | No built-in MCP server; relies on external/companion MCP setup |
| **Routing & Balancing** | `Failover` routing, single-probe guard, KV-cache affinity, per-account concurrency semaphore & pacing | Series/regex model router, tiered routing (Ultra/Pro/Free), silent Flash downgrade for background tasks |
| **Anti-WAF & Resilience** | `align_official_envelope` (`preserve_order`), markdown-safe sanitizer, `thoughtSignature` cache, `retry-after`-aware WAF-429 fold | Automatic `429`/`401` retry & account rotation; 100 MB configurable payload limit |
| **Client Setup** | 8 built-in one-click connectors (BOM/JSONC-safe split API & MCP config) | Manual client configuration examples (+ `am` CLI in Manager edition) |
| **Security** | Mandatory `master_api_key` on non-loopback binds, SSRF-hardened fetch, `0o600` config, zero telemetry | Bearer API key auth for proxy endpoints, AES-GCM credential encryption |
| **UI Languages** | 8 (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`) | 12 (`AR`, `EN`, `ES`, `JA`, `KO`, `MY`, `PT`, `RU`, `TR`, `VI`, `ZH`, `ZH-TW`) |
| **Platforms & Packaging** | Linux (`x86_64`, `ARM64`: AppImage, `.deb`, `.rpm`), Windows (`x86_64`, `ARM64`: portable `.exe`) | Windows (`.exe`), macOS (`.dmg`, Homebrew), Linux (`.deb`, `.rpm`, AppImage), Docker / headless `antigravity-server` |

---

## Features (Relative to `lbjlaq/Antigravity-Manager`)

- **Permissive `MIT` License:** Unlike `CC-BY-NC-SA-4.0`, AMR imposes no non-commercial or share-alike restrictions.
- **Zero-Invasion Operation (No `state.vscdb` Access):** Operates purely as an API gateway without requiring Antigravity IDE or modifying IDE databases/keyrings.
- **Native `Slint` UI Without WebView or SQLite:** Renders natively via `Slint 1.9` (`femtovg`) and stores state in atomic JSON files (`NamedTempFile`), avoiding OS WebView and bundled SQLite dependencies.
- **Unified BoringSSL Transport & Envelope Alignment:** Uses a single `wreq 6` (BoringSSL) client pool paired with `align_official_envelope` (`preserve_order`), persistent `thoughtSignature` caching, markdown-fence-safe prompt sanitization, and `retry-after`-aware WAF-429 fold retries.
- **KV-Cache Affinity & Concurrency Control:** Combines `Failover` routing, single-probe guarding, per-account concurrency semaphores, and session KV-cache affinity.
- **Built-in STT, Search & MCP Server:** Exposes OpenAI (`POST /v1/chat/completions`, `GET /v1/models`), Anthropic (`POST /v1/messages`), Gemini (`POST /v1beta/models/{model}:generateContent`, `:streamGenerateContent`, `:countTokens`), STT (`POST /v1/audio/transcriptions` via `gemini-3.5-transcribe`), Search (`POST /v1/search`), and an embedded MCP server (`POST /mcp`, `POST /v1/mcp` with `google_web_search` and SSRF-hardened `fetch_web_page`).
- **8 One-Click Agent Connectors:** Automatically configures **OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline, and Roo Code** with BOM/JSONC-safe writers.
- **Deployment Hardening:** Enforces `master_api_key` on non-loopback binds (`127.0.0.1` / `::1` / `localhost`) and `0o600` Unix permissions on `config.json`.

---

## Installation

### Prebuilt Releases

Download AppImage, `.deb`, `.rpm`, or Windows portable `.exe` (`x86_64` & `ARM64`) from [**Releases**](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest).

### Building from Source

```bash
cargo build --release --locked
```

---

## Usage

```bash
# Launch GUI
./target/release/amr

# Custom port / config / start minimized / headless screenshots
./target/release/amr --port 8045 --config /path/to/config.json --start-minimized
```

---

## License

MIT License — see [LICENSE](LICENSE) for details.
