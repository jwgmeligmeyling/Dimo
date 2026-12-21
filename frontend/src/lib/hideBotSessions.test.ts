import { beforeEach, describe, expect, it, vi } from 'vitest';

const persistFrontendPreference = vi.hoisted(() => vi.fn());

vi.mock('@/lib/frontendPreferences', () => ({
  persistFrontendPreference,
}));

import {
  DEFAULT_HIDE_BOT_SESSIONS,
  HIDE_BOT_SESSIONS_KEY,
  filterVisibleBotSessions,
  getHideBotSessions,
  isBotCollaborationSession,
  isCollaborationBootstrapPrompt,
  resetHideBotSessions,
  setHideBotSessions,
  subscribeHideBotSessions,
} from './hideBotSessions';

describe('hideBotSessions', () => {
  beforeEach(() => {
    persistFrontendPreference.mockReset();
    localStorage.clear();
    resetHideBotSessions();
    persistFrontendPreference.mockReset();
  });

  it('defaults to false and persists updates', () => {
    expect(DEFAULT_HIDE_BOT_SESSIONS).toBe(false);
    expect(getHideBotSessions()).toBe(false);

    const listener = vi.fn();
    const unsubscribe = subscribeHideBotSessions(listener);

    setHideBotSessions(true);
    expect(getHideBotSessions()).toBe(true);
    expect(localStorage.getItem(HIDE_BOT_SESSIONS_KEY)).toBe('true');
    expect(persistFrontendPreference).toHaveBeenCalledWith(
      HIDE_BOT_SESSIONS_KEY,
      true
    );
    expect(listener).toHaveBeenCalledTimes(1);

    unsubscribe();
  });

  it('filters out Bot sessions when enabled', () => {
    const userSession = { id: 'user-1', collaboration: null };
    const botSession = {
      id: 'bot-1',
      collaboration: {
        memberId: 'mem-1',
        memberName: 'Bot A',
        threadId: 'direct:mem-1',
        threadKind: 'dm' as const,
        threadName: 'Bot A',
        threadMembers: [],
      },
    };

    expect(filterVisibleBotSessions([userSession, botSession], false)).toEqual([
      userSession,
      botSession,
    ]);
    expect(filterVisibleBotSessions([userSession, botSession], true)).toEqual([
      userSession,
    ]);
  });

  it('identifies background Bot collaboration sessions by metadata or bootstrap prompt', () => {
    expect(
      isBotCollaborationSession({
        collaboration: { member_id: 'master', member_name: 'Master' },
      })
    ).toBe(true);
    expect(
      isBotCollaborationSession({
        collaboration: null,
        initial_prompt: '<dimo-private-bootstrap>\n你刚被设为用户的总管 Bot。',
      })
    ).toBe(true);
    expect(
      isBotCollaborationSession({
        collaboration: null,
        initial_prompt: 'Fix workspace layout bug',
      })
    ).toBe(false);
  });

  it('matches only exact English backend headers at the start of a line and rejects broad prefixes or mid-line quotes', () => {
    const exactEnglishHeaders = [
      '[Space identity and collaboration rules]',
      '[Collaboration space member identity]',
      '[Collaboration space direct chat identity]',
      '[Collaboration space opening]',
    ];
    for (const header of exactEnglishHeaders) {
      expect(isCollaborationBootstrapPrompt(`${header}\nBody`), header).toBe(
        true
      );
      expect(
        isCollaborationBootstrapPrompt(`Intro line\n${header}\nBody`),
        `multiline ${header}`
      ).toBe(true);
      expect(
        isCollaborationBootstrapPrompt(`User quoted ${header} mid-line`),
        `mid-line ${header}`
      ).toBe(false);
    }

    // Speculative short prefixes must not match ordinary user prompts
    expect(
      isCollaborationBootstrapPrompt('[Collaboration Space] design review')
    ).toBe(false);
    expect(isCollaborationBootstrapPrompt('[Space Identity] notes')).toBe(
      false
    );
    expect(isCollaborationBootstrapPrompt('[Space identity] notes')).toBe(
      false
    );

    // Legacy Chinese markers keep matching
    expect(
      isCollaborationBootstrapPrompt('[协作空间成员身份]\n你叫 Alice')
    ).toBe(true);
    expect(isCollaborationBootstrapPrompt('[Space 身份与协作规则]\n规则')).toBe(
      true
    );
  });
});
