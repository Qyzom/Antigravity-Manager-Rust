# AGENTS.md — AMR Engineering, Design & Release Rules

> **Scope:** Authoritative engineering specification for **AMR (Antigravity Manager Rust)**.  
> Keep this file concise, factual, and strictly aligned with the actual codebase (`Cargo.toml`, `src/`, `ui/`, `tests/`).

---

## 1. Project Philosophy

- **Modular Gateway & Tooling:** AMR is a standalone AI API proxy & quota balancer (OpenAI, Claude, Gemini Native, STT, MCP) with dedicated headless server (`amr-server`) and planned standalone CLI tools.
- **Zero Bloat & Zero Telemetry:** No WebViews, Chromium, Electron, Node.js, or analytics. Keep `LICENSE` (`MIT`) intact.
- **Strict Independence & Single-Purpose Emulator:** AMR is standalone and must never inspect, access, modify, or control the original Antigravity application’s files, credentials, databases, keyring entries, or processes (no IDE account switching by design). AMR focuses on doing one thing well: accurately emulating Antigravity upstream behavior rather than acting as a multi-provider combine (no external Codex/Claude/OpenAI upstream providers). Explicitly enabled connectors may manage configuration for supported client tools.

---

## 2. Project Structure

```text
.
├── Cargo.toml                  # Crate manifest (`amr`, edition 2021, slint 1.9, axum 0.8, wreq 6, serde_json/preserve_order)
├── build.rs                    # Slint UI compiler & Windows resource embedding
├── i18n/                       # Localization bundles (en, ru, zh, uk, de, fr, es, pt, ja, ko, it, pl, tr, vi)
├── packaging/linux/            # AppImage, DEB, RPM build scripts & .desktop / metainfo.xml
├── packaging/macos/            # macOS Info.plist for AMR.app / DMG bundle
├── ui/
│   ├── app.slint               # MainWindow shell, sidebar & tab router
│   ├── types.slint             # Exported Slint structs (I18nData, AccountData, ModelItemData, etc.)
│   ├── pages/                  # Modular tab views (dashboard, accounts, models, proxy, spoofing, logs, stats, settings, connectors)
│   ├── dialogs/                # Modal dialogs (modals.slint)
│   ├── components/common.slint # Reusable widgets (NavItem, ActionButton, ToggleSwitch, StatCard, Badge)
│   ├── fonts/                  # Bundled display font (Unbounded.ttf)
│   └── images/                 # Embedded UI logo assets
├── src/
│   ├── main.rs                 # Desktop entry point & window lifecycle
│   ├── lib.rs                  # Public library exports for integration tests
│   ├── cli.rs                  # Clap CLI parser (--port, --config, --start-minimized, --take-screenshots, --web-admin)
│   ├── config/                 # AppConfig (mod.rs, types.rs, persistence.rs, models.rs, quota.rs)
│   ├── connectors/             # Split API & MCP client connectors (mod.rs, jsonc.rs, writers.rs)
│   ├── i18n.rs                 # TranslationBundle loader (14 languages: EN..VI)
│   ├── instance.rs             # Single-instance IPC lock & window restore signaling
│   ├── autostart.rs            # XDG Desktop (Linux), Registry (Windows), LaunchAgent (macOS) autostart
│   ├── sys_metrics.rs          # Process RSS memory reader
│   ├── tray/mod.rs             # System tray icon & localized context menu
│   ├── app/
│   │   ├── mod.rs              # Desktop app helper exports
│   │   ├── i18n_bridge.rs      # Slint I18nData population
│   │   ├── desktop.rs          # Linux desktop integration & screenshot generator
│   │   ├── ui_helpers.rs       # Window lifecycle, model display & account sync helpers
│   │   ├── server_runner.rs    # Background proxy server & dual-cadence refresh loops
│   │   ├── timers.rs           # Slint periodic UI/stats/log sync timer
│   │   └── callbacks_*.rs      # Modular Slint callbacks (accounts, proxy, settings)
│   └── proxy/
│       ├── mod.rs              # Proxy module exports
│       ├── server/
│       │   ├── mod.rs          # Axum router, GFE-tuned wreq pool builder, Gemini handler, WAF retry
│       │   ├── account_sync.rs # Account quota and model synchronization
│       │   ├── headers.rs      # Upstream header builders & x-goog-user-project governance
│       │   ├── diagnostics.rs  # Localized API error normalization (400..504) & diagnostics
│       │   ├── openai_handler.rs # OpenAI /v1/chat/completions handler
│       │   ├── claude_handler.rs # Anthropic /v1/messages handler
│       │   ├── images_handler.rs # OpenAI /v1/images/generations handler
│       │   ├── responses_handler.rs # OpenAI /v1/responses (Codex CLI) handler
│       │   └── admin_ui.rs     # Optional headless Web Admin UI (/admin, /admin/api/*)
│       ├── antigravity/
│       │   ├── mod.rs          # Model discovery, quota parsing, requestType mode & payload builders
│       │   ├── headers.rs      # Official Hub UA (2.38.0 / host OS-arch) & endpoint constants
│       │   ├── model_meta.rs   # Official 2.38.0 model_enum, thinkingLevel & maxOutputTokens catalog
│       │   ├── envelope.rs     # align_official_envelope, UUIDv4 requestId, device binding, WAF fold
│       │   ├── sanitizer.rs    # Markdown-safe prompt sanitizer & 429 quota/capacity detector
│       │   ├── oauth.rs        # OAuth2 CSRF state, token exchange, g1-plus-tier & loadCodeAssist
│       │   ├── response.rs     # Antigravity -> OpenAI / Claude response mappers
│       │   └── thought_cache.rs # Persistent atomic thoughtSignature cache (thought_cache.json)
│       ├── fingerprint.rs      # Client fingerprint profiles
│       ├── balancer.rs         # Quota-aware load balancing, single-probe guard, KV cache affinity
│       ├── router.rs           # Model name resolution, regex/series routing & reasoning effort parsing
│       ├── stream/             # Modular SSE streaming (mod.rs, sse_buffer.rs, openai.rs, claude.rs)
│       ├── stats.rs            # Lock-free atomic metrics, time-range stats, thinking tokens, atomic stats.json
│       ├── audio.rs            # STT (/v1/audio/transcriptions via gemini-3.5-transcribe)
│       ├── mcp.rs              # Embedded MCP server (/mcp, /v1/mcp) with SSRF-hardened web fetch & search
│       └── mappers/            # Protocol schema mappers (openai.rs, claude.rs, gemini.rs)
└── tests/
    ├── router_tests.rs             # Routing, mappers, streaming & balancer integration tests
    └── protocol_and_config_tests.rs # Official envelope, sanitizer, errors, config migration & stats tests
```

---

## 3. Engineering & Protocol Rules

1. **Official Upstream Alignment (`src/proxy/antigravity/`):**
   - `serde_json` **must** keep `features = ["preserve_order"]`.
   - Every outgoing Cloud Code Pa payload must pass through `align_official_envelope` (which invokes `sanitize_antigravity_payload` first):
     - Top-level key order: `project -> requestId -> request -> model -> userAgent -> requestType` (`requestType` respects `configured_request_type_mode()`: `agent` | `standard` | `none` for non-search/non-image requests).
     - Inner `request` key order: `contents -> systemInstruction -> tools -> toolConfig -> labels -> generationConfig`.
     - `requestId` format: `{prefix}/{conv_uuid_v4}/{timestamp_ms}/{trajectory_uuid_v4}/{turn}` (full hyphenated UUIDv4s; never synthetic `stt-` / `stt-diag-` prefixes).
     - `request.labels`: `model_enum`, `trajectory_id`, `request_id` (`<traj>-<turn_0_based>`), plus `used_claude`, `used_claude_conservative`, `used_non_gemini_model` for Claude.
     - Claude default `maxOutputTokens`: `64000` when unspecified.
   - Official Hub `User-Agent`: `antigravity/hub/{ver} (aidev_client; os_type={os}; arch={arch}; cl={cl})`. Default `AUTO` mirrors the actual host OS/arch (`host_os_type()`, `host_arch()`) paired with `2.38.0` / CL `1035709027`.
   - Never target bare `https://cloudcode-pa.googleapis.com` for Antigravity inference; use `daily-cloudcode-pa.googleapis.com` and `daily-cloudcode-pa.sandbox.googleapis.com`.
   - Attach `x-goog-user-project` **only** for non-consumer GCP projects (`!= "aicode-consumers"`).
2. **WAF & Error Handling (`sanitizer.rs`, `diagnostics.rs`, `server/mod.rs`):**
   - `sanitize_prompt_text` must preserve markdown fenced code blocks (```` ``` ```` / `~~~`).
   - Do not repeat WAF-429 fold retries when `retry-after` header is present.
   - All user-facing API errors (`400`, `401`, `403`, `404`, `408`, `413`, `429`, `502`, `503`, `504`) must pass through `format_amr_error_message` for clear `EN` / `RU` / `ZH` explanations.
3. **Google GFE Transport (`build_gfe_wreq_client`):**
   - Unify all `wreq` clients on `connect_timeout(10s)`, `pool_idle_timeout(15s)`, `pool_max_idle_per_host(10)`, `tcp_keepalive(30s)`, and `timeout(3600s)`.
4. **Atomic Persistence & Lock-Free Concurrency:**
   - All disk persistence (`config.json`, `stats.json`, `thought_cache.json`) must use `tempfile::NamedTempFile::new_in(parent)` + `persist(&path)`, with `0o600` permissions on `config.json` (Unix) and unified `SAVE_LOCK` serialization (`AppConfig::save_async` in async handlers).
   - Never hold `parking_lot` / `std::sync` locks across `.await` points; offload disk I/O to `spawn_blocking`.
   - Non-loopback bindings (`host` != `127.0.0.1` / `::1` / `localhost`) and `/admin/api/*` routes must require a non-empty `master_api_key`.
   - All account-scoped requests (inference, quota sync, health check, token refresh, OAuth) must share the same `resolve_tls_profile_idx` + `configured_hub_user_agent`, and inference paths must acquire `LoadBalancer::acquire_account_slot` and call `mark_account_auth_error` on 401/403/ToS blocks.
5. **Model Catalog, Tiers & Config Migration (`src/config/models.rs`, `src/config/persistence.rs`):**
   - Sort model variants via `AppConfig::compare_model_ids_by_effort` (`none/off < minimal < low < medium < high < xhigh < max < thinking/tiered`).
   - Preserve `g1-plus-tier` (`PLUS`) separately from `PRO` / `PRO PROMO` in `oauth.rs` and `AppConfig::load()`.
   - Increment/adapt `AppConfig::migrate_if_needed()` whenever `config.json` fields change.

---

## 4. UI & Design System Rules (`ui/` & `i18n/*.json`)

1. **Palette & Surfaces:** Canvas `#09090b`, Card `#18181b` (`border-width: 1px; border-color: #27272a; border-radius: 8px`), Accents `#4ade80` / `#fbbf24` / `#f87171` / `#ef4444`.
2. **Ergonomics:** Minimum `1140x740` canvas with `ScrollView { content-width: self.visible-width; }`. Every Settings toggle row uses title + description + `ToggleSwitch` with consistent spacing and no orphan dividers. No checkmark/cross emojis in action states.
3. **Localization:** Every new UI string must be added simultaneously to `src/i18n.rs`, `ui/types.slint`, `src/app/i18n_bridge.rs`, and `i18n/{en,ru,zh,uk,de,fr,es,pt}.json`.
4. **Platform-Scoped 1:1 UI Parity (`web_ui.html` / `admin_ui.rs` vs Desktop Slint):**
   - **Desktop (`amr`, default features `gui,connectors`):** Compiles without `web-admin`; includes Connectors, Portable Mode (`amr.json`), OS Autostart, Minimize to Tray, Auto-Start Proxy, and OS Desktop Notifications. Must not expose server/Web-Admin-only toggles.
   - **Web Admin (`amr-server --features web-admin`):** Must mirror Desktop UI 1:1 for all shared server/proxy/model/account/log/stats/spoofing/settings features, plus server-only controls (`Base URL`, `AMR_ADMIN_PASSWORD`, `Log Web Admin / API Requests`), and exclude Desktop-only features (`Connectors`, `Portable Mode`, `Minimize to Tray`, `OS Autostart`, `Auto-Start Proxy`). Both UIs must share identical typography (`Unbounded` + `monospace` for code), badges, and card spacing.
   - **Pure Headless Server (`amr-server --no-default-features`):** Excludes `gui`, `connectors`, and `web-admin` — configured purely via `config.json` / environment variables and monitored via logs and `/health`.

---

## 5. Release & Verification Rules

- **NEVER bump the project version, create/move/force-push release tags, or publish/republish releases on your own.** Do it **only** after an explicit user command (e.g. "release X.Y.Z" / "bump version to X.Y.Z"). Do not touch existing tags/releases (especially `v*` tags that already have a published GitHub Release) unless explicitly told.
- **Always commit and push work to `main`** (Conventional Commits) as it is done, without waiting for a release command — pushing commits to `main` is routine; changing the version/releasing is not.
- Never re-release or re-tag an already-published version; new changes go into the next version only when the user asks for a release.
- Keep versions synchronized across `Cargo.toml`, `README.md`, `packaging/linux/amr.metainfo.xml`, and `packaging/linux/*.sh`.
- Use Conventional Commits (`feat(scope): ...`, `fix(scope): ...`, `refactor(scope): ...`, `test(scope): ...`, `docs(scope): ...`).
- Before pushing: `cargo test` must pass 100% and `cargo clippy --lib` must have zero new warnings.
- `Cargo.lock` is tracked for reproducible builds; use `cargo test --locked` / `cargo clippy --locked` locally.
- CI (`.github/workflows/ci.yml`) runs `cargo test --locked` and `cargo clippy --locked --lib -- -D warnings` on every push to `main` and on pull requests. Release artifacts are built by `.github/workflows/release.yml` on `v*` tags.

---

## 6. Quick Debugging & Symptom Map

Use this table to jump straight to the right file for any issue:

| Symptom / Task | Where to Look | Key Invariant |
| :--- | :--- | :--- |
| **Upstream 403 / 404 / UA mismatch** | `src/proxy/antigravity/headers.rs`, `src/proxy/server/headers.rs` | Keep `OFFICIAL_HUB_VERSION` + `OFFICIAL_HUB_CL` paired with `os_type=windows; arch=amd64`; attach `x-goog-user-project` only for non-`aicode-consumers`. |
| **Upstream 429 WAF / false rate-limit** | `src/proxy/antigravity/sanitizer.rs`, `src/proxy/antigravity/envelope.rs`, `src/proxy/server/mod.rs` (`post_upstream_with_waf_retry`) | Preserve markdown code fences; skip WAF fold retry if `retry-after` header is present. |
| **400 `functionDeclarations` / `thoughtSignature` error** | `src/proxy/antigravity/envelope.rs`, `src/proxy/antigravity/thought_cache.rs` | Split multi-decl `tools` into singletons; strip `thoughtSignature` for Claude; inject `skip_thought_signature_validator` for Gemini `model` turns. |
| **Unclear / untranslated API error message** | `src/proxy/server/diagnostics.rs` (`format_amr_error_message`) | All handler error responses (`openai_handler.rs`, `claude_handler.rs`, `images_handler.rs`, `server/mod.rs`) must route through `format_amr_error_message`. |
| **Model missing after sync / wrong effort order** | `src/config/models.rs` (`rebuild_models_from_accounts`, `compare_model_ids_by_effort`) | `show_experimental_models` must keep non-image models regardless of `recommended`; sort efforts `none < minimal < low < medium < high < xhigh < max`. |
| **Stats reset / wrong % / time-range filter** | `src/proxy/stats.rs`, `src/app/timers.rs` | Persist `stats.json` atomically on every request; `get_stats_for_range(0..=3)` drives `Today / 7D / 30D / All Time`. |
| **Old `config.json` breaks on update** | `src/config/persistence.rs` (`migrate_if_needed`) | Bump/adapt `config_version` migration rules when changing `AppConfig` fields. |
| **UI layout, Dashboard cards, Settings toggles** | `ui/app.slint`, `ui/pages/*`, `ui/dialogs/modals.slint`, `ui/types.slint`, `ui/components/common.slint`, `src/app/i18n_bridge.rs`, `i18n/*.json` | Keep all 14 i18n JSONs, `TranslationBundle`, `I18nData`, and `apply_translations` in sync. |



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

Every documented endpoint, connector, CLI flag, and file path must match the actual codebase.

### Version Sync Checklist
When bumping version `X.Y.Z`, update all of the following atomically:
- `Cargo.toml` (`version = "X.Y.Z"`) and `Cargo.lock`
- `README.md` (Version badge)

### Release Format & Workflow
- **Tag:** `vX.Y.Z`
- **Release Title:** `AMR vX.Y.Z`
- **Release Notes Source:** `.github/workflows/release.yml` builds the download links and `Full Changelog` comparison link from git tags (`generate_release_notes: false`).
- **Verification before release:** `cargo clippy --locked --lib -- -D warnings && cargo test --locked`.
