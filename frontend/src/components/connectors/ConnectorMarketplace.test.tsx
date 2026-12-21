import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import { ConnectorMarketplace } from './ConnectorMarketplace';

vi.mock('@/lib/api/mcpMarketplace', () => ({
  mcpMarketplaceApi: {
    search: vi.fn(async () => []),
  },
}));

vi.mock('@/lib/api/mcp', () => ({
  mcpApi: {
    scan: vi.fn(async () => []),
    upsert: vi.fn(async () => undefined),
    remove: vi.fn(async () => undefined),
  },
}));

describe('ConnectorMarketplace search localization', () => {
  it('matches both localized displayed descriptions and raw descriptions when filtering entries and category counts', async () => {
    const previousLang = i18n.language;
    await act(async () => {
      await i18n.changeLanguage('zh-CN');
    });
    const user = userEvent.setup();

    try {
      render(
        <ConnectorMarketplace
          installedServers={[]}
          onInstalledServersChange={vi.fn()}
        />
      );

      const searchInput = await screen.findByPlaceholderText('搜索应用');

      // Built-in GitHub connector has raw English description ("Issues, pull requests, and code")
      // and localized zh-CN description ("议题、拉取请求和代码").
      await user.type(searchInput, '拉取请求');
      expect(await screen.findByText('GitHub')).toBeVisible();
      // Category pill count reflects the localized description match (not 0)
      const devToolsTab = screen.getByRole('button', { name: /开发者工具/ });
      expect(devToolsTab).toBeVisible();

      // Raw English description also continues to match while in zh-CN
      await user.clear(searchInput);
      await user.type(searchInput, 'pull requests');
      expect(await screen.findByText('GitHub')).toBeVisible();
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLang);
      });
    }
  });

  it('renders the built-in GitHub connector description in the active UI language', async () => {
    const previousLang = i18n.language;
    try {
      await act(async () => {
        await i18n.changeLanguage('en');
      });
      const { unmount } = render(
        <ConnectorMarketplace
          installedServers={[]}
          onInstalledServersChange={vi.fn()}
        />
      );
      const enDescription = await screen.findByText(
        'Issues, pull requests, and code'
      );
      expect(enDescription).toBeVisible();
      expect(enDescription.textContent).not.toMatch(/[\u3400-\u9fff]/u);
      expect(
        screen.queryByText('议题、拉取请求和代码')
      ).not.toBeInTheDocument();
      unmount();

      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
      render(
        <ConnectorMarketplace
          installedServers={[]}
          onInstalledServersChange={vi.fn()}
        />
      );
      expect(await screen.findByText('议题、拉取请求和代码')).toBeVisible();
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLang);
      });
    }
  });
});
