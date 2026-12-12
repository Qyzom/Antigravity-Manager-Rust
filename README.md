<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# Antigravity-Manager-Rust (AMR)

[![Version](https://img.shields.io/badge/Version-v1.4.0-blue.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)
[![Tokio](https://img.shields.io/badge/Async-Tokio_1-black.svg?logo=rust)](https://tokio.rs/)
[![Axum](https://img.shields.io/badge/HTTP-Axum_0.8-teal.svg)](https://github.com/tokio-rs/axum)
[![BoringSSL](https://img.shields.io/badge/TLS-BoringSSL_(wreq)-success.svg)](https://github.com/0x676e67/wreq)
[![Platforms](https://img.shields.io/badge/Platform-Linux_%7C_Windows_%7C_macOS_%7C_Docker-lightgrey.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)

Standalone, zero-invasion AI API gateway & multi-account quota balancer in pure Rust for Linux, Windows, macOS (`x86_64` & `ARM64`), and Docker (`amr-server`).

<br/>

<img src="assets/screenshots/dashboard.png" alt="AMR Dashboard" width="780"/>

<details>
<summary>View all screenshots (Accounts, Models &amp; MCP, Proxy Layer, Spoofing, Logs, Stats, Settings, Connectors)</summary>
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

## Comparison vs. Antigravity-Manager (`lbjlaq/Antigravity-Manager`)

| Parameter | Antigravity-Manager-Rust (AMR) | [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) (Antigravity Tools v5.0.6) |
| :--- | :--- | :--- |
| **Scope** | Standalone AI API proxy, multi-account quota balancer, desktop GUI & dedicated headless Docker server | IDE account switcher + local API relay + admin server |
| **Antigravity integration** | Independent gateway: leaves the original app’s files, credentials, and processes untouched; no IDE installation required | Offers IDE account switching and integration with its local account state ([example](https://github.com/lbjlaq/Antigravity-Manager/issues/3221)) |
| **License** | `MIT` (permissive, commercial use allowed) | `CC-BY-NC-SA-4.0` (non-commercial, ShareAlike) |
| **UI & Runtime** | Native `Slint 1.9` desktop UI + dedicated headless `amr-server` with Vanilla HTML/JS Web UI | `Tauri v2` + `React` WebView + Rust backend |
| **HTTP Server & TLS** | `Axum 0.8` + unified `wreq 6` (BoringSSL) | `Axum 0.7` + mixed `reqwest` (`rustls`) & `rquest 5.1` (BoringSSL) |
| **Storage &amp; Portability** | 3 separate atomic JSON files (`config.json`, `stats.json`, `thought_cache.json`) + **Portable mode** (`amr.json` next to binary) | Bundled SQLite (`rusqlite 0.32`) + local app config (`~/.antigravity_tools/`) |
| **Footprint &amp; Binary Size** | Linux `x86_64`: `.rpm` `14.0 MB`, `.deb` `20.0 MB`, `AppImage` `20.4 MB`; Desktop `~22 MB RSS`, Headless `amr-server` `~3.2 MB RSS` | Linux `x86_64`: `.rpm` `48.2 MB`, `AppImage` `116.2 MB`, `antigravity-server` `26.6 MB` (links GTK/WebKit) |
| **Repository Files** | `130` tracked files (`git ls-files`) | `583` files (`main` branch) |
| **API Endpoints** | OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/images/generations`, `/v1/models`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), STT (`/v1/audio/transcriptions`) | OpenAI (`/v1/chat/completions`, `/v1/responses`, `/v1/images/*`, `/v1/models`), Anthropic (`/v1/messages`), Gemini (`/v1beta/*`), STT (`/v1/audio/transcriptions`), Admin API |
| **MCP Server** | Built-in `/mcp` & `/v1/mcp` (`google_web_search`, SSRF-hardened `fetch_web_page`) | No built-in MCP server |
| **Routing & Caching** | `Failover` / `QuotaAware` / `RoundRobin`, tiered routing (`PRO`/`PLUS`/`PRO PROMO`/`FREE`), regex/series routing, per-account HTTP/SOCKS5 `proxy_url`, 403/ToS detector, single-probe guard, KV-cache affinity, configurable `requestType` | Series/regex model router, tiered routing (Ultra/Pro/Plus/Free), sticky sessions, configurable `requestType`, silent Flash downgrade |
| **Anti-WAF & Resilience** | `align_official_envelope` (`preserve_order`), markdown-safe sanitizer, `thoughtSignature` cache, `retry-after`-aware WAF-429 fold, 100 MiB request body limit | `signature_cache`, `qos_guardian`, automatic `429`/`401` retry & rotation, 100 MB payload limit |
| **Client Connectors** | 12 built-in auto-updated connectors (BOM/JSONC-safe split API & MCP config) | Built-in sync for CLI/OpenCode/Droid/Hermes/OpenClaw + manual guides |
| **UI Languages** | 14 (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`, `JA`, `KO`, `IT`, `PL`, `TR`, `VI`) | 12 (`AR`, `EN`, `ES`, `JA`, `KO`, `MY`, `PT`, `RU`, `TR`, `VI`, `ZH`, `ZH-TW`) |
| **Platforms & Packaging** | Linux (`x86_64`, `ARM64`: AppImage, `.deb`, `.rpm`), Windows (`x86_64`, `ARM64`: portable `.exe`), macOS (`Apple Silicon`, `Intel`: `.dmg`), Docker (`amr-server`) | Windows (`.exe`), macOS (`.dmg`, Homebrew), Linux (`.deb`, `.rpm`, AppImage), Docker / headless `antigravity-server` |


## System Requirements

| Mode | OS / Environment | CPU | RAM | Disk Space |
| :--- | :--- | :--- | :--- | :--- |
| **Headless / Docker (`amr-server`)** | Linux (`x86_64`, `ARM64`), macOS, Windows, Docker | 1 vCPU+ | ~5–15 MB RSS (64 MB container min) | ~25 MB binary + config/logs |
| **Desktop GUI (`amr`)** | Linux (X11 / Wayland), Windows 10/11, macOS 11+ | 2 cores+ | ~20–45 MB RSS | ~30 MB binary + config/logs |

---

### Independence and responsible use

AMR runs independently of the original Antigravity application: it does not inspect or modify its files, credentials, or processes. Optional connectors can update configuration files for other supported clients. AMR communicates with upstream services using protocol signatures that the project aims to review and update as Antigravity evolves, approximately every two or three releases; updates are not guaranteed on that schedule.

For multiple accounts, AMR offers separate per-account proxy settings; using a trusted proxy is recommended when appropriate. There is no evidence that AMR or proxy use is safer than switching accounts in the official application, and neither guarantees privacy or prevents account restrictions. Use is at your own discretion and risk. This project is provided for informational and research purposes.

## Features

**Antigravity-Manager-Rust (AMR)** is a standalone AI API gateway, multi-account quota balancer, and headless Docker server that exposes Google Antigravity OAuth accounts as OpenAI, Anthropic Claude, Google Gemini, STT, and MCP endpoints. Built in **Rust** with **Axum 0.8**, **BoringSSL (`wreq 6`)**, and a native **Slint 1.9 (`femtovg`)** desktop UI under the **MIT** license, AMR requires zero IDE installation and stores all state in atomic JSON files.

<details>
<summary><b>Protocol Parity &amp; API Endpoints</b> — OpenAI, Codex CLI, Claude, Gemini, Images, STT, MCP</summary>
<br/>

- **OpenAI Chat &amp; Codex CLI:** `POST /v1/chat/completions`, `POST /v1/responses` (streaming &amp; non-streaming `SseByteBuffer` framing with full `tool_calls` lifecycle), `GET /v1/models`.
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
<summary><b>Anti-WAF, Official Envelope &amp; Stealth</b> — BoringSSL TLS + 2.38.0 alignment</summary>
<br/>

- **Unified BoringSSL Transport:** Single `wreq 6` client pool with HTTP/2 &amp; TLS fingerprint profiles (`AUTO`, `Chrome134`, `Chrome135`, `Chrome136`) and per-account `DeviceProfile` (`machine_id`, `mac_machine_id`, `dev_device_id`, `sqm_id`) with auto-rotation on rate limits.
- **Official 2.38.0 Protocol Emulation:** `align_official_envelope` (`preserve_order`), Hub `2.38.0` (`CL 1035709027`) `User-Agent` with host OS/arch mirroring (`AUTO`, `LINUX`, `WINDOWS`, `MACOS`, `amd64`/`arm64`), `OfficialModelMeta` catalog (`model_enum`, `thinkingLevel`, `maxOutputTokens: 64000` for Claude), FNV-1a `sessionId`, deterministic UUIDv5 `conversationId`, optional `anthropic-beta` header, `thinking_off_to_low` mapping, and persistent atomic `thoughtSignature` cache (`skip_thought_signature_validator`).
- **Anti-WAF &amp; Traffic Shaping:** Markdown-fence-safe prompt &amp; client-marker sanitization (`sanitize_prompt_text`), `retry-after`-aware WAF-429 `systemInstruction` folding, adaptive 429 cooldown with configurable jitter, and per-account max concurrency &amp; request pacing.

</details>

<details>
<summary><b>Headless Docker Server &amp; Web UI</b> — Pure Rust server with zero GUI dependencies</summary>
<br/>

- **Dedicated `amr-server` Binary:** Built with `--no-default-features` (excludes `Slint`, `GTK`, `X11`, `tray-icon`, and desktop `connectors`) — ~3 MB RSS footprint.
- **Two Server Modes & REST API:** Full native-styled Web UI at `/` (`AMR_WEB_ADMIN=true`) with embedded Docs & API tab, or pure headless API proxy (`AMR_WEB_ADMIN=false` / `--no-web-admin`) alongside full `/api/v1/*` Management & Stats REST API.
- **Reverse Proxy &amp; Auth Ready:** Supports `AMR_BASE_URL` (including subpaths like `https://example.com/amr`), `X-Forwarded-Proto`, salted SHA-256 `AMR_ADMIN_PASSWORD` with `HttpOnly; SameSite=Strict` session cookies, and `master_api_key` enforcement on API routes.

</details>

<details>
<summary><b>Desktop UI, Auto-Updated Connectors &amp; Security</b> — 14 languages, atomic storage</summary>
<br/>

- **Native Slint Desktop App &amp; Portable Mode:** Supports **Portable mode** (`amr.json` next to the executable), system tray, autostart (Linux XDG, Windows Registry, macOS LaunchAgent), live traffic inspector, latency percentiles (`p50`/`p95`/`p99`), and model diagnostics across **14 languages** (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`, `JA`, `KO`, `IT`, `PL`, `TR`, `VI`).
- **12 Auto-Updated Agent Connectors:** Automatically syncs and updates configs on account/model changes for **OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline / Roo Code, OpenClaw, Windsurf, Factory Droid, and Hermes** using BOM/JSONC-safe writers.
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

# Headless Server (zero GUI dependencies)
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

# Launch Desktop GUI minimized with optional Web Admin
./target/release/amr --port 8045 --config /path/to/config.json --start-minimized --web-admin

# Launch Headless Server directly
AMR_HOST=0.0.0.0 AMR_PORT=8045 AMR_BASE_URL=https://amr.example.com/amr AMR_ADMIN_PASSWORD=secret \
  ./target/release/amr-server --config /data/amr.json
```

---

## License

MIT License — see [LICENSE](LICENSE) for details.
