# Codex token fixtures

Synthétique, d'après un échantillon réel mince (3 tours observés, Codex 0.169.0).
Synthetic, modelled on a thin real sample (3 observed turns, Codex 0.169.0).

Everything is invented: model names (`model-alpha`, `model-beta`), ids, token counts. No conversation content, no real identifier, no personal path. All dates are 2026-01-15 UTC. Tests copy these files into a temporary `sessions/2026/01/15/` tree.

| File | Covers |
|---|---|
| `synthetic_from_thin_real_sample_duplicate_record.jsonl` | `token_usage_record` duplicates (root type and `payload.type`) next to the `token_count` of the same turn: never counted. |
| `synthetic_from_thin_real_sample_model_switch.jsonl` | Two `turn_context` with different models in one session. |
| `synthetic_from_thin_real_sample_window_cut.jsonl` | Events before, at the start, inside, at the end (excluded) and after a window 10:00 to 15:00. |
| `synthetic_from_thin_real_sample_tolerant.jsonl` | Null `info`, missing fields (no `total_token_usage`), non-JSON line, missing and unreadable timestamps, `info` without `last_token_usage`, truncated last line without `\n`. |
| `synthetic_from_thin_real_sample_overlap_a.jsonl`, `..._overlap_b.jsonl` | Two files overlapping: the second copies the events of the first (same timestamps and cumulative totals) and adds one. |
| `synthetic_from_thin_real_sample_no_context.jsonl` | No `turn_context`: unknown model. |
