---
name: dimo-session-enhance
description: Use the Dimo session tools to ask the user questions, read live feedback, look up a mentioned session, or control this session and its child sessions.
---

# Session Enhance

These tools are provided by the Dimo Host. They appear in the tool list only when the plugin is enabled, the matching switch is on, and the current session has finished delivery. If a tool is missing, do not pretend to call it.

## Ask the user

Use `ask_user_question` when a genuine user decision is blocking you. The call blocks until the user answers or skips. In a Bot Coordinator or GroupSpace session, the question appears in the corresponding conversation or task card; otherwise it appears above the session input box.

Good for: choosing between approaches, confirming an irreversible action, having the user pick one of a few concrete options.
Not for: confirming facts already stated in the context, reporting progress, or handing a long draft back so the user can "check whether it looks right".

Ask 1–4 questions per call, each with 2–4 options. Do not add Other yourself; the Host provides it. Put the recommended option first and append ` (Recommended)` to its label. If the user skips, continue with a reasonable default.

## Live feedback

Call `check_user_feedback` before you start work and after each phase. The user may have left a mid-run note through live feedback in the Composer.

- New note: adjust to it; do not act as if you had not seen it.
- No new note: keep working; do not idle waiting for one.
- Do not use it in place of `ask_user_question`. Feedback is written on the user's own initiative; a question is you interrupting them.

## Look up another session

When the user names another conversation with `[title](dimo://conversation/<uuid>)`, you must call `get_session_info`. Pass the UUID from the link as `conversation_id`. It is read-only. When nothing is found it returns `found: false`, which is not an error. Do not modify that session based on the result, and do not scan history the user did not name.

`max_messages` defaults to 20; pass `0` for metadata only.

## Session control

`send_session_input`, `cancel_session_turn`, and `wait_for_session` act only on this session or its descendants.

- To add input to a child session, use `send_session_input`.
- To stop a turn in flight, use `cancel_session_turn`.
- To wait for a descendant to finish, use `wait_for_session`.

Do not send control instructions to unrelated sessions, finished sessions, or sessions the user has not authorized. Cancelling does not delete history.

## On failure

If a tool reports that the plugin is not enabled or its switch is off, do not route through another MCP to imitate the same capability. Tell the user to turn on the matching item in "Plugins → Session Enhance", then open a new session or rebind this one.
