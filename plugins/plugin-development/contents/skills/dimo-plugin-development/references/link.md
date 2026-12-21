# Linking to the running Host

Installing or linking means Full Trust. The Worker, the App, and declared Runtimes use the same local permissions as the Host. The separate process and the App frame handle hot updates, crashes, and dispose. The install confirmation reads:

> After install, this plugin runs with your full computer permissions. It is not sandboxed.

The Host keeps the development directory. Uninstalling a link removes only the reference on the Dimo side and never deletes that directory. When the source changes, identity, contributions, and configuration are validated again; if the candidate generation fails, the previous complete generation stays visible.

## Product CLI

With `dimo` installed locally and either Desktop or `dimo serve` running:

```text
dimo plugin run server --http://127.0.0.1:17891 --token <token>
dimo plugin add --dev . -y
dimo plugin run dev
```

`run server` writes the URL and token to `~/.dimo/pluginrc`. After that, `run …` works from the plugin directory. Leave the token out of anything shown to the user or written in the conversation.

What `add --dev` (`npx dimo plugin`) does:

1. `build` (a failure is only a warning).
2. `validate`; stops on failure.
3. Calls `plugin_control_import` with `developerLink: true`, using the local Host token (`DIMO_TOKEN`, `~/.dimo/pluginrc`, or `host.token` in the data directory).
4. Tries `plugin_control_set_enabled`.
5. Without `--detach`, streams the plugin Worker's stderr to the current terminal. With `--detach`, returns after linking.

`run dev` then builds and watches the source; when the digest changes it publishes a candidate generation. If there is a Federation remote, it starts Vite and the Host's `loadRemote` points at that endpoint. Chrome slots refresh with the active generation.

When the Host is not running, the path is written to `~/.dimo/imports/links.jsonl` and imported on the next start.

Other product commands:

```text
dimo plugin pack [dir] [--output file.vxp]
dimo plugin add --profile file.vxp -y
dimo plugin add --web <git>#tag -y
dimo plugin add --web https://dimo-ai.com/marketplace/<owner>/<name> -y
dimo plugin list
dimo plugin update <id>
dimo plugin remove <id>
dimo plugin test --host [dir]
dimo plugin publish
```

`test --host` links and enables the plugin, asserts that the declared chrome / structural-surface kinds appear and are withdrawn on disable, edits one Skill (if any), waits for the digest to update, and then uninstalls; the development directory must still be there.

There is no `dimo plugin toolchain`. Use `dimo-plugin toolchain` to look up SDK/CLI paths.

If `dimo-plugin install --link` / `dev` are still implemented, they may only be aliases for the same Host import. Prefer `add --dev` plus `run dev`.

## Source locks and publishing

A marketplace install records `sourceKind=marketplace`; updates query the official Catalog `versions`. GitHub `--web` records `sourceKind=github`; updates query that repository's tags. Linked development has no remote update channel and never shows "Update available".

When the user explicitly asks to list the plugin:

```text
dimo plugin publish . --owner <marketplace-username> --password <password> [--show-tree]
dimo plugin publish --web <github-owner/repo[#tag]> --owner <marketplace-username> --password <password>
```

Credentials can also come from `DIMO_MARKET_OWNER` / `DIMO_MARKET_PASSWORD`. The GitHub owner must match the marketplace username. A package awaiting review does not appear in the Catalog.
