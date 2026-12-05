# Changelog

All notable changes to **Antigravity-Manager-Rust (AMR)** will be documented in this file.

## [1.3.0] - 2026-12-04

### Bug Fixes
- Add `x-goog-user-project` (`apply_user_project_header`) to token-refresh retry requests in Claude, OpenAI, and Gemini handlers, as well as initial and retry headers in `probe_model_health`.
- Wire `acquire_account_slot`, `mark_account_auth_error`, and `format_amr_error_message` into `src/proxy/audio.rs` (`execute_generate_content`) so STT and Search endpoints respect concurrency limits, auth-disable rules, and localized error formatting.

### Documentation & Cleanup
- Remove unused stealth config flags (`spoof_go_sdk`, `inject_ide_metadata`, `spoof_channel`, `strip_telemetry_traces`, `normalize_headers`) along with their dead UI properties/callbacks, handler stubs, and 8 unused i18n keys across all 8 language bundles.
- Remove dead `show_about_tab` config field and unused UUID computation in `src/proxy/audio.rs`.
- Add `amr.json` to `.gitignore` and clean up `packaging/linux/amr.metainfo.xml` release description.
- Update `.github/workflows/release.yml` to extract release notes from `CHANGELOG.md` and standardize release title to `Antigravity-Manager-Rust vX.Y.Z`.
- Standardize `README.md`, `AGENTS.md`, and add `CHANGELOG.md`.
