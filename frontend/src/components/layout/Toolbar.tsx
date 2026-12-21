import i18n from '@/i18n';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import { sessionsApi, useOpenSettings } from '@/lib/api';
import {
  useMemo,
  useCallback,
  useEffect,
  useRef,
  startTransition,
} from 'react';
import { Icon } from '@astryxdesign/core/Icon';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  Settings,
  Plus,
  PanelLeft,
  PanelRight,
  PanelsTopLeft,
  RotateCcw,
  Infinity as InfinityIcon,
  LayoutDashboard,
  LayoutGrid,
  List,
  Columns2,
  MessagesSquare,
  Monitor,
  Puzzle,
} from 'lucide-react';
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from '@/components/ui/tooltip';
import {
  preserveCreateSessionQuery,
  resolveWorkspaceTabNavigation,
} from '@/lib/createSessionHref';
import { requestCreateSessionInExecutionArea } from '@/lib/requestCreateSession';
import { HomeLogoMenu } from '@/components/layout/HomeLogoMenu';
import { paths } from '@/lib/paths';
import { useProject } from '@/contexts/ProjectContext';
import { useKanbanSessionContext } from '@/contexts/KanbanSessionContext';
import { useWorktree } from '@/contexts/WorktreeContext';
import { useOpenProjectInEditor } from '@/hooks/useOpenProjectInEditor';
import { OpenInIdeButton } from '@/components/ide/OpenInIdeButton';
import { useLocalDesktopHost } from '@/lib/desktopShell';
import { useProjectRepos } from '@/hooks';
import { useProjectWorktrees } from '@/hooks/useProjectWorktrees';
import { useShallow } from 'zustand/react/shallow';
import { useLayoutStore } from '@/stores/useLayoutStore';
import { useWindowProjectsStore } from '@/stores/useWindowProjectsStore';
import type { WorkspaceTab } from '@/stores/useLayoutStore';
import {
  COLLABORATION_WORKSPACE_TAB,
  effectiveWorkspaceTab,
  fallbackWorkspaceTab,
} from '@/lib/hostSurfaceIds';
import { useUserSystem } from '@/components/ConfigProvider';
import {
  chromeHidesNativeSurface,
  parkNativeSurfaceThen,
} from '@/lib/nativeSurfaceHandoff';
import { useKanbanViews } from '@/hooks/useKanbanViews';
import { usePanelActions } from '@/hooks/usePanelActions';
import { useKanbanBoardStyle } from '@/lib/kanbanBoardStyle';
import {
  setWorkspaceStageStyle,
  useWorkspaceStageStyle,
} from '@/lib/workspaceStageStyle';
import { shouldShowKanbanMonitor } from '@/lib/kanbanZoneVisibility';
import {
  toggleKanbanCanvasListVisible,
  useKanbanCanvasListVisible,
} from '@/lib/kanbanCanvasListVisible';
import { useRepoBranches } from '@/hooks/useRepoBranches';
import {
  resolveDefaultProjectWorkspace,
  shouldBindDefaultGitWorkspace,
} from '@/lib/workspaceDefault';
import { HostSelector } from '@/components/layout/HostSelector';
import { ProjectQuickSwitcher } from '@/components/layout/ProjectQuickSwitcher';
import { useSlotContributions, useViews } from '@dimoai/plugin-sdk';
import { collectPluginToolbarTabs } from './toolbarTabs';
import {
  contributionMetadata,
  usePluginHostContributions,
} from '@/hooks/usePluginHostContributions';
import { contributionIconComponent } from '@/components/plugins/contributionIcon';
import { Slot } from '@/components/plugins/Slot';
import { officialContributionLabel } from '@/pages/plugins/officialPlugins';
import { createPluginControlApi } from '@/lib/api/plugins';
import { useBackendTransport } from '@/lib/transport';
import { logoLeadsWindowChrome } from '@/utils/platform';
import { useWorkspaceOverlay } from '@/contexts/WorkspaceOverlayContext';
import { useCollaborationLayoutStore } from '@/features/collaboration/collaborationLayoutStore';
import { MoreHorizontal } from 'lucide-react';

/** Built-in toolbar tab keys; plugin tab views with these ids are not shown separately. */
const BUILTIN_TOOLBAR_TAB_KEYS: readonly string[] = [
  'kanban',
  'workspace',
  COLLABORATION_WORKSPACE_TAB,
];

function ToolbarDivider() {
  return (
    <div
      data-window-drag-region
      className="workspace-toolbar-divider mx-1 h-6 w-px"
      role="separator"
      aria-orientation="vertical"
    />
  );
}

function WindowChromeLeadingRule() {
  return (
    <div
      data-window-drag-region
      className="window-chrome-leading-rule workspace-toolbar-divider mx-1 h-6 w-px"
      role="separator"
      aria-orientation="vertical"
    />
  );
}

function CanvasSessionListToggleButton() {
  const { t } = useTranslation('panels');
  const listVisible = useKanbanCanvasListVisible();

  return (
    <Button
      variant="ghost"
      size="icon"
      className="h-8 w-8"
      onClick={() => toggleKanbanCanvasListVisible()}
      aria-label={
        listVisible ? t('canvasSessionList.hide') : t('canvasSessionList.show')
      }
      aria-pressed={listVisible}
      title={
        listVisible ? t('canvasSessionList.hide') : t('canvasSessionList.show')
      }
    >
      <List className="h-4 w-4" />
    </Button>
  );
}

export function KanbanLayoutToggles() {
  const { t } = useTranslation('panels');
  const boardStyle = useKanbanBoardStyle();
  const { monitorSessions } = useKanbanSessionContext();
  const isKanbanListVisible = useLayoutStore(
    (state) => state.isKanbanListVisible
  );
  const isKanbanMonitorVisible = useLayoutStore(
    (state) => state.isKanbanMonitorVisible
  );
  const isKanbanSessionVisible = useLayoutStore(
    (state) => state.isKanbanSessionVisible
  );
  const toggleKanbanList = useLayoutStore((state) => state.toggleKanbanList);
  const toggleKanbanMonitor = useLayoutStore(
    (state) => state.toggleKanbanMonitor
  );
  const toggleKanbanSession = useLayoutStore(
    (state) => state.toggleKanbanSession
  );
  const resetKanbanLayout = useLayoutStore((state) => state.resetKanbanLayout);
  const monitorVisible = shouldShowKanbanMonitor(
    isKanbanMonitorVisible,
    monitorSessions.length
  );

  if (boardStyle === 'canvas') {
    return null;
  }

  return (
    <div className="flex items-center gap-0.5">
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            onClick={toggleKanbanList}
            aria-label={t('toolbar.toggleSessionList')}
            aria-pressed={isKanbanListVisible}
          >
            <List className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          {t('toolbar.toggleSessionList')}
        </TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            onClick={toggleKanbanMonitor}
            aria-label={t('toolbar.toggleSessionMonitor')}
            aria-pressed={monitorVisible}
          >
            <Columns2 className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          {t('toolbar.toggleSessionMonitor')}
        </TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            onClick={toggleKanbanSession}
            aria-label={t('toolbar.toggleSessionExecution')}
            aria-pressed={isKanbanSessionVisible}
          >
            <MessagesSquare className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          {t('toolbar.toggleSessionExecution')}
        </TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            onClick={resetKanbanLayout}
            aria-label={t('toolbar.resetKanbanLayout')}
          >
            <RotateCcw className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">
          {t('toolbar.resetKanbanLayout')}
        </TooltipContent>
      </Tooltip>
    </div>
  );
}

export function CollaborationLayoutToggles() {
  const { t } = useTranslation('panels');
  const isSpacesVisible = useCollaborationLayoutStore(
    (state) => state.isSpacesVisible
  );
  const isThreadVisible = useCollaborationLayoutStore(
    (state) => state.isThreadVisible
  );
  const isPreviewVisible = useCollaborationLayoutStore(
    (state) => state.isPreviewVisible
  );
  const hasOpenedSpaceThread = useCollaborationLayoutStore(
    (state) => state.hasOpenedSpaceThread
  );
  const hasMountedPreviewTabs = useCollaborationLayoutStore(
    (state) => state.hasMountedPreviewTabs
  );
  const toggleSpacesVisible = useCollaborationLayoutStore(
    (state) => state.toggleSpacesVisible
  );
  const toggleThreadVisible = useCollaborationLayoutStore(
    (state) => state.toggleThreadVisible
  );
  const togglePreviewVisible = useCollaborationLayoutStore(
    (state) => state.togglePreviewVisible
  );

  const effectiveThreadVisible = hasOpenedSpaceThread && isThreadVisible;
  const effectivePreviewVisible = hasMountedPreviewTabs && isPreviewVisible;
  const canToggleSpaces =
    !isSpacesVisible || effectiveThreadVisible || effectivePreviewVisible;
  const canToggleThread =
    hasOpenedSpaceThread &&
    (!isThreadVisible || isSpacesVisible || effectivePreviewVisible);
  const canTogglePreview =
    hasMountedPreviewTabs &&
    (!isPreviewVisible || isSpacesVisible || effectiveThreadVisible);

  const toggleSpacesLabel = t(
    'toolbar.toggleCollaborationSpaces',
    '显示/隐藏协作空间列表'
  );
  const toggleThreadLabel = t(
    'toolbar.toggleCollaborationThread',
    '显示/隐藏消息区'
  );
  const togglePreviewLabel = t(
    'toolbar.toggleCollaborationPreview',
    '显示/隐藏预览区'
  );

  return (
    <div className="flex items-center gap-0.5">
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            disabled={!canToggleSpaces}
            onClick={toggleSpacesVisible}
            aria-label={toggleSpacesLabel}
            aria-pressed={isSpacesVisible}
          >
            <List className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">{toggleSpacesLabel}</TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            disabled={!canToggleThread}
            onClick={toggleThreadVisible}
            aria-label={toggleThreadLabel}
            aria-pressed={effectiveThreadVisible}
          >
            <MessagesSquare className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">{toggleThreadLabel}</TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="workspace-toolbar-button h-7 w-7"
            disabled={!canTogglePreview}
            onClick={togglePreviewVisible}
            aria-label={togglePreviewLabel}
            aria-pressed={effectivePreviewVisible}
          >
            <Columns2 className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">{togglePreviewLabel}</TooltipContent>
      </Tooltip>
    </div>
  );
}

export function WorkspaceLayoutToggles() {
  const { t } = useTranslation('panels');
  const workspaceStageStyle = useWorkspaceStageStyle();
  const {
    autoArrangeLayout,
    hasRightSidebarPanels,
    isRightSidebarVisible,
    toggleRightSidebar,
  } = usePanelActions();
  const showRightSidebarToggle = hasRightSidebarPanels();
  const rightSidebarVisible = isRightSidebarVisible();
  const toggleRightSidebarLabel = t('toolbar.toggleRightSidebar', '切换侧边栏');
  const isCanvasStage = workspaceStageStyle === 'canvas';
  const stageStyleLabel = isCanvasStage
    ? t('toolbar.stageStyleCanvas', '无限画布')
    : t('toolbar.stageStyleTabs', '自由标签');
  const switchStageStyleTooltip = isCanvasStage
    ? t('toolbar.switchToTabs', '切换到自由标签')
    : t('toolbar.switchToCanvas', '切换到无限画布');
  const autoArrangeLabel = t('toolbar.autoArrangeLayout', '自动整理布局');
  const StageIcon = isCanvasStage ? InfinityIcon : PanelsTopLeft;

  const handleToggleStageStyle = () => {
    setWorkspaceStageStyle(isCanvasStage ? 'tabs' : 'canvas');
  };

  return (
    <div className="flex items-center gap-0.5">
      {showRightSidebarToggle ? (
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              variant="ghost"
              size="icon"
              data-testid="toolbar-toggle-right-sidebar"
              className="workspace-toolbar-button h-7 w-7"
              aria-pressed={rightSidebarVisible}
              onClick={toggleRightSidebar}
              aria-label={toggleRightSidebarLabel}
            >
              <PanelRight className="h-3.5 w-3.5" />
            </Button>
          </TooltipTrigger>
          <TooltipContent side="bottom">
            {toggleRightSidebarLabel}
          </TooltipContent>
        </Tooltip>
      ) : null}

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="sm"
            data-testid="toolbar-stage-style-toggle"
            className="workspace-toolbar-button h-7 gap-1.5 px-2 text-xs font-medium"
            onClick={handleToggleStageStyle}
          >
            <StageIcon className="h-3.5 w-3.5 shrink-0" />
            <span>{stageStyleLabel}</span>
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">{switchStageStyleTooltip}</TooltipContent>
      </Tooltip>

      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            data-testid="toolbar-auto-arrange-layout"
            className="workspace-toolbar-button h-7 w-7"
            onClick={autoArrangeLayout}
            aria-label={autoArrangeLabel}
          >
            <LayoutGrid className="h-3.5 w-3.5" />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="bottom">{autoArrangeLabel}</TooltipContent>
      </Tooltip>
    </div>
  );
}

function LeftSidebarToggleButton() {
  const { t } = useTranslation('panels');
  const { toggleLeftSidebar, isLeftSidebarVisible } = usePanelActions();
  const visible = isLeftSidebarVisible();
  const label = t('toolbar.toggleLeftSidebar', '切换侧边栏');

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          data-testid="toolbar-toggle-left-sidebar"
          className="workspace-toolbar-button h-7 w-7"
          aria-label={label}
          aria-pressed={visible}
          onClick={toggleLeftSidebar}
        >
          <PanelLeft className="h-3.5 w-3.5" />
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom">{label}</TooltipContent>
    </Tooltip>
  );
}

export function WorkspaceBranchControls({
  isWorkspaceTab,
  isCollaborationTab = false,
  hasProject,
}: {
  isWorkspaceTab: boolean;
  isCollaborationTab?: boolean;
  hasProject?: boolean;
  workspaceId?: string;
}) {
  const { projectId } = useProject();
  const resolvedHasProject = hasProject ?? Boolean(projectId);
  const boardStyle = useKanbanBoardStyle();
  const showCanvasListToggle =
    resolvedHasProject &&
    !isWorkspaceTab &&
    !isCollaborationTab &&
    boardStyle === 'canvas';

  return (
    <div
      data-window-drag-region
      className="flex min-w-0 shrink-0 items-center gap-1"
      role="group"
      aria-label={i18n.t('panels:shellA11y.workspaceBranches', {
        defaultValue: 'Host and workspace controls',
      })}
    >
      <HostSelector />
      <span
        data-window-drag-region
        aria-hidden="true"
        className="select-none px-0.5 text-xs text-muted-foreground/45"
      >
        /
      </span>
      <ProjectQuickSwitcher />
      {resolvedHasProject && isWorkspaceTab ? (
        <LeftSidebarToggleButton />
      ) : null}
      {showCanvasListToggle ? <CanvasSessionListToggleButton /> : null}
    </div>
  );
}

export function WorkspaceTabSwitcher() {
  const { t } = useTranslation('panels');
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const { projectId, project } = useProject();
  const { activeWorktreeId, setActiveWorktree } = useWorktree();
  const { rightSession, isLayoutHydrated = true } = useKanbanSessionContext();
  const lastRoute = useWindowProjectsStore((state) =>
    projectId ? (state.lastRouteByProject[projectId] ?? null) : null
  );
  const { workspaceId, sessionId } = useParams<{
    workspaceId?: string;
    sessionId?: string;
  }>();
  const { data: repos } = useProjectRepos(projectId);
  const {
    worktrees,
    isLoading: isLoadingWorktrees,
    isSuccess: isWorktreesSuccess,
  } = useProjectWorktrees(projectId);
  const knownWorkspaceIds = useMemo(
    () =>
      isWorktreesSuccess
        ? new Set(worktrees.map((item) => item.workspace.id))
        : null,
    [isWorktreesSuccess, worktrees]
  );
  const primaryRepo = repos?.[0];
  const { data: primaryRepoBranches = [] } = useRepoBranches(primaryRepo?.id, {
    enabled: Boolean(primaryRepo?.id),
  });
  const { activeTab, setActiveTab } = useLayoutStore(
    useShallow((state) => ({
      activeTab: state.activeTab,
      setActiveTab: state.setActiveTab,
    }))
  );
  const { setChromeOccluded, waitForOverlayReady } = useWorkspaceOverlay();
  const pluginTabs = usePluginHostContributions('app_tab');
  const sdkViews = useViews();
  const kanbanViews = useKanbanViews();
  const routeTab = workspaceId || sessionId ? 'workspace' : null;
  const tabs: {
    key: WorkspaceTab;
    label: string;
    icon: typeof LayoutDashboard;
  }[] = useMemo(() => {
    const pluginTabItems: {
      key: WorkspaceTab;
      label: string;
      icon: typeof LayoutDashboard;
    }[] = collectPluginToolbarTabs(
      BUILTIN_TOOLBAR_TAB_KEYS,
      pluginTabs.map((item) => ({
        pluginId: item.pluginId,
        id: item.id,
        label: item.label,
        icon: contributionMetadata(item).icon,
      })),
      sdkViews
    ).map((item) => ({
      key: item.key as WorkspaceTab,
      label: item.label,
      icon: contributionIconComponent(
        item.icon as Parameters<typeof contributionIconComponent>[0],
        Puzzle
      ),
    }));
    return [
      {
        key: 'workspace' as WorkspaceTab,
        label: t('toolbar.workspace'),
        icon: Monitor,
      },
      ...(kanbanViews.length > 0
        ? [
            {
              key: 'kanban' as WorkspaceTab,
              label: t('toolbar.kanban'),
              icon: LayoutDashboard,
            },
          ]
        : []),
      ...pluginTabItems,
    ];
  }, [kanbanViews.length, pluginTabs, sdkViews, t]);
  const availableTabKeys = tabs.map((tab) => tab.key);
  const resolvedActiveTab = fallbackWorkspaceTab(activeTab, availableTabKeys);
  useEffect(() => {
    if (resolvedActiveTab !== activeTab) {
      setActiveTab(resolvedActiveTab);
    }
  }, [activeTab, resolvedActiveTab, setActiveTab]);
  const effectiveActiveTab = effectiveWorkspaceTab(
    routeTab,
    availableTabKeys.includes(activeTab) ? activeTab : resolvedActiveTab,
    { collaborationEnabled: false }
  );
  const preferredWorkspaceBranch = useMemo(() => {
    const repoBranch =
      repos
        ?.map((repo) => repo.default_target_branch?.trim().toLowerCase() ?? '')
        .find((branch) => branch.length > 0) ?? null;

    if (repoBranch) {
      return repoBranch;
    }

    const projectBranch = project?.default_main_branch?.trim().toLowerCase();
    return projectBranch && projectBranch.length > 0 ? projectBranch : null;
  }, [project?.default_main_branch, repos]);

  const currentProjectBranch =
    primaryRepoBranches.find((branch) => branch.is_current)?.name ??
    preferredWorkspaceBranch;

  const resolveFallbackWorktree = useCallback(() => {
    const currentWorktree =
      worktrees.find(
        (worktree) => worktree.workspace.id === activeWorktreeId
      ) ?? null;
    if (currentWorktree) {
      return currentWorktree;
    }

    const selected = resolveDefaultProjectWorkspace({
      workspaces: worktrees.map((item) => item.workspace),
      currentBranch: currentProjectBranch,
    });
    if (!selected) {
      return null;
    }
    return worktrees.find((item) => item.workspace.id === selected.id) ?? null;
  }, [activeWorktreeId, currentProjectBranch, worktrees]);

  const bindWorkspaceLanding = useCallback(
    (href: string, workspaceIdToBind: string, taskId: string | null) => {
      setActiveWorktree(workspaceIdToBind, taskId);
      navigate(preserveCreateSessionQuery(href, searchParams));
    },
    [navigate, searchParams, setActiveWorktree]
  );

  const defaultGitWorkspaceBindRef = useRef<string | null>(null);

  const bindDefaultGitWorkspace = useCallback(async () => {
    if (!projectId) {
      return;
    }

    const restored = resolveWorkspaceTabNavigation({
      projectId,
      lastRoute,
      rightSession,
      knownWorkspaceIds,
    });
    if (restored) {
      bindWorkspaceLanding(
        restored.href,
        restored.workspaceId,
        restored.taskId
      );
      return;
    }

    const fallbackWorktree = resolveFallbackWorktree();
    let targetWorkspace = fallbackWorktree?.workspace ?? null;
    if (
      !targetWorkspace ||
      (targetWorkspace.use_worktree && !activeWorktreeId)
    ) {
      try {
        targetWorkspace = await sessionsApi.ensureProjectWorkspace({
          project_id: projectId,
          branch: currentProjectBranch ?? null,
        });
      } catch {
        // Keep any existing fallback workspace if the project root
        // cannot be created yet.
      }
    }

    if (
      defaultGitWorkspaceBindRef.current !== null &&
      defaultGitWorkspaceBindRef.current !== projectId
    ) {
      return;
    }

    const landed = resolveWorkspaceTabNavigation({
      projectId,
      lastRoute,
      rightSession,
      knownWorkspaceIds,
      fallbackWorkspaceId: targetWorkspace?.id ?? null,
      fallbackTaskId: targetWorkspace?.task_id ?? null,
    });
    if (landed) {
      bindWorkspaceLanding(landed.href, landed.workspaceId, landed.taskId);
      return;
    }

    setActiveWorktree(null, null);
    navigate(
      preserveCreateSessionQuery(paths.projectSessions(projectId), searchParams)
    );
  }, [
    activeWorktreeId,
    bindWorkspaceLanding,
    currentProjectBranch,
    knownWorkspaceIds,
    lastRoute,
    navigate,
    projectId,
    resolveFallbackWorktree,
    rightSession,
    searchParams,
    setActiveWorktree,
  ]);

  useEffect(() => {
    if (!projectId) {
      defaultGitWorkspaceBindRef.current = null;
      return;
    }
    if (
      !shouldBindDefaultGitWorkspace({
        isWorkspaceSurface: effectiveActiveTab === 'workspace',
        routeWorkspaceId: workspaceId,
        routeSessionId: sessionId,
      })
    ) {
      if (defaultGitWorkspaceBindRef.current !== projectId) {
        defaultGitWorkspaceBindRef.current = null;
      }
      return;
    }
    if (!isLayoutHydrated || isLoadingWorktrees) {
      return;
    }
    if (!useWindowProjectsStore.persist.hasHydrated()) {
      return useWindowProjectsStore.persist.onFinishHydration(() => {
        if (defaultGitWorkspaceBindRef.current === projectId) {
          return;
        }
        defaultGitWorkspaceBindRef.current = projectId ?? null;
        void bindDefaultGitWorkspace();
      });
    }
    if (defaultGitWorkspaceBindRef.current === projectId) {
      return;
    }
    defaultGitWorkspaceBindRef.current = projectId ?? null;
    void bindDefaultGitWorkspace();
  }, [
    bindDefaultGitWorkspace,
    effectiveActiveTab,
    isLayoutHydrated,
    isLoadingWorktrees,
    projectId,
    sessionId,
    workspaceId,
  ]);

  const handleTabSelect = useCallback(
    (tab: WorkspaceTab) => {
      const commit = () => {
        if (!projectId) {
          startTransition(() => {
            setActiveTab(tab);
          });
          return;
        }

        if (tab === COLLABORATION_WORKSPACE_TAB) {
          startTransition(() => {
            setActiveTab(tab);
          });
          return;
        }

        if (tab !== 'workspace') {
          startTransition(() => {
            setActiveTab(tab);
            navigate(paths.projectSessions(projectId));
          });
          return;
        }

        const fallbackWorktree = resolveFallbackWorktree();
        const immediateTarget = resolveWorkspaceTabNavigation({
          projectId,
          rightSession: effectiveActiveTab === 'kanban' ? rightSession : null,
          knownWorkspaceIds,
          fallbackWorkspaceId: fallbackWorktree?.workspace.id ?? null,
          fallbackTaskId: fallbackWorktree?.workspace.task_id ?? null,
        });
        if (immediateTarget) {
          startTransition(() => {
            setActiveTab(tab);
            setActiveWorktree(
              immediateTarget.workspaceId,
              immediateTarget.taskId
            );
            navigate(immediateTarget.href);
          });
          return;
        }

        startTransition(() => {
          setActiveTab(tab);
        });

        void bindDefaultGitWorkspace();
      };

      void parkNativeSurfaceThen({
        park: tab !== effectiveActiveTab || chromeHidesNativeSurface(tab),
        occlude: () => setChromeOccluded(true),
        waitUntilParked: waitForOverlayReady,
        commit,
      });
    },
    [
      bindDefaultGitWorkspace,
      effectiveActiveTab,
      knownWorkspaceIds,
      navigate,
      projectId,
      rightSession,
      resolveFallbackWorktree,
      setActiveTab,
      setActiveWorktree,
      setChromeOccluded,
      waitForOverlayReady,
    ]
  );

  return (
    <SegmentedControl
      className="shrink-0"
      value={effectiveActiveTab}
      onChange={(nextValue) => handleTabSelect(nextValue as WorkspaceTab)}
      label={`${t('toolbar.workspace')} / ${t('toolbar.kanban')}`}
      size="sm"
      layout="hug"
    >
      {tabs.map((tab) => (
        <SegmentedControlItem
          key={tab.key}
          value={tab.key}
          label={tab.label}
          icon={<Icon icon={tab.icon} size="sm" />}
          data-basic-guide={
            tab.key === 'kanban'
              ? 'toolbar-kanban'
              : tab.key === 'workspace'
                ? 'toolbar-workspace'
                : undefined
          }
        />
      ))}
    </SegmentedControl>
  );
}

export function Toolbar() {
  const { t } = useTranslation(['panels', 'common']);
  const { workspaceId, sessionId } = useParams<{
    workspaceId?: string;
    sessionId?: string;
  }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const { projectId, project } = useProject();
  const handleOpenInEditor = useOpenProjectInEditor(project || null);
  const { data: repos } = useProjectRepos(projectId);
  const isSingleRepoProject = repos?.length === 1;
  const localDesktopHost = useLocalDesktopHost();
  const activeTab = useLayoutStore((state) => state.activeTab);
  const { config } = useUserSystem();
  const routeTab = workspaceId || sessionId ? 'workspace' : null;
  const effectiveActiveTab = effectiveWorkspaceTab(routeTab, activeTab, {
    collaborationEnabled: Boolean(config?.multi_agent_enabled),
  });
  const isWorkspaceTab = effectiveActiveTab === 'workspace';
  const isCollaborationTab = effectiveActiveTab === COLLABORATION_WORKSPACE_TAB;
  const boardStyle = useKanbanBoardStyle();
  const hasProject = Boolean(projectId);
  const hasLeadingControls = true;
  const showLayoutToggles =
    isCollaborationTab ||
    (hasProject && (isWorkspaceTab || boardStyle !== 'canvas'));
  const logoLeads = logoLeadsWindowChrome();

  const toolbarItems = usePluginHostContributions('toolbar');
  const sdkToolbarSlots = useSlotContributions('toolbar.actions');
  const { t: tSettings } = useTranslation('settings');
  const transport = useBackendTransport();
  const pluginApi = useMemo(
    () => createPluginControlApi(transport),
    [transport]
  );
  const mergedToolbarActions = useMemo(() => {
    const seen = new Set<string>();
    const list: Array<{
      key: string;
      title: string;
      icon: ReturnType<typeof contributionIconComponent>;
      onSelect: () => void;
    }> = [];
    for (const slotItem of sdkToolbarSlots) {
      if (slotItem.component || slotItem.render) continue;
      const pluginId = slotItem.pluginId ?? 'plugin';
      const key = `${pluginId}:${slotItem.id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      list.push({
        key,
        title: officialContributionLabel(
          pluginId,
          slotItem.id,
          slotItem.tooltip ?? slotItem.label ?? slotItem.id,
          tSettings
        ),
        icon: contributionIconComponent(slotItem.icon),
        onSelect: () => {
          if (slotItem.onActivate) {
            void Promise.resolve(slotItem.onActivate()).catch(() => undefined);
          } else {
            void pluginApi.invokeContribution(pluginId, slotItem.id);
          }
        },
      });
    }
    for (const item of toolbarItems) {
      const key = `${item.pluginId}:${item.id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      const metadata = contributionMetadata(item);
      const title = officialContributionLabel(
        item.pluginId,
        item.id,
        String(metadata.title ?? item.label),
        tSettings
      );
      const handler =
        typeof metadata.handler === 'string' ? metadata.handler : item.id;
      list.push({
        key,
        title,
        icon: contributionIconComponent(metadata.icon),
        onSelect: () => {
          void pluginApi.invokeContribution(item.pluginId, handler);
        },
      });
    }
    return list;
  }, [pluginApi, sdkToolbarSlots, tSettings, toolbarItems]);
  const visibleToolbar = mergedToolbarActions.slice(0, 4);
  const overflowToolbar = mergedToolbarActions.slice(4);

  const handleCreateSession = () => {
    if (!projectId) return;

    requestCreateSessionInExecutionArea(setSearchParams, searchParams);
  };

  const handleOpenInIDE = () => {
    handleOpenInEditor();
  };

  const handleOpenSettings = useOpenSettings();

  return (
    <TooltipProvider delayDuration={300}>
      <div className="workspace-topbar window-chrome relative w-full px-1.5">
        <div data-window-drag-region className="absolute inset-0" />
        <div
          data-window-drag-region
          className="relative z-10 flex h-9 items-center gap-0.5"
        >
          {logoLeads ? <HomeLogoMenu align="start" /> : null}
          {hasLeadingControls ? <WindowChromeLeadingRule /> : null}
          <WorkspaceBranchControls
            isWorkspaceTab={isWorkspaceTab}
            isCollaborationTab={isCollaborationTab}
            hasProject={hasProject}
            workspaceId={workspaceId}
          />

          <div
            data-window-drag-region
            className="ml-auto flex items-center shrink-0 gap-0.5"
          >
            {isCollaborationTab ? (
              <CollaborationLayoutToggles />
            ) : hasProject ? (
              isWorkspaceTab ? (
                <WorkspaceLayoutToggles />
              ) : (
                <KanbanLayoutToggles />
              )
            ) : null}
            {showLayoutToggles ? <ToolbarDivider /> : null}
            <div className="contents" data-no-drag>
              <Slot name="toolbar.actions" />
            </div>
            {visibleToolbar.map((item) => {
              const Icon = item.icon;
              return (
                <Tooltip key={item.key}>
                  <TooltipTrigger asChild>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="workspace-toolbar-button h-7 w-7"
                      aria-label={item.title}
                      onClick={item.onSelect}
                    >
                      <Icon className="h-3.5 w-3.5" />
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent side="bottom">{item.title}</TooltipContent>
                </Tooltip>
              );
            })}
            {overflowToolbar.length > 0 ? (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="workspace-toolbar-button h-7 w-7"
                    aria-label={t('common:more')}
                  >
                    <MoreHorizontal className="h-3.5 w-3.5" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  {overflowToolbar.map((item) => {
                    const Icon = item.icon;
                    return (
                      <DropdownMenuItem
                        key={item.key}
                        className="gap-2"
                        onSelect={item.onSelect}
                      >
                        <Icon className="h-3.5 w-3.5" />
                        {item.title}
                      </DropdownMenuItem>
                    );
                  })}
                </DropdownMenuContent>
              </DropdownMenu>
            ) : null}

            {projectId && (
              <>
                {!isWorkspaceTab ? (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <Button
                        variant="ghost"
                        size="icon"
                        className="workspace-toolbar-button h-7 w-7"
                        onClick={handleCreateSession}
                        aria-label={t(
                          'workspaceSessionList.newSession',
                          'New session'
                        )}
                        data-basic-guide="toolbar-new-session"
                      >
                        <Plus className="h-3.5 w-3.5" />
                      </Button>
                    </TooltipTrigger>
                    <TooltipContent side="bottom">New Session</TooltipContent>
                  </Tooltip>
                ) : null}
                {isSingleRepoProject && localDesktopHost ? (
                  <OpenInIdeButton
                    onClick={handleOpenInIDE}
                    className="workspace-toolbar-button h-7 w-7"
                  />
                ) : null}
                {(!isWorkspaceTab ||
                  (isSingleRepoProject && localDesktopHost)) && (
                  <ToolbarDivider />
                )}
              </>
            )}

            <Tooltip>
              <TooltipTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  className="workspace-toolbar-button h-7 w-7"
                  onClick={handleOpenSettings}
                  aria-label={t('shellA11y.settings', 'Settings')}
                  data-basic-guide="open-settings"
                >
                  <Settings className="h-3.5 w-3.5" />
                </Button>
              </TooltipTrigger>
              <TooltipContent side="bottom">
                {t('shellA11y.settings', 'Settings')}
              </TooltipContent>
            </Tooltip>

            {logoLeads ? null : <HomeLogoMenu align="end" />}
          </div>
        </div>
        {hasProject || isCollaborationTab ? (
          <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center">
            <div className="pointer-events-auto" data-no-drag>
              <WorkspaceTabSwitcher />
            </div>
          </div>
        ) : null}
      </div>
    </TooltipProvider>
  );
}
