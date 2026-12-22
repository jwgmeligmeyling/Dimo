import { spawn, execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { createInterface } from 'node:readline';
import { promisify } from 'node:util';

const spec = JSON.parse(
  readFileSync(new URL('../contents/mcps/scp.json', import.meta.url), 'utf8'),
);

const allowed = new Set(spec.tools);
const conversationId = process.env.DIMO_CONVERSATION_ID;
const key = 'join:' + conversationId;
const modern = '2026-07-28';
const versions = ['2024-11-05', '2025-03-26', '2025-06-18', '2025-11-25'];
const serverInfo = { name: 'dimo-scp', version: '0.1.0' };
const capabilities = { tools: { listChanged: true } };
const handlePattern = /^[a-z0-9][a-z0-9._-]{0,62}$/;
const joinTool = {
  name: 'relay_join',
  description: 'Join this conversation to SCP only when the user requests it. Peers can start turns.',
  inputSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
};

function handleFor(name) {
  const handle = name === undefined ? 'dimo-' + conversationId.slice(0, 8) : name;
  if (typeof handle !== 'string' || !handlePattern.test(handle)) {
    throw new Error('Invalid SCP handle. Expected ' + handlePattern.source);
  }
  if (['me', 'user', 'relay'].includes(handle)) throw new Error('Invalid SCP handle. This name is reserved.');
  return handle;
}

async function host(capability, operation, input) {
  const { DIMO_HOST_CALL_STATE_FILE: file, DIMO_PLUGIN_ID: pluginId } = process.env;
  let { DIMO_HOST_CALL_URL: url, DIMO_HOST_CALL_TOKEN: token } = process.env;
  if (file) {
    try {
      const state = JSON.parse(await readFile(file, 'utf8'));
      if (state.pluginId !== pluginId) throw new Error('Unexpected Dimo host.call identity');
      ({ url, token } = state);
    } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
  }
  if (!url || !token) throw new Error('Missing Dimo host.call credentials');
  const response = await fetch(url, {
    method: 'POST',
    headers: { authorization: 'Bearer ' + token, 'content-type': 'application/json' },
    body: JSON.stringify({ capability, operation, input }),
    signal: AbortSignal.timeout(10000),
    redirect: 'error',
  });
  const result = await response.json();
  if (!response.ok)
    throw Object.assign(new Error(result.message || 'Dimo host.call failed'), { code: result.code });
  return result;
}

async function deliver(text) {
  const { turn } = await host('conversation', 'read.get', { conversationId });
  if (turn?.status === 'running' && turn.turnId) {
    try {
      return await host('conversation', 'steer', {
        conversationId,
        text,
        expectedTurnId: turn.turnId,
        allowInterruptRestart: false,
      });
    } catch (error) {
      // A stale expected turn is a definite rejection. Never repeat an ambiguous write.
      if (error.code !== 'conversation_invalid') throw error;
    }
  }
  return host('conversation', 'append.enqueueInput', { conversationId, text });
}

const env = { ...process.env, SCP_SESSION: 'dimo:' + conversationId };
for (const name of Object.keys(env)) {
  if (name.startsWith('DIMO_') || /^SCP_(NAME|GRANT|UNDER|PARENT|HARNESS_PID|SHIM_BINDING)$/.test(name))
    delete env[name];
}

env.SCP_HARNESS_PID = String(process.ppid);

let deliveries = Promise.resolve();
let undelivered = 0;
let closing = false;
let link;
let superseded;

class Swarm {
  pending = new Map();
  next = 0;

  constructor(handle) {
    this.handle = handle;
    const child = spawn('swarm', ['mcp', '--harness', 'dimo', '--channels', '--as', handle], {
      env,
      stdio: ['pipe', 'pipe', 'inherit'],
    });
    this.child = child;
    this.closed = new Promise((resolve) => child.once('close', resolve));
    child.on('error', (error) =>
      this.fail(
        error.code === 'ENOENT'
          ? new Error('swarm not found. Install the SCP CLI and make swarm available on PATH.')
          : error,
      ),
    );
    child.stdin.on('error', (error) => this.fail(error));
    child.once('close', (code) =>
      this.fail(new Error('swarm mcp exited (' + code + '). Check the SCP broker.')),
    );
    createInterface({ input: child.stdout }).on('line', (line) => {
      let rpc;
      try {
        rpc = JSON.parse(line);
      } catch {
        return;
      }
      if (rpc?.method === 'notifications/claude/channel' && typeof rpc.params?.content === 'string') {
        undelivered++;
        deliveries = deliveries
          .then(() => deliver(rpc.params.content))
          .catch((error) => console.error('SCP delivery failed. Check relay_inbox.', error.message))
          .finally(() => {
            undelivered--;
          });
        return;
      }
      const waiter = this.pending.get(rpc?.id);
      if (!waiter) return;
      this.pending.delete(rpc.id);
      // A superseded surface is terminal (SCP 5.4), unlike a crashed shim.
      const message = rpc.result?.isError && rpc.result.content?.[0]?.text;
      if (typeof message === 'string' && message.startsWith('superseded:')) {
        superseded = new Error(message);
        this.fail(superseded);
      }
      if (rpc.error) waiter.reject(Object.assign(new Error(rpc.error.message), { rpc: rpc.error }));
      else waiter.resolve(rpc.result);
    });
  }

  fail(error) {
    if (this.error) return;
    this.error = error;
    if (this.claimed && !closing) {
      startupError = error;
      send({ method: 'notifications/tools/list_changed' });
    }
    for (const waiter of this.pending.values()) waiter.reject(this.error);
    this.pending.clear();
  }

  send(method, params, id) {
    if (this.error) throw this.error;
    this.child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
  }

  request(method, params, timeout = method === 'tools/call' ? 300000 : 10000) {
    if (this.error) return Promise.reject(this.error);
    const id = ++this.next;
    const timer = setTimeout(() => {
      this.pending.get(id)?.reject(new Error('swarm ' + method + ' timed out'));
      this.pending.delete(id);
    }, timeout);
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.send(method, params, id);
    }).finally(() => {
      this.pending.delete(id);
      clearTimeout(timer);
    });
  }

  async identity(timeout) {
    const who = await this.request('tools/call', { name: 'relay_whoami', arguments: {} }, timeout);
    const text = who.content?.[0]?.text;
    if (who.isError) throw new Error(text || 'SCP broker refused this conversation');
    const address = /^address: ([^\s/]+\/[^\s/]+)(?:\n|$)/.exec(text)?.[1];
    if (!address) throw new Error('Missing endpoint address from relay_whoami');
    return { who, address, handle: handleFor(address.split('/')[1]) };
  }

  async close(hibernate) {
    // A replacement session may already hold this handle. Ask this exact
    // link, never a new CLI connection, and fail closed on an uncertain answer.
    const current = hibernate && !this.error ? await this.identity(400).catch(() => null) : null;
    if (current?.handle === this.handle && !this.error) {
      // SCP exposes hibernation through the CLI only. Use the same session and process parent.
      try {
        await promisify(execFile)(
          'swarm',
          ['hibernate', '--harness', 'dimo', '--as', this.handle, '--wake', 'dimo', '--ref', conversationId],
          { env, timeout: 1400, killSignal: 'SIGKILL' },
        );
      } catch {
        console.error('SCP hibernation unavailable. Check the dimo provider in wakers.json.');
      }
    }
    this.child.stdin.end();
    const timer = setTimeout(() => this.child.kill('SIGKILL'), 250);
    await this.closed;
    clearTimeout(timer);
  }
}

const leaveTool = {
  name: 'relay_leave',
  description: 'Disconnect this conversation from SCP and disable automatic joining.',
  inputSchema: { type: 'object', properties: {}, additionalProperties: false },
};
function connected() {
  return link?.claimed && !link.error;
}
let startupError;
let initialization;
let client = {};
let framed = false;

async function connect(handle) {
  if (closing) throw new Error('SCP session is closing');
  link = new Swarm(handle);
  try {
    return await link.request('initialize', {
      ...client,
      protocolVersion: versions.includes(client.protocolVersion) ? client.protocolVersion : versions.at(-1),
      capabilities: {
        ...client.capabilities,
        experimental: { ...client.capabilities?.experimental, 'claude/channel': {} },
      },
      clientInfo: { name: 'dimo', version: serverInfo.version },
    });
  } catch (error) {
    await link.close(false);
    link = undefined;
    throw error;
  }
}

async function confirmClaim(automatic) {
  const { who, address, handle } = await link.identity(5000);
  // Only shutdown hibernates this proxy, once. A new claim starts a new notice window.
  await host('storage.kv', 'put', { key, value: { address, handle, automatic, claimToken: randomUUID() } });
  link.handle = handle;
  if (!link.claimed) link.send('notifications/initialized', {});
  link.claimed = true;
  return who;
}

function checkConversation() {
  if (!/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/.test(conversationId)) {
    throw new Error('Missing or invalid DIMO_CONVERSATION_ID. Rebind this agent session.');
  }
}

async function start(explicit = false) {
  checkConversation();
  const config = await host('storage', 'settings.get', {});
  const saved = await host('storage.kv', 'get', { key });
  const automatic = saved?.automatic ?? true;
  if (!explicit && (saved === false || (automatic && config.autoJoin !== true))) return;
  const handles = config.handles ?? {};
  const handle = handleFor(saved?.handle ?? handles[conversationId]);
  if (Object.entries(handles).some(([id, name]) => id !== conversationId && name === handle)) {
    throw new Error(
      'SCP handle ' + handle + ' is assigned to another conversation in config.json under handles.',
    );
  }
  const init = await connect(handle);
  if (explicit) return;
  try {
    await confirmClaim(automatic);
    return init;
  } catch (error) {
    await link.close(false);
    link = undefined;
    throw error;
  }
}

function send(message) {
  const body = JSON.stringify({ jsonrpc: '2.0', ...message });
  process.stdout.write(
    framed ? 'Content-Length: ' + Buffer.byteLength(body) + '\r\n\r\n' + body : body + '\n',
  );
}

async function membership(params) {
  checkConversation();
  const joining = params.name === 'relay_join';
  if (joining && Object.keys(params.arguments ?? {}).length) {
    throw new Error(
      'Set the conversation handle under handles in config.json. relay_join takes no arguments.',
    );
  }
  try {
    if (!connected()) {
      await link?.close(false);
      link = undefined;
      if (joining) await start(true);
    }
    const result = await link?.request('tools/call', params);
    if (result?.isError) return result;
    if (!joining) {
      await host('storage.kv', 'put', { key, value: false });
      if (link) link.claimed = false;
    }
    const reply = joining
      ? await confirmClaim(false)
      : (result ?? {
          content: [{ type: 'text', text: 'SCP is disconnected. Automatic joining disabled.' }],
        });
    startupError = undefined;
    send({ method: 'notifications/tools/list_changed' });
    return reply;
  } finally {
    if (!connected()) {
      await link?.close(false);
      link = undefined;
    }
  }
}

let changingMembership = false;

async function dispatch(method, params) {
  if (method === 'ping') return {};
  if (method === 'initialize') client = params;
  initialization ??= start().catch((error) => {
    startupError = error;
  });
  const init = await initialization;
  if (method === 'server/discover') return { supportedVersions: [modern], capabilities };
  if (method === 'initialize') {
    const protocolVersion = [...versions, modern].includes(params.protocolVersion)
      ? params.protocolVersion
      : versions.at(-1);
    return {
      ...init,
      protocolVersion,
      capabilities,
      serverInfo: init?.serverInfo ?? serverInfo,
    };
  }
  if (superseded) throw superseded;
  if (method === 'tools/list') {
    if (!connected()) return { tools: startupError || link?.error ? [joinTool, leaveTool] : [joinTool] };
    const result = await link.request(method, params);
    const tools = result.tools
      .filter((tool) => allowed.has(tool.name))
      .map((tool) => (tool.name === 'relay_join' ? joinTool : tool));
    return { ...result, tools };
  }
  if (method !== 'tools/call')
    throw Object.assign(new Error('Method not found'), {
      rpc: { code: -32601, message: 'Method not found' },
    });
  if (!allowed.has(params.name)) throw new Error('Tool is not enabled by the Dimo SCP plugin');
  if (changingMembership) throw new Error('SCP membership change in progress');
  if (params.name === 'relay_join' || params.name === 'relay_leave') {
    changingMembership = true;
    try {
      return await membership(params);
    } finally {
      changingMembership = false;
    }
  }
  if (!connected())
    throw startupError ?? link?.error ?? new Error('Use /scp to join this conversation first.');
  return link.request(method, params);
}

async function respond({ id, method, params = {} }) {
  if (id === undefined) return;
  params ??= {};
  let result;
  try {
    result = await dispatch(method, params);
  } catch (error) {
    if (error.rpc || method !== 'tools/call') {
      return send({ id, error: error.rpc ?? { code: -32603, message: error.message } });
    }
    result = { isError: true, content: [{ type: 'text', text: error.message }] };
  }
  if (method === 'server/discover' || params._meta?.['io.modelcontextprotocol/protocolVersion'] === modern) {
    result = {
      ...result,
      resultType: 'complete',
      _meta: { ...result._meta, 'io.modelcontextprotocol/serverInfo': serverInfo },
    };
  }
  send({ id, result });
}

let input = Buffer.alloc(0);
process.stdin.on('data', (chunk) => {
  input = Buffer.concat([input, chunk]);
  while (input.length) {
    const newline = input.indexOf(10);
    if (newline < 0) return;
    let start = 0,
      end = newline,
      next = newline + 1;
    const match = /^Content-Length:\s*(\d+)/i.exec(input.toString('utf8', 0, newline));
    framed = Boolean(match);
    if (match) {
      const separator = input.indexOf('\r\n\r\n');
      if (separator < 0) return;
      start = separator + 4;
      end = next = start + Number(match[1]);
      if (input.length < end) return;
    }
    const body = input.toString('utf8', start, end);
    input = input.subarray(next);
    if (!body.trim()) continue;
    try {
      const message = JSON.parse(body);
      if (!message || typeof message !== 'object') throw new Error('Invalid RPC');
      void respond(message);
    } catch {
      send({ id: null, error: { code: -32700, message: 'Parse error' } });
    }
  }
});

async function shutdown() {
  if (closing) return;
  closing = true;
  process.stdin.pause();
  // Keep the child shutdown bounded independently of outstanding host calls.
  const kill = setTimeout(() => link?.child.kill('SIGKILL'), 2100);
  const deadline = setTimeout(() => {
    if (undelivered) console.error('SCP delivery interrupted at shutdown. Check relay_inbox.');
    process.exit(0);
  }, 10000);
  await link?.close(connected());
  clearTimeout(kill);
  await deliveries;
  clearTimeout(deadline);
  process.exit(0);
}
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, shutdown);
process.stdin.on('end', shutdown);
process.stdout.on('error', shutdown);
