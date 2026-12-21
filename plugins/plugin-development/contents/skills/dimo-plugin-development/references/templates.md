# What the init templates produce

```text
dimo-plugin init <dir> --publisher <id> --template <name>
```

`init` runs `build` immediately. The default is `full`. The available names match the `templates` array of `dimo-plugin toolchain`.

| Template | Manifest integrations | Source | What the author must complete |
| --- | --- | --- | --- |
| `skill` | `content.skill` | `contents/skills/hello/SKILL.md` | Edit the summary and the Skill body; the test validates the real `.dimo-plugin/plugin.json` directly |
| `mcp` | `content.mcp` | `contents/mcps/hello.json` + `runtime/mcp.mjs` | Implement the MCP process. `init` writes only a single ready JSON line |
| `hooks` | `content.hook` (`session.before_prompt`) | `contents/hooks/before-prompt.md` | Edit the Hook body (for runtime Turn interception, use `ctx.hooks.beforeTurn` of `protocol: "2.0"` instead) |
| `file-tab` | `file.opener`+`artifact.preview` for `.txt`, plus `plugin.detail.panel` | Node Worker definition + stdio entry, `runtime/app.mjs` | This is a read-only preview + detail panel |
| `editor-tab` | `file.opener.editorSurface` + `artifact.editor` for UTF-8 files | Node Worker definition + stdio entry, editable App | Implement `surface.createSession` and `bridge.artifact` |
| `full` | `workflow.binding` + the file-tab set | Node Worker definition + stdio entry, App, workflow JSON | Edit the product content |
| `ts-worker` | `workflow.binding` | Definition in `runtime/worker.ts`; `runtime/main.mjs` calls `runStdioPluginWorker` | Edit the handler |
| `node-worker` | `workflow.binding` | Definition in `runtime/worker.mjs`; `runtime/main.mjs` calls `runStdioPluginWorker` | Edit the handler |
| `python-worker` | `workflow.binding` | `runtime/worker.py` (stdio included) | `requires-python >=3.12` |
| `rust-worker` | `workflow.binding` | `runtime/src/main.rs` (stdio included); the manifest path points at the source for now | Compile the binary and change `entrypoints.worker.path` to the artifact under `dist/` |
| `host-service` | `host.service` (handler `hello`, 30s) | Node Worker definition + stdio entry | Edit the handler and interval |
| `host-chrome` | One entry for each of the six chrome slots | Node Worker + App | Edit title / prompt / handler return values |
| `provider-import` | `provider.model.importSource` | Node Worker | The handler returns `{ providers }` or an array |
| `provider-catalog` | `provider.model.catalog` | Static JSON | Two keyless templates in `catalogs/example.json` |
| `panel` | `app.panel` (`defaultPosition: left`) | Node Worker + Vite Federation `src/views/view.tsx` | Edit the panel UI; `run dev` uses HMR |
| `kanban-view` | `app.kanban.view` | Node Worker + Vite Federation | Edit the view UI; `run dev` uses HMR |

`init` always writes `apiVersion` `"2.0"` and `engines` `dimo: ">=0.1.3 <1.0.0"`, `pluginSdk: "^2.0.0"`. The `package.json` scripts assume `dimo-plugin` is installed; in the Dimo source tree use `node packages/plugin-cli/dist/cli.js` instead.

Node template tests import from `runtime/worker.mjs` (the definition). Importing from `dist/worker.mjs` starts the protocol loop. Non-Worker template tests validate the real `.dimo-plugin/plugin.json` directly.

`host-chrome` writes `app.command` / `app.toolbar` / `app.status` / `app.composer.slash` / `app.timeline.card` / `app.settings.section`. Chrome slots refresh with the active generation. During `dimo plugin run dev`, the Host's `loadRemote` points the structural-surface remote at Vite.
