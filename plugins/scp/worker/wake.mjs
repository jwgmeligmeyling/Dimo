const definiteRejections = new Set([
  'conversation_not_found',
  'conversation_scope_denied',
  'conversation_invalid',
  'conversation_unavailable',
]);

async function resume(host, ref, handle) {
  const key = 'join:' + ref;
  const notice = 'notice:' + ref;
  const saved = await host.call('storage.kv', 'get', { key });
  // The broker can change the user prefix when linking to a hub.
  if (!saved?.claimToken || !handle || saved.handle !== handle) return { declined: 'policy' };
  if (saved.automatic && (await host.call('storage', 'settings.get', {})).autoJoin !== true) {
    return { declined: 'policy' };
  }
  // The proxy alone writes membership. A delayed reservation for an old
  // claim cannot overwrite a leave or suppress a notice for a newer claim.
  const reserved = await host.call('storage.kv', 'get', { key: notice });
  if (reserved === saved.claimToken) return { resuming: true };
  await host.call('storage.kv', 'put', { key: notice, value: saved.claimToken });
  const current = await host.call('storage.kv', 'get', { key });
  if (!current || current.handle !== handle) return { declined: 'policy' };
  if (current.claimToken !== saved.claimToken) return { resuming: true };

  try {
    await host.call('conversation', 'append.enqueueInput', {
      conversationId: ref,
      text: 'You have unread SCP messages',
    });
    return { resuming: true };
  } catch (error) {
    // A timeout may already have started a paid turn. Only undo a known rejection.
    if (definiteRejections.has(error.code)) {
      if ((await host.call('storage.kv', 'get', { key: notice })) === saved.claimToken) {
        await host.call('storage.kv', 'delete', { key: notice });
      }
    }
    if (error.code === 'conversation_not_found') return { declined: 'gone' };
    if (error.code === 'conversation_scope_denied') return { declined: 'policy' };
    throw error;
  }
}

export default {
  apiVersion: '2.0',
  setup(registrar, { host }) {
    const pending = new Map();
    registrar.handle('cli.wake', async ({ scp, event, provider, ref, handle }) => {
      if (scp !== 1 || event !== 'wake' || provider !== 'dimo') return { declined: 'policy' };
      if (typeof ref !== 'string' || !/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/.test(ref)) {
        return { declined: 'gone' };
      }
      // Serialize overlapping CLI invocations for this conversation only.
      const previous = pending.get(ref) ?? Promise.resolve();
      const request = previous.catch(() => {}).then(() => resume(host, ref, handle));
      pending.set(ref, request);
      try {
        return await request;
      } finally {
        if (pending.get(ref) === request) pending.delete(ref);
      }
    });
  },
};
