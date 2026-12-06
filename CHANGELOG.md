# Changelog

All notable changes to **Antigravity-Manager-Rust (AMR)** will be documented in this file.

## [1.3.0] - 2026-12-06

### Fixes & Packaging (Updated)
- **Wayland / Dock Quit & Tray Exit:** Allowed Dock/WM Quit requests to close cleanly and ensured tray `Exit` terminates the process reliably on Wayland.
- **AppImage Desktop Integration:** Preserved existing `amr.desktop` entries managed by AppImage integrators (e.g. Gear Lever) instead of overwriting them on startup.
- **403 Validation Link Priority:** Prioritized `validation_url` over generic Google help links on `403 VALIDATION_REQUIRED` responses.
- **Packaging & CI:** Updated AUR `PKGBUILD` / `.SRCINFO`, standardized release workflow titles, and updated README roadmap.

### Protocol, Streaming & Security
- **P0/P1/P2 Protocol & Streaming Fixes:** Hardened OpenAI (`/v1/chat/completions`), Anthropic (`/v1/messages`), and Gemini (`/v1beta/*`) handlers, SSE UTF-8 streaming (`SseByteBuffer`), OAuth token flow, `thoughtSignature` caching, and envelope alignment.
- **Per-Account Concurrency & Auth/Ban Unification:** Added per-account concurrency semaphores and request pacing (`acquire_account_slot`), unified 401/403/ToS error handling across inference, health probes, and OAuth, and enforced `0` servable models for banned accounts while keeping the model catalog visible.
- **Deployment & Header Hardening:** Enforced mandatory `master_api_key` on non-loopback binds, `0o600` Unix permissions on `config.json`, `x-goog-user-project` governance on token-refresh retries and health probes, and wired concurrency/auth/error formatting into `src/proxy/audio.rs` (STT & `/v1/search`).

### Accounts, UI & Localization
- **8-Language Localization:** Added `UK`, `DE`, `FR`, `ES`, and `PT` translation bundles alongside `EN`, `RU`, and `ZH` (386 keys each) with live UI language switching.
- **PRO PROMO Tier Detection:** Distinguished `PRO PROMO` trial/promo plans from paid `PRO` accounts.
- **Spoofing & Proxy UI Overhaul:** Added scrollable Spoofing settings with an unlockable safety lock and dynamic risk indicators, `auto_start_proxy` support, Models/Language UI polish, and enabled non-recommended models by default.
- **Tray & Cleanup:** Isolated per-app tray icon temp directory to prevent collisions and removed unused stealth config flags, `show_about_tab`, dead UI bindings, and unused i18n keys.

### Core Architecture, CI & Docs
- **Headless-Ready Core (`gui` Feature Gate):** Gated `slint`, `tray-icon`, `arboard`, `image`, and `gtk` behind the default `gui` feature so `amr` core compiles cleanly without GUI dependencies (`--no-default-features --lib`).
- **CI & Cross-Platform Builds:** Added Windows cross-check CI job, restored Windows target compilation, tracked `Cargo.lock` for `--locked` builds, and configured `.github/workflows/release.yml` to extract release notes from `CHANGELOG.md`.
- **Documentation & Screenshots:** Overhauled `README.md` with an objective comparison vs. `lbjlaq/Antigravity-Manager`, stack badges, collapsible `v1.3.0` screenshots, and Roadmap.

---

## [1.2.0] - 2026-12-01

### Protocol, Anti-WAF & Architecture
- **Official Envelope & BoringSSL Transport:** Added `align_official_envelope` (`preserve_order`), UUIDv4 `requestId`s, Hub `2.33.0` (`os_type=windows; arch=amd64`) UA pairing, unified `15s/3600s` GFE `wreq` pool, `FNV-1a` `sessionId`, and `x-goog-user-project` governance.
- **Prompt Sanitizer & `thoughtSignature` Cache:** Added markdown-fence-safe prompt sanitization (`prompt_sanitizer` + regex billing-header removal), JSON Schema sanitization (`$schema`, `const`, `propertyNames`), persistent atomic `thought_cache.json`, cross-model `thoughtSignature` policy, and `retry-after`-aware WAF-429 fold retries.
- **Failover Routing & Localized Errors:** Switched default routing strategy to `Failover`, added optional `thinking off -> low` spoofing toggle, and localized upstream `400`–`504`, OAuth, proxy, and ToS error messages.
- **Modular Codebase Refactor:** Split `server.rs`, `antigravity.rs`, `main.rs`, and `ui/app.slint` into focused modules (`server/*`, `antigravity/*`, `src/app/*`, `ui/types.slint`, `ui/components/common.slint`) and expanded test coverage to 75+ tests.

### Accounts, Stats & Desktop Lifecycle
- **Account Health & Smart Recovery:** Added one-click `Test Account` diagnostics, automatic health check on OAuth/token add, parallelized quota sync & `Update & Enable` checks, `Verify Account` / `Submit Appeal` actions, and strict `PROBING` vs `ERROR` state separation.
- **Stats, Config & Desktop:** Added `config_version` auto-migration, atomic `stats.json` persistence with time-range filtering (`Today / 7D / 30D / All Time`) and real `thoughtsTokenCount` tracking, `Hide Unavailable Models` toggle, nearest reset card, AppImage autostart resolution, `start-minimized` tray fix, and fixed-port single-instance lock.
