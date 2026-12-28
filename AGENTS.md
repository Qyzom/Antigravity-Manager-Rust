# AGENTS.md — AMR Engineering, Design & Release Rules

> **Scope:** Authoritative engineering specification for **AMR (Antigravity Manager Rust)**.  
> Keep this file concise, factual, and strictly aligned with the actual codebase (`Cargo.toml`, `src/`, `ui/`, `tests/`).

---

## 1. Project Philosophy

- **Modular Gateway & Tooling:** AMR is a standalone AI API proxy & quota balancer (OpenAI, Claude, Gemini Native, Images, STT, MCP) with a native Slint desktop app (`amr`) and a dedicated headless server (`amr-server`).
- **Zero Bloat & Zero Telemetry:** No WebViews, Chromium, Electron, Node.js, or analytics. Keep `LICENSE` (`MIT`) intact.
- **Strict Independence & Single-Purpose Emulator:** AMR is standalone and must never inspect, access, modify, or control the original Antigravity application’s files, credentials, databases, keyring entries, or processes (no IDE account switching by design). AMR focuses on doing one thing well: accurately emulating Antigravity upstream behavior rather than acting as a multi-provider combine (no external Codex/Claude/OpenAI upstream providers). Explicitly enabled connectors may manage configuration for supported client tools.

---

## 2. Cargo Features & Binaries

- `default = ["gui", "connectors"]`
- `gui` — Slint desktop app, system tray, clipboard, OS integration (`amr` binary requires `gui`).
- `connectors` — Desktop-only client config writers (OpenCode, Claude Code, Codex CLI, Gemini CLI, DeepSeek Harness, Cursor, Cline / Roo Code, OpenClaw, Windsurf, Factory Droid, Hermes — 15 connector IDs).
- `web-admin` — Modular Web Admin UI (`/`, `/admin`, `/admin/api/*`) and Management REST API (`/api/v1/*`) for `amr-server`.
- `amr` (default features): desktop app + connectors; does **not** expose Web Admin routes unless explicitly built with `web-admin`.
- `amr-server --no-default-features --features web-admin`: headless + Web Admin/Management API (Docker image default).
- `amr-server --no-default-features`: pure headless API proxy (no GUI, connectors, Web Admin, or `/api/v1/*` management routes).

---

## 3. Project Structure

```text
.
├── Cargo.toml                  # Crate manifest (`amr`, edition 2021, slint 1.9, axum 0.8, wreq 6, serde_json/preserve_order)
├── build.rs                    # Slint UI compiler (gui feature) & Windows resource embedding
├── Dockerfile                  # Multi-stage headless build (`--no-default-features --features web-admin`)
├── docker-compose.yml          # Docker deployment (Web Admin enabled by default, non-loopback bind)
├── i18n/                       # 14 localization bundles (en, ru, zh, uk, de, fr, es, pt, ja, ko, it, pl, tr, vi)
├── packaging/linux/            # AppImage, DEB, RPM build scripts, .desktop & metainfo.xml template
├── packaging/macos/            # macOS Info.plist template for AMR.app / DMG bundle
├── packaging/aur/              # Arch AUR PKGBUILD & .SRCINFO
├── ui/
│   ├── app.slint               # MainWindow shell, sidebar & tab router
│   ├── types.slint             # Exported Slint structs (I18nData, AccountData, ModelItemData, etc.)
│   ├── pages/                  # Modular tab views (dashboard, accounts, models, proxy, spoofing, logs, stats, settings, connectors)
│   ├── dialogs/modals.slint    # Modal dialogs
│   ├── components/common.slint # Reusable widgets (NavItem, ActionButton, ToggleSwitch, StatCard, Badge)
│   ├── fonts/                  # Bundled display font (Unbounded.ttf)
│   └── images/                 # Embedded UI logo assets
├── src/
│   ├── main.rs                 # Desktop entry point & window lifecycle
│   ├── server_main.rs          # Headless server entry point (`amr-server`), env/CLI overrides, background quota loop
│   ├── lib.rs                  # Public library exports for integration tests
│   ├── cli.rs                  # Desktop Clap CLI (`--port`, `--config`, `--start-minimized`, `--take-screenshots`, `--web-admin`)
│   ├── config/                 # AppConfig (mod.rs, types.rs, persistence.rs, models.rs, quota.rs)
│   ├── connectors/             # Desktop API & MCP client connectors (mod.rs, jsonc.rs, writers.rs)
│   ├── i18n.rs                 # TranslationBundle loader (14 languages)
│   ├── instance.rs             # Single-instance IPC lock & window restore signaling
│   ├── autostart.rs            # XDG Desktop (Linux), Registry (Windows), LaunchAgent (macOS) autostart
│   ├── sys_metrics.rs          # Process RSS memory reader
│   ├── tray/mod.rs             # System tray icon & localized context menu
│   ├── app/
│   │   ├── mod.rs              # Desktop app helper exports
│   │   ├── i18n_bridge.rs      # Slint I18nData population
│   │   ├── desktop.rs          # Linux desktop integration & screenshot generator
│   │   ├── ui_helpers.rs       # Model display, modality detection, connector UI & account sync helpers
│   │   ├── server_runner.rs    # Background proxy listener, dual-cadence refresh loops
│   │   ├── timers.rs           # Slint periodic UI/stats/log sync timer
│   │   └── callbacks_*.rs      # Modular Slint callbacks (accounts, proxy, settings)
│   └── proxy/
│       ├── mod.rs              # Proxy module exports
│       ├── server/
│       │   ├── mod.rs          # Axum router, auth middleware, GFE-tuned wreq pool, Gemini handler, WAF retry
│       │   ├── account_sync.rs # Account quota and model synchronization
│       │   ├── upstream.rs     # Shared generation dispatch, OAuth retry, endpoint selection and utility requests
│       │   ├── headers.rs      # Upstream header builders & x-goog-user-project governance
│       │   ├── diagnostics.rs  # Localized API error normalization (400..504), health checks & diagnostics
│       │   ├── openai_handler.rs # OpenAI /v1/chat/completions handler
│       │   ├── claude_handler.rs # Anthropic /v1/messages handler
│       │   ├── images_handler.rs # OpenAI /v1/images/generations handler
│       │   ├── responses_handler.rs # OpenAI /v1/responses (Codex CLI) handler
│       │   ├── admin_ui.rs     # Feature-gated headless Web Admin UI & Management REST API
│       │   └── web_ui/         # Embedded modular Web Admin assets (shell.html, styles.css, app.js, pages/*.html)
│       ├── antigravity/
│       │   ├── mod.rs          # Model discovery, quota parsing, requestType mode & payload builders
│       │   ├── headers.rs      # Hub UA (2.43.1 / host OS-arch) & endpoint constants
│       │   ├── model_meta.rs   # Official 2.38.0 model_enum, thinkingLevel & maxOutputTokens catalog
│       │   ├── envelope.rs     # align_official_envelope, UUIDv4 requestId, device binding, WAF fold
│       │   ├── sanitizer.rs    # Markdown-safe prompt sanitizer & 429 quota/capacity detector
│       │   ├── oauth.rs        # OAuth2 CSRF state, token exchange, g1-plus-tier & loadCodeAssist
│       │   ├── response.rs     # Antigravity -> OpenAI / Claude response mappers
│       │   └── thought_cache.rs # Persistent atomic thoughtSignature cache (thought_cache.json)
│       ├── fingerprint.rs      # Client fingerprint profiles
│       ├── balancer.rs         # Quota-aware load balancing, single-probe guard, KV cache affinity, lockouts
│       ├── router.rs           # Model name resolution, regex/series routing & reasoning effort parsing
│       ├── stream/             # SSE framing, OpenAI/Claude adapters, Gemini Native streaming and response aggregation
│       ├── stats.rs            # Lock-free atomic metrics, time-range stats, thinking tokens, atomic stats.json
│       ├── audio.rs            # STT (/v1/audio/transcriptions via gemini-3.5-transcribe)
│       ├── mcp.rs              # Embedded MCP server (/mcp, /v1/mcp) with SSRF-hardened web fetch & search
│       └── mappers/            # Protocol schema mappers (openai.rs, claude.rs, gemini.rs)
└── tests/
    ├── router_tests.rs             # Routing, mappers, streaming & balancer integration tests
    └── protocol_and_config_tests.rs # Official envelope, sanitizer, errors, config migration, catalog & stats tests
```

---

## 4. Engineering & Protocol Rules

1. **Official Upstream Alignment (`src/proxy/antigravity/`):**
   - `serde_json` **must** keep `features = ["preserve_order"]`.
   - Every outgoing Cloud Code Pa payload must pass through `align_official_envelope` (which invokes `sanitize_antigravity_payload` first):
     - Top-level key order: `project -> requestId -> request -> model -> userAgent -> requestType` (`requestType` respects `configured_request_type_mode()`: `agent` | `standard` | `none` for non-search/non-image requests).
     - Inner `request` key order: `contents -> systemInstruction -> tools -> toolConfig -> labels -> generationConfig`.
     - `requestId` format: `{prefix}/{conv_uuid_v4}/{timestamp_ms}/{trajectory_uuid_v4}/{turn}` (full hyphenated UUIDv4s; never synthetic `stt-` / `stt-diag-` prefixes).
     - `request.labels`: `model_enum`, `trajectory_id`, `request_id` (`<traj>-<turn_0_based>`), plus `used_claude`, `used_claude_conservative`, `used_non_gemini_model` for Claude.
     - Claude default `maxOutputTokens`: `64000` when unspecified.
   - Hub `User-Agent`: `antigravity/hub/{ver} (aidev_client; os_type={os}; arch={arch}; cl={cl}; datacollection_opt_in={bool})`. Default `AUTO` mirrors the actual host OS/arch (`host_os_type()`, `host_arch()`) paired with `2.43.1` / build CL `1051944599`.
   - `dispatch_chat` applies the optional `spoof_prompt_prefix` after session binding. Keep utility, search, transcription and image generation paths independent of this chat setting.
   - Never target bare `https://cloudcode-pa.googleapis.com` for Antigravity inference; use `daily-cloudcode-pa.googleapis.com` and `daily-cloudcode-pa.sandbox.googleapis.com`.
   - Attach `x-goog-user-project` **only** for non-consumer GCP projects (`!= "aicode-consumers"`).
2. **WAF & Error Handling (`sanitizer.rs`, `diagnostics.rs`, `server/mod.rs`):**
   - `sanitize_prompt_text` must preserve markdown fenced code blocks (```` ``` ```` / `~~~`).
   - Do not repeat WAF-429 fold retries when `retry-after` header is present.
   - All user-facing API errors (`400`, `401`, `403`, `404`, `408`, `413`, `429`, `502`, `503`, `504`) must pass through `format_amr_error_message` for clear `EN` / `RU` / `ZH` explanations.
3. **Google GFE Transport (`build_gfe_wreq_client`):**
   - Unify all `wreq` clients on `connect_timeout(10s)`, `pool_idle_timeout(15s)`, `pool_max_idle_per_host(10)`, `tcp_keepalive(30s)`, and `timeout(3600s)`.
4. **Atomic Persistence & Security:**
   - All disk persistence (`config.json`, `stats.json`, `thought_cache.json`) must use `tempfile::NamedTempFile::new_in(parent)` + `persist(&path)`, with `0o600` permissions on `config.json` (Unix) and unified `SAVE_LOCK` serialization (`AppConfig::save_async` in async handlers).
   - Never hold `parking_lot` / `std::sync` locks across `.await` points; offload disk I/O to `spawn_blocking`.
   - Non-loopback bindings (`host` != `127.0.0.1` / `::1` / `localhost`) and all `/admin/api/*` and `/api/v1/*` routes require a non-empty `master_api_key`; once configured, management routes also accept an authenticated Web Admin session. Browser-session mutations require matching `Origin` when present.
   - All account-scoped requests (inference, quota sync, health check, token refresh, OAuth) must share the same `resolve_tls_profile_idx` + `configured_hub_user_agent`, and inference paths must acquire `LoadBalancer::acquire_account_slot` and call `mark_account_auth_error` on 401/403/ToS blocks.
5. **Quota Reserve & Background Sync:**
   - Quota lockouts/cooldowns must never stop background quota sync — sync is what detects recovery and re-enables `auto_disabled_by_quota_reserve` accounts. Manually disabled accounts are never auto-enabled.
   - Manual quota refresh is quota-only (no blocking health-check round-trip); health checks run independently.
   - `amr-server` runs a startup sync plus a periodic refresh loop for active and reserve-disabled accounts; the desktop app uses dual-cadence (active/pool) jittered loops in `server_runner.rs`.
6. **Model Catalog, Tiers & Visibility (`src/config/models.rs`, `src/config/types.rs`):**
   - Sort model variants via `AppConfig::compare_model_ids_by_effort` (`none/off < minimal < low < medium < high < xhigh < max < thinking/tiered/sonar`).
   - Media/STT/image/utility models are always treated as experimental: hidden from `/v1/models`, `/v1beta/models`, and Desktop/Web model lists unless `show_experimental_models` is enabled, and **never** pushed to chat connectors regardless of flags.
   - A single visibility predicate (`AppConfig::is_model_visible_in_catalog`) drives catalog broadcasting, Desktop/Web lists, Gemini `/v1beta/models`, and connector model selection; keep new surfaces on the same predicate.
   - When curated account metadata exists (`is_recommended_agent`), non-recommended models are also hidden while `show_experimental_models` is off.
   - Preserve `g1-plus-tier` (`PLUS`) separately from `PRO` / `PRO PROMO` in `oauth.rs` and `AppConfig::load()`.
   - Increment/adapt `AppConfig::migrate_if_needed()` whenever `config.json` fields change.

---

## 5. UI & Design System Rules (`ui/`, `src/proxy/server/web_ui/`, `i18n/*.json`)

1. **Palette & Surfaces:** Canvas `#09090b`, Card `#18181b` (`border-width: 1px; border-color: #27272a; border-radius: 8px`), Accents `#4ade80` / `#fbbf24` / `#f87171` / `#ef4444`.
2. **Ergonomics:** Minimum `1140x740` canvas with `ScrollView { content-width: self.visible-width; }`. Every Settings toggle row uses title + description + `ToggleSwitch` with consistent spacing and no orphan dividers. No checkmark/cross emojis in action states.
3. **Localization:** Every new UI string must be added simultaneously to `src/i18n.rs`, `ui/types.slint`, `src/app/i18n_bridge.rs`, and **all 14** `i18n/{en,ru,zh,uk,de,fr,es,pt,ja,ko,it,pl,tr,vi}.json` bundles. Web Admin UI strings are English-first (with dynamic server data), while Desktop strings are fully localized.
4. **Platform-Scoped 1:1 UI Parity (`src/proxy/server/web_ui/` + `admin_ui.rs` vs Desktop Slint):**
   - **Desktop (`amr`, default features `gui,connectors`):** Compiles without `web-admin`; includes Connectors, Portable Mode (`amr.json`), OS Autostart, Minimize to Tray, Auto-Start Proxy, and OS Desktop Notifications. Must not expose server/Web-Admin-only toggles.
   - **Web Admin (`amr-server --features web-admin`):** Must mirror Desktop UI 1:1 for all shared server/proxy/model/account/log/stats/spoofing/settings features, plus server-only controls (`Base URL`, `AMR_ADMIN_PASSWORD`, `Log Web Admin / API Requests`), and exclude Desktop-only features (`Connectors`, `Portable Mode`, `Minimize to Tray`, `OS Autostart`, `Auto-Start Proxy`). Both UIs must share identical typography (`Unbounded` + `monospace` for code), badges, and card spacing.
   - **Pure Headless Server (`amr-server --no-default-features`):** Excludes `gui`, `connectors`, and `web-admin` — configured purely via `config.json` / environment variables and monitored via logs and `/health`.
5. **Connector Consistency:** Desktop connector UI must render all 15 `CONNECTORS` entries with descriptions/paths matching `connector_config_path` and `writers.rs`. Any setting that changes the visible model list or catalog ordering (`group_reasoning_clones`, quota reserve toggle, model toggles, etc.) must sync enabled connectors.

---

## 6. Release & Verification Rules

- **NEVER bump the project version, create/move/force-push release tags, or publish/republish releases on your own.** Do it **only** after an explicit user command (e.g. "release X.Y.Z" / "bump version to X.Y.Z"). Do not touch existing tags/releases (especially `v*` tags that already have a published GitHub Release) unless explicitly told.
- **Always commit and push work to `main`** (Conventional Commits) as it is done, without waiting for a release command — pushing commits to `main` is routine; changing the version/releasing is not.
- Never re-release or re-tag an already-published version; new changes go into the next version only when the user asks for a release.
- Keep versions synchronized across all release surfaces (see checklist below). Release patches contain fixes only; features go into the next minor.
- Use Conventional Commits (`feat(scope): ...`, `fix(scope): ...`, `refactor(scope): ...`, `test(scope): ...`, `docs(scope): ...`).
- Before pushing: `cargo test --locked` must pass 100%, `cargo clippy --locked --lib -- -D warnings` must be clean, and `cargo check --locked --bin amr --bin amr-server` should succeed. Keep formatting consistent with surrounding code in touched files (avoid repo-wide `cargo fmt` churn on legacy files).
- `Cargo.lock` is tracked for reproducible builds; use `--locked` locally.
- CI (`.github/workflows/ci.yml`) runs `cargo test --locked` and `cargo clippy --locked --lib -- -D warnings` on every push to `main` and on pull requests. Release artifacts are built by `.github/workflows/release.yml` on `v*` tags (Linux x86_64/ARM64, Windows x86_64/ARM64, macOS x86_64/ARM64).
- The release workflow validates that the pushed tag matches `Cargo.toml` version, checks all required artifacts exist, and builds release notes from the version-specific note block in `.github/workflows/release.yml` plus download links and a `Full Changelog` comparison link (`generate_release_notes: false`).

---

## 7. Quick Debugging & Symptom Map

| Symptom / Task | Where to Look | Key Invariant |
| :--- | :--- | :--- |
| **Upstream 403 / 404 / UA mismatch** | `src/proxy/antigravity/headers.rs`, `src/proxy/server/headers.rs` | Keep `OFFICIAL_HUB_VERSION` + `OFFICIAL_HUB_CL` paired with host `os_type`/`arch` (AUTO); attach `x-goog-user-project` only for non-`aicode-consumers`. |
| **Upstream 429 WAF / false rate-limit** | `src/proxy/antigravity/sanitizer.rs`, `src/proxy/antigravity/envelope.rs`, `src/proxy/server/mod.rs` (`post_upstream_with_waf_retry`) | Preserve markdown code fences; skip WAF fold retry if `retry-after` header is present. |
| **400 `functionDeclarations` / `thoughtSignature` error** | `src/proxy/antigravity/envelope.rs`, `src/proxy/antigravity/thought_cache.rs` | Split multi-decl `tools` into singletons; strip `thoughtSignature` for Claude; inject `skip_thought_signature_validator` for Gemini `model` turns. |
| **Unclear / untranslated API error message** | `src/proxy/server/diagnostics.rs` (`format_amr_error_message`) | All handler error responses (`openai_handler.rs`, `claude_handler.rs`, `images_handler.rs`, `server/mod.rs`) must route through `format_amr_error_message`. |
| **Model missing after sync / wrong effort order** | `src/config/models.rs` (`rebuild_models_from_accounts`, `is_model_visible_in_catalog`, `compare_model_ids_by_effort`) | Media/STT/utility models are hidden unless `show_experimental_models` and never synced to connectors; curated non-recommended models are hidden under the same flag; sort efforts `none < minimal < low < medium < high < xhigh < max < thinking/tiered/sonar`. |
| **Media/STT model shown in Gemini list or connectors** | `src/config/models.rs`, `src/proxy/mappers/gemini.rs`, `src/connectors/mod.rs`, `src/app/ui_helpers.rs` | Use `is_model_visible_in_catalog` / `active_chat_models`; keep Desktop modality detection aligned with shared media predicates. |
| **Account stuck in quota reserve / no recovery** | `src/proxy/server/account_sync.rs`, `src/app/server_runner.rs`, `src/server_main.rs`, `src/config/quota.rs` | Background sync must include reserve-disabled accounts; sync recovery re-enables them; manual refresh is quota-only. |
| **Stats reset / wrong % / time-range filter** | `src/proxy/stats.rs`, `src/app/timers.rs` | Persist `stats.json` atomically on every request; `get_stats_for_range(0..=3)` drives `Today / 7D / 30D / All Time`. |
| **Old `config.json` breaks on update** | `src/config/persistence.rs` (`migrate_if_needed`) | Bump/adapt `config_version` migration rules when changing `AppConfig` fields. |
| **UI layout, Dashboard cards, Settings toggles** | `ui/app.slint`, `ui/pages/*`, `ui/dialogs/modals.slint`, `ui/types.slint`, `ui/components/common.slint`, `src/app/i18n_bridge.rs`, `i18n/*.json` | Keep all 14 i18n JSONs, `TranslationBundle`, `I18nData`, and `apply_translations` in sync. |
| **Web Admin UI mismatch / login / CSP / routes** | `src/proxy/server/web_ui/*`, `src/proxy/server/admin_ui.rs`, `src/proxy/server/mod.rs`, `src/proxy/server/headers.rs` | `web-admin` feature gate; `AMR_WEB_ADMIN` defaults enabled (unless `false`/`--no-web-admin`); shell/API CSP and session-origin checks must stay intact. |
| **Docker/Web UI mismatch** | `Dockerfile`, `docker-compose.yml`, `DOCKER_AND_API.md`, `README.md` | Docker builds `amr-server --no-default-features --features web-admin` and sets `AMR_WEB_ADMIN=true`. |

---

## Documentation & Release Standards

### `README.md` Structure
All updates to `README.md` must preserve the unified section order:
1. Title, badges (`Version`, `License`, `Rust`, `Slint`, `Tokio`, `Axum`, `BoringSSL`, `Platforms`), one-line summary, and screenshots
2. `## Overview`
3. `## System Requirements`
4. `## Features` (collapsible `<details>` sections)
5. `## Installation` (Prebuilt Releases, Building from Source, Docker)
6. `## Usage`
7. `## License`

*(Do not include `## Project Structure` in `README.md`; repository layout belongs exclusively in `AGENTS.md`.)*

Every documented endpoint, connector, CLI flag, environment variable, and file path must match the actual codebase.

### Version Sync Checklist
When bumping version `X.Y.Z` (only after explicit user request), update all of the following atomically:
- `Cargo.toml` (`version = "X.Y.Z"`) and `Cargo.lock` (via `cargo update -p amr --precise X.Y.Z` or `cargo check` after editing)
- `README.md` (Version badge)
- `src/proxy/server/web_ui/shell.html` (static `#verBadge` fallback)
- `packaging/aur/PKGBUILD` (`pkgver=X.Y.Z`) and `packaging/aur/.SRCINFO` (`pkgver`, source tarball URL)
- `.github/workflows/release.yml` (version-specific release notes block for `X.Y.Z`)
- `packaging/linux/amr.metainfo.xml` uses `@VERSION@`/`@DATE@` placeholders filled by `packaging/linux/build_*.sh` and AUR `package()`; verify they substitute correctly. `packaging/linux/build_deb.sh`, `build_rpm.sh`, `build_appimage.sh`, and `Cargo.toml` derive the version from `Cargo.toml` unless explicitly passed as an argument.

### Release Format & Workflow
- **Tag:** `vX.Y.Z` (annotated or lightweight; tag points to the release-notes/badge-sync commit)
- **Release Title:** `AMR vX.Y.Z`
- **Typical commits:** `release(vX.Y.Z): bump version to X.Y.Z` then `release(vX.Y.Z): detailed release notes and version badge sync`
- **Release Notes Source:** `.github/workflows/release.yml` builds the download links and `Full Changelog` comparison link from git tags (`generate_release_notes: false`).
- **Verification before release:** `cargo clippy --locked --lib -- -D warnings && cargo test --locked` and `cargo check --locked --bin amr --bin amr-server`.
