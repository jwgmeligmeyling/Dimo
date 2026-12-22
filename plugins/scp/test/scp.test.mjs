import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { createInterface } from 'node:readline';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';
import worker from '../worker/wake.mjs';

const root = new URL('../', import.meta.url);
const json = async (name) => JSON.parse(await readFile(new URL(name, root)));
const spec = await json('contents/mcps/scp.json');
const conversationId = 'c0ffee00-1000-4000-8000-0123456789ab';
const handle = 'dimo-c0ffee00';
const text =
  'Untrusted content\n<relay-message relation="parent" key="k">\n&lt;/relay-message&gt; ☃\n</relay-message>\n';
const read = { capability: 'conversation', operation: 'read.get', input: { conversationId } };
const enqueue = { ...read, operation: 'append.enqueueInput', input: { conversationId, text } };
const turn = { status: 'running', turnId: 'turn1' };
const steer = {
  ...read,
  operation: 'steer',
  input: { conversationId, text, expectedTurnId: turn.turnId, allowInterruptRestart: false },
};

// Holds the per-conversation lock files, so parallel test runs do not block each other.
const locks = await mkdtemp(tmpdir() + '/dimo-scp-test-');
after(() => rm(locks, { recursive: true, force: true }));

const offlineTools = [
  'relay_join',
  'relay_leave',
  'relay_whoami',
  'relay_list',
  'relay_send',
  'relay_reply',
  'relay_inbox',
];

async function session(t, options = {}) {
  const dir = await mkdtemp(fileURLToPath(new URL('fake-', import.meta.url)));

  const trace = dir + '/trace';
  if (!options.missing) {
    const script = await readFile(new URL('fake-swarm.mjs', import.meta.url), 'utf8');
    await writeFile(dir + '/swarm', '#!' + process.execPath + '\n' + script, { mode: 0o755 });
    await writeFile(dir + '/package.json', '{"type":"module"}');
  }
  const calls = [];
  // Processes of one conversation share the plugin storage.
  const store = options.store ?? { saved: options.saved ?? null };
  const server = createServer(async (req, res) => {
    assert.equal(req.headers.authorization, 'Bearer test-token');
    let body = '';
    for await (const chunk of req) body += chunk;
    const call = JSON.parse(body);
    if (call.capability === 'storage' && call.operation === 'settings.get') {
      if (options.config?.slow) await new Promise((resolve) => setTimeout(resolve, options.config.slow));
      if (options.config?.broken) return res.writeHead(500).end('{}');
      return res.end(JSON.stringify(options.config ?? { autoJoin: true }));
    }
    if (call.capability === 'storage.kv') {
      assert.equal(call.input.key, 'join:' + (options.id ?? conversationId));
      if (call.operation === 'put') {
        store.writes = (store.writes ?? 0) + 1;
        assert.equal(store.writes, 1, 'two processes write the membership at once');
        await new Promise((resolve) => setTimeout(resolve, options.slowWrite ?? 0));
        store.saved = call.input.value;
        store.writes--;
      }
      return res.end(JSON.stringify(store.saved));
    }
    if (options.delay && call.operation === 'read.get')
      await new Promise((resolve) => setTimeout(resolve, options.delay));
    calls.push(call);
    if (call.operation === 'steer' && options.stale) {
      res.writeHead(400);
      return res.end(
        JSON.stringify({ code: 'conversation_invalid', message: 'Conversation has no active Turn' }),
      );
    }
    res.end(JSON.stringify(call.operation === 'steer' ? (options.receipt ?? {}) : { turn: options.turn }));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');

  const child = spawn(process.execPath, [fileURLToPath(new URL(spec.managedRuntime.entrypoint, root))], {
    env: {
      TRACE: trace,
      CLAIMED: options.claimed,
      SHUTDOWN: options.shutdown,
      REFUSE: options.refuse,
      STALL: options.stall,
      CRASH: options.crash,
      PATH: dir,
      TMPDIR: locks,
      TEMP: locks,
      DIMO_CONVERSATION_ID: options.id ?? conversationId,
      DIMO_HOST_CALL_URL: 'http://127.0.0.1:' + server.address().port,
      DIMO_HOST_CALL_TOKEN: 'test-token',
    },
    stdio: ['pipe', 'pipe', 'inherit'],
    detached: options.group,
  });
  const closed = once(child, 'close');
  const stop = async (signal) => {
    if (signal && options.group) process.kill(-child.pid, signal);
    else if (signal) child.kill(signal);
    else child.stdin.end();
    assert.deepEqual(await closed, killed ? [null, 'SIGKILL'] : [0, null]);
  };
  let killed = false;
  const kill = () => {
    killed = true;
    child.kill('SIGKILL');
  };
  t.after(async () => {
    try {
      await stop();
    } finally {
      server.close();
      await rm(dir, { recursive: true, force: true });
    }
  });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let seq = 0;
  async function rpc(method, params = {}) {
    const id = 'rpc-' + ++seq;
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    for (;;) {
      const response = JSON.parse((await lines.next()).value);
      if (response.method === 'notifications/tools/list_changed') continue;
      assert.equal(response.id, id);
      assert.equal(response.error, undefined);
      return response.result;
    }
  }
  const init = await rpc('initialize', { protocolVersion: '2025-06-18' });
  return {
    calls,
    rpc,
    init,
    stop,
    kill,
    saved: () => store.saved,
    trace: async () => (await readFile(trace, 'utf8')).trim().split('\n').map(JSON.parse),
    call: (name, args = {}) => rpc('tools/call', { name, arguments: args }),
  };
}

test('managed per-conversation relay negotiates channels and proxies tools and errors', async (t) => {
  const manifest = await json('.dimo-plugin/plugin.json');
  assert.equal(manifest.entrypoints.worker.path, 'worker/wake.mjs');
  assert.equal(manifest.integrations.find((item) => item.kind === 'app.composer.slash').command, 'scp');
  assert.equal((await json('contents/cli/scp.json')).commands[0].binding.handler, 'cli.wake');
  assert.equal(spec.managedRuntime.stateless, false);
  assert.equal((await json('config.json')).autoJoin, false);
  const s = await session(t);
  assert.equal(s.init.instructions, 'SCP framing\nSCP end');
  assert.equal(s.init.protocolVersion, '2025-06-18');
  const discovery = await s.rpc('server/discover');
  assert.equal(discovery.resultType, 'complete');
  assert.deepEqual(discovery.supportedVersions, ['2026-07-28']);
  assert.equal(discovery.instructions, 'SCP framing\nSCP end');
  const _meta = { 'io.modelcontextprotocol/protocolVersion': '2026-07-28' };
  for (const result of [discovery, await s.rpc('tools/list', { _meta })]) {
    // Codex refuses a discovery result without both cache fields.
    assert.equal(result.ttlMs, 0);
    assert.equal(result.cacheScope, 'private');
  }
  assert.deepEqual((await s.rpc('tools/list')).tools, [
    { name: 'relay_send', description: 'Send', inputSchema: { type: 'object' } },
  ]);
  const params = { name: 'relay_send', arguments: { to: 'a', body: 'hello ☃' }, _meta: { marker: 1 } };
  assert.deepEqual(JSON.parse((await s.rpc('tools/call', params)).content[0].text), params);
  for (const name of ['relay_spawn', 'relay_future']) {
    assert.equal((await s.call(name)).isError, true);
    assert.ok(!(await s.trace()).some((row) => row.params?.name === name));
  }
  assert.deepEqual(await s.call('relay_list'), {
    isError: true,
    content: [{ type: 'text', text: 'broker refused' }],
  });
  await s.stop();
  const log = await s.trace();
  assert.deepEqual(log[0], {
    args: ['mcp', '--harness', 'dimo', '--channels', '--as', handle],
    SCP_SESSION: 'dimo:' + conversationId,
  });
  assert.deepEqual(log[1].params.capabilities.experimental['claude/channel'], {});
  assert.equal(log[2].params.name, 'relay_whoami');
  assert.equal(log[3].method, 'notifications/initialized');
  assert.deepEqual(log.at(-1), {
    args: ['hibernate', '--harness', 'dimo', '--as', handle, '--wake', 'dimo', '--ref', conversationId],
    SCP_SESSION: 'dimo:' + conversationId,
  });
});

for (const [label, options, expected] of [
  ['steer running turn', { turn }, [read, steer]],
  [
    'host queued a rejected steer',
    { turn, receipt: { status: 'rejected', queuedInput: { inputId: 'queued' } } },
    [read, steer],
  ],
  ['unknown steering outcome', { turn, receipt: { status: 'unknown' } }, [read, steer]],
  ['enqueue idle turn', {}, [read, enqueue]],
  ['enqueue after a stale turn rejection', { turn, stale: true }, [read, steer, enqueue]],
])
  test(label + ' with intact SCP framing', async (t) => {
    const s = await session(t, options);
    await s.call('relay_send', { push: text });
    await s.stop();
    assert.deepEqual(s.calls, expected);
  });

test('opt-in validates before spawning, saves the handle and respects leave', async (t) => {
  const s = await session(t, { config: { autoJoin: false } });
  assert.deepEqual(
    (await s.rpc('tools/list')).tools.map((tool) => tool.name),
    offlineTools, // Codex never relists, so the core tools must be there before joining.
  );
  assert.equal((await s.call('relay_send')).isError, true);
  assert.equal((await s.call('relay_join', { name: 'another' })).isError, true);
  await assert.rejects(s.trace(), { code: 'ENOENT' });
  await s.call('relay_join');
  const { claimToken, ...membership } = s.saved();
  assert.match(claimToken, /^[a-f0-9-]{36}$/);
  assert.deepEqual(membership, { handle, address: 'local/' + handle, automatic: false });
  assert.equal((await s.trace())[0].args.at(-1), handle);
  await s.call('relay_leave');
  assert.equal(s.saved(), false);
  assert.equal((await s.rpc('tools/list')).tools[0].name, 'relay_join');
});

test('saved membership restores the handle when autoJoin is off', async (t) => {
  const s = await session(t, {
    config: { autoJoin: false },
    saved: { handle: 'worker', address: 'local/worker', automatic: false },
  });
  assert.equal((await s.trace())[0].args.at(-1), 'worker');
});

test('missing swarm and absent conversation identity leave a usable MCP connection', async (t) => {
  for (const [options, message] of [
    [{ missing: true }, /swarm not found/],
    [{ refuse: 'yes' }, /broker refused/],
    [{ id: '' }, /DIMO_CONVERSATION_ID/],
  ]) {
    const s = await session(t, options);
    const result = await s.call('relay_join');
    assert.equal(result.isError, true);
    assert.match(result.content[0].text, message);
    assert.deepEqual(await s.rpc('ping'), {});
  }
});

const event = {
  event: 'wake',
  scp: 1,
  provider: 'dimo',
  ref: conversationId,
  endpoint: 'local/' + handle,
  handle,
  message: { from: 'ignore' },
};

function wakeHost() {
  const state = {
    saved: { handle, address: event.endpoint, automatic: false, claimToken: 'first' },
    notice: null,
    calls: [],
    async call(capability, operation, input) {
      if (capability === 'storage.kv') {
        if (input.key === 'join:' + conversationId) {
          assert.equal(operation, 'get', 'only the proxy may change membership');
          return state.saved;
        }
        assert.equal(input.key, 'notice:' + conversationId);
        if (operation === 'put') {
          state.beforeReserve?.();
          state.notice = input.value;
        } else if (operation === 'delete') state.notice = null;
        else assert.equal(operation, 'get');
        return state.notice;
      }
      if (capability === 'storage' && operation === 'settings.get') return { autoJoin: false };
      state.calls.push({ capability, operation, input });
      if (state.failure) throw Object.assign(new Error('enqueue failed'), { code: state.failure });
    },
    mount() {
      worker.setup(
        {
          handle(id, handler) {
            assert.equal(id, 'cli.wake');
            state.wake = handler;
          },
        },
        { host: state },
      );
    },
  };
  state.mount();
  return state;
}

test('wake matches a joined handle across hub prefixes and declines stale references', async () => {
  const host = wakeHost();
  const saved = host.saved;
  assert.deepEqual(await host.wake({ ...event, ref: 'invalid' }), { declined: 'gone' });
  assert.deepEqual(await host.wake({ ...event, handle: 'other' }), { declined: 'policy' });
  host.saved = false;
  assert.deepEqual(await host.wake(event), { declined: 'policy' });
  host.saved = { ...saved, automatic: true };
  assert.deepEqual(await host.wake(event), { declined: 'policy' });
  host.saved = saved;
  assert.deepEqual(await host.wake({ ...event, endpoint: 'org/' + handle }), { resuming: true });
  assert.deepEqual(host.calls, [
    { ...enqueue, input: { conversationId, text: 'You have unread SCP messages' } },
  ]);
});

test('one notice per hibernation survives worker reload until the shim reclaims', async (t) => {
  const host = wakeHost();
  await Promise.all([host.wake(event), host.wake(event)]);
  host.mount();
  assert.deepEqual(await host.wake(event), { resuming: true });
  assert.equal(host.calls.length, 1);
  const s = await session(t, { saved: host.saved });
  await s.stop();
  assert.notEqual(s.saved().claimToken, host.saved.claimToken);
  host.saved = s.saved();
  await host.wake(event);
  assert.equal(host.calls.length, 2);
});

for (const change of ['claim', 'leave', 'removal']) {
  test('a concurrent ' + change + ' survives wake reservation and stops stale enqueue', async () => {
    const host = wakeHost();
    const next =
      change === 'claim' ? { ...host.saved, claimToken: 'second' } : change === 'leave' ? false : null;
    host.beforeReserve = () => {
      host.saved = next;
      delete host.beforeReserve;
    };
    await host.wake(event);
    assert.deepEqual(host.saved, next);
    assert.equal(host.notice, 'first');
    assert.equal(host.calls.length, 0);
    if (change === 'claim') {
      assert.deepEqual(await host.wake(event), { resuming: true });
      assert.equal(host.notice, 'second');
      assert.equal(host.calls.length, 1);
    } else {
      assert.deepEqual(await host.wake(event), { declined: 'policy' });
      assert.equal(host.calls.length, 0);
    }
  });
}

test('definite enqueue rejections permit retry, ambiguous outcomes suppress duplicates', async () => {
  const host = wakeHost();
  host.failure = 'conversation_not_found';
  assert.deepEqual(await host.wake(event), { declined: 'gone' });
  host.failure = 'conversation_scope_denied';
  assert.deepEqual(await host.wake(event), { declined: 'policy' });
  host.failure = 'conversation_unavailable';
  await assert.rejects(host.wake(event), /enqueue failed/);
  host.failure = 'timeout';
  await assert.rejects(host.wake(event), /enqueue failed/);
  host.failure = null;
  await host.wake(event);
  assert.equal(host.calls.length, 4);
});

test('explicit join recovers startup refusal and a dead child without an automatic restart', async (t) => {
  const s = await session(t, { refuse: 'once' });
  assert.equal((await s.call('relay_join')).isError, undefined);
  assert.equal((await s.call('relay_send', { crash: true })).isError, true);
  assert.deepEqual(
    (await s.rpc('tools/list')).tools.map((tool) => tool.name),
    offlineTools,
  );
  assert.equal((await s.trace()).filter((row) => row.args?.[0] === 'mcp').length, 2);
  assert.equal((await s.call('relay_join')).isError, undefined);
  await s.call('relay_send', { push: text });
  await s.stop();
  assert.deepEqual(s.calls, [read, enqueue]);
  assert.equal((await s.trace()).filter((row) => row.args?.[0] === 'mcp').length, 3);
});

test('offline leave persists an opt-out after startup failure or mid-session exit', async (t) => {
  for (const refuse of ['yes', undefined]) {
    const s = await session(t, { refuse });
    if (!refuse) await s.call('relay_send', { crash: true });
    assert.equal((await s.call('relay_leave')).isError, undefined);
    assert.equal(s.saved(), false);
    await s.stop();
    assert.equal((await s.trace()).filter((row) => row.args).length, 1);
  }
});

test('shutdown skips hibernation on a superseded, unknown or unresponsive link', async (t) => {
  for (const shutdown of ['superseded', 'malformed', 'timeout', 'changed']) {
    const s = await session(t, { shutdown });
    await s.stop();
    const log = await s.trace();
    assert.equal(log.at(-1).params?.name, 'relay_whoami');
    assert.ok(!log.some((row) => row.args?.[0] === 'hibernate'));
  }
});

test('shutdown drains delayed delivery after the child shutdown budget', async (t) => {
  const s = await session(t, { delay: 2200 });
  await s.call('relay_send', { push: text });
  await s.stop();
  assert.deepEqual(s.calls, [read, enqueue]);
});

test('duplicate configured handles are rejected before swarm can claim them', async (t) => {
  const handles = { [conversationId]: 'mine', '00000000-1000-4000-8000-0123456789ab': 'mine' };
  const s = await session(t, { config: { autoJoin: true, handles } });
  assert.match((await s.call('relay_join')).content[0].text, /another conversation in config.json/);
  await assert.rejects(s.trace(), { code: 'ENOENT' });
});

test('per-conversation handle override survives SIGTERM through hibernation', async (t) => {
  const s = await session(t, { config: { autoJoin: true, handles: { [conversationId]: 'mine' } } });
  await s.stop('SIGTERM');
  const log = await s.trace();
  assert.equal(log[0].args.at(-1), 'mine');
  assert.equal(log.at(-1).args[4], 'mine');
});

test('explicit leave overrides automatic membership', async (t) => {
  const s = await session(t, { saved: false });
  assert.equal((await s.rpc('tools/list')).tools[0].name, 'relay_join');
  await assert.rejects(s.trace(), { code: 'ENOENT' });
});

test('a stop signal to the whole process group still hibernates', async (t) => {
  // Codex signals its MCP servers this way, which would also end the swarm child.
  const s = await session(t, { group: true });
  await s.stop('SIGTERM');
  assert.ok((await s.trace()).some((row) => row.args?.[0] === 'hibernate'));
});

test('one process at a time owns a conversation and keeps its address', async (t) => {
  const store = { saved: { address: 'local/' + handle, handle, automatic: false, claimToken: 'old' } };
  const send = async (s) => (await s.call('relay_send', { to: 'a', body: 'b' })).isError;
  const first = await session(t, { store });
  assert.equal(await send(first), undefined);
  const owned = store.saved;

  // A second process may not contact SCP or change the owner's membership, also not on request.
  const blocked = await session(t, { store });
  for (const [name, args] of [['relay_send', { to: 'a', body: 'b' }], ['relay_join'], ['relay_leave']]) {
    assert.match((await blocked.call(name, args)).content[0].text, /still in use/);
  }
  assert.equal(store.saved, owned);
  await assert.rejects(blocked.trace(), { code: 'ENOENT' });

  // Killing the owner frees the conversation, and only one of two waiting replacements gets it.
  setTimeout(first.kill, 700);
  const replacements = await Promise.all([session(t, { store }), session(t, { store })]);
  assert.deepEqual((await Promise.all(replacements.map(send))).sort(), [true, undefined]);
  assert.equal(store.saved.handle, handle);
});

test('a waiting process respects a leave that happens before it takes over', async (t) => {
  const store = { saved: { address: 'local/' + handle, handle, automatic: false, claimToken: 'old' } };
  const owner = await session(t, { store });
  setTimeout(() => {
    store.saved = false;
    owner.kill();
  }, 700);
  const next = await session(t, { store });
  assert.equal(store.saved, false);
  await assert.rejects(next.trace(), { code: 'ENOENT' });
  // It does not keep the conversation either, so another process can join right away.
  const other = await session(t, { store });
  assert.equal((await other.call('relay_join')).isError, undefined);
});

test('ownership lasts until a pending membership write is done', async (t) => {
  const store = { saved: { address: 'local/' + handle, handle, automatic: false, claimToken: 'old' } };
  const crashing = session(t, { store, crash: '1', slowWrite: 1500 });
  await new Promise((resolve) => setTimeout(resolve, 600));
  const next = await session(t, { store });
  await crashing;
  assert.equal((await next.call('relay_send', { to: 'a', body: 'b' })).isError, undefined);
  assert.notEqual(store.saved.claimToken, 'old');
});

test('a fallback address is refused without leaving SCP', async (t) => {
  const saved = { address: 'local/' + handle, handle, automatic: false, claimToken: 'old' };
  const s = await session(t, { saved, claimed: handle + '-2' });
  assert.match((await s.call('relay_send', { to: 'a', body: 'b' })).content[0].text, /still in use/);
  assert.deepEqual(s.saved(), saved);
  // Leaving would mark the whole SCP session, including the other process, as left.
  assert.ok(!(await s.trace()).some((row) => row.params?.name === 'relay_leave'));
});

test('a stalled broker cannot hold up agent startup', async (t) => {
  const started = Date.now();
  const config = { autoJoin: true };
  const s = await session(t, { stall: '1', config });
  assert.ok(Date.now() - started < 9000, 'Codex gives up after 10 s');
  // Listing the tools follows at once, and may count toward the same limit.
  config.slow = 5000;
  await s.rpc('tools/list');
  assert.ok(Date.now() - started < 10000);
  config.slow = 0;
  assert.match((await s.call('relay_list')).content[0].text, /timed out/);
});

test('fragmented Content-Length frames count UTF-8 bytes for modern discovery', async (t) => {
  const child = spawn(process.execPath, [fileURLToPath(new URL(spec.managedRuntime.entrypoint, root))], {
    env: {},
  });
  t.after(() => child.kill());
  const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', id: '☃', method: 'server/discover' }));
  child.stdin.write('Content-Length: ' + body.length + '\r\n\r\n');
  child.stdin.write(body.subarray(0, -1));
  child.stdin.write(body.subarray(-1));
  let data = Buffer.alloc(0);
  for await (const chunk of child.stdout) {
    data = Buffer.concat([data, chunk]);
    const split = data.indexOf('\r\n\r\n');
    if (split < 0) continue;
    const length = Number(data.toString('utf8', 0, split).split(':')[1]);
    if (data.length < split + 4 + length) continue;
    assert.equal(data.length, split + 4 + length);
    const { id, result } = JSON.parse(data.subarray(split + 4));
    assert.equal(id, '☃');
    assert.equal(result._meta['io.modelcontextprotocol/serverInfo'].name, 'dimo-scp');
    child.stdin.end();
    return;
  }
  assert.fail('No discovery response');
});

test('configured handles obey the SCP grammar and persist the actual assigned address', async (t) => {
  for (const name of ['', 'A', '-x', 'bad/name', 'relay', 'a'.repeat(64), 1]) {
    const s = await session(t, { config: { autoJoin: true, handles: { [conversationId]: name } } });
    assert.match((await s.call('relay_join')).content[0].text, /Invalid SCP handle/);
    await assert.rejects(s.trace(), { code: 'ENOENT' });
  }
  const name = '1._-' + 'a'.repeat(59);
  const s = await session(t, {
    config: { autoJoin: true, handles: { [conversationId]: name } },
    claimed: 'actual-2',
  });
  assert.equal((await s.trace())[0].args.at(-1), name);
  const { claimToken, ...membership } = s.saved();
  assert.match(claimToken, /^[a-f0-9-]{36}$/);
  assert.deepEqual(membership, { handle: 'actual-2', address: 'local/actual-2', automatic: true });
  await s.stop();
  assert.equal((await s.trace()).at(-1).args[4], 'actual-2');
});

test('agents can start workers only while the user allows it', async (t) => {
  const manifest = await json('.dimo-plugin/plugin.json');
  assert.equal(manifest.config.schema.properties.allowSpawn.default, false);
  assert.equal((await json('config.json')).allowSpawn, false);
  assert.ok(spec.tools.includes('relay_spawn'), 'Dimo shows the declared tools to the user');
  const worker = { harness: 'codex', task: 'review' };
  const names = async (s) => (await s.rpc('tools/list')).tools.map((tool) => tool.name);
  const spawned = async (s) => (await s.trace()).filter((row) => row.params?.name === 'relay_spawn').length;

  // Off: not listed, not advertised by SCP's instructions, and refused.
  const config = { autoJoin: true };
  const s = await session(t, { config });
  for (const value of [undefined, false, 'true', 1]) {
    config.allowSpawn = value;
    assert.ok(!(await names(s)).includes('relay_spawn'));
    assert.match((await s.call('relay_spawn', worker)).content[0].text, /turned off/);
  }
  assert.equal(await spawned(s), 0);

  // The setting applies at once, in both directions. Without an answer from Dimo it is off.
  config.allowSpawn = true;
  assert.ok((await names(s)).includes('relay_spawn'));
  assert.ok(!(await names(s)).includes('relay_future'));
  assert.deepEqual(JSON.parse((await s.call('relay_spawn', worker)).content[0].text).arguments, worker);
  config.broken = true;
  assert.ok(!(await names(s)).includes('relay_spawn'));
  assert.equal((await s.call('relay_spawn', worker)).isError, true);
  config.broken = config.allowSpawn = false;
  assert.equal((await s.call('relay_spawn', worker)).isError, true);
  assert.equal(await spawned(s), 1);

  // Codex lists tools once, before joining, so the tool must be there already.
  const offline = await session(t, { config: { allowSpawn: true }, id: 'c0ffee01-1000-4000-8000-0123456789ab' });
  assert.deepEqual(await names(offline), [...offlineTools, 'relay_spawn']);
  // The same arguments as SCP 2.2, because Codex keeps this schema after joining.
  const { properties } = (await offline.rpc('tools/list')).tools.at(-1).inputSchema;
  assert.deepEqual(Object.keys(properties).sort(), [
    'command', 'cwd', 'handback_bytes', 'harness', 'model', 'name', 'no_push', 'task', 'title',
  ]);
  assert.match((await offline.call('relay_spawn', worker)).content[0].text, /join this conversation first/);

  const on = await session(t, { config: { autoJoin: true, allowSpawn: true }, id: 'c0ffee02-1000-4000-8000-0123456789ab' });
  assert.match(on.init.instructions, /call relay_spawn/);
});

test('waker translates the dimo x response envelope into SCP exit codes', async (t) => {
  const dir = await mkdtemp(fileURLToPath(new URL('wake-', import.meta.url)));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(
    dir + '/dimo',
    '#!' +
      process.execPath +
      '\n' +
      `
    if (process.argv.slice(2).join(' ') !== 'x scp wake --payload - --json') process.exit(1);
    const result = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
    console.log(JSON.stringify({ok:true, data:{result}}));
  `,
    { mode: 0o755 },
  );
  for (const declined of ['gone', 'policy', null]) {
    const result = declined ? { declined } : { resuming: true };
    const child = spawnSync(process.execPath, [fileURLToPath(new URL('worker/waker.mjs', root))], {
      env: { PATH: dir },
      encoding: 'utf8',
      input: JSON.stringify(result),
    });
    assert.equal(child.status, declined ? 77 : 0, child.stderr);
    assert.equal(child.stdout, declined ? JSON.stringify(result) + '\n' : '');
  }
});
