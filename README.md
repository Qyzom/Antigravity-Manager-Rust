<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="110" />

# AMR (Antigravity Manager Rust)

**Ultra-lightweight, zero-telemetry AI API gateway & multi-account quota manager.**  
*Linux & Windows (`x86_64` & `ARM64`) • Pure Rust • BoringSSL TLS/HTTP2 (`wreq`) • Slint 1.9 Native GUI*

[![Version](https://img.shields.io/badge/Version-v1.1.1-0ea5e9.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![TLS](https://img.shields.io/badge/TLS-BoringSSL_(wreq)-10b981.svg)](https://github.com/0x676e67/wreq)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)
[![Platform](https://img.shields.io/badge/Platform-x86__64%20%7C%20ARM64-brightgreen.svg)]()

<br/>

<img src="assets/screenshots/dashboard.png" alt="AMR Dashboard" width="780"/>

<br/><br/>

<img src="assets/screenshots/accounts.png" alt="Accounts & Quotas" width="380"/>
<img src="assets/screenshots/connectors.png" alt="Split API & MCP Connectors" width="380"/>

<br/>

<img src="assets/screenshots/models.png" alt="Models & MCP Master Control" width="380"/>
<img src="assets/screenshots/balancer.png" alt="Proxy Layer & Balancer" width="380"/>

<br/>

<img src="assets/screenshots/spoofing.png" alt="Stealth & Spoofing" width="380"/>
<img src="assets/screenshots/logs.png" alt="Traffic Inspector" width="380"/>

<br/>

<img src="assets/screenshots/stats.png" alt="Telemetry & Token Analytics" width="380"/>
<img src="assets/screenshots/settings.png" alt="Settings & System Preferences" width="380"/>

</div>

---

## Overview

**AMR (Antigravity Manager Rust)** is a native desktop and headless API proxy written in pure Rust. It aggregates multiple upstream OAuth accounts behind unified local endpoints compatible with **OpenAI**, **Anthropic Claude**, **Google Gemini Native**, **Speech-to-Text**, and **Model Context Protocol (MCP)** — with ~22 MB RSS memory usage and zero WebView/Electron/telemetry overhead.

### Supported Clients
- **OpenCode**, **Claude Code**, **Codex CLI**, **Gemini CLI**, **DeepSeek Harness**
- **Cursor**, **Cline**, **Roo Code**, **Windsurf**, and any OpenAI / Anthropic / Gemini SDK

---

## Key Features

### 1. Multi-Protocol API Gateway
- **OpenAI Compatible:** `POST /v1/chat/completions`, `POST /v1/responses`, `GET /v1/models`, `POST /v1/audio/transcriptions` (`whisper-1` / `stt-1` → `gemini-3.5-transcribe`), `POST /v1/search`
- **Anthropic Claude Compatible:** `POST /v1/messages`, `POST /v1/messages/count_tokens` (full `thinking` / `signature_delta` & parallel `tool_use` translation)
- **Google Gemini Native:** `POST /v1beta/models/{model}:generateContent`, `POST /v1beta/models/{model}:streamGenerateContent`
- **Embedded MCP Server:** `POST /mcp` & `POST /v1/mcp` exposing `google_web_search` and SSRF-hardened `fetch_web_page`

### 2. Official Protocol Alignment & Anti-Detection
- **BoringSSL TLS/HTTP2 Impersonation (`wreq`):** Per-account isolated connection pools (`account.id | proxy_url`) with Chrome 134–136 TLS/HTTP2 fingerprints and Google GFE-tuned keep-alive/idle timeouts.
- **Exact Envelope & Key Ordering:** Uses `serde_json/preserve_order` to match the official Antigravity client's JSON key order, `requestId` UUIDv4 structure, `request.labels`, and `antigravity/hub` `User-Agent` (`arch=amd64` / `arm64`).
- **Protocol-Level Device Binding & WAF Resilience:** Deterministic `conv` binding to `machine_id`, automatic `systemInstruction` folding on WAF 429, and strict separation of non-retryable `403` account blocks.

### 3. Quota Balancing, Dashboard & Connectors
- **Smart Balancer:** Quota-aware routing, KV-cache session stickiness, `probing_in_flight` single-probe guard, exponential cooldowns, and emergency quota protection threshold.
- **Dashboard & Nearest Reset:** Live 5-hour & weekly quota gauges, **Nearest Quota Reset & Account Pool** card (earliest reset across active accounts), and configurable Dashboard block visibility in Settings.
- **Connectors (`src/connectors.rs`):** One-click & auto-sync configuration for IDE/CLI clients with BOM/JSONC-safe parsing.
- **Real-Time Telemetry:** Lock-free atomic counters for prompt, output, cached, and `thoughtsTokenCount` thinking tokens, TTFT percentiles (`p50`/`p95`/`p99`), and atomic `stats.json` persistence.

---

## Installation & CLI

Download prebuilt binaries (`AppImage`, `DEB`, `RPM`, `Windows EXE` for `x86_64` & `ARM64`) from [GitHub Releases](https://github.com/Qyzom/Antigravity-Manager-Rust/releases).

### Headless / CLI Mode
```bash
amr --headless --port 8045
amr --headless --config /path/to/config.json --port 8045
amr --start-minimized
```

| Flag | Description |
| :--- | :--- |
| `--headless` | Run proxy daemon without Slint GUI |
| `--port <PORT>` | Override listening port (default `8045`) |
| `--config <PATH>` | Use custom `config.json` path |
| `--start-minimized` | Launch minimized to system tray |

---

## Building from Source

### Prerequisites
- Rust toolchain (`1.80+` recommended)
- **Linux:** `pkg-config`, `libgtk-3-dev`, `libxdo-dev` (or distro equivalents for `tray-icon` / `winit` / `gtk`), `clang` / `cmake` (for BoringSSL)
- **Windows:** MSVC Build Tools + `cmake` / `nasm` (for BoringSSL)

### Build & Test
```bash
git clone https://github.com/Qyzom/Antigravity-Manager-Rust.git
cd Antigravity-Manager-Rust

cargo test
cargo build --release
```

Linux packaging scripts are available in `packaging/linux/` (`build_appimage.sh`, `build_deb.sh`, `build_rpm.sh`).

---

## License

Released under the [MIT License](LICENSE).
