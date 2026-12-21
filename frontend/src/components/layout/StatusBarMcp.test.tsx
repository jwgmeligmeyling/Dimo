import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';

import type {
  PluginCliCatalog,
  PluginMcpStatusReport,
} from '@/lib/api/plugins';
import { HOST_MULTI_AGENT_ID } from '@/lib/api/plugins';

const mcpStatus = vi.fn<() => Promise<PluginMcpStatusReport>>();
const cliCatalog = vi.fn<() => Promise<PluginCliCatalog>>();
const setEnabled = vi.fn<(id: string, enabled: boolean) => Promise<unknown>>();
const scanLocal = vi.hoisted(() => vi.fn<() => Promise<unknown[]>>());
const uninstallLocal = vi.hoisted(() =>
  vi.fn<(id: string) => Promise<unknown[]>>()
);
const updateAndSaveConfig = vi.hoisted(() =>
  vi.fn<(updates: Record<string, unknown>) => Promise<boolean>>()
);
const mockConfigState = vi.hoisted(() => ({
  current: { multi_agent_enabled: true } as Record<string, unknown>,
}));

vi.mock('@/lib/api', () => ({
  mcpMarketApi: {
    scanLocal: () => scanLocal(),
    uninstall: (id: string) => uninstallLocal(id),
  },
}));

vi.mock('@/lib/api/plugins', async () => {
  const actual =
    await vi.importActual<typeof import('@/lib/api/plugins')>(
      '@/lib/api/plugins'
    );
  return {
    ...actual,
    createPluginControlApi: () => ({
      mcpStatus: () => mcpStatus(),
      cliCatalog: () => cliCatalog(),
      setEnabled: (id: string, enabled: boolean) => setEnabled(id, enabled),
      ensureMcpRunning: () => Promise.resolve({ listening: true }),
    }),
  };
});

vi.mock('@/lib/transport', () => ({
  useBackendTransport: () => ({}),
}));

vi.mock('@/components/ConfigProvider', () => ({
  useUserSystem: () => ({
    config: mockConfigState.current,
    updateAndSaveConfig: (updates: Record<string, unknown>) =>
      updateAndSaveConfig(updates),
  }),
}));

const openSettingsSurface = vi.hoisted(() => vi.fn());
vi.mock('@/lib/api/settingsWindow', () => ({
  openSettingsSurface: (...args: unknown[]) => openSettingsSurface(...args),
}));

import { StatusBarMcp } from './StatusBarMcp';

function report(
  overrides: Partial<PluginMcpStatusReport> = {}
): PluginMcpStatusReport {
  return {
    state: 'running',
    listening: true,
    plugins: [
      {
        pluginId: 'dimo.multi-agent',
        name: '多智能体协同',
        description: '把任务交给另一个 Agent。',
        enabled: true,
        enableSupported: true,
        mcpCount: 1,
        connection: 'running',
        servers: [
          {
            id: 'dimo-delegation-mcp',
            product: 'delegation',
            tools: [
              { name: 'delegate_to_agent', group: 'delegation' },
              { name: 'get_delegation_status', group: 'delegation' },
            ],
          },
        ],
      },
    ],
    ...overrides,
  };
}

function mount() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <StatusBarMcp />
      </MemoryRouter>
    </QueryClientProvider>
  );
}

describe('StatusBarMcp', () => {
  beforeEach(() => {
    mockConfigState.current = { multi_agent_enabled: true };
    mcpStatus.mockReset();
    cliCatalog.mockReset();
    setEnabled.mockReset();
    scanLocal.mockReset();
    uninstallLocal.mockReset();
    updateAndSaveConfig.mockReset();
    openSettingsSurface.mockReset();
    mcpStatus.mockResolvedValue(report());
    cliCatalog.mockResolvedValue({
      canonicalEntries: [],
      namespaces: {},
      conflicts: [],
    });
    setEnabled.mockResolvedValue({});
    scanLocal.mockResolvedValue([]);
    uninstallLocal.mockResolvedValue([]);
    updateAndSaveConfig.mockResolvedValue(true);
  });

  it('keeps the trigger quiet and names the service in its accessible label', async () => {
    mount();
    const trigger = await screen.findByRole('button', { name: /MCP 服务/ });
    expect(trigger).toHaveTextContent('');
    expect(trigger.className).not.toMatch(/text-(success|destructive|warning)/);
  });

  it('lists declared browser tools without waiting for an agent', async () => {
    mcpStatus.mockResolvedValue(
      report({
        plugins: [
          {
            pluginId: 'dimo.browser',
            name: 'Browser',
            description: 'Built-in browser tabs.',
            enabled: true,
            enableSupported: true,
            mcpCount: 1,
            connection: 'running',
            servers: [
              {
                id: 'dimo-browser',
                product: null,
                tools: [
                  { name: 'browser_list_tabs', group: 'browser' },
                  { name: 'browser_snapshot', group: 'browser' },
                ],
              },
            ],
          },
        ],
      })
    );
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    fireEvent.click(await screen.findByRole('button', { name: 'Browser' }));
    expect(await screen.findByText('列出标签页')).toBeInTheDocument();
    expect(screen.getByText('browser_list_tabs')).toBeInTheDocument();
    expect(
      screen.queryByText('Agent 连接后才会列出工具。')
    ).not.toBeInTheDocument();
  });

  it('lists plugins with MCP counts and expands to tools', async () => {
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    expect(await screen.findByText('多智能体协同')).toBeInTheDocument();
    expect(screen.getByText(/1 个 MCP/)).toBeInTheDocument();
    expect(
      screen.getByTestId('mcp-plugin-status-dimo.multi-agent')
    ).toHaveTextContent('运行中');
    expect(
      screen.queryByRole('status', { name: /运行中/ })
    ).not.toBeInTheDocument();
    expect(screen.queryByText('delegate_to_agent')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '多智能体协同' }));
    expect(await screen.findByText('委派给其他 Agent')).toBeInTheDocument();
    expect(screen.getByText('delegate_to_agent')).toBeInTheDocument();
    expect(
      screen.queryByText('把任务交给另一个 Agent。')
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看描述' }));
    expect(
      await screen.findByText('把任务交给另一个 Agent。')
    ).toBeInTheDocument();
  });

  it('does not show the global MCP hint', async () => {
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    expect(
      screen.queryByText(
        '从这里启动的 Agent 可以使用已启用插件提供的 MCP 工具。'
      )
    ).not.toBeInTheDocument();
  });

  it('toggles the plugin MCP service', async () => {
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    fireEvent.click(
      await screen.findByRole('switch', { name: '多智能体协同' })
    );

    await waitFor(() =>
      expect(setEnabled).toHaveBeenCalledWith('dimo.multi-agent', false)
    );
  });

  it('does not offer a switch when enable is unsupported', async () => {
    mcpStatus.mockResolvedValue(
      report({
        plugins: [
          {
            ...report().plugins[0],
            enableSupported: false,
          },
        ],
      })
    );
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    expect(
      await screen.findByRole('switch', { name: '多智能体协同' })
    ).toBeDisabled();
  });

  it('shows an independent status light for each plugin', async () => {
    mcpStatus.mockResolvedValue(
      report({
        plugins: [
          report().plugins[0],
          {
            ...report().plugins[0],
            pluginId: 'dimo.session-enhance',
            name: '会话增强',
            enabled: false,
            connection: 'disabled',
          },
        ],
      })
    );
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    expect(
      await screen.findByTestId('mcp-plugin-status-dimo.multi-agent')
    ).toHaveTextContent('运行中');
    expect(
      screen.getByTestId('mcp-plugin-status-dimo.session-enhance')
    ).toHaveTextContent('已停止');
  });

  it('lists the host collaboration-space MCP and toggles the host setting', async () => {
    mcpStatus.mockResolvedValue(
      report({
        plugins: [
          {
            pluginId: HOST_MULTI_AGENT_ID,
            name: 'host.multi-agent',
            description: 'internal',
            enabled: true,
            enableSupported: true,
            mcpCount: 1,
            connection: 'running',
            servers: [
              {
                id: 'dimo-delegation-mcp',
                product: 'delegation',
                tools: [
                  { name: 'post_space_message', group: 'collaboration' },
                  { name: 'delegate_to_agent', group: 'delegation' },
                ],
              },
            ],
          },
        ],
      })
    );
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    expect(await screen.findByText('协作空间')).toBeInTheDocument();
    expect(
      screen.getByTestId(`mcp-plugin-status-${HOST_MULTI_AGENT_ID}`)
    ).toHaveTextContent('运行中');

    fireEvent.click(screen.getByRole('button', { name: '协作空间' }));
    expect(await screen.findByText('投递空间消息')).toBeInTheDocument();
    expect(screen.getByText('post_space_message')).toBeInTheDocument();
    expect(screen.getByTestId('mcp-plugin-tools')).toHaveClass(
      'max-h-64',
      'overflow-y-auto'
    );

    fireEvent.click(screen.getByRole('switch', { name: '协作空间' }));
    await waitFor(() =>
      expect(updateAndSaveConfig).toHaveBeenCalledWith({
        multi_agent_enabled: false,
      })
    );
    expect(setEnabled).not.toHaveBeenCalled();
  });

  it('opens plugins in the dedicated settings window', async () => {
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
    fireEvent.click(await screen.findByRole('button', { name: /打开插件/ }));
    expect(openSettingsSurface).toHaveBeenCalledWith(
      expect.any(Function),
      '/plugins'
    );
  });

  it('displays connected local MCP servers such as GitHub and allows disconnecting', async () => {
    scanLocal.mockResolvedValue([
      {
        id: 'github',
        spec: {
          type: 'stdio',
          command: 'npx',
          args: ['-y', '@modelcontextprotocol/server-github'],
        },
        global: true,
        apps: ['claude_code', 'codex'],
      },
      {
        id: 'dimo-delegation-mcp',
        spec: { type: 'http', url: 'http://127.0.0.1:9999/mcp' },
        global: true,
        apps: [],
      },
    ]);
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    expect(await screen.findByText('GitHub')).toBeInTheDocument();
    expect(screen.getByTestId('mcp-local-status-github')).toHaveTextContent(
      '运行中'
    );

    fireEvent.click(screen.getByRole('button', { name: 'GitHub' }));
    expect(
      await screen.findByText('npx -y @modelcontextprotocol/server-github')
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole('switch', { name: 'GitHub' }));
    await waitFor(() => expect(uninstallLocal).toHaveBeenCalledWith('github'));
  });

  it('displays discovered tools and tool count for connected local MCP servers when tools are available', async () => {
    scanLocal.mockResolvedValue([
      {
        id: 'github',
        spec: {
          type: 'stdio',
          command: 'npx',
          args: ['-y', '@modelcontextprotocol/server-github'],
        },
        global: true,
        apps: ['claude_code', 'codex'],
        tools: ['search_repositories', 'create_pull_request'],
      },
    ]);
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    expect(await screen.findByText('GitHub')).toBeInTheDocument();
    expect(screen.getByText('2 个工具')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'GitHub' }));
    const toolsList = await screen.findByTestId('mcp-plugin-tools');
    expect(toolsList).toHaveTextContent('search_repositories');
    expect(toolsList).toHaveTextContent('create_pull_request');
    expect(
      screen.queryByText('npx -y @modelcontextprotocol/server-github')
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: '管理连接器配置' })
    ).toBeInTheDocument();
  });

  it('renders current MCP exposure mode and persists updates when switched', async () => {
    mockConfigState.current = {
      multi_agent_enabled: true,
      mcp_exposure_mode: 'deferred_proxy',
    };
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    const autoRadio = await screen.findByRole('radio', { name: '自动' });
    const compactRadio = screen.getByRole('radio', { name: '精简' });
    const fullRadio = screen.getByRole('radio', { name: '完整' });

    expect(compactRadio).toHaveAttribute('aria-checked', 'true');
    expect(autoRadio).toHaveAttribute('aria-checked', 'false');
    expect(fullRadio).toHaveAttribute('aria-checked', 'false');

    fireEvent.click(fullRadio);
    await waitFor(() =>
      expect(updateAndSaveConfig).toHaveBeenCalledWith({
        mcp_exposure_mode: 'full',
      })
    );
  });

  it('defaults MCP exposure mode to auto when unset in config', async () => {
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    expect(await screen.findByRole('radio', { name: '自动' })).toHaveAttribute(
      'aria-checked',
      'true'
    );

    fireEvent.click(screen.getByRole('radio', { name: '精简' }));
    await waitFor(() =>
      expect(updateAndSaveConfig).toHaveBeenCalledWith({
        mcp_exposure_mode: 'deferred_proxy',
      })
    );
  });

  it('defaults Agent Tooling Mode to CLI-First and persists switching to Legacy MCP', async () => {
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    const cliFirstRadio = await screen.findByRole('radio', {
      name: 'CLI 优先',
    });
    const mcpLegacyRadio = screen.getByRole('radio', { name: '传统 MCP' });

    expect(cliFirstRadio).toHaveAttribute('aria-checked', 'true');
    expect(mcpLegacyRadio).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByTestId('host-cli-status')).toHaveTextContent('CLI 就绪');

    fireEvent.click(mcpLegacyRadio);
    await waitFor(() =>
      expect(updateAndSaveConfig).toHaveBeenCalledWith({
        agent_tooling_mode: 'mcp_legacy',
      })
    );
  });

  it('renders configured mcp_legacy mode and persists switching back to hybrid_cli_first', async () => {
    mockConfigState.current = {
      multi_agent_enabled: true,
      agent_tooling_mode: 'mcp_legacy',
    };
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    const cliFirstRadio = await screen.findByRole('radio', {
      name: 'CLI 优先',
    });
    const mcpLegacyRadio = screen.getByRole('radio', { name: '传统 MCP' });

    expect(mcpLegacyRadio).toHaveAttribute('aria-checked', 'true');
    expect(cliFirstRadio).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByTestId('host-cli-status')).toHaveTextContent('传统 MCP');

    fireEvent.click(cliFirstRadio);
    await waitFor(() =>
      expect(updateAndSaveConfig).toHaveBeenCalledWith({
        agent_tooling_mode: 'hybrid_cli_first',
      })
    );
  });

  it('treats cli_only_internal as CLI-First in the indicator', async () => {
    mockConfigState.current = {
      multi_agent_enabled: true,
      agent_tooling_mode: 'cli_only_internal',
    };
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    expect(
      await screen.findByRole('radio', { name: 'CLI 优先' })
    ).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('host-cli-status')).toHaveTextContent(
      '仅内部 CLI'
    );
  });

  it('renders Plugin CLI Extensions (dimo x) with expandable subcommands and conflict badges', async () => {
    cliCatalog.mockResolvedValue({
      canonicalEntries: [
        {
          canonicalKey: 'dimo/dimo-plugin-computer-use',
          pluginId: 'dimo-plugin-computer-use',
          publisher: 'dimo',
          namespace: 'computer',
          summary: 'Inspect and operate shared desktop windows',
          commands: [
            { name: 'windows', summary: 'List shared windows' },
            { name: 'snapshot', summary: 'Capture accessibility tree' },
          ],
        },
        {
          canonicalKey: 'acme/alt-computer',
          pluginId: 'alt-computer',
          publisher: 'acme',
          namespace: 'computer',
          summary: 'Third-party computer plugin',
          commands: [{ name: 'ping', summary: 'Check plugin' }],
        },
      ],
      namespaces: {
        computer: {
          status: 'conflict',
          canonicalKey: null,
          candidates: ['acme/alt-computer', 'dimo/dimo-plugin-computer-use'],
        },
      },
      conflicts: [
        {
          namespace: 'computer',
          candidates: ['acme/alt-computer', 'dimo/dimo-plugin-computer-use'],
          disambiguationCommand:
            'dimo plugin cli-alias set computer <publisher>/<plugin-id>',
        },
      ],
    });

    mount();
    fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));

    const section = await screen.findByTestId('plugin-cli-extensions-section');
    expect(section).toHaveTextContent('插件 CLI 扩展 (dimo x)');
    expect(section).toHaveTextContent('dimo/dimo-plugin-computer-use');
    expect(section).toHaveTextContent('2 个命令');
    expect(
      screen.getAllByTestId('plugin-cli-conflict-computer').length
    ).toBeGreaterThanOrEqual(1);

    const buttons = screen.getAllByRole('button', { name: 'dimo x computer' });
    fireEvent.click(buttons[0]);
    expect(await screen.findByText('windows')).toBeInTheDocument();
    expect(screen.getByText('snapshot')).toBeInTheDocument();
    expect(
      screen.getByText(/请用 dimo x dimo\/dimo-plugin-computer-use/)
    ).toBeInTheDocument();
  });

  it('localizes official plugin names and descriptions in the MCP popover in both en and zh-CN', async () => {
    const previousLanguage = i18n.language;
    mcpStatus.mockResolvedValue(
      report({
        plugins: [
          {
            pluginId: 'dimo.session-enhance',
            name: '会话增强',
            description: '让智能体在会话中提问、读取反馈并查询其他会话。',
            enabled: true,
            enableSupported: true,
            mcpCount: 1,
            connection: 'running',
            servers: [],
          },
        ],
      })
    );

    try {
      await act(async () => {
        await i18n.changeLanguage('en');
      });
      const first = mount();
      fireEvent.click(
        await screen.findByRole('button', { name: /MCP services/i })
      );
      const enPluginBtn = await screen.findByRole('button', {
        name: 'Session Enhance',
      });
      expect(enPluginBtn).toBeVisible();
      expect(screen.queryByText('会话增强')).not.toBeInTheDocument();
      fireEvent.click(enPluginBtn);
      fireEvent.click(
        await screen.findByRole('button', { name: /View description/i })
      );
      const enDescription = await screen.findByText(
        /Let the agent ask questions/i
      );
      expect(enDescription.textContent).not.toMatch(/[\u3400-\u9fff]/u);
      first.unmount();

      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
      mount();
      fireEvent.click(await screen.findByRole('button', { name: /MCP 服务/ }));
      expect(
        await screen.findByRole('button', { name: '会话增强' })
      ).toBeVisible();
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLanguage);
      });
    }
  });
});
