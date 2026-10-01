+++
title = "AI Providers, Decorators, Caching, and Quota Policy"
paths = [
    "src/ai/",
    "src/local_review.rs",
    "src/reviewer.rs",
]
symbols = [
    "AiProvider",
    "AiErrorClass",
    "BackoffProvider",
    "CachingAiProvider",
    "ConcurrencyLimitedProvider",
    "LoggingProvider",
    "QuotaManager",
    "TokenBudget",
    "classify_ai_error",
    "create_provider_cached",
    "decorate_provider",
]
+++

## Provider Decorator Stack Policy

- Maintain the decorator wrapping order from outermost to innermost:
  `LoggingProvider` -> `CachingAiProvider` -> `BackoffProvider` ->
  `ConcurrencyLimitedProvider` -> concrete provider.
  - `CachingAiProvider` must remain outside `BackoffProvider` and
    `ConcurrencyLimitedProvider` so cache hits return immediately without
    waiting on rate-limit pacing or holding a concurrency semaphore permit.
  - `BackoffProvider` must remain outside `ConcurrencyLimitedProvider` so tasks
    sleeping on a rate-limit or transient backoff window never hold a
    concurrency semaphore permit.
  - Any decorator placed inside `CachingAiProvider` (`BackoffProvider`,
    `ConcurrencyLimitedProvider`, etc.) must explicitly forward
    `cache_identity`, `cache_stats`, and `forget` so model/effort/token knobs
    are never dropped from the response-cache key.
- Any new provider-shaping configuration knob that alters model responses
  without appearing in `AiRequest` JSON (such as thinking budget, reasoning
  effort, or output token cap) must be included in `cache_identity`.
- `stdio-*` IPC providers must bypass local rate-limit/concurrency decorators in
  worker subprocesses because throttling is enforced by the parent daemon.

## Error Classification and Retry Policy

- Any new provider error type must be wired into `classify_ai_error` so HTTP 429
  (`RateLimit`) and 5xx/529 (`Transient`) responses are not misclassified as
  `Fatal`.
- Authentication, permission, and malformed-request errors must classify as
  `Fatal` so retries do not burn quota on permanent failures.
- When formatting transport or HTTP client errors, require `{:#}` formatting so
  the underlying cause chain is preserved, while redacting any embedded URL
  credentials or API keys (`redact_secret`).
- Provider and decorator log lines emitted during concurrent review execution
  should include `get_log_prefix()` so warnings remain attributable to a patch
  and stage.

## Session Runner Final Turn

- On the final turn `SessionRunner` sends no tools and ignores any tool call the
  model makes. The copy of that answer pushed to `history` must have its
  `tool_calls` removed (`reply_for_history`), with `IGNORED_TOOL_CALLS_NOTE` as
  its content when it has no text; `log_history` keeps the original. A
  `tool_use` without a `tool_result` makes Claude and OpenAI reject the next
  request, and an assistant message with no content is rejected by Claude and
  fails to build in Bedrock, so either mistake turns a validation retry on the
  final turn into a provider error.
- The final turn is sticky: `final_turn: Option<FinalTurn>` is set the first
  time `turns == max_turns` and never cleared, so every later request,
  validation, transient and recitation retries included, goes out without
  tools. `announce_final_turn` pushes `TURN_BUDGET_PROMPT` to `history` and
  `log_history` once, at that moment, and only when `max_turns > 1`. Retries
  give their turn back and re-enter the final turn; a diff that recomputes the
  state from the turn counter or clears `final_turn` stacks one more budget
  prompt per rejected answer.

## Cut-Off Answers

- A response with `truncated` set is billed (its usage counts) and logged to
  `log_history` only; it never enters `history`, so the model never sees a
  half-written tool call. `retry_truncated` gives the turn back and asks
  again with `OUTPUT_TRUNCATED_FEEDBACK`, or once with
  `OUTPUT_TRUNCATED_REASONING_FEEDBACK` when nothing was written. The count is
  per turn (`TurnTruncations`), bounded by `max_provider_error_retries`, and
  reset by any accepted answer.
- When the runner gives up, the error's root cause is the typed
  `OutputTruncated`, which classifies as Fatal, so local review does not rerun
  the patch (`is_non_retryable_review_error`): the output limit has not moved. Keep the
  `SessionFailure` as context, not as the root, or the rerun comes back.
- A provider that hits its output cap must set `truncated`. Left `false`, the
  session hands a half-written verdict to validation.

## Token Budgeting and Subprocess Providers

- Sashiko deliberately uses the `TokenBudget::BYTES_PER_TOKEN` byte heuristic
  rather than external tokenizer crates (`tiktoken` must not be added to
  `Cargo.toml`). Do not flag the byte-per-token heuristic as inaccurate unless a
  change breaks UTF-8 char-boundary safety or overflows the byte budget.
- Subprocess CLI providers (`claude_cli`, `codex_cli`, `gemini` proxy/ACP,
  `copilot_cli`, `devin_cli`, `kiro_cli`, `goose_cli`) must:
  - configure `.kill_on_drop(true)` on spawned child processes;
  - pass large prompts via `stdin` rather than command-line `argv`;
  - pin non-interactive / completion-only environment flags *after* applying
    user-supplied environment maps, and redirect tool state directories out of
    `$HOME`.
