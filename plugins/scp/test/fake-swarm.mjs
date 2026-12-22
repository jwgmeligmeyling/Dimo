import { appendFileSync, existsSync } from 'node:fs';
import { createInterface } from 'node:readline';

const { TRACE, SCP_SESSION, DIMO_HOST_CALL_TOKEN } = process.env;
const trace = (value) => appendFileSync(TRACE, JSON.stringify(value) + '\n');
const first = !existsSync(TRACE);
let identified = false;
trace({ args: process.argv.slice(2), SCP_SESSION, DIMO_HOST_CALL_TOKEN });
if (process.argv[2] === 'hibernate') process.exit(0);
const tools = [{ name: 'relay_send', description: 'Send', inputSchema: { type: 'object' } }];
tools.push({ name: 'relay_spawn' }, { name: 'relay_future' });
const send = (message) => console.log(JSON.stringify({ jsonrpc: '2.0', ...message }));
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  trace({ method, params });
  if (method === 'initialize') {
    // Answer late: discovery passes, then the identity check stalls as well.
    if (process.env.STALL) await new Promise((resolve) => setTimeout(resolve, 6000));
    send({ id, result: { instructions: 'SCP framing\nTo hand work over, call relay_spawn.\nSCP end', capabilities: { tools: {} } } });
  } else if (method === 'tools/list') {
    send({ id, result: { tools } });
  } else if (method === 'tools/call') {
    if (params.arguments?.crash) process.exit(1);
    const refuse = process.env.REFUSE === 'once' ? first : process.env.REFUSE;
    if (params.name === 'relay_whoami' && process.env.STALL) continue;
    if (params.name === 'relay_whoami' && !refuse) {
      if (identified && process.env.SHUTDOWN) {
        const mode = process.env.SHUTDOWN;
        if (mode === 'timeout') continue;
        if (mode === 'changed') {
          send({ id, result: { content: [{ type: 'text', text: 'address: local/another' }] } });
          continue;
        }
        send({
          id,
          result: { isError: mode === 'superseded', content: [{ type: 'text', text: mode + ': replaced' }] },
        });
        continue;
      }
      identified = true;
      const handle = process.env.CLAIMED || process.argv.at(-1);
      const text = 'address: local/' + handle + '\nharness: dimo';
      send({ id, result: { content: [{ type: 'text', text }] } });
      if (process.env.CRASH) setTimeout(() => process.exit(1), 50);
      continue;
    }
    if (params.name === 'relay_list' || refuse) {
      send({ id, result: { isError: true, content: [{ type: 'text', text: 'broker refused' }] } });
      continue;
    }
    if (params.arguments?.push)
      send({
        method: 'notifications/claude/channel',
        params: { content: params.arguments.push, meta: { from: 'untrusted', conversationId: 'other' } },
      });
    send({ id, result: { content: [{ type: 'text', text: JSON.stringify(params) }] } });
  }
}
