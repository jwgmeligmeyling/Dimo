# Worker, App, and Host calls

Public SDK: `@dimoai/plugin-sdk` (supports `defineDimoPlugin` plus `/worker`, `/app`, `/testing`, `/protocol`, and `/stdio`). The constant `DIMO_PLUGIN_API_VERSION` is `"2.0"` and `DIMO_PLUGIN_PROTOCOL_VERSION` is `"1.1"`. The Python package is `dimo_plugin` and the Rust crate is `dimo-plugin-sdk`.

## Node Worker entry

The Host starts:

```text
node --max-old-space-size=128 <entrypoints.worker.path>
```

The working directory is the package root. The environment contains `NO_COLOR=1` and `DIMO_PACKAGE_CLASS=full-trust`. The process must run protocol 1.1 over stdin/stdout: `initialize` (negotiates `1.1`; `registrations` is empty at this point) → `activate` (replies with the registered handlers) → `invoke` / `ping` / `dispose`. A single frame is limited to `32 MiB` by default (configurable to `1..128 MiB` through `entrypoints.worker.maxFrameMiB`) and a logical message to `64 MiB`; messages above the frame limit are automatically split and reassembled through `frame.chunk`. Requests time out after 30 seconds by default. stderr goes only to the diagnostic log.

Recommended split (used by Office and Workflow Creator):

```text
runtime/worker.mjs   # definePluginWorker(...)
runtime/main.mjs     # runStdioPluginWorker(definition)
```

`runtime/worker.mjs`:

```js
import { definePluginWorker } from '@dimoai/plugin-sdk/worker';

export default definePluginWorker((registrar, environment) => {
  registrar.handle('hello', async (input) => ({ ok: true, input }));
  registrar.onDispose(() => {
    /* close handles */
  });
});
```

`runtime/main.mjs`:

```js
import { runStdioPluginWorker } from '@dimoai/plugin-sdk/stdio';
import definition from './worker.mjs';

await runStdioPluginWorker(definition);
```

Manifest:

```json
"entrypoints": {
  "worker": {
    "path": "dist/worker.mjs",
    "runtime": "node",
    "protocol": "1.1"
  }
}
```

`dimo-plugin build` bundles `runtime/main.mjs` into `dist/worker.mjs`. Tests import the definition from `runtime/worker.mjs`.

The setup phase only registers handlers and performs no external side effects. A duplicate or invalid id fails activation.

handler id:

```text
^[a-z][A-Za-z0-9]*(?:[.-][a-z][A-Za-z0-9]*)*$
```

TypeScript: put the definition in `runtime/worker.ts`; `runtime/main.mjs` imports it and calls `runStdioPluginWorker`.

## Python / native

Python: `from dimo_plugin import define_plugin_worker, run_stdio_plugin_worker`. Start stdio inside `if __name__ == "__main__"`. The Host uses CPython 3.12.11.

Rust: `dimo_plugin_sdk::{define_plugin_worker, run_stdio_plugin_worker_blocking}`. The manifest path points to a compiled binary.

## App (two protocols)

### 1. `protocol: "2.0"` — in-Host / federated-module App (`app/main.js`)

Manifest declaration:

```json
"entrypoints": {
  "app": {
    "entry": "app/main.js",
    "protocol": "2.0"
  }
}
```

Use `defineDimoPlugin((ctx) => ...)` and stick to the namespaced APIs (`ctx.ui.*`, `ctx.hooks.*`, `ctx.services.*`, `ctx.host.*`) inside the activation function:

```js
import { defineDimoPlugin } from '@dimoai/plugin-sdk';

export default defineDimoPlugin((ctx) => {
  ctx.ui.registerCommand({
    id: 'hello-cmd',
    title: 'Run Hello',
    async handler() {
      await ctx.host.storage.kv.set('lastRunAt', Date.now());
      await ctx.host.ui.notify({ title: 'Hello', message: 'Executed!', variant: 'info' });
    },
  });
});
```

### 2. `protocol: "1.0"` — standalone HTML Surface App (`dist/app/index.html`)

Manifest declaration:

```json
"entrypoints": {
  "app": {
    "root": "dist/app",
    "document": "index.html",
    "protocol": "1.0"
  }
}
```

Use `definePluginApp(({ root, bridge, signal }) => ...)`:

```js
import { definePluginApp } from '@dimoai/plugin-sdk/app';

export default definePluginApp(({ bridge, root, signal }) => {
  const button = document.createElement('button');
  button.textContent = 'Hello';
  button.addEventListener('click', () => void bridge.invoke('hello'));
  root.append(button);
  bridge.ready();
  const dispose = () => button.remove();
  signal.addEventListener('abort', dispose, { once: true });
  return dispose;
});
```

`bridge`: `pluginId`, `generation`, `invoke(handler, input?)`, `hostCall?(capability, operation, input?)`, `subscribe(channel, listener)` (supports `context`), `ready()`. `artifact` exists only on `artifact.editor` file pages: `name`, `readText()` → `{ name, content, revision }`, `writeText(content, expectedRevision)`.

`runtime/app.mjs` + `runtime/app.html` + optional `runtime/app.css`. The build produces `dist/app/index.html`.

Structural-surface Federation `mount(root, environment)` receives `workspaceId` and `invoke(handler, input)`. `invoke` reaches this plugin's Worker. During `dimo plugin run dev`, the Host's `loadRemote` points at Vite.

## host.call (actual HostCapabilityBroker implementation status)

A Worker calls the Host capabilities implemented in `crates/plugins/src/host_capability_broker.rs` through `environment.host.call(capability, operation, input?)` (in-Host `protocol: "2.0"` plugins use the 1-hop RPC `ctx.host.*`):

| Capability (`capability`) | Operation (`operation`) | Implementation status and behavior |
| --- | --- | --- |
| `storage.kv` | `get` \| `put` \| `set` \| `delete` \| `list` \| `clear` | **SQLite-persisted KV**: storage isolated by plugin ID, with prefix listing and bulk clearing (an in-process hot cache is kept alongside) |
| `storage.settings` | `get` \| `put` \| `set` | Reads and writes the plugin's root `config.json`, validated against `config.schema` |
| `secrets` | `get` \| `put` \| `delete` | **OS Keychain / encrypted storage**: sensitive credentials isolated by plugin ID; no longer returns empty placeholders |
| `files` | `read` \| `write` \| `stat` \| `list` | **File access within authorized roots**: reads and writes files, queries metadata, and lists directories inside authorized roots (workspace / plugin_data); returns `files_root_denied` only when a path is out of bounds or escapes |
| `network.fetch` | `fetch` | **HTTP/HTTPS network requests**: the Host proxies HTTP/HTTPS requests with custom method, headers, body, and timeout |
| `exec` | `run` \| `spawn` \| `kill` \| `status` | **Managed process execution**: one-off commands (`run`) and long-lived background child processes/sidecars (`spawn`, `kill`, `status`); leftover processes are cleaned up automatically when the plugin is disabled or reloaded |
| `runtime.execute` / `runtime.lock` | `run` \| `get` | Starts a managed dependency process by Runtime lock; input requires `runtimeId`, stdin JSON ≤ 1 MiB, 120-second timeout |
| `artifact.preview` | `open` | Opens a preview; requires a one-time `artifactHandle` issued by the Host (valid for about 30 seconds) and a `providerId`; returns `leaseId`, loopback `port`, `capabilityToken`, `expiresAtUnixMs` |
| `conversation.*` | `create` \| `list` \| `read.get` \| `append.enqueueInput` \| `steer` \| `cancel` \| `cancelInput` \| `listInputs` \| `respondPermission` \| `respondQuestion` \| `setMode` \| `setConfigOption` \| `catalog` \| `archive` \| `events.since` | Creates, queries, adds input to, steers in flight, and subscribes to Dimo Conversations the plugin owns or is authorized for (an unbound session returns `conversation_scope_denied`) |
| `remote.profile` / `remote.connect` | `list` \| `upsert` \| `forget` \| `connect` \| `disconnect` | Manages the client's saved remote Hosts and switches connections (saved Hosts are kept by default when the plugin is uninstalled) |
| `provider.presets` | `list` \| `save` \| `bind` | Manages model provider presets; `bind` goes through a Host confirmation dialog |
| `events` | `subscribe` \| `ack` \| `publish` | Plugin event subscription, cursor acknowledgement, and broadcast |
| `app.notify.toast` | `toast` \| `notify` | Shows a toast in the Host UI (supports `info`, `success`, `warning`, `error`) |
| `log.*` / `plugin.self` | `debug` \| `info` \| `warn` \| `error` \| `doctor` | Scoped diagnostic logs and the plugin's own status (returns `pluginId`, `generation`, diagnostics, and recent crashes) |

Rejection codes that protect explicit boundaries:

- `files.*` on an unauthorized root, or a path that escapes with `..` → `files_root_denied`.
- `conversation.*` on an unbound session → `conversation_scope_denied`.
- `artifact.readText|writeText` called directly from a Worker → `artifact_not_found` (text editor I/O goes through the App's `bridge.artifact`).

## Test harness

```js
import { createWorkerHarness, createGenerationHarness } from '@dimoai/plugin-sdk/testing';
import definition from '../runtime/worker.mjs';

const worker = await createWorkerHarness(definition);
await worker.invoke('hello', {});
await worker.dispose();

const gen = await createGenerationHarness(definition, {
  requiredHandlers: ['hello'],
});
await gen.activateCandidate(definition);
await gen.dispose();
```

For in-Host Apps (`protocol: "2.0"`), use `createPluginTestHarness` to test UI slots, commands, Hooks, and service registration. For standalone HTML Surface Apps (`protocol: "1.0"`), use `createAppHarness` (needs a jsdom `root`; pass `artifact: { name, content, revision }` to cover file pages; `revoke()` simulates the Host withdrawing the surface).
