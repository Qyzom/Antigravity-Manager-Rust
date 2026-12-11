# AMR Roadmap

This document outlines the upcoming standalone tools and architectural milestones for **Antigravity-Manager-Rust (AMR)**.

---

## 1. Antigravity IDE & Host Account Switcher (`SwitchEngine`)

Native cross-platform account switching directly inside local Antigravity clients and CLI hosts (inspired by the modular `SwitchEngine` architecture):

- **Target Hosts:**
  - `Antigravity App` (standalone desktop client)
  - `Antigravity IDE` (VS Code-based IDE)
  - `ACP Plugin`
  - `agy` CLI
- **Credential & State Pipeline:**
  - **Storage & Fingerprint Sync:** Write device/machine profile identifiers into host `storage.json` / `app_storage.json`.
  - **SQLite `state.vscdb` Injection:** Atomically update `User/globalStorage/state.vscdb` (`busy_timeout`) with Protobuf-encoded `antigravityUnifiedStateSync.oauthToken` and expiry metadata.
  - **OS Keyring & File Fallback:** Persist credentials in macOS Keychain, Linux GNOME Keyring / Secret Service, or Windows DPAPI with explicit disk flush guarantees.
  - **Session Scope Cleanup & Safe Restart:** Clear stale session scope caches (required on 2.34.0+ to avoid `language_server` scope conflicts) and gracefully stop/relaunch the target host process.

---

## 2. Headless Server CLI Utility (`amr-cli` / `am`)

A lightweight terminal-first CLI utility for server, VPS, and Docker administration without a browser or GUI:

- **Remote & Local Control:** Works against local `config.json` or remotely against `amr-server` over `/api/v1/*` (`AMR_BASE_URL` + `AMR_MASTER_API_KEY`).
- **Operations:**
  - Inspect accounts, tiers (`PRO` / `PLUS` / `PRO PROMO` / `FREE`), and 5h/weekly quota reset timers.
  - Enable, disable, refresh, or remove accounts (`am accounts list|refresh|toggle|delete`).
  - Query live model catalog, run diagnostics, inspect traffic logs, and view latency/token stats (`am stats`, `am models diagnose`).
  - Sync auto-updated IDE/CLI connectors (`am connectors sync`).

---

## 3. Zero-Proxy GUI + CLI Utility (`amr-switcher`)

A dedicated, ultra-lightweight desktop and CLI edition (**Zero-Proxy**) focused strictly on quota monitoring and instant account switching **without** running a local HTTP proxy backend:

- **Zero Proxy Backend:** Does not bind ports or run Axum/BoringSSL proxy listeners — ideal for users who only want native Antigravity IDE/CLI account switching and quota visibility.
- **Native Slint UI + `am` CLI:** Shares the core quota/OAuth/switcher crate (`amr-core` / `SwitchEngine`) with minimal RAM footprint, tray quick-switch menu, and 5-hour / weekly quota countdowns.
