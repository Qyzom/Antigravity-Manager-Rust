<div align="center">

<img src="assets/logo.png" alt="AMR Logo" width="104" />

# Antigravity-Manager-Rust (AMR)

[![Version](https://img.shields.io/badge/Version-v1.3.1-blue.svg)](https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-orange.svg)](https://www.rust-lang.org/)
[![Slint](https://img.shields.io/badge/UI-Slint_1.9-blueviolet.svg)](https://slint.dev/)

Standalone AI API gateway & multi-account quota balancer in pure Rust for Linux and Windows (`x86_64` & `ARM64`).

<br/>

<img src="assets/screenshots/dashboard.png" alt="AMR Dashboard" width="780"/>

</div>

---

## Overview

**Antigravity-Manager-Rust (AMR)** turns Antigravity OAuth accounts into standard local API endpoints without requiring Antigravity IDE to be installed and without touching IDE files (`state.vscdb`, Keychain, `storage.json`). Built with **Rust**, **Slint 1.9**, and **BoringSSL (`wreq`)** (~26k LOC across ~20.6k Rust and ~5.5k Slint).

---

## Features

- **OpenAI Compatible:** `POST /v1/chat/completions`, `GET /v1/models`, `POST /v1/audio/transcriptions`, `POST /v1/search`.
- **Anthropic Claude Compatible:** `POST /v1/messages` (thinking blocks, `signature_delta`, parallel & non-streaming `tool_use` mapping).
- **Google Gemini Native:** `POST /v1beta/models/{model}:generateContent`, `:streamGenerateContent`, `:countTokens`.
- **Embedded MCP Server:** `POST /mcp`, `POST /v1/mcp` (`google_web_search` and SSRF-hardened `fetch_web_page`).
- **8 Agent Connectors:** OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline, Roo Code.
- **Stability & Security:** `Failover` default routing, per-account concurrency semaphore & request pacing, singleflight OAuth refresh, `0o600` file permissions, mandatory `master_api_key` on non-loopback binds, and 8-language UI (`EN`, `RU`, `ZH`, `UK`, `DE`, `FR`, `ES`, `PT`).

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

## Project Structure

```text
AMR/
├── .github/workflows/                 # CI & multi-platform release workflows
├── assets/                            # Icons & README screenshots
├── i18n/                              # 8-language JSON bundles (386 keys each)
├── packaging/                         # Linux DEB/RPM/AppImage & Windows NSIS/MSI scripts
├── src/
│   ├── app/                           # Desktop lifecycle, i18n bridge, UI helpers
│   ├── proxy/                         # Axum server, OpenAI/Claude/Gemini/MCP/Audio handlers
│   ├── tray/                          # System tray icon & localized menu
│   ├── cli.rs                         # Clap CLI parser
│   ├── config.rs                      # AppConfig & atomic persistence
│   ├── connectors.rs                  # 8-client connector installers
│   ├── i18n.rs                        # TranslationBundle loader
│   ├── lib.rs
│   └── main.rs
├── tests/                             # Integration tests
├── ui/                                # Slint 1.9 UI layout & components
├── CHANGELOG.md
├── AGENTS.md
├── README.md
└── LICENSE
```

---

## License

MIT License — see [LICENSE](LICENSE) for details.
