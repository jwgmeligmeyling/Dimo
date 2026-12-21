---
name: pulse-workflow-author
description: Dual-Primitive Pulse workflow graph composition and patching via `dimo workflow` and `dimo pulse` CLI. Use when authoring *.dimo-workflow.json graphs, mixing ephemeral Session and persistent Bot steps, adding BoundedLoop/WaitForEvent/UserGate/OutboxAction nodes, or patching workflow DAGs.
---

# Pulse Workflow Author

Compose and patch Dual-Primitive Pulse workflows (`*.dimo-workflow.json`) using `dimo workflow patch --json` and wire trigger rules with `dimo pulse rule-save --json` (pass JSON specs via `--file @<path>` or `--file -` stdin; run `dimo skills get workflow` / `dimo skills get pulse` for flag details). For single-target event rules without a multi-step DAG, use `pulse-automation-architect`.

## Composition Sequence

1. **Read or scaffold**: Run `dimo workflow read <path> --json` on an existing `*.dimo-workflow.json` to capture its `sha256:<hex>` `revision`, or start a new graph with `dimo workflow patch <path> --file @preset.json --json` using `op: "apply_preset"`.
2. **Assign primitives per step**: Partition work cleanly between `session` (ephemeral clean context + isolated worktree) and `bot` (persistent Bot Coordinator rooted at its Bot Home). Bound retries with `bounded_loop` (`maxIterations: 1..=50`) and async waits with `wait_for_event` (`timeoutSeconds >= 5`).
3. **Patch in one batch**: Run `dimo workflow patch <path> --file @ops.json --expected-revision <sha256:...> --json` with `operations` (`add_step`, `update_step`, `remove_step`, `connect_steps`, `disconnect_steps`). If `valid: false` (or exit code `2`), inspect all reported violations and fix them in the immediate next call.
4. **Publish & sync trigger**: Publish with `dimo workflow publish <path> --json`, verify sources with `dimo pulse catalog --json`, and save the matching `PulseRuleSpec` (`kind: "workflow"`, `workflowId`, `pinnedVersion`, plus `not_bot_actor` on external webhooks) via `dimo pulse rule-save --file @rule.json --json`.

## Dual-Primitive Split: `session` vs `bot`

| Primitive | Context & Workspace Contract | Use For | Required Fields |
| :--- | :--- | :--- | :--- |
| **`session`** | Fresh conversation every run; `workspaceIsolation: "isolated_worktree"` (default) \| `"project_root"` \| `"scratch"` | Parallel code edits, test runs, deterministic diffs free from cross-ticket history | `id`, `kind: "session"`, `agentId`, `prompt` |
| **`bot`** | Persistent Bot Coordinator (`memberId` = Bot ID) with guarded Bot Home memory and serialized `mailboxPolicy` (`fifo_serial` \| `coalesce_batch` \| `steer_active`) | Ticket triage, planning, cross-PR release ledgers, alert dedup, reviewer sign-off | `id`, `kind: "bot"`, `memberId`, `prompt` |

Converting a step between `"session"` and `"bot"` via `update_step` strips stale fields from the other primitive automatically.

## Orchestration Node Reference

| Step `kind` | Contract & Required Invariants |
| :--- | :--- |
| **`group_stage`** | Dispatches into a global `GroupSpace` (`spaceId` = Group ID) via `dispatchMode` (`specific_seat`, `mention_seats`, `moderator_triage`, `broadcast_log_only`) and `prompt`. |
| **`user_gate`** | Human attention gate via `interactionKind` (`approval` \| `ask_form` \| `notify`) and `title` (optional `body`, `schema`). |
| **`bounded_loop`** | Repeats `bodyStepIds` (non-empty, excluding self) until RFC 6901 `conditionPointer` (starts with `/`) is truthy or `maxIterations` (`1..=50`) hits. Pair non-trivial loops with `onExhaustedStepId` -> `user_gate`. |
| **`wait_for_event`** | Suspends until an event in `eventTypes` arrives on `threadKeyPointer` (starts with `/`), bounded by `timeoutSeconds >= 5` and optional `onTimeoutStepId`. |
| **`outbox_action`** | Durable side effect (`actionKind`: `reply_channel` \| `emit_event` \| `webhook_post` \| `issue_update`) rendered from `payloadTemplate`. |

## Five Canonical Presets (`apply_preset`)

Scaffold with `{ "op": "apply_preset", "preset": "<kind>", "params": { "agentId": "...", "memberId": "..." } }`:

1. **`direct_reflex`**: `execute_session` (`session`) -> `reply_outbox` (`outbox_action`).
2. **`superagent_router`**: `triage_bot` (`bot`, `fifo_serial`) -> `implement_session` (`session`, `isolated_worktree`, bound to `steps.triage_bot.output`) -> `reply_source` (`outbox_action`).
3. **`hybrid_pipeline`**: `plan_bot` (`bot`) -> `code_session` (`session`) -> `verify_bot` (`bot`) -> `review_loop` (`bounded_loop`, `/approved`, `maxIterations: 3`) -> `release_approval` (`user_gate`) -> `publish_outbox` (`outbox_action`).
4. **`event_saga`**: `prepare_session` (`session`) -> `await_ci_signal` (`wait_for_event`, `onTimeoutStepId: "sla_escalation_gate"`) -> `finalize_bot` (`bot`), with `sla_escalation_gate` (`user_gate`).
5. **`window_aggregator`**: `digest_bot` (`bot`, `coalesce_batch`) -> `notify_digest` (`user_gate`, `notify`).

## Canonical Examples (`examples/workflows/`)

Use them for structure only. Their titles, prompts, and `outputLanguage` are Chinese: write yours in the user's language.

- `github-ci-autofix.dimo-workflow.json` — GitHub CI failure -> isolated `session` fix -> PR/commit reply.
- `feishu-mention-triage.dimo-workflow.json` — Feishu `@mention` -> `bot` triage -> `session` check -> Feishu reply.
- `daily-repo-digest.dimo-workflow.json` — Weekday cron `30 9 * * 1-5` -> `bot` digest -> desktop `notify`.
- `pr-review-gate.dimo-workflow.json` — GitHub PR -> `bot` review -> `session` verification -> human `approval` -> PR comment.

## Graph Hygiene, Card Copy & CAS

- **Acyclic `dependsOn`**: Express loops exclusively via `bounded_loop.bodyStepIds`.
- **Explicit `inputBindings`**: Pass `bindingKey` and `bindingExpr` (e.g. `"steps.triage_bot.output"`) on `connect_steps`.
- **Human-first card copy**: Populate `[dimo-studio:v1]` titles and `outputDescription` fields in concise natural language (no raw `{{payload.*}}` or internal IDs).
- **Honor CAS `--expected-revision`**: On exit code `5` (`cas_revision_mismatch`), re-read via `dimo workflow read <path> --json` and reconcile before patching.
