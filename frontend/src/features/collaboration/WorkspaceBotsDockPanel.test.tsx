import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import {
  DockviewReact,
  type DockviewApi,
  type DockviewReadyEvent,
} from 'dockview-react';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { MemoryRouter } from 'react-router-dom';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { WorkspaceDockviewTab } from '@/components/layout/panels/WorkspaceDockviewTab';
import { registerWorkspaceStageCreationHost } from '@/components/layout/workspaceStageCreationHost';
import { setSupervisorBotId } from '@/features/bots/api/botAvatarStore';
import i18n from '@/i18n';
import {
  DISMISS_CREATE_SESSION_OVERLAY_EVENT,
  dismissCollaborationCreateOverlays,
} from '@/lib/requestCreateSession';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import { installDockviewPointerTabDnd } from '@/utils/dockviewPointerTabDnd';
import WorkspaceBotsDockPanel from './WorkspaceBotsDockPanel';
import {
  resolveMigratedMasterPersona,
  syncDefaultMasterBotPersona,
} from './workspaceBotsDockHelpers';
import {
  DEFAULT_MASTER_BOT_PERSONA_PROMPT,
  DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
} from './spaceModel';
import WorkspaceCollaborationStagePanel, {
  botCollaborationPanelId,
  groupCollaborationPanelId,
  type WorkspaceCollaborationStageParams,
} from './WorkspaceCollaborationStagePanel';

const openOrFocusPanelMock = vi.fn();
const openSessionTabMock = vi.fn();

vi.mock('@/contexts/PanelActionsContext', () => ({
  useOptionalPanelActionsContext: () => ({
    openOrFocusPanel: openOrFocusPanelMock,
    openSessionTab: openSessionTabMock,
  }),
  usePanelActionsContext: () => ({
    openOrFocusPanel: openOrFocusPanelMock,
    openSessionTab: openSessionTabMock,
  }),
}));

const MOCK_BOT: BotRecord = {
  id: 'bot-release',
  slug: 'release-manager',
  name: 'Release Manager',
  homePath: '~/.dimo/bots/release-manager',
  defaultAgentId: 'claude-code',
  defaultModel: null,
  status: 'active',
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

const MOCK_GROUP: GroupSpaceV2Record = {
  id: 'grp-release',
  slug: 'release-squad',
  name: 'Release Squad',
  homePath: '~/.dimo/groups/release-squad',
  governanceMode: 'lead_coordinated',
  status: 'active',
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

function createTransport(
  bots: BotRecord[],
  groups: GroupSpaceV2Record[],
  overrides: {
    botSessionsByBotId?: Record<
      string,
      Array<{
        conversationId: string;
        name: string | null;
        createdAt: string;
        updatedAt: string;
        isActive: boolean;
        isPrimary: boolean;
        agentId?: string | null;
        status?: string | null;
      }>
    >;
    groupSessionsByGroupId?: Record<
      string,
      Array<{
        conversationId: string;
        name: string | null;
        createdAt: string;
        updatedAt: string;
        isActive: boolean;
        isPrimary: boolean;
        status?: string | null;
      }>
    >;
    botItemsByBotId?: Record<string, unknown[]>;
  } = {}
) {
  const botSessionsState: Record<
    string,
    Array<{
      conversationId: string;
      name: string | null;
      createdAt: string;
      updatedAt: string;
      isActive: boolean;
      isPrimary: boolean;
      agentId?: string | null;
      status?: string | null;
    }>
  > = structuredClone(overrides.botSessionsByBotId ?? {});
  const groupSessionsState: Record<
    string,
    Array<{
      conversationId: string;
      name: string | null;
      createdAt: string;
      updatedAt: string;
      isActive: boolean;
      isPrimary: boolean;
      status?: string | null;
    }>
  > = structuredClone(overrides.groupSessionsByGroupId ?? {});

  const call = vi.fn(
    async (command: string, args: Record<string, unknown> = {}) => {
      switch (command) {
        case 'bot_v2.list':
          return bots;
        case 'bot_v2.update': {
          const botId = String(args.botId ?? 'bot-release');
          const req = (args.request ?? {}) as Record<string, unknown>;
          const existing = bots.find((b) => b.id === botId) ?? MOCK_BOT;
          return {
            ...existing,
            name: (req.name as string | null | undefined) ?? existing.name,
            avatarJson:
              req.avatarJson !== undefined
                ? (req.avatarJson as string | null)
                : existing.avatarJson,
            isSupervisor:
              req.isSupervisor !== undefined
                ? Boolean(req.isSupervisor)
                : existing.isSupervisor,
          };
        }
        case 'bot_v2.delete':
          return { deleted: true, botId: args.botId };
        case 'bot_v2.items_list': {
          const botId = String(args.botId ?? '');
          return overrides.botItemsByBotId?.[botId] ?? [];
        }
        case 'bot_v2.chat_ensure':
          return {
            botId: String(args.botId ?? 'bot-release'),
            conversationId: 'conv-bot-release',
            sessionId: 'conv-bot-release',
          };
        case 'bot_v2.chat_list_sessions': {
          const botId = String(args.botId ?? '');
          return botSessionsState[botId] ?? [];
        }
        case 'bot_v2.chat_new_session': {
          const botId = String(args.botId ?? 'bot-release');
          const nextId = `conv-${botId}-new`;
          const prev = botSessionsState[botId] ?? [];
          botSessionsState[botId] = [
            {
              conversationId: nextId,
              name: null,
              createdAt: '2026-12-02T01:00:00Z',
              updatedAt: '2026-12-02T01:00:00Z',
              isActive: true,
              isPrimary: false,
            },
            ...prev.map((s) => ({ ...s, isActive: false })),
          ];
          return {
            botId,
            conversationId: nextId,
            sessionId: nextId,
          };
        }
        case 'bot_v2.chat_switch_session': {
          const botId = String(args.botId ?? 'bot-release');
          const conversationId = String(args.conversationId ?? '');
          botSessionsState[botId] = (botSessionsState[botId] ?? []).map(
            (s) => ({
              ...s,
              isActive: s.conversationId === conversationId,
            })
          );
          return {
            botId,
            conversationId,
            sessionId: conversationId,
          };
        }
        case 'bot_v2.chat_delete_session': {
          const botId = String(args.botId ?? 'bot-release');
          const conversationId = String(args.conversationId ?? '');
          const remaining = (botSessionsState[botId] ?? []).filter(
            (s) => s.conversationId !== conversationId
          );
          const hasActive = remaining.some((s) => s.isActive);
          botSessionsState[botId] = remaining.map((s, index) => ({
            ...s,
            isActive: hasActive ? s.isActive : s.isPrimary || index === 0,
          }));
          const active = botSessionsState[botId].find((s) => s.isActive);
          return {
            botId,
            deletedConversationId: conversationId,
            activeConversationId: active?.conversationId ?? null,
          };
        }
        case 'conversation_detail':
          return { timeline: { rows: [] } };
        case 'bot_v2.workspace_topology':
          return { generatedAt: '', hosts: [], projects: [], agents: [] };
        case 'bot_v2.migration_status':
          return {
            needsConnectorInheritanceSelection: false,
            migratedBotCount: 0,
            migratedAccountCount: 0,
          };
        case 'bot_v2.connector_accounts_list':
        case 'bot_v2.connector_bindings_list':
          return [];
        case 'group_v2.list':
          return groups;
        case 'group_v2.delete':
          return { deleted: true, groupId: args.groupId };
        case 'group_v2.get': {
          const found = groups.find((g) => g.id === args.groupId);
          return found ? { group: found, memberships: [] } : null;
        }
        case 'group_v2.items_list':
        case 'group_v2.chat_list':
          return [];
        case 'group_v2.chat_list_sessions': {
          const groupId = String(args.groupId ?? '');
          return groupSessionsState[groupId] ?? [];
        }
        case 'group_v2.chat_new_session': {
          const groupId = String(args.groupId ?? '');
          const nextId = `gsess-${groupId}-new`;
          const prev = groupSessionsState[groupId] ?? [];
          groupSessionsState[groupId] = [
            {
              conversationId: nextId,
              name: null,
              createdAt: '2026-12-02T01:00:00Z',
              updatedAt: '2026-12-02T01:00:00Z',
              isActive: true,
              isPrimary: false,
            },
            ...prev.map((s) => ({ ...s, isActive: false })),
          ];
          return {
            groupId,
            sessionId: nextId,
          };
        }
        case 'group_v2.chat_switch_session': {
          const groupId = String(args.groupId ?? '');
          const sessionId = String(args.sessionId ?? '');
          groupSessionsState[groupId] = (groupSessionsState[groupId] ?? []).map(
            (s) => ({
              ...s,
              isActive: s.conversationId === sessionId,
            })
          );
          return {
            groupId,
            sessionId,
          };
        }
        case 'group_v2.chat_delete_session': {
          const groupId = String(args.groupId ?? '');
          const sessionId = String(args.sessionId ?? '');
          const remaining = (groupSessionsState[groupId] ?? []).filter(
            (s) => s.conversationId !== sessionId
          );
          const hasActive = remaining.some((s) => s.isActive);
          groupSessionsState[groupId] = remaining.map((s, index) => ({
            ...s,
            isActive: hasActive ? s.isActive : s.isPrimary || index === 0,
          }));
          const active = groupSessionsState[groupId].find((s) => s.isActive);
          return {
            groupId,
            deletedSessionId: sessionId,
            activeSessionId: active?.conversationId ?? null,
          };
        }
        default:
          return null;
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call: call as BackendTransport['call'],
    listen: vi.fn(async () => () => {}),
  };

  return { transport, call };
}

function renderWithProviders(
  ui: React.ReactElement,
  transport: BackendTransport
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <BackendTransportProvider transport={transport}>
        <HotkeysProvider>
          <MemoryRouter>{ui}</MemoryRouter>
        </HotkeysProvider>
      </BackendTransportProvider>
    </QueryClientProvider>
  );
}

describe('WorkspaceBotsDockPanel & WorkspaceCollaborationStagePanel', () => {
  beforeEach(async () => {
    openOrFocusPanelMock.mockReset();
    openSessionTabMock.mockReset();
    window.localStorage.removeItem('dimo.botV2.supervisorBotId');
    window.localStorage.removeItem(
      'dimo.collaboration.contactChrome.global-bot-v2'
    );
    window.localStorage.setItem('dimo.botV2.masterBootstrapped', '1');
    setSupervisorBotId(null);
    await i18n.changeLanguage('en');
  });

  it('portals CreateBotDialog directly into document.body outside the narrow dock container', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([], []);
    const { container } = renderWithProviders(
      <div data-testid="narrow-sidebar" style={{ width: 240 }}>
        <WorkspaceBotsDockPanel />
      </div>,
      transport
    );

    const createBtn = await screen.findByRole('button', {
      name: /Create your first bot/i,
    });
    expect(container.querySelector('.settings-surface')).toBeNull();
    expect(container.querySelector('select')).toBeNull();

    await user.click(createBtn);

    const dialog = await screen.findByRole('dialog');
    expect(container.contains(dialog)).toBe(false);
    expect(document.body.contains(dialog)).toBe(true);
  });

  it('scopes CreateBotDialog and CreateGroupDialog overlays to Zone B workspace stage host when mounted', async () => {
    const user = userEvent.setup();
    const stageHost = document.createElement('div');
    stageHost.setAttribute('data-testid', 'workspace-stage-creation-overlay');
    document.body.appendChild(stageHost);
    const unregisterStageHost = registerWorkspaceStageCreationHost(stageHost);
    const dismissSessionSpy = vi.fn();
    window.addEventListener(
      DISMISS_CREATE_SESSION_OVERLAY_EVENT,
      dismissSessionSpy
    );

    try {
      const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
      const { container } = renderWithProviders(
        <WorkspaceBotsDockPanel />,
        transport
      );

      await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);

      // Open CreateBotDialog from the sidebar "+" menu
      await user.click(screen.getByRole('button', { name: 'Create' }));
      await user.click(await screen.findByText(/New Bot/i));

      const botDialog = await within(stageHost).findByRole('dialog');
      expect(stageHost.contains(botDialog)).toBe(true);
      expect(container.contains(botDialog)).toBe(false);
      const botOverlay = stageHost.querySelector(
        '[data-dialog-scope="container"]'
      );
      expect(botOverlay).not.toBeNull();
      expect(botOverlay?.className).toContain('collaboration-thread-overlay');
      expect(botOverlay?.className).toContain('absolute');
      expect(botOverlay?.className).not.toContain('fixed');
      expect(document.querySelector('.dialog-backdrop')).toBeNull();
      expect(dismissSessionSpy).toHaveBeenCalledTimes(1);

      // Switching to CreateGroupDialog replaces CreateBotDialog inside Zone B
      await user.click(screen.getByRole('button', { name: 'Create' }));
      await user.click(await screen.findByText(/New Group/i));

      await waitFor(() => {
        expect(within(stageHost).getAllByRole('dialog')).toHaveLength(1);
        expect(
          within(stageHost).getByTestId('collaboration-create-bot-list')
        ).toBeInTheDocument();
      });
      expect(document.querySelector('.dialog-backdrop')).toBeNull();
      expect(dismissSessionSpy).toHaveBeenCalledTimes(2);

      // Global collaboration-create dismiss event closes the Zone B overlay
      act(() => {
        dismissCollaborationCreateOverlays();
      });
      await waitFor(() => {
        expect(within(stageHost).queryByRole('dialog')).toBeNull();
      });

      // Selecting a bot in Zone A dismisses an open CreateBotDialog
      await user.click(screen.getByRole('button', { name: 'Create' }));
      await user.click(await screen.findByText(/New Bot/i));
      await within(stageHost).findByRole('dialog');

      await user.click(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`));
      await waitFor(() => {
        expect(within(stageHost).queryByRole('dialog')).toBeNull();
      });
    } finally {
      window.removeEventListener(
        DISMISS_CREATE_SESSION_OVERLAY_EVENT,
        dismissSessionSpy
      );
      unregisterStageHost();
      stageHost.remove();
    }
  });

  it('opens the selected bot or group in the wide collaboration stage panel', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    await user.click(botRow);

    expect(openOrFocusPanelMock).toHaveBeenCalledWith(
      botCollaborationPanelId(MOCK_BOT.id),
      MOCK_BOT.name,
      expect.objectContaining({
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: MOCK_BOT.id,
        spaceId: null,
        initialSection: null,
        initialTaskCreateKind: null,
        sectionNonce: expect.any(Number),
      })
    );

    const groupRow = await screen.findByTestId(
      `dock-group-row-${MOCK_GROUP.id}`
    );
    await user.click(groupRow);

    expect(openOrFocusPanelMock).toHaveBeenCalledWith(
      groupCollaborationPanelId(MOCK_GROUP.id),
      MOCK_GROUP.name,
      expect.objectContaining({
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'group',
        spaceId: MOCK_GROUP.id,
        botId: null,
        initialSection: null,
        sectionNonce: expect.any(Number),
      })
    );
  });

  it('switches WorkspaceCollaborationStagePanel between frameless Bot and Group stages with glass capsules', async () => {
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    let paramListener:
      | ((next: WorkspaceCollaborationStageParams) => void)
      | null = null;

    const mockApi = {
      onDidParametersChange: vi.fn(
        (cb: (next: WorkspaceCollaborationStageParams) => void) => {
          paramListener = cb;
          return { dispose: vi.fn() };
        }
      ),
      updateParameters: vi.fn(),
    };

    renderWithProviders(
      <WorkspaceCollaborationStagePanel
        params={{ targetType: 'bot', botId: MOCK_BOT.id, spaceId: null }}
        api={mockApi as never}
      />,
      transport
    );

    const stage = await screen.findByTestId(
      'workspace-collaboration-stage-panel'
    );
    expect(stage.getAttribute('data-stage-mode')).toBe('bot');
    expect(await screen.findByTestId('global-bots-workbench')).toBeTruthy();
    expect(await screen.findByTestId('bot-glass-capsule')).toHaveAttribute(
      'data-expanded',
      'false'
    );
    // Frameless inside Dockview tab: no nested bordered card shell or sidebar
    expect(screen.getByTestId('bot-workbench-shell').className).not.toContain(
      'rounded-lg'
    );
    expect(stage.querySelector('aside')).toBeNull();

    await act(async () => {
      paramListener?.({
        targetType: 'group',
        spaceId: MOCK_GROUP.id,
        botId: null,
      });
    });

    await waitFor(() => {
      expect(stage.getAttribute('data-stage-mode')).toBe('group');
    });
    expect(await screen.findByTestId('global-group-workbench')).toBeTruthy();
    expect(await screen.findByTestId('group-glass-capsule')).toHaveAttribute(
      'data-expanded',
      'false'
    );
    expect(stage.querySelector('aside')).toBeNull();
  });

  it('supports promoting a Bot to the Supervisor slot and stepping down via context menu', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const slot = await screen.findByTestId('collaboration-supervisor-slot');
    expect(slot).toHaveAttribute('data-supervisor-empty', 'true');

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    fireEvent.contextMenu(botRow);

    await user.click(
      await screen.findByRole('menuitem', { name: /Set as supervisor/i })
    );

    const supervisorButton = await screen.findByTestId(
      'collaboration-supervisor-button'
    );
    expect(supervisorButton).toHaveTextContent(MOCK_BOT.name);
    expect(screen.queryByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeNull();

    // Right-click supervisor slot to step down
    fireEvent.contextMenu(supervisorButton);
    await user.click(
      await screen.findByRole('menuitem', { name: /Step down as supervisor/i })
    );

    await waitFor(() => {
      expect(
        screen.getByTestId('collaboration-supervisor-slot')
      ).toHaveAttribute('data-supervisor-empty', 'true');
    });
    expect(
      await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`)
    ).toBeTruthy();
  });

  it('filters the dock list by type (groups vs bots) via the Filter & Sort popover', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`);

    await user.click(screen.getByTestId('collaboration-filter-button'));
    await user.click(await screen.findByTestId('collaboration-filter-type'));

    // First click on Type filters to Groups only
    await waitFor(() => {
      expect(screen.queryByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeNull();
    });
    expect(screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)).toBeTruthy();

    // Second click on Type toggles to Bots only
    await user.click(screen.getByTestId('collaboration-filter-type'));
    await waitFor(() => {
      expect(
        screen.queryByTestId(`dock-group-row-${MOCK_GROUP.id}`)
      ).toBeNull();
    });
    expect(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeTruthy();

    // Reset back to active time shows both
    await user.click(screen.getByTestId('collaboration-filter-activity'));
    expect(
      await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`)
    ).toBeTruthy();
    expect(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeTruthy();
  });

  it('deletes selected bots and groups in Batch Delete mode', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`);

    await user.click(screen.getByTestId('collaboration-batch-delete-button'));

    await user.click(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`));
    await user.click(screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`));

    await user.click(screen.getByRole('button', { name: 'Delete' }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: MOCK_BOT.id,
        deleteHomeDir: false,
      });
      expect(call).toHaveBeenCalledWith('group_v2.delete', {
        groupId: MOCK_GROUP.id,
        deleteHomeDir: false,
      });
    });
  });

  it('auto-creates the default Master Bot and promotes it into the Supervisor slot once', async () => {
    window.localStorage.removeItem('dimo.botV2.masterBootstrapped');
    const createdMaster: BotRecord = {
      id: 'bot-master',
      slug: 'master',
      name: 'Master',
      homePath: '~/.dimo/bots/master',
      defaultAgentId: 'claude_code',
      defaultModel: null,
      status: 'active',
      createdAt: '2026-12-01T00:00:00Z',
      updatedAt: '2026-12-01T00:00:00Z',
    };
    const botStore: BotRecord[] = [MOCK_BOT];
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.list') return [...botStore];
        if (command === 'bot_v2.create') {
          botStore.push(createdMaster);
          return createdMaster;
        }
        if (command === 'group_v2.list') return [];
        if (command === 'bot_v2.items_list') return [];
        if (command === 'bot_v2.migration_status') {
          return {
            needsConnectorInheritanceSelection: false,
            migratedBotCount: 0,
            migratedAccountCount: 0,
          };
        }
        return args ? [] : [];
      }
    );
    const transport: BackendTransport = {
      environment: 'desktop',
      call: call as BackendTransport['call'],
      listen: vi.fn(async () => () => {}),
    };

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.create',
        expect.objectContaining({
          request: expect.objectContaining({
            name: 'Master',
            slug: 'master',
          }),
        })
      );
    });

    const supervisorButton = await screen.findByTestId(
      'collaboration-supervisor-button'
    );
    expect(supervisorButton).toHaveTextContent('Master');
    expect(window.localStorage.getItem('dimo.botV2.masterBootstrapped')).toBe(
      '1'
    );
  });

  it('starts a new conversation from the Bot context menu and persists supervisor flag to backend', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    fireEvent.contextMenu(botRow);

    await user.click(
      await screen.findByRole('menuitem', { name: /New conversation/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_new_session', {
        botId: MOCK_BOT.id,
      });
    });
    expect(openOrFocusPanelMock).toHaveBeenCalledWith(
      botCollaborationPanelId(MOCK_BOT.id),
      MOCK_BOT.name,
      {
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: MOCK_BOT.id,
        spaceId: null,
        initialSection: null,
        initialTaskCreateKind: null,
        sectionNonce: expect.any(Number),
      }
    );

    // Promote bot to supervisor and assert backend persistence of isSupervisor: true
    fireEvent.contextMenu(botRow);
    await user.click(
      await screen.findByRole('menuitem', { name: /Set as supervisor/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.update', {
        botId: MOCK_BOT.id,
        request: expect.objectContaining({
          isSupervisor: true,
        }),
      });
    });
  });

  it('displays latest chat message preview beneath Bot name instead of Agent or Model name', async () => {
    const botWithPreview: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-with-preview',
      name: 'Preview Bot',
      defaultAgentId: 'claude_code',
      defaultModel: 'claude-sonnet-4-5',
      lastMessagePreview: '已完成构建验证，准备发布',
      lastMessageAt: '2026-12-01T01:00:00Z',
    };
    const botWithoutPreview: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-no-preview',
      slug: 'silent-bot',
      name: 'Silent Bot',
      defaultAgentId: 'claude_code',
      defaultModel: 'claude-sonnet-4-5',
      lastMessagePreview: null,
      lastMessageAt: null,
    };

    const { transport } = createTransport(
      [botWithPreview, botWithoutPreview],
      []
    );
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    expect(
      await screen.findByTestId(`dock-bot-last-message-${botWithPreview.id}`)
    ).toHaveTextContent('已完成构建验证，准备发布');

    const silentRow = await screen.findByTestId(
      `dock-bot-row-${botWithoutPreview.id}`
    );
    expect(
      screen.queryByTestId(`dock-bot-last-message-${botWithoutPreview.id}`)
    ).toBeNull();
    expect(silentRow).not.toHaveTextContent('claude-sonnet-4-5');
    expect(silentRow).not.toHaveTextContent('Claude Code');
  });

  it('closes the collaboration stage dockview tab when deleting the last bot and skips redundant sidebar queries', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], []);
    const mockApi = {
      onDidParametersChange: vi.fn(() => ({ dispose: vi.fn() })),
      updateParameters: vi.fn(),
      setTitle: vi.fn(),
      close: vi.fn(),
    };

    renderWithProviders(
      <WorkspaceCollaborationStagePanel
        params={{
          targetType: 'bot',
          botId: MOCK_BOT.id,
          spaceId: null,
          initialSection: 'customize',
        }}
        api={mockApi as never}
      />,
      transport
    );

    const deleteTrigger = await screen.findByRole('button', {
      name: /^delete bot$/i,
    });

    // When migration is not needed and sidebar is hidden, connector accounts list is not fetched eagerly
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.connector_accounts_list',
      expect.anything()
    );

    await user.click(deleteTrigger);

    const confirmButtons = await screen.findAllByRole('button', {
      name: /^delete bot$/i,
    });
    await user.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: MOCK_BOT.id,
        deleteHomeDir: false,
      });
      expect(mockApi.close).toHaveBeenCalledTimes(1);
    });
    expect(mockApi.updateParameters).not.toHaveBeenCalled();
  });

  it('enables Open in Workspace for worker timelines when targetProjectId is null and skips badge queries for non-active bots', async () => {
    const user = userEvent.setup();
    const otherBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-other',
      slug: 'other-bot',
      name: 'Other Bot',
    };
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        switch (command) {
          case 'bot_v2.list':
            return [MOCK_BOT, otherBot];
          case 'bot_v2.items_list':
            if (args.botId === MOCK_BOT.id) {
              return [
                {
                  id: 'item-no-proj',
                  botId: MOCK_BOT.id,
                  groupId: null,
                  parentItemId: null,
                  title: 'Ad-hoc workspace task',
                  summary: null,
                  status: 'working',
                  priority: 'normal',
                  sourceKind: 'user',
                  sourceRef: null,
                  needsYouReason: null,
                  needsYouPayload: null,
                  waitingUntil: null,
                  waitingEventTopic: null,
                  version: 1,
                  createdAt: '2026-11-30T00:00:00Z',
                  updatedAt: '2026-11-30T00:00:00Z',
                  workers: [
                    {
                      id: 'worker-no-proj',
                      itemId: 'item-no-proj',
                      botId: MOCK_BOT.id,
                      delegationRunId: 'del-1',
                      conversationId: 'conv-worker-null-proj',
                      roleLabel: 'Ad-hoc Worker',
                      targetEnvironmentId: null,
                      targetProjectId: null,
                      worktreeStrategy: 'none',
                      worktreePath: null,
                      gitBranch: null,
                      agentId: 'claude-code',
                      modelId: null,
                      status: 'running',
                      progressPhase: 'Working',
                      resultSummary: null,
                      errorMessage: null,
                      handedOverAt: null,
                      createdAt: '2026-11-30T00:00:00Z',
                      updatedAt: '2026-11-30T00:00:00Z',
                      finishedAt: null,
                    },
                  ],
                },
              ];
            }
            return [];
          case 'conversation_detail':
            return {
              summary: {
                id: 'conv-worker-null-proj',
                workspace_id: 'ws-null-proj',
              },
              timeline: { rows: [] },
            };
          case 'bot_v2.chat_ensure':
            return {
              botId: String(args.botId ?? MOCK_BOT.id),
              conversationId: 'conv-bot-release',
              sessionId: 'conv-bot-release',
            };
          case 'bot_v2.chat_list_sessions':
          case 'bot_v2.automations_list':
          case 'group_v2.list':
            return [];
          case 'bot_v2.migration_status':
            return {
              needsConnectorInheritanceSelection: false,
              migratedBotCount: 0,
              migratedAccountCount: 0,
            };
          default:
            return null;
        }
      }
    );
    const transport: BackendTransport = {
      environment: 'desktop',
      call: call as BackendTransport['call'],
      listen: vi.fn(async () => () => {}),
    };

    renderWithProviders(
      <WorkspaceCollaborationStagePanel
        params={{
          targetType: 'bot',
          botId: MOCK_BOT.id,
          spaceId: null,
          initialSection: 'tasks',
          initialSelectedItemId: 'item-no-proj',
        }}
      />,
      transport
    );

    const workerRow = await screen.findByTestId(
      'worker-session-row-worker-no-proj'
    );
    const openTimelineBtn = within(workerRow).getByRole('button', {
      name: /ad-hoc workspace task/i,
    });
    // Badge queries for non-active bots must not run when sidebar is hidden
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.items_list',
      expect.objectContaining({ botId: 'bot-other' })
    );

    await user.click(openTimelineBtn);

    const openWorkspaceBtn = await screen.findByTestId(
      'worker-timeline-open-workspace'
    );
    await user.click(openWorkspaceBtn);

    expect(openSessionTabMock).toHaveBeenCalledWith({
      sessionId: 'conv-worker-null-proj',
      workspaceId: 'ws-null-proj',
    });
  });

  it('expands nested bot (incl. supervisor) and group sessions by default while excluding primary and worker sessions', async () => {
    const user = userEvent.setup();
    const supervisorBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-master',
      slug: 'master',
      name: 'Master',
      isSupervisor: true,
    };
    const { transport, call } = createTransport(
      [supervisorBot, MOCK_BOT],
      [MOCK_GROUP],
      {
        botSessionsByBotId: {
          [supervisorBot.id]: [
            {
              conversationId: 'conv-master-extra',
              name: 'Daily Triage',
              createdAt: '2026-12-01T02:00:00Z',
              updatedAt: '2026-12-01T02:05:00Z',
              isActive: false,
              isPrimary: false,
            },
            {
              conversationId: 'conv-master-primary',
              name: 'Master Primary',
              createdAt: '2026-12-01T01:00:00Z',
              updatedAt: '2026-12-01T01:05:00Z',
              isActive: true,
              isPrimary: true,
            },
          ],
          [MOCK_BOT.id]: [
            {
              conversationId: 'conv-bot-secondary',
              name: 'Release Checklist',
              createdAt: '2026-12-01T03:00:00Z',
              updatedAt: '2026-12-01T03:10:00Z',
              isActive: false,
              isPrimary: false,
            },
            {
              conversationId: 'conv-bot-worker',
              name: 'Dispatched Worker Run',
              createdAt: '2026-12-01T02:30:00Z',
              updatedAt: '2026-12-01T02:45:00Z',
              isActive: false,
              isPrimary: false,
            },
            {
              conversationId: 'conv-bot-primary',
              name: 'Main Thread',
              createdAt: '2026-12-01T01:00:00Z',
              updatedAt: '2026-12-01T01:00:00Z',
              isActive: true,
              isPrimary: true,
            },
          ],
        },
        botItemsByBotId: {
          [MOCK_BOT.id]: [
            {
              id: 'item-w-1',
              botId: MOCK_BOT.id,
              groupId: null,
              parentItemId: null,
              title: 'Run checks',
              summary: '',
              status: 'working',
              priority: 'normal',
              sourceKind: 'user',
              sourceRef: null,
              needsYouReason: null,
              needsYouPayload: null,
              waitingUntil: null,
              waitingEventTopic: null,
              version: 1,
              createdAt: '2026-12-01T02:30:00Z',
              updatedAt: '2026-12-01T02:30:00Z',
              workers: [
                {
                  id: 'wrk-1',
                  itemId: 'item-w-1',
                  botId: MOCK_BOT.id,
                  delegationRunId: null,
                  conversationId: 'conv-bot-worker',
                  roleLabel: 'Runner',
                  targetEnvironmentId: null,
                  targetProjectId: null,
                  worktreeStrategy: 'none',
                  worktreePath: null,
                  gitBranch: null,
                  agentId: 'claude-code',
                  modelId: null,
                  status: 'running',
                  progressPhase: null,
                  resultSummary: null,
                  errorMessage: null,
                  handedOverAt: null,
                  createdAt: '2026-12-01T02:30:00Z',
                  updatedAt: '2026-12-01T02:30:00Z',
                  finishedAt: null,
                },
              ],
            },
          ],
        },
        groupSessionsByGroupId: {
          [MOCK_GROUP.id]: [
            {
              conversationId: 'gsess-secondary',
              name: 'Hotfix Plan',
              createdAt: '2026-12-01T04:00:00Z',
              updatedAt: '2026-12-01T04:15:00Z',
              isActive: false,
              isPrimary: false,
            },
            {
              conversationId: 'gsess-primary',
              name: 'Release Squad',
              createdAt: '2026-12-01T01:00:00Z',
              updatedAt: '2026-12-01T01:00:00Z',
              isActive: true,
              isPrimary: true,
            },
          ],
        },
      }
    );

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    // 1. Default expanded under Supervisor Bot, regular Bot, and Group
    expect(
      await screen.findByTestId(
        `dock-bot-session-${supervisorBot.id}-conv-master-extra`
      )
    ).toHaveTextContent('Daily Triage');
    expect(
      screen.queryByTestId(
        `dock-bot-session-${supervisorBot.id}-conv-master-primary`
      )
    ).toBeNull();

    const botChildBtn = await screen.findByTestId(
      `dock-bot-session-${MOCK_BOT.id}-conv-bot-secondary`
    );
    expect(botChildBtn).toHaveTextContent('Release Checklist');
    // Primary session and dispatched Worker conversation must be excluded
    expect(
      screen.queryByTestId(`dock-bot-session-${MOCK_BOT.id}-conv-bot-primary`)
    ).toBeNull();
    expect(
      screen.queryByTestId(`dock-bot-session-${MOCK_BOT.id}-conv-bot-worker`)
    ).toBeNull();

    const groupChildBtn = await screen.findByTestId(
      `dock-group-session-${MOCK_GROUP.id}-gsess-secondary`
    );
    expect(groupChildBtn).toHaveTextContent('Hotfix Plan');
    expect(
      screen.queryByTestId(`dock-group-session-${MOCK_GROUP.id}-gsess-primary`)
    ).toBeNull();

    // 2. Clicking a nested Bot session switches to it; clicking the parent Bot row switches back to primary
    await user.click(botChildBtn);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_switch_session', {
        botId: MOCK_BOT.id,
        conversationId: 'conv-bot-secondary',
      });
    });
    expect(botChildBtn).toHaveAttribute('aria-current', 'true');

    await user.click(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_switch_session', {
        botId: MOCK_BOT.id,
        conversationId: 'conv-bot-primary',
      });
    });
    expect(botChildBtn).not.toHaveAttribute('aria-current', 'true');

    // 3. Clicking a nested Group session switches to it; clicking parent Group row switches back to primary
    await user.click(groupChildBtn);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_switch_session', {
        groupId: MOCK_GROUP.id,
        sessionId: 'gsess-secondary',
      });
    });
    expect(groupChildBtn).toHaveAttribute('aria-current', 'true');

    await user.click(screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_switch_session', {
        groupId: MOCK_GROUP.id,
        sessionId: 'gsess-primary',
      });
    });

    // 4. Multi-session count badge renders next to Bot name (no chevron) and expand toggle blurs pointer focus
    const toggleBtn = screen.getByTestId(
      `dock-toggle-sessions-bot-${MOCK_BOT.id}`
    );
    const countBadge = screen.getByTestId(
      `dock-collapsed-count-bot-${MOCK_BOT.id}`
    );
    expect(countBadge).toHaveTextContent('1');
    expect(
      countBadge.closest('.collaboration-contact-name-line')
    ).not.toBeNull();
    expect(countBadge.closest('.workspace-session-meta-idle')).toBeNull();
    expect(countBadge.querySelector('svg')).toBeNull();

    await user.click(toggleBtn);
    expect(
      screen.queryByTestId(`dock-nested-sessions-bot-${MOCK_BOT.id}`)
    ).toBeNull();
    expect(document.activeElement).not.toBe(toggleBtn);
    expect(
      screen.getByTestId(`dock-collapsed-count-bot-${MOCK_BOT.id}`)
    ).toHaveTextContent('1');

    await user.click(toggleBtn);
    expect(
      screen.getByTestId(`dock-nested-sessions-bot-${MOCK_BOT.id}`)
    ).toBeInTheDocument();
    expect(document.activeElement).not.toBe(toggleBtn);

    // 5. Group context menu can start a new group conversation
    fireEvent.contextMenu(
      screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)
    );
    const newConvItem = await screen.findByRole('menuitem', {
      name: /new conversation|新建对话/i,
    });
    await user.click(newConvItem);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_new_session', {
        groupId: MOCK_GROUP.id,
      });
    });
  });

  it('keeps Bot/Group list order stable when clicking child sessions or starting a new empty session', async () => {
    const user = userEvent.setup();
    const topBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-top',
      slug: 'mina',
      name: 'Mina',
      updatedAt: '2026-12-01T00:00:00Z',
      lastMessageAt: '2026-12-02T10:00:00Z',
      lastMessagePreview: 'Most recent reply',
    };
    const lowerBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-lower',
      slug: 'hana',
      name: 'Hana',
      // Intentionally newer updatedAt than topBot.lastMessageAt to catch fallback-to-updatedAt bugs
      updatedAt: '2026-12-03T12:00:00Z',
      lastMessageAt: '2026-12-01T08:00:00Z',
      lastMessagePreview: 'Older reply',
    };
    const lowerGroup: GroupSpaceV2Record = {
      ...MOCK_GROUP,
      id: 'grp-lower',
      slug: 'backend-team',
      name: 'Backend Team',
      updatedAt: '2026-12-03T12:30:00Z',
      lastMessageAt: '2026-12-01T06:00:00Z',
      lastMessagePreview: 'Group older message',
    };

    const { transport, call } = createTransport(
      [lowerBot, topBot],
      [lowerGroup],
      {
        botSessionsByBotId: {
          [topBot.id]: [
            {
              conversationId: 'conv-top-primary',
              name: 'Mina Primary',
              createdAt: '2026-12-01T00:00:00Z',
              updatedAt: '2026-12-02T10:00:00Z',
              isActive: true,
              isPrimary: true,
            },
          ],
          [lowerBot.id]: [
            {
              conversationId: 'conv-lower-secondary',
              name: 'Hana Secondary',
              createdAt: '2026-12-02T00:00:00Z',
              updatedAt: '2026-12-02T00:00:00Z',
              isActive: false,
              isPrimary: false,
            },
            {
              conversationId: 'conv-lower-primary',
              name: 'Hana Primary',
              createdAt: '2026-12-01T00:00:00Z',
              updatedAt: '2026-12-01T08:00:00Z',
              isActive: true,
              isPrimary: true,
            },
          ],
        },
        groupSessionsByGroupId: {
          [lowerGroup.id]: [
            {
              conversationId: 'gsess-lower-secondary',
              name: 'Sprint Review',
              createdAt: '2026-12-02T00:00:00Z',
              updatedAt: '2026-12-02T00:00:00Z',
              isActive: false,
              isPrimary: false,
            },
            {
              conversationId: 'gsess-lower-primary',
              name: 'Backend Primary',
              createdAt: '2026-12-01T00:00:00Z',
              updatedAt: '2026-12-01T06:00:00Z',
              isActive: true,
              isPrimary: true,
            },
          ],
        },
      }
    );

    const { container } = renderWithProviders(
      <WorkspaceBotsDockPanel />,
      transport
    );

    const getOrderedRowIds = () =>
      Array.from(
        container.querySelectorAll<HTMLElement>(
          '[data-testid^="dock-bot-row-"], [data-testid^="dock-group-row-"]'
        )
      ).map((el) => el.getAttribute('data-testid'));

    const lowerBotSessionBtn = await screen.findByTestId(
      `dock-bot-session-${lowerBot.id}-conv-lower-secondary`
    );
    const lowerGroupSessionBtn = await screen.findByTestId(
      `dock-group-session-${lowerGroup.id}-gsess-lower-secondary`
    );

    const expectedOrder = [
      `dock-bot-row-${topBot.id}`,
      `dock-bot-row-${lowerBot.id}`,
      `dock-group-row-${lowerGroup.id}`,
    ];
    expect(getOrderedRowIds()).toEqual(expectedOrder);

    const botListCallsBefore = call.mock.calls.filter(
      ([cmd]) => cmd === 'bot_v2.list'
    ).length;
    const groupListCallsBefore = call.mock.calls.filter(
      ([cmd]) => cmd === 'group_v2.list'
    ).length;

    // 1. Clicking lower Bot's nested session must not jump it to the top
    await user.click(lowerBotSessionBtn);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_switch_session', {
        botId: lowerBot.id,
        conversationId: 'conv-lower-secondary',
      });
    });
    expect(getOrderedRowIds()).toEqual(expectedOrder);
    expect(
      call.mock.calls.filter(([cmd]) => cmd === 'bot_v2.list').length
    ).toBe(botListCallsBefore);

    // 2. Clicking lower Group's nested session must not jump it to the top
    await user.click(lowerGroupSessionBtn);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_switch_session', {
        groupId: lowerGroup.id,
        sessionId: 'gsess-lower-secondary',
      });
    });
    expect(getOrderedRowIds()).toEqual(expectedOrder);
    expect(
      call.mock.calls.filter(([cmd]) => cmd === 'group_v2.list').length
    ).toBe(groupListCallsBefore);

    // 3. Starting a new empty conversation on lower Bot must not clear lastMessageAt or push it to top
    fireEvent.contextMenu(screen.getByTestId(`dock-bot-row-${lowerBot.id}`));
    await user.click(
      await screen.findByRole('menuitem', {
        name: /new conversation|新建对话/i,
      })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_new_session', {
        botId: lowerBot.id,
      });
    });
    expect(getOrderedRowIds()).toEqual(expectedOrder);
  });

  it('warns with affected groups when deleting an in-group bot and removes it from sidebar, group members, and CreateGroupDialog', async () => {
    const user = userEvent.setup();
    const survivingBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-surviving',
      slug: 'surviving-bot',
      name: 'Surviving Bot',
    };
    const doomedBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-doomed',
      slug: 'doomed-bot',
      name: 'Doomed Bot',
    };
    let currentBots: BotRecord[] = [survivingBot, doomedBot];
    let currentMemberships = [
      {
        id: 'gm-1',
        groupId: MOCK_GROUP.id,
        botId: doomedBot.id,
        role: 'lead',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
      {
        id: 'gm-2',
        groupId: MOCK_GROUP.id,
        botId: survivingBot.id,
        role: 'member',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
    ];

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        switch (command) {
          case 'bot_v2.list':
            return currentBots;
          case 'bot_v2.delete': {
            const deletedId = String(args.botId);
            currentBots = currentBots.filter((b) => b.id !== deletedId);
            currentMemberships = currentMemberships.filter(
              (m) => m.botId !== deletedId
            );
            return true;
          }
          case 'group_v2.list':
            return [MOCK_GROUP];
          case 'group_v2.get':
            return {
              group: MOCK_GROUP,
              memberships: currentMemberships,
            };
          case 'bot_v2.chat_list_sessions':
          case 'group_v2.chat_list_sessions':
          case 'bot_v2.items_list':
          case 'group_v2.items_list':
          case 'bot_v2.connector_accounts_list':
          case 'bot_v2.connector_bindings_list':
            return [];
          case 'bot_v2.workspace_topology':
            return { generatedAt: '', hosts: [], projects: [], agents: [] };
          case 'bot_v2.migration_status':
            return {
              needsConnectorInheritanceSelection: false,
              migratedBotCount: 0,
              migratedAccountCount: 0,
            };
          default:
            return null;
        }
      }
    );

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const doomedRow = await screen.findByTestId(`dock-bot-row-${doomedBot.id}`);
    // Group initially shows 2 members
    await waitFor(() => {
      expect(
        screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)
      ).toHaveTextContent('(2)');
    });

    // Right-click Doomed Bot -> Delete
    fireEvent.contextMenu(doomedRow);
    await user.click(
      await screen.findByRole('menuitem', { name: /^delete|删除$/i })
    );

    // Confirmation dialog must display warning and the affected group name
    const warning = await screen.findByTestId('delete-bot-group-warning');
    expect(warning).toBeInTheDocument();
    expect(
      screen.getByTestId(`delete-bot-group-item-${MOCK_GROUP.id}`)
    ).toHaveTextContent(MOCK_GROUP.name);

    // Confirm delete
    const confirmButtons = screen.getAllByRole('button', {
      name: /^delete bot|删除助手$/i,
    });
    await user.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: doomedBot.id,
        deleteHomeDir: false,
      });
    });

    // Bot disappears from sidebar and group member count drops to (1)
    await waitFor(() => {
      expect(
        screen.queryByTestId(`dock-bot-row-${doomedBot.id}`)
      ).not.toBeInTheDocument();
      expect(
        screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)
      ).toHaveTextContent('(1)');
    });

    // Open CreateGroupDialog -> Doomed Bot must NOT appear as a selectable member
    await user.click(screen.getByRole('button', { name: /create|新建/i }));
    await user.click(
      await screen.findByRole('menuitem', { name: /group|群组/i })
    );

    const createBotList = await screen.findByTestId(
      'collaboration-create-bot-list'
    );
    expect(
      within(createBotList).getByRole('button', { name: survivingBot.name })
    ).toBeInTheDocument();
    expect(
      within(createBotList).queryByRole('button', { name: doomedBot.name })
    ).not.toBeInTheDocument();
  });

  it('prompts confirmation listing surviving groups when batch-deleting a bot that is still in a group', async () => {
    const user = userEvent.setup();
    const memberBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-member-batch',
      slug: 'member-batch',
      name: 'Member Batch Bot',
    };
    let currentBots: BotRecord[] = [memberBot];
    let currentMemberships = [
      {
        id: 'gm-batch-1',
        groupId: MOCK_GROUP.id,
        botId: memberBot.id,
        role: 'lead',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
    ];

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        switch (command) {
          case 'bot_v2.list':
            return currentBots;
          case 'bot_v2.delete': {
            const deletedId = String(args.botId);
            currentBots = currentBots.filter((b) => b.id !== deletedId);
            currentMemberships = currentMemberships.filter(
              (m) => m.botId !== deletedId
            );
            return true;
          }
          case 'group_v2.list':
            return [MOCK_GROUP];
          case 'group_v2.get':
            return {
              group: MOCK_GROUP,
              memberships: currentMemberships,
            };
          case 'bot_v2.chat_list_sessions':
          case 'group_v2.chat_list_sessions':
          case 'bot_v2.items_list':
          case 'group_v2.items_list':
          case 'bot_v2.connector_accounts_list':
          case 'bot_v2.connector_bindings_list':
            return [];
          case 'bot_v2.workspace_topology':
            return { generatedAt: '', hosts: [], projects: [], agents: [] };
          case 'bot_v2.migration_status':
            return {
              needsConnectorInheritanceSelection: false,
              migratedBotCount: 0,
              migratedAccountCount: 0,
            };
          default:
            return null;
        }
      }
    );

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-bot-row-${memberBot.id}`);
    await waitFor(() => {
      expect(
        screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)
      ).toHaveTextContent('(1)');
    });

    // Enter batch delete mode, select ONLY the bot (leaving MOCK_GROUP surviving)
    await user.click(screen.getByTestId('collaboration-batch-delete-button'));
    await user.click(screen.getByTestId(`dock-bot-row-${memberBot.id}`));
    await user.click(screen.getByRole('button', { name: 'Delete' }));

    // Must show confirmation dialog listing the surviving group before deleting
    const dialog = await screen.findByTestId('batch-delete-bot-group-dialog');
    expect(dialog).toBeInTheDocument();
    expect(
      screen.getByTestId(`batch-delete-bot-group-item-${MOCK_GROUP.id}`)
    ).toHaveTextContent(MOCK_GROUP.name);
    expect(call).not.toHaveBeenCalledWith('bot_v2.delete', expect.anything());

    // Confirming executes the delete
    const confirmButtons = screen.getAllByRole('button', {
      name: /^delete bot|删除助手$/i,
    });
    await user.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: memberBot.id,
        deleteHomeDir: false,
      });
    });
  });

  it('opens distinct Dockview tabs for consecutive Bots and renders Agent icons with compact relative times (16h, 1d) in nested sessions', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const nowMs = Date.now();
    const sixteenHoursAgo = new Date(nowMs - 16 * 3600 * 1000).toISOString();
    const oneDayAgo = new Date(nowMs - 26 * 3600 * 1000).toISOString();

    const mina: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-mina',
      slug: 'mina',
      name: 'Mina',
      defaultAgentId: 'claude_code',
      lastMessageAt: sixteenHoursAgo,
      lastMessagePreview: '继续把任务推进完',
    };
    const hana: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-hana',
      slug: 'hana',
      name: 'Hana',
      defaultAgentId: 'codex',
      lastMessageAt: oneDayAgo,
      lastMessagePreview: '已完成排查',
    };

    const { transport } = createTransport([mina, hana], [], {
      botSessionsByBotId: {
        [mina.id]: [
          {
            conversationId: 'conv-mina-primary',
            name: 'Mina Primary',
            createdAt: oneDayAgo,
            updatedAt: sixteenHoursAgo,
            isActive: true,
            isPrimary: true,
            agentId: 'claude_code',
          },
          {
            conversationId: 'conv-mina-codex',
            name: 'Mina Coord Follow-up',
            createdAt: oneDayAgo,
            updatedAt: sixteenHoursAgo,
            isActive: false,
            isPrimary: false,
            agentId: 'codex',
          },
          {
            conversationId: 'conv-mina-yesterday',
            name: 'Mina Yesterday Task',
            createdAt: oneDayAgo,
            updatedAt: oneDayAgo,
            isActive: false,
            isPrimary: false,
            agentId: 'claude_code',
          },
        ],
      },
    });

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const minaRow = await screen.findByTestId(`dock-bot-row-${mina.id}`);
    const hanaRow = await screen.findByTestId(`dock-bot-row-${hana.id}`);

    // Compact relative time labels (16h, 1d) instead of long localized phrases
    expect(minaRow).toHaveTextContent('16h');
    expect(minaRow).not.toHaveTextContent('小时前');
    expect(hanaRow).toHaveTextContent('1d');
    expect(hanaRow).not.toHaveTextContent('天前');

    const nestedCodexRow = await screen.findByTestId(
      `dock-bot-session-${mina.id}-conv-mina-codex`
    );
    const nestedYesterdayRow = await screen.findByTestId(
      `dock-bot-session-${mina.id}-conv-mina-yesterday`
    );
    expect(nestedCodexRow).toHaveTextContent('16h');
    expect(nestedYesterdayRow).toHaveTextContent('1d');
    // Renders the session's Agent icon (not Lucide generic message-square)
    const codexImg = nestedCodexRow.querySelector('img');
    const claudeImg = nestedYesterdayRow.querySelector('img');
    expect(codexImg?.getAttribute('src')).toContain('codex');
    expect(claudeImg?.getAttribute('src')).toContain('claude');
    expect(nestedCodexRow.querySelector('.lucide-message-square')).toBeNull();

    // Consecutive clicks on Mina then Hana open distinct panel IDs (do not overwrite each other)
    await user.click(minaRow);
    await user.click(hanaRow);

    expect(openOrFocusPanelMock).toHaveBeenNthCalledWith(
      1,
      botCollaborationPanelId(mina.id),
      'Mina',
      expect.objectContaining({
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: mina.id,
      })
    );
    expect(openOrFocusPanelMock).toHaveBeenNthCalledWith(
      2,
      botCollaborationPanelId(hana.id),
      'Hana',
      expect.objectContaining({
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: hana.id,
      })
    );
    expect(openOrFocusPanelMock.mock.calls[0][0]).not.toBe(
      openOrFocusPanelMock.mock.calls[1][0]
    );
  });

  it('deletes only the targeted Bot/Group child session without deleting the Bot or Group', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], [MOCK_GROUP], {
      botSessionsByBotId: {
        [MOCK_BOT.id]: [
          {
            conversationId: 'conv-release-primary',
            name: 'Release Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'done',
          },
          {
            conversationId: 'conv-release-child',
            name: 'Release Child Topic',
            createdAt: '2026-12-01T02:00:00Z',
            updatedAt: '2026-12-01T03:00:00Z',
            isActive: false,
            isPrimary: false,
            status: 'done',
          },
        ],
      },
      groupSessionsByGroupId: {
        [MOCK_GROUP.id]: [
          {
            conversationId: 'gsess-group-primary',
            name: 'Backend Squad Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'done',
          },
          {
            conversationId: 'gsess-group-child',
            name: 'Backend Squad Child Topic',
            createdAt: '2026-12-01T02:00:00Z',
            updatedAt: '2026-12-01T03:00:00Z',
            isActive: false,
            isPrimary: false,
            status: 'todo',
          },
        ],
      },
    });

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const botChildRow = await screen.findByTestId(
      `dock-bot-session-${MOCK_BOT.id}-conv-release-child`
    );
    fireEvent.contextMenu(botChildRow);
    const deleteSessionItem = await screen.findByRole('menuitem', {
      name: /delete session|删除会话/i,
    });
    await user.click(deleteSessionItem);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_delete_session', {
        botId: MOCK_BOT.id,
        conversationId: 'conv-release-child',
      });
    });
    expect(call).not.toHaveBeenCalledWith('bot_v2.delete', expect.anything());
    expect(
      screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`)
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(
        screen.queryByTestId(
          `dock-bot-session-${MOCK_BOT.id}-conv-release-child`
        )
      ).not.toBeInTheDocument();
    });

    // Also delete Group child session via hover delete button
    const groupChildDeleteBtn = await screen.findByTestId(
      `dock-group-session-delete-${MOCK_GROUP.id}-gsess-group-child`
    );
    await user.click(groupChildDeleteBtn);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_delete_session', {
        groupId: MOCK_GROUP.id,
        sessionId: 'gsess-group-child',
      });
    });
    expect(call).not.toHaveBeenCalledWith('group_v2.delete', expect.anything());
    expect(
      screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(
        screen.queryByTestId(
          `dock-group-session-${MOCK_GROUP.id}-gsess-group-child`
        )
      ).not.toBeInTheDocument();
    });
  });

  it('switches to and opens the newly created Bot/Group session immediately', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP], {
      botSessionsByBotId: {
        [MOCK_BOT.id]: [
          {
            conversationId: 'conv-release-primary',
            name: 'Release Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'done',
          },
        ],
      },
      groupSessionsByGroupId: {
        [MOCK_GROUP.id]: [
          {
            conversationId: 'gsess-group-primary',
            name: 'Backend Squad Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'done',
          },
        ],
      },
    });

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    fireEvent.contextMenu(botRow);
    await user.click(
      await screen.findByRole('menuitem', {
        name: /new conversation|新建会话/i,
      })
    );

    await waitFor(() => {
      expect(openOrFocusPanelMock).toHaveBeenCalledWith(
        botCollaborationPanelId(MOCK_BOT.id),
        MOCK_BOT.name,
        expect.objectContaining({
          targetType: 'bot',
          botId: MOCK_BOT.id,
          initialSection: null,
          sectionNonce: expect.any(Number),
        })
      );
    });
    const newBotSessionBtn = await screen.findByTestId(
      `dock-bot-session-${MOCK_BOT.id}-conv-${MOCK_BOT.id}-new`
    );
    expect(newBotSessionBtn).toHaveAttribute('aria-current', 'true');

    const groupRow = await screen.findByTestId(
      `dock-group-row-${MOCK_GROUP.id}`
    );
    fireEvent.contextMenu(groupRow);
    await user.click(
      await screen.findByRole('menuitem', {
        name: /new conversation|新建会话/i,
      })
    );

    await waitFor(() => {
      expect(openOrFocusPanelMock).toHaveBeenCalledWith(
        groupCollaborationPanelId(MOCK_GROUP.id),
        MOCK_GROUP.name,
        expect.objectContaining({
          targetType: 'group',
          spaceId: MOCK_GROUP.id,
          initialSection: null,
          sectionNonce: expect.any(Number),
        })
      );
    });
    const newGroupSessionBtn = await screen.findByTestId(
      `dock-group-session-${MOCK_GROUP.id}-gsess-${MOCK_GROUP.id}-new`
    );
    expect(newGroupSessionBtn).toHaveAttribute('aria-current', 'true');
  });

  it('renders a spinning status indicator for executing sessions and static dots for other statuses', async () => {
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP], {
      botSessionsByBotId: {
        [MOCK_BOT.id]: [
          {
            conversationId: 'conv-release-primary',
            name: 'Release Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'done',
          },
          {
            conversationId: 'conv-release-running',
            name: 'Running Build',
            createdAt: '2026-12-01T02:00:00Z',
            updatedAt: '2026-12-01T03:00:00Z',
            isActive: false,
            isPrimary: false,
            status: 'inprogress',
          },
          {
            conversationId: 'conv-release-review',
            name: 'Needs Review',
            createdAt: '2026-12-01T02:00:00Z',
            updatedAt: '2026-12-01T02:30:00Z',
            isActive: false,
            isPrimary: false,
            status: 'inreview',
          },
        ],
      },
      groupSessionsByGroupId: {
        [MOCK_GROUP.id]: [
          {
            conversationId: 'gsess-group-primary',
            name: 'Group Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'todo',
          },
          {
            conversationId: 'gsess-group-running',
            name: 'Group Executing',
            createdAt: '2026-12-01T02:00:00Z',
            updatedAt: '2026-12-01T03:00:00Z',
            isActive: false,
            isPrimary: false,
            status: 'inprogress',
          },
        ],
      },
    });

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    // Executing Bot child session renders a spinning circle icon
    const runningBotSessionDot = await screen.findByTestId(
      `dock-bot-session-status-${MOCK_BOT.id}-conv-release-running`
    );
    expect(runningBotSessionDot.tagName.toLowerCase()).toBe('svg');
    expect(runningBotSessionDot).toHaveAttribute('data-status', 'inprogress');
    expect(runningBotSessionDot.getAttribute('class')).toContain(
      'animate-spin'
    );

    // Non-executing Bot child session renders a static status dot span
    const reviewBotSessionDot = await screen.findByTestId(
      `dock-bot-session-status-${MOCK_BOT.id}-conv-release-review`
    );
    expect(reviewBotSessionDot.tagName.toLowerCase()).toBe('span');
    expect(reviewBotSessionDot).toHaveAttribute('data-status', 'inreview');
    expect(reviewBotSessionDot.getAttribute('class')).not.toContain(
      'animate-spin'
    );

    // Parent Bot & Group rows reflect executing child session with spinner
    const parentBotStatus = await screen.findByTestId(
      `dock-bot-status-${MOCK_BOT.id}`
    );
    expect(parentBotStatus.tagName.toLowerCase()).toBe('svg');
    expect(parentBotStatus).toHaveAttribute('data-status', 'inprogress');

    const parentGroupStatus = await screen.findByTestId(
      `dock-group-status-${MOCK_GROUP.id}`
    );
    expect(parentGroupStatus.tagName.toLowerCase()).toBe('svg');
    expect(parentGroupStatus).toHaveAttribute('data-status', 'inprogress');
  });

  it('derives Bot and Group status tones from canonical session status instead of defaulting active entries to done', async () => {
    const doneBot = {
      ...MOCK_BOT,
      id: 'bot-done-check',
      name: 'Done Bot',
      slug: 'done-bot',
    };
    const { transport } = createTransport([MOCK_BOT, doneBot], [MOCK_GROUP], {
      botSessionsByBotId: {
        [MOCK_BOT.id]: [
          {
            conversationId: 'conv-idle-primary',
            name: 'Idle Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'todo',
          },
        ],
        [doneBot.id]: [
          {
            conversationId: 'conv-done-primary',
            name: 'Done Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'done',
          },
        ],
      },
      groupSessionsByGroupId: {
        [MOCK_GROUP.id]: [
          {
            conversationId: 'gsess-idle-primary',
            name: 'Group Primary',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            isPrimary: true,
            status: 'todo',
          },
        ],
      },
    });

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const idleBotDot = await screen.findByTestId(
      `dock-bot-status-${MOCK_BOT.id}`
    );
    expect(idleBotDot).toHaveAttribute('data-status', 'todo');

    const doneBotDot = await screen.findByTestId(
      `dock-bot-status-${doneBot.id}`
    );
    expect(doneBotDot).toHaveAttribute('data-status', 'done');

    const idleGroupDot = await screen.findByTestId(
      `dock-group-status-${MOCK_GROUP.id}`
    );
    expect(idleGroupDot).toHaveAttribute('data-status', 'todo');
  });

  it('does not render hover edit buttons on Bot or Supervisor rows', async () => {
    const supervisorBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-sup-1',
      slug: 'master',
      name: 'Master',
      isSupervisor: true,
    };
    const { transport } = createTransport([supervisorBot, MOCK_BOT], []);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    expect(
      screen.queryByRole('button', { name: /rename bot|重命名助手/i })
    ).toBeNull();
  });

  it('switches cleanly between multiple Bot tabs and Group tabs in Dockview even when bots/groups resolve after mount', async () => {
    const masterBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-master',
      slug: 'master',
      name: 'Master',
      isSupervisor: true,
    };
    const kunaBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-kuna',
      slug: 'kuna',
      name: 'kuna',
    };
    const squadGroup: GroupSpaceV2Record = {
      ...MOCK_GROUP,
      id: 'grp-omni',
      slug: 'omni-squad',
      name: '万能小组',
    };

    let resolveBotsList!: (value: BotRecord[]) => void;
    let resolveGroupsList!: (value: GroupSpaceV2Record[]) => void;
    const deferredBots = new Promise<BotRecord[]>((resolve) => {
      resolveBotsList = resolve;
    });
    const deferredGroups = new Promise<GroupSpaceV2Record[]>((resolve) => {
      resolveGroupsList = resolve;
    });

    const base = createTransport([masterBot, kunaBot], [squadGroup]);
    const deferredTransport: BackendTransport = {
      ...base.transport,
      call: vi.fn(async (command: string, args?: Record<string, unknown>) => {
        if (command === 'bot_v2.list_bots') {
          return deferredBots;
        }
        if (command === 'group_v2.list') {
          return deferredGroups;
        }
        return base.transport.call(command, args);
      }),
    };

    let dockApi: DockviewApi | null = null;
    const dockComponents = {
      [PANEL_IDS.COLLABORATION_SPACE]: WorkspaceCollaborationStagePanel,
    };
    const handleReady = (event: DockviewReadyEvent) => {
      dockApi = event.api;
      event.api.addPanel({
        id: botCollaborationPanelId(masterBot.id),
        component: PANEL_IDS.COLLABORATION_SPACE,
        title: masterBot.name,
        params: {
          __component: PANEL_IDS.COLLABORATION_SPACE,
          targetType: 'bot',
          botId: masterBot.id,
          spaceId: null,
        },
      });
      event.api.addPanel({
        id: botCollaborationPanelId(kunaBot.id),
        component: PANEL_IDS.COLLABORATION_SPACE,
        title: kunaBot.name,
        params: {
          __component: PANEL_IDS.COLLABORATION_SPACE,
          targetType: 'bot',
          botId: kunaBot.id,
          spaceId: null,
        },
      });
      event.api.addPanel({
        id: groupCollaborationPanelId(squadGroup.id),
        component: PANEL_IDS.COLLABORATION_SPACE,
        title: squadGroup.name,
        params: {
          __component: PANEL_IDS.COLLABORATION_SPACE,
          targetType: 'group',
          botId: null,
          spaceId: squadGroup.id,
        },
      });
      event.api
        .getPanel(botCollaborationPanelId(masterBot.id))
        ?.api.setActive();
    };

    const { container } = renderWithProviders(
      <div style={{ width: 960, height: 640 }}>
        <DockviewReact
          components={dockComponents}
          defaultTabComponent={WorkspaceDockviewTab}
          onReady={handleReady}
        />
      </div>,
      deferredTransport
    );

    await waitFor(() => {
      expect(dockApi).not.toBeNull();
    });
    const dnd = installDockviewPointerTabDnd(container);

    try {
      // Resolve bot & group queries AFTER all three Dockview panels have mounted
      await act(async () => {
        resolveBotsList([masterBot, kunaBot]);
        resolveGroupsList([squadGroup]);
        await Promise.resolve();
      });

      const clickDockTab = (panelId: string) => {
        const inner = container.querySelector<HTMLElement>(
          `[data-panel-id="${panelId}"]`
        );
        expect(inner).not.toBeNull();
        fireEvent.pointerDown(inner!, {
          button: 0,
          pointerId: 1,
          clientX: 40,
          clientY: 16,
        });
        fireEvent.pointerUp(window, {
          button: 0,
          pointerId: 1,
          clientX: 40,
          clientY: 16,
        });
      };

      const activeStage = () =>
        container.querySelector<HTMLElement>(
          '.dv-content-container [data-testid="workspace-collaboration-stage-panel"]'
        );

      // Initially active Master tab renders Master
      await waitFor(() => {
        const stage = activeStage();
        expect(stage).not.toBeNull();
        expect(
          within(stage!).queryByTestId(`bot-header-avatar-${masterBot.id}`)
        ).not.toBeNull();
      });

      // Switch to kuna tab — must render kuna, NOT stay locked on Master
      clickDockTab(botCollaborationPanelId(kunaBot.id));
      await waitFor(() => {
        expect(dockApi?.activePanel?.id).toBe(
          botCollaborationPanelId(kunaBot.id)
        );
        const stage = activeStage();
        expect(stage).not.toBeNull();
        expect(
          within(stage!).queryByTestId(`bot-header-avatar-${kunaBot.id}`)
        ).not.toBeNull();
        expect(
          within(stage!).queryByTestId(`bot-header-avatar-${masterBot.id}`)
        ).toBeNull();
      });

      // Switch to Group tab
      clickDockTab(groupCollaborationPanelId(squadGroup.id));
      await waitFor(() => {
        expect(dockApi?.activePanel?.id).toBe(
          groupCollaborationPanelId(squadGroup.id)
        );
        const stage = activeStage();
        expect(stage?.getAttribute('data-stage-mode')).toBe('group');
        expect(
          within(stage!).queryByTestId('group-glass-capsule')
        ).not.toBeNull();
      });

      // Switch back to Master tab, then back to kuna tab
      clickDockTab(botCollaborationPanelId(masterBot.id));
      await waitFor(() => {
        expect(dockApi?.activePanel?.id).toBe(
          botCollaborationPanelId(masterBot.id)
        );
        const stage = activeStage();
        expect(
          within(stage!).queryByTestId(`bot-header-avatar-${masterBot.id}`)
        ).not.toBeNull();
      });

      clickDockTab(botCollaborationPanelId(kunaBot.id));
      await waitFor(() => {
        expect(dockApi?.activePanel?.id).toBe(
          botCollaborationPanelId(kunaBot.id)
        );
        const stage = activeStage();
        expect(
          within(stage!).queryByTestId(`bot-header-avatar-${kunaBot.id}`)
        ).not.toBeNull();
      });
    } finally {
      dnd.dispose();
    }
  });

  it('keeps second Group tab locked to its own group when group list resolves after mount and falls back to api.id on partial param updates', async () => {
    const firstBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-first',
      slug: 'first',
      name: 'First Bot',
    };
    const secondBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-second',
      slug: 'second',
      name: 'Second Bot',
    };
    const firstGroup: GroupSpaceV2Record = {
      ...MOCK_GROUP,
      id: 'grp-first',
      slug: 'first-group',
      name: 'First Group',
    };
    const secondGroup: GroupSpaceV2Record = {
      ...MOCK_GROUP,
      id: 'grp-second',
      slug: 'second-group',
      name: 'Second Group',
    };

    let resolveGroups!: (value: GroupSpaceV2Record[]) => void;
    const deferredGroups = new Promise<GroupSpaceV2Record[]>((resolve) => {
      resolveGroups = resolve;
    });
    const base = createTransport(
      [firstBot, secondBot],
      [firstGroup, secondGroup]
    );
    const transport: BackendTransport = {
      ...base.transport,
      call: vi.fn(async (command: string, args?: Record<string, unknown>) => {
        if (command === 'group_v2.list') {
          return deferredGroups;
        }
        return base.transport.call(command, args);
      }),
    };

    let botParamListener:
      | ((next: WorkspaceCollaborationStageParams) => void)
      | null = null;
    const botPanelApi = {
      id: botCollaborationPanelId(secondBot.id),
      onDidParametersChange: vi.fn(
        (cb: (next: WorkspaceCollaborationStageParams) => void) => {
          botParamListener = cb;
          return { dispose: vi.fn() };
        }
      ),
      updateParameters: vi.fn(),
      setTitle: vi.fn(),
    };
    const groupPanelApi = {
      id: groupCollaborationPanelId(secondGroup.id),
      onDidParametersChange: vi.fn(() => ({ dispose: vi.fn() })),
      updateParameters: vi.fn(),
      setTitle: vi.fn(),
    };

    renderWithProviders(
      <>
        <WorkspaceCollaborationStagePanel
          params={{}}
          api={botPanelApi as never}
        />
        <WorkspaceCollaborationStagePanel
          params={{
            targetType: 'group',
            spaceId: secondGroup.id,
            botId: null,
          }}
          api={groupPanelApi as never}
        />
      </>,
      transport
    );

    // Partial parameter update without botId must keep secondBot via api.id
    await act(async () => {
      botParamListener?.({ sectionNonce: 99 });
      resolveGroups([firstGroup, secondGroup]);
      await Promise.resolve();
    });

    expect(
      await screen.findByTestId(`bot-header-avatar-${secondBot.id}`)
    ).toBeInTheDocument();
    expect(screen.queryByTestId(`bot-header-avatar-${firstBot.id}`)).toBeNull();

    await waitFor(() => {
      const groupCapsule = screen.getByTestId('group-glass-capsule');
      expect(groupCapsule).toHaveTextContent('Second Group');
    });
  });

  it('edits only the group name inline with cancel (x) and confirm (check) icon buttons while keeping row avatar and subtitle intact', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`);
    const renameBtn = screen.getByRole('button', {
      name: /rename group|重命名群组/i,
    });
    await user.click(renameBtn);

    // Inline name editor replaces only the name slot, never the bulky rename card
    expect(screen.queryByTestId('collaboration-inline-rename-card')).toBeNull();
    expect(
      screen.getByTestId(`dock-group-status-${MOCK_GROUP.id}`)
    ).toBeInTheDocument();
    expect(
      screen.getByTestId(`dock-group-last-message-${MOCK_GROUP.id}`)
    ).toBeInTheDocument();

    const input = screen.getByTestId(
      `dock-group-rename-input-${MOCK_GROUP.id}`
    ) as HTMLInputElement;
    const cancelBtn = screen.getByTestId(
      `dock-group-rename-cancel-${MOCK_GROUP.id}`
    );
    const confirmBtn = screen.getByTestId(
      `dock-group-rename-confirm-${MOCK_GROUP.id}`
    );
    expect(confirmBtn).toBeInTheDocument();
    expect(input.value).toBe(MOCK_GROUP.name);

    // Cancel exits without calling group_v2.update
    await user.clear(input);
    await user.type(input, 'Discarded Name');
    await user.click(cancelBtn);
    expect(
      screen.queryByTestId(`dock-group-rename-input-${MOCK_GROUP.id}`)
    ).toBeNull();
    expect(call).not.toHaveBeenCalledWith('group_v2.update', expect.anything());

    // Confirm saves the new name and exits rename mode
    await user.click(
      screen.getByRole('button', { name: /rename group|重命名群组/i })
    );
    const nextInput = screen.getByTestId(
      `dock-group-rename-input-${MOCK_GROUP.id}`
    );
    await user.clear(nextInput);
    await user.type(nextInput, 'Renamed Squad');
    await user.click(
      screen.getByTestId(`dock-group-rename-confirm-${MOCK_GROUP.id}`)
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: MOCK_GROUP.id,
        name: 'Renamed Squad',
      });
    });
    await waitFor(() => {
      expect(
        screen.queryByTestId(`dock-group-rename-input-${MOCK_GROUP.id}`)
      ).toBeNull();
    });
  });

  it('seeds the default Master bot with the active UI language persona when bootstrapping in English', async () => {
    const previousLang = i18n.language;
    localStorage.removeItem('dimo.botV2.masterBootstrapped');
    await i18n.changeLanguage('en');
    try {
      const { transport, call } = createTransport([], []);
      renderWithProviders(<WorkspaceBotsDockPanel />, transport);

      await waitFor(() => {
        expect(call).toHaveBeenCalledWith(
          'bot_v2.create',
          expect.objectContaining({
            request: expect.objectContaining({
              slug: 'master',
              isSupervisor: true,
              soulMarkdown: DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
            }),
          })
        );
      });
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLang);
      });
    }
  });

  it('skips a stale Master migration when the language changes during a read', async () => {
    let finishRead!: (file: { content: string }) => void;
    const pendingRead = new Promise<{ content: string }>((resolve) => {
      finishRead = resolve;
    });
    const call = vi
      .fn()
      .mockReturnValueOnce(pendingRead)
      .mockResolvedValue({ content: DEFAULT_MASTER_BOT_PERSONA_PROMPT });
    const first = syncDefaultMasterBotPersona({ call }, 'master', 'en');
    await waitFor(() => expect(call).toHaveBeenCalledOnce());
    const latest = syncDefaultMasterBotPersona({ call }, 'master', 'zh-CN');
    finishRead({ content: DEFAULT_MASTER_BOT_PERSONA_PROMPT });
    expect(await Promise.all([first, latest])).toEqual([false, false]);
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );
  });

  it('migrates an existing unedited default Master persona to the active UI language without touching edited personas', async () => {
    expect(
      resolveMigratedMasterPersona(DEFAULT_MASTER_BOT_PERSONA_PROMPT, 'en')
    ).toBe(DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN);
    expect(
      resolveMigratedMasterPersona(
        DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
        'zh-CN'
      )
    ).toBe(DEFAULT_MASTER_BOT_PERSONA_PROMPT);
    expect(
      resolveMigratedMasterPersona(
        `${DEFAULT_MASTER_BOT_PERSONA_PROMPT}\nCustom note`,
        'en'
      )
    ).toBeNull();

    // Exact match -> writes new language default
    const writeCalls: Array<Record<string, unknown>> = [];
    const transportUnedited = {
      call: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'bot_v2.home_read_file') {
          return {
            relativePath: 'SOUL.md',
            content: DEFAULT_MASTER_BOT_PERSONA_PROMPT,
          };
        }
        if (cmd === 'bot_v2.home_write_file') {
          writeCalls.push(args ?? {});
          return {
            relativePath: 'SOUL.md',
            content: args?.content ?? '',
          };
        }
        return null;
      }),
    };
    const migrated = await syncDefaultMasterBotPersona(
      transportUnedited as unknown as Pick<BackendTransport, 'call'>,
      'bot-master',
      'en'
    );
    expect(migrated).toBe(true);
    expect(writeCalls).toEqual([
      {
        botId: 'bot-master',
        relativePath: 'SOUL.md',
        content: DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
      },
    ]);

    // Edited persona -> untouched
    const transportEdited = {
      call: vi.fn(async (cmd: string) => {
        if (cmd === 'bot_v2.home_read_file') {
          return {
            relativePath: 'SOUL.md',
            content: '# Master\nCustom edited instructions',
          };
        }
        return null;
      }),
    };
    const migratedEdited = await syncDefaultMasterBotPersona(
      transportEdited as unknown as Pick<BackendTransport, 'call'>,
      'bot-master',
      'en'
    );
    expect(migratedEdited).toBe(false);
    expect(transportEdited.call).not.toHaveBeenCalledWith(
      'bot_v2.home_write_file',
      expect.anything()
    );
  });

  it.each([
    ['desktop', true],
    ['web', false],
  ] as const)(
    'only lets the owning desktop rewrite an unedited Master persona (%s)',
    async (environment, rewrites) => {
      const previousLang = i18n.language;
      await i18n.changeLanguage('en');
      try {
        const { transport, call } = createTransport(
          [{ ...MOCK_BOT, slug: 'master', name: 'Master' }],
          []
        );
        const base = call.getMockImplementation() as (
          command: string,
          args?: Record<string, unknown>
        ) => Promise<unknown>;
        call.mockImplementation((async (
          command: string,
          args?: Record<string, unknown>
        ) =>
          command === 'bot_v2.home_read_file'
            ? {
                relativePath: 'SOUL.md',
                content: DEFAULT_MASTER_BOT_PERSONA_PROMPT,
              }
            : base(command, args)) as never);
        renderWithProviders(<WorkspaceBotsDockPanel />, {
          ...transport,
          environment,
        } as typeof transport);

        await screen.findAllByText('Master');
        if (rewrites) {
          await waitFor(() =>
            expect(call).toHaveBeenCalledWith(
              'bot_v2.home_write_file',
              expect.objectContaining({
                content: DEFAULT_MASTER_BOT_PERSONA_PROMPT_EN,
              })
            )
          );
        } else {
          await act(async () => {
            await new Promise((resolve) => setTimeout(resolve, 20));
          });
          expect(call).not.toHaveBeenCalledWith(
            'bot_v2.home_write_file',
            expect.anything()
          );
        }
      } finally {
        await act(async () => {
          await i18n.changeLanguage(previousLang);
        });
      }
    }
  );
});
