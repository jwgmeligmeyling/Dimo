---
name: dimo-plugin-development
description: >
  Create, validate, test, link, and package Dimo product plugins against the current Host's v4 contract.
  Covers README summary, contents, config.json, integrations, Worker/App/MCP/Skill,
  Host UI slots, structural-surface Federation, provider import, editable file tabs, stdio entries,
  candidate activation, run dev HMR, .vxp, and marketplace publishing.
  Use when the user runs /create-skill, /create-plugin, /dimo-plugin, or asks to
  develop/create/write/debug a Dimo plugin, .dimo-plugin/plugin.json, @dimoai/plugin-sdk,
  the dimo-plugin CLI, dimo plugin add --dev, dimo plugin run dev, dimo plugin publish,
  host-chrome, panel, kanban-view, provider-import, linked install.
---

# Dimo plugin development

Build a **product package users can install**, written against **the SDK and CLI that ship with the Host running on this machine**. App, Agent, Host, and Runtime are integration targets within one product package.

The completion criteria are in "Completion gate" at the end. If any step fails, stop at that step, handle it using "Troubleshooting", and then continue. The references next to this Skill and the local SDK types are authoritative for contract details.

## 0. Locate the local contract

Try in order and stop at the first success:

1. The current workspace root contains both `CONTEXT.md` and `packages/plugin-sdk`: this is the Dimo source tree.
   - Run `python3 .agents/skills/dimo-plugin-development/scripts/locate_toolchain.py`
   - Read every file listed under `required` in the output; if `missing` is not empty, fill those in first.
   - Author CLI: `node packages/plugin-cli/dist/cli.js` (called `dimo-plugin` below).
   - Product CLI: `npx-cli` in the repository (`dimo plugin …` below).
2. Otherwise run `dimo-plugin toolchain`. Read the printed `cli`, `js`, `python`, `rust`, and `templates`. The current Host version is `0.1.3`.
3. Otherwise use the `dimo-plugin` in the same directory as the Host executable.

Then read:

- [references/contract.md](references/contract.md) — directories, manifest, the two App protocols (2.0 and 1.0), integrations
- [references/templates.md](references/templates.md) — what `init` actually writes
- [references/runtime.md](references/runtime.md) — Worker / App / stdio / `host.call` / tests
- [references/link.md](references/link.md) — linking to the running Host and publishing

Use only the public SDKs: `@dimoai/plugin-sdk` and its `/worker`, `/app`, `/testing`, `/protocol`, and `/stdio`; Python `dimo_plugin`; Rust `dimo-plugin-sdk`. For a capability the public SDK cannot express, first add a generic capability and SDK export to the Host, then use it in the plugin. Plugin source depends only on the public SDK.

Official and third-party plugins use the same contribution points and toolchain. Develop plugins only against Host contribution points. `dependencies.kind` allows only `runtime`. To reuse someone else's plugin, copy its source and package it under a new Publisher + Plugin ID.

## 1. Confirm the product boundary

Before you start, confirm each item with the user and write down the answers:

1. Product display name.
2. One-sentence `summary` (plain text, at most 200 Unicode characters).
3. `publisher` and `id` (`id`: `^[a-z0-9][a-z0-9._-]{1,62}$`; `publisher`: `^[a-z0-9][a-z0-9._-]{0,62}$`).
4. What the user can do once the plugin is enabled.
5. The kinds of integration needed (see [templates.md](references/templates.md) and [contract.md](references/contract.md)).
6. Absolute path of the development directory. By default, create an `<id>` directory next to the current workspace.

When the user has not named a template: `skill` to project knowledge only; `mcp` for a managed MCP only; `hooks` for a Hook only; `host-service` for a periodic task only; `file-tab` for a read-only `.txt` preview plus a detail panel; `editor-tab` for an editable UTF-8 file tab; `host-chrome` for the six Host UI slots; `provider-import` for provider import; `panel` for a workspace panel; `kanban-view` for a Kanban view; `full` for Worker+App+Workflow. Reference implementations: Office (preview + Runtime), Workflow Creator (`artifact.editor`), Host chrome sample, Host surface sample, Environment provider import, Remote SSH.

## 2. Initialize

```text
dimo-plugin init <dir> --publisher <publisher> --template <template>
```

`init` writes the manifest, README, `config.json`, content index, and tests, and runs `build` immediately. The default template is `full`. Node / TS / file-tab / editor-tab / full / host-service / host-chrome / provider-import / panel / kanban-view already include the `runStdioPluginWorker` entry; keep that call.

Then, right away:

1. Change `summary` in the README frontmatter to the sentence recorded in step 1.
2. Change `id` and `name` in `plugin.json`.
3. Confirm that `apiVersion` is `"2.0"` and `engines` is `{ "dimo": ">=0.1.3 <1.0.0", "pluginSdk": "^2.0.0" }`.
4. Confirm that a Node package's `runtime/main.mjs` calls `runStdioPluginWorker` and that tests import from the definition module.

## 3. Assemble the product package

Check the directories and manifest against [contract.md](references/contract.md). Declare only integrations that are really implemented on stable surfaces. Minimum requirement: at least one integration the Host recognizes. A Skill is optional.

Fixed conventions:

- `readme` = `README.md`; `content.root` = `contents`; configuration file = root `config.json` (`plugin.json` declares only `"config": { "schema": ... }`).
- Worker: `runtime` is `node` | `python` | `native` and `protocol` is `"1.1"`. Use the fields `runtime` and `protocol`.
- The App entry supports two protocols:
  - `protocol: "2.0"` (in-Host / federated-module App): `{ "entry": "app/main.js", "protocol": "2.0" }`, used with `defineDimoPlugin((ctx) => ...)` and only the namespaced APIs (`ctx.ui.*`, `ctx.hooks.*`, `ctx.services.*`, `ctx.host.*`).
  - `protocol: "1.0"` (standalone HTML Surface App): `{ "root": "dist/app", "document": "index.html", "protocol": "1.0" }`, used with `definePluginApp(({ root, bridge, signal }) => ...)`.
- `items[].path` in `.dimo-plugin/content.index.json` must be a real file under `contents/`.
- `dependencies` declares only `kind: "runtime"`, with a descriptor pointing to an existing file under `depends/`. Both the CLI `validate` and Host inspect reject `kind: "plugin"`.
- `permissions` may be omitted. Installing or enabling means Full Trust.
- The stable values of `app.surface.slot` are `plugin.detail.panel` and `artifact.editor`. Timeline cards and settings sections are composed from `app.timeline.card` / `app.settings.section`.
- Take `icon` from the names in `@dimo/plugin-contract/catalog/icons`.

Put the user documentation in the README body: requirements, offline and network behavior, troubleshooting, third-party licenses, and what happens to configuration after uninstall. Write persistent settings only to `config.json` and describe them in `config.schema`.

Official packages to compare with: `dimo.office`, `dimo.workflow-creator`, `dimo.session-enhance`, `dimo-plugin-computer-use`. Compare their public manifests and contribution points; copy the shape of the contract, not the internal implementation.

## 4. Implement the executable entries

See [runtime.md](references/runtime.md) for details.

**Node Worker** (`node-worker` / `ts-worker` / `full` / `file-tab` / `editor-tab` / `host-service` / `host-chrome` / `provider-import` / `panel` / `kanban-view`): the Host runs `node --max-old-space-size=128 dist/worker.mjs`. That file must enter the protocol 1.1 loop at top level. `definePluginWorker` lives in `runtime/worker.mjs`, and `runtime/main.mjs` calls `runStdioPluginWorker`. `dimo-plugin build` bundles `runtime/main.mjs` → `dist/worker.mjs`.

**Python Worker**: `runtime/worker.py` already contains `run_stdio_plugin_worker`. `requires-python = ">=3.12"`. The Host-managed interpreter is CPython 3.12.11.

**native Worker**: `entrypoints.worker.path` must point to a **compiled binary**. Compile on the same OS/CPU as the Host, put the artifact in `dist/`, then change the path in the manifest. `dimo-plugin build` compiles JS Workers and managed MCP sources. The author provides the Rust binary.

**App (two protocols)**:
- `protocol: "2.0"` (in-Host / federated-module App): export `defineDimoPlugin((ctx) => ...)` from `app/main.js`, and use `ctx.ui.*`, `ctx.hooks.*`, `ctx.services.*`, and `ctx.host.*` to register same-tree UI components, Hooks, and IoC services and to call Host capabilities.
- `protocol: "1.0"` (standalone HTML Surface App): use `definePluginApp(({ root, bridge, signal }) => ...)`. Call `bridge.ready()` once the first screen is mounted. For editable files use `bridge.artifact.readText()` / `writeText(content, expectedRevision)`. The conflict code is `artifact_revision_conflict`. For an iframe surface, `app.surface.slot` is `plugin.detail.panel` or `artifact.editor`, `appEntrypoint` is `app`, and `handler` is `surface.createSession`.

**Structural surfaces**: `app.panel` / `app.tab` / `app.kanban.view` / `app.settings.page` use a Federation remote by default. `mount(root, environment)` reaches this plugin's Worker through `environment.invoke`. The `panel` / `kanban-view` templates already include a Vite project.

**Managed MCP**: `managedRuntime.protocolRevision` in the resource JSON must be `2026-07-28`. There are two kinds of entry: in-package `source` + `entrypoint` (the CLI compiles source), or `kind: "hostFamilyBinary"` plus `binaryId`. The default binding is `all-compatible-agents`. Official product surfaces include `session`, `delegation`, `pulse`, `workflow`, `bot-coordinator`, `bot-worker`, and `superagent`.

Handler ids must match `^[a-z][A-Za-z0-9]*(?:[.-][a-z][A-Za-z0-9]*)*$`. Valid: `hello`, `surface.createSession`, `office-preview`. Invalid: `Hello`, `save.XML`, `task.1`.

## 5. Test

Cover the applicable paths in `test/*.test.mjs`:

- Declarative: read the real `.dimo-plugin/plugin.json`, `README.md`, and `.dimo-plugin/content.index.json` directly, and check the summary, schema, index, and integration references.
- In-Host App (`protocol: "2.0"`): use `createPluginTestHarness` to check activation, UI slot/command/Hook registration, `hostCalls`, and that nothing remains after `dispose()`.
- Worker: registration, invoke, undeclared handler, and dispose with `createWorkerHarness`.
- generation: `createGenerationHarness` rolls back when a required handler is missing.
- Standalone HTML Surface App / file tab (`protocol: "1.0"`): read, write, revision conflict, and revoke with `createAppHarness`.

Worker tests import from the **definition module** (`runtime/worker.mjs`). `dist/worker.mjs` starts the protocol loop on import. Tests for non-Worker plugins read the real `.dimo-plugin/plugin.json` directly for contract checks; there is no need to turn `plugin.json` into a static fixture export.

## 6. Validate locally

In the plugin root:

```text
dimo-plugin build
dimo-plugin validate
dimo-plugin test
```

`build` validates the manifest and compiles `runtime/main.mjs` → `dist/worker.mjs` (as well as the App, Federation remotes, and `managedRuntime.source`). Only `pack` writes `.dimo-plugin/package.lock.json`. The harness covers the in-process contract.

## 7. Link to the running Host

Follow [link.md](references/link.md). Product entry:

```text
dimo plugin run server --http://127.0.0.1:17891 --token <token>
dimo plugin add --dev . -y
dimo plugin run dev
```

`add --dev` only links. `run dev` handles build, watching, and Federation HMR. `run server` writes the URL and token to `~/.dimo/pluginrc`. Without `--detach`, `add --dev` streams the plugin Worker's stderr to the current terminal. When the Host is not running, the link is written to `~/.dimo/imports/links.jsonl` and imported the next time Desktop or Server starts. Leave the Host token out of anything shown to the user or written in the conversation.

If `dimo-plugin install --link` / `dev` are still implemented, they are aliases for the same Host import. Prefer `add --dev` plus `run dev`.

After linking: enable the package under development in "Settings → Plugins" (if it is not enabled yet), walk through the user path of each declared integration once, then run `dimo plugin list` or `dimo-plugin doctor .`. To exercise the real install path, run `dimo plugin test --host`.

UI and Provider contributions appear on enable and are withdrawn on disable. Agent-side Skill / MCP contributions reach sessions opened or rebound afterwards.

## 8. Package and distribute

```text
dimo-plugin pack [--output file.vxp]
```

Or `dimo plugin pack [dir] [--output file.vxp]`. It prints `sha256:`. The release contains the README, initial config values, contents, depends, dist, and `.dimo-plugin`. It omits `runtime/`, `src/`, `test/`, `package.json`, source maps, `.git`, and `node_modules`.

Local install:

```text
dimo plugin add --profile file.vxp -y
```

Git source: `dimo plugin add --web <git>#tag -y`. Marketplace page: `dimo plugin add --web https://dimo-ai.com/marketplace/<owner>/<name> -y`.

When the user explicitly asks to list the plugin:

```text
dimo plugin publish . --owner <marketplace-username> --password <password> [--show-tree]
dimo plugin publish --web <github-owner/repo[#tag]> --owner <marketplace-username> --password <password>
```

The GitHub owner must match the marketplace username. Uploaded packages hide their package structure by default. A package does not appear in the Catalog until it passes review. Do not publish to the marketplace unless the user asks.

## Completion gate

- Only public SDKs are imported.
- Every integration is consistent across the manifest, SDK types, CLI `validate`, Host inspect, and the UI.
- With a Worker: handlers are registered; a Node package's `dist/worker.mjs` contains the stdio loop; a native path is a compiled binary.
- `build` / `validate` / `test` / `pack` pass.
- After linking or importing, the user path works on the real Host. For file tabs, previews, Runtime, structural surfaces, and MCP injection, the Host is authoritative.
- The README states requirements, offline and network behavior, troubleshooting, licenses, and what happens to configuration after uninstall.
- UI and Provider contributions appear on enable and are withdrawn on disable; old sessions keep the Agent tool list from when they were created; newly opened or rebound sessions get the new list.

## Troubleshooting

| Symptom | What to do |
| --- | --- |
| `worker_entrypoint_invalid` | Add `runtime` and `protocol: "1.1"`; remove `format` |
| `handler_id_invalid` | Change the id to match the regular expression in step 4 |
| `file_opener_target_invalid` | Exactly one published `previewProvider`, or one surface with `slot=artifact.editor` |
| `app_surface_invalid` | `slot` is `plugin.detail.panel` or `artifact.editor`; `handler` is `surface.createSession` |
| `app_panel_invalid` | `defaultPosition` is `left` or `center`; `remote.name` and `remote.entry` are filled in |
| `readme_summary_invalid` | A separate `summary` in the frontmatter, single line, at most 200 characters |
| `managed_mcp_invalid` | `protocolRevision` is `2026-07-28`; hostFamilyBinary or an in-package entrypoint |
| Worker process exits immediately | `runtime/main.mjs` calls `runStdioPluginWorker` |
