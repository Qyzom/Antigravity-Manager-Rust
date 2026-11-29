# AGENTS.md — AMR Engineering, Design & Release Rules

> **Scope:** Authoritative engineering specification for **AMR (Antigravity Manager Rust)**.  
> Keep this file concise, factual, and strictly aligned with the actual codebase (`Cargo.toml`, `src/`, `ui/`, `tests/`).

---

## 1. Project Structure

```text
.
├── Cargo.toml                  # Crate manifest (`amr`, edition 2021, slint 1.9, axum 0.8, wreq 6, serde_json/preserve_order)
├── build.rs                    # Slint UI compiler & Windows resource embedding
├── i18n/                       # Localization bundles (en.json, ru.json, zh.json)
├── packaging/linux/            # AppImage, DEB, RPM build scripts & .desktop / metainfo.xml
├── ui/
│   ├── app.slint               # Slint UI entry point, theme, layouts, pages & dialogs
│   ├── fonts/                  # Bundled display font (Unbounded.ttf)
│   └── images/                 # Embedded UI logo assets
├── src/
│   ├── main.rs                 # Desktop entry point, Slint bindings, timers & system tray sync
│   ├── lib.rs                  # Public library exports for integration tests
│   ├── cli.rs                  # Clap CLI parser (--headless, --port, --config, --start-minimized)
│   ├── config.rs               # AppConfig, atomic persistence, model catalog & effort sorting, quota/reset math
│   ├── connectors.rs           # Split API & MCP client connectors (BOM/JSONC safe)
│   ├── i18n.rs                 # TranslationBundle loader (EN / RU / ZH)
│   ├── instance.rs             # Single-instance IPC lock & window restore signaling
│   ├── autostart.rs            # XDG Desktop (Linux) & Registry (Windows) autostart
│   ├── sys_metrics.rs          # Process RSS memory reader
│   ├── tray/mod.rs             # System tray icon & localized context menu
│   └── proxy/
│       ├── mod.rs              # Proxy module exports
│       ├── server.rs           # Axum HTTP router, per-account wreq (BoringSSL) pools, endpoints & diagnostics
│       ├── antigravity.rs      # Upstream OAuth, Hub UA, official envelope alignment, WAF bypass, model discovery
│       ├── fingerprint.rs      # Client fingerprint profiles
│       ├── balancer.rs         # Quota-aware load balancing, single-probe guard, KV cache affinity
│       ├── router.rs           # Model name resolution & reasoning effort parsing
│       ├── stream.rs           # UTF-8 safe SseByteBuffer, heartbeat (: ping), thinking/tool_use translation
│       ├── stats.rs            # Lock-free atomic metrics, thinking token tracking, atomic stats.json & logs.jsonl
│       ├── audio.rs            # STT (/v1/audio/transcriptions via gemini-3.5-transcribe)
│       ├── mcp.rs              # Embedded MCP server (/mcp, /v1/mcp) with SSRF-hardened web fetch & search
│       └── mappers/
│           ├── mod.rs          # Protocol mapper exports
│           ├── openai.rs       # OpenAI <-> Antigravity request/response translation
│           ├── claude.rs       # Anthropic Claude <-> Antigravity translation
│           └── gemini.rs       # Google Gemini Native <-> Antigravity envelope builder
└── tests/
    └── router_tests.rs         # Contractual & integration tests
```

---

## 2. Core Engineering & Protocol Rules

1. **Zero Bloat & Zero Telemetry:**
   - Never add WebViews, Chromium, Electron, Node.js, or phone-home analytics.
   - Keep `LICENSE` (`MIT`) intact.
2. **Official Upstream Alignment (`src/proxy/antigravity.rs`, `Cargo.toml`):**
   - `serde_json` **must** keep `features = ["preserve_order"]`.
   - Every outgoing Cloud Code Pa payload must pass through `align_official_envelope`:
     - Top-level key order: `project -> requestId -> request -> model -> userAgent -> requestType`.
     - Inner `request` key order: `contents -> systemInstruction -> tools -> toolConfig -> labels -> generationConfig`.
     - `requestId` format: `{prefix}/{conv_uuid_v4}/{timestamp_ms}/{trajectory_uuid_v4}/{turn}` (full hyphenated UUIDv4s; never synthetic `stt-` / `stt-diag-` prefixes).
     - `request.labels`: `model_enum`, `trajectory_id`, `request_id` (`<traj>-<turn_0_based>`), plus `used_claude`, `used_claude_conservative`, `used_non_gemini_model` for Claude models.
     - Claude default `maxOutputTokens`: `64000` when unspecified.
   - Official Hub `User-Agent`: `antigravity/hub/{ver} (aidev_client; os_type={os}; arch={arch}; cl={cl})` where `arch` is `amd64` (not `x86_64`) or `arm64`.
   - Never target bare `https://cloudcode-pa.googleapis.com` for Antigravity inference; use `daily-cloudcode-pa.googleapis.com` and `daily-cloudcode-pa.sandbox.googleapis.com`.
3. **Google GFE Transport (`src/proxy/server.rs`):**
   - `wreq` pools are isolated per `account.id | proxy_url` with BoringSSL Chrome emulation.
   - Keep `pool_idle_timeout(15s)`, `pool_max_idle_per_host(10)`, `connect_timeout(10s)`, `tcp_keepalive(30s)`, and `timeout(600s)` so Google GFE does not silently drop idle pooled sockets.
4. **Atomic Persistence & Lock-Free Concurrency:**
   - All config (`config.json`) and stats (`stats.json`) writes must use `tempfile::NamedTempFile::new_in(parent)` + `persist(&path)`.
   - Never hold `parking_lot` / `std::sync` locks across `.await` points.
   - Offload heavy disk/connector sync I/O to `tokio::task::spawn_blocking`.
5. **Model Catalog & Effort Sorting (`src/config.rs`):**
   - Always sort model variants using `AppConfig::compare_model_ids_by_effort` (`none/off < minimal < low < medium < high < xhigh < max < thinking/tiered`), never raw alphabetical `id.cmp()`.
   - When `show_experimental_models` is enabled, preserve non-internal chat/search models even if `recommended == false`.

---

## 3. UI & Design System Rules (`ui/app.slint` & `i18n/*.json`)

1. **Color Palette & Surface Hierarchy:**
   - Canvas background: `#09090b`
   - Card surface: `#18181b` with `border-width: 1px; border-color: #27272a; border-radius: 8px`
   - Semantic accents: Green `#4ade80`, Amber `#fbbf24`, Red `#f87171` / `#ef4444`, Primary text `#ffffff` / `#f4f4f5`, Secondary text `#a1a1aa` / `#71717a`.
2. **Layout & Window Ergonomics:**
   - Minimum canvas `1140x740` with `ScrollView { content-width: self.visible-width; }` — no horizontal scrollbars.
   - Every Settings toggle row must follow the standard pattern: `VerticalLayout { Text (12px #e4e4e7); Text (11px #71717a); }` + `ToggleSwitch` — no orphan divider lines or missing subtitles.
   - Do not use checkmark/cross emojis in user-facing status labels; use clean localized text and `Badge` components.
3. **Localization (`i18n/en.json`, `i18n/ru.json`, `i18n/zh.json`):**
   - Every new UI string must be added to `TranslationBundle` (`src/i18n.rs`), `I18nData` (`ui/app.slint`), `build_i18n_data` (`src/main.rs`), and all 3 JSON bundles simultaneously.

---

## 4. README & Release Formatting Rules

1. **Version Synchronization:**
   - Keep version numbers synchronized across `Cargo.toml`, `README.md`, `packaging/linux/amr.metainfo.xml`, and `packaging/linux/*.sh`.
2. **Commits & Changelogs:**
   - Use Conventional Commits (`feat(scope): ...`, `fix(scope): ...`, `docs(scope): ...`, `refactor(scope): ...`, `test(scope): ...`, `chore(scope): ...`).
   - Each commit must compile and pass tests independently.
3. **README Standards:**
   - Document only features that actually exist in the current codebase (no removed TTS/ImageGen endpoints or non-existent SQLite claims).
   - Keep CLI flags, API endpoints, and build commands verified against `src/cli.rs` and `Cargo.toml`.

---

## 5. Verification Checklist

Before committing or cutting a release:
1. `cargo test` — all unit and integration tests must pass.
2. `cargo clippy --all-targets` — no new warnings in `src/`.
3. Verify `i18n/*.json` parse cleanly without missing keys.
