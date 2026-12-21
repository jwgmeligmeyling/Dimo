import { describe, expect, it } from 'vitest';
import type { AgentPreflightView } from 'shared/types';

import i18n from '@/i18n';

import {
  overlayAuthPreflightItems,
  presentPreflightItems,
  readPreflightSnapshot,
  writePreflightSnapshot,
} from './agentPreflightSnapshot';

const snapshot: AgentPreflightView = {
  agent_id: 'codex',
  checked_at: '2026-08-27T00:00:00Z',
  items: [
    {
      id: 'runtime',
      label: '本地 Runtime',
      status: 'pass',
      detail: '',
      version: '1.0.0',
      path: '/usr/local/bin/codex',
      source: null,
      repairable: true,
      update_available: true,
      available_version: '1.1.0',
      update_group: 'runtime_acp',
    },
  ],
};

describe('agentPreflightSnapshot', () => {
  it('round-trips the last full preflight result', () => {
    writePreflightSnapshot(snapshot);
    expect(readPreflightSnapshot('codex')).toEqual(snapshot);
    expect(readPreflightSnapshot('claude_code')).toBeNull();
  });

  it('hides legacy membership and vendor runtime rows and treats Node/npm as installer bootstrap', () => {
    const items = presentPreflightItems([
      {
        id: 'membership',
        label: '运行入口',
        status: 'pass',
        detail: '运行入口可用。',
        version: '1.0.0',
        path: '/usr/local/bin/codex',
        source: null,
        repairable: false,
        update_available: false,
        available_version: null,
        update_group: null,
      },
      snapshot.items[0],
      {
        id: 'acp',
        label: 'ACP 适配器',
        status: 'fail',
        detail: '未发现 ACP 安装组件。',
        version: null,
        path: null,
        source: null,
        repairable: true,
        update_available: false,
        available_version: null,
        update_group: null,
      },
      {
        id: 'dependency.node',
        label: 'Node.js',
        status: 'fail',
        detail: '未满足依赖',
        version: null,
        path: null,
        source: null,
        repairable: false,
        update_available: false,
        available_version: null,
        update_group: null,
      },
    ]);
    expect(items.map((item) => item.id)).toEqual(['acp', 'dependency.node']);
    expect(items[0]?.label).toBe('运行入口');
    expect(items[1]?.status).toBe('warning');
  });

  it('normalizes legacy ACP and native engine labels to unified runtime entry', () => {
    const acpItems = presentPreflightItems([
      {
        id: 'acp',
        label: 'ACP 适配器',
        status: 'pass',
        detail: '',
        version: '0.64.1',
        path: '/usr/local/bin/pi-acp',
        source: 'system',
        repairable: false,
        update_available: false,
        available_version: null,
        update_group: null,
      },
    ]);
    expect(acpItems[0]?.label).toBe('运行入口');

    const nativeItems = presentPreflightItems(
      [
        {
          id: 'native_runtime',
          label: '原生引擎运行时',
          status: 'pass',
          detail: '',
          version: '2.1.325',
          path: '/usr/local/bin/claude',
          source: 'system',
          repairable: false,
          update_available: false,
          available_version: null,
          update_group: null,
        },
      ],
      'claude_code'
    );
    expect(nativeItems[0]?.label).toBe('运行入口');
  });

  it('labels the primary runtime in the UI language whatever language was stored', async () => {
    const language = i18n.language;
    const labelFor = (
      id: 'acp' | 'native_runtime',
      label: string,
      agentId?: 'codex' | 'claude_code'
    ) =>
      presentPreflightItems([{ ...snapshot.items[0], id, label }], agentId)[0]
        ?.label;
    const storedLabels = [
      'ACP 适配器',
      'ACP adapter',
      '原生引擎运行时',
      'Native engine runtime',
      '运行入口',
      'Runtime entry',
    ];
    try {
      for (const [uiLanguage, expected] of [
        ['en', 'Runtime entry'],
        ['zh-CN', '运行入口'],
      ] as const) {
        await i18n.changeLanguage(uiLanguage);
        for (const stored of storedLabels) {
          expect(labelFor('acp', stored, 'codex')).toBe(expected);
          expect(labelFor('native_runtime', stored, 'claude_code')).toBe(
            expected
          );
        }
        if (uiLanguage === 'en') {
          expect(expected).not.toMatch(/[\u3400-\u9fff]/u);
        }
        expect(labelFor('acp', 'Custom label', 'codex')).toBe('Custom label');
      }
    } finally {
      await i18n.changeLanguage(language);
    }
  });

  it('keeps a later auth refresh when a full preflight finishes', () => {
    const full: AgentPreflightView = {
      agent_id: 'claude_code',
      checked_at: '2026-09-08T00:00:00Z',
      items: [
        {
          id: 'native_runtime',
          label: '运行入口',
          status: 'pass',
          detail: '',
          version: '2.1.325',
          path: '/usr/local/bin/claude',
          source: null,
          repairable: true,
          update_available: false,
          available_version: null,
          update_group: null,
        },
        {
          id: 'authentication',
          label: '鉴权',
          status: 'fail',
          detail: '当前鉴权模式 `official_subscription` 尚未就绪。',
          version: 'official_subscription',
          path: null,
          source: null,
          repairable: true,
          update_available: false,
          available_version: null,
          update_group: null,
        },
      ],
    };
    const refreshed: AgentPreflightView = {
      ...full,
      checked_at: '2026-09-08T00:01:00Z',
      items: [
        {
          ...full.items[1],
          status: 'pass',
          detail: '',
          version: 'model_provider',
        },
      ],
    };
    const next = overlayAuthPreflightItems(full, refreshed);
    expect(
      next.items.find((item) => item.id === 'native_runtime')?.status
    ).toBe('pass');
    expect(
      next.items.find((item) => item.id === 'authentication')
    ).toMatchObject({
      status: 'pass',
      version: 'model_provider',
    });
  });
});
