---
name: dimo-browser
description: Drive Dimo's built-in Browser via the native `dimo browser` CLI (22 operations: `tabs`, `open`, `navigate`, `close`, `snapshot`, `console`, `screenshot`, `prefer`, `click`, `hover`, `type`, `press`, `select`, `eval`, `upload`, `dialog`, `wait`, `storage`, `cookie`, `pdf`, `profile`, `annotations`) and `dimo secret offer`. Use when the user wants to open, inspect, automate, upload files, handle dialogs, manage cookies/storage/profiles, export PDFs, or screenshot in-app browser tabs—not the system browser.
---

# Dimo Built-in Browser

Use this Skill whenever the user wants to look at or operate a **web page inside Dimo**, not an external OS browser.

Dimo's built-in browser is driven natively via `dimo browser <subcommand> --json` with no plugin installation required (run `dimo skills get browser` for a concise flag sheet). If a command returns `browser_tools_disabled`, ask the user to enable **Settings → Browser → Agent browser control**. Do not invent a fallback that opens the OS browser.

## What the built-in browser is

Dimo Browser is a native dock tab next to the editor. Each dock tab is one page (`tabId`). Cookies and sessions stay in the configured browser profile. The user can also open tabs from the right rail or the `+` menu, and configure all browser behavior under **Settings → Browser**.

You do **not** control the address bar UI. You run `dimo browser` commands with `--json`. New tabs opened with `dimo browser open` appear in the workspace dock.

## Default share (grant)

New tabs default to **control** (Read and act): you may list, snapshot, read console, screenshot, click, hover, type, press keys, select options, and run JavaScript (when enabled).

Grant is a standing setting on that tab. Same-site loads and cross-site navigations keep it. It becomes empty only when:

1. Browser setting **Default share level for new tabs** is `none`, or
2. The user picked **Stop sharing** on the tab chrome.

Levels:

| UI | `grant.level` | You may run |
| --- | --- | --- |
| Stop sharing / empty | missing / `none` | `dimo browser tabs` only (title, URL, `tabId`) |
| Read | `read` | `snapshot`, `console`, `screenshot`, `wait`, `storage ... get`, `cookie list\|get`, `pdf`, `annotations` |
| Read and act | `control` | all read commands + `prefer`, `click`, `hover`, `type`, `press`, `select`, `upload`, `dialog`, `storage ... set\|clear`, `cookie set\|clear`, `eval` (if enabled) |

If a command returns `browser_grant_required`, tell the user to share that tab from the address-bar chip. If it returns `browser_control_required`, they shared read-only; ask them to switch to Read and act.

Do not tell the user to paste cookies, passwords, or DevTools protocol endpoints. For sensitive credentials, emit an async masked Vault card via `dimo secret offer --key <field_id> --label "<label>" --reason "<reason>" --json` and pass the returned opaque `secretRef` to `dimo browser type ... --secret-ref <sec_...>`.

## Commands

Always pass `--json`. Note: `--tab <id>` is optional on read/act commands when only **one** built-in browser tab is open; when multiple tabs are open, pass `--tab <id>` explicitly.

### `dimo browser tabs --json`

Returns every built-in tab: `tabId`, `url`, `title`, `loading`, `origin`, `grant`, `profileId`.

Always list first when the user says "current page", "this tab", or "all tabs", unless they just gave you a `tabId` in this turn.

### `dimo browser open <url> [--profile <id>] [--no-wait] --json`

Opens a **new** dock tab (`http` or `https` only), waits for initial page load to settle (unless `--no-wait`), and returns the tab object including `tabId` and `grant`.

### `dimo browser navigate <url> [--tab <id>] [--no-wait] --json`

Points an **existing** tab at a new address and waits for load to settle. Prefer this over opening another tab when the user says "go to", "open in this tab", or "navigate".

### `dimo browser close [<tab_id>] --json`

Closes that dock tab. Confirm if the user did not clearly ask to close it.

### `dimo browser snapshot [--tab <id>] [--max-chars <n>] --json`

Reads the page as an ARIA tree. Returns `generation`, `url`, `title`, `viewport`, `snapshot`, `refsCount`, `truncated`.

- Refs look like `e1`, `e2`. They are valid **only until the next snapshot** on that tab (or a navigation).
- `generation` (4-part token `<incarnation>.<navEpoch>.<snapSeq>.<nonce>`) is required for subsequent actions (`click`, `hover`, `type`, `press`, `select`) and ref-cropped `screenshot`. Copy it exactly; do not invent one.
- Requires at least **read** grant.

### `dimo browser console [--tab <id>] [--since <cursor>] [--min-level debug|log|info|warn|error] [--limit <n>] --json`

Reads console messages (`console.log/info/warn/error/debug`), uncaught `error` events, and `unhandledrejection` events recorded on the tab since the last navigation. Pass `nextSeq` from the previous response as `--since` to tail only newer messages. Requires at least **read** grant.

### `dimo browser screenshot [--tab <id>] [--ref <eN> --generation <g>] [--max-width 1280] [--format png|jpeg] [--over-ms <ms> --every-ms <ms>] [--reduced-motion] [--color-scheme light|dark|no-preference] [--out <path>] --json`

Captures the visible viewport of a shared tab, or scrolls `--ref` into view and crops to its bounding box when both `--generation` and `--ref` are provided. Requires at least **read** grant.

- **Contact-sheet burst mode (`--over-ms` + `--every-ms`)**: Pass `--over-ms` (up to `10000` ms) and `--every-ms` (minimum `50` ms) to sample frames across a time window and composite them into a single grid contact sheet.
- **Deterministic snapshot (`--reduced-motion` / `--color-scheme`)**: Pass `--reduced-motion` to disable CSS transitions/animations before capturing, or `--color-scheme dark|light` to verify theme states deterministically.

### `dimo browser prefer [<tab_id>] [--tab <id>] [--reduced-motion] [--color-scheme light|dark|no-preference] [--no-settle] --json`

Applies deterministic rendering preferences (`prefers-reduced-motion`, `prefers-color-scheme`) on a shared tab and waits two animation frames to settle (unless `--no-settle`). Requires **control** grant.

### `dimo browser click <ref> --generation <g> [--tab <id>] [--button left|middle|right] [--double-click] --json`

Scrolls the element into view and clicks the ref from the **latest** snapshot. Requires **control** grant. After a click that changes the page, run `dimo browser snapshot` again before the next action.

### `dimo browser hover <ref> --generation <g> [--tab <id>] --json`

Scrolls the element into view and dispatches pointer/mouse hover events on the ref. Requires **control** grant.

### `dimo browser type <ref> [<text>] --generation <g> [--text <t|@file>] [--secret-ref <sec_...>] [--submit] [--tab <id>] --json`

Types text (or an opaque `--secret-ref` resolved out-of-band by Dimo Host) into the snapshot ref (inputs, textareas, contenteditable). Use `--text @file` or `-` for multiline input, and pass `--submit` to press Enter / submit the form immediately after typing. Never pass plaintext secrets in `--text`. Requires **control** grant.

### `dimo browser press <key> --generation <g> [--ref <eN>] [--tab <id>] --json`

Sends a keyboard key (`Enter`, `Escape`, `Tab`, `ArrowDown`, etc.) to `--ref` (if provided) or the currently focused element. Requires **control** grant.

### `dimo browser select <ref> <value> --generation <g> [--tab <id>] --json`

Selects an `<option>` by value or visible label on a `<select>` snapshot ref. Requires **control** grant.

### `dimo browser eval <js|@file> [--expect-url <prefix>] [--tab <id>] --json`

Runs JavaScript in the page (accepts inline JS, `@path/to/script.js`, or `-` stdin). Depending on the user's **Settings → Browser → JavaScript approval mode** setting (`ask` vs `silent`), the Host either prompts the user to approve the snippet or runs it directly on control-shared tabs. Use only when structured commands (`snapshot`, `click`, `type`, `select`) cannot do the job.

### Extended CLI-Native Browser Operations

All mutating commands (`click`, `type`, `press`, `select`, `eval`, `upload`) also accept `--expect-url <prefix>` as a navigation anti-drift guard (fails cleanly if the tab navigated away), and `type` also accepts `--value-stdin` to read text from stdin without exposing it in process `argv`.

- **`dimo browser upload --ref <eN> --files <p1,p2,...> [--generation <g>] [--expect-url <prefix>] [--tab <id>] --json`** — Attach local file(s) to an `<input type="file">` element (requires **control** grant).
- **`dimo browser dialog accept|dismiss [--text <prompt-reply>] [--tab <id>] --json`** — Configure handling for page `alert`/`confirm`/`prompt` dialogs (requires **control** grant).
- **`dimo browser wait [--selector <css>] [--text <substr>] [--url <pattern>] [--idle] [--timeout <ms>] [--tab <id>] --json`** — Wait for a DOM selector, visible text, URL match, or network/frame idle before the next step (requires **read** grant).
- **`dimo browser storage local|session get|set|clear [--key <k>] [--value <v|@file|->] [--tab <id>] --json`** — Inspect or mutate `localStorage` / `sessionStorage` (`get`: **read**; `set`/`clear`: **control**).
- **`dimo browser cookie list|get|set|clear [--domain <d>] [--name <n>] [--value <v>] [--url <u>] [--tab <id>] --json`** — Read or update accessible page cookies (`list`/`get`: **read**; `set`/`clear`: **control**).
- **`dimo browser pdf [--out <path>] [--tab <id>] --json`** — Export the shared tab to a PDF file (or base64 JSON when `--out` is omitted; requires **read** grant).
- **`dimo browser profile list|create|set|delete [--name <id>] [--tab <id>] --json`** — Manage isolated browser cookie/storage profiles and persist settings.
- **`dimo browser annotations [--tab <id>] --json`** — Read user or page annotations (`[data-dimo-annotation]` / `window.__dimoAnnotations`) on the shared tab (requires **read** grant).

## Playbooks

### Read the current page

1. `dimo browser tabs --json`
2. Choose `tabId`
3. If `grant` is empty, stop and ask the user to share the tab
4. `dimo browser snapshot --tab <tabId> --json`
5. Answer from the tree; quote visible text, do not fabricate unseen content

### Open a site and summarize

1. `dimo browser open https://... --json` (automatically waits for initial load)
2. `dimo browser snapshot --tab <tabId> --json`
3. Summarize

## Errors

| Signal | What you do |
| --- | --- |
| `browser_tools_disabled` | Ask the user to turn on Enable Agent browser control in **Settings → Browser**. |
| `browser_unavailable` | Dimo is running in headless mode without a desktop browser surface; inform the user. |
| `browser_grant_required` | Ask the user to share the tab (chip next to the URL). |
| `browser_control_required` | Ask the user to switch the chip to Read and act. |
| `browser_no_such_tab` | Run `dimo browser tabs --json` again; the tab was closed. |
| `browser_bad_address` / `browser_blocked_by_policy` | Only http(s) allowed and must not match a Block rule in **Settings → Browser → Site rules**. |
| `browser_eval_disabled` | Ask the user to enable Allow page JavaScript execution in **Settings → Browser**. |
| `browser_stale_ref` / stale generation | Run `dimo browser snapshot --json` again, then retry the action with the new generation and ref. |
| Action returned `ok: false` | Snapshot; the control may be disabled, hidden, or inside a closed menu. Do not loop the same ref. |

## Config the user can change

**Settings → Browser**:

- **Basic settings / Default link opener** (`defaultTarget`): Built-in browser or Default browser.
- **Site rules** (`hostRules`): host/port pattern rules (`builtin`, `system`, `block`) that override the default opener.
- **Agent browser control** (`toolsEnabled`, `defaultGrant`, `evalEnabled`, `evalApproval`).
- **Basic settings** (`devtools`, `suspendBackgroundTabs`, `signInUserAgent`).
- **Browser profiles & data isolation** (`profiles`, `newTabProfile`): isolated cookie/storage profiles.
