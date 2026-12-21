import i18n from '@/i18n';
import type {
  ProvisionedBotEntry,
  ProvisionedGroupEntry,
  ProvisionedGroupMemberSummary,
  SpaceSystemEvent,
  SpaceTurnProvisionActivity,
} from './space/types';
import { COPY } from './spaceModelCopyAndTags';

export function uniqueBotsForGroupMemberPicker(input: {
  directMembers?: readonly SpaceMember[];
  unassignedMembers?: readonly SpaceMember[];
  membersBySpace?: Readonly<Record<string, readonly SpaceMember[] | undefined>>;
  activeSpaceIds?: ReadonlySet<string>;
  excludeConversationIds?: ReadonlySet<string>;
}): SpaceMember[] {
  const exclude = input.excludeConversationIds ?? new Set<string>();
  const canonical: Array<{ member: SpaceMember; excluded: boolean }> = [];

  const isExcluded = (member: SpaceMember): boolean => {
    const ids = [
      member.conversation_id,
      member.private_conversation_id,
      member.member_id,
      member.identity_member_id,
    ];
    return ids.some((raw) => {
      const id = String(raw ?? '').trim();
      return Boolean(id) && exclude.has(id);
    });
  };

  const isSameBot = (
    existing: SpaceMember,
    candidate: SpaceMember
  ): boolean => {
    if (matchesSpaceMemberIdentity(existing, candidate)) return true;
    const existingPrivate = String(
      existing.private_conversation_id ?? ''
    ).trim();
    const candidatePrivate = String(
      candidate.private_conversation_id ?? ''
    ).trim();
    const existingConv = String(existing.conversation_id ?? '').trim();
    const candidateConv = String(candidate.conversation_id ?? '').trim();
    if (
      (existingPrivate &&
        (existingPrivate === candidateConv ||
          existingPrivate === candidatePrivate)) ||
      (candidatePrivate && candidatePrivate === existingConv)
    ) {
      return true;
    }
    return false;
  };

  const push = (member: SpaceMember | null | undefined) => {
    if (!member || member.kind === 'user') return;
    if (Number(member.visible_to_agents) === 0) return;
    const conversationId = String(member.conversation_id ?? '').trim();
    const memberId = String(member.member_id ?? '').trim();
    if (!conversationId && !memberId) return;
    const excluded = isExcluded(member);
    const existingEntry = canonical.find((entry) =>
      isSameBot(entry.member, member)
    );
    if (existingEntry) {
      if (excluded) existingEntry.excluded = true;
      return;
    }
    canonical.push({ member, excluded });
  };

  for (const member of input.directMembers ?? []) push(member);
  for (const member of input.unassignedMembers ?? []) push(member);
  for (const [spaceId, members] of Object.entries(input.membersBySpace ?? {})) {
    if (input.activeSpaceIds && !input.activeSpaceIds.has(spaceId)) continue;
    for (const member of members ?? []) push(member);
  }
  return canonical
    .filter((entry) => !entry.excluded)
    .map((entry) => entry.member);
}

export type SpaceEnvelopeParties = {
  sender?: string;
  to?: readonly string[] | null;
  summary?: string;
  content?: string;
  conversation_id?: string;
  conversationId?: string;
  spaceEvent?: SpaceSystemEvent | null;
  provisionActivity?: SpaceTurnProvisionActivity | null;
};

const CONVERSATION_ID_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function envelopeSenderRaw(
  envelope: SpaceEnvelopeParties | null | undefined
): string {
  return String(envelope?.sender ?? '').trim();
}

export function isSystemPartyName(value: string | null | undefined): boolean {
  return (
    String(value ?? '')
      .trim()
      .toLowerCase() === 'system'
  );
}

export function parseEnvelopePartyName(raw: unknown): string {
  let value = String(raw ?? '').trim();
  if (!value) return '';
  if (value.startsWith('@')) value = value.slice(1).trim();
  if (!value) return '';
  const lower = value.toLowerCase();
  if (lower === 'system') return 'system';
  if (
    lower === 'user' ||
    lower === 'person' ||
    value === '你' ||
    value === '用户'
  ) {
    return 'Person';
  }
  return value;
}

export function envelopeRecipientNames(
  envelope: SpaceEnvelopeParties | null | undefined
): string[] {
  const to = envelope?.to;
  if (!Array.isArray(to)) return [];
  const names: string[] = [];
  const seen = new Set<string>();
  for (const item of to) {
    const name = parseEnvelopePartyName(item);
    if (!name || seen.has(name)) continue;
    seen.add(name);
    names.push(name);
  }
  return names;
}

export function resolveMessageConversationId(
  envelope: SpaceEnvelopeParties | null | undefined,
  members: ReadonlyArray<SpaceMember> | null | undefined
): string {
  const direct = String(
    envelope?.conversation_id ?? envelope?.conversationId ?? ''
  ).trim();
  if (CONVERSATION_ID_RE.test(direct)) return direct;
  const author = messageAuthor(envelope);
  if (!author || author === COPY.you) return '';
  const matched = agentRoster(members ? [...members] : []).find(
    (member) => String(member.nickname ?? '').trim() === author
  );
  return String(matched?.conversation_id ?? '').trim();
}

export type SpaceMember = {
  nickname?: string;
  kind?: string;
  visible_to_agents?: number;
  conversation_id?: string | null;
  /**
   * Seat row UUID in `space.listMembers` (`collaboration_space_members.member_id`),
   * or persistent bot identity ID when mapped from `SidebarMember`.
   */
  member_id?: string;
  /**
   * Persistent cross-space bot identity ID (`collaboration_members.id`),
   * preserved separately from per-space seat `member_id`.
   */
  identity_member_id?: string | null;
  direct_thread_id?: string | null;
  private_thread_id?: string | null;
  private_conversation_id?: string | null;
  agent?: string | null;
  agent_id?: string | null;
  model?: string | null;
  model_label?: string | null;
  /** Whether this bot is the workspace Supervisor (主管/总管). */
  is_supervisor?: boolean;
};

export function normalizeMemberNickname(
  nickname: string | null | undefined
): string {
  return String(nickname ?? '')
    .trim()
    .toLowerCase();
}

export function resolveMemberIdentityId(
  member:
    | {
        identity_member_id?: string | null;
        member_id?: string | null;
      }
    | null
    | undefined
): string {
  return String(member?.identity_member_id || member?.member_id || '').trim();
}

export function matchesSpaceMemberIdentity(
  candidate: {
    conversation_id?: string | null;
    member_id?: string | null;
    identity_member_id?: string | null;
    nickname?: string | null;
    name?: string | null;
    kind?: string | null;
  },
  target: {
    conversationId?: string | null;
    conversation_id?: string | null;
    memberId?: string | null;
    member_id?: string | null;
    identityMemberId?: string | null;
    identity_member_id?: string | null;
    nickname?: string | null;
  }
): boolean {
  const convId = String(
    target.conversationId ?? target.conversation_id ?? ''
  ).trim();
  if (convId && candidate.conversation_id === convId) {
    return true;
  }
  const targetIds = new Set(
    [
      target.memberId,
      target.member_id,
      target.identityMemberId,
      target.identity_member_id,
    ]
      .map((id) => String(id ?? '').trim())
      .filter(Boolean)
  );
  if (targetIds.size > 0) {
    const candMemberId = String(candidate.member_id ?? '').trim();
    const candIdentityId = String(candidate.identity_member_id ?? '').trim();
    if (
      (candMemberId && targetIds.has(candMemberId)) ||
      (candIdentityId && targetIds.has(candIdentityId))
    ) {
      return true;
    }
  }
  const targetNick = normalizeMemberNickname(target.nickname);
  if (targetNick) {
    const isAgentOrPreview = !candidate.kind || candidate.kind === 'agent';
    const candNick = normalizeMemberNickname(
      candidate.nickname ?? candidate.name
    );
    if (isAgentOrPreview && candNick && candNick === targetNick) {
      return true;
    }
  }
  return false;
}

export type DeliveryReceiptState =
  | 'queued'
  | 'processing'
  | 'replied'
  | 'passed'
  | 'timed_out'
  | 'cancelled'
  | 'failed'
  | 'limit_reached';

export type DeliveryReceipt = {
  conversation_id?: string;
  nickname?: string;
  delivered?: string;
  state?: DeliveryReceiptState | string;
  input_id?: string | null;
  error_code?: string | null;
  outcome?: string | null;
  deadline_at?: string | null;
  cross_chat?: boolean;
  turn_id?: string | null;
  round_id?: string | null;
  round_ordinal?: number | null;
  round_state?: string | null;
};

export type CollaborationSpaceEventKind =
  | 'message'
  | 'roster'
  | 'space'
  | 'turn';

export type CollaborationSpaceChangedPayload = {
  workspaceId: string;
  spaceId: string;
  seq?: number;
  memberId?: string;
  kind?: CollaborationSpaceEventKind | string;
  generation?: number;
};

export type SpaceEventRecord = {
  spaceId?: string;
  space_id?: string;
  seq: number;
  kind: CollaborationSpaceEventKind | string;
  messageId?: string | null;
  message_id?: string | null;
  payload?: Record<string, unknown> | null;
  createdAt?: string;
  created_at?: string;
};

export type SpaceEventsPage = {
  spaceId: string;
  generation: number;
  events: SpaceEventRecord[];
  nextSeq: number;
  reset?: boolean;
};

const MENTION_TAIL = /(?:^|\s)@([^\s@]*)$/;
const MENTION_ALL_TOKENS = new Set([
  '全体',
  '全体成员',
  '所有人',
  'all',
  'everyone',
]);
const MENTION_ALL_LIST = ['全体成员', 'everyone', '所有人', '全体', 'all'];

function hasMentionBoundaryAfter(
  token: string,
  nextChar: string | undefined
): boolean {
  if (!nextChar) return true;
  const lastChar = token[token.length - 1] ?? '';
  if (/[A-Za-z0-9_]/.test(lastChar)) {
    return !/[A-Za-z0-9_]/.test(nextChar);
  }
  return true;
}

function stripCodeForMentionScan(input: string): string {
  return input
    .replace(/```[\s\S]*?```/g, (segment) => ' '.repeat(segment.length))
    .replace(/`[^`\r\n]*`/g, (segment) => ' '.repeat(segment.length));
}

function scanSpaceMentions(
  text: string | null | undefined,
  members: SpaceMember[] | null | undefined
): { matched: string[]; stray: string[] } {
  const raw = stripCodeForMentionScan(String(text ?? ''));
  if (!raw.includes('@')) {
    return { matched: [], stray: [] };
  }
  const knownNames = [
    ...new Set(
      agentRoster(members)
        .map((member) => String(member.nickname ?? '').trim())
        .filter(Boolean)
    ),
  ].sort((left, right) => right.length - left.length);
  const knownSet = new Set(knownNames);
  const matched: string[] = [];
  const seenMatched = new Set<string>();
  const stray: string[] = [];

  for (let i = 0; i < raw.length; i += 1) {
    if (raw[i] !== '@') continue;
    const prev = i > 0 ? raw[i - 1] : '';
    if (prev && /[A-Za-z0-9_@]/.test(prev)) continue;
    const after = raw.slice(i + 1);
    if (!after) continue;

    let matchedKnown: string | null = null;
    for (const name of knownNames) {
      if (
        after.startsWith(name) &&
        hasMentionBoundaryAfter(name, after[name.length])
      ) {
        matchedKnown = name;
        break;
      }
    }
    if (matchedKnown) {
      if (!seenMatched.has(matchedKnown)) {
        seenMatched.add(matchedKnown);
        matched.push(matchedKnown);
      }
      i += matchedKnown.length;
      continue;
    }

    let matchedBroadcast: string | null = null;
    const afterLower = after.toLowerCase();
    for (const token of MENTION_ALL_LIST) {
      if (
        afterLower.startsWith(token) &&
        hasMentionBoundaryAfter(token, after[token.length])
      ) {
        matchedBroadcast = after.slice(0, token.length);
        break;
      }
    }
    if (matchedBroadcast) {
      i += matchedBroadcast.length;
      continue;
    }

    const fallback = /^([^\s@,，:：.。!！？?;；)）\]】]+)/.exec(after);
    const token = fallback?.[1] ?? '';
    if (!token) continue;
    if (
      !MENTION_ALL_TOKENS.has(token.toLowerCase()) &&
      !isHumanPersonLabel(token) &&
      !knownSet.has(token)
    ) {
      stray.push(token);
    }
    i += token.length;
  }

  return { matched, stray };
}

export function displayName(member: SpaceMember | null | undefined): string {
  if (!member || member.kind === 'user') return COPY.you;
  return String(member.nickname ?? '');
}

export function agentRoster(
  members: SpaceMember[] | null | undefined
): SpaceMember[] {
  return (Array.isArray(members) ? members : []).filter(
    (member) =>
      member &&
      member.kind === 'agent' &&
      Number(member.visible_to_agents) !== 0
  );
}

export function sortMembersLeadFirst<T extends { member_id?: string }>(
  members: readonly T[],
  leadMemberId?: string | null
): T[] {
  const lead = String(leadMemberId ?? '').trim();
  if (!lead) return [...members];
  return [...members].sort((left, right) => {
    const leftLead = String(left.member_id ?? '').trim() === lead ? 0 : 1;
    const rightLead = String(right.member_id ?? '').trim() === lead ? 0 : 1;
    return leftLead - rightLead;
  });
}

export function mentionQuery(text: string | null | undefined): string | null {
  const match = MENTION_TAIL.exec(String(text ?? ''));
  return match ? match[1] : null;
}

export function mentionSuggestions(
  text: string | null | undefined,
  members: SpaceMember[] | null | undefined
): SpaceMember[] {
  const query = mentionQuery(text);
  if (query == null) return [];
  return agentRoster(members).filter((member) =>
    String(member.nickname ?? '').startsWith(query)
  );
}

export function mentionNicknames(
  text: string | null | undefined,
  members: SpaceMember[] | null | undefined
): string[] {
  return scanSpaceMentions(text, members).matched;
}

export function deliveryFailureCopy(
  receipts: DeliveryReceipt[] | null | undefined
): string {
  if (!Array.isArray(receipts) || receipts.length === 0) return '';
  const failed = receipts.filter(
    (receipt) =>
      receipt &&
      (receipt.delivered === 'failed' ||
        (typeof receipt.error_code === 'string' && receipt.error_code))
  );
  if (failed.length === 0) return '';
  return failed.length === receipts.length
    ? COPY.noneDelivered
    : COPY.partialDelivered;
}

export function receiptStatusCopy(
  receipt: DeliveryReceipt | null | undefined,
  labels: {
    queued?: string;
    claimed?: string;
    failed?: string;
    passed?: string;
    timedOut?: string;
    cancelled?: string;
    replied?: string;
  } = {}
): string {
  const state = String(receipt?.state ?? '');
  if (state === 'passed') return labels.passed ?? COPY.receiptPassed;
  if (state === 'timed_out') return labels.timedOut ?? COPY.receiptTimedOut;
  if (state === 'cancelled') return labels.cancelled ?? COPY.receiptCancelled;
  if (state === 'replied') return labels.replied ?? COPY.receiptReplied;
  const delivered = String(receipt?.delivered ?? '');
  const hasError =
    state === 'failed' ||
    delivered === 'failed' ||
    (typeof receipt?.error_code === 'string' &&
      Boolean(receipt.error_code) &&
      state !== 'cancelled' &&
      state !== 'timed_out' &&
      state !== 'passed');
  if (hasError) return labels.failed ?? COPY.receiptFailed;
  if (
    delivered === 'dispatched' ||
    delivered === 'claimed' ||
    delivered === 'started' ||
    state === 'processing'
  ) {
    return labels.claimed ?? COPY.receiptClaimed;
  }
  return labels.queued ?? COPY.receiptQueued;
}

export function resolveMessageReceipts(
  envelope: SpaceEnvelopeParties | null | undefined,
  explicitReceipts: ReadonlyArray<DeliveryReceipt> | null | undefined
): DeliveryReceipt[] {
  if (Array.isArray(explicitReceipts) && explicitReceipts.length > 0) {
    return [...explicitReceipts];
  }
  const derived: DeliveryReceipt[] = [];
  const seen = new Set<string>();
  for (const name of envelopeRecipientNames(envelope)) {
    if (isHumanPersonLabel(name) || isSystemPartyName(name) || seen.has(name)) {
      continue;
    }
    seen.add(name);
    derived.push({
      nickname: name,
      delivered: 'claimed',
    });
  }
  return derived;
}

export function isMemberWorking(conv?: {
  turn_in_flight?: boolean;
  status?: string | null;
}): boolean {
  return Boolean(conv?.turn_in_flight || conv?.status === 'inprogress');
}

export function formatWorkingMembersCopy(
  names: readonly string[],
  suffix = COPY.workingNow
): string {
  const nicks = names.map((name) => name.trim()).filter(Boolean);
  if (nicks.length === 0) return '';
  const phrase = suffix.trim();
  const isZh = (i18n.resolvedLanguage ?? i18n.language ?? '')
    .toLowerCase()
    .startsWith('zh');
  const joined =
    nicks.length === 1
      ? nicks[0]
      : isZh
        ? nicks.length === 2
          ? `${nicks[0]}和${nicks[1]}`
          : `${nicks.slice(0, -1).join('、')}和${nicks[nicks.length - 1]}`
        : nicks.length === 2
          ? `${nicks[0]} and ${nicks[1]}`
          : `${nicks.slice(0, -1).join(', ')}, and ${nicks[nicks.length - 1]}`;
  return phrase ? `${joined} ${phrase}` : joined;
}

function receiptLooksFailed(
  receipt: DeliveryReceipt | null | undefined
): boolean {
  if (!receipt) return false;
  const state = String(receipt.state ?? '');
  if (state === 'failed') return true;
  if (
    state === 'passed' ||
    state === 'timed_out' ||
    state === 'cancelled' ||
    state === 'replied' ||
    state === 'processing' ||
    state === 'queued' ||
    state === 'limit_reached'
  ) {
    return false;
  }
  return (
    receipt.delivered === 'failed' ||
    (typeof receipt.error_code === 'string' && Boolean(receipt.error_code))
  );
}

export type RoundProgressSummary = {
  completed: number;
  total: number;
  state: string;
  label: string;
};

export function isReceiptRoundTerminal(
  receipt: DeliveryReceipt | null | undefined
): boolean {
  if (!receipt) return false;
  const state = String(receipt.state ?? '');
  return (
    state === 'replied' ||
    state === 'passed' ||
    state === 'timed_out' ||
    state === 'cancelled' ||
    state === 'failed' ||
    receiptLooksFailed(receipt)
  );
}

export function formatRoundProgress(
  receipts: ReadonlyArray<DeliveryReceipt> | null | undefined
): RoundProgressSummary | null {
  if (!Array.isArray(receipts) || receipts.length < 2) return null;
  const hasRound = receipts.some(
    (receipt) =>
      Boolean(receipt?.round_id) ||
      (typeof receipt?.round_ordinal === 'number' &&
        Number.isFinite(receipt.round_ordinal))
  );
  if (!hasRound) return null;
  const total = receipts.length;
  const completed = receipts.filter((receipt) =>
    isReceiptRoundTerminal(receipt)
  ).length;
  const explicitState = receipts.find((receipt) =>
    Boolean(receipt?.round_state)
  )?.round_state;
  const state = String(
    explicitState || (completed >= total ? 'closed' : 'open')
  );
  return {
    completed,
    total,
    state,
    label: i18n.t('panels:collabCopy.membersRepliedProgress', {
      completed,
      total,
    }),
  };
}

/**
 * Resolve Telegram-style checkmark status for a message container:
 * - 'sent' (1 check): queued, passed, timed out, cancelled, or round still in progress
 * - 'delivered' (2 overlapping checks): processing or replied (and round finished if applicable)
 * - null: delivery failed (show error receipt instead)
 */
export function resolveMessageDeliveryStatus(
  receipts: ReadonlyArray<DeliveryReceipt> | null | undefined
): 'sent' | 'delivered' | null {
  if (Array.isArray(receipts)) {
    if (receipts.length === 0) return 'sent';
    if (receipts.some(receiptLooksFailed)) return null;
    const roundProgress = formatRoundProgress(receipts);
    if (
      roundProgress &&
      (roundProgress.state === 'open' ||
        roundProgress.state === 'closing' ||
        roundProgress.completed < roundProgress.total)
    ) {
      return 'sent';
    }
    const anyDelivered = receipts.some((receipt) => {
      const delivered = String(receipt?.delivered ?? '');
      const state = String(receipt?.state ?? '');
      return (
        delivered === 'claimed' ||
        delivered === 'dispatched' ||
        delivered === 'started' ||
        state === 'processing' ||
        state === 'replied'
      );
    });
    return anyDelivered ? 'delivered' : 'sent';
  }
  return 'delivered';
}

export type CrossChatInteractionRecord = {
  id: string;
  sourceChatKey: string;
  sourceSpaceId: string;
  sourceMemberNickname: string;
  targetMemberNickname: string;
  createdAt: number;
};

export type CrossChatPeerKind = 'member' | 'group';

export type CrossChatPeer = {
  kind: CrossChatPeerKind;
  name: string;
  id?: string;
};

function parseCrossChatPeer(raw: unknown): CrossChatPeer | null {
  if (raw && typeof raw === 'object' && !Array.isArray(raw)) {
    const record = raw as {
      kind?: unknown;
      name?: unknown;
      id?: unknown;
      nickname?: unknown;
    };
    const kind = record.kind === 'group' ? 'group' : 'member';
    const name = parseEnvelopePartyName(
      record.name ?? record.nickname ?? record.id
    );
    if (!name) return null;
    const id = String(record.id ?? '').trim();
    return id ? { kind, name, id } : { kind, name };
  }
  const name = parseEnvelopePartyName(raw);
  return name ? { kind: 'member', name } : null;
}

function parseCrossChatPeers(input: unknown): CrossChatPeer[] {
  const items = Array.isArray(input) ? input : input == null ? [] : [input];
  const seen = new Set<string>();
  const out: CrossChatPeer[] = [];
  for (const item of items) {
    const peer = parseCrossChatPeer(item);
    if (!peer) continue;
    const key = `${peer.kind}:${peer.id ?? peer.name}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(peer);
  }
  return out;
}

export function extractEnvelopeCrossChatMeta(
  envelope:
    | {
        crossChatSentTo?: unknown;
        cross_chat_sent_to?: unknown;
        crossChatReceivedFrom?: unknown;
        cross_chat_received_from?: unknown;
        crossChatReplyReceivedFrom?: unknown;
        cross_chat_reply_received_from?: unknown;
      }
    | null
    | undefined
): {
  sentTo: CrossChatPeer[];
  receivedFrom: CrossChatPeer[];
  replyReceivedFrom: CrossChatPeer[];
} {
  if (!envelope) {
    return { sentTo: [], receivedFrom: [], replyReceivedFrom: [] };
  }
  return {
    sentTo: parseCrossChatPeers(
      envelope.crossChatSentTo ?? envelope.cross_chat_sent_to
    ),
    receivedFrom: parseCrossChatPeers(
      envelope.crossChatReceivedFrom ?? envelope.cross_chat_received_from
    ),
    replyReceivedFrom: parseCrossChatPeers(
      envelope.crossChatReplyReceivedFrom ??
        envelope.cross_chat_reply_received_from
    ),
  };
}

export function postRecipients(
  text: string | null | undefined,
  members: SpaceMember[] | null | undefined
): string[] {
  return mentionNicknames(text, members);
}

export function strayMentions(
  text: string | null | undefined,
  members: SpaceMember[] | null | undefined
): string[] {
  return scanSpaceMentions(text, members).stray;
}

export function nicknameMissingNamed(nickname: string): string {
  return i18n.t('panels:collabCopy.nicknameMissingNamed', { nickname });
}

/** Names the unmatched @ tokens (up to three) and says how to fix the send. */
export function strayMentionError(names: readonly string[]): string {
  const shown = names
    .map((name) => name.trim())
    .filter((name) => name.length > 0)
    .slice(0, 3)
    .map((name) => (name.startsWith('@') ? name : `@${name}`));
  if (shown.length === 0) return COPY.nicknameMissing;
  return i18n.t('panels:collabCopy.strayMentionsMissing', {
    names: shown.join(', '),
  });
}

function notFoundSurfaceCopy(message: string): string {
  const trimmed = message.trim();
  const lower = trimmed.toLowerCase();
  const named = /nickname '([^']+)'/i.exec(trimmed)?.[1]?.trim();
  if (named) return nicknameMissingNamed(named);
  if (
    lower.includes('nickname was not found') ||
    lower.includes('nickname not found')
  ) {
    return COPY.nicknameMissing;
  }
  if (!trimmed || lower === 'not_found') return COPY.objectMissing;
  if (
    lower.includes('direct thread') ||
    lower.includes('thread was not found')
  ) {
    return COPY.threadMissing;
  }
  if (lower.includes('space was not found')) return COPY.spaceMissing;
  if (
    lower.includes('member was not found') ||
    lower.includes('member has no') ||
    lower.includes('member identity')
  ) {
    return COPY.memberMissing;
  }
  if (lower.includes('message was not found')) return COPY.messageMissing;
  if (lower.includes('collection')) return COPY.collectionMissing;
  if (lower.includes('turn was not found')) return COPY.turnMissing;
  if (lower.includes('card was not found')) return COPY.cardMissing;
  if (lower.includes('role was not found')) return COPY.roleMissing;
  if (lower.includes('team was not found')) return COPY.teamMissing;
  if (
    lower.includes('conversation was not found') ||
    lower.includes('conversation is not')
  ) {
    return COPY.conversationMissing;
  }
  if (lower.includes('memory topic')) return COPY.memoryMissing;
  return COPY.objectMissing;
}

export function userSendIsBroadcast(
  text: string | null | undefined,
  members: SpaceMember[] | null | undefined
): boolean {
  return (
    strayMentions(text, members).length === 0 &&
    postRecipients(text, members).length === 0
  );
}

export function insertMention(
  text: string | null | undefined,
  nickname: string
): string {
  const source = String(text ?? '');
  if (mentionQuery(source) == null) return `${source}@${nickname} `;
  return source.replace(/@[^\s@]*$/, `@${nickname} `);
}

export function parseSpaceSystemEvent(message: {
  origin?: string;
  envelope?: SpaceEnvelopeParties | null;
}): SpaceSystemEvent | null {
  const raw = message.envelope?.spaceEvent;
  if (!raw || typeof raw !== 'object') return null;
  const record = raw as Record<string, unknown>;
  const kind = String(record.kind ?? '').trim();
  if (kind === 'group_created') {
    const actorName =
      typeof record.actorName === 'string' ? record.actorName.trim() : '';
    const groupName =
      typeof record.groupName === 'string' ? record.groupName.trim() : '';
    const members = Array.isArray(record.members)
      ? record.members.map((item) => String(item ?? '').trim()).filter(Boolean)
      : [];
    return {
      kind: 'group_created',
      actorName: actorName || null,
      actorIsUser: Boolean(record.actorIsUser),
      groupName: groupName || null,
      members,
    };
  }
  if (kind === 'member_invited' || kind === 'member_joined') {
    const actorName =
      typeof record.actorName === 'string' ? record.actorName.trim() : '';
    const memberName =
      typeof record.memberName === 'string' ? record.memberName.trim() : '';
    return {
      kind,
      actorName: actorName || null,
      actorIsUser: Boolean(record.actorIsUser),
      memberName: memberName || null,
    };
  }
  return null;
}

export function formatSpaceSystemEventCopy(
  event: SpaceSystemEvent,
  fallbackContent?: string | null
): string {
  if (event.kind === 'group_created') {
    const group = String(event.groupName ?? '').trim();
    const members = (event.members ?? [])
      .map((item) => String(item ?? '').trim())
      .filter(Boolean);
    const membersList = members.join(', ');
    if (event.actorIsUser) {
      if (members.length > 0) {
        return i18n.t('panels:collabCopy.eventYouCreatedGroupWithMembers', {
          group,
          members: membersList,
        });
      }
      return i18n.t('panels:collabCopy.eventYouCreatedGroup', { group });
    }
    const actor = String(event.actorName ?? '').trim() || COPY.you;
    if (members.length > 0) {
      return i18n.t('panels:collabCopy.eventGroupCreatedWithMembers', {
        actor,
        group,
        members: membersList,
      });
    }
    return i18n.t('panels:collabCopy.eventGroupCreated', { actor, group });
  }
  const member = String(event.memberName ?? '').trim();
  if (!member) {
    return String(fallbackContent ?? '').trim();
  }
  if (event.kind === 'member_joined') {
    return i18n.t('panels:collabCopy.eventMemberJoined', { member });
  }
  if (event.actorIsUser) {
    return i18n.t('panels:collabCopy.eventMemberInvitedByUser', { member });
  }
  const actor = String(event.actorName ?? '').trim();
  if (actor && actor !== member) {
    return i18n.t('panels:collabCopy.eventMemberInvitedByActor', {
      actor,
      member,
    });
  }
  return i18n.t('panels:collabCopy.eventMemberJoined', { member });
}

export function isCollaborationLimitNotice(message: {
  origin?: string;
  envelope?: SpaceEnvelopeParties | null;
}): boolean {
  if (parseSpaceSystemEvent(message)) return false;
  if (message.envelope?.summary === 'space_event') return false;
  if (message.origin === 'system') return true;
  if (message.envelope?.summary === 'collaboration_limit') return true;
  return isSystemPartyName(envelopeSenderRaw(message.envelope));
}

export function isSpaceSystemNotice(message: {
  origin?: string;
  envelope?: SpaceEnvelopeParties | null;
}): boolean {
  return (
    isCollaborationLimitNotice(message) ||
    Boolean(parseSpaceSystemEvent(message)) ||
    message.envelope?.summary === 'space_event'
  );
}

export function extractProvisionActivity(
  envelope: SpaceEnvelopeParties | null | undefined
): SpaceTurnProvisionActivity | null {
  const raw = envelope?.provisionActivity;
  if (!raw || typeof raw !== 'object') return null;
  const record = raw as Record<string, unknown>;
  const botsRaw = Array.isArray(record.bots) ? record.bots : [];
  const bots: ProvisionedBotEntry[] = [];
  for (const item of botsRaw) {
    if (!item || typeof item !== 'object') continue;
    const bot = item as Record<string, unknown>;
    const nickname = String(bot.nickname ?? bot.name ?? '').trim();
    const identityMemberId =
      typeof bot.identityMemberId === 'string' && bot.identityMemberId.trim()
        ? bot.identityMemberId.trim()
        : typeof bot.memberId === 'string' && bot.memberId.trim()
          ? bot.memberId.trim()
          : null;
    if (!nickname && !identityMemberId) continue;
    bots.push({
      nickname: nickname || identityMemberId || '',
      identityMemberId,
      conversationId:
        typeof bot.conversationId === 'string' && bot.conversationId.trim()
          ? bot.conversationId.trim()
          : null,
      agentId:
        typeof bot.agentId === 'string' && bot.agentId.trim()
          ? bot.agentId.trim()
          : null,
      model:
        typeof bot.model === 'string' && bot.model.trim()
          ? bot.model.trim()
          : null,
      modelLabel:
        typeof bot.modelLabel === 'string' && bot.modelLabel.trim()
          ? bot.modelLabel.trim()
          : null,
      avatar: bot.avatar,
      color:
        typeof bot.color === 'string' && bot.color.trim()
          ? bot.color.trim()
          : null,
      status:
        typeof bot.status === 'string' && bot.status.trim()
          ? bot.status.trim()
          : null,
    });
  }
  const groupsRaw = Array.isArray(record.groups)
    ? record.groups
    : record.group && typeof record.group === 'object'
      ? [record.group]
      : [];
  const groups: ProvisionedGroupEntry[] = [];
  for (const rawGroup of groupsRaw) {
    if (!rawGroup || typeof rawGroup !== 'object') continue;
    const grp = rawGroup as Record<string, unknown>;
    const spaceId = String(grp.spaceId ?? '').trim();
    const name = String(grp.name ?? '').trim();
    if (!spaceId && !name) continue;
    const membersRaw = Array.isArray(grp.members) ? grp.members : [];
    const members: ProvisionedGroupMemberSummary[] = [];
    for (const m of membersRaw) {
      if (!m || typeof m !== 'object') continue;
      const entry = m as Record<string, unknown>;
      const mNick = String(entry.nickname ?? entry.name ?? '').trim();
      const mId =
        typeof entry.identityMemberId === 'string' &&
        entry.identityMemberId.trim()
          ? entry.identityMemberId.trim()
          : typeof entry.memberId === 'string' && entry.memberId.trim()
            ? entry.memberId.trim()
            : null;
      if (!mNick && !mId) continue;
      members.push({
        nickname: mNick || mId || '',
        identityMemberId: mId,
        avatar: entry.avatar,
        color:
          typeof entry.color === 'string' && entry.color.trim()
            ? entry.color.trim()
            : null,
      });
    }
    const memberCount =
      typeof grp.memberCount === 'number' && Number.isFinite(grp.memberCount)
        ? Math.max(0, Math.trunc(grp.memberCount))
        : members.length;
    groups.push({
      spaceId,
      name: name || spaceId,
      memberCount,
      members,
      status:
        typeof grp.status === 'string' && grp.status.trim()
          ? grp.status.trim()
          : null,
    });
  }
  if (bots.length === 0 && groups.length === 0) return null;
  return { bots, groups };
}

export function resolveMemberAgentModelDisplay(
  member:
    | Pick<SpaceMember, 'agent' | 'agent_id' | 'model' | 'model_label'>
    | null
    | undefined
): { agentId: string | null; modelLabel: string | null } {
  const agentId =
    String(member?.agent ?? member?.agent_id ?? '').trim() || null;
  const modelLabel =
    String(member?.model_label ?? member?.model ?? '').trim() || null;
  return { agentId, modelLabel };
}

const HUMAN_PERSON_LABELS = new Set(['user', 'person', 'you', '你']);

/** Person / User / You / 你 are the same human actor in space messages. */
export function isHumanPersonLabel(value: string | null | undefined): boolean {
  const raw = String(value ?? '').trim();
  if (!raw) return false;
  return HUMAN_PERSON_LABELS.has(raw.toLowerCase());
}

export function displayPersonLabel(value: string | null | undefined): string {
  const raw = String(value ?? '').trim();
  if (!raw) return '';
  return isHumanPersonLabel(raw) ? COPY.you : raw;
}

export function messageAuthor(
  envelope: SpaceEnvelopeParties | null | undefined
): string {
  const raw = envelopeSenderRaw(envelope);
  if (!raw || isSystemPartyName(raw)) return '';
  const name = parseEnvelopePartyName(raw);
  if (!name || isSystemPartyName(name)) return '';
  return displayPersonLabel(name);
}

export function collectionDirFromHostPayload(
  payload:
    | {
        collectionDir?: string | null;
        collection_dir?: string | null;
      }
    | null
    | undefined
): string {
  return String(payload?.collectionDir || payload?.collection_dir || '').trim();
}

export function sendErrorCopy(code: string): string {
  if (code === 'not_a_member') return COPY.notAMember;
  if (code === 'nickname_taken') return COPY.nicknameTaken;
  return '';
}

export function surfaceErrorCopy(cause: unknown): string {
  const record =
    cause && typeof cause === 'object'
      ? (cause as { code?: unknown; message?: unknown })
      : null;
  const code = record?.code != null ? String(record.code) : '';
  const message =
    cause instanceof Error
      ? cause.message
      : typeof cause === 'string'
        ? cause
        : record?.message != null
          ? String(record.message)
          : '';
  const normalizedMessage = message.trim().toLowerCase();
  if (
    code === 'not_found' ||
    normalizedMessage === 'not_found' ||
    normalizedMessage.includes('was not found')
  ) {
    return notFoundSurfaceCopy(message);
  }
  const known = sendErrorCopy(code) || sendErrorCopy(message);
  if (known) return known;
  if (
    code === 'capability_unimplemented' ||
    message.includes('is not exposed by the Host capability broker') ||
    message.includes('capability_unimplemented')
  ) {
    return COPY.controlsUnavailable;
  }
  return message || COPY.requestFailed;
}

export function integerInRange(
  value: unknown,
  min: number,
  max: number
): number | null {
  const parsed = Number(value);
  if (!Number.isInteger(parsed) || parsed < min || parsed > max) return null;
  return parsed;
}

export function parseSpaceChangedEvent(
  payload: unknown
): CollaborationSpaceChangedPayload | null {
  if (!payload || typeof payload !== 'object') return null;
  const record = payload as Record<string, unknown>;
  const workspaceId = String(
    record.workspaceId ?? record.workspace_id ?? ''
  ).trim();
  const spaceId = String(record.spaceId ?? record.space_id ?? '').trim();
  if (!workspaceId || !spaceId) return null;
  const rawSeq = record.seq;
  const seq =
    typeof rawSeq === 'number' && Number.isInteger(rawSeq) ? rawSeq : undefined;
  const rawMemberId = record.memberId ?? record.member_id;
  const memberId =
    typeof rawMemberId === 'string' && rawMemberId.trim()
      ? rawMemberId.trim()
      : undefined;
  const rawKind = record.kind;
  const kind =
    typeof rawKind === 'string' && rawKind.trim() ? rawKind.trim() : undefined;
  const rawGeneration = record.generation;
  const generation =
    typeof rawGeneration === 'number' && Number.isInteger(rawGeneration)
      ? rawGeneration
      : undefined;
  if (
    seq === undefined &&
    memberId === undefined &&
    kind === undefined &&
    generation === undefined
  ) {
    return null;
  }
  return {
    workspaceId,
    spaceId,
    ...(seq !== undefined ? { seq } : {}),
    ...(memberId !== undefined ? { memberId } : {}),
    ...(kind !== undefined ? { kind } : {}),
    ...(generation !== undefined ? { generation } : {}),
  };
}
