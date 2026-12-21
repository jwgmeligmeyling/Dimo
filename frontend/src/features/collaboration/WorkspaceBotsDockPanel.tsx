import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent,
  type MouseEvent,
} from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  Bell,
  BellOff,
  CalendarClock,
  Copy,
  Eye,
  EyeOff,
  MessageSquare,
  MessageSquarePlus,
  Pencil,
  Pin,
  PinOff,
  Star,
  Trash2,
  UserMinus,
  Zap,
} from 'lucide-react';
import type {
  BotChatSessionSummary,
  BotRecord,
  GroupSpaceV2Record,
} from 'shared/types';
import { getAgentName } from '@/components/agents/AgentIcon';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  useBotHostEvents,
  useBotsBadgeCounts,
  useBotsChatSessionsMap,
  useBotsQuery,
  useBotsWorkerConversationIdsMap,
  useBotV2Api,
  useCreateBotMutation,
  useDeleteBotChatSessionMutation,
  useDeleteBotMutation,
  useNewBotChatSessionMutation,
  useSwitchBotChatSessionMutation,
  useUpdateBotMutation,
} from '@/features/bots/api';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  getSupervisorBotId,
  getUnreadCount,
  isDefaultMasterBootstrapped,
  markDefaultMasterBootstrapped,
  markThreadRead,
  markThreadUnread,
  saveBotAvatar,
  serializeBotAvatarJson,
  setSupervisorBotId,
  useBotAvatarVersion,
  useSupervisorBotId,
} from '@/features/bots/api/botAvatarStore';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';
import { copyText } from '@/features/bots/lib/botUiUtils';
import {
  botCollaborationPanelId,
  groupCollaborationPanelId,
} from '@/features/collaboration/WorkspaceCollaborationStagePanel';
import {
  readContactChrome,
  toggleHiddenThread,
  togglePinnedThread,
  writeContactChrome,
  type ContactChromeState,
  type ContactListSort,
  type ContactTypeFilter,
} from '@/features/collaboration/contactChrome';
import { CONTACT_ROW_MENU_COPY } from '@/features/collaboration/contactRowMenu';
import { botHomeFilesKeys } from '@/features/bots/home-files/useBotHomeFiles';
import { DEFAULT_MASTER_BOT_AVATAR } from '@/features/collaboration/MemberBotAvatar';
import {
  DEFAULT_MASTER_BOT_NAME,
  getDefaultMasterBotPersonaPrompt,
} from '@/features/collaboration/spaceModel';
import '@/features/collaboration/collaboration.css';
import {
  useDeleteGlobalGroup,
  useDeleteGroupChatSession,
  useGlobalGroupDetailsMap,
  useGlobalGroups,
  useGroupsChatSessionsMap,
  useNewGroupChatSession,
  useSwitchGroupChatSession,
  useUpdateGlobalGroup,
  type GroupSpaceV2Detail,
} from '@/features/groups/useGlobalGroups';
import { dismissCreateSessionOverlays } from '@/lib/requestCreateSession';
import { canonicalSessionAgentId } from '@/lib/sessionQueryCache';
import { useBackendTransport } from '@/lib/transport';
import { ownsLocalDesktopPreferences } from '@/lib/frontendPreferences';
import { PANEL_IDS } from '@/stores/useLayoutStore';

import {
  BOT_DRAG_MIME,
  DOCK_CHROME_SCOPE,
  sortEntries,
  syncDefaultMasterBotPersona,
  type ActiveDockTarget,
  type DockListEntry,
  type InlineRenameState,
} from './workspaceBotsDockHelpers';
import { WorkspaceBotsDockView } from './WorkspaceBotsDockView';

let masterBootstrapInFlight: Promise<void> | null = null;

export default function WorkspaceBotsDockPanel() {
  const { t, i18n } = useTranslation('bots');
  const queryClient = useQueryClient();
  const transport = useBackendTransport();
  const currentLanguage = i18n.resolvedLanguage ?? i18n.language;
  const syncedMasterPersonaKeyRef = useRef<string | null>(null);
  const panelActions = useOptionalPanelActionsContext();
  const botApi = useBotV2Api();
  const storeVersion = useBotAvatarVersion();
  const storedSupervisorId = useSupervisorBotId();

  const {
    data: bots = [],
    isLoading: loadingBots,
    isSuccess: isBotsSuccess,
  } = useBotsQuery();
  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();
  const { mutateAsync: createBotAsync } = useCreateBotMutation();
  const updateBotMutation = useUpdateBotMutation();
  const { mutate: updateBotMutate } = updateBotMutation;
  const deleteBotMutation = useDeleteBotMutation();
  const { mutateAsync: startNewBotSessionAsync } =
    useNewBotChatSessionMutation();
  const { mutateAsync: switchBotSessionAsync } =
    useSwitchBotChatSessionMutation();
  const { mutateAsync: deleteBotSessionAsync } =
    useDeleteBotChatSessionMutation();
  const updateGroupMutation = useUpdateGlobalGroup();
  const deleteGroupMutation = useDeleteGlobalGroup();
  const { mutateAsync: startNewGroupSessionAsync } = useNewGroupChatSession();
  const { mutateAsync: switchGroupSessionAsync } = useSwitchGroupChatSession();
  const { mutateAsync: deleteGroupSessionAsync } = useDeleteGroupChatSession();
  const userSystem = useOptionalUserSystem();

  const botIds = useMemo(() => bots.map((bot) => bot.id), [bots]);
  const groupIds = useMemo(() => groups.map((group) => group.id), [groups]);
  const botById = useMemo(
    () => new Map(bots.map((bot) => [bot.id, bot])),
    [bots]
  );
  const groupDetailsById = useGlobalGroupDetailsMap(groupIds);
  const countsByBotId = useBotsBadgeCounts(botIds);
  const workerConvIdsByBotId = useBotsWorkerConversationIdsMap(botIds);
  const botSessionsById = useBotsChatSessionsMap(botIds);
  const groupSessionsById = useGroupsChatSessionsMap(groupIds);
  useBotHostEvents();

  const [activeTarget, setActiveTarget] = useState<ActiveDockTarget>(null);
  // Empty set = all nested session lists are expanded by default.
  const [collapsedSessionLists, setCollapsedSessionLists] = useState<
    Set<string>
  >(() => new Set());
  const [createBotOpen, setCreateBotOpen] = useState(false);
  const [createGroupOpen, setCreateGroupOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [listSort, setListSort] = useState<ContactListSort>('activity');
  const [typeFilter, setTypeFilter] = useState<ContactTypeFilter>('group');
  const [chrome, setChrome] = useState<ContactChromeState>(() =>
    readContactChrome(DOCK_CHROME_SCOPE)
  );
  const [isDeleteMode, setIsDeleteMode] = useState(false);
  const [selectedDeleteBotIds, setSelectedDeleteBotIds] = useState<Set<string>>(
    () => new Set()
  );
  const [selectedDeleteGroupIds, setSelectedDeleteGroupIds] = useState<
    Set<string>
  >(() => new Set());
  const [isDeletingBatch, setIsDeletingBatch] = useState(false);
  const [batchDeleteConfirmGroups, setBatchDeleteConfirmGroups] = useState<
    GroupSpaceV2Record[] | null
  >(null);
  const [isSupervisorDropTarget, setIsSupervisorDropTarget] = useState(false);
  const [groupDropTargetId, setGroupDropTargetId] = useState<string | null>(
    null
  );
  const [inlineRename, setInlineRename] = useState<InlineRenameState | null>(
    null
  );
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    items: ProductContextMenuItem[];
  } | null>(null);
  const [deleteBotTarget, setDeleteBotTarget] = useState<BotRecord | null>(
    null
  );
  const [deleteGroupTarget, setDeleteGroupTarget] =
    useState<GroupSpaceV2Record | null>(null);

  const supervisorBot = useMemo(
    () =>
      (storedSupervisorId
        ? (bots.find((bot) => bot.id === storedSupervisorId) ?? null)
        : null) ??
      bots.find((bot) => bot.isSupervisor === true) ??
      null,
    [bots, storedSupervisorId]
  );

  // Clear stale supervisor ID if the bot was removed externally
  useEffect(() => {
    if (
      !loadingBots &&
      storedSupervisorId &&
      !supervisorBot &&
      bots.length > 0
    ) {
      setSupervisorBotId(null);
    }
  }, [bots.length, loadingBots, storedSupervisorId, supervisorBot]);

  // Auto-seed V1's default Master Supervisor Bot once per installation
  useEffect(() => {
    if (
      loadingBots ||
      !isBotsSuccess ||
      isDefaultMasterBootstrapped() ||
      masterBootstrapInFlight
    ) {
      return;
    }

    const existingMaster = bots.find(
      (bot) =>
        bot.slug.toLowerCase() === 'master' ||
        bot.name.trim().toLowerCase() === DEFAULT_MASTER_BOT_NAME.toLowerCase()
    );
    if (existingMaster) {
      markDefaultMasterBootstrapped();
      saveBotAvatar(existingMaster.id, DEFAULT_MASTER_BOT_AVATAR);
      if (!getSupervisorBotId()) {
        setSupervisorBotId(existingMaster.id);
        if (!existingMaster.isSupervisor) {
          updateBotMutate({
            botId: existingMaster.id,
            request: {
              name: null,
              isSupervisor: true,
              status: null,
            },
          });
        }
      }
      return;
    }

    const rawExecutor = userSystem?.config?.executor_profile?.executor ?? '';
    const defaultAgentId =
      (rawExecutor ? canonicalSessionAgentId(rawExecutor) : '') || null;

    masterBootstrapInFlight = (async () => {
      try {
        const created = await createBotAsync({
          name: DEFAULT_MASTER_BOT_NAME,
          slug: 'master',
          defaultAgentId,
          defaultModel: null,
          avatarJson: serializeBotAvatarJson(DEFAULT_MASTER_BOT_AVATAR),
          isSupervisor: true,
          soulMarkdown: getDefaultMasterBotPersonaPrompt(currentLanguage),
          memoryMarkdown: null,
        });
        if (created?.id) {
          markDefaultMasterBootstrapped();
          saveBotAvatar(created.id, DEFAULT_MASTER_BOT_AVATAR);
          if (!getSupervisorBotId()) {
            setSupervisorBotId(created.id);
          }
        }
      } catch {
        // Leave unbootstrapped so the next mount can retry once backend is ready
      } finally {
        masterBootstrapInFlight = null;
      }
    })();
  }, [
    bots,
    createBotAsync,
    currentLanguage,
    isBotsSuccess,
    loadingBots,
    updateBotMutate,
    userSystem?.config?.executor_profile?.executor,
  ]);

  // Keep an unedited default Master bot persona aligned with the host's UI language.
  // Remote viewers may use another language and must not rewrite the host's files.
  useEffect(() => {
    if (
      loadingBots ||
      !isBotsSuccess ||
      !ownsLocalDesktopPreferences(transport.environment)
    ) {
      return;
    }
    const existingMaster = bots.find(
      (bot) =>
        bot.slug.toLowerCase() === 'master' ||
        bot.name.trim().toLowerCase() === DEFAULT_MASTER_BOT_NAME.toLowerCase()
    );
    if (!existingMaster) {
      return;
    }
    const syncKey = `${existingMaster.id}:${currentLanguage}`;
    if (syncedMasterPersonaKeyRef.current === syncKey) {
      return;
    }
    syncedMasterPersonaKeyRef.current = syncKey;

    let cancelled = false;
    void syncDefaultMasterBotPersona(
      transport,
      existingMaster.id,
      currentLanguage
    )
      .then((migrated) => {
        if (cancelled || !migrated) return;
        void queryClient.invalidateQueries({
          queryKey: botHomeFilesKeys.file(existingMaster.id, 'SOUL.md'),
        });
        void queryClient.invalidateQueries({
          queryKey: ['bot_v2', 'memory', existingMaster.id],
        });
      })
      .catch(() => {
        if (syncedMasterPersonaKeyRef.current === syncKey) {
          syncedMasterPersonaKeyRef.current = null;
        }
      });
    return () => {
      cancelled = true;
    };
  }, [
    bots,
    currentLanguage,
    isBotsSuccess,
    loadingBots,
    queryClient,
    transport,
  ]);

  const updateChrome = useCallback(
    (updater: (prev: ContactChromeState) => ContactChromeState) => {
      setChrome((prev) => {
        const next = updater(prev);
        writeContactChrome(DOCK_CHROME_SCOPE, next);
        return next;
      });
    },
    []
  );

  const toggleSessionList = useCallback((key: string) => {
    setCollapsedSessionLists((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, []);

  const expandSessionList = useCallback((key: string) => {
    setCollapsedSessionLists((prev) => {
      if (!prev.has(key)) return prev;
      const next = new Set(prev);
      next.delete(key);
      return next;
    });
  }, []);

  const openCreateBot = useCallback(() => {
    dismissCreateSessionOverlays();
    setCreateGroupOpen(false);
    setCreateBotOpen(true);
  }, []);

  const openCreateGroup = useCallback(() => {
    dismissCreateSessionOverlays();
    setCreateBotOpen(false);
    setCreateGroupOpen(true);
  }, []);

  const openBot = useCallback(
    (
      bot: BotRecord,
      options?: {
        initialSection?: 'tasks' | 'files' | 'details' | 'customize' | null;
        initialTaskCreateKind?: 'event' | 'schedule' | null;
        forceSection?: boolean;
        conversationId?: string | null;
      }
    ) => {
      setCreateBotOpen(false);
      setCreateGroupOpen(false);
      markThreadRead(`bot:${bot.id}`);
      setActiveTarget({
        type: 'bot',
        id: bot.id,
        conversationId: options?.conversationId ?? null,
      });
      const params: Record<string, unknown> = {
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: bot.id,
        spaceId: null,
        initialSection: options?.initialSection ?? null,
        initialTaskCreateKind: options?.initialTaskCreateKind ?? null,
      };
      if (options?.initialTaskCreateKind) {
        params.createTaskNonce = Date.now();
      }
      if (options?.forceSection || options?.initialSection !== undefined) {
        params.sectionNonce = Date.now();
      }
      panelActions?.openOrFocusPanel(
        botCollaborationPanelId(bot.id),
        bot.name,
        params
      );
    },
    [panelActions]
  );

  const openGroup = useCallback(
    (
      group: GroupSpaceV2Record,
      options?: {
        sessionId?: string | null;
        initialSection?: 'tasks' | 'files' | 'details' | 'customize' | null;
        forceSection?: boolean;
      }
    ) => {
      setCreateBotOpen(false);
      setCreateGroupOpen(false);
      markThreadRead(`group:${group.id}`);
      setActiveTarget({
        type: 'group',
        id: group.id,
        sessionId: options?.sessionId ?? null,
      });
      const params: Record<string, unknown> = {
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'group',
        spaceId: group.id,
        botId: null,
        initialSection: options?.initialSection ?? null,
      };
      if (options?.forceSection || options?.initialSection !== undefined) {
        params.sectionNonce = Date.now();
      }
      panelActions?.openOrFocusPanel(
        groupCollaborationPanelId(group.id),
        group.name,
        params
      );
    },
    [panelActions]
  );

  const handleSelectBotPrimary = useCallback(
    (bot: BotRecord, primarySession: BotChatSessionSummary | null) => {
      if (primarySession && !primarySession.isActive) {
        void switchBotSessionAsync({
          botId: bot.id,
          conversationId: primarySession.conversationId,
        }).catch((error) => {
          console.error(
            `[WorkspaceBotsDockPanel] failed to switch bot ${bot.id} to primary session:`,
            error
          );
        });
      }
      openBot(bot, {
        initialSection: null,
        forceSection: true,
        conversationId: null,
      });
    },
    [openBot, switchBotSessionAsync]
  );

  const handleSelectBotChildSession = useCallback(
    (bot: BotRecord, conversationId: string) => {
      void switchBotSessionAsync({
        botId: bot.id,
        conversationId,
      }).catch((error) => {
        console.error(
          `[WorkspaceBotsDockPanel] failed to switch bot ${bot.id} to session ${conversationId}:`,
          error
        );
      });
      openBot(bot, {
        initialSection: null,
        forceSection: true,
        conversationId,
      });
    },
    [openBot, switchBotSessionAsync]
  );

  const handleSelectGroupPrimary = useCallback(
    (
      group: GroupSpaceV2Record,
      primarySession: BotChatSessionSummary | null
    ) => {
      if (primarySession && !primarySession.isActive) {
        void switchGroupSessionAsync({
          groupId: group.id,
          sessionId: primarySession.conversationId,
        }).catch((error) => {
          console.error(
            `[WorkspaceBotsDockPanel] failed to switch group ${group.id} to primary session:`,
            error
          );
        });
      }
      openGroup(group, {
        initialSection: null,
        forceSection: true,
        sessionId: null,
      });
    },
    [openGroup, switchGroupSessionAsync]
  );

  const handleSelectGroupChildSession = useCallback(
    (group: GroupSpaceV2Record, sessionId: string) => {
      void switchGroupSessionAsync({
        groupId: group.id,
        sessionId,
      }).catch((error) => {
        console.error(
          `[WorkspaceBotsDockPanel] failed to switch group ${group.id} to session ${sessionId}:`,
          error
        );
      });
      openGroup(group, {
        initialSection: null,
        forceSection: true,
        sessionId,
      });
    },
    [openGroup, switchGroupSessionAsync]
  );

  const handleDeleteChildSession = useCallback(
    async (
      entityKind: 'bot' | 'group',
      entityId: string,
      sessionId: string
    ) => {
      try {
        if (entityKind === 'bot') {
          await deleteBotSessionAsync({
            botId: entityId,
            conversationId: sessionId,
          });
          setActiveTarget((prev) =>
            prev?.type === 'bot' &&
            prev.id === entityId &&
            prev.conversationId === sessionId
              ? { ...prev, conversationId: null }
              : prev
          );
        } else {
          await deleteGroupSessionAsync({
            groupId: entityId,
            sessionId,
          });
          setActiveTarget((prev) =>
            prev?.type === 'group' &&
            prev.id === entityId &&
            prev.sessionId === sessionId
              ? { ...prev, sessionId: null }
              : prev
          );
        }
      } catch (error) {
        console.error(
          `[WorkspaceBotsDockPanel] failed to delete ${entityKind} child session ${sessionId}:`,
          error
        );
      }
    },
    [deleteBotSessionAsync, deleteGroupSessionAsync]
  );

  const handleCopyBotThreadId = useCallback(
    async (bot: BotRecord) => {
      try {
        const ensured = await botApi.ensureBotChat(bot.id);
        await copyText(ensured.conversationId || bot.id);
      } catch {
        await copyText(bot.id);
      }
    },
    [botApi]
  );

  const handleCopyGroupThreadId = useCallback(
    async (group: GroupSpaceV2Record) => {
      await copyText(group.id);
    },
    []
  );

  const beginRenameBot = useCallback(
    (bot: BotRecord) => {
      setInlineRename({
        kind: 'bot',
        id: bot.id,
        name: bot.name,
        avatar: getBotAvatar(bot.id, bot.name, storeVersion),
      });
    },
    [storeVersion]
  );

  const beginRenameGroup = useCallback((group: GroupSpaceV2Record) => {
    setInlineRename({
      kind: 'group',
      id: group.id,
      name: group.name,
    });
  }, []);

  const commitInlineRename = useCallback(async () => {
    if (!inlineRename) return;
    const trimmed = inlineRename.name.trim();
    if (!trimmed) {
      setInlineRename(null);
      return;
    }
    if (inlineRename.kind === 'bot') {
      const serializedAvatar = serializeBotAvatarJson(inlineRename.avatar);
      saveBotAvatar(inlineRename.id, inlineRename.avatar);
      const existing = botById.get(inlineRename.id);
      if (
        existing &&
        (trimmed !== existing.name ||
          serializedAvatar !== (existing.avatarJson ?? ''))
      ) {
        try {
          await updateBotMutation.mutateAsync({
            botId: inlineRename.id,
            request: {
              name: trimmed !== existing.name ? trimmed : null,
              avatarJson: serializedAvatar,
              status: null,
            },
          });
        } catch {
          // Keep current state on error
        }
      }
    } else {
      const existing = groups.find((g) => g.id === inlineRename.id);
      if (existing && trimmed !== existing.name) {
        try {
          await updateGroupMutation.mutateAsync({
            groupId: inlineRename.id,
            name: trimmed,
          });
        } catch {
          // Keep current state on error
        }
      }
    }
    setInlineRename(null);
  }, [botById, groups, inlineRename, updateBotMutation, updateGroupMutation]);

  const handleInlineRenameKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.nativeEvent.isComposing) return;
      if (event.key === 'Enter') {
        event.preventDefault();
        void commitInlineRename();
      } else if (event.key === 'Escape') {
        event.preventDefault();
        setInlineRename(null);
      }
    },
    [commitInlineRename]
  );

  const resolveGroupMemberAvatars = useCallback(
    (group: GroupSpaceV2Record) => {
      const detail = groupDetailsById[group.id];
      if (detail && detail.memberships.length > 0) {
        return detail.memberships.slice(0, 4).map((membership) => {
          const memberBot = botById.get(membership.botId);
          return getBotAvatar(
            membership.botId,
            memberBot?.name ?? membership.botId,
            storeVersion
          );
        });
      }
      return deriveFallbackGroupAvatars(group.id, group.name);
    },
    [botById, groupDetailsById, storeVersion]
  );

  const { visibleEntries, hiddenEntries } = useMemo(() => {
    const all: DockListEntry[] = [
      ...groups.map((group) => ({
        kind: 'group' as const,
        key: `group:${group.id}`,
        id: group.id,
        name: group.name,
        slug: group.slug,
        updatedAt: group.lastMessageAt ?? group.updatedAt,
        group,
      })),
      ...bots
        .filter((bot) => bot.id !== supervisorBot?.id)
        .map((bot) => ({
          kind: 'bot' as const,
          key: `bot:${bot.id}`,
          id: bot.id,
          name: bot.name,
          slug: bot.slug,
          updatedAt: bot.lastMessageAt ?? bot.updatedAt,
          bot,
        })),
    ];

    const matched = all.filter((entry) => {
      if (listSort === 'type') {
        const expectedKind = typeFilter === 'group' ? 'group' : 'bot';
        if (entry.kind !== expectedKind) return false;
      }
      return true;
    });

    const hiddenSet = new Set(chrome.hidden);
    const byKey = new Map(matched.map((entry) => [entry.key, entry]));
    const pinned: DockListEntry[] = [];
    const pinnedSet = new Set<string>();
    for (const key of chrome.pinned) {
      if (hiddenSet.has(key)) continue;
      const entry = byKey.get(key);
      if (entry) {
        pinned.push(entry);
        pinnedSet.add(key);
      }
    }

    const hidden: DockListEntry[] = [];
    const unpinned: DockListEntry[] = [];
    for (const entry of matched) {
      if (hiddenSet.has(entry.key)) {
        hidden.push(entry);
      } else if (!pinnedSet.has(entry.key)) {
        unpinned.push(entry);
      }
    }

    return {
      visibleEntries: [...pinned, ...sortEntries(unpinned, listSort)],
      hiddenEntries: sortEntries(hidden, 'name'),
    };
  }, [
    bots,
    chrome.hidden,
    chrome.pinned,
    groups,
    listSort,
    supervisorBot?.id,
    typeFilter,
  ]);

  const globalSearchResults = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const results: Array<
      | { kind: 'bot'; bot: BotRecord; isSupervisor: boolean; subtitle: string }
      | { kind: 'group'; group: GroupSpaceV2Record; subtitle: string }
    > = [];

    const orderedBots = supervisorBot
      ? [supervisorBot, ...bots.filter((b) => b.id !== supervisorBot.id)]
      : bots;

    for (const bot of orderedBots) {
      const agentLabel = bot.defaultAgentId
        ? getAgentName(bot.defaultAgentId)
        : '';
      const haystack = [
        bot.name,
        bot.slug,
        bot.lastMessagePreview ?? '',
        bot.defaultModel ?? '',
        agentLabel,
      ]
        .join(' ')
        .toLowerCase();
      if (!q || haystack.includes(q)) {
        results.push({
          kind: 'bot',
          bot,
          isSupervisor: bot.id === supervisorBot?.id,
          subtitle:
            bot.lastMessagePreview?.trim() || agentLabel || `@${bot.slug}`,
        });
      }
    }

    for (const group of groups) {
      const detail = groupDetailsById[group.id];
      const memberNames = (detail?.memberships ?? [])
        .map((m) => botById.get(m.botId)?.name ?? m.botId)
        .filter(Boolean);
      const haystack = [
        group.name,
        group.slug,
        group.lastMessagePreview ?? '',
        ...memberNames,
      ]
        .join(' ')
        .toLowerCase();
      if (!q || haystack.includes(q)) {
        results.push({
          kind: 'group',
          group,
          subtitle:
            group.lastMessagePreview?.trim() ||
            (memberNames.length > 0
              ? memberNames.join(' · ')
              : translateGroupGovernanceShort(t, group.governanceMode)),
        });
      }
    }

    return results;
  }, [botById, bots, groupDetailsById, groups, searchQuery, supervisorBot, t]);

  const hasActiveFilter = listSort !== 'activity';
  const selectedDeleteCount =
    selectedDeleteBotIds.size + selectedDeleteGroupIds.size;

  const handleToggleDeleteMode = () => {
    setIsDeleteMode((prev) => {
      if (prev) {
        setSelectedDeleteBotIds(new Set());
        setSelectedDeleteGroupIds(new Set());
        setBatchDeleteConfirmGroups(null);
      } else {
        setSearchOpen(false);
        setSearchQuery('');
        setInlineRename(null);
      }
      return !prev;
    });
  };

  const toggleSelectBotForDelete = (botId: string) => {
    if (botId === supervisorBot?.id) return;
    setSelectedDeleteBotIds((prev) => {
      const next = new Set(prev);
      if (next.has(botId)) next.delete(botId);
      else next.add(botId);
      return next;
    });
  };

  const toggleSelectGroupForDelete = (groupId: string) => {
    setSelectedDeleteGroupIds((prev) => {
      const next = new Set(prev);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  };

  const executeBatchDelete = async () => {
    if (selectedDeleteCount === 0 || isDeletingBatch) return;
    setIsDeletingBatch(true);
    try {
      const botIdsToDelete = [...selectedDeleteBotIds];
      const groupIdsToDelete = [...selectedDeleteGroupIds];
      const botDeletes = botIdsToDelete.map(async (botId) => {
        await deleteBotMutation.mutateAsync({ botId, deleteHomeDir: false });
        if (storedSupervisorId === botId) {
          setSupervisorBotId(null);
        }
      });
      const groupDeletes = groupIdsToDelete.map((groupId) =>
        deleteGroupMutation.mutateAsync({ groupId, deleteHomeDir: false })
      );
      await Promise.allSettled([...botDeletes, ...groupDeletes]);
      if (
        activeTarget &&
        ((activeTarget.type === 'bot' &&
          selectedDeleteBotIds.has(activeTarget.id)) ||
          (activeTarget.type === 'group' &&
            selectedDeleteGroupIds.has(activeTarget.id)))
      ) {
        setActiveTarget(null);
      }
      setBatchDeleteConfirmGroups(null);
      setSelectedDeleteBotIds(new Set());
      setSelectedDeleteGroupIds(new Set());
      setIsDeleteMode(false);
    } finally {
      setIsDeletingBatch(false);
    }
  };

  const handleConfirmBatchDelete = async () => {
    if (selectedDeleteCount === 0 || isDeletingBatch) return;
    if (selectedDeleteBotIds.size > 0) {
      const survivingGroups = groups.filter(
        (group) => !selectedDeleteGroupIds.has(group.id)
      );
      const affectedGroups: GroupSpaceV2Record[] = [];
      for (const group of survivingGroups) {
        let detail: GroupSpaceV2Detail | undefined = groupDetailsById[group.id];
        if (!detail) {
          try {
            const raw = await transport.call('group_v2.get', {
              groupId: group.id,
            });
            if (
              raw &&
              typeof raw === 'object' &&
              'memberships' in raw &&
              Array.isArray((raw as GroupSpaceV2Detail).memberships)
            ) {
              detail = raw as GroupSpaceV2Detail;
            }
          } catch {
            // Fall through if detail lookup fails; backend still cleans up memberships.
          }
        }
        if (
          detail?.memberships.some((member) =>
            selectedDeleteBotIds.has(member.botId)
          )
        ) {
          affectedGroups.push(group);
        }
      }
      if (affectedGroups.length > 0) {
        setBatchDeleteConfirmGroups(affectedGroups);
        return;
      }
    }
    await executeBatchDelete();
  };

  const handleSupervisorDragOver = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = 'move';
    }
    if (!isSupervisorDropTarget) {
      setIsSupervisorDropTarget(true);
    }
  };

  const handleSupervisorDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      setIsSupervisorDropTarget(false);
    }
  };

  const assignSupervisorBot = useCallback(
    (nextBotId: string | null) => {
      const previousSupervisorId = supervisorBot?.id ?? storedSupervisorId;
      setSupervisorBotId(nextBotId);
      if (nextBotId) {
        updateBotMutate({
          botId: nextBotId,
          request: {
            name: null,
            isSupervisor: true,
            status: null,
          },
        });
      } else if (previousSupervisorId) {
        updateBotMutate({
          botId: previousSupervisorId,
          request: {
            name: null,
            isSupervisor: false,
            status: null,
          },
        });
      }
    },
    [storedSupervisorId, supervisorBot?.id, updateBotMutate]
  );

  const handleStartNewBotConversation = useCallback(
    async (bot: BotRecord) => {
      let createdConversationId: string | null = null;
      try {
        const created = await startNewBotSessionAsync(bot.id);
        createdConversationId = created?.conversationId ?? null;
      } catch (error) {
        console.error(
          `[WorkspaceBotsDockPanel] failed to start new session for bot ${bot.id}:`,
          error
        );
      }
      expandSessionList(`bot:${bot.id}`);
      openBot(bot, {
        initialSection: null,
        forceSection: true,
        conversationId: createdConversationId,
      });
    },
    [expandSessionList, openBot, startNewBotSessionAsync]
  );

  const handleStartNewGroupConversation = useCallback(
    async (group: GroupSpaceV2Record) => {
      let createdSessionId: string | null = null;
      try {
        const created = await startNewGroupSessionAsync(group.id);
        createdSessionId = created?.sessionId ?? null;
      } catch (error) {
        console.error(
          `[WorkspaceBotsDockPanel] failed to start new session for group ${group.id}:`,
          error
        );
      }
      expandSessionList(`group:${group.id}`);
      openGroup(group, {
        initialSection: null,
        forceSection: true,
        sessionId: createdSessionId,
      });
    },
    [expandSessionList, openGroup, startNewGroupSessionAsync]
  );

  const handleSupervisorDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    setIsSupervisorDropTarget(false);
    const droppedBotId =
      event.dataTransfer?.getData(BOT_DRAG_MIME) ||
      event.dataTransfer?.getData('text/plain');
    if (droppedBotId && bots.some((bot) => bot.id === droppedBotId)) {
      assignSupervisorBot(droppedBotId);
    }
  };

  const handleGroupDropBot = async (
    event: DragEvent<HTMLDivElement>,
    group: GroupSpaceV2Record
  ) => {
    event.preventDefault();
    event.stopPropagation();
    setGroupDropTargetId(null);
    const droppedBotId =
      event.dataTransfer?.getData(BOT_DRAG_MIME) ||
      event.dataTransfer?.getData('text/plain');
    if (!droppedBotId || !botById.has(droppedBotId)) return;
    try {
      let detail: GroupSpaceV2Detail | undefined = groupDetailsById[group.id];
      if (!detail) {
        detail = (await transport.call('group_v2.get', {
          groupId: group.id,
        })) as GroupSpaceV2Detail | undefined;
      }
      if (!detail) return;
      const currentMembers = detail.memberships.map((m) => ({
        botId: m.botId,
        role: m.role,
      }));
      if (currentMembers.some((m) => m.botId === droppedBotId)) {
        return;
      }
      await updateGroupMutation.mutateAsync({
        groupId: group.id,
        members: [...currentMembers, { botId: droppedBotId, role: 'member' }],
      });
    } catch (error) {
      console.error(
        `[WorkspaceBotsDockPanel] failed to add bot ${droppedBotId} to group ${group.id}:`,
        error
      );
    }
  };

  const openEntryContextMenu = (event: MouseEvent, entry: DockListEntry) => {
    event.preventDefault();
    event.stopPropagation();
    const isPinned = chrome.pinned.includes(entry.key);
    const isHidden = chrome.hidden.includes(entry.key);
    const isUnread = getUnreadCount(entry.key, storeVersion) > 0;

    const items: ProductContextMenuItem[] = [
      {
        id: 'pin',
        label: isPinned
          ? CONTACT_ROW_MENU_COPY.unpin
          : CONTACT_ROW_MENU_COPY.pin,
        icon: isPinned ? PinOff : Pin,
        onSelect: () =>
          updateChrome((prev) => togglePinnedThread(prev, entry.key)),
      },
      {
        id: 'unread',
        label: isUnread
          ? CONTACT_ROW_MENU_COPY.markRead
          : CONTACT_ROW_MENU_COPY.markUnread,
        icon: isUnread ? BellOff : Bell,
        onSelect: () => {
          if (isUnread) {
            markThreadRead(entry.key);
          } else {
            markThreadUnread(entry.key);
          }
        },
      },
      { type: 'separator', id: 'sep-rename' },
      {
        id: 'rename',
        label:
          entry.kind === 'bot'
            ? CONTACT_ROW_MENU_COPY.renameAssistant
            : CONTACT_ROW_MENU_COPY.renameGroup,
        icon: Pencil,
        onSelect: () => {
          if (entry.kind === 'bot') {
            beginRenameBot(entry.bot);
          } else {
            beginRenameGroup(entry.group);
          }
        },
      },
      { type: 'separator', id: 'sep-copy' },
      {
        id: 'copy-id',
        label: CONTACT_ROW_MENU_COPY.copyThreadId,
        icon: Copy,
        onSelect: () => {
          if (entry.kind === 'bot') {
            void handleCopyBotThreadId(entry.bot);
          } else {
            void handleCopyGroupThreadId(entry.group);
          }
        },
      },
    ];

    if (entry.kind === 'bot') {
      items.push(
        { type: 'separator', id: 'sep-conversation' },
        {
          id: 'new-conversation',
          label: t('sidebar.newConversation'),
          icon: MessageSquarePlus,
          onSelect: () => void handleStartNewBotConversation(entry.bot),
        },
        { type: 'separator', id: 'sep-pulse' },
        {
          id: 'create-pulse-trigger',
          label:
            CONTACT_ROW_MENU_COPY.createPulseTrigger ??
            t('sidebar.createEventTask'),
          icon: Zap,
          onSelect: () =>
            openBot(entry.bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'event',
            }),
        },
        {
          id: 'schedule-pulse',
          label:
            CONTACT_ROW_MENU_COPY.schedulePulse ??
            t('sidebar.createScheduleTask'),
          icon: CalendarClock,
          onSelect: () =>
            openBot(entry.bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'schedule',
            }),
        },
        { type: 'separator', id: 'sep-supervisor' },
        {
          id: 'set-supervisor',
          label: t('sidebar.setAsSupervisor'),
          icon: Star,
          onSelect: () => assignSupervisorBot(entry.id),
        }
      );
    } else {
      items.push(
        { type: 'separator', id: 'sep-conversation' },
        {
          id: 'new-conversation',
          label: t('sidebar.newConversation'),
          icon: MessageSquarePlus,
          onSelect: () => void handleStartNewGroupConversation(entry.group),
        }
      );
    }

    items.push(
      { type: 'separator', id: 'sep-hide' },
      {
        id: 'hide',
        label: isHidden
          ? CONTACT_ROW_MENU_COPY.showInSidebar
          : CONTACT_ROW_MENU_COPY.hideFromSidebar,
        icon: isHidden ? Eye : EyeOff,
        onSelect: () =>
          updateChrome((prev) => toggleHiddenThread(prev, entry.key)),
      },
      {
        id: 'delete',
        label: CONTACT_ROW_MENU_COPY.delete,
        icon: Trash2,
        danger: true,
        onSelect: () => {
          if (entry.kind === 'bot') {
            setDeleteBotTarget(entry.bot);
          } else {
            setDeleteGroupTarget(entry.group);
          }
        },
      }
    );

    setContextMenu({ x: event.clientX, y: event.clientY, items });
  };

  const openSupervisorContextMenu = (event: MouseEvent, bot: BotRecord) => {
    event.preventDefault();
    event.stopPropagation();
    const threadKey = `bot:${bot.id}`;
    const isUnread = getUnreadCount(threadKey, storeVersion) > 0;

    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        {
          id: 'unread',
          label: isUnread
            ? CONTACT_ROW_MENU_COPY.markRead
            : CONTACT_ROW_MENU_COPY.markUnread,
          icon: isUnread ? BellOff : Bell,
          onSelect: () => {
            if (isUnread) {
              markThreadRead(threadKey);
            } else {
              markThreadUnread(threadKey);
            }
          },
        },
        { type: 'separator', id: 'sep-rename' },
        {
          id: 'rename',
          label: CONTACT_ROW_MENU_COPY.renameAssistant,
          icon: Pencil,
          onSelect: () => beginRenameBot(bot),
        },
        { type: 'separator', id: 'sep-copy' },
        {
          id: 'copy-id',
          label: CONTACT_ROW_MENU_COPY.copyThreadId,
          icon: Copy,
          onSelect: () => void handleCopyBotThreadId(bot),
        },
        { type: 'separator', id: 'sep-conversation' },
        {
          id: 'new-conversation',
          label: t('sidebar.newConversation'),
          icon: MessageSquarePlus,
          onSelect: () => void handleStartNewBotConversation(bot),
        },
        { type: 'separator', id: 'sep-pulse' },
        {
          id: 'create-pulse-trigger',
          label:
            CONTACT_ROW_MENU_COPY.createPulseTrigger ??
            t('sidebar.createEventTask'),
          icon: Zap,
          onSelect: () =>
            openBot(bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'event',
            }),
        },
        {
          id: 'schedule-pulse',
          label:
            CONTACT_ROW_MENU_COPY.schedulePulse ??
            t('sidebar.createScheduleTask'),
          icon: CalendarClock,
          onSelect: () =>
            openBot(bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'schedule',
            }),
        },
        { type: 'separator', id: 'sep-step-down' },
        {
          id: 'step-down-supervisor',
          label:
            CONTACT_ROW_MENU_COPY.stepDownSupervisor ??
            t('sidebar.stepDownSupervisor'),
          icon: UserMinus,
          onSelect: () => assignSupervisorBot(null),
        },
      ],
    });
  };

  const openChildSessionContextMenu = (
    event: MouseEvent,
    params: {
      entityKind: 'bot' | 'group';
      entityId: string;
      onSelect: (sessionId: string) => void;
    },
    session: BotChatSessionSummary
  ) => {
    event.preventDefault();
    event.stopPropagation();
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        {
          id: 'open-session',
          label: t('sidebar.openSession'),
          icon: MessageSquare,
          onSelect: () => params.onSelect(session.conversationId),
        },
        {
          id: 'copy-session-id',
          label: t('sidebar.copySessionId'),
          icon: Copy,
          onSelect: () => void copyText(session.conversationId),
        },
        { type: 'separator', id: 'sep-delete-session' },
        {
          id: 'delete-session',
          label: t('sidebar.deleteSession'),
          icon: Trash2,
          danger: true,
          onSelect: () =>
            void handleDeleteChildSession(
              params.entityKind,
              params.entityId,
              session.conversationId
            ),
        },
      ],
    });
  };

  return (
    <WorkspaceBotsDockView
      activeTarget={activeTarget}
      batchDeleteConfirmGroups={batchDeleteConfirmGroups}
      beginRenameGroup={beginRenameGroup}
      botSessionsById={botSessionsById}
      bots={bots}
      chrome={chrome}
      collapsedSessionLists={collapsedSessionLists}
      commitInlineRename={commitInlineRename}
      contextMenu={contextMenu}
      countsByBotId={countsByBotId}
      createBotOpen={createBotOpen}
      createGroupOpen={createGroupOpen}
      deleteBotTarget={deleteBotTarget}
      deleteGroupMutation={deleteGroupMutation}
      deleteGroupTarget={deleteGroupTarget}
      executeBatchDelete={executeBatchDelete}
      globalSearchResults={globalSearchResults}
      groupDetailsById={groupDetailsById}
      groupDropTargetId={groupDropTargetId}
      groupSessionsById={groupSessionsById}
      groups={groups}
      handleConfirmBatchDelete={handleConfirmBatchDelete}
      handleDeleteChildSession={handleDeleteChildSession}
      handleGroupDropBot={handleGroupDropBot}
      handleInlineRenameKeyDown={handleInlineRenameKeyDown}
      handleSelectBotChildSession={handleSelectBotChildSession}
      handleSelectBotPrimary={handleSelectBotPrimary}
      handleSelectGroupChildSession={handleSelectGroupChildSession}
      handleSelectGroupPrimary={handleSelectGroupPrimary}
      handleSupervisorDragLeave={handleSupervisorDragLeave}
      handleSupervisorDragOver={handleSupervisorDragOver}
      handleSupervisorDrop={handleSupervisorDrop}
      handleToggleDeleteMode={handleToggleDeleteMode}
      hasActiveFilter={hasActiveFilter}
      hiddenEntries={hiddenEntries}
      inlineRename={inlineRename}
      isDeleteMode={isDeleteMode}
      isDeletingBatch={isDeletingBatch}
      isSupervisorDropTarget={isSupervisorDropTarget}
      listSort={listSort}
      loadingBots={loadingBots}
      loadingGroups={loadingGroups}
      openBot={openBot}
      openChildSessionContextMenu={openChildSessionContextMenu}
      openCreateBot={openCreateBot}
      openCreateGroup={openCreateGroup}
      openEntryContextMenu={openEntryContextMenu}
      openGroup={openGroup}
      openSupervisorContextMenu={openSupervisorContextMenu}
      panelActions={panelActions}
      resolveGroupMemberAvatars={resolveGroupMemberAvatars}
      searchOpen={searchOpen}
      searchQuery={searchQuery}
      selectedDeleteBotIds={selectedDeleteBotIds}
      selectedDeleteCount={selectedDeleteCount}
      selectedDeleteGroupIds={selectedDeleteGroupIds}
      setActiveTarget={setActiveTarget}
      setBatchDeleteConfirmGroups={setBatchDeleteConfirmGroups}
      setContextMenu={setContextMenu}
      setCreateBotOpen={setCreateBotOpen}
      setCreateGroupOpen={setCreateGroupOpen}
      setDeleteBotTarget={setDeleteBotTarget}
      setDeleteGroupTarget={setDeleteGroupTarget}
      setGroupDropTargetId={setGroupDropTargetId}
      setInlineRename={setInlineRename}
      setIsSupervisorDropTarget={setIsSupervisorDropTarget}
      setListSort={setListSort}
      setSearchOpen={setSearchOpen}
      setSearchQuery={setSearchQuery}
      setTypeFilter={setTypeFilter}
      storeVersion={storeVersion}
      storedSupervisorId={storedSupervisorId}
      supervisorBot={supervisorBot}
      t={t}
      toggleSelectBotForDelete={toggleSelectBotForDelete}
      toggleSelectGroupForDelete={toggleSelectGroupForDelete}
      toggleSessionList={toggleSessionList}
      typeFilter={typeFilter}
      updateGroupMutation={updateGroupMutation}
      visibleEntries={visibleEntries}
      workerConvIdsByBotId={workerConvIdsByBotId}
    />
  );
}
