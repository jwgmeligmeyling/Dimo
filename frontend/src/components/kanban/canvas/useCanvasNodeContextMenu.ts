import {
  createElement,
  useCallback,
  useContext,
  useMemo,
  useState,
  type MouseEvent,
} from 'react';
import { QueryClientContext } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { confirmCloseWorkspacePanel } from '@/components/panels/previewPanelDirty';
import { openWorkspaceTerminal } from '@/components/layout/panels/openWorkspaceTerminal';
import {
  buildWorkspaceTabContextMenu,
  type WorkspaceTabContextMenuKind,
  type WorkspaceTabMenuAgentOption,
  type WorkspaceTabMenuLabels,
} from '@/components/layout/panels/workspaceTabContextMenu';
import { toast } from '@/components/ui/toast';
import { useOptionalWorktree } from '@/contexts/WorktreeContext';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import { useSelectableAgents } from '@/features/agents/useSelectableAgents';
import { resolveHostBrowserContribution } from '@/features/host-browser/hostBrowserEngine';
import { usePluginHostContributions } from '@/hooks/usePluginHostContributions';
import { requestCreateAgentSessionInExecutionArea } from '@/lib/requestCreateSession';
import {
  getDefaultTerminalShell,
  getTerminalShellOptions,
  getTerminalWorkspaceKey,
} from '@/lib/terminalPreferences';
import {
  isEditorTerminalPanelId,
  tabIdFromEditorTerminalPanelId,
} from '@/lib/workspaceTerminalTabs';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import { useTerminalStore } from '@/stores/useTerminalStore';
import { terminalHostPlatform } from '@/utils/platform';
import { requestPreviewTabRefresh } from '@/utils/previewTabRefresh';
import {
  buildCanvasPluginPanelRequest,
  buildCanvasTerminalPanelRequest,
} from './canvasPanelRequests';
import { useSessionCanvasView } from './CanvasViewContext';
import { runWithCanvasParentNode } from './canvasWorkspaceBridge';

export interface UseCanvasNodeContextMenuOptions {
  instanceId: string;
  sessionId?: string | null;
  workspaceId?: string | null;
  panelId?: string | null;
  panelComponent?: string | null;
  panelTitle?: string | null;
  panelParams?: Record<string, unknown>;
}

export function resolveCanvasNodeTabKind(
  panelComponent?: string | null,
  panelId?: string | null,
  sessionId?: string | null
): WorkspaceTabContextMenuKind {
  if (
    panelComponent === PANEL_IDS.COLLABORATION_SPACE ||
    panelComponent === 'member-session'
  ) {
    return 'space';
  }
  if (
    panelComponent === PANEL_IDS.TERMINAL ||
    (panelId && isEditorTerminalPanelId(panelId))
  ) {
    return 'terminal';
  }
  if (Boolean(sessionId) || panelComponent === PANEL_IDS.AI_CHAT) {
    return 'session';
  }
  return 'default';
}

interface CanvasNodeContextMenuPopoverProps
  extends UseCanvasNodeContextMenuOptions {
  x: number;
  y: number;
  onClose: () => void;
}

function CanvasNodeContextMenuPopover({
  instanceId,
  sessionId,
  workspaceId,
  panelId,
  panelComponent,
  panelTitle,
  panelParams,
  x,
  y,
  onClose,
}: CanvasNodeContextMenuPopoverProps) {
  const { t } = useTranslation('panels');
  const queryClient = useContext(QueryClientContext);
  const worktree = useOptionalWorktree();
  const activeWorktreeId = worktree?.activeWorktreeId ?? null;
  const system = useOptionalUserSystem();
  const pluginPanels = usePluginHostContributions('app_panel');
  const selectableAgents = useSelectableAgents();
  const {
    removeCard,
    closeOtherCanvasNodes,
    duplicateCanvasNode,
    openOrFocusPanelNode,
    sortCanvasNodes,
    onCreateSessionWithExecutor,
    onNewSession,
  } = useSessionCanvasView();

  const enabledAgents = useMemo<WorkspaceTabMenuAgentOption[]>(() => {
    const installedEnabled = selectableAgents.filter(isEnabledInstalledAgent);
    const list =
      installedEnabled.length > 0
        ? installedEnabled.map((agent) => ({
            id: agent.agentId,
            label: agent.displayName || getAgentName(agent.agentId),
          }))
        : Object.keys(system?.profiles ?? {}).map((agentId) => ({
            id: agentId,
            label: getAgentName(agentId),
          }));
    const effectiveList =
      list.length > 0
        ? list
        : [{ id: 'CLAUDE_CODE', label: getAgentName('CLAUDE_CODE') }];
    return effectiveList.map((agent) => ({
      id: agent.id,
      label: agent.label,
      iconNode: createElement(AgentIcon, {
        agent: agent.id,
        className: 'h-3.5 w-3.5 shrink-0',
      }),
    }));
  }, [selectableAgents, system?.profiles]);

  const hostPlatform = terminalHostPlatform(system?.environment?.os_type);
  const shells = getTerminalShellOptions(hostPlatform);
  const defaultShell = getDefaultTerminalShell(
    system?.config,
    system?.environment?.os_type
  );
  const browser = resolveHostBrowserContribution(pluginPanels);

  const labels: WorkspaceTabMenuLabels = useMemo(
    () => ({
      basicGroup: t('tabCreation.basicGroup', '基础'),
      newGroup: t('tabCreation.new', '新建'),
      refresh: t('tabCreation.refresh', '刷新'),
      duplicateTerminal: t('tabCreation.duplicateTerminal', '复制Terminal'),
      spaceDetails: t('tabCreation.spaceDetails', '详情信息'),
      newAssistant: t('tabCreation.newAssistant', '新助手'),
      newGroupChat: t('tabCreation.newGroupChat', '新群聊'),
      session: t('tabCreation.session', '会话'),
      sessionDetails: t('tabCreation.sessionDetails', '会话详情'),
      processes: t('tabCreation.processes', '执行进程'),
      close: t('tabCreation.close', '关闭'),
      closeCurrent: t('tabCreation.closeCurrent', '关闭当前'),
      closeOthers: t('tabCreation.closeOthers', '关闭其他'),
      split: t('tabCreation.split', '拆分'),
      splitDown: t('tabCreation.splitDown', '向下拆分'),
      splitLeft: t('tabCreation.splitLeft', '向左拆分'),
      splitRight: t('tabCreation.splitRight', '向右拆分'),
      new: t('tabCreation.new', '新建'),
      note: t('tabCreation.note', '笔记'),
      review: t('tabCreation.review', '审阅'),
      terminal: t('tabCreation.terminal', '终端'),
      browser: t('tabCreation.browser', '浏览器'),
      sort: t('tabCreation.sort', '排序'),
      sortByName: t('tabCreation.sortByName', '按名称排序'),
    }),
    [t]
  );

  const tabKind = resolveCanvasNodeTabKind(panelComponent, panelId, sessionId);

  const spawnTerminalNode = useCallback(
    (shell?: string, cwd?: string | null) => {
      runWithCanvasParentNode(instanceId, () => {
        openWorkspaceTerminal({
          shell,
          defaultShell,
          workspaceId: getTerminalWorkspaceKey(
            workspaceId ?? activeWorktreeId ?? null
          ),
          openInEditor: (chosenShell) => {
            openOrFocusPanelNode?.(
              buildCanvasTerminalPanelRequest({
                shell: chosenShell,
                shells,
                fallbackTitle: labels.terminal,
                cwd,
                parentNodeId: instanceId,
              })
            );
          },
          onExternalError: (error) => {
            toast.error(t('terminalHeader.openExternalFailed'), {
              description:
                error instanceof Error
                  ? error.message
                  : t('terminalHeader.confirmWarpInstalled'),
            });
          },
        });
      });
    },
    [
      activeWorktreeId,
      defaultShell,
      instanceId,
      labels.terminal,
      openOrFocusPanelNode,
      shells,
      t,
      workspaceId,
    ]
  );

  const duplicateTerminal = useCallback(() => {
    const termWsKey = getTerminalWorkspaceKey(workspaceId ?? activeWorktreeId);
    const termState = useTerminalStore.getState();
    const wsSessions = termWsKey
      ? (termState.sessionsByWorkspace[termWsKey] ?? [])
      : [];
    const targetTabId =
      (typeof panelParams?.tabId === 'string' ? panelParams.tabId : null) ||
      (panelId ? tabIdFromEditorTerminalPanelId(panelId) : null) ||
      (termWsKey ? termState.activeTabByWorkspace[termWsKey] : null);
    const sourceSession = wsSessions.find((s) => s.tabId === targetTabId);
    const shellToUse =
      sourceSession?.shell ||
      (typeof panelParams?.shell === 'string' ? panelParams.shell : null) ||
      defaultShell;
    const cwdToUse =
      sourceSession?.cwd ||
      (typeof panelParams?.cwd === 'string' ? panelParams.cwd : null) ||
      null;
    spawnTerminalNode(shellToUse, cwdToUse);
  }, [
    activeWorktreeId,
    defaultShell,
    panelId,
    panelParams?.cwd,
    panelParams?.shell,
    panelParams?.tabId,
    spawnTerminalNode,
    workspaceId,
  ]);

  const openSpaceDetails = useCallback(() => {
    runWithCanvasParentNode(instanceId, () => {
      const paramSpaceId =
        typeof panelParams?.spaceId === 'string' &&
        panelParams.spaceId.length > 0
          ? panelParams.spaceId
          : null;
      const paramConversationId =
        typeof panelParams?.conversationId === 'string' &&
        panelParams.conversationId.length > 0
          ? panelParams.conversationId
          : null;
      const spaceId =
        paramSpaceId ||
        (paramConversationId ? `direct:${paramConversationId}` : null) ||
        'default-space';
      const detailTitle = paramConversationId
        ? t('tabCreation.assistantDetails')
        : t('tabCreation.spaceDetailsTitle', {
            title: panelTitle || t('tabCreation.collaborationSpaceDefault'),
          });
      openOrFocusPanelNode?.({
        id: `space-collection-${spaceId}`,
        component: 'space-collection',
        title: detailTitle,
        params: {
          spaceId,
          ...(paramConversationId
            ? { conversationId: paramConversationId }
            : {}),
        },
        expanded: true,
        parentNodeId: instanceId,
      });
    });
  }, [
    instanceId,
    openOrFocusPanelNode,
    panelParams?.conversationId,
    panelParams?.spaceId,
    panelTitle,
    t,
  ]);

  const openSession = useCallback(
    (agentId?: string) => {
      const chosenAgentId = agentId || enabledAgents[0]?.id;
      runWithCanvasParentNode(instanceId, () => {
        if (chosenAgentId && onCreateSessionWithExecutor) {
          onCreateSessionWithExecutor(chosenAgentId, instanceId);
          return;
        }
        if (onNewSession) {
          onNewSession(instanceId);
          return;
        }
        if (chosenAgentId) {
          requestCreateAgentSessionInExecutionArea(chosenAgentId);
        }
      });
    },
    [enabledAgents, instanceId, onCreateSessionWithExecutor, onNewSession]
  );

  const menuItems = useMemo(() => {
    const nonBrowserPlugins = pluginPanels.filter(
      (item) =>
        !browser || item.pluginId !== browser.pluginId || item.id !== browser.id
    );

    return buildWorkspaceTabContextMenu(labels, {
      tabKind,
      refresh: () =>
        requestPreviewTabRefresh({
          panelId: panelId || instanceId,
          filePath:
            typeof panelParams?.filePath === 'string'
              ? panelParams.filePath
              : null,
          queryClient,
        }),
      duplicateTerminal,
      openSpaceDetails,
      openSession,
      agents: enabledAgents,
      isSessionTab: tabKind === 'session',
      openSessionDetails: () =>
        runWithCanvasParentNode(instanceId, () => {
          openOrFocusPanelNode?.({
            id: sessionId
              ? `${PANEL_IDS.SESSION_DETAILS}-${sessionId}`
              : PANEL_IDS.SESSION_DETAILS,
            component: PANEL_IDS.SESSION_DETAILS,
            title: labels.sessionDetails ?? t('tabCreation.sessionDetails'),
            params: {
              sessionId: sessionId ?? null,
              workspaceId: workspaceId ?? activeWorktreeId ?? null,
            },
            expanded: true,
            parentNodeId: instanceId,
          });
        }),
      openProcesses: () =>
        runWithCanvasParentNode(instanceId, () => {
          openOrFocusPanelNode?.({
            id: sessionId
              ? `${PANEL_IDS.PROCESSES}-${sessionId}`
              : PANEL_IDS.PROCESSES,
            component: PANEL_IDS.PROCESSES,
            title: labels.processes ?? t('tabCreation.processes'),
            params: {
              sessionId: sessionId ?? null,
              workspaceId: workspaceId ?? activeWorktreeId ?? null,
            },
            expanded: true,
            parentNodeId: instanceId,
          });
        }),
      closeCurrent: () => {
        if (
          !confirmCloseWorkspacePanel(panelId || instanceId, panelComponent)
        ) {
          return;
        }
        removeCard(instanceId);
      },
      closeOthers: () => {
        closeOtherCanvasNodes?.(instanceId);
      },
      canSplit: true,
      splitDown: () => {
        duplicateCanvasNode?.(instanceId);
      },
      splitLeft: () => {
        duplicateCanvasNode?.(instanceId);
      },
      splitRight: () => {
        duplicateCanvasNode?.(instanceId);
      },
      openNote: () =>
        runWithCanvasParentNode(instanceId, () => {
          openOrFocusPanelNode?.({
            id: PANEL_IDS.NOTES,
            component: PANEL_IDS.NOTES,
            title: labels.note,
            expanded: true,
            parentNodeId: instanceId,
          });
        }),
      openReview: () =>
        runWithCanvasParentNode(instanceId, () => {
          openOrFocusPanelNode?.({
            id: PANEL_IDS.DIFFS,
            component: PANEL_IDS.DIFFS,
            title: labels.review,
            expanded: true,
            parentNodeId: instanceId,
          });
        }),
      openTerminal: (shell?: string) => spawnTerminalNode(shell),
      shells,
      openBrowser: browser
        ? () =>
            runWithCanvasParentNode(instanceId, () => {
              openOrFocusPanelNode?.(
                buildCanvasPluginPanelRequest(browser, {
                  forceMultiInstance: true,
                  fallbackIcon: 'globe',
                  parentNodeId: instanceId,
                })
              );
            })
        : undefined,
      pluginItems: nonBrowserPlugins.map((item) => ({
        id: `plugin-${item.pluginId}:${item.id}`,
        label: item.label,
        onSelect: () =>
          runWithCanvasParentNode(instanceId, () => {
            openOrFocusPanelNode?.(
              buildCanvasPluginPanelRequest(item, {
                parentNodeId: instanceId,
              })
            );
          }),
      })),
      sortByName: () => {
        sortCanvasNodes?.();
      },
      includeLayoutActions: false,
    });
  }, [
    activeWorktreeId,
    browser,
    closeOtherCanvasNodes,
    duplicateCanvasNode,
    duplicateTerminal,
    enabledAgents,
    instanceId,
    labels,
    openOrFocusPanelNode,
    openSession,
    openSpaceDetails,
    panelComponent,
    panelId,
    panelParams?.filePath,
    pluginPanels,
    queryClient,
    removeCard,
    t,
    sessionId,
    shells,
    sortCanvasNodes,
    spawnTerminalNode,
    tabKind,
    workspaceId,
  ]);

  return createElement(ProductContextMenu, {
    x,
    y,
    items: menuItems,
    onClose,
  });
}

export function useCanvasNodeContextMenu(
  options: UseCanvasNodeContextMenuOptions
) {
  const [menuPosition, setMenuPosition] = useState<{
    x: number;
    y: number;
  } | null>(null);

  const openContextMenu = useCallback((event: MouseEvent<HTMLElement>) => {
    event.preventDefault();
    event.stopPropagation();
    setMenuPosition({ x: event.clientX, y: event.clientY });
  }, []);

  const closeContextMenu = useCallback(() => {
    setMenuPosition(null);
  }, []);

  const contextMenuElement = menuPosition
    ? createElement(CanvasNodeContextMenuPopover, {
        ...options,
        x: menuPosition.x,
        y: menuPosition.y,
        onClose: closeContextMenu,
      })
    : null;

  return {
    openContextMenu,
    contextMenuElement,
  };
}
