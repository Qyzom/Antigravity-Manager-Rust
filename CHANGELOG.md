# Changelog

All notable changes to **Antigravity-Manager-Rust (AMR)** will be documented in this file.

## [1.3.0] - 2026-12-04

### Features & Security
- **8-Language Localization:** Added `UK`, `DE`, `FR`, `ES`, and `PT` translation bundles alongside `EN`, `RU`, and `ZH` (386 keys each), with live UI language switching.
- **Per-Account Concurrency Limiter & Auth/Ban Unification:** Added per-account concurrency semaphores and request pacing, unified 401/403/ToS error handling across inference/health/OAuth paths, and preserved model catalogs while reporting `0` servable models for banned accounts.
- **Spoofing & Proxy UI Overhaul:** Added scrollable Spoofing settings with an unlockable safety lock and dynamic risk indicators, `auto_start_proxy` support, and updated Models/Language UI polish.
- **Audio & Header Hardening:** Wired `acquire_account_slot`, `mark_account_auth_error`, `format_amr_error_message`, and `x-goog-user-project` governance into `src/proxy/audio.rs` and token-refresh/health-probe paths.

### CI, Packaging & Fixes
- **CI & Cross-Platform Builds:** Added Windows cross-check CI job, tracked `Cargo.lock` for reproducible `--locked` builds, and restored Windows target compilation.
- **Tray & Model Visibility:** Isolated tray icon temp directory per app to prevent collisions and enabled showing non-recommended models by default.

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
