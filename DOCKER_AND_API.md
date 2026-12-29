# AMR Server, Docker & API Documentation

This guide covers building and running **AMR (`amr-server`)** in headless server / Docker mode, Cargo feature flags, environment configuration, and all HTTP API endpoints.

---

## 1. Server Build Modes (`amr-server`)

`amr-server` compiles without desktop dependencies (no Slint GUI, system tray, clipboard, or IDE connectors):

| Mode | Cargo Flags | Description |
| :--- | :--- | :--- |
| **Pure Headless** | `--no-default-features --bin amr-server` | Core proxy server only (OpenAI, Claude, Gemini, STT, MCP, `/health`); configured via `config.json` & env vars; no Web Admin UI/API routes |
| **Server + Web Admin (Docker default)** | `--no-default-features --features web-admin --bin amr-server` | Adds the modular Web Admin UI (`/`, `/admin`) and Management REST API (`/api/v1/*`) |

### Build Commands

- **Headless Server + Management API / Web Admin (Docker default — no GUI, no connectors):**
  ```bash
  cargo build --release --locked --no-default-features --features web-admin --bin amr-server
  ```
  *Tip:* You can enable `web-admin` at compile time and set `"web_admin_enabled": false` in `config.json` (or `AMR_WEB_ADMIN=false`) to disable the HTML UI while keeping `/api/v1/*` active.

- **Pure Headless Server (no GUI, no connectors, no Web Admin):**
  ```bash
  cargo build --release --locked --no-default-features --bin amr-server
  ```
  Configured purely via `config.json` and environment variables; monitored via stdout logs and `/health`.

- **Full Desktop App:**
  ```bash
  cargo build --release --locked --bin amr
  ```

---

## 2. Docker Deployment

### Quick Start (`docker-compose.yml`)

```bash
# Set a strong master API key (required when binding to 0.0.0.0)
export AMR_MASTER_API_KEY="sk-amr-your-secret-key"

docker compose up -d --build
docker compose logs -f amr-server
```

### Direct `docker build` & `docker run`

```bash
docker build -t amr-server:latest .

docker run -d \
  --name amr-server \
  --restart unless-stopped \
  -p 8045:8045 \
  -e AMR_HOST=0.0.0.0 \
  -e AMR_PORT=8045 \
  -e AMR_CONFIG=/data/config.json \
  -e AMR_MASTER_API_KEY="sk-amr-your-secret-key" \
  -e RUST_LOG=info \
  -v $(pwd)/amr-data:/data \
  amr-server:latest
```

### Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `AMR_HOST` | `127.0.0.1` (`0.0.0.0` in Docker) | Bind address |
| `AMR_PORT` | `8045` | HTTP listen port |
| `AMR_CONFIG` | OS config dir (`/data/config.json` in Docker) | Path to `config.json` |
| `AMR_MASTER_API_KEY` | Auto-generated in config | Master API key (`Authorization: Bearer <key>` or `x-api-key`). **Required** for non-loopback binds |
| `AMR_BASE_URL` | `""` | Public base URL (for OAuth callbacks / CORS origin checks) |
| `AMR_WEB_ADMIN` | `false` (`true` in Docker) | Enables Web Admin HTML UI when compiled with `web-admin` (`--no-web-admin` or `false` disables it) |
| `AMR_ADMIN_PASSWORD` | `""` | Password for Web Admin UI login (when `web-admin` is enabled) |
| `AMR_HUB_VERSION` | `2.43.1` | Override Hub version in egress `User-Agent` |
| `AMR_HUB_CL` | `1051944599` | Override Hub build CL in egress `User-Agent` |
| `AMR_HUB_DATACOLLECTION_OPT_IN` | `false` | Set `datacollection_opt_in` flag (`true`/`false`) in Hub `User-Agent` |
| `RUST_LOG` | `info` | Log level (`error`, `warn`, `info`, `debug`, `trace`) |

### Healthcheck

```bash
curl -fsS http://127.0.0.1:8045/health
```

---

## 3. Proxy API Endpoints (Always Available)

All inference endpoints require `Authorization: Bearer <AMR_MASTER_API_KEY>` (or `x-api-key: <AMR_MASTER_API_KEY>`).

### Health & Models
- `GET /health` — Server liveness & active account count
- `GET /api/v1/health` — Alias for `/health`
- `GET /v1/models` — List available models (respects `hide_unavailable_models`, `show_experimental_models`, `group_reasoning_clones`; media/STT models only appear when `show_experimental_models` is enabled, and are never pushed to chat connectors)

### OpenAI-Compatible API
- `POST /v1/chat/completions` — Chat completions (streaming SSE & non-streaming, tool calls, reasoning/thinking)
- `POST /v1/responses` — OpenAI Responses API (Codex CLI compatible). Provide a non-empty `model` string from `/v1/models`. Missing, blank or non-string values return HTTP 400 (`invalid_model`).
- `POST /v1/images/generations` — Image generation (`gemini-3.1-flash-image`, `gemini-nano-banana-3` / image modality models)
- `POST /v1/audio/transcriptions` — Speech-to-Text (`gemini-3.5-transcribe`, multipart upload)
- `GET /v1/dashboard/billing/subscription` & `GET /v1/dashboard/billing/usage` — Emulated billing endpoints

### Anthropic Claude-Compatible API
- `POST /v1/messages` — Anthropic Messages API (streaming SSE & non-streaming, `thinking` blocks, tool use)

### Gemini Native API
- `POST /v1beta/models/{model}:generateContent`
- `POST /v1beta/models/{model}:streamGenerateContent`

### Embedded MCP (Model Context Protocol)
- `POST /mcp` (also `/v1/mcp`) — JSON-RPC MCP endpoint (`google_web_search`, `fetch_web_page` with SSRF protection)

### OAuth Callback
- `GET /oauth/callback` — Google OAuth2 callback handler
- `GET /oauth/status` — Poll pending OAuth state completion

---

## 4. Management & Web Admin API (`web-admin` feature only)

Available only when compiled with `--features web-admin` (excluded from `default` features and `--no-default-features`).

### Web UI
- `GET /` & `GET /admin` — Lightweight Web Admin dashboard (when `web_admin_enabled = true`)
- `POST /admin/api/login`, `POST /admin/api/logout`, `GET /admin/api/status`, `POST /admin/api/settings`
- `POST /admin/api/accounts/add`, `POST /admin/api/accounts/refresh-all`, `POST /admin/api/accounts/{id}/toggle`, `POST /admin/api/accounts/{id}/refresh`, `POST /admin/api/accounts/{id}/delete`
- `POST /admin/api/oauth/start`, `POST /admin/api/oauth/complete`
- `POST /admin/api/models/{id}/toggle`, `POST /admin/api/models/{id}/diagnose`
- `GET /admin/api/logs/{id}`, `POST /admin/api/logs/clear`, `POST /admin/api/stats/reset`, `POST /admin/api/check-updates`

### Management REST API (`/api/v1/*`)
Requires `AMR_MASTER_API_KEY` (works even when `web_admin_enabled = false`):
- `GET /api/v1/stats` — Token, latency (P50/P95/P99), cache hit, and error statistics
- `GET /api/v1/accounts` — List upstream accounts and quotas
- `POST /api/v1/accounts/{id}/toggle` — Enable/disable account
- `POST /api/v1/accounts/{id}/refresh` — Sync account quota & models
- `DELETE /api/v1/accounts/{id}` — Remove account
- `GET /api/v1/models` — Catalog models
- `POST /api/v1/models/{id}/toggle` — Enable/disable model
- `POST /api/v1/models/{id}/diagnose` — Run live diagnostic check
- `GET /api/v1/logs` & `DELETE /api/v1/logs` — View or clear traffic logs
- `GET /api/v1/settings` & `PATCH /api/v1/settings` — Read or update runtime configuration
  - `spoof_prompt_prefix` defaults to `true`. Send `{"spoof_prompt_prefix":false}` to disable the Antigravity coding assistant introduction for subsequent chat requests. In pure headless mode, set the same field in `config.json` before startup.
