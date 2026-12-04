<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="110" />

# AMR (Antigravity Manager Rust)

**Ultra-lightweight, 100% autonomous AI API gateway & multi-account quota manager.**  
*Linux & Windows (`x86_64` & `ARM64`) • Pure Rust • BoringSSL TLS/HTTP2 (`wreq 6`) • Slint 1.9 Native GUI • Zero Telemetry*

[![Version](https://img.shields.io/badge/Version-v1.2.3-0ea5e9.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![TLS](https://img.shields.io/badge/TLS-BoringSSL_(wreq_6)-10b981.svg)](https://github.com/0x676e67/wreq)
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

## Disclaimer & Limitation of Liability

> [!CAUTION]
> **FOR EDUCATIONAL AND RESEARCH PURPOSES ONLY.**  
> This repository and all accompanying source code are published strictly for educational, research, and protocol-interoperability study.
>
> - **Real Ban Risk:** Google actively monitors upstream API traffic with automated anti-fraud and Terms-of-Service enforcement systems. **Google permanently bans or restricts accounts** for aggressive automation, high-concurrency request bursts, or unauthorized proxy usage.
> - **No Warranty & No Liability:** This software is provided *"AS IS"*, without warranty of any kind. The authors and contributors assume **no responsibility or liability whatsoever** for any account suspensions, bans, data loss, quota revocation, or any direct or indirect damages arising from using, modifying, or distributing this software. You use it entirely at your own risk.

---

## Philosophy & Design Goals

**AMR (Antigravity Manager Rust)** follows the Unix philosophy: **do one thing and do it exceptionally well.**

- **Pure API Gateway & Quota Balancer:** AMR focuses solely on turning Antigravity OAuth accounts into clean, standards-compliant **OpenAI**, **Anthropic Claude**, **Google Gemini Native**, **Speech-to-Text**, and **MCP** endpoints.
- **Supported Platforms:** Official prebuilt binaries for **Linux** (`AppImage`, `DEB`, `RPM`) and **Windows** (`EXE`) on `x86_64` and `ARM64` (macOS builds are not published solely because there is no Apple hardware available to test builds reliably, though the pure Rust + Slint codebase is cross-platform).
- **100% Autonomous & Zero-Invasion:** AMR **does not require** the official Antigravity IDE to be installed and **never touches, reads, or patches** third-party application files (`state.vscdb`, OS Keychain, `storage.json`). It intentionally omits brittle, OS-specific IDE account-switching hacks—dedicated standalone CLI utilities are better suited for that job. Unsupported enterprise-only endpoints (like Imagen 3, which returns `SUBSCRIPTION_REQUIRED #3501` on standard accounts) are omitted rather than faked.
- **Clean-Room Rust Architecture:** Protocol behavior (combining manual reverse-engineering and verified open research) is implemented from scratch in clean, modular Rust (`axum 0.8`, `wreq 6` BoringSSL, Slint 1.9) with ~22 MB RSS memory usage, zero WebView/Electron/SQLite bloat, and zero telemetry.
- **Maintenance & Release Philosophy:** As long as this repository is not archived, it is actively maintained and adapts to upstream Google protocol changes **faster than heavy monolithic alternatives**—thanks to a lean ~19k LOC Rust codebase and fast compilation. Releases are intentionally deliberate rather than daily "patch-on-patch-on-patch" hotfixes: we update when Google actually changes the protocol or when meaningful improvements land.

---

## Supported Clients
- **OpenCode**, **Claude Code**, **Codex CLI**, **Gemini CLI**, **DeepSeek Harness**
- **Cursor**, **Cline**, **Roo Code**, **Windsurf**, and any OpenAI / Anthropic / Gemini SDK

---

## Key Features

### 1. Multi-Protocol API Gateway
- **OpenAI Compatible:** `POST /v1/chat/completions`, `GET /v1/models`, `POST /v1/audio/transcriptions` (`whisper-1` / `stt-1` → `gemini-3.5-transcribe`), `POST /v1/search`
- **Anthropic Claude Compatible:** `POST /v1/messages` (full `thinking` / `signature_delta` & parallel `tool_use` translation)
- **Google Gemini Native:** `POST /v1beta/models/{model}:generateContent`, `POST /v1beta/models/{model}:streamGenerateContent`
- **Embedded MCP Server:** `POST /mcp` & `POST /v1/mcp` exposing `google_web_search` and SSRF-hardened `fetch_web_page`

### 2. Official Protocol Alignment & Anti-Detection
- **BoringSSL TLS/HTTP2 Impersonation (`wreq 6`):** Per-account isolated connection pools (`account.id | proxy_url | tls_profile`) with Chrome 134–136 TLS/HTTP2 fingerprints (consistent across inference, quota sync, health checks, and OAuth refresh) and Google GFE-tuned keep-alive/idle timeouts (`15s` pool idle, `10s` connect, `3600s` stream timeout).
- **Exact Envelope & Key Ordering:** Uses `serde_json/preserve_order` to match the official Antigravity client's JSON key order, UUIDv4 `requestId` structure, `conversationId` (UUIDv5-as-v4), FNV-1a `sessionId`, `request.labels`, `x-goog-user-project` governance, and `antigravity/hub/2.33.0` `User-Agent` (`os_type=windows; arch=amd64`).
- **Markdown-Safe WAF Sanitizer & Thought Cache:** Strips third-party CLI billing headers and client markers outside code fences (`sanitizer.rs`), folds `systemInstruction` only on non-`Retry-After` WAF 429s, and persists `thoughtSignature`s atomically in `thought_cache.json`.
- **Locked Spoofing Controls:** Advanced protocol spoofing parameters are locked by default behind a 5-second anti-fraud confirmation gate (`spoofing_unlocked`) with high-risk options highlighted.

### 3. Quota Balancing, Concurrency Guard & Telemetry
- **Smart Balancer & Burst Protection:** `Failover` routing by default (single active account until exhausted), per-account concurrency semaphore (`max_concurrent_per_account`), jittered request pacing (`request_pacing_ms`), KV-cache session stickiness, `probing_in_flight` single-probe guard, exponential cooldowns, and unified 401/403/ToS account auto-disable across all endpoints.
- **Dashboard & Nearest Reset:** Live 5-hour & weekly quota gauges (with optional hundredths precision like `85.42%`), **Nearest Quota Reset & Account Pool** card, and configurable block visibility in Settings.
- **Localized API Error Diagnostics:** Clear, actionable error messages in `EN` / `RU` / `ZH` for `400` context limits, `401`/`403` OAuth/ToS/validation blocks, `429` probing/quarantine/quota/capacity, `502` proxy/network errors, and `503`/`504`.
- **Real-Time Telemetry & Config Migration:** Lock-free atomic counters, time-range filtering (`Today` / `7 Days` / `30 Days` / `All Time`), `thoughtsTokenCount` tracking, atomic `stats.json` persistence, and `config_version` auto-migration.

---

## Installation & CLI

Download prebuilt binaries (`AppImage`, `DEB`, `RPM`, `Windows EXE` for `x86_64` & `ARM64`) from [GitHub Releases](https://github.com/Qyzom/Antigravity-Manager-Rust/releases).

### CLI Flags
```bash
amr --port 8045
amr --config /path/to/config.json --port 8045
amr --start-minimized
```

| Flag | Description |
| :--- | :--- |
| `--port <PORT>` | Override listening port (default `8045`) |
| `--config <PATH>` | Use custom `config.json` path |
| `--start-minimized` | Launch minimized to system tray |

---

## Contributing & Testing Help Needed

> [!NOTE]
> **Have Apple Silicon / macOS hardware or a \$200 / Enterprise Google AI subscription?**  
> We welcome pull requests, bug reports, and protocol traces! Because we do not have local access to macOS hardware or \$200/enterprise-tier accounts, there are platform-specific and tier-specific edge cases we cannot reproduce or verify ourselves. Your contributions help fix bugs we technically cannot catch locally.

---

## Comparison with Alternatives

> [!NOTE]
> **Test Environment & Benchmark Baseline:**  
> Measured on **CachyOS (`Linux 7.3.6-1-cachyos x86_64`)**, **Intel Core i5-11600KF @ 3.90GHz**, comparing **AMR `v1.2.3`** against **`lbjlaq/Antigravity-Manager` (`Antigravity Tools v5.0.5`)**.

| Metric / Capability | AMR (`v1.2.3`) | `lbjlaq/Antigravity-Manager` (`v5.0.5`) |
| :--- | :--- | :--- |
| **UI & Runtime Stack** | Pure Rust + Slint 1.9 (`femtovg`), zero WebView/SQLite | Tauri v2 + React + WebView + SQLite |
| **Linux `x86_64` AppImage Size** | **20.1 MB** (`AMR-1.2.3-x86_64.AppImage`) | **118.5 MB** (`Antigravity.Tools_5.0.5_amd64.AppImage`) |
| **Measured Startup RSS Memory** | **~18.6 MB** (`19,096 KB` via `ps`) | WebView-backed (typically 150–400+ MB) |
| **IDE Invasion / Privacy** | **100% Autonomous** — never reads or patches IDE `state.vscdb` / Keychain | Integrates with local IDE account switching |
| **TLS & Protocol Spoofing** | `wreq 6` BoringSSL (`Chrome 134–136`) + `preserve_order` JSON + FNV-1a `sessionId` + locked UI gate | `User-Agent` spoofing + sticky sessions + circuit breaker |
| **Burst & Ban Protection** | `Failover` default + per-account concurrency semaphore + jittered pacing + unified 401/403/ToS auto-disable | Sticky `CacheFirst` + Pedal Mode priority scheduling |
| **Security Hygiene** | `0o600` `config.json` permissions, SSRF IP-pinning in MCP, mandatory `master_api_key` on non-loopback bind | Dual `API_KEY` / `WEB_PASSWORD` separation |
| **Extra Endpoints & Server** | OpenAI / Claude / Gemini / STT / Search / MCP *(Image Gen & Server/Docker on Roadmap)* | Includes `/v1/responses`, `/v1/images/*`, `:countTokens`, Web UI & Docker |

---

## TODO / Roadmap

- [ ] **Full Server Mode & Docker Support:** Rework the server architecture for standalone deployments with a dedicated Web UI admin console and official multi-arch (`x86_64` / `ARM64`) Docker images (temporary `--headless` flag was removed until this rewrite lands).
- [ ] **macOS Support:** Build, test, and publish native macOS releases (`Apple Silicon` & `Intel`).
- [ ] **Image Generation Endpoints:** Implement OpenAI-compatible `/v1/images/generations` and `/v1/images/edits` routes.
- [ ] **MCP Sync Fixes (OpenCode & others):** Improve MCP connector synchronization reliability, especially for **OpenCode** (including proper auth header forwarding when `master_api_key` is enabled).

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
