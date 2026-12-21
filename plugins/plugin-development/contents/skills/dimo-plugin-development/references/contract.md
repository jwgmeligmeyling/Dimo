# Product package contract

Checked against Host 0.1.3, Worker protocol 1.1, and SDK 2.0. The local `packages/plugin-sdk/src/manifest.ts` (or the `js` path printed by `dimo-plugin toolchain`) and the CLI `validate` are authoritative for fields.

## Directories

```text
my-plugin/
├─ .dimo-plugin/plugin.json
├─ .dimo-plugin/content.index.json
├─ .dimo-plugin/package.lock.json    # written by pack
├─ README.md                          # frontmatter.summary is required
├─ config.json                        # single source of truth for configuration
├─ contents/                          # Skill / MCP / Hook / Workflow / other
├─ depends/                           # only when referenced by dependencies
├─ app/                               # in-Host / federated-module App entry (protocol: "2.0", e.g. app/main.js)
├─ runtime/                           # Worker / standalone Surface App source, not included in .vxp
├─ src/                               # Federation panel source (panel / kanban-view)
└─ dist/                              # build output
```

Paths are relative to the package root and use `/`. Absolute paths, `..`, and symlinks are rejected.

`dimo-plugin build`: validates the summary, schema, index, integrations, and dependencies; compiles `runtime/main.mjs` → `dist/worker.mjs`; compiles the App, Federation remotes, and `managedRuntime.source`.

`dimo-plugin pack`: writes `package.lock.json` and `signature.json`; the `.vxp` contains the README, initial config values, contents, depends, dist, and `.dimo-plugin`. It excludes `runtime/`, `src/`, `test/`, `package.json`, and source maps.

## plugin.json

- `manifestVersion` is always `4`, `apiVersion` is always `"2.0"` (older `"1.0"` packages can still be read), and `readme` is always `"README.md"`.
- Write `engines.dimo` as `>=0.1.3 <1.0.0` and `engines.pluginSdk` as `^2.0.0`.
- `config` contains only `"schema"` (`{ "schema": { "type": "object", ... } }`). Do not write the deprecated `"file": "config.json"`; actual values always live in the root `config.json`.
- Worker: `path`, `runtime` (`node`|`python`|`native`), `protocol` `"1.1"`, and optionally `maxFrameMiB` (default `32`, range `1..128`), `sharedWorker`, and `isolation`. Omit the deprecated `format`.
- The App (`entrypoints.app`) supports two protocols:
  - **`protocol: "2.0"` (in-Host / federated-module App)**: `{ "entry": "app/main.js", "protocol": "2.0", "styles"?: "style.css" }`, used with `defineDimoPlugin((ctx) => ...)` to render directly in the Host React tree and call `ctx.ui.*`, `ctx.hooks.*`, `ctx.services.*`, and `ctx.host.*`.
  - **`protocol: "1.0"` (standalone HTML Surface App)**: `{ "root": "dist/app", "document": "index.html", "protocol": "1.0" }`, used with `definePluginApp(({ root, bridge, signal }) => ...)` to mount a standalone HTML Surface (such as `plugin.detail.panel` and `artifact.editor`).
- The default v4 execution class is `full-trust`. The Host activates and runs plugins with Full Trust.
- `permissions` may be omitted; when present it is only compatibility metadata.
- `dependencies[].kind` can only be `runtime`; `descriptor` points to a real file under `depends/`. Both the CLI `validate` and Host inspect reject `kind: "plugin"`.

## Content index

```json
{
  "schemaVersion": 1,
  "items": [
    {
      "path": "contents/skills/hello/SKILL.md",
      "kind": "skill",
      "title": "Hello"
    }
  ]
}
```

`items[].path` must be an existing file under `contents/`. The `resource` of a Skill integration points to the skill directory (which contains `SKILL.md`); index items point to specific files.

## integrations

Each entry needs a stable `id` (`^[a-z][a-z0-9]*(?:[.-][a-z0-9]+)*$`) and a `kind` the Host recognizes. At least one entry is required. The runtime can bind only declared entries.

| kind | Purpose |
| --- | --- |
| `content.skill` | Projects `contents/skills/...` to compatible Agents. May set `targets` |
| `content.mcp` | Managed MCP. See the resource JSON below |
| `content.hook` | Hook resource; requires `event`. The manifest can be validated; the current Host has no static Markdown Hook runtime (for dynamic Turn Hooks use `ctx.hooks.beforeTurn` / `afterTurn` of `protocol: "2.0"`) |
| `workflow.binding` | Exposes `contents/workflows/.../workflow.json` to Composer / Automation |
| `file.opener` | Opens files by `extensions`, `fileNameSuffixes`, or `mediaTypes`. Exactly one `previewProvider` or exactly one `editorSurface` |
| `artifact.preview` | Broker-managed preview provider; may include `process.argv` |
| `app.surface` | Full Trust App. `slot` is `plugin.detail.panel` or `artifact.editor` |
| `app.command` | Command palette. `title`, `handler` |
| `app.toolbar` | Toolbar. Add-only |
| `app.status` | Status bar. Anything beyond three items goes to the overflow menu |
| `app.composer.slash` | Composer slash command. `prompt` is inserted into the input box |
| `app.timeline.card` | Timeline card. `handler` is `surface.createSession` |
| `app.settings.section` | Section embedded in the General settings page |
| `app.settings.page` | Full page in the settings sidebar |
| `app.tab` | Top-level tab in the center area |
| `app.panel` | Workspace Dockview panel. `defaultPosition` is `left` or `center` |
| `app.kanban.view` | One view page inside the Kanban tab |
| `app.composer.action` | Action that runs before Composer submits. Requires `handler` or `prompt` |
| `host.service` | Calls a Worker handler periodically in the background; `intervalSeconds` has a minimum of 5 and defaults to 30; at most 8 per package |
| `provider.model.importSource` | Import source for model providers |
| `provider.model.catalog` | Catalog of keyless preset templates for the new-provider form (static JSON `resource`) |
| `provider.remote.provisioner` | Remote Host provisioner. `provisionKind` marks the source |

The `init` templates cover the stable surfaces in the table above. Take `icon` from `@dimo/plugin-contract/catalog/icons`.

Each `fileNameSuffixes` entry of `file.opener` must start with `.` and contain only letters, digits, dots, hyphens, and underscores. For an editing surface, `app.surface.slot` must be `artifact.editor`, `appEntrypoint` is `app`, and `handler` is `surface.createSession`.

Structural surfaces may set `remote`: `name`, `entry` (usually `dist/remoteEntry.js`), and `module`.

`host.service` ticks at its interval once enabled; a tick is skipped while the previous one is still running.

Agent-side contributions are injected when a session is newly opened or rebound. UI and Provider contributions appear on enable and are withdrawn on disable.

## Managed MCP

`contents/mcps/*.json`:

```json
{
  "managedRuntime": {
    "source": "runtime/mcp.mjs",
    "entrypoint": "dist/mcp/hello.mjs",
    "protocolRevision": "2026-07-28",
    "defaultBinding": "all-compatible-agents"
  }
}
```

Or an official Host-family binary:

```json
{
  "managedRuntime": {
    "kind": "hostFamilyBinary",
    "binaryId": "dimo-mcp",
    "product": "session",
    "protocolRevision": "2026-07-28",
    "defaultBinding": "all-compatible-agents"
  }
}
```

`protocolRevision` must be `2026-07-28`. `defaultBinding` may only be omitted or set to `all-compatible-agents`. hostFamilyBinary must include `binaryId`. An in-package MCP must have a resolvable `entrypoint`; if `source` is present it must also exist, and `build` compiles it to `entrypoint`.

Official product surfaces: `session`, `delegation`, `pulse`, and `workflow` are all served through the Host-family `binaryId: "dimo-mcp"` (`Dimo-superagent-mcp`). Third-party packages use their own `entrypoint`.

A STDIO MCP that is already injected is usually not added to old sessions on the fly. After a binding change, tell the user to open a new session or rebind.

## Editable file tabs

1. `file.opener`: one of `extensions` / `fileNameSuffixes` / `mediaTypes`, plus `editorSurface`.
2. `app.surface`: `slot: artifact.editor`, `handler: surface.createSession`.
3. The Worker registers that handler.
4. App: `readText()` keeps the revision; `writeText(content, expectedRevision)`. The conflict code is `artifact_revision_conflict`.

The Host holds the canonical path. The App receives only the file name, the revision, and `bridge.artifact`. See `dimo.workflow-creator` for reference.

For read-only preview use `previewProvider` + `artifact.preview`; each opener declares only one target. See `dimo.office` for reference.

## Workflow resources

The JSON of a `workflow.binding` needs at least `label`. The `init` template also writes `entrypoints` and `handler`. Office additionally has `promptBlocks`, `requires`, and `artifactIntent`. The Host writes the integration `id` into the object. Permission and mode fields follow the Agent session.

## Runtime dependencies

`depends/runtimes/*.json` files are referenced explicitly by `dependencies`. The existence of the directory grants no right to execute. A lock is identified by id + version + target + digest. On enable, the Host must be able to lock and successfully probe it. See Office's `officecli` for reference: it declares `entrypoint`, per-platform distribution, `probe.argv`, and a version string.
