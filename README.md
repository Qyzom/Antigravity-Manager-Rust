<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# Antigravity-Manager-Rust (AMR)

[![Version](https://img.shields.io/badge/Version-v1.3.1-blue.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)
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

| Parameter | Antigravity-Manager-Rust (AMR) | [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) (Antigravity Tools) |
| :--- | :--- | :--- |
| **Core Philosophy** | Strictly standalone API proxy & quota balancer; zero IDE coupling | Dual-role IDE account switcher + local API relay gateway |
| **UI & Runtime Stack** | **Pure Rust + Slint 1.9 (`femtovg`)** native GPU/software rendering; **no WebView, JS, or Node.js** | **Tauri v2 + React** frontend rendered via OS WebView + Rust backend |
| **IDE Invasion (`state.vscdb`)** | **0% invasive** — never requires Antigravity IDE and never touches `state.vscdb`, Keychain, or `storage.json` | Interacts with / injects tokens into Antigravity IDE `state.vscdb` and credential stores for account switching |
| **Persistence & State** | **Atomic JSON files** (`NamedTempFile` + `persist`) with `0o600` permissions on `config.json`; **no SQLite** | Local app storage / SQLite-backed IDE state integration |
| **HTTP / TLS Stack** | **BoringSSL (`wreq`)** with GFE-tuned connection pool, keepalive, and paired official Hub `User-Agent` / TLS profiles | Standard HTTP client stack |
| **Protocol & Anti-WAF** | Strict `align_official_envelope` (`preserve_order`), markdown-fence-safe prompt sanitizer, `thoughtSignature` cache, WAF-429 fold (respecting `retry-after`) | Protocol conversion & `429` auto-heal / retry across accounts |
| **Load Balancing** | `Failover` default routing, single-probe guard, KV-cache affinity, per-account concurrency semaphore & request pacing | Multi-account quota tracking & automatic failover on rate limits |
| **Supported APIs** | OpenAI (`/v1/chat/completions`, `/v1/models`), Anthropic (`/v1/messages`), Gemini Native (`/v1beta/models/*`), STT (`/v1/audio/transcriptions`), Search (`/v1/search`) | OpenAI (`/v1/chat/completions`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), Admin API |
| **Built-in MCP Server** | **Embedded `/mcp` & `/v1/mcp`** with `google_web_search` and SSRF-hardened `fetch_web_page` | MCP tool-call routing / companion bridge |
| **Client Connectors** | **8 built-in one-click connectors** (BOM/JSONC-safe, split API & MCP config) | Manual / external client configuration for CLI & IDE tools |
| **Security Hardening** | Mandatory `master_api_key` on non-loopback binds, SSRF-hardened web fetch, `0o600` config permissions, zero telemetry | Bearer API key authentication for proxy endpoints |
| **Localization** | **8 languages** (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`) | Multi-language UI (primarily EN / ZH) |
| **Platforms** | Linux (`x86_64`, `ARM64` — AppImage, `.deb`, `.rpm`) & Windows (`x86_64`, `ARM64` — portable `.exe`) | Windows, macOS, Linux |
| **License** | **MIT** (standard OSI open-source) | Custom / non-standard license |

---

## Features (Relative to `lbjlaq/Antigravity-Manager`)

- **True Zero-Invasion Gateway (No `state.vscdb` Patching):** While `Antigravity-Manager` couples account switching with local IDE database/keyring manipulation, AMR operates completely independently—safe to run on headless servers, CI/build hosts, or workstations without Antigravity IDE installed.
- **Native Rust UI Without WebView Overhead:** Instead of bundling a React frontend inside a Tauri WebView, AMR renders directly with **Slint 1.9 (`femtovg`)**, eliminating browser-engine memory overhead, JS runtime bloat, and WebView platform inconsistencies.
- **BoringSSL Transport & Strict Upstream Alignment:** Uses `wreq` (BoringSSL) with unified GFE connection pooling and `align_official_envelope` (`serde_json/preserve_order`) to match official Hub `User-Agent`, UUIDv4 `requestId`, and `labels` ordering—reducing upstream `403`/`404`/WAF rejections compared to generic HTTP relays.
- **Smarter Anti-WAF & Reasoning Preservation:** Includes a markdown-safe prompt sanitizer (preserving ```` ``` ```` / `~~~` code blocks), persistent atomic `thoughtSignature` caching (`thought_cache.json`), `retry-after`-aware WAF-429 fold retries, and localized error diagnostics (`400`–`504`).
- **Quota-Aware Balancing with KV-Cache Affinity:** Goes beyond basic `429` failover with single-probe guarding, per-account concurrency semaphores, request pacing, and KV-cache affinity to maximize prompt cache hits across multi-turn agent sessions.
- **All-in-One Endpoints Out of the Box:**
  - **OpenAI:** `POST /v1/chat/completions`, `GET /v1/models`, `POST /v1/audio/transcriptions` (STT via `gemini-3.5-transcribe`), `POST /v1/search`.
  - **Anthropic Claude:** `POST /v1/messages` (thinking blocks, `signature_delta`, parallel & non-streaming `tool_use` mapping).
  - **Google Gemini Native:** `POST /v1beta/models/{model}:generateContent`, `:streamGenerateContent`, `:countTokens`.
  - **Embedded MCP Server:** `POST /mcp`, `POST /v1/mcp` (`google_web_search` and SSRF-hardened `fetch_web_page`).
- **8 One-Click Agent Connectors:** Automatically configures **OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline, and Roo Code** using BOM/JSONC-safe config writers.
- **Hardened & Auditable by Default:** Atomic `NamedTempFile` persistence, `0o600` Unix permissions on `config.json`, enforced `master_api_key` when binding beyond loopback (`127.0.0.1` / `::1` / `localhost`), single-instance IPC, system tray, and 8-language UI (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`).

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
