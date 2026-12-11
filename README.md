<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# Antigravity-Manager-Rust (AMR)

[![Version](https://img.shields.io/badge/Version-v1.3.2-blue.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)
[![Tokio](https://img.shields.io/badge/Async-Tokio_1-black.svg?logo=rust)](https://tokio.rs/)
[![Axum](https://img.shields.io/badge/HTTP-Axum_0.8-teal.svg)](https://github.com/tokio-rs/axum)
[![BoringSSL](https://img.shields.io/badge/TLS-BoringSSL_(wreq)-success.svg)](https://github.com/0x676e67/wreq)
[![Platforms](https://img.shields.io/badge/Platform-Linux_%7C_Windows_%7C_macOS_(x86__64_%2F_ARM64)-lightgrey.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)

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

**Antigravity-Manager-Rust (AMR)** is a standalone local AI API gateway, multi-account quota balancer, and optional headless Web Admin UI that exposes Antigravity OAuth accounts as OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/images/generations`), Anthropic Claude, Google Gemini, STT, and MCP endpoints.

Built in **Rust** with a native **Slint 1.9 (`femtovg`)** desktop UI, **Axum 0.8**, and **BoringSSL (`wreq 6`)**, AMR runs independently of Antigravity IDE and stores configuration and metrics in atomic JSON files under the **MIT** license.

---

## Comparison vs. Antigravity-Manager (`lbjlaq/Antigravity-Manager`)

| Parameter | Antigravity-Manager-Rust (AMR) | [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) (Antigravity Tools v5.0.6) |
| :--- | :--- | :--- |
| **Scope** | Standalone API proxy, multi-account quota balancer & optional headless Web Admin | IDE account switcher + local API relay + admin server |
| **License** | `MIT` (permissive, commercial use allowed) | `CC-BY-NC-SA-4.0` (non-commercial, ShareAlike) |
| **UI & Runtime** | `Slint 1.9` (`femtovg`) native UI + optional `/admin` Web UI + Rust backend | `Tauri v2` + `React` (WebView) + Rust backend |
| **HTTP Server & TLS** | `Axum 0.8` + unified `wreq 6` (BoringSSL) | `Axum 0.7` + mixed `reqwest` (`rustls`) & `rquest 5.1` (BoringSSL) |
| **Storage** | Atomic JSON files (`NamedTempFile` + `persist`, `0o600` config) | Bundled SQLite (`rusqlite 0.32`) + local app config (`~/.antigravity_tools/`) |
| **IDE Account Switcher** | Not yet implemented (planned in Roadmap) | Built-in IDE switcher (`state.vscdb` & credential stores; Linux users report process-matching/restart failures and session desync) |
| **API Endpoints** | OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/images/generations`, `/v1/models`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), STT (`/v1/audio/transcriptions`), Search (`/v1/search`) | OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/images/*`, `/v1/models`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), STT (`/v1/audio/transcriptions`), Admin API |
| **MCP Server** | Built-in `/mcp` & `/v1/mcp` (`google_web_search`, SSRF-hardened `fetch_web_page`) | No built-in MCP server |
| **Routing & Caching** | `Failover` / `QuotaAware` / `RoundRobin`, regex/series routing, single-probe guard, KV-cache affinity, configurable `requestType` (`agent`/`standard`/`none`), `g1-plus-tier` (`PLUS`) support | Series/regex model router, tiered routing (Ultra/Pro/Plus/Free), sticky sessions, configurable `requestType`, silent Flash downgrade |
| **Anti-WAF & Resilience** | `align_official_envelope` (`preserve_order`), markdown-safe sanitizer, `thoughtSignature` cache, `retry-after`-aware WAF-429 fold | `signature_cache`, `qos_guardian`, automatic `429`/`401` retry & rotation, 100 MB payload limit |
| **Client Connectors** | 8 built-in one-click connectors (BOM/JSONC-safe split API & MCP config) | Built-in sync for CLI/OpenCode/Droid/Hermes/OpenClaw + manual guides |
| **UI Languages** | 14 (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`, `JA`, `KO`, `IT`, `PL`, `TR`, `VI`) | 12 (`AR`, `EN`, `ES`, `JA`, `KO`, `MY`, `PT`, `RU`, `TR`, `VI`, `ZH`, `ZH-TW`) |
| **Platforms & Packaging** | Linux (`x86_64`, `ARM64`: AppImage, `.deb`, `.rpm`), Windows (`x86_64`, `ARM64`: portable `.exe`), macOS (`Apple Silicon`, `Intel`: `.dmg`) | Windows (`.exe`), macOS (`.dmg`, Homebrew), Linux (`.deb`, `.rpm`, AppImage), Docker / headless `antigravity-server` |

---

## Features (Relative to `lbjlaq/Antigravity-Manager`)

- **Permissive `MIT` License:** Unlike `CC-BY-NC-SA-4.0`, AMR allows commercial use, modification, and redistribution without share-alike restrictions.
- **Native `Slint` UI & Minimal Footprint:** Renders natively via `Slint 1.9` (`femtovg`) and persists state in atomic JSON files (`NamedTempFile`) without bundled SQLite.
- **Unified BoringSSL Transport & Envelope Alignment:** Uses a single `wreq 6` (BoringSSL) client pool with `align_official_envelope` (`preserve_order`), persistent `thoughtSignature` caching, markdown-fence-safe prompt sanitization, and `retry-after`-aware WAF-429 fold retries.
- **Full OpenAI, Anthropic, Gemini & Codex Parity:** Supports `/v1/chat/completions`, `/v1/responses` (Codex CLI streaming & non-streaming), `/v1/images/generations` (`size` / `aspect_ratio` / `quality` / reference images), `/v1/messages`, `/v1beta/*`, STT (`/v1/audio/transcriptions`), and `/v1/search`.
- **Quota & Tier Intelligence:** Supports configurable `requestType` (`agent` | `standard` | `none`) for 1× billing control, regex/series model routing rules, and `g1-plus-tier` (`PLUS`) subscription recognition.
- **Optional Headless Web Admin UI:** Built-in lightweight dark-mode `/admin` dashboard (enabled via `--web-admin` or `web_admin_enabled`, protected by `master_api_key`) with zero WebView/Node overhead.
- **Built-in MCP Server & Web Search:** Exposes an embedded MCP server (`POST /mcp`, `POST /v1/mcp` with `google_web_search` and SSRF-hardened `fetch_web_page`) and `POST /v1/search` alongside OpenAI, Anthropic, Gemini, and STT (`/v1/audio/transcriptions`) endpoints.
- **8 One-Click Agent Connectors:** Configures **OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline, and Roo Code** with BOM/JSONC-safe writers.
- **Deployment Hardening:** Enforces `master_api_key` on non-loopback binds (`127.0.0.1` / `::1` / `localhost`) and unconditionally on `/admin/api/*`, sets strict CSP/`X-Frame-Options` headers on `/admin`, and uses `0o600` Unix permissions on `config.json`.

---

## Roadmap

- **Cross-Platform Account Switcher:** Safe, fast, and stable IDE account switcher across Linux, Windows, and macOS.
- **Production Docker & WebAssembly (Wasm):** Optimized production Docker image and Wasm-based headless/server build for lightweight cloud and self-hosted deployments.

---

## Installation

### Prebuilt Releases

Download AppImage, `.deb`, `.rpm`, Windows portable `.exe`, or macOS `.dmg` (`x86_64` & `ARM64`) from [**Releases**](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest).

### Building from Source

```bash
cargo build --release --locked
```

---

## Usage

```bash
# Launch GUI
./target/release/amr

# Custom port / config / start minimized / headless Web Admin UI
./target/release/amr --port 8045 --config /path/to/config.json --start-minimized --web-admin
```

---

## License

MIT License — see [LICENSE](LICENSE) for details.
