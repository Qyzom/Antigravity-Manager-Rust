# Changelog

All notable changes to **Antigravity-Manager-Rust (AMR)** will be documented in this file.

## [1.3.2] - 2026-12-11

### macOS Support & Packaging
- **Native macOS Builds (`ARM64` & `x86_64`):** Added macOS CI check (`ci.yml`), `packaging/macos/Info.plist`, and `.dmg` release packaging (`AMR-{ver}-arm64.dmg` & `AMR-{ver}-x86_64.dmg`) in `release.yml`.
- **macOS Runtime Integration:** Added `~/Library/LaunchAgents/com.qyzom.amr.plist` autostart support (`autostart.rs`), `getrusage` RSS memory reporting (`sys_metrics.rs` + `libc` under `cfg(unix)`), Dock-safe tray hide (`ui_helpers.rs`), and macOS tray menu click handling (`tray/mod.rs`).

### Localization
- **6 New UI Languages (14 Total):** Added Japanese (`ja`), Korean (`ko`), Italian (`it`), Polish (`pl`), Turkish (`tr`), and Vietnamese (`vi`) across `src/i18n.rs`, `i18n/*.json`, and a 2-row language selector in Settings.

### Bug Fixes & Polish
- **Proxy Failover & Gemini SSE Aggregation:** Fixed non-streaming `gemini_content` to merge all SSE candidate `parts` via `merge_sse_or_json_response`, added `5xx` and network-error failover across OpenAI/Claude/Gemini handlers, handled `401/403` retry network errors, and distinguished `RoutingError::ModelNotAvailable` (`404`) from quota exhaustion (`429`).
- **Window Lifecycle & Settings:** Honored `minimize_to_tray` in `on_close_requested` and removed the premature `process::exit(0)` race so `stop_sender` and `clear_logs_on_exit` run cleanly; switched Proxy `LineEdit`s to `accepted =>` only, made `master_api_key` read-only, updated Spoofing IDE version buttons/migration to `2.38.0`, completed `on_reset_spoofing_defaults`, and preserved active update banners across language switches.
- **Stats, UI & Web Admin:** Included MCP/catalog/cache-hit metrics in the UI stats refresh key, fixed `on_reset_stats` initial rates (`0%`) and latency/MCP resets, fixed disabled-account label in diagnostics, added elision/scrolling to Logs & Diagnostic modal, resized the Spoofing unlock modal, and added error handling + rule validation to `/admin`.
- **Clean Release Notes:** Disabled auto-generated `What's Changed` in `release.yml` while keeping the `Full Changelog` comparison link.

## [1.3.1] - 2026-12-10

### Antigravity 2.38.0 Protocol Alignment
- **Hub 2.38.0 Signatures & Host OS Mirroring:** Updated `OFFICIAL_HUB_VERSION` to `2.38.0` (`CL 1035709027`), aligned `AUTO` platform/arch reporting with the actual host OS/arch (`host_os_type()`, `host_arch()`), switched `server/headers.rs` to `Accept-Encoding: gzip` without a synthetic `Accept` header, and aligned `loadCodeAssist` metadata to `ideType: "ANTIGRAVITY"`.
- **Official Model Metadata Catalog (`model_meta.rs`):** Added `OfficialModelMeta` (`model_enum`, `thinkingLevel`, `maxOutputTokens`), live catalog updates from `fetchAvailableModels`, `last_step_index` label emission in `envelope.rs`, and updated STT/audio fallback to `gemini-2.5-flash`.

### API & Routing Parity
- **OpenAI Responses API (`POST /v1/responses`):** Added Codex CLI support with both JSON and SSE streaming (`SseByteBuffer` UTF-8/CRLF-safe framing, full `tool_calls` lifecycle events, `response.completed` `output` array, and `response.failed` error propagation).
- **Image Generation (`POST /v1/images/generations`):** Added OpenAI-compatible image generation mapping `size`, `aspect_ratio`, `quality`, and reference `image` parts into Gemini `imageConfig`, with `b64_json`/`url` support, safety-block diagnostics, and model allowlist/routing enforcement.
- **Regex / Series Model Routing:** Added `apply_model_routing_rules` with bounded regex caching, exact literal matching, and reasoning-effort suffix preservation.
- **Optional Headless Web Admin UI (`/admin`):** Added a lightweight dark-mode web dashboard (enabled via `--web-admin` or `web_admin_enabled`) with strict `master_api_key` protection, CSP/XSS-safe DOM rendering, and non-blocking config updates.

### Quota, Tiers & Security
- **Configurable `requestType` Mode:** Added `request_type_mode` (`agent` | `standard` | `none`) across config, Antigravity/Gemini payload builders, Spoofing UI, and Web Admin UI for 1× quota billing control.
- **Google AI Plus (`g1-plus-tier` / `PLUS`) Support:** Recognized `g1-plus-tier` as `PLUS` across `loadCodeAssist`, `AppConfig::load()`, and the Accounts UI badge without overwriting it to `PRO`.
- **OAuth & Persistence Hardening:** Added late OAuth callback state recognition, dynamic proxy port lookup for browser OAuth, unified `SAVE_LOCK` serialization, and `AppConfig::save_async` (`spawn_blocking`) so async handlers never block on disk I/O under `RwLock`.

### Modular Refactoring & Docs
- **Modular Codebase & UI Split:** Split `src/config.rs`, `src/connectors.rs`, `src/proxy/stream.rs`, `src/main.rs`, and `ui/app.slint` into focused modules (`src/config/*`, `src/connectors/*`, `src/proxy/stream/*`, `src/app/*`, `ui/pages/*`, `ui/dialogs/modals.slint`), synchronized all 8 `i18n/*.json` bundles, and updated `README.md` and `AGENTS.md`.

---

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
