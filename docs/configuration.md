# Configuration Reference

Sashiko is configured through three files:

- **Settings.toml** -- application settings (AI, server, git, review)
- **projects/\<project\>/mailing_lists.toml** -- per-mailing-list tracking, embargo, email delivery, and Patchwork policy
- **[projects/\<project\>/bugs_access.toml](#projectsprojectbugs_accesstoml)** -- optional bug and embargo access grants and `MAINTAINERS` access overrides

This page is the complete reference. The files in the repository are
starting points, each with one job:

- `Settings.toml` at the repository root is the daemon configuration
  shipped in the container image.
- [docs/examples/Settings.example.toml](examples/Settings.example.toml) is
  the minimal local-review configuration that `sashiko init` writes.
- The other `docs/examples/Settings.<provider>.toml` files are complete
  local-review configurations for each LLM provider.
- `docs/examples/Settings.forge-*.toml` are fragments to merge into a full
  `Settings.toml`.
- [docs/examples/mailing_lists.example.toml](examples/mailing_lists.example.toml)
  illustrates the mailing list policy file.

All settings can also be overridden via environment variables using the
`SASHIKO` prefix with `__` (double underscore) as the separator (e.g.
`SASHIKO__AI__PROVIDER=gemini`).

Every command reads one file, the first of `--settings`, `$SASHIKO_CONFIG`,
`Settings.toml` in the working directory, and `~/.config/sashiko.toml` (or
`$XDG_CONFIG_HOME/sashiko.toml`).

The daemon and `sashiko review` read the same shape, so one file serves both.
`[database]`, `[server]`, and `[git]` are optional, since a local review has
none of them; the daemon refuses to start without `[database] url`,
`[git] repository_path`, and `[review] worktree_dir`.

For LLM provider-specific setup (API keys, auth, provider features), see
the [LLM Provider Configuration Guide](llm-providers.md).

## Settings.toml sections

### Top-level keys

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `log_level` | string | `"info"` | Default log filter for the daemon (e.g. `"warn"`, `"info"`, `"debug"`, or a full `EnvFilter` directive such as `"info,hyper=debug"`). Bare levels (`"info"`, `"debug"`, `"trace"`) apply to `sashiko` while clamping noisy third-party crates to `"warn"`. `RUST_LOG` overrides everything when set, `--debug` forces `"warn,sashiko=debug"`, and `sashiko review` / `sashiko scan` default to `"warn"` unless `--debug` or `RUST_LOG` is passed. |

### `[project]`

Optional. Describes the project this configuration is for.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `kind` | string | -- | Project this file is for: `"linux"`, `"sashiko"`, `"gcc"`, `"qemu"`, `"zephyr"`, `"e2fsprogs"`, `"llvm"`, or `"binutils-gdb"`. When set, it is checked against the project selected by `--project` / `SASHIKO_PROJECT`, and a mismatch is an error. When absent, the file is accepted for any project. |
| `name` | string | `""` | Display name shown in the web UI. |
| `description` | string | `""` | Optional instance note shown in the web UI About dialog (in addition to the standard Sashiko overview). |
| `domain` | string | `""` | Public hostname used to build links to the web UI in forge comments, mails and Patchwork checks (`https://<domain>/#/patchset/...`) when `server.public_base_url` is not set. Falls back to `sashiko.sashiko.dev` (forge comments) or `sashiko.dev` when empty. |
| `attribution` | string | -- | Actor name recorded on bug discoveries. Defaults to `domain`, or `"sashiko"` when neither is set. |

### `[forge]`

Optional. Controls forge (GitHub/GitLab) webhook integration, GitHub App comment posting, and periodic GitHub Pulls REST API reconciliation.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `enabled` | bool | `false` | Enable forge webhook endpoint, outbox worker, and periodic PR poller. |
| `disable_nntp` | bool | `true` | Disable NNTP ingestion when forge is enabled. |
| `provider` | string | -- | Forge provider: `"github"` or `"gitlab"`. |
| `webhook_secret` | string | -- | Webhook signing token or shared secret for authenticating incoming requests. When configured, requests are authenticated via signature verification, which is the only way a forge can authenticate. See the [Webhook Security Guide](WEBHOOK_SECURITY.md). |
| `api_token` | string | -- | Forge API token. Posts reviews to GitHub and authenticates pull request polling and reviewing a pull request by number when no GitHub App is configured, and authenticates HTTPS fetches of branches from gitlab.com. Prefer `SASHIKO__FORGE__API_TOKEN` over writing it to disk. |
| `post_mode` | string | `"off"` | Whether reviews are posted back to the pull request: `"off"` (not posted), `"dry_run"` (recorded in the outbox as Dry-Run, never sent), or `"live"` (posted, after any embargo). Posting is implemented for GitHub only. |
| `app_id` | integer | -- | GitHub App ID. Together with `installation_id` and a private key, posting, pull request polling, looking a pull request up by number and reading its comments authenticate as the App instead of with `api_token`, and so do git fetches from `https://github.com/` (the App's token is given to each fetch as a header, never written to the repository's configuration; without an App, fetches use the host's git credentials). |
| `installation_id` | integer | -- | GitHub App installation ID. |
| `app_private_key` | string | -- | GitHub App private key (PEM). Takes precedence over `app_private_key_path`. |
| `app_private_key_path` | string | -- | Path to the GitHub App private key (PEM). |
| `repos` | string or list | `[]` | GitHub `"owner/repo"` repositories to reconcile periodically via the Pulls REST API, and the ones whose pull requests may be reviewed by number (`POST /api/pr/review`, `sashiko-cli submit '#N'`) (accepts a TOML array or a comma-separated string via `SASHIKO__FORGE__REPOS`). When empty and `forge.enabled = true`, auto-detects the GitHub repository from the `origin` remote of `git.repository_path`. |
| `poll_interval_secs` | integer | `120` | Interval in seconds between periodic GitHub Pulls REST API reconciliation passes (`0` disables polling while keeping webhook ingestion and review by number active). |
| `bot_login` | string | unset | Forge login Sashiko posts reviews as. Fetched PR comments that start with the Sashiko review header are ignored as Sashiko's own output only when posted by this login; when unset, only when posted by a GitHub App account (login ending in `[bot]`). |

> **Security:** When `Settings.toml` contains secrets, restrict file
> permissions: `chmod 600 Settings.toml`.

### `[database]`

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `url` | string | `""` | Path to the local SQLite database file (or `":memory:"` for in-memory testing). Required by the daemon, which refuses to start without it; the shipped `Settings.toml` uses `"sashiko.db"`. The daemon writes its local operator token (`.sashiko-local-token`) beside a local database file. |
| `token` | string | `""` | Deprecated setting retained for configuration compatibility; ignored because remote database URLs are not supported. |

### `[mailing_lists]`

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `track` | string or list | `[]` | Optional override for mailing lists to monitor via NNTP. When empty (default), tracked lists are loaded from `projects/<project>/mailing_lists.toml` (all entries with `track = true`). Accepts a TOML array or a comma-separated string. |

### `[nntp]`

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `server` | string | `""` | NNTP server hostname. Empty disables NNTP ingestion; the shipped `Settings.toml` uses `"nntp.lore.kernel.org"`. |
| `port` | integer | `119` | NNTP server port. |
| `tls` | bool | `false` | Wrap the session in TLS (implicit NNTPS). |
| `concurrency` | integer | `4` | Maximum number of concurrent NNTP worker connections polling tracked mailing lists in parallel (must be at least `1`). |

Setting `tls` does not change `port`; set it to `563` as well when
enabling NNTPS. The certificate is verified against the host trust
store, so an internal CA must be installed there. `lore.kernel.org`
offers no TLS-protected NNTP, so this is for internal mirrors.

### `[smtp]`

Optional. If omitted, Sashiko sends no email: no review emails, sign-in
links or bug assignment notices. Even when present, `dry_run` defaults to
`true` as a safety measure.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `transport` | string | `smtp` | Delivery method: `smtp` or `sendmail`. |
| `server` | string | -- | SMTP server hostname. Required for `smtp`. |
| `port` | integer | -- | SMTP server port. Required for `smtp`. |
| `username` | string | -- | SMTP username (optional). |
| `password` | string | -- | SMTP password (optional). |
| `sendmail_path` | string | `/usr/sbin/sendmail` | Sendmail binary to invoke. |
| `sender_address` | string | -- | From address for review emails. |
| `reply_to` | string | -- | Reply-To address for review emails (optional). Email addressed to a person, such as a sign-in link, carries none. |
| `dry_run` | bool | `true` | When true, emails are logged but not sent. |

The `smtp` transport connects over implicit TLS, so it cannot reach a
submission service that offers only cleartext. The `sendmail`
transport pipes the message to the local MTA instead, which leaves
transport security and queueing to the host's mail configuration. It
ignores `server` and `port`. Supplying credentials alongside it is
rejected when the configuration loads. A `sendmail_path` that is not
an executable file is rejected at startup, unless `dry_run` is on,
since a dry run never invokes it.

A message the local MTA accepts is queued, not delivered. Sashiko
records it as sent once sendmail exits zero, so a later rejection
arrives as a bounce that only the host mail configuration sees. A
sendmail that has not exited after 60 seconds is killed and the
message marked failed.

### `[ai]`

Core AI settings that apply to all providers.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `provider` | string | -- | LLM provider: `gemini`, `claude`, `agy-cli`, `claude-cli`, `codex-cli`, `copilot-cli`, `devin-cli`, `kiro-cli`, `goose` (alias `goose-cli`), `openai`, `openai-compatible`, `ollama`, `vllm`, `bedrock`, `vertex`. `bedrock` and `vertex` need a build with `--features bedrock` / `--features vertex`; without it their `[ai.bedrock]` / `[ai.vertex]` table is rejected as an unknown field. |
| `model` | string | -- | Model identifier (provider-specific). |
| `max_input_tokens` | integer | `150000` | Maximum input tokens per request. |
| `max_interactions` | integer | `100` | Maximum tool-call rounds per review turn. |
| `temperature` | float | `1.0` | Sampling temperature. |
| `api_timeout_secs` | integer | `300` | Timeout for one API request (seconds). Used by `claude`, `openai`/`openai-compatible`, `ollama`, `vllm`, `kiro-cli` and `goose`; the other providers ignore it. For `claude` it is a minimum: the deadline is raised to `max_tokens / 10 + 120` seconds when that is longer, so a full-length response is not cut off. |
| `log_turns` | bool | `false` | Log each AI request/response turn at info level. Verbose but useful for debugging. |
| `response_cache` | bool | `false` | Cache AI responses to disk. The daemon keeps the cache beside its database; a local review, which has none, keeps it under `$XDG_DATA_HOME/sashiko/`. Entries are keyed on the provider's own settings as well as the request, so changing `model`, an endpoint, a reasoning level, or an output cap misses the entries recorded under the old value rather than replaying them. A local review records its responses whatever this is set to, and replays them only with this set or under `sashiko review --resume`. |
| `response_cache_ttl_days` | integer | `7` | TTL for cached responses (days). Entries stranded by a settings change age out on this schedule. |
| `max_rps` | float | -- | Maximum outgoing AI review requests per second across the review pipeline (e.g. `1.0`, or `0.2` for one request every 5 seconds). Unset or `0` disables RPS pacing. |
| `max_tpm` | integer | -- | Maximum tokens per minute (trailing 60-second sliding-window limit on completed uncached input + completion tokens) across the review pipeline. Unset or `0` disables client-side TPM throttling. |

#### `[ai.claude]`

Settings specific to the Claude API provider (`provider = "claude"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `prompt_caching` | bool | `true` | Enable Anthropic prompt caching (5-minute TTL). |
| `max_tokens` | integer | `32768` | Max output tokens per response, thinking included. |
| `base_url` | string | -- | Full Messages endpoint URL, e.g. `https://proxy.example.com/v1/messages`, for proxies like Portkey. Defaults to `$ANTHROPIC_BASE_URL/v1/messages`, or the Anthropic API. |
| `client_cert` | path | -- | PEM file holding a certificate and its private key, presented as the TLS client identity to endpoints that authenticate callers with mutual TLS. |
| `thinking` | string | -- | Thinking mode, sent as `thinking.type`: `"adaptive"` (Opus 4.6, Sonnet 4.6, and later), or `"disabled"` where the model allows it. |
| `effort` | string | -- | Effort level, sent as `output_config.effort`: `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`. Which levels a model accepts, and its default, vary by model. |
| `stream` | bool | `false` | Request server-sent events to help keep idle connections open during generation. Sashiko assembles the full message before returning it to the review stage and also accepts a regular JSON reply. |

#### `[ai.claude_cli]`

Settings for the Claude Code CLI provider (`provider = "claude-cli"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `effort` | string | -- | Thinking effort: `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`. |

#### `[ai.agy_cli]`

Settings for the Google Antigravity CLI provider (`provider = "agy-cli"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `binary` | string | `"agy"` | Path to the `agy` binary. |
| `effort` | string | -- | Reasoning effort passed via `--effort`: `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`. Leave unset on base model names (such as `"gemini-4-carbon"`) to use per-stage `[review] effort`. |
| `context_window_size` | integer | `150000` | Context window size advertised to Sashiko's token budgeter. Keep `max_input_tokens` below this (e.g. `120000`) to fit within `agy`'s internal trajectory serializer budget. |
| `cleanup_conversations` | bool | `true` | Delete each temporary CLI conversation after completion via `agy conversations clean`. |

#### `[ai.codex_cli]`

Settings for the Codex CLI provider (`provider = "codex-cli"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `effort` | string | -- | Reasoning effort: `"none"`, `"minimal"`, `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`. Passed as `-c model_reasoning_effort=<effort>`, which outranks `~/.codex/config.toml` but not an enterprise-managed requirements layer. A run whose effort that layer substitutes fails. |

#### `[ai.gemini]`

Settings for the Gemini provider (`provider = "gemini"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `max_tokens` | integer | model-derived | Max output tokens per response, thinking included (`generationConfig.maxOutputTokens`). Defaults to `131072` on Gemini 4+ models with Long Decodes v2 (`CONTINUATION` support) and is omitted on pre-Gemini-4 models (or when set to `0`) so the backend uses the model default. |
| `thinking_level` | string | -- | Default thinking level sent as `thinkingConfig.thinkingLevel` (`"LOW"`, `"MEDIUM"`, `"HIGH"`) when a stage does not specify a per-request reasoning effort. On Gemini 4+ models every stage specifies one (see `[review] effort`), so only `"LOW"` has an effect there: it selects `effort = "low"` when `[review] effort` is unset. |
| `base_url` | string | `https://generativelanguage.googleapis.com` | API base URL. `GOOGLE_GEMINI_BASE_URL` or `GEMINI_BASE_URL` take precedence when set. |
| `proxy_command` | string | -- | Shell command that starts a local HTTP proxy on demand; `{port_file}` is replaced with a file the command writes its port to. `GEMINI_PROXY_COMMAND` takes precedence. |
| `auth_token_command` | string | -- | Shell command whose output is sent as a Bearer token. `GEMINI_AUTH_TOKEN` (a literal token) and `GEMINI_AUTH_TOKEN_COMMAND` take precedence. |

#### `[ai.openai_compat]`

Settings for the OpenAI providers (`provider = "openai"` or `provider = "openai-compatible"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `base_url` | string | model-derived | API endpoint URL. Derived from the model name, `https://api.openai.com/v1/chat/completions` for anything unrecognized. |
| `context_window_size` | integer | model-derived | Context window size. `128000` for most models. |
| `max_tokens` | integer | `4096` | Max output tokens per response. With `provider = "openai"` it is sent as `max_completion_tokens`, which bounds reasoning tokens as well as the reply. |
| `effort` | string | -- | Reasoning effort, sent as `reasoning_effort` on `/v1/chat/completions` and as `reasoning.effort` on `/v1/responses`, and omitted entirely when unset. The valid set belongs to the model rather than to the API: `"none"` is legal, and is what a gpt-5.6 chat completion carrying function tools requires, while gpt-5.4-pro takes only `"medium"` and `"high"`. A level the model rejects comes back as a 400, which is fatal. Applies to both `provider = "openai"` and `provider = "openai-compatible"`; a compatible endpoint that does not implement the field may reject the request, so leave it unset there. |
| `send_reasoning_content` | bool | `false` | Send the chain of thought a reasoning model returned (as `reasoning_content` or `reasoning`) back as `reasoning_content` on later assistant turns. Thinking models such as DeepSeek and Kimi reject a tool-call follow-up without it; an endpoint that does not know the field may reject the request. |
| `send_empty_tool_call_content` | bool | `false` | Send `content: ""` in messages that carry only tool calls instead of omitting the field. Enable it for endpoints that reject such messages or whose chat templates render the missing field as `None`. |
| `extra_headers` | table | empty | HTTP headers added to every request, as `"Header-Name" = "ENV_VAR"` pairs: each value is read from the named environment variable, never from the settings file, since these can be extra authorization headers. A header named here replaces the one Sashiko would send, `Authorization` included. An unset or empty variable, an invalid name or value, or the same header named twice in different case fails at startup. Header names, never values, join the response cache identity, so a header must not change the reply. |
| `session_affinity_header` | string | -- | HTTP header that carries a conversation ID, `sashiko-conversation-<uuid>`, on every request. Each review stage conversation gets its own random ID, and all of its turns and retries share it. Set it to the header your provider documents for routing one conversation's requests to the same replica, which keeps that replica's prompt cache warm. Unset sends no header. The ID never enters the prompt or the response cache key. An invalid header name, or one also set in `extra_headers`, fails at startup. Chat endpoint only. |
| `extra_body` | table | empty | Top-level JSON fields added to every request body. Fields Sashiko sets itself (`model`, `messages`, `tools`, `temperature`, `max_tokens`, `max_completion_tokens`, `response_format`, `reasoning_effort`, `service_tier`) are rejected at startup; set reasoning effort with `effort` instead. |
| `api` | string | `"chat"` | Which OpenAI endpoint to speak: `"chat"` for `/v1/chat/completions`, or `"responses"` for `/v1/responses`. Only OpenAI's own API serves the latter, and it is the only endpoint that accepts function tools and a reasoning effort in the same request. |
| `service_tier` | string | -- | Processing tier, one of `"auto"`, `"default"`, `"flex"`, `"priority"`, or `"scale"`, sent as `service_tier` on both endpoints and omitted when unset. `"flex"` runs at half the standard per-token price with higher latency and more 429s, which the usual retry absorbs; raise `api_timeout_secs` to at least `900` with it, since a flex response can take longer than the default timeout and a timed-out request is retried and billed again. `"priority"` pays more for lower latency. Only OpenAI's own API accepts the field, so it is an error with `provider = "openai-compatible"`. |
| `stream` | bool | `false` | Request server-sent events on either endpoint. Sashiko assembles the full reply and accepts regular JSON as a fallback. Chat requests ask for `stream_options.include_usage` to get token counts. With streaming enabled, `extra_body` cannot set `stream` or `stream_options`. `api_timeout_secs` still bounds the whole request. |

#### `[ai.ollama]`

Settings for the Ollama provider (`provider = "ollama"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `base_url` | string | `"http://localhost:11434"` | Server URL; `/api/chat` is appended unless present. |
| `context_window_size` | integer | `128000` | Sent as `num_ctx`. Keep `max_input_tokens` below it, leaving room for `max_tokens`. |
| `max_tokens` | integer | `4096` | Max output tokens, sent as `num_predict`. |
| `think` | string | -- | Requested thinking level for reasoning models. Sashiko currently sends it inside `options`, where Ollama does not read it, so it has no effect. |

#### `[ai.vllm]`

Settings for the vLLM provider (`provider = "vllm"`). An API key, if the
server needs one, comes from `VLLM_API_KEY` or `LLM_API_KEY`.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `base_url` | string | `"http://localhost:8000"` | Server URL. |
| `context_window_size` | integer | `32768` | Should match the server's `--max-model-len`. |
| `max_tokens` | integer | -- | Completion token limit. Unset lets vLLM generate up to the remaining context. |
| `enable_thinking` | bool | -- | Enable or disable thinking for reasoning models (e.g. Qwen3) via `chat_template_kwargs`. Unset keeps the model default. |
| `guided_json` | bool | `false` | Enforce JSON responses with guided decoding. Only for backends that support it. |
| `enable_tools` | bool | `false` | Forward tool definitions. Requires a server started with `--enable-auto-tool-choice` and `--tool-call-parser`, which otherwise rejects the request. |

#### `[ai.devin_cli]`

Settings for the Devin CLI provider (`provider = "devin-cli"`). An empty
`[ai] model` uses the Devin default.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `agent_config` | string | -- | Declarative agent config (JSON or YAML) passed as `--agent-config`, e.g. one that disables all tools. |
| `config` | string | -- | Devin config file passed as `--config`, e.g. with deny-all permission rules. |

#### `[ai.bedrock]`

Settings for AWS Bedrock (`provider = "bedrock"`). Only exists in a build
with `--features bedrock`. OpenAI foundation model IDs (`openai.*`) use the
OpenAI Responses API on bedrock-mantle, see
[LLM providers](llm-providers.md#openai-models-bedrock-mantle); all other
models use the Converse API.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `region` | string | AWS SDK default chain | AWS region, e.g. `"us-east-1"`. |
| `prompt_caching` | bool | `true` | Anthropic prompt caching on the Converse API; set `false` for non-Anthropic models there. On bedrock-mantle it sends `prompt_cache_options` with breakpoints on the system prompt and last user message. |
| `max_tokens` | integer | `8192` | Max output tokens per call. On bedrock-mantle this is `max_output_tokens`, which includes reasoning tokens, so raise it for high effort levels. |
| `thinking` | string | -- | `"adaptive"` for Anthropic models; unset disables thinking. Ignored on bedrock-mantle. |
| `effort` | string | -- | `"low"`, `"medium"`, `"high"`, `"xhigh"` (Opus 4.7 only), `"max"`. Sent as `output_config.effort`, or as `reasoning.effort` for model IDs containing `openai.`. |
| `openai_api` | string | `"mantle"` | API for OpenAI foundation model IDs (`openai.*`): `"mantle"` sends them to the OpenAI Responses API on bedrock-mantle, `"converse"` keeps them on the Converse API. Inference profile IDs (`global.openai.*`) and ARNs always use Converse. |
| `mantle_base_url` | string | `https://bedrock-mantle.<region>.api.aws/v1` | bedrock-mantle API root, ending in `/v1` or `/responses`. Needed for models served under `/openai/v1`. A region in the URL also selects the signing region. |
| `prompt_cache_ttl` | string | -- | bedrock-mantle prompt cache TTL, sent as `prompt_cache_options.ttl` (e.g. `"30m"`). Unset uses the service default. |

#### `[ai.vertex]`

Settings for Google Cloud Vertex AI (`provider = "vertex"`). Only exists in
a build with `--features vertex`. A `claude-` model uses Anthropic's API, a
`gemini-` model Google's.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `project_id` | string | env | GCP project. Falls back to `ANTHROPIC_VERTEX_PROJECT_ID`, then `GOOGLE_CLOUD_PROJECT`; one of them is required. |
| `region` | string | `"us-east5"` | GCP region, e.g. `"global"`. Falls back to `CLOUD_ML_REGION`, then `GOOGLE_CLOUD_LOCATION`. |
| `prompt_caching` | bool | `true` | Claude only. |
| `max_tokens` | integer | model-derived | Max output tokens. Claude: `8192`. Gemini: `[ai.gemini] max_tokens`, else the Gemini default above. |
| `thinking` | string | -- | Claude: `"adaptive"`, or `"disabled"` where the model allows it. Gemini: fallback thinking level (`"LOW"`, `"MEDIUM"`, `"HIGH"`), defaulting to `[ai.gemini] thinking_level`. |
| `effort` | string | -- | Claude: `"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`. Gemini: thinking level, taking precedence over `thinking`. |

#### `[ai.kiro_cli]`

Settings for the Kiro CLI provider (`provider = "kiro-cli"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `binary` | string | `"kiro-cli"` | Path to the kiro-cli binary. |
| `agent` | string | -- | Custom agent name (optional). |
| `context_window_size` | integer | `200000` | Context window size. |

#### `[ai.goose_cli]`

Settings for the goose provider (`provider = "goose"`).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `binary` | string | `"goose"` | Path to the goose binary. |
| `goose_provider` | string | `"openai"` | Backend goose itself talks to, passed as GOOSE_PROVIDER. |
| `env` | table | `{}` | Environment for the goose child process, e.g. `OPENAI_HOST`. goose inherits Sashiko's environment and these entries win over it, but they cannot override the variables Sashiko pins to keep goose a completion backend (`GOOSE_MODE`, `GOOSE_MODEL`, `GOOSE_PROVIDER`, `GOOSE_CONTEXT_LIMIT`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`). |
| `context_window_size` | integer | `128000` | Context window size. goose adds roughly 5k tokens of its own prompt, so keep `max_input_tokens` well below this. |

### `[server]`

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `host` | string | `"::"` | Listen address. `"::"` binds to all interfaces (IPv4 and IPv6). |
| `port` | integer | `8080` | Listen port for the web UI and API. |
| `read_only` | bool | `false` | When true, disables write API endpoints. Set automatically by `--no-api`. |
| `public_base_url` | string | -- | The URL the service is reachable at from outside, with no trailing slash. Required whenever `[smtp]` is configured: sign-in links and bug links are mailed, and the bind address names no host a recipient can open. The server refuses to start without it. When set to a reachable host it is also the base of the links to the web UI in forge comments, mails and Patchwork checks, so an instance served over plain HTTP, on a port or under a path (`http://host/driver-a`) is linked as it is reached; otherwise those links use `https://` and `project.domain`. |
| `jwt_secret` | string | -- | Signs sign-in links and session tokens. Without it, sign-in returns `501` and no identity can be established. Keep it stable: replacing it invalidates every session and every unopened link. Prefer `SASHIKO__SERVER__JWT_SECRET` over writing it to disk. |
| `metrics_token` | string | -- | Optional bearer token required on `GET /metrics` (`Authorization: Bearer <token>`). Prefer `SASHIKO__SERVER__METRICS_TOKEN` over writing it to disk. When unset, `GET /metrics` is readable without authentication (and never includes restricted per-subsystem bug counts). Accepted exclusively on `/metrics`; never grants API or bug access. |
| `log_sign_in_links` | bool | `false` | Writes sign-in links to the log. For a developer machine with no real users; a link in a log is a credential anyone reading the log can spend. |
| `analytics_id` | string | -- | Optional Google Analytics measurement ID (for example `G-...`) loaded on non-auth web UI pages. Unset by default so self-hosted deployments make no third-party analytics requests; never loaded on `/auth/verify`. |
| `testing_mode` | bool | `false` | **Never enable on a reachable server.** Grants every caller operator capabilities and full bug access without signing in. For automated tests only. |

Local tooling (`sashiko-cli`, the benchmark) authenticates with a token
rather than an address. On every start the server writes a random one to
`.sashiko-local-token` beside the database, readable only by its own user,
and the tools present it automatically. Nothing is inferred from where a
request comes from, since a reverse proxy in front of a loopback bind makes
an internet request look local.

### `[server.acl]`

Capability lists, matched against the address a caller signed in with. Every
list is empty by default, which grants nothing (fail-closed). The local
operator token covers `ingest`, `cancel` and `review` for tooling that can read
the server's token file, so these lists are only about remote, identified
callers.

| Key | Type | Description |
|-----|------|-------------|
| `admins` | list | All capabilities, including root-level maintenance operations. |
| `security` | list | Reads and comments on every bug and reads raw AI transcripts. Grants no ingest, cancel or review. |
| `bug_reporters` | list | May file new bugs over HTTP. Empty means only admins can. |
| `ingest` | list | May submit patches (`/api/submit`). |
| `cancel` | list | May halt running workloads. |
| `review` | list | May trigger AI analyses of existing patches. |
| `blocklist` | list | Denies everything, overriding every grant above. |
| `anonymous_bug_read` | bool | Default `false`. Lets every caller who is not blocklisted, signed in or not, read every bug and every review transcript, as `security` does, with no other capability. Only for a deployment reachable solely by people trusted with all of its data, such as an internal network without sign-in; without it, transcripts that mention a pre-existing bug are withheld from every caller who has not signed in. |

Each list accepts either a TOML array or a comma separated string, so a
deployment can name its operators through the environment instead of baking
them into the image:

```bash
SASHIKO__SERVER__ACL__ADMINS="first@example.org,second@example.org"
```

### `[git]`

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `repository_path` | string | -- | Path to the git repository of the project under review, used for patch application and context. The daemon refuses to start unless it is a git repository; `sashiko repo sync` clones or refreshes it. |
| `references` | array of tables | empty | Optional read-only repositories consulted for grounding. Linux project only. See [`[[git.references]]`](#gitreferences). |
| `kernel_paths` | table | empty | Where an out-of-tree driver's directories live in mainline, for picking maintainer notes. Linux project only. See [`[git.kernel_paths]`](#gitkernel_paths). |

#### `[[git.references]]`

Optional ordered list of read-only repositories the review can read alongside
the code under review. Each entry is one table:

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `name` | string | -- | Required. What the model passes as `repo` to read this tree, and what errors and logs call it. Must match `^[a-z0-9][a-z0-9._-]{0,31}$` and be unique. `review` is reserved for the repository under review, and `kernel` may only name a `kind = "kernel"` entry. |
| `kind` | string | `"source"` | `"kernel"` for the Linux tree the reviewed code builds against, or `"source"` for any other tree. At most one entry may be `"kernel"`. |
| `path` | string | -- | Required. The top of a git work tree, or the git directory of a bare clone. Use an absolute path: a relative one is resolved against the working directory of whichever process reads it. |
| `revision` | string | `HEAD` | Revision to read the tree at: a tag, SHA or branch. Must not start with `-`. |
| `description` | string | -- | What the tree is and what to use it for, shown to the model. Required for `kind = "source"`; optional for `kind = "kernel"`, which has built-in text. |
| `applies_to` | list of strings | absent (every patch) | Globs, relative to the root of the repository under review, naming the files a patch must touch for this reference to be attached to its review. See [Scoping a reference](#scoping-a-reference-to-part-of-the-tree). |

At most 8 entries are allowed. Each adds a `repo` value to every git tool and an
entry to the prompt of every review it is attached to, so configure only trees
the reviews need.

#### Reviewing out-of-tree modules

When `repository_path` is an out-of-tree kernel module rather than a kernel tree,
the review has no `include/linux/` to read. The model then answers questions
about kernel APIs from training recall -- unversioned, possibly wrong for the
kernel you build against, and with no signal that it is doing so. The same holds
for any other tree the module talks to: the RDMA half of driver-a has an ABI
with the userspace provider in rdma-core, and that code is in neither the module
nor the kernel.

Add a reference for each such tree. For driver-a, the kernel it builds
against and the example-org/rdma-core release branch it ships with:

```toml
[git]
repository_path = "/srv/sashiko/driver-a"

[[git.references]]
name = "kernel"
kind = "kernel"
path = "/srv/sashiko/linux"
revision = "v6.18"
# No applies_to: the kernel is attached to every patch. See the kernel rule
# under "Scoping a reference to part of the tree".

[[git.references]]
name = "rdma-core"
path = "/srv/sashiko/rdma-core"      # a clone of example-org/rdma-core
revision = "origin/ionic-rdma"       # a release branch; see the notes on pins
applies_to = ["rdma/drv/**", "eth/ionic/ionic_aux*", "include/uapi/rdma/**"]
description = """Userspace RDMA stack (example-org/rdma-core). \
kernel-headers/rdma/ionic-abi.h mirrors the kernel uapi; providers/ionic is \
libionic, whose ionic_fw.h hand-mirrors the driver's WQE/CQE/doorbell formats. \
Use it to check the kernel<->provider ABI, ctx_resp capability/version fields \
and mmap offsets; old and new rdma-core must both keep working."""
```

`[[git.references]]` tables must come after every plain `[git]` key. In TOML, a
key written below a table header belongs to that table, so a `repository_path`
placed after the first `[[git.references]]` becomes an unknown key of that entry
and the settings fail to load. References are configured in `Settings.toml`
only: an array of tables cannot be expressed through `SASHIKO__` environment
variables.

This does several things:

- The git tools gain a `repo` argument whose values are `"review"` (the
  default, the code under review) followed by each reference's name, in
  configured order. Its description names each reference's kind and pin.
- The system prompt gains a "Read-only Reference Repositories" block listing
  each reference with its pin, the commit it resolved to and its description,
  and asking the model to cite `repo:file:line` for any contract it claims.
- When a `kind = "kernel"` reference is attached, the prompt also states that
  the repository under review is an out-of-tree module and withdraws the
  in-tree conventions that do not apply -- lore threads, mainline paths, and
  treating compat `#ifdef`s as needless complexity. `Fixes:` tags are still
  audited, but against the module's own history rather than mainline's, and
  the `Signed-off-by:` audit applies as it does in-tree. A configuration with
  only `"source"` references, such as rdma-core alone, does not get this
  block.
- When a `kind = "kernel"` reference is attached, the review's kernel knowledge
  comes from it rather than from the repository under review, which has
  neither: code notes are chosen by the reference's pinned commit, keeping only
  the notes for symbols the patch uses, since file notes follow the kernel's
  paths; and the kernel threat model is read from the reference at its pin.
- Every tool result read from a reference names the reference and the revision
  actually served, with `HEAD` reported as the commit SHA it was served: a text
  result starts with a line such as `[repo kernel @ 1a2b3c4d...]`, and a JSON
  one carries `repo_read` and `revision_read`.
- **Leave `review.skip_unchanged_clean` off while any reference is
  configured.** A clean verdict is reused when the diff, model and prompts
  match, without regard to which references the earlier review had or the
  commits they were pinned to, so a verdict reached without the kernel
  reference, or against an older pin, could be inherited by a review that has
  it.
- The list is validated before any review runs, at daemon startup and again
  each time a review worker starts, because a reference that does not resolve
  otherwise surfaces as tool errors the model works around, leaving a review
  that looks normal and is ungrounded. Errors name the entry, e.g.
  `git.references[rdma-core].revision 'v59' does not resolve in ...`.
- Each worker logs one line per reference when it starts, at INFO: its name,
  kind, path, configured revision with the commit it resolved to, and which
  patches it applies to, e.g.
  `Reference repository rdma-core: kind source, path /srv/sashiko/rdma-core,
  revision origin/ionic-rdma -> 9f8e7d6c..., applies to rdma/drv/**,
  eth/ionic/ionic_aux*, include/uapi/rdma/**` (or `applies to every patch`).

Notes:

- **Sashiko never fetches, writes to or checks out a reference repository.**
  Clone each one and keep it updated yourself, for example with a `git fetch`
  from cron.
- **Pins.** Each worker resolves every reference's revision to a commit when it
  starts and serves that commit for the whole review, so a fetch mid-review does
  not move it. A tag or SHA gives a fixed pin. A branch pin -- such as a
  example-org/rdma-core release branch -- moves as you update the clone: the next
  worker reads the new tip, and its INFO line records which commit that was. A
  revision left at `HEAD` behaves the same way for whatever the clone has
  checked out.
- **HEAD means the pin.** In a reference read, `HEAD`, git's `@` shorthand, an
  omitted revision, and forms such as `HEAD:include/linux/netdevice.h` or
  `HEAD~5..HEAD` all mean that reference's pinned commit, never the tip of the
  clone. A revision named explicitly, including the pin's own name, is passed to
  git as written. Each reference read names what was actually read: a text
  result starts with a line such as `[repo kernel @ 1a2b3c4d...]`, and a JSON
  one carries `repo_read` and `revision_read` fields, with `HEAD` reported as
  the commit SHA it was served.
- **One clone may back several entries** at different revisions, for example
  `net` and `net-next` pins from one kernel clone. Two entries that resolve to
  the same commit of the same clone are refused.
- **Point at the top of the repository.** The path must be the root of the
  work tree, or the git directory of a bare clone. A directory inside some other
  repository is refused, since git would otherwise serve every read from the
  enclosing one.
- **A nested clone or submodule inside the module repo does not work.** `git grep`
  and `git show <rev>:<path>` read the repository's own index, so only this
  setting makes a second tree reachable.
- **Linux project only.** Only the Linux review prompt explains reference trees
  to the model. With `[project].kind = "sashiko"` (or `--project sashiko`) the
  daemon refuses to start when `git.references` is non-empty, and a standalone
  worker ignores the list with a warning; both name the entries.
- An empty list reproduces single-repository behaviour exactly: no `repo`
  argument is advertised to the model, and neither block is added to the
  prompt. So does a patch for which every configured reference is dormant
  (see below).
- The daemon, its review workers and `sashiko review` all read the list from
  the same file. The hidden `sashiko worker` subcommand also takes two
  repeatable flags, merged by name over the configured list.
  - `--reference NAME=PATH[@REV]` replaces the path of entry `NAME` and drops
    its configured revision, which was chosen for a different clone; `@REV`
    pins the new one. Its `applies_to` is kept, since which patches a tree is
    for does not depend on where the clone lives. A `NAME` that is not
    configured is added only as `kernel`, and unscoped, because any other
    reference needs a description, and any scope an `applies_to`, which only
    `Settings.toml` can give. `PATH@REV` splits at the last `@`, so a
    revision containing `@` must be given with `--reference-revision`, and a
    path containing `@` must be followed by `@REV` (`@HEAD` pins the clone's
    current commit); otherwise the part after the path's own `@` is taken as
    the revision.
  - `--reference-revision NAME=REV` re-pins entry `NAME`, and wins over an
    `@REV` for the same name. An unknown `NAME` is an error.

#### Scoping a reference to part of the tree

A reference with `applies_to` is attached only to the reviews of patches that
touch a matching file; for every other patch it is *dormant*. In the driver-a
example above, an `eth/ionic/` patch is reviewed with the kernel alone, and
neither pays the tokens for rdma-core in every tool schema and the prompt nor
is invited to wander into it, while an `rdma/drv/` patch gets both.

- **Patterns** are globs relative to the root of the repository under review
  (not of the reference). `*` and `?` never match `/`, so they stay within one
  path component; only `**` crosses directories. The alternatives of `{a,b}`
  may themselves contain `/`, which is useful (`{rdma/drv,eth/ionic}/**`), and a
  character class such as `[!x]` is not guaranteed to exclude `/`, so do not
  rely on one to stop at a directory boundary. Matching is case-sensitive. A pattern
  without a `/` matches only top-level files, so write `**/ionic-abi.h` to match
  that name anywhere.
- **Refused patterns** stop the daemon and every worker at startup: an
  absolute pattern, one with a `..` or `.` component, one ending in `/` (write
  `dir/**`), one that does not compile, and an empty list (remove the key to
  attach the reference to every patch). Errors name the entry and the pattern's
  index, e.g. `git.references[rdma-core].applies_to[1] 'rdma/[drv': ...`.
- **Matching is per patch**, including within a series: each patch of a series
  is reviewed on its own and attaches its own references. Every file the patch
  touches counts, including both the old and the new path of a rename, so a
  file moving out of `rdma/drv/` still attaches rdma-core.
- **A dormant reference is invisible to the model**: it is not a `repo` value,
  not in the prompt's reference list and not in any tool description. If the
  model names it anyway, it is told the reference is configured but not
  attached to this review, which patterns it applies to, and which `repo`
  values are valid here. A name that is not configured at all gets the usual
  unknown-repo error.
- **Each patch logs one INFO line** with what it attached and why, and what it
  left dormant and why. The daemon's log may not be kept for long; the same
  decision is also recorded on the review (see the next item):

  ```
  Patch 1 references: attached kernel (every patch); dormant rdma-core (applies only to changes matching rdma/drv/**, eth/ionic/ionic_aux*, include/uapi/rdma/**; this patch touches none of them)
  Patch 2 references: attached kernel (every patch), rdma-core (rdma/drv/ionic/ionic_fw.h matches rdma/drv/**); dormant none
  ```

- **Recorded on each review.** Every daemon review stores, as JSON in
  `reviews.reference_repos` (API field `reference_repos` on reviews from
  `/api/patch`, `/api/patchset` and `/api/review`), each attached reference's
  name, kind, configured revision, resolved commit, why it was attached
  (`always`, or the first matching file and glob), plus the dormant references
  with their `applies_to`. The worker sends the record as soon as the patch's
  references are decided, before the review runs, so a review whose worker is
  later killed (a timeout or a cancellation) keeps it too. The record carries
  no read counts; reviews stored by an older daemon may still carry a `reads`
  field, which nothing shows. The review card shows the record on one line,
  e.g. `References: kernel @ v6.18 (1a2b3c4d5e6f); rdma-core @
  origin/ionic-rdma (9f8e7d6c5b4a)`, with the reason each was attached on
  hover. Dormant references are kept in the record and the API but not shown
  on the card, where they would be named on every patch outside their area.
  Reviews from before this was added, deployments with no references, and
  patches whose references were all dormant show no line.

  How much each reference was used is on the card's `Tool calls:` line, under
  `Tokens used:`, e.g. `Tool calls: 350 (72 to kernel, 0 to rdma-core)`, and
  in the API field `tool_calls` on the same reviews. It is counted from the
  tool calls the daemon recorded for that review row, so it is there for a
  failed, timed-out or partial review as well:
  - the total is every call the model made, of every tool, including the few
    the session declined to run (a repeat of the call just before it, or a
    call on the final turn);
  - `N to <name>` counts the calls aimed at that attached reference, cache
    hits and calls git rejected included. Every attached reference is named,
    `0` included, once the review has made any call, so a reference that was
    available and never read shows as `0`; a review with no calls shows no
    per-reference counts;
  - `N to unattached repositories` counts calls naming a repository the
    review did not have, dormant or unknown; they read nothing, and the
    clause is shown only when there are any;
  - the rest went to the code under review or to tools that read no
    repository;
  - a retry reuses the review's row and clears the calls of the attempt it
    replaces, so the count is of the attempt the row ended on, marked `on
    this attempt` when that was a retry;
  - a review with no reference record shows the total only.

  `sashiko review` and `sashiko-cli local` have no review row; their worker
  JSON carries the record under `patches[].reference_repos`, with each
  attached reference's `reads` summed over the worker's in-process attempts.
  There a read is any tool call the toolbox resolved to the reference, cache
  hits and calls git rejected included.

- **The kernel rule.** The out-of-tree caveats appear only when a
  `kind = "kernel"` reference is attached to that patch. A kernel entry may be
  scoped, but a patch it is dormant for is framed as an in-tree review --
  `Fixes:` tags name mainline commits, and lore and mainline paths are
  expected again -- and reads no
  kernel tree. Do not scope the kernel entry of an out-of-tree module.

  The caveats also say that the module replaces the kernel's version of
  whatever it ships: a driver, function, struct or header present in both is
  read from the code under review, because the kernel's copy is not loaded
  while the module runs. Call chains that verify a claim stay in the module;
  the kernel's copy is cited only as a fix or improvement the module could
  adopt.

- **A location names its repository.** When a patch has references attached,
  every location of a concern, finding, inconclusive concern or dismissed
  concern carries a `repo` key, with the same values as the tools' `repo`
  argument: `"review"` for the code under review, or the name of an attached
  reference, e.g. `{"repo": "kernel", "file": "include/linux/kvm_host.h",
  ...}`. The prompts ask for it, and every stage rejects a location whose
  `repo` is missing or names no attached repository, e.g.
  `findings[0].locations[1] has repo "linux" but the attached repositories
  are "review" and "kernel"; set "repo" to the one you read the code in`. A
  location in a reference has no pre-patch side, so its `side` must be
  `"REVISION"`. A `file` written as `kernel:<path>` is accepted and stored
  split into `repo` and `file`.

  Before the review runs, the worker lists the paths of the code under review
  at the patch's commit, its parent and the series tip, and of each reference
  at its pin, and, when a `kind = "kernel"` reference is attached, the
  functions, structs, unions, enums and macros the code under review defines
  (skipped for a tree of more than 20,000 files, which only an in-tree kernel
  has). Verification (each verification shard) and post-verification then
  check every location they keep:
  1. its `file` exists in the repository `repo` names, read without a diff's
     `a/` or `b/` prefix; the message says which attached repository has it,
     if any;
  2. a location in a `kind = "kernel"` reference does not cite a file the code
     under review ships itself, e.g. `include/linux/pds/pds_adminq.h`;
  3. nor a function or type the code under review defines, e.g. `pdsc_notify,
     which the code under review defines at core/core.c:23; cite that with
     repo "review"`.

  A tree or a name the worker could not list is let through, never rejected.
  These checks reject at most one output per stage, and that stage gets one
  extra attempt for it; if the retry fails the stage's other checks, the
  rejected output is accepted instead. A location that still fails these
  checks is kept and flagged in the stored finding: `"unverified_path": true`
  for check 1, `"repo_conflict": true` for checks 2 and 3. A finding is never
  dropped over a location's repository. The analysis stages run only the
  `repo` check.

  The label is shown wherever the location is: the page and the review map
  print `kernel:` before the path, with the reference's pin on hover, and tag a
  flagged location `(kernel copy of module code)` or `(path not found in
  kernel)`; the CLIs print `kernel:file:line (fn)`; the report cites it as
  `kernel:<file>`. Only the code under review's locations are grounded against
  its tree (a reference location keeps its line and is marked outside the
  diff), handed to the bug pipeline, matched against the diff for related
  pre-existing bugs, compared by deduplication, or used for similarity search,
  so a kernel path never stands in for a module file of the same name.

  A review with no references attached, and a location with no `repo` or with
  `"review"`, are unchanged: the prompts, the checks and what is shown are
  exactly what they were before.

#### `[git.kernel_paths]`

For an out-of-tree driver: where each of its directories, or single files,
lives in the mainline kernel. The maintainer notes
(`projects/linux/prompts/maintainers/`) are picked by path patterns written
in mainline's layout (`drivers/infiniband/`); with this table they are
matched against the translated paths only, so a note applies as it would to
the same code in-tree, and a driver file with no entry (CI scripts, packaging,
test harnesses) matches no path pattern. Notes that apply to every patch, and
notes picked by the functions a patch uses, are unaffected.

```toml
[git.kernel_paths]
"eth/ionic/" = "drivers/net/ethernet/pensando/ionic/"
"eth/ionic/tests/" = ""
"rdma/drv/ionic/uapi/rdma/" = "include/uapi/rdma/"
"rdma/drv/ionic/" = "drivers/infiniband/hw/ionic/"
```

- A key ending in `/` is a directory and maps to a directory; any other key
  is one file and maps to a file. The longest matching key decides, so the
  uapi entry above wins over `rdma/drv/ionic/`.
- An empty value excludes that subtree from a shorter entry, or marks a
  directory as having no kernel counterpart (CI tools, test harnesses,
  out-of-tree-only modules), which the startup audit then takes as decided.
- Keys and values are relative paths with no `.`/`..` components and no
  wildcards. A bad entry stops the load, naming it.
- The values are mainline's paths, the layout the notes are written in, not
  the layout of the kernel reference's version: an instance that builds
  against an older kernel uses the same table.
- An out-of-tree instance (one with a `kind = "kernel"` reference) without
  this table gets no path-picked maintainer notes. An in-tree kernel needs no
  table and is unchanged.

When the daemon starts it logs what the table does: each maintainer note
it lets apply by path and through which entries, and warnings for a driver
with no table, a table without a kernel reference, a target mainline does
not have (checked in the kernel reference's repository at the revision the
newest code-notes set was built from), and C sources under a directory no
entry maps or excludes. It also warns when the kernel reference is older
than every code-notes set: such an instance's reviews get no code notes.
A table set for a project other than Linux stops the daemon.

Like `[[git.references]]`, this table must come after every plain `[git]` key.

#### `[[git.custom_remotes]]`

Optional array of additional git remotes to track.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `name` | string | -- | Remote name. Required. |
| `url` | string | -- | Remote URL. Required. |
| `check_all_branches` | bool | -- | Try all branches as baselines. Required -- omitting it is a parse error, not a default of `false`. |
| `only_branches` | list | -- | Additional specific branches to try (optional). Additive: when `check_all_branches` or `branch_patterns` is also configured, these are appended to candidate branches rather than replacing them. |
| `branch_patterns` | list | -- | Optional wildcard glob patterns for selective refspec fetching and candidate matching (e.g. `["linux-*.y", "net-*"]`). Each pattern must contain exactly one `*` wildcard; exact branch names without wildcards (which cause `git fetch` to abort if absent on the remote) should be placed in `only_branches`. Refspecs with `?`, spaces, or multiple `*` wildcards are rejected. |

Baselines are tried in order and the first one the series applies to wins.
A tree taken from a MAINTAINERS `T:` entry without a branch resolves to the
remote's HEAD. When that HEAD is a strict ancestor of the local mainline ref,
it is tried after every other candidate instead of in its usual place: it has
no commit that mainline lacks, and on some trees HEAD points to a commit dated
years ago.
Custom remotes are tried after any `base-commit:` trailer and the MAINTAINERS
subsystem heuristic, but **before** linux-next and mainline. A subsystem topic
branch is where a series was actually developed, whereas linux-next carries a
snapshot of that branch which lags by at least one daily build -- and shares no
SHAs with it once the maintainer rebases.

Use this to reach topic branches that the MAINTAINERS `T:` entry doesn't name.
For example, the NFSD entry lists a tree but no branch, so the only candidate it
yields is `cel/HEAD` (a symref to `cel/master`):

```toml
[[git.custom_remotes]]
name = "cel"
url = "git://git.kernel.org/pub/scm/linux/kernel/git/cel/linux.git"
check_all_branches = false
only_branches = ["nfsd-next", "nfsd-testing"]
```

To selectively fetch only matching branches from large remotes without downloading
the entire remote tree, specify `branch_patterns`:

```toml
[[git.custom_remotes]]
name = "net-next"
url = "https://git.kernel.org/pub/scm/linux/kernel/git/netdev/net-next.git"
check_all_branches = true
branch_patterns = ["linux-*.y", "net-*"]
only_branches = ["main"]
```

Match `name` and `url` to a remote already in the repository when one exists.
`ensure_remote` rewrites the URL whenever the configured one differs, so an
`https://` URL here against a `git://` remote flips it back and forth on every
pass.

### `[review]`

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `concurrency` | integer | -- | Number of concurrent reviews. Required: a file without it fails to load. |
| `auto_review` | bool | `true` | Queue completed patchsets for review automatically. When `false`, a fully ingested patchset waits in the `Awaiting Review` status until an operator starts the review with `sashiko-cli rerun <ID>` (or `POST /api/patchset/rerun`). |
| `worktree_dir` | string | -- | Directory for git worktrees used during daemon reviews. The daemon empties it on startup, so it must hold nothing else. |
| `timeout_seconds` | integer | `3600` | Maximum active time per review (seconds). Idle wait time spent parked on shared rate limits (RPS/TPM pacing or 429 backoff) while no requests of this review are in flight is credited back to the deadline. When it passes and `salvage_seconds` is above `0`, the review is asked to wind down. A review whose stages the deadline stopped keeps its findings and is recorded as `Partial`; one that loses no stage to the deadline is recorded as `Reviewed`. A review still running when `salvage_seconds` has passed, or one the deadline stopped before it had a review to return, is recorded as `TimedOut`, as is any review that reaches `timeout_seconds` while `salvage_seconds` is `0`. |
| `salvage_seconds` | integer | `1800` | Extra seconds a review gets after `timeout_seconds` to finish consolidating what its analysis stages found. The worker is killed when this window has passed too. `0` disables salvage: the worker is killed at `timeout_seconds`. |
| `max_retries` | integer | `3` | Retry count on transient failures. Timeouts are not retried: a review that reached `timeout_seconds`, however it then ended, is not tried again, and neither is one the daemon stopped at `max_total_tokens` or `max_total_output_tokens`. |
| `max_lines_changed` | integer | `10000` | Skip patches with more changed lines than this. |
| `max_files_touched` | integer | `200` | Skip patches touching more files than this. |
| `ignore_files` | list | `[]` | File patterns to skip during review (e.g. `MAINTAINERS`). |
| `email_policy_path` | string | `projects/<project>/mailing_lists.toml` | Path to the mailing list and email delivery policy file. The default, and the legacy values `"email_policy.toml"` and `"/app/email_policy.toml"`, resolve to the file of the project selected by `--project`; any other path is used as given. |
| `max_total_tokens` | integer | `10000000` | Maximum cumulative uncached tokens (input + output, including thinking tokens) per review. Cached tokens are excluded. Set to 0 to disable. |
| `use_code_notes` | bool | `true` | Load code notes (`notes/<set>/` in the project's prompt directory, built with `sashiko notes build`) into reviews. |
| `code_notes_scope` | string | `"unit"` | `"unit"` inlines the whole note of every unit the patch touches; `"touched"` keeps only the rules that name an identifier the patch's diff touches. |
| `missing_fixes_trailer` | string | `"report"` | Whether a review reports a bug fix that lacks a `Fixes:` trailer. `"report"` is upstream's commit message audit. `"off"` is for a tree whose fixes are not tagged that way, such as an out-of-tree driver repository: every stage is told not to raise or keep such a concern, and one that survives verification on a commit with no `Fixes:` trailer is moved to the dismissed concerns with the policy as its reason. A `Fixes:` trailer the commit does carry is audited either way. |
| `max_total_output_tokens` | integer | `2000000` | Maximum cumulative output tokens (including thinking tokens) per review. Set to 0 to disable. |
| `skip_unchanged_clean` | bool | `false` | Skip the model run for a patch whose diff matches, modulo rebase noise (mail headers and footers, `index` lines, and the line ranges on `@@` hunk headers), a patch already reviewed to completion with no findings. The patch gets a `Skipped` review that names the review it inherits from. Reviews that had findings are never reused, and neither is a review that ran less of the pipeline than this one would: a `cheap` or `--stages` review is reused only by a review narrowed the same way. A review whose patch mail drew a reply from anyone but Sashiko is not reused either. An inherited verdict posts a Patchwork check and sends no mail. |
| `skip_unchanged_clean_max_age_days` | integer | `90` | Only a clean review completed within this many days is reused. |
| `skip_unchanged_clean_any_model` | bool | `false` | Reuse a clean review produced by a different model or prompt set. Off by default so a model or prompt change re-reviews everything. Does not extend to a `cheap` or `--stages` review. |
| `skip_unchanged_clean_require_same_baseline` | bool | `false` | Reuse a clean review only when it ran against the same tree: the same baseline commit, with the patches ahead of it in the series unchanged as well. Off by default because a reposted series nearly always lands on a newer tip. |
| `effort` | string | `"mid"` (Gemini 4+) | Reasoning effort mode for Gemini models (defaults to `"mid"` on Gemini 4+ when unset, always honored on Gemini when explicitly set, and ignored on non-Gemini providers). Options: `"low"` (uniform `Low` effort across all stages), `"mid"` (alias `"medium"`; uniform `Medium` effort across all stages, default), `"high"` (`High` effort across screening, planning, analysis, and verification stages; `Medium` for report formatting), or `"dynamic"` (`Low` for screening/planning/summary, planned `Medium` or `High` per analysis stage, `High` for verification stages, `Medium` for report formatting). Can also be set via `--effort`. |
| `cheap` | bool | `false` | Combine all exploratory analysis stages into a single `"analysis"` pass (skipping `planning`) while keeping consolidation and ground-truth verification intact. Reduces prompt-prefix token usage at some cost in deep specialist recall. Can also be enabled per run via `--cheap`. |
| `design` | bool | `false` | Experimental (`sashiko review` only; ignored by the daemon). Run the four-stage series design assessment alongside bug review and append a separate Design Assessment section / `design_assessment` JSON field. Can also be enabled per run via `--design`. |
| `default_priority` | integer | `500` | Default queue dispatch priority for patchsets without matching priority rules. |
| `batch_window_secs` | integer | `30` | Sliding window duration in seconds for author batch submission deprioritization. Set to 0 to disable sliding-window deprioritization. |
| `batch_tiers` | list | `[]` | Sliding-window batch thresholds (`[[review.batch_tiers]]`) that demote queue priority for bulk submissions. Fields: `min_size` (integer), `priority` (integer). |
| `priority_rules` | list | `[]` | Regex rules matching subject prefixes (`[[review.priority_rules]]`) to assign elevated queue priority tiers. Fields: `regex` (string), `priority` (integer). |

### `[linux_bug]`

Controls pre-existing bug tracking and background analysis for the configured project (`linux`, `gcc`, `sashiko`, `qemu`, `zephyr`, `e2fsprogs`, `llvm`, or `binutils-gdb`).
The section is also accepted as `[bugs]` (preferred for non-Linux configurations), and `fix_check_enabled` as
`verify_fixes`.
By default (`enabled = false`), pre-existing issues discovered during patch
reviews are ignored and the background bug worker is not started.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `enabled` | bool | `false` | Enable pre-existing bug tracking, the `/api/bug/analyze` endpoint, and the background `BugWorker`. |
| `concurrency` | integer | `4` | Maximum number of concurrent bug analyses run by the background `BugWorker`. |
| `fix_check_enabled` | bool | `false` | Enable periodic verification of whether open bugs have been fixed in the project's upstream mainline branch (`master` for Linux, GCC, and QEMU; `main` for Sashiko and Zephyr). |
| `lease_ttl_seconds` | integer | `300` | How long a worker's claim on a bug stays valid without renewal. If the worker dies, the bug becomes claimable again once this elapses. |
| `max_attempts` | integer | `3` | How many analysis attempts a bug gets before it is abandoned. Abandoned bugs are never retried automatically. |
| `fix_check_interval_seconds` | integer | `21600` | Interval in seconds between periodic upstream fix checks against the mainline tree. Set to `0` to disable periodic checks. |
| `fix_check_batch_size` | integer | `50` | Maximum number of open bugs evaluated per upstream fix check cycle. |
| `security_eval_enabled` | bool | `true` | Automatically evaluate canonical verified bugs for security importance (CVSS v4.0 + project threat model) upon discovery and during periodic background backfill sweeps when `BugWorker` is active. |
| `security_eval_interval_seconds` | integer | `60` | Interval in seconds between periodic background security evaluation sweeps over unevaluated or manually queued canonical bugs. Set to `0` to disable periodic sweeps. |
| `security_eval_batch_size` | integer | `25` | Maximum number of canonical bugs evaluated per periodic security evaluation sweep. |

### `[subsystems]`

Controls how patches and emails are categorized into subsystems for targeted reviews and specific email policies. By default, this section is empty, meaning the system relies on fallback heuristics (like identifying `@vger.kernel.org` addresses) to determine subsystems.

This feature is **globally active** and applies to both mailing list (NNTP) and Forge (Webhook) ingestion.

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `mapping` | list of objects | `[]` | A list of rules mapping a regular expression pattern to a subsystem name. |

Each mapping object in the list requires two fields:
* `pattern` (string): A regular expression used for matching.
* `name` (string): The resulting subsystem name if the pattern matches.

**How it works:**
- **For Git Forges (Webhooks):** The system applies the `pattern` against the **file paths** modified by a pull request (e.g., matching `^drivers/net/.*`).
- **For Mailing Lists (NNTP):** The system applies the `pattern` against the **To and Cc email addresses** of the incoming patch email.

When a patch is tagged with a subsystem, it can trigger subsystem-specific AI review rules (context loading) and specific email/embargo policies defined in `projects/<project>/mailing_lists.toml`.

```toml
[subsystems]
mapping = [
    { pattern = ".*drivers/.*", name = "Drivers" },
    { pattern = ".*net/.*", name = "Networking" },
    { pattern = ".*fs/.*", name = "Filesystems" },
    { pattern = ".*mm/.*", name = "Memory Management" },
]
```

## `projects/<project>/mailing_lists.toml`

Controls which mailing lists Sashiko tracks via NNTP, embargo delays, how Sashiko routes or suppresses review emails, and Patchwork check delivery. See [projects/linux/mailing_lists.toml](../projects/linux/mailing_lists.toml), [docs/examples/mailing_lists.example.toml](examples/mailing_lists.example.toml), and the [Guide for Kernel Maintainers](../projects/linux/MAINTAINERS_GUIDE.md).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `defaults.track` | bool | `true` | Whether listed mailing lists are tracked via NNTP by default. |
| `defaults.embargo_hours` | integer | `0` | Hours to wait before publishing a review with findings. Clean reviews are released immediately after the complete patchset review succeeds. |
| `defaults.reply_to` | list | `[]` | Recipient targets when findings are present: `"author"`, `"list"`, `"recipients"`. |
| `defaults.positive_review` | string | `"none"` | Who receives a review email when patches review clean: `"none"`, `"author"`, or `"all"`. Single-patch submissions receive a reply on the patch; multi-patch series receive a single consolidated summary email replying to the cover letter (or patch 1) whenever at least one patch is clean, while patches with findings still receive individual inline replies. |
| `defaults.failed_review` | string | `"none"` | Opt-in notification when a patchset fails to apply or fails review after exhausting all retries: `"none"` (default), `"author"`, or `"all"`. |
| `defaults.mute_all` | bool | `false` | Suppress all email sending for this scope. |
| `defaults.cc` | list | `[]` | Static CC addresses always included on review emails. |
| `defaults.ignored_emails` | list | `[]` | Author addresses whose patches are skipped at ingestion, so they are never reviewed or mailed. Matched as case-insensitive substrings of the author address. |
| `defaults.patchwork` | table | disabled | Patchwork settings (same keys as `patchwork.*` below) for patches that match no list section. |
| `defaults.report_preexisting_bugs` | bool or string | `true` (`"high"`) | Whether reviews of the first non-RFC posting of a series (an RFC never reports, and neither does a later round) mention a pre-existing bug that sits in the code the patch touches or repeats the defect it fixes. Accepts `true`, `false` (or `"none"`), or a severity floor (`"low"`, `"medium"`, `"high"`, `"critical"`, case-insensitive; `true` uses `"high"`). Only Linux reviews do this. At most one such bug is mentioned for small patches and two for larger ones, only after a check that it is not security-sensitive and is still present with the patch applied, and each bug is mentioned at most once across all reviews. Also accepted as `[defaults.related_preexisting]` (`enabled`, `min_severity`). See [designs/DESIGN_RELATED_PREEXISTING_BUGS.md](../designs/DESIGN_RELATED_PREEXISTING_BUGS.md). |

Each mailing list is configured as a `["<list-email>"]` table (e.g. `["bpf@vger.kernel.org"]`). Omitted fields inherit from `[defaults]`. Each mailing list section accepts:

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `track` | bool | `defaults.track` | Whether Sashiko ingests patches from this mailing list via NNTP. |
| `nntp_group` | string | derived from email | Explicit Lore NNTP group override when the group name cannot be derived by reversing the email domain and appending the list's local part. The groups of `devicetree@vger.kernel.org`, `b.a.t.m.a.n@lists.open-mesh.org` and `intel-wired-lan@lists.osuosl.org` are built in. |
| `embargo_hours` | integer | `defaults.embargo_hours` | Hours to wait before publishing a review with findings. For a series sent to several lists, the lowest value set explicitly on a matched list wins, preferring lists whose `subject_prefixes` match the subject; `defaults.embargo_hours` applies only when no matched list sets one. Setting `0` on a list is therefore not redundant. |
| `subject_prefixes` | list | `[]` | Subject prefix tags (e.g. `["net", "net-next"]`) used to disambiguate `embargo_hours` on cross-posted series. Only considered on a list that sets `embargo_hours` itself. |
| `reply_to` | list | `defaults.reply_to` | Recipient targets for this list (`"author"`, `"list"`, `"recipients"`). |
| `positive_review` | string | `defaults.positive_review` | Positive review delivery mode (`"none"`, `"author"`, `"all"`). |
| `failed_review` | string | `defaults.failed_review` | Opt-in failure notification mode (`"none"`, `"author"`, `"all"`) for patchsets that fail to apply or fail review after retries. Cross-posted lists that do not opt in never receive failure emails. |
| `mute_all` | bool | `defaults.mute_all` | Suppress all email sending for patches matching this list. |
| `cc` | list | `[]` | Additional static CC addresses for this list (merged with `defaults.cc`). |
| `ignored_emails` | list | `[]` | Additional ignored author addresses, with the same meaning as `defaults.ignored_emails`. They apply to patches on every list, not only this one. |
| `patchwork.enabled` | bool | `false` | Enable Patchwork integration for this mailing list. |
| `patchwork.api_url` | string | -- | Patchwork REST API URL (e.g. `https://patchwork.kernel.org/api/1.3`). Trailing slashes are stripped automatically. Invalid schemes are rejected with a warning. |
| `patchwork.token` | string | -- | Patchwork API token. Can also be set via `SASHIKO_PATCHWORK_TOKEN` env var (fills in where token is omitted in TOML). |
| `patchwork.email` | string | -- | Email address for email-based Patchwork notifications. |
| `patchwork.min_severity` | string | -- | Minimum finding severity to include in patchwork checks. Findings below this threshold are excluded. Accepts: `Low`, `Medium`, `High`, `Critical` (case-insensitive). Default: all findings included. |
| `patchwork.fail_severity` | string | `High` | Minimum severity of NEW findings that triggers the `fail` check state instead of `warning`. New findings at or above this threshold produce `fail`; below it produce `warning`. Pre-existing findings never affect the check state. |
| `report_preexisting_bugs` | bool or string | `defaults.report_preexisting_bugs` | Turns related pre-existing bug mentions off (`false` or `"none"`), on (`true`), or sets the minimum severity floor (`"low"`, `"medium"`, `"high"`, `"critical"`) for patches sent to this list. For a patch sent to several lists, any matched list that sets `false` (or `"none"`) turns them off; otherwise the strictest matched floor wins. Also accepted as `related_preexisting.enabled` and `related_preexisting.min_severity`. |
| `ingest_filter.allowed_subject_prefixes` | list | `[]` | Subject prefix tags (e.g. `["e2fsprogs"]`, case-insensitive) that explicitly mark an NNTP patch or cover letter on a shared mailing list as belonging to this project unless `ignored_paths` matches. |
| `ingest_filter.ignored_subject_prefixes` | list | `[]` | Subject prefix tags (e.g. `["fstests", "xfstests"]`, case-insensitive) whose NNTP patches and cover letters are skipped at ingestion on this list. |
| `ingest_filter.allowed_paths` | list | `[]` | Repository path patterns (directory prefixes ending in `/`, narrow prefix globs ending in `*`, or exact file paths) used on shared NNTP lists. When non-empty and no `allowed_subject_prefixes` tag matched, only patches or cover-letter diffstats touching at least one matching path (and no `ignored_paths`) create patchsets. |
| `ingest_filter.ignored_paths` | list | `[]` | Repository path patterns whose NNTP patches or cover-letter diffstats are skipped at ingestion on this list. |
| `baselines` | list of tables | `[]` | Ordered list of per-subsystem baseline tree rules (`[["<list>".baselines]]`) tried ahead of the `MAINTAINERS` heuristic, `[[git.custom_remotes]]`, `linux-next`, and mainline (after explicit `base-commit:` and version/stable tags). Each entry accepts `url` (required git URL), `branches` (optional ordered branch list; defaults to remote `HEAD`), `subject_prefixes` (optional case-insensitive bracketed tags such as `["bpf-next"]`), and `paths` (optional repository path patterns; rules with non-empty `paths` apply only when at least one touched file matches). Matched rules run by specificity (prefix+path > prefix > path > unconditional > sibling fallback), preserving declaration order on ties. |

### Author-only delivery

A mailing list can be **tracked** (its patches are ingested and reviewed) while **not pinging** that list with the review email — sending only to the patch author instead:

```toml
["intel-xe@lists.freedesktop.org"]
reply_to = ["author"]
```

### Patchwork integration

Sashiko can report review results as
[checks](https://patchwork.readthedocs.io/en/latest/usage/overview/#checks)
on a Patchwork instance. Two delivery modes are available and can be
enabled simultaneously for the same mailing list.

**API mode** posts checks directly to the Patchwork REST API with
retry-queuing (3 attempts, exponential backoff). Requires a maintainer
API token. Note: Patchwork tokens grant full project-maintainer
permissions (state changes, delegation, etc.), not just check access.

```toml
["netdev@vger.kernel.org".patchwork]
enabled = true
api_url = "https://patchwork.kernel.org/api/1.3"
token = "your-api-token"   # or set SASHIKO_PATCHWORK_TOKEN env var
```

**Email mode** sends a structured notification email to a bot address.
A local script (such as
[pw_tools](https://github.com/mchehab/pw_tools)) parses the email and
posts the check. This avoids giving Sashiko a write token.

```toml
["linux-media@vger.kernel.org".patchwork]
enabled = true
email = "pw-bot@lists.example.org"
```

#### Severity filtering and check state mapping

By default, all findings are included in the patchwork check count.
Set `min_severity` to exclude findings below a threshold. When all
findings fall below the threshold, the check is posted as `success`.

The check state depends only on **new** findings (not pre-existing):

- `fail` -- new findings at or above `fail_severity` (default: `High`)
- `warning` -- new findings below `fail_severity`
- `success` -- no new findings (pre-existing findings are still
  shown in the description but do not affect the state)

The check description shows a per-severity breakdown with
pre-existing counts in parentheses, dropping zero-count severities.
For example: `Critical: 1 · High: 2 (1 pre-existing)`.

```toml
["netdev@vger.kernel.org".patchwork]
enabled = true
api_url = "https://patchwork.kernel.org/api/1.3"
min_severity = "Medium"    # exclude Low findings entirely
fail_severity = "High"     # High+ new findings = fail (default)
```

Edge case behaviors:

- Missing or null `preexisting` flag on a finding is treated as new
- When `min_severity` filters out all findings, the check is `success`
  with "Sashiko AI review found no regressions"
- When only pre-existing findings remain after filtering, the check
  is `success` but the description shows the pre-existing breakdown

#### Email notification format

When email mode is enabled, Sashiko sends a plain-text email with:

- **To**: the configured `patchwork.email` address
- **Subject**: `[sashiko-check] {status} - {patch_subject}`
- **Body** (one key-value pair per line):

```
msgid: <message-id>
status: success|warning
description: Sashiko AI review found N potential issue(s)
target_url: https://sashiko.dev/#/patchset/...
context: sashiko
```

Downstream tools can parse this format with simple line splitting.

## `projects/<project>/bugs_access.toml`

Extends or overrides `MAINTAINERS` strictly for Sashiko access control (bugs,
embargoed review results, review transcripts, and sign-in eligibility) across
all projects. Mail routing, `T:` baseline trees, contributor authority, and the
subsystem names displayed for a bug or patchset still follow `MAINTAINERS` (or
directory prefixes on projects without `MAINTAINERS`). A missing file means no
grants; on Linux, a legacy `projects/linux/upstream_maintainers.toml` is still
loaded with a deprecation warning when `projects/linux/bugs_access.toml` is
absent.

```toml
# 1. Upstream pull-request receivers: widen paths for an existing MAINTAINERS
#    section's M:/R: maintainers.
[[grant]]
section = "ARM AND ARM64 SoC SUB-ARCHITECTURES (COMMON PARTS)"
paths = ["arch/*/boot/dts/", "drivers/soc/", "drivers/firmware/"]

# 2. Subsystem developer group: grant separate read-only (`read`) and
#    read-write (`read_write` / `"read-write"`) access on an existing section.
[[grant]]
section = "BTRFS FILE SYSTEM"
read = ["dev1@example.org", "Developer Two <dev2@example.org>"]
read_write = ["co-maintainer@example.org"]

# 3. Custom or standalone path grant (works on Linux and non-Linux projects):
[[grant]]
section = "BTRFS ZONED" # optional when `paths` + (`read` or `read_write`) are set
paths = ["fs/btrfs/zoned.*"]
exclude_paths = ["fs/btrfs/tests/"]
read = ["zoned-reader@example.org"]
read_write = ["zoned-lead@example.org"]

# 4. Override an existing MAINTAINERS section's emails or paths:
[[grant]]
section = "LEGACY SUBSYSTEM"
replace_emails = true
read_write = ["active-maintainer@example.org"]
exclude_paths = ["drivers/legacy/unmaintained/"]
```

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `section` | string | optional | Existing `MAINTAINERS` section title (matched case- and whitespace-insensitively) or a custom section title. Optional when `paths` and at least one of `read` / `read_write` are non-empty. |
| `paths` | list | `[]` | `MAINTAINERS` `F:`-style file patterns to include. A trailing slash covers the whole subtree. Whole-tree patterns (`*`, `*/`, `**`) are rejected. |
| `exclude_paths` | list | `[]` | `MAINTAINERS` `X:`-style file patterns to exclude (takes precedence over `paths` and inherited `F:`/`N:` patterns). |
| `replace_paths` | bool | `false` | Discard inherited `MAINTAINERS` `F:`/`X:`/`N:` patterns for `section` and match only `paths` minus `exclude_paths`. Requires non-empty `paths`. |
| `read` | list | `[]` | Bare addresses (`user@domain`) or `Name <user@domain>` entries granted read-only access: may sign in, list and read bugs in the **Bugs** tab (including reproducers), and view embargoed reviews and transcripts, without commenting or changing state. |
| `read_write` | list | `[]` | Addresses granted full maintainer read-write access (also accepted as `"read-write"`): may comment, attach fixes/reproducers, close, dismiss, assign, deduplicate, re-evaluate security, and release embargoes. |
| `exclude_emails` | list | `[]` | Addresses removed from `section` before `read` and `read_write` apply. |
| `replace_emails` | bool | `false` | Discard inherited `MAINTAINERS` `M:`/`R:` addresses for `section` before applying `read` and `read_write`. |
| `access` | string | `"read_write"` | Optional `"read"` or `"read_write"` (`"read-write"`) for path-only grants on an existing `MAINTAINERS` section when `read` and `read_write` are omitted. |

The file is read at startup. Malformed entries, catch-all sections (`THE REST`),
missing `MAINTAINERS` sections without both `paths` and `read`/`read_write`, and
entries combining `paths` and `read`/`read_write` on an existing `MAINTAINERS`
section without `replace_paths` or `replace_emails` are dropped with an error.
Email-only edits (`read`, `read_write`, `exclude_emails`, `replace_emails`)
take effect immediately in memory with no database walk; when path rules change,
startup reconciles stored access rows across existing bugs and patchsets.

## Environment variables

| Variable | Description |
|----------|-------------|
| `LLM_API_KEY` | API key for the configured LLM provider (universal fallback). |
| `GEMINI_API_KEY` | API key for Gemini (takes precedence over `LLM_API_KEY`). |
| `ANTHROPIC_API_KEY` | API key for Claude (takes precedence over `ANTHROPIC_AUTH_TOKEN` and `LLM_API_KEY`). |
| `ANTHROPIC_CUSTOM_HEADERS` | Extra HTTP headers for the Claude API, one `Name: value` per line. |
| `OPENAI_API_KEY` | API key for OpenAI-compatible providers (takes precedence over `LLM_API_KEY`). |
| `VLLM_API_KEY` | API key for a vLLM server started with `--api-key` (takes precedence over `LLM_API_KEY`). |
| `AWS_BEARER_TOKEN_BEDROCK` | Long-term Amazon Bedrock API key for OpenAI models on bedrock-mantle. Unset derives short-term keys from the AWS credential chain. |
| `ANTHROPIC_BASE_URL` | Override the Claude API base URL (for proxies). |
| `GOOGLE_GEMINI_BASE_URL`, `GEMINI_BASE_URL` | Gemini API base URL; outranks `[ai.gemini] base_url`. |
| `GEMINI_PROXY_COMMAND`, `GEMINI_AUTH_TOKEN_COMMAND`, `GEMINI_AUTH_TOKEN` | Outrank `[ai.gemini] proxy_command` / `auth_token_command`; `GEMINI_AUTH_TOKEN` is a literal Bearer token. |
| `ANTHROPIC_VERTEX_PROJECT_ID`, `GOOGLE_CLOUD_PROJECT` | GCP project ID for the Vertex AI provider, in that order. |
| `CLOUD_ML_REGION`, `GOOGLE_CLOUD_LOCATION` | GCP region for the Vertex AI provider, in that order. |
| `SASHIKO_CONFIG` | Settings file to read when `--settings` is not given. |
| `SASHIKO_PROJECT` | Project to review (`linux`, `sashiko`, `gcc`, `qemu`, `zephyr`, `e2fsprogs`, `llvm` or `binutils-gdb`), like `--project`. |
| `SASHIKO_SERVER` | Override daemon URL for CLI commands. |
| `SASHIKO__*` | Override any Settings.toml value (e.g. `SASHIKO__AI__PROVIDER`). |
| `SASHIKO__FORGE__WEBHOOK_SECRET` | Override webhook secret from Settings.toml. Avoids storing the secret on disk. |
| `SASHIKO__SERVER__JWT_SECRET` | Sign-in signing secret, kept out of the file for the same reason. |
| `SASHIKO_PATCHWORK_TOKEN` | Patchwork API token. Fills in `patchwork.token` for enabled subsystems that have `api_url` set but no explicit token in TOML. |
| `NO_COLOR` | Disable ANSI color output. |
| `SASHIKO_LOG_PLAIN` | Use plain log format (no level/target/timestamp). |
