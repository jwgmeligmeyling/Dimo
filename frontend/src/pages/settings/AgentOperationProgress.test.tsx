import { render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import type { AgentOperationState } from '@/features/agent-management';
import i18n from '@/i18n';
import en from '@/i18n/locales/en/settings.json';
import zh from '@/i18n/locales/zh-CN/settings.json';

import { AgentOperationProgress } from './AgentOperationProgress';

const initialLanguage = i18n.language;

async function renderLog(language: string, logs: string[]) {
  await i18n.changeLanguage(language);
  const operation = {
    kind: 'install',
    status: 'running',
    progressPercent: 20,
    message: logs.at(-1),
    logs,
  } as unknown as AgentOperationState;
  const view = render(<AgentOperationProgress operation={operation} />);
  const lines = Array.from(
    screen.getByRole('log').children,
    (line) => line.textContent
  );
  const text = view.container.textContent ?? '';
  view.unmount();
  return { lines, text };
}

describe('AgentOperationProgress log', () => {
  afterEach(async () => {
    await i18n.changeLanguage(initialLanguage);
  });

  it('shows known lines in the UI language whichever language the Host wrote', async () => {
    const english = Object.values(en.agents.operationLog);
    const chinese = Object.values(zh.agents.operationLog);

    const inEnglish = await renderLog('en', [...chinese, ...english]);
    expect(inEnglish.text).not.toMatch(/[\u3400-\u9fff]/u);
    expect(inEnglish.lines.slice(chinese.length)).toEqual(english);

    const inChinese = await renderLog('zh-CN', [...chinese, ...english]);
    expect(inChinese.lines).toEqual([...chinese, ...chinese]);
  });

  it('translates ACP installation completion lines in both directions', async () => {
    const inEnglish = await renderLog('en', [
      'ACP 安装完成',
      'ACP installation complete',
    ]);
    expect(inEnglish.text).not.toMatch(/[\u3400-\u9fff]/u);
    expect(inEnglish.lines).toEqual([
      'ACP installation complete',
      'ACP installation complete',
    ]);

    const inChinese = await renderLog('zh-CN', [
      'ACP 安装完成',
      'ACP installation complete',
    ]);
    expect(inChinese.lines).toEqual(['ACP 安装完成', 'ACP 安装完成']);
  });

  it('keeps lines it does not know, including shorter Chinese wording', async () => {
    const lines = ['npm warn deprecated', '安装完成', 'constructor'];
    expect((await renderLog('zh-CN', lines)).lines).toEqual(lines);
  });
});
