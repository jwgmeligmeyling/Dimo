import i18n from '@/i18n';
import {
  parseSpaceSessions,
  type SidebarSessionPayload,
  type SpaceSession,
} from './spaceSessions';
import {
  COPY,
  DEFAULT_MASTER_BOT_NAME,
  DEFAULT_MASTER_BOT_PERSONA_PROMPT,
  DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
} from './spaceModelCopyAndTags';
import {
  SpaceEnvelopeParties,
  envelopeSenderRaw,
  parseEnvelopePartyName,
  SpaceMember,
  normalizeMemberNickname,
  displayName,
  agentRoster,
  messageAuthor,
} from './spaceModelCore';

export function isStreamingSpaceMessage(message: unknown): boolean {
  if (!message || typeof message !== 'object') return false;
  const record = message as {
    streaming?: unknown;
    envelope?: { streaming?: unknown } | null;
  };
  return Boolean(record.streaming) || record.envelope?.streaming === true;
}

export function latestMessageSeq(
  messages: ReadonlyArray<{ seq: number }> | null | undefined
): number {
  if (!Array.isArray(messages) || messages.length === 0) return 0;
  let max = 0;
  for (const item of messages) {
    if (
      item &&
      !isStreamingSpaceMessage(item) &&
      Number.isInteger(item.seq) &&
      item.seq > max
    ) {
      max = item.seq;
    }
  }
  return max;
}

function directMessageTurnId(message: unknown): string {
  if (!message || typeof message !== 'object') return '';
  const record = message as {
    turnId?: unknown;
    turn_id?: unknown;
    envelope?: { turnId?: unknown; turn_id?: unknown } | null;
  };
  return String(
    record.turnId ??
      record.turn_id ??
      record.envelope?.turnId ??
      record.envelope?.turn_id ??
      ''
  ).trim();
}

function directMessageOrigin(message: unknown): string {
  if (!message || typeof message !== 'object') return '';
  const record = message as { origin?: unknown };
  return String(record.origin ?? '')
    .trim()
    .toLowerCase();
}

/** Streaming drafts and persisted assistant posts share `turnId`. User space
 * bubbles do not — an in-flight session turn must not collapse them. */
function isTurnScopedDirectMessage(message: unknown): boolean {
  if (directMessageOrigin(message) === 'user') return false;
  return (
    isStreamingSpaceMessage(message) || Boolean(directMessageTurnId(message))
  );
}

function directMessageId(message: unknown): string {
  if (!message || typeof message !== 'object') return '';
  const record = message as {
    id?: unknown;
    envelope?: { id?: unknown } | null;
  };
  return String(record.id ?? record.envelope?.id ?? '').trim();
}

function directMessageText(message: unknown): string {
  if (!message || typeof message !== 'object') return '';
  const record = message as {
    text?: unknown;
    envelope?: { display_text?: unknown; content?: unknown } | null;
  };
  const fromEnvelope =
    typeof record.envelope?.display_text === 'string' &&
    record.envelope.display_text.trim().length > 0
      ? record.envelope.display_text
      : typeof record.envelope?.content === 'string'
        ? record.envelope.content
        : '';
  return String(
    typeof record.text === 'string' ? record.text : (fromEnvelope ?? '')
  ).trim();
}

function spaceMessageBotKey(message: unknown): string {
  if (!message || typeof message !== 'object') return '';
  const record = message as {
    origin?: string | null;
    conversation_id?: unknown;
    conversationId?: unknown;
    envelope?:
      | (SpaceEnvelopeParties & {
          sender_nickname?: unknown;
          actor?: unknown;
        })
      | null;
  };
  if (directMessageOrigin(record) === 'user') return '';
  const convId = String(
    record.envelope?.conversation_id ??
      record.envelope?.conversationId ??
      record.conversation_id ??
      record.conversationId ??
      ''
  ).trim();
  if (convId) return `conv:${convId}`;
  const author =
    messageAuthor(record.envelope) ||
    parseEnvelopePartyName(
      record.envelope?.sender_nickname ?? record.envelope?.actor
    );
  if (author && author !== COPY.you && author !== 'Person') {
    return `author:${author}`;
  }
  return '';
}

export function mergeSpaceMessages<T extends { seq: number }>(
  existing: ReadonlyArray<T>,
  incoming: ReadonlyArray<T>
): T[] {
  const bySeq = new Map<number, T>();
  const upsertPersisted = (message: T) => {
    const id = directMessageId(message);
    if (id) {
      for (const [seqKey, cand] of bySeq.entries()) {
        if (seqKey !== message.seq && directMessageId(cand) === id) {
          bySeq.delete(seqKey);
        }
      }
    }
    bySeq.set(message.seq, message);
  };

  for (const message of existing) {
    if (
      message &&
      !isStreamingSpaceMessage(message) &&
      Number.isInteger(message.seq)
    ) {
      upsertPersisted(message);
    }
  }
  const incomingStreaming: T[] = [];
  for (const message of incoming) {
    if (!message || !Number.isInteger(message.seq)) continue;
    if (isStreamingSpaceMessage(message)) {
      incomingStreaming.push(message);
    } else {
      upsertPersisted(message);
    }
  }

  const persisted = [...bySeq.values()].sort(
    (left, right) => left.seq - right.seq
  );
  if (incomingStreaming.length === 0) {
    return persisted;
  }

  const recentPersisted = persisted.slice(-10);
  const streamingOut: T[] = [];
  for (const draft of incomingStreaming) {
    const draftText = directMessageText(draft);
    const botKey = spaceMessageBotKey(draft);
    const turnId = directMessageTurnId(draft);
    if (draftText) {
      const alreadyPersisted = recentPersisted.some((cand) => {
        if (directMessageText(cand) !== draftText) return false;
        const candBotKey = spaceMessageBotKey(cand);
        if (botKey && candBotKey) return botKey === candBotKey;
        const candTurnId = directMessageTurnId(cand);
        if (turnId && candTurnId) return turnId === candTurnId;
        return false;
      });
      if (alreadyPersisted) {
        continue;
      }
    }
    const existingIdx = streamingOut.findIndex((cand) => {
      if (cand.seq === draft.seq) return true;
      const candBotKey = spaceMessageBotKey(cand);
      if (botKey && candBotKey && botKey === candBotKey) return true;
      const candTurnId = directMessageTurnId(cand);
      if (turnId && candTurnId && turnId === candTurnId) return true;
      return false;
    });
    if (existingIdx >= 0) {
      streamingOut[existingIdx] = draft;
    } else {
      streamingOut.push(draft);
    }
  }

  return [...persisted, ...streamingOut].sort(
    (left, right) => left.seq - right.seq
  );
}

/**
 * Merge or deduplicate DM messages (`direct:<member_id>`).
 * - Preserves chronological order across pre-cutover (`conversation_events`) and
 *   post-cutover (`collaboration_space_messages`) segments without re-sorting by `seq`.
 * - Replaces streaming drafts (`streaming: true`) with persisted *agent*
 *   messages sharing the same `turnId` (`collaboration_turns.id`), while
 *   keeping multiple persisted messages within the same turn (mid-turn step
 *   before tool call + final reply after tool call).
 * - User space bubbles never participate in turn-scoped identity, so an
 *   in-flight session turn cannot hide a message that is already in the log.
 */
export function mergeDirectSpaceMessages<
  T extends {
    id?: string | null;
    seq: number;
    origin?: string | null;
    text?: string | null;
    turnId?: string | null;
    turn_id?: string | null;
    streaming?: boolean | null;
    envelope?: { id?: string | null; [key: string]: unknown } | null;
  },
>(existing: ReadonlyArray<T>, incoming: ReadonlyArray<T>, merge = false): T[] {
  const out: T[] = [];
  const upsert = (item: T) => {
    if (!item) return;
    const id = directMessageId(item);
    if (id) {
      const idIdx = out.findIndex((cand) => directMessageId(cand) === id);
      if (idIdx >= 0) {
        out[idIdx] = item;
        return;
      }
    }
    const turnId = directMessageTurnId(item);
    if (isTurnScopedDirectMessage(item)) {
      if (isStreamingSpaceMessage(item)) {
        const itemText = directMessageText(item);
        const alreadyPersisted = out.some(
          (cand) =>
            !isStreamingSpaceMessage(cand) &&
            isTurnScopedDirectMessage(cand) &&
            (Boolean(turnId && directMessageTurnId(cand) === turnId) ||
              Boolean(itemText && directMessageText(cand) === itemText)) &&
            (!itemText || directMessageText(cand) === itemText)
        );
        if (alreadyPersisted) {
          return;
        }
        const streamingIdx = out.findIndex(
          (cand) =>
            isStreamingSpaceMessage(cand) && isTurnScopedDirectMessage(cand)
        );
        if (streamingIdx >= 0) {
          out[streamingIdx] = item;
          return;
        }
      } else if (turnId) {
        const streamingIdx = out.findIndex(
          (cand) =>
            isStreamingSpaceMessage(cand) &&
            isTurnScopedDirectMessage(cand) &&
            (directMessageTurnId(cand) === turnId ||
              directMessageText(cand) === directMessageText(item))
        );
        if (streamingIdx >= 0) {
          out[streamingIdx] = item;
          return;
        }
      }
    }
    if (!id && Number.isInteger(item.seq)) {
      const seqIdx = out.findIndex(
        (cand) => !directMessageId(cand) && cand.seq === item.seq
      );
      if (seqIdx >= 0) {
        out[seqIdx] = item;
        return;
      }
    }
    out.push(item);
  };

  if (merge) {
    for (const item of existing) upsert(item);
  }
  for (const item of incoming) upsert(item);
  return out;
}

export type ActiveTimeFilterWindow = 'all' | 'active' | '24h' | '7d';

export type SpaceFilterState = {
  searchQuery: string;
  agentId: string;
  activeWindow: ActiveTimeFilterWindow;
  memberConversationId: string;
};

export type FilterableConversationInfo = {
  conversation_id: string;
  title?: string | null;
  agent_id?: string | null;
  status?: string | null;
  has_active_attempt?: boolean;
  updated_at?: string | null;
};

export function isConversationActiveNow(
  info: FilterableConversationInfo | null | undefined
): boolean {
  if (!info) return false;
  const status = String(info.status ?? '').toLowerCase();
  return (
    Boolean(info.has_active_attempt) ||
    status === 'running' ||
    status === 'starting' ||
    status === 'queued'
  );
}

export function isWithinActiveWindow(
  window: ActiveTimeFilterWindow,
  isActiveNow: boolean,
  updatedAt: string | null | undefined,
  nowMs: number = Date.now()
): boolean {
  if (window === 'all') return true;
  if (window === 'active') return isActiveNow;
  if (isActiveNow) return true;
  if (!updatedAt) return false;
  const parsed = Date.parse(updatedAt);
  if (!Number.isFinite(parsed)) return false;
  const maxAgeMs =
    window === '24h' ? 24 * 60 * 60 * 1000 : 7 * 24 * 60 * 60 * 1000;
  return nowMs - parsed <= maxAgeMs;
}

export function memberSelectionKey(
  spaceId: string,
  conversationId: string
): string {
  return `${spaceId}::${conversationId}`;
}

export function parseMemberSelectionKey(key: string): {
  spaceId: string;
  conversationId: string;
} | null {
  const index = key.indexOf('::');
  if (index <= 0) return null;
  const spaceId = key.slice(0, index).trim();
  const conversationId = key.slice(index + 2).trim();
  if (!spaceId || !conversationId) return null;
  return { spaceId, conversationId };
}

export function toggleSpaceDeleteSelection(
  spaceId: string,
  members: ReadonlyArray<SpaceMember>,
  selectedSpaceIds: ReadonlySet<string>,
  selectedMemberKeys: ReadonlySet<string>
): {
  selectedSpaceIds: Set<string>;
  selectedMemberKeys: Set<string>;
} {
  const nextSpaces = new Set(selectedSpaceIds);
  const nextMembers = new Set(selectedMemberKeys);
  const willSelect = !nextSpaces.has(spaceId);
  if (willSelect) {
    nextSpaces.add(spaceId);
    for (const member of agentRoster([...members])) {
      const convId = String(member.conversation_id ?? '').trim();
      if (convId) {
        nextMembers.add(memberSelectionKey(spaceId, convId));
      }
    }
  } else {
    nextSpaces.delete(spaceId);
    for (const member of agentRoster([...members])) {
      const convId = String(member.conversation_id ?? '').trim();
      if (convId) {
        nextMembers.delete(memberSelectionKey(spaceId, convId));
      }
    }
  }
  return {
    selectedSpaceIds: nextSpaces,
    selectedMemberKeys: nextMembers,
  };
}

export function toggleMemberDeleteSelection(
  spaceId: string,
  conversationId: string,
  selectedMemberKeys: ReadonlySet<string>
): Set<string> {
  const nextMembers = new Set(selectedMemberKeys);
  const key = memberSelectionKey(spaceId, conversationId);
  if (nextMembers.has(key)) {
    nextMembers.delete(key);
  } else {
    nextMembers.add(key);
  }
  return nextMembers;
}

// ── Flat chat list (groups + private chats) ───────────────────────────────

export type ChatListSpace = {
  space_id: string;
  name: string;
  /**
   * Thread kind from Host / sidebar:
   * BotSpace `person2bot` (also `dm` / `direct`) or GroupSpace `person2group`
   * (also `group`).
   */
  kind?: string;
};

export type SpaceKindId = 'person2bot' | 'person2group';

/** BotSpace: Person ↔ one Bot (`person2bot`, former `direct:` thread). */
export function isBotSpaceKind(kind: string | null | undefined): boolean {
  const value = String(kind ?? '')
    .trim()
    .toLowerCase();
  return (
    value === 'dm' ||
    value === 'direct' ||
    value === 'person2bot' ||
    value === 'botspace'
  );
}

/** GroupSpace: Person ↔ Group (`person2group`). */
export function isGroupSpaceKind(kind: string | null | undefined): boolean {
  const value = String(kind ?? '')
    .trim()
    .toLowerCase();
  return (
    value === 'group' || value === 'person2group' || value === 'groupspace'
  );
}

export function isPrivateChatKind(kind: string | null | undefined): boolean {
  return isBotSpaceKind(kind);
}

export function spaceKindId(
  kind: string | null | undefined,
  spaceId?: string | null
): SpaceKindId {
  if (isBotSpaceKind(kind) || String(spaceId ?? '').startsWith('direct:')) {
    return 'person2bot';
  }
  return 'person2group';
}

export type ChatListEntry =
  | ({
      type: 'group';
      key: string;
      spaceId: string;
      name: string;
      /** Non-user agent members in display order (all; avatar shows first 4). */
      members: SpaceMember[];
    } & ChatListMeta)
  | ({
      type: 'direct';
      key: string;
      /** Space the 1:1 chat lives in (a 1-agent space or the unassigned space). */
      spaceId: string;
      name: string;
      member: SpaceMember;
      /** True when this comes from a real space with exactly one agent. */
      fromSpace: boolean;
    } & ChatListMeta);

/** Extra row data only the `thread.listSidebar` endpoint provides. */
export type ChatListMeta = {
  threadId?: string;
  tagColor?: string;
  /** Preview text of the last message; absent means render nothing. */
  lastPreview?: string;
  lastActivityAt?: string;
  unreadCount?: number;
  /** Total non-user members (groups), when known. */
  memberCount?: number;
  /** User-defined contact group (`thread.listSidebar` item.group_id). */
  groupId?: string;
  /** Extra user-created sessions of this Bot/Group. Empty when only the primary exists. */
  sessions?: SpaceSession[];
};

/** Member shape returned by `thread.listSidebar` / `member.list`. */
export type SidebarMember = {
  /** Persistent cross-space bot identity ID (`collaboration_members.id`). */
  member_id: string;
  identity_member_id?: string | null;
  name?: string;
  avatar?: unknown;
  color?: string;
  conversation_id?: string | null;
  agent?: string;
  model?: string | null;
  model_label?: string | null;
  is_supervisor?: boolean;
};

export type SidebarItem = {
  kind: string;
  thread_id: string;
  space_id?: string | null;
  name?: string;
  tag_color?: string | null;
  last_message?: {
    id?: string | number;
    seq?: number;
    preview?: string;
    origin?: string;
    created_at?: string;
  } | null;
  last_activity_at?: string | null;
  unread_count?: number;
  members_preview?: SidebarMember[];
  member_count?: number;
  member?: SidebarMember | null;
  /** Contact group id; null/absent = 未分组. See contactGroups.ts. */
  group_id?: string | null;
  sessions?: SidebarSessionPayload[];
};

export function sidebarMemberToSpaceMember(member: SidebarMember): SpaceMember {
  const identityId = member.identity_member_id || member.member_id;
  return {
    kind: 'agent',
    member_id: member.member_id,
    ...(identityId ? { identity_member_id: identityId } : {}),
    nickname: member.name,
    conversation_id: member.conversation_id ?? undefined,
    ...(member.agent ? { agent: member.agent } : {}),
    ...(member.model ? { model: member.model } : {}),
    ...(member.model_label ? { model_label: member.model_label } : {}),
    ...(typeof member.is_supervisor === 'boolean'
      ? { is_supervisor: member.is_supervisor }
      : {}),
  };
}

/**
 * Determine whether a direct-chat entry is the workspace Supervisor (主管) that
 * sits in the top Supervisor slot instead of the regular contact list below.
 *
 * When any direct entry carries an explicit `is_supervisor` boolean from the
 * backend, only `entry.member.is_supervisor === true` matches. When no entry
 * has an explicit boolean (e.g. legacy/mocked data), the default `Master` bot
 * occupies the Supervisor slot.
 */
export function isDirectEntrySupervisor(
  entry: Extract<ChatListEntry, { type: 'direct' }>,
  allDirectEntries: readonly Extract<ChatListEntry, { type: 'direct' }>[],
  supervisorMemberId?: string | null
): boolean {
  const supervisorId = supervisorMemberId?.trim();
  if (supervisorId) {
    const member = entry.member;
    return (
      member.identity_member_id === supervisorId ||
      member.member_id === supervisorId ||
      member.conversation_id === supervisorId ||
      member.private_conversation_id === supervisorId
    );
  }
  const hasExplicitSupervisorFlag = allDirectEntries.some(
    (item) => typeof item.member.is_supervisor === 'boolean'
  );
  if (hasExplicitSupervisorFlag) {
    return entry.member.is_supervisor === true;
  }
  return (
    normalizeMemberNickname(entry.member.nickname || entry.name) ===
    normalizeMemberNickname(DEFAULT_MASTER_BOT_NAME)
  );
}

/**
 * Map every hidden conversation (the per-thread session a seat points at) to
 * the bot identity that owns it. Group joins create a new conversation per
 * seat, so avatar/name lookup must follow the identity, not that conversation.
 */
export function indexIdentityMemberIdsByConversation(
  members: readonly SpaceMember[],
  sidebarItems: readonly SidebarItem[] | null | undefined = undefined
): Map<string, string> {
  const map = new Map<string, string>();
  const add = (member: SpaceMember | null | undefined) => {
    const conversationId = String(member?.conversation_id ?? '').trim();
    const identityMemberId = String(member?.identity_member_id ?? '').trim();
    if (conversationId && identityMemberId && !map.has(conversationId)) {
      map.set(conversationId, identityMemberId);
    }
  };
  for (const member of members) {
    add(member);
  }
  for (const item of sidebarItems ?? []) {
    if (item.member) {
      add(sidebarMemberToSpaceMember(item.member));
    }
    for (const preview of item.members_preview ?? []) {
      add(sidebarMemberToSpaceMember(preview));
    }
  }
  return map;
}

/** Map `thread.listSidebar` items (already sorted by activity) to list rows. */
export function chatListFromSidebar(
  items: readonly SidebarItem[],
  unassignedSpaceId?: string
): ChatListEntry[] {
  const entries: ChatListEntry[] = [];
  for (const item of items) {
    const sessions = parseSpaceSessions(item.sessions);
    const meta: ChatListMeta = {
      threadId: item.thread_id,
      tagColor: item.tag_color || undefined,
      lastPreview: item.last_message?.preview || undefined,
      lastActivityAt: item.last_activity_at || undefined,
      unreadCount: item.unread_count || undefined,
      groupId: item.group_id || undefined,
      ...(sessions.length > 0 ? { sessions } : {}),
    };
    if (isPrivateChatKind(item.kind)) {
      if (!item.member) continue;
      entries.push({
        type: 'direct',
        key: `direct:${item.thread_id}`,
        spaceId: item.space_id || unassignedSpaceId || item.thread_id,
        name: item.member.name || item.name || '',
        member: sidebarMemberToSpaceMember(item.member),
        fromSpace: false,
        ...meta,
      });
    } else {
      entries.push({
        type: 'group',
        key: `group:${item.thread_id}`,
        // Group messages/posts address the thread id as the space id.
        spaceId: item.thread_id,
        name: item.name || '',
        members: (item.members_preview ?? []).map(sidebarMemberToSpaceMember),
        memberCount: item.member_count,
        ...meta,
      });
    }
  }
  return entries;
}

/**
 * Single data adapter for the left chat list. Today it derives entries from
 * `space.list` + per-space member rosters; swap the body for the combined
 * chat-list endpoint once the backend ships it (type, name, tag color, last
 * preview, unread, first 4 non-user avatars, sorted by recent activity).
 *
 * Rules: a space with exactly one non-user agent member is a private chat;
 * any other space is a group chat. Members of the unassigned (direct) space
 * are each their own private chat.
 */
export function buildChatList(input: {
  /** `thread.listSidebar` items; when present they win over derivation. */
  sidebarItems?: readonly SidebarItem[] | null;
  spaces: readonly ChatListSpace[];
  membersBySpace: Readonly<Record<string, readonly SpaceMember[] | undefined>>;
  unassignedSpaceId?: string;
  unassignedMembers?: readonly SpaceMember[];
}): ChatListEntry[] {
  if (input.sidebarItems) {
    return chatListFromSidebar(input.sidebarItems, input.unassignedSpaceId);
  }
  const entries: ChatListEntry[] = [];
  for (const space of input.spaces) {
    const roster = agentRoster([
      ...(input.membersBySpace[space.space_id] ?? []),
    ]);
    const isPrivate = space.kind
      ? isPrivateChatKind(space.kind) && roster.length > 0
      : spaceKindId(undefined, space.space_id) === 'person2bot' ||
        roster.length === 1;
    if (isPrivate) {
      entries.push({
        type: 'direct',
        key: `direct:${space.space_id}`,
        spaceId: space.space_id,
        name: displayName(roster[0]),
        member: roster[0],
        fromSpace: true,
      });
    } else {
      entries.push({
        type: 'group',
        key: `group:${space.space_id}`,
        spaceId: space.space_id,
        name: space.name,
        members: roster,
      });
    }
  }
  if (input.unassignedSpaceId) {
    for (const member of agentRoster([...(input.unassignedMembers ?? [])])) {
      entries.push({
        type: 'direct',
        key: `direct:${input.unassignedSpaceId}:${member.member_id ?? member.conversation_id ?? displayName(member)}`,
        spaceId: input.unassignedSpaceId,
        name: displayName(member),
        member,
        fromSpace: false,
      });
    }
  }
  return entries;
}

/**
 * Resolve which private-chat row to select after creating a member. Prefers
 * the private thread/session id returned by member creation; otherwise finds
 * the member's 1:1 chat in the list; otherwise synthesises a `direct:` target.
 *
 * `spaceId` is the DM thread id whenever it is known (`direct:<member_id>`),
 * so the message pane never opens the unassigned/group roster.
 */
export function resolvePrivateChatTarget(input: {
  created:
    | {
        identity_member_id?: string;
        direct_thread_id?: string;
        conversation_id?: string;
        is_supervisor?: boolean;
        /** Legacy fields. */
        member_id?: string;
        nickname?: string;
        private_thread_id?: string;
        private_conversation_id?: string;
      }
    | null
    | undefined;
  fallbackNickname: string;
  directSpaceId: string;
  chatList: readonly ChatListEntry[];
}): { spaceId: string; member: SpaceMember; threadId?: string } {
  const created = input.created ?? {};
  const conversationId =
    created.conversation_id || created.private_conversation_id || undefined;
  const memberId = created.identity_member_id || created.member_id;
  const threadId =
    created.direct_thread_id ||
    created.private_thread_id ||
    (memberId ? `direct:${memberId}` : undefined);
  const member: SpaceMember = {
    kind: 'agent',
    member_id: memberId,
    ...(memberId ? { identity_member_id: memberId } : {}),
    nickname: created.nickname || input.fallbackNickname,
    conversation_id: conversationId,
    ...(typeof created.is_supervisor === 'boolean'
      ? { is_supervisor: created.is_supervisor }
      : {}),
  };
  const directRows = input.chatList.filter(
    (entry): entry is Extract<ChatListEntry, { type: 'direct' }> =>
      entry.type === 'direct'
  );
  const found =
    (threadId && directRows.find((entry) => entry.threadId === threadId)) ||
    directRows.find(
      (entry) =>
        (memberId &&
          (entry.member.member_id === memberId ||
            entry.member.identity_member_id === memberId)) ||
        (conversationId && entry.member.conversation_id === conversationId)
    );
  const resolvedThread =
    found?.threadId ||
    threadId ||
    (found?.member.identity_member_id
      ? `direct:${found.member.identity_member_id}`
      : found?.member.member_id
        ? `direct:${found.member.member_id}`
        : undefined);
  if (found) {
    return {
      spaceId: resolvedThread || found.spaceId,
      member: found.member,
      threadId: resolvedThread,
    };
  }
  return {
    spaceId: resolvedThread || input.directSpaceId,
    member,
    threadId: resolvedThread,
  };
}

/** Private-chat (DM) thread id for a member, e.g. `direct:<identity_member_id>`. */
export function directThreadIdFor(
  member:
    | {
        member_id?: string | null;
        identity_member_id?: string | null;
        direct_thread_id?: string | null;
        private_thread_id?: string | null;
      }
    | null
    | undefined,
  threadId?: string | null
): string | null {
  if (threadId && threadId.startsWith('direct:')) return threadId;
  const explicit = member?.direct_thread_id || member?.private_thread_id;
  if (explicit && explicit.startsWith('direct:')) return explicit;
  const identityId = member?.identity_member_id || member?.member_id;
  return identityId ? `direct:${identityId}` : null;
}

/** A DM message the user sent that the backend has not listed yet (busy member). */
export type PendingDirectMessage = {
  operationId: string;
  threadId: string;
  content: string;
  createdAt: number;
};

type ListedDirectMessage = {
  seq: number;
  operationId?: string | null;
  operation_id?: string | null;
  envelope?: (SpaceEnvelopeParties & { content?: string }) | null;
};

function isListedUserEnvelope(
  envelope: ListedDirectMessage['envelope']
): boolean {
  if (!envelopeSenderRaw(envelope)) return true;
  return messageAuthor(envelope) === COPY.you;
}

/**
 * Drop pending DM messages that have arrived in `listMessages`, matching by
 * operationId first and otherwise by identical user content (each listed
 * message consumes at most one pending entry).
 */
export function reconcilePendingDirectMessages(
  pending: ReadonlyArray<PendingDirectMessage>,
  listed: ReadonlyArray<ListedDirectMessage>
): PendingDirectMessage[] {
  if (pending.length === 0) return [];
  const ops = new Set<string>();
  const contents: string[] = [];
  for (const message of listed) {
    const op = message.operationId ?? message.operation_id;
    if (op) ops.add(op);
    else if (isListedUserEnvelope(message.envelope)) {
      contents.push((message.envelope?.content ?? '').trim());
    }
  }
  const remaining: PendingDirectMessage[] = [];
  for (const item of pending) {
    if (ops.has(item.operationId)) continue;
    const index = contents.indexOf(item.content.trim());
    if (index >= 0) {
      contents.splice(index, 1);
      continue;
    }
    remaining.push(item);
  }
  return remaining;
}

/**
 * Title for a member session tab. Group threads use the group name; private
 * chats use the member name. The session itself is still that member's
 * hidden conversation for the thread.
 */
export function memberTabTitle(
  memberName: string,
  thread: { kind?: string | null; name?: string | null } | null | undefined
): string {
  const groupName = thread?.name?.trim();
  return thread?.kind === 'group' && groupName ? groupName : memberName;
}

/** Marker wrapping the hidden DM greeting prompt. Session tab keeps the body. */
export const COLLAB_DM_BOOTSTRAP_PREFIX = '<dimo-private-bootstrap>';
export const COLLAB_DM_BOOTSTRAP_SUFFIX = '</dimo-private-bootstrap>';

export function isCollabDmBootstrapPrompt(
  text: string | null | undefined
): boolean {
  return String(text ?? '').includes(COLLAB_DM_BOOTSTRAP_PREFIX);
}

export function stripCollabDmBootstrapTags(text: string): string {
  return String(text ?? '')
    .replaceAll(COLLAB_DM_BOOTSTRAP_PREFIX, '')
    .replaceAll(COLLAB_DM_BOOTSTRAP_SUFFIX, '')
    .trim();
}

export function contactLastMessagePreview(
  entry: Pick<ChatListMeta, 'lastPreview'> | null | undefined,
  fallback?: string | null
): string {
  const preview = entry?.lastPreview?.trim() || fallback?.trim() || '';
  return isCollabDmBootstrapPrompt(preview) ? '' : preview;
}

/**
 * First hidden user turn for a newly created bot's private chat. Visible in
 * the session tab; the collaboration message area skips it so the bot appears
 * to greet first with ordinary assistant text.
 */
export function buildCollabDmBootstrapPrompt(input: {
  userName?: string;
  botName?: string;
  personaPrompt?: string | null;
  spaceId?: string | null;
  creatorName?: string | null;
  isMaster?: boolean;
  language?: string;
}): string {
  const isZh = (
    input.language ??
    i18n.resolvedLanguage ??
    i18n.language ??
    'en'
  )
    .toLowerCase()
    .startsWith('zh');
  const persona = input.personaPrompt?.trim() ?? '';
  const isMaster =
    Boolean(input.isMaster) ||
    persona === DEFAULT_MASTER_BOT_PERSONA_PROMPT ||
    persona === DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN ||
    (input.botName?.trim() === DEFAULT_MASTER_BOT_NAME &&
      (persona.includes('主管 Bot') || persona.includes('Supervisor Bot')));
  const rawCreator = input.creatorName?.trim() ?? '';
  const creator =
    rawCreator &&
    !['你', '用户', 'User', 'user', 'Person', 'person', 'You', 'you'].includes(
      rawCreator
    )
      ? rawCreator
      : '';
  const body = isZh
    ? isMaster
      ? '你刚被设为用户的总管 Bot。请用一两句简短的话向用户打个招呼：说明你会帮用户统筹管理 Bot 团队，有需要决策的事都可以找你；再用一个简短的问题询问最想先让团队帮什么忙。\n如果人设另有说明，以人设为准。'
      : creator
        ? `${creator} 刚为用户创建了你。请用一句简短的话向用户打个招呼，再用一个简短的问题询问从哪里开始，保持简短。\n如果人设另有说明，以人设为准。`
        : '用户刚创建了你。请用一句简短的话向用户打个招呼，再用一个简短的问题询问接下来重点做什么。\n如果人设另有说明，以人设为准。'
    : isMaster
      ? "You have just been appointed as the user's Supervisor Bot. Greet the user in 1–2 concise sentences: explain that you coordinate and manage their Bot team and are ready whenever they need decisions or delegation, then ask one brief question about what they would like the team to tackle first.\nIf your persona specifies otherwise, follow your persona."
      : creator
        ? `${creator} just created you for the user. Greet the user in one concise sentence, then ask one brief question about where to start. Keep it brief.\nIf your persona specifies otherwise, follow your persona.`
        : 'The user just created you. Greet the user in one concise sentence, then ask one brief question about what to focus on next.\nIf your persona specifies otherwise, follow your persona.';
  return `${COLLAB_DM_BOOTSTRAP_PREFIX}\n${body}\n${COLLAB_DM_BOOTSTRAP_SUFFIX}`;
}

export type ActiveDirectChat = {
  spaceId: string;
  memberKey: string;
  threadId: string;
  name: string;
};

export type SpaceSessionState = {
  selectedId: string;
  selectedMemberKey: string;
  activeDirect: ActiveDirectChat | null;
  expanded: Record<string, boolean>;
  error: string;
};

export const INITIAL_SPACE_SESSION_STATE: SpaceSessionState = {
  selectedId: '',
  selectedMemberKey: '',
  activeDirect: null,
  expanded: {},
  error: '',
};

export type SpaceSessionAction =
  | { type: 'workspace-reset' }
  | {
      type: 'select-space';
      spaceId: string;
      expanded?: boolean;
    }
  | {
      type: 'open-private-chat';
      spaceId: string;
      memberKey: string;
      threadId: string | null;
      name: string;
    }
  | { type: 'set-selected-id'; selectedId: string }
  | { type: 'set-selected-member-key'; selectedMemberKey: string }
  | { type: 'set-active-direct'; activeDirect: ActiveDirectChat | null }
  | {
      type: 'set-expanded';
      expanded: Record<string, boolean>;
    }
  | {
      type: 'toggle-expanded';
      spaceId: string;
      expanded: boolean;
    }
  | { type: 'set-error'; error: string }
  | {
      type: 'apply';
      apply: (state: SpaceSessionState) => SpaceSessionState;
    };

export function spaceSessionReducer(
  state: SpaceSessionState,
  action: SpaceSessionAction
): SpaceSessionState {
  switch (action.type) {
    case 'workspace-reset':
      return INITIAL_SPACE_SESSION_STATE;
    case 'select-space':
      return {
        ...state,
        selectedId: action.spaceId,
        selectedMemberKey: '',
        activeDirect: null,
        expanded: {
          ...state.expanded,
          [action.spaceId]: action.expanded ?? true,
        },
      };
    case 'open-private-chat':
      return {
        ...state,
        selectedId: action.spaceId,
        selectedMemberKey: action.memberKey,
        activeDirect: action.threadId
          ? {
              spaceId: action.spaceId,
              memberKey: action.memberKey,
              threadId: action.threadId,
              name: action.name,
            }
          : null,
      };
    case 'set-selected-id':
      return { ...state, selectedId: action.selectedId };
    case 'set-selected-member-key':
      return { ...state, selectedMemberKey: action.selectedMemberKey };
    case 'set-active-direct':
      return { ...state, activeDirect: action.activeDirect };
    case 'set-expanded':
      return { ...state, expanded: action.expanded };
    case 'toggle-expanded':
      return {
        ...state,
        expanded: { ...state.expanded, [action.spaceId]: action.expanded },
      };
    case 'set-error':
      return { ...state, error: action.error };
    case 'apply':
      return action.apply(state);
    default:
      return state;
  }
}
