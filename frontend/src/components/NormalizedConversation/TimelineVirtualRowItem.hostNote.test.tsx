import { act, render, screen } from '@testing-library/react';
import type { TimelineRow } from 'shared/types';
import { afterEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import { InlineTimelineSideRow } from './TimelineVirtualRowItem';

const initialLanguage = i18n.language;

function personaHostNoteRow(storedTitle: string): TimelineRow {
  return {
    row_id: 'host-note:persona',
    revision: 1n,
    row: {
      kind: 'session_notice',
      notice: {
        title: storedTitle,
        message: 'Always verify tests before replying.',
        severity: 'info',
        announcement_id: 'host-note:persona',
      },
    },
  };
}

describe('InlineTimelineSideRow durable host note localization', () => {
  afterEach(async () => {
    await act(async () => {
      await i18n.changeLanguage(initialLanguage);
    });
  });

  it.each(['人设', 'Persona'])(
    'translates stored host-note:persona title (%s) into the active UI language',
    async (storedTitle) => {
      const entry = personaHostNoteRow(storedTitle);

      await act(async () => {
        await i18n.changeLanguage('en');
      });
      const { rerender, container } = render(
        <InlineTimelineSideRow
          entry={entry}
          timeline={[]}
          dismissedQuestionIds={new Set()}
          onDismissQuestion={vi.fn()}
          onRespondQuestion={vi.fn()}
          responding={false}
        />
      );

      expect(screen.getByText('Persona')).toBeVisible();
      expect(screen.queryByText('人设')).not.toBeInTheDocument();
      expect(container.textContent).not.toMatch(/[\u3400-\u9fff]/u);

      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
      rerender(
        <InlineTimelineSideRow
          entry={entry}
          timeline={[]}
          dismissedQuestionIds={new Set()}
          onDismissQuestion={vi.fn()}
          onRespondQuestion={vi.fn()}
          responding={false}
        />
      );

      expect(screen.getByText('人设')).toBeVisible();
      expect(screen.queryByText('Persona')).not.toBeInTheDocument();
    }
  );
});
