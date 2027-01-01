<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# Antigravity-Manager-Rust (AMR)

[![Version](https://img.shields.io/badge/Version-v1.6.1-blue.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)
[![Tokio](https://img.shields.io/badge/Async-Tokio_1-black.svg?logo=rust)](https://tokio.rs/)
[![Axum](https://img.shields.io/badge/HTTP-Axum_0.8-teal.svg)](https://github.com/tokio-rs/axum)
[![BoringSSL](https://img.shields.io/badge/TLS-BoringSSL_(wreq)-success.svg)](https://github.com/0x676e67/wreq)
[![Platforms](https://img.shields.io/badge/Platform-Linux_%7C_Windows_%7C_macOS_%7C_Docker-lightgrey.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)

Standalone, zero-invasion, anti-detect AI API gateway & multi-account quota balancer in pure Rust for Linux, Windows, macOS (`x86_64` & `ARM64`), and Docker (`amr-server`).

<br/>

<img src="assets/screenshots/dashboard.png" alt="AMR Dashboard" width="780"/>

<details>
<summary>View all screenshots (Accounts, Models, Proxy Layer, Spoofing, Logs, Stats, Settings, Connectors)</summary>
<br/>

<table>
  <tr>
    <td align="center"><b>Accounts</b><br/><img src="assets/screenshots/accounts.png" alt="Accounts" width="380"/></td>
    <td align="center"><b>Models</b><br/><img src="assets/screenshots/models.png" alt="Models" width="380"/></td>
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

**Antigravity-Manager-Rust (AMR)** is a standalone, ultra-lightweight, anti-detect AI API gateway and multi-account quota balancer written from the ground up in pure Rust (`Axum 0.8` + `Tokio` + `wreq` BoringSSL + native `Slint 1.9` GUI):

- **Zero-Invasion & Autonomous:** Requires no IDE installation and never inspects, accesses, or modifies external Antigravity files, credentials, databases, or processes. By intentional design there is no IDE account switcher.
- **Hub compatibility:** The default profile uses Antigravity `2.43.1` build metadata. AMR preserves `thoughtSignature` values, keeps chat sessions on the same account where possible, and respects `Retry-After` when scheduling requests.
- **Single-Purpose Architecture:** Focused on doing one thing exceptionally well rather than acting as a multi-provider kitchen-sink relay (no external Codex/Claude/OpenAI upstream providers).
- **Multi-Protocol Gateway:** Unified OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/images/generations`, `/v1/audio/transcriptions`), Anthropic (`/v1/messages`), Gemini Native (`/v1beta/*`), and embedded MCP (`/mcp`) endpoints.
- **Clean Desktop vs Headless Split:** Native desktop app (`amr`, ~22 MB RSS) with optional portable mode (`amr.json`), or stripped headless server (`amr-server`, ~3.2 MB RSS; see [DOCKER_AND_API.md](DOCKER_AND_API.md)) with modular Web Admin (`--features web-admin`).
- **Atomic Persistence & Security:** Atomic JSON stores (`config.json`, `stats.json`, `thought_cache.json`), strict Master API Key enforcement, and `AMR_ADMIN_PASSWORD` protection with zero default placeholders.

### AMR vs. Antigravity-Manager

Both projects let you share an account pool across AI clients. **AMR** runs independently of the Antigravity IDE and offers a small standalone server. **Antigravity Tools** also lets you switch the active client account and provides an Android Termux build.

| Feature | [Antigravity-Manager-Rust (AMR) 1.5.1](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/tag/v1.5.1) | [lbjlaq/Antigravity-Manager (Antigravity Tools) 5.0.8](https://github.com/lbjlaq/Antigravity-Manager/releases/tag/v5.0.8) |
| :--- | :--- | :--- |
| **Account management** | OAuth and quota balancing in AMR’s own account pool. Leaves IDE files, credentials and processes untouched. | OAuth, account import, quota monitoring and active client account switching. |
| **Desktop** | Native Slint UI with a Rust backend. Portable mode via `amr.json`. | Tauri 2 with React in a system WebView and a Rust backend. |
| **Headless deployment** | `amr-server` with optional embedded Web Admin and management API. Docker includes both. No GTK or WebKit dependency. | `antigravity-server` with separate Web UI assets, Docker and Android Termux. Linux server builds require GTK and WebKit. |
| **Client APIs** | OpenAI Chat Completions and Responses, Anthropic Messages, Gemini Native, image generation, transcription and built-in MCP. | OpenAI Chat Completions and Responses, Anthropic Messages and Gemini-compatible routes. |
| **Routing** | Failover, quota-aware and round-robin selection, session affinity, per-account proxies, concurrency limits and pacing. | Quota-aware selection, model mapping, account priorities and proxy pools. |
| **HTTP stack** | Axum 0.8 and `wreq` 6 | Axum 0.7, `reqwest` and `rquest` 5.1 |
| **Linux x86_64 downloads** | **22.3 MB** AppImage · **21.9 MB** DEB · **14.8 MB** RPM | **126.1 MB** AppImage · **52.6 MB** DEB · **52.6 MB** RPM |
| **License** | [MIT](LICENSE) | [CC BY-NC-SA 4.0](https://github.com/lbjlaq/Antigravity-Manager/blob/0d7ccaf62dbc1e252640c4041af422ad00aecb38/LICENSE) |

Download sizes are decimal MB from the linked releases. Installed size and memory usage depend on the environment. The API lists are examples. Sources: [AMR server guide](DOCKER_AND_API.md), [Antigravity Tools documentation](https://github.com/lbjlaq/Antigravity-Manager/blob/0d7ccaf62dbc1e252640c4041af422ad00aecb38/README.md) and [dependency manifest](https://github.com/lbjlaq/Antigravity-Manager/blob/0d7ccaf62dbc1e252640c4041af422ad00aecb38/src-tauri/Cargo.toml).

---

## System Requirements

| Mode | OS / Environment | CPU | RAM | Disk Space |
| :--- | :--- | :--- | :--- | :--- |
| **Headless / Docker (`amr-server`)** | Linux (`x86_64`, `ARM64`) / Docker | < 1 core | ~3–15 MB RSS | ~25 MB binary + config |
| **Desktop GUI (`amr`)** | Linux (X11 / Wayland), Windows 10/11, macOS 11+ | < 1 core | ~20–45 MB RSS | ~30 MB binary + config |

---

### Independence and responsible use

AMR runs independently of the original Antigravity application: it does not inspect or modify its files, credentials, or processes. Optional connectors can update configuration files for other supported clients. AMR communicates with upstream services using protocol signatures that the project aims to review and update as Antigravity evolves, approximately every two or three releases; updates are not guaranteed on that schedule.

For multiple accounts, AMR offers separate per-account proxy settings; using a trusted proxy is recommended when appropriate. There is no evidence that AMR or proxy use is safer than switching accounts in the official application, and neither guarantees privacy or prevents account restrictions. Use is at your own discretion and risk. This project is provided for informational and research purposes.

## Features

<details>
<summary><b>Protocol Parity &amp; API Endpoints</b> — OpenAI, Codex CLI, Claude, Gemini, Images, STT, MCP</summary>
<br/>

- **OpenAI Chat &amp; Codex CLI:** `POST /v1/chat/completions`, `POST /v1/responses` (streaming &amp; non-streaming `SseByteBuffer` framing with full `tool_calls` lifecycle), `GET /v1/models`, plus automatic `AMR: Safety Block` (`422 content_filter` / `refusal`) detection and localized Google Geo-Block / VPN diagnostics (`EN`, `RU`, `ZH`).
- **Image Generation:** `POST /v1/images/generations` mapping `size`, `aspect_ratio`, `quality`, and reference images into Gemini `imageConfig` with `b64_json`/`url` output and safety diagnostics.
- **Anthropic Claude &amp; Google Gemini:** `POST /v1/messages` (tool use, thinking blocks, usage emulation) and native `POST /v1beta/models/{*model_action}` / `GET /v1beta/models`.
- **Audio Transcription (STT):** `POST /v1/audio/transcriptions` powered by Gemini audio transcription.
- **Embedded MCP Server:** `POST /mcp` &amp; `POST /v1/mcp` exposing `google_web_search` and SSRF-hardened `fetch_web_page` without external Node.js processes.

</details>

<details>
<summary><b>Multi-Account Balancing, Quotas &amp; Tiers</b> — Smart routing, failover, proxy isolation</summary>
<br/>

- **Routing Strategies:** `Quota-Aware`, `Round-Robin`, and `Failover / Priority`, plus `Cache-First`, `Balanced`, and `Aggressive Spread` KV-cache affinity modes.
- **Per-Account HTTP / SOCKS5 Proxy Pool &amp; Failover:** Dedicated `proxy_url` (`http://`, `https://`, `socks5://`) per account with isolated `wreq` client pools and connection latency testing, automatic failover on `429`, `401/403`, `5xx`, and network errors, single-probe concurrency guard, and quota protection thresholds.
- **Subscription Tiers &amp; Model Routing:** Full recognition of `PRO`, `PLUS` (`g1-plus-tier`), `PRO PROMO`, and `FREE` accounts, configurable `requestType` (`agent` | `standard` | `none`), and regex/series `pattern => target_model` routing rules.

</details>

<details>
<summary><b>Hub profile and chat prompts</b> — BoringSSL TLS and Antigravity 2.43.1</summary>
<br/>

- **Unified BoringSSL Transport:** Single `wreq 6` client pool with HTTP/2 &amp; TLS fingerprint profiles (`AUTO`, `Chrome134`, `Chrome135`, `Chrome136`) and per-account `DeviceProfile` (`machine_id`, `mac_machine_id`, `dev_device_id`, `sqm_id`) with auto-rotation on rate limits.
- **Chat prompt prefix:** By default, AMR prepends the opening sentence of the Antigravity 2.43.1 coding assistant template to chat system instructions. Existing instructions follow it. To disable it, turn off **Antigravity prompt prefix** in **Spoofing** or set `spoof_prompt_prefix` to `false`. Dedicated search, transcription and image generation requests are excluded.
  > You are Antigravity, a powerful agentic AI coding assistant designed by the Google Deepmind team working on Advanced Agentic Coding.
- **Hub profile:** `2.43.1` (build CL `1051944599`) with automatic host OS and architecture detection. The version and CL can be overridden. Account sync supplies live model metadata; the fallback catalog includes six Gemini Helium variants. Availability depends on the account.
- **Anti-WAF &amp; Configurable Prompt Sanitizer:** Markdown-fence-safe prompt &amp; client-marker sanitization with independent billing-header stripping, conversation-content sanitization, customizable replacement alias, and custom blocked markers (`sanitize_prompt_text`), `retry-after`-aware WAF-429 `systemInstruction` folding, adaptive 429 cooldown with configurable jitter, and per-account max concurrency &amp; request pacing.

</details>

<details>
<summary><b>Headless Docker Server &amp; Web UI</b> — Pure Rust server with zero GUI dependencies</summary>
<br/>

- **Dedicated `amr-server` Binary:** Built with `--no-default-features` (excludes `Slint`, `GTK`, `X11`, `tray-icon`, and desktop `connectors`); add `--features web-admin` for the Web Admin UI used by the Docker image — ~3 MB RSS footprint.
- **Two Server Modes & REST API:** Full native-styled Web UI at `/` (`AMR_WEB_ADMIN=true`) with embedded Docs & API tab, or pure headless API proxy (`AMR_WEB_ADMIN=false`) alongside full `/api/v1/*` Management & Stats REST API.
- **Reverse Proxy &amp; Auth Ready:** Supports `AMR_BASE_URL` (including subpaths like `https://example.com/amr`), `X-Forwarded-Proto`, salted SHA-256 `AMR_ADMIN_PASSWORD` with `HttpOnly; SameSite=Strict` session cookies, and `master_api_key` enforcement on API routes.

</details>

<details>
<summary><b>Desktop UI, Auto-Updated Connectors &amp; Security</b> — 14 languages, atomic storage</summary>
<br/>

- **Native Slint Desktop App &amp; Portable Mode:** Supports **Portable mode** (`amr.json` next to the executable), system tray, autostart (Linux XDG, Windows Registry, macOS LaunchAgent), live traffic inspector, latency percentiles (`p50`/`p95`/`p99`), and model diagnostics across **14 languages** (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`, `JA`, `KO`, `IT`, `PL`, `TR`, `VI`).
- **15 Auto-Updated Agent Connectors:** Automatically syncs and updates configs on account/model changes for **OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline / Roo Code, OpenClaw, Windsurf, Factory Droid, and Hermes** using BOM/JSONC-safe writers.
- **Deployment Hardening:** Atomic `NamedTempFile` persistence with `0o600` Unix permissions on `config.json`, strict CSP/`X-Frame-Options` headers on Web UI, and mandatory `master_api_key` on non-loopback bindings.

</details>

---

## Installation

### Prebuilt Releases

Download AppImage, `.deb`, `.rpm`, Windows portable `.exe`, or macOS `.dmg` (`x86_64` &amp; `ARM64`) from [**Releases**](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest).

### Building from Source

```bash
# Desktop GUI (requires Slint / system graphics dependencies)
cargo build --release --locked

# Headless Server with Web Admin UI (zero GUI dependencies)
cargo build --release --locked --no-default-features --features web-admin --bin amr-server

# Pure headless API proxy (no Web Admin UI)
cargo build --release --locked --no-default-features --bin amr-server
```

### Docker (Headless Server)

Set a strong admin password at runtime, or sign in with the generated master API key stored in `amr-data/config.json`. Docker Compose does not set a default password.

```bash
# With Web UI at / behind a reverse proxy or direct port
AMR_BASE_URL=https://amr.example.com \
AMR_ADMIN_PASSWORD=your-strong-password \
docker compose up -d --build

# Pure headless API proxy (Web UI disabled)
AMR_WEB_ADMIN=false AMR_MASTER_API_KEY=sk-amr-your-key docker compose up -d --build
```

---

## Usage

```bash
# Launch Desktop GUI
./target/release/amr

# Launch Desktop GUI minimized (add --web-admin only if built with `--features web-admin`)
./target/release/amr --port 8045 --config /path/to/config.json --start-minimized

# Launch Headless Server with Web Admin UI (built with --features web-admin)
AMR_HOST=0.0.0.0 AMR_PORT=8045 AMR_BASE_URL=https://amr.example.com/amr AMR_ADMIN_PASSWORD=secret \
  ./target/release/amr-server --config /data/amr.json
```

### Check protocol compatibility

```bash
cargo test --locked --no-default-features --lib --test compatibility
```

The suite replays synthetic events through the chat adapters and checks request headers on a local HTTP server. It covers fragmented UTF-8, late usage, tool calls, reasoning, interrupted streams, quota isolation and cancellation. It requires no Google credentials and consumes no model quota. CI runs it on pull requests and pushes to `main`. Release publication requires a passing run. These checks cover AMR's API contracts; they cannot establish wire-level equivalence with a specific Antigravity build.

---

## License

MIT License — see [LICENSE](LICENSE) for details.
