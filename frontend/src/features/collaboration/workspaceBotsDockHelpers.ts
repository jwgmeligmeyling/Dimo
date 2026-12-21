import type { TFunction } from 'i18next';
import type {
  BotChatSessionSummary,
  BotRecord,
  GroupSpaceV2Record,
} from 'shared/types';
import type { ContactListSort } from '@/features/collaboration/contactChrome';
import type { MemberBotAvatarConfig } from '@/features/bots/api/botAvatarStore';
import { formatCompactRelativeTime } from '@/features/bots/api/botFormatters';
import {
  DEFAULT_MASTER_BOT_PERSONA_PROMPT,
  DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
  getDefaultMasterBotPersonaPrompt,
} from '@/features/collaboration/spaceModel';
import type { BackendTransport } from '@/lib/transport';

export const DOCK_CHROME_SCOPE = 'global-bot-v2';
export const BOT_DRAG_MIME = 'application/x-dimo-bot-id';

export type ActiveDockTarget =
  | { type: 'bot'; id: string; conversationId?: string | null }
  | { type: 'group'; id: string; sessionId?: string | null }
  | null;

export type DockListEntry =
  | {
      kind: 'group';
      key: string;
      id: string;
      name: string;
      slug: string;
      updatedAt: string;
      group: GroupSpaceV2Record;
    }
  | {
      kind: 'bot';
      key: string;
      id: string;
      name: string;
      slug: string;
      updatedAt: string;
      bot: BotRecord;
    };

export type InlineRenameState =
  | {
      kind: 'bot';
      id: string;
      name: string;
      avatar: MemberBotAvatarConfig;
    }
  | {
      kind: 'group';
      id: string;
      name: string;
    };

export function parseTimestamp(value: string | null | undefined): number {
  const parsed = Date.parse(value ?? '');
  return Number.isFinite(parsed) ? parsed : 0;
}

export function formatCompactAge(
  iso: string | null | undefined,
  t: TFunction<'bots'>
): string {
  return formatCompactRelativeTime(iso, t);
}

/**
 * If a Master bot's stored SOUL.md is byte-identical to the built-in default
 * persona of the OTHER language, returns the current language's default so
 * existing installs migrate cleanly. Returns `null` when the persona already
 * matches the current language or has been edited by the user.
 */
export function resolveMigratedMasterPersona(
  storedContent: string,
  language?: string
): string | null {
  const target = getDefaultMasterBotPersonaPrompt(language);
  const otherDefault =
    target === DEFAULT_MASTER_BOT_PERSONA_PROMPT
      ? DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN
      : DEFAULT_MASTER_BOT_PERSONA_PROMPT;
  return storedContent === otherDefault ? target : null;
}

// Serialize SOUL.md reads and writes across remounts. A newer request can
// supersede a pending read, but must wait for an in-flight write to finish.
const personaSyncs = new Map<string, Promise<boolean>>();

export async function syncDefaultMasterBotPersona(
  transport: Pick<BackendTransport, 'call'>,
  botId: string,
  language?: string
): Promise<boolean> {
  const previous = personaSyncs.get(botId);
  const pending: Promise<boolean> = Promise.resolve(previous)
    .catch(() => false)
    .then(() =>
      migrateMasterPersona(
        transport,
        botId,
        language,
        () => personaSyncs.get(botId) === pending
      )
    );
  personaSyncs.set(botId, pending);
  try {
    return await pending;
  } finally {
    if (personaSyncs.get(botId) === pending) personaSyncs.delete(botId);
  }
}

async function migrateMasterPersona(
  transport: Pick<BackendTransport, 'call'>,
  botId: string,
  language: string | undefined,
  isCurrent: () => boolean
): Promise<boolean> {
  const file = (await transport.call('bot_v2.home_read_file', {
    botId,
    relativePath: 'SOUL.md',
  })) as { content?: unknown } | null;
  if (!isCurrent() || typeof file?.content !== 'string') {
    return false;
  }
  const nextPersona = resolveMigratedMasterPersona(file.content, language);
  if (nextPersona === null) {
    return false;
  }
  await transport.call('bot_v2.home_write_file', {
    botId,
    relativePath: 'SOUL.md',
    content: nextPersona,
  });
  return true;
}

export function compareEntriesByName(
  left: DockListEntry,
  right: DockListEntry
): number {
  return left.name.localeCompare(right.name, 'zh-CN');
}

export function sortEntries(
  entries: DockListEntry[],
  sort: ContactListSort
): DockListEntry[] {
  if (sort === 'name') {
    return [...entries].sort((left, right) => {
      const byName = compareEntriesByName(left, right);
      return byName !== 0 ? byName : left.key.localeCompare(right.key);
    });
  }
  if (sort === 'activity') {
    return [...entries].sort((left, right) => {
      const delta =
        parseTimestamp(right.updatedAt) - parseTimestamp(left.updatedAt);
      if (delta !== 0) return delta;
      const byName = compareEntriesByName(left, right);
      return byName !== 0 ? byName : left.key.localeCompare(right.key);
    });
  }
  return entries;
}

/**
 * Splits a bot or group's session summaries into:
 * - `primarySession`: entered directly by clicking the parent Bot/Group row (never listed below)
 * - `childSessions`: secondary sessions rendered in the nested list beneath the row
 *
 * Also defensively strips any `excludedConversationIds` (dispatched Worker runs).
 */
export function partitionChatSessions(
  sessions: readonly BotChatSessionSummary[] | undefined,
  excludedConversationIds?: ReadonlySet<string>
): {
  primarySession: BotChatSessionSummary | null;
  childSessions: BotChatSessionSummary[];
} {
  if (!sessions || sessions.length === 0) {
    return { primarySession: null, childSessions: [] };
  }
  const filtered =
    excludedConversationIds && excludedConversationIds.size > 0
      ? sessions.filter(
          (session) => !excludedConversationIds.has(session.conversationId)
        )
      : [...sessions];
  if (filtered.length === 0) {
    return { primarySession: null, childSessions: [] };
  }

  let primarySession =
    filtered.find((session) => session.isPrimary === true) ?? null;
  if (!primarySession) {
    primarySession = filtered.reduce((earliest, candidate) => {
      const earliestTs = parseTimestamp(earliest.createdAt);
      const candidateTs = parseTimestamp(candidate.createdAt);
      return candidateTs < earliestTs ? candidate : earliest;
    }, filtered[0]);
  }

  const childSessions = filtered.filter(
    (session) => session.conversationId !== primarySession.conversationId
  );
  return { primarySession, childSessions };
}
