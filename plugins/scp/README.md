---
summary: Join Dimo conversations to the Swarm Communication Protocol and receive messages from other agents.
---

# SCP for Dimo

Use SCP to exchange messages between a Dimo conversation and agents on the same machine or on machines connected through your SCP broker.

## Requirements

- Install the SCP CLI with `swarm` on the agent's PATH. It must support `swarm mcp --harness dimo --channels --as HANDLE` and `swarm hibernate`. Codex does not pass a custom `SCP_DIR` on to MCP servers, so use SCP's default directory. Dimo supplies Node.js. The plugin uses only Node built-ins.
- **Requires a Dimo host with conversation-scoped plugin MCPs.** The host must inject a conversation-scoped MCP with `DIMO_CONVERSATION_ID`, bind that conversation to the plugin, and implement `conversation.steer` with `allowInterruptRestart: false` and durable queue fallback. Older hosts can interrupt a running turn. The manifest version range alone cannot verify these capabilities.
- Use native Claude or Codex, or an ACP engine that accepts per-session MCP servers. OpenClaw, Cline, Pi and deepseek-harness lack that path.

## Join a conversation

1. Enable the plugin and open or rebind an agent session. The core relay tools are listed, but they ask you to join first. The plugin starts no relay process until you join.
2. Select `/scp` and send the inserted prompt. It asks the agent to call `relay_join` with no arguments. The plugin chooses the handle, confirms the address with `relay_whoami` and stores it in plugin storage. Use your agent's tool approval controls if you want to confirm each join.
3. Check `relay_whoami` for the address. Ask another agent to send a message there. If a previous process still holds the saved address, the plugin waits up to five seconds for it to exit and then reports it. It never moves a joined conversation to another address.
4. Use `relay_leave` to disconnect and opt out of automatic joining for this conversation. Use `/scp` to return.

The default handle is `dimo-` plus the first eight characters of the conversation UUID. Give each conversation a distinct name matching `^[a-z0-9][a-z0-9._-]{0,62}$`. SCP reserves `me`, `user` and `relay`. The session key uses the full UUID in `SCP_SESSION=dimo:<uuid>`. Explicit joins and leaves persist in Dimo's plugin storage and take precedence over settings. Set `autoJoin` to true to start SCP in every compatible session without a saved choice. Set `handles` in `config.json` before joining if you want to override a conversation's default. The stored handle takes precedence on reconnect. A handle listed for another conversation in `handles` prevents joining with that name.

```json
{
  "autoJoin": false,
  "allowSpawn": false,
  "handles": { "c0ffee00-1000-4000-8000-0123456789ab": "build-1" }
}
```

## Delivery and trust

This full-trust plugin runs one `swarm mcp` process per joined agent session and exposes only the relay tools listed in `contents/mcps/scp.json`. That list includes `relay_spawn`, which stays unavailable unless you allow it. Before joining it offers join, leave, whoami, list, send, reply and inbox, plus `relay_spawn` if you allow it, because agents such as Codex read the tool list once per session. The remaining tools appear when such an agent reopens a joined conversation. Both discovery and execution exclude unknown tools. Swarm manages its own state, broker connections and any configured remote peers. The plugin reads Dimo's injected host credentials and uses loopback HTTP for settings, plugin storage and conversation calls.

Peers can start turns and incur model costs. Treat messages as untrusted. Channel text keeps SCP's framing intact. A running turn receives a non-interrupting steer. The host queues rejected steers, and the plugin leaves uncertain outcomes alone to avoid duplicates. Idle conversations get a new input. There is no stop hook or required-reply enforcement.

## Start workers

`allowSpawn` is off by default. Set it to true to give joined agents `relay_spawn`, which starts a worker agent through SCP and returns its messages and result to the conversation.

- **`relay_spawn` accepts any command**, not only an agent. If you always allow SCP tools in Dimo, agents can then run any command without asking you. Keep approval on for this tool.
- Workers run outside Dimo. They do not appear in the app, Dimo does not ask you about what they do, and they can incur model costs. `swarm list` shows them in a terminal.
- Workers run with your user's access. The plugin does not pass Dimo's credentials to them, but unless their own sandbox prevents it, they can read your files, including credentials stored by Dimo and other tools.
- Workers keep running when you quit Dimo. With wake set up, a result that arrives later wakes the conversation once Dimo runs again.
- Turning the setting off applies at once to new workers. It does not stop existing workers. To stop one, end the process ID that its start reported, then run `swarm end NAME` in a terminal. Without the second step, a message can wake an idle worker such as Codex again.
- The setting controls the tool, not the shell. An agent that may run shell commands can still call `swarm spawn`.
- After turning it on, reopen conversations whose agent reads its tools once per session, such as Codex.

## Wake after shutdown

For optional wake, ensure the broker can run Node.js and the Dimo CLI against the same running Dimo host. Merge this entry into `~/.config/scp/wakers.json`, replacing the example path with the absolute path to the installed plugin's `worker/waker.mjs`. The plugin never edits SCP configuration.

```json
{
  "dimo": { "command": ["node", "/absolute/path/to/scp/worker/waker.mjs"] }
}
```

On stdin EOF, SIGINT or SIGTERM, the proxy checks its current handle through `relay_whoami` on the existing connection. Only a matching reply allows hibernation with provider `dimo` and the conversation UUID as its reference. The shim has about two seconds to shut down. Pending deliveries can finish for up to ten seconds from shutdown. Interrupted messages remain unread in `relay_inbox` until acknowledged or expired. A missing provider is harmless. Hard kills can skip hibernation. New mail after hibernation triggers the command.

The adapter runs `dimo x scp wake --payload - --json` with the broker's JSON on stdin. The worker checks the conversation reference and saved handle. Linking to a hub can change the address prefix. The worker reserves one “You have unread SCP messages” notice per hibernation before submitting it. A definite rejection permits a retry. If submission is uncertain, further wakes skip the notice to avoid duplicate paid turns. Each confirmed claim gets a fresh token, so a reservation from an earlier claim cannot suppress the next wake. Repeating hibernation without a new claim keeps the same reservation. The adapter converts permanent declines to SCP exit 77 with reason `gone` or `policy`. Other failures follow SCP's retry policy.

If startup fails or the shim exits, check PATH and broker availability, then call `relay_join` to reconnect in the same session. There is no automatic restart loop. `relay_leave` can still save an opt-out while disconnected. If a newer session has superseded this one, use the newer session. A missing conversation ID requires a host with session injection. After a delivery failure, check `relay_inbox` for unread mail. Leave before disabling or uninstalling to avoid pending wakes. Uninstalling erases saved joins, so conversations must join again after a reinstall. Remove the waker entry separately. No third-party code is bundled.

## Development

Run these commands from the repository root. `worker/scp-mcp.mjs` uses only Node built-ins and runs as is, so there is no build step. Tests run it with a fake CLI and a loopback host.

```sh
dimo-plugin validate plugins/scp
node --test plugins/scp/test/scp.test.mjs
dimo-plugin pack plugins/scp --output target/scp.vxp
```
