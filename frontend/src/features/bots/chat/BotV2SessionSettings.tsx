import { useQuery } from '@tanstack/react-query';
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { BotRecord, ExecutorProfileId } from 'shared/types';
import { normalizeAgentIconKey } from '@/components/agents/AgentIcon';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { useComposerEngineHandoff } from '@/components/tasks/follow-up/ComposerEngineHandoffControl';
import {
  advertisedSessionConfigValues,
  currentEffortLabel,
  presentableSessionConfigOptions,
  reconcilePendingConfigValues,
  reconcilePendingMode,
  sanitizeDependentConfigValues,
  selectConfigOptionValue,
  visibleSessionConfigOptions,
} from '@/components/tasks/follow-up/SessionConfigOptionSelectors';
import {
  SessionSettingsSummary,
  type SessionAgentRailConfig,
  type SessionProviderInstanceConfig,
} from '@/components/tasks/follow-up/SessionSettingsSummary';
import { useComposerProviderInstances } from '@/components/tasks/follow-up/useComposerProviderInstances';
import { agentsApi } from '@/features/agents/api';
import {
  composerSessionControlDisplay,
  liveSessionControlsSnapshot,
  loadAgentSessionControlsCatalog,
  sessionControlsQueryKey,
  sessionControlsSchemaQueryKey,
} from '@/features/agents/sessionControlsQuery';
import { useSelectableAgents } from '@/features/agents/useSelectableAgents';
import { conversationApi } from '@/features/conversation/conversationApi';
import { normalizeAgentIdentity } from '@/features/conversation/conversationStore';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import { normalizeProviderInstanceIdForApi } from '@/lib/providerInstancesApi';
import {
  canonicalSessionAgentId,
  SESSION_AGENT_SWITCHED_EVENT,
  type SessionAgentSwitchedDetail,
} from '@/lib/sessionQueryCache';
import { useUpdateBotMutation } from '../api';

export interface BotV2SessionControlsState {
  hasAgents: boolean;
  effectiveAgentId: string;
  currentAgentIcons: {
    iconLight?: string | null;
    iconDark?: string | null;
    iconSvg?: string | null;
  } | null;
  displaySessionModes: {
    current: string | null;
    modes: Array<{
      id: string;
      label: string;
      description?: string | null;
    }>;
  };
  selectedMode: string | null;
  onSelectMode: (modeId: string) => void;
  displaySessionConfigOptions: ReturnType<typeof visibleSessionConfigOptions>;
  effectiveConfigOverrides: Record<string, string>;
  onSelectConfigOption: (key: string, value: string) => void;
  agentRail: SessionAgentRailConfig;
  providerInstanceConfig: SessionProviderInstanceConfig | null;
  controlsLoading: boolean;
}

export interface BotV2SessionSettingsProps {
  bot: BotRecord;
  conversationId?: string | null;
  disabled?: boolean;
  controls?: BotV2SessionControlsState;
}

export function useBotV2SessionControls({
  bot,
  conversationId = null,
  disabled = false,
}: Omit<BotV2SessionSettingsProps, 'controls'>): BotV2SessionControlsState {
  const optionalUserSystem = useOptionalUserSystem();
  const profiles = useMemo(
    () => optionalUserSystem?.profiles ?? {},
    [optionalUserSystem?.profiles]
  );
  const selectableAgents = useSelectableAgents();
  const updateBotMutation = useUpdateBotMutation();

  const timeline = useConversationTimeline(conversationId ?? null);

  const [switchedAgentId, setSwitchedAgentId] = useState<string | null>(null);
  const [selectedMode, setSelectedMode] = useState<string | null>(null);
  const [selectedConfigValues, setSelectedConfigValues] = useState<
    Record<string, string>
  >({});
  const [instanceSwitchedScope, setInstanceSwitchedScope] = useState<
    string | null
  >(null);

  const effectiveAgentIdRef = useRef('');
  const lastSyncedModelRef = useRef<{
    targetKey: string;
    model: string | null;
  }>({ targetKey: '', model: null });

  const targetKey = `${bot.id}::${conversationId ?? ''}`;
  useEffect(() => {
    lastSyncedModelRef.current = { targetKey: '', model: null };
    setSwitchedAgentId(null);
    setSelectedMode(null);
    setSelectedConfigValues({});
    setInstanceSwitchedScope(null);
  }, [targetKey]);

  useEffect(() => {
    if (!conversationId || typeof window === 'undefined') return;
    const onAgentSwitched = (event: Event) => {
      const detail = (event as CustomEvent<SessionAgentSwitchedDetail>).detail;
      if (!detail?.agentId || detail.sessionId !== conversationId) return;
      const nextCanonical = canonicalSessionAgentId(detail.agentId);
      const prevCanonical = effectiveAgentIdRef.current
        ? canonicalSessionAgentId(effectiveAgentIdRef.current)
        : '';
      if (prevCanonical !== nextCanonical) {
        lastSyncedModelRef.current = { targetKey: '', model: null };
        setSelectedMode(null);
        setSelectedConfigValues({});
      }
      effectiveAgentIdRef.current = nextCanonical;
      setSwitchedAgentId(nextCanonical);
    };
    window.addEventListener(SESSION_AGENT_SWITCHED_EVENT, onAgentSwitched);
    return () => {
      window.removeEventListener(SESSION_AGENT_SWITCHED_EVENT, onAgentSwitched);
    };
  }, [conversationId]);

  const rawAgentId = useMemo(() => {
    if (switchedAgentId) return switchedAgentId;
    if (timeline?.controlsAgentId) return timeline.controlsAgentId;
    if (bot.defaultAgentId?.trim()) return bot.defaultAgentId.trim();
    const runnable = selectableAgents.find((agent) => agent.runnable);
    return runnable?.agentId ?? selectableAgents[0]?.agentId ?? '';
  }, [
    bot.defaultAgentId,
    selectableAgents,
    switchedAgentId,
    timeline?.controlsAgentId,
  ]);

  const effectiveAgentId = useMemo(() => {
    if (!rawAgentId) return '';
    const canonicalRaw = canonicalSessionAgentId(rawAgentId);
    const normalizedRaw = normalizeAgentIdentity(rawAgentId);
    const matchedSelectable = selectableAgents.find(
      (agent) =>
        agent.agentId === rawAgentId ||
        canonicalSessionAgentId(agent.agentId) === canonicalRaw ||
        (normalizedRaw !== '' &&
          normalizeAgentIdentity(agent.agentId) === normalizedRaw)
    );
    if (matchedSelectable) {
      return canonicalSessionAgentId(matchedSelectable.agentId);
    }
    const defaultAgent = bot.defaultAgentId?.trim();
    if (
      defaultAgent &&
      normalizedRaw !== '' &&
      normalizeAgentIdentity(defaultAgent) === normalizedRaw
    ) {
      return canonicalSessionAgentId(defaultAgent);
    }
    return normalizeAgentIconKey(rawAgentId) ?? canonicalRaw;
  }, [bot.defaultAgentId, rawAgentId, selectableAgents]);
  effectiveAgentIdRef.current = effectiveAgentId;

  const isChangingAgent = Boolean(
    timeline?.controlsAgentId &&
      effectiveAgentId &&
      normalizeAgentIdentity(timeline.controlsAgentId) !==
        normalizeAgentIdentity(effectiveAgentId)
  );

  const providerInstances = useComposerProviderInstances({
    sessionId: conversationId,
    agentId: effectiveAgentId || null,
    isChangingAgent,
  });
  const selectedProviderInstanceId = providerInstances.scopedProviderInstanceId;
  const handoffPending = Boolean(timeline?.handoffPending);
  const currentInstanceScopeKey = `${conversationId ?? '__new__'}::${effectiveAgentId}::${selectedProviderInstanceId ?? 'local'}`;
  const isChangingInstance = instanceSwitchedScope === currentInstanceScopeKey;
  const controlsAgentMatchesTarget = Boolean(
    timeline?.controlsAgentId &&
      effectiveAgentId &&
      normalizeAgentIdentity(timeline.controlsAgentId) ===
        normalizeAgentIdentity(effectiveAgentId)
  );

  useEffect(() => {
    setInstanceSwitchedScope(null);
  }, [conversationId]);

  useEffect(() => {
    if (
      !conversationId ||
      (!handoffPending &&
        timeline?.sessionBindReady &&
        controlsAgentMatchesTarget)
    ) {
      setInstanceSwitchedScope(null);
    }
  }, [
    conversationId,
    controlsAgentMatchesTarget,
    handoffPending,
    timeline?.sessionBindReady,
  ]);

  const currentAgentIcons = useMemo(() => {
    if (!effectiveAgentId) return null;
    const normalizedTarget = normalizeAgentIdentity(effectiveAgentId);
    return (
      selectableAgents.find(
        (agent) =>
          agent.agentId === effectiveAgentId ||
          canonicalSessionAgentId(agent.agentId) === effectiveAgentId ||
          (normalizedTarget !== '' &&
            normalizeAgentIdentity(agent.agentId) === normalizedTarget)
      ) ?? null
    );
  }, [effectiveAgentId, selectableAgents]);

  const catalogQuery = useQuery({
    queryKey: sessionControlsQueryKey(
      effectiveAgentId || null,
      conversationId,
      selectedProviderInstanceId
    ),
    queryFn: () =>
      selectedProviderInstanceId
        ? loadAgentSessionControlsCatalog(
            effectiveAgentId,
            selectedProviderInstanceId
          )
        : loadAgentSessionControlsCatalog(effectiveAgentId),
    enabled: Boolean(effectiveAgentId),
    staleTime: 60_000,
    gcTime: Infinity,
    retry: false,
  });

  const schemaQuery = useQuery({
    queryKey: sessionControlsSchemaQueryKey(
      effectiveAgentId || null,
      selectedProviderInstanceId
    ),
    queryFn: () =>
      selectedProviderInstanceId
        ? loadAgentSessionControlsCatalog(
            effectiveAgentId,
            selectedProviderInstanceId
          )
        : loadAgentSessionControlsCatalog(effectiveAgentId),
    enabled: false,
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false,
  });

  const catalogFreshnessQuery = useQuery({
    queryKey: [
      'agentCapabilityCatalogFreshness',
      effectiveAgentId,
      selectedProviderInstanceId ?? 'local',
    ],
    queryFn: () =>
      selectedProviderInstanceId
        ? agentsApi.capabilityCatalogFresh(
            effectiveAgentId,
            selectedProviderInstanceId
          )
        : agentsApi.capabilityCatalogFresh(effectiveAgentId),
    enabled: Boolean(effectiveAgentId && catalogQuery.data),
    staleTime: 0,
    retry: false,
  });

  const refreshScopeKey = `${effectiveAgentId}:${selectedProviderInstanceId ?? 'local'}`;
  const backgroundRefreshAgent = useRef<string | null>(null);
  useEffect(() => {
    if (
      !effectiveAgentId ||
      catalogFreshnessQuery.data !== false ||
      backgroundRefreshAgent.current === refreshScopeKey
    ) {
      return;
    }
    backgroundRefreshAgent.current = refreshScopeKey;
    void (
      selectedProviderInstanceId
        ? agentsApi.refreshCapabilityCatalog(
            effectiveAgentId,
            selectedProviderInstanceId
          )
        : agentsApi.refreshCapabilityCatalog(effectiveAgentId)
    )
      .then(async (refreshed) => {
        if (!refreshed) return;
        await catalogQuery.refetch();
        await catalogFreshnessQuery.refetch();
      })
      .catch(() => undefined);
  }, [
    catalogFreshnessQuery,
    catalogQuery,
    effectiveAgentId,
    refreshScopeKey,
    selectedProviderInstanceId,
  ]);

  useEffect(() => {
    backgroundRefreshAgent.current = null;
  }, [refreshScopeKey]);

  const validCatalog =
    catalogQuery.data &&
    typeof catalogQuery.data === 'object' &&
    Array.isArray(catalogQuery.data.modes) &&
    Array.isArray(catalogQuery.data.config_options)
      ? catalogQuery.data
      : null;

  const validSchema =
    schemaQuery.data &&
    typeof schemaQuery.data === 'object' &&
    Array.isArray(schemaQuery.data.modes) &&
    Array.isArray(schemaQuery.data.config_options)
      ? schemaQuery.data
      : null;

  const displayControls = useMemo(
    () =>
      composerSessionControlDisplay([
        conversationId &&
        !isChangingAgent &&
        !isChangingInstance &&
        !handoffPending
          ? liveSessionControlsSnapshot(
              timeline?.sessionModes ?? { current: null, modes: [] },
              timeline?.sessionConfigOptions ?? []
            )
          : null,
        validCatalog,
        validSchema,
      ]),
    [
      conversationId,
      handoffPending,
      isChangingAgent,
      isChangingInstance,
      timeline?.sessionConfigOptions,
      timeline?.sessionModes,
      validCatalog,
      validSchema,
    ]
  );

  const displaySessionModes = displayControls.sessionModes;
  const currentDisplayMode = displaySessionModes.current;
  const effortLabel = currentEffortLabel();
  const displaySessionConfigOptions = useMemo(
    () =>
      visibleSessionConfigOptions(
        displayControls.sessionConfigOptions,
        effortLabel
      ),
    [displayControls.sessionConfigOptions, effortLabel]
  );

  // Seed & re-sync bot's configured defaultModel into selectedConfigValues whenever targetKey or defaultModel changes externally
  useEffect(() => {
    const configuredModel = bot.defaultModel?.trim() || null;
    const modelOption = displaySessionConfigOptions.find(
      (option) =>
        option.category === 'model' ||
        `${option.key} ${option.label}`.toLowerCase().includes('model')
    );
    if (!modelOption) return;
    const prevSync = lastSyncedModelRef.current;
    const changedExternally =
      prevSync.targetKey !== targetKey || prevSync.model !== configuredModel;
    if (!changedExternally) return;
    lastSyncedModelRef.current = { targetKey, model: configuredModel };
    if (!configuredModel) {
      setSelectedConfigValues((prev) => {
        if (!(modelOption.key in prev)) return prev;
        const next = { ...prev };
        delete next[modelOption.key];
        return next;
      });
      return;
    }
    setSelectedConfigValues((prev) =>
      prev[modelOption.key] === configuredModel
        ? prev
        : { ...prev, [modelOption.key]: configuredModel }
    );
  }, [targetKey, bot.defaultModel, displaySessionConfigOptions]);

  useEffect(() => {
    if (!conversationId) return;
    setSelectedConfigValues((previous) =>
      reconcilePendingConfigValues(displaySessionConfigOptions, previous)
    );
  }, [conversationId, displaySessionConfigOptions]);

  useEffect(() => {
    if (!conversationId) return;
    setSelectedMode((previous) =>
      reconcilePendingMode(currentDisplayMode, previous)
    );
  }, [conversationId, currentDisplayMode]);

  const effectiveConfigOverrides = useMemo(() => {
    const presentable = presentableSessionConfigOptions(
      displaySessionConfigOptions,
      displaySessionModes.modes
    );
    const presentableKeys = new Set(presentable.map((option) => option.key));
    const advertised = advertisedSessionConfigValues(
      displaySessionConfigOptions
    );
    const sanitized = sanitizeDependentConfigValues(
      displaySessionConfigOptions,
      {
        ...advertised,
        ...selectedConfigValues,
      }
    );
    return Object.fromEntries(
      Object.entries(sanitized).filter(
        ([key]) => presentableKeys.has(key) && key in selectedConfigValues
      )
    );
  }, [
    displaySessionConfigOptions,
    displaySessionModes.modes,
    selectedConfigValues,
  ]);

  const effectiveExecutorProfile = useMemo<ExecutorProfileId | null>(
    () =>
      effectiveAgentId
        ? {
            executor: effectiveAgentId as ExecutorProfileId['executor'],
            variant: null,
          }
        : null,
    [effectiveAgentId]
  );

  const handleApplyExecutorProfile = useCallback(
    (nextProfile: ExecutorProfileId | null) => {
      if (!nextProfile) {
        setSwitchedAgentId(null);
        setSelectedMode(null);
        setSelectedConfigValues({});
        return;
      }
      const nextAgent = canonicalSessionAgentId(nextProfile.executor);
      const agentChanged = effectiveAgentIdRef.current !== nextAgent;
      effectiveAgentIdRef.current = nextAgent;
      setSwitchedAgentId(nextAgent);
      if (agentChanged) {
        setSelectedMode(null);
        setSelectedConfigValues({});
        void updateBotMutation
          .mutateAsync({
            botId: bot.id,
            request: {
              name: null,
              defaultAgentId: nextAgent,
              defaultModel: null,
              status: null,
            },
          })
          .catch(() => undefined);
      }
    },
    [bot.id, updateBotMutation]
  );

  const setSelectedInstanceOverride =
    providerInstances.setSelectedInstanceOverride;
  const handleApplyProviderInstanceId = useCallback(
    (instanceId: string | null, targetAgentId?: string | null) => {
      const effectiveTarget = targetAgentId ?? effectiveAgentIdRef.current;
      setSelectedInstanceOverride(instanceId, effectiveTarget);
      if (effectiveTarget) {
        const canonicalTarget = canonicalSessionAgentId(effectiveTarget);
        const normalized =
          normalizeProviderInstanceIdForApi(instanceId) ?? 'local';
        setInstanceSwitchedScope(
          `${conversationId ?? '__new__'}::${canonicalTarget}::${normalized}`
        );
      }
    },
    [conversationId, setSelectedInstanceOverride]
  );

  const engineHandoff = useComposerEngineHandoff({
    sessionId: conversationId,
    currentExecutor: effectiveAgentId || null,
    currentProviderInstanceId: selectedProviderInstanceId,
    onApplyExecutorProfile: handleApplyExecutorProfile,
    onApplyProviderInstanceId: handleApplyProviderInstanceId,
    resolveTargetInstanceIdForAgent:
      providerInstances.resolveTargetInstanceIdForAgent,
  });

  const handleSelectExecutorProfile = useCallback(
    (profile: ExecutorProfileId) => {
      engineHandoff.handleChangeExecutorProfile(profile);
    },
    [engineHandoff]
  );

  const agentRail = useMemo(
    () => ({
      profiles,
      effectiveExecutorProfile,
      onChangeExecutorProfile: handleSelectExecutorProfile,
      selectableAgents,
    }),
    [
      effectiveExecutorProfile,
      handleSelectExecutorProfile,
      profiles,
      selectableAgents,
    ]
  );

  const handleSelectMode = useCallback(
    (modeId: string) => {
      setSelectedMode(modeId);
      if (conversationId) {
        void conversationApi
          .setSessionMode({
            conversationId,
            modeId,
          })
          .catch(() => undefined);
      }
    },
    [conversationId]
  );

  const handleSelectConfigOption = useCallback(
    (key: string, value: string) => {
      if (!selectedMode && currentDisplayMode) {
        setSelectedMode(currentDisplayMode);
      }
      const nextValues = selectConfigOptionValue(
        displaySessionConfigOptions,
        effectiveConfigOverrides,
        key,
        value
      );
      const accepted = nextValues[key] === value;
      setSelectedConfigValues(nextValues);
      if (!accepted) return;

      const matchedOption = displaySessionConfigOptions.find(
        (option) => option.key === key
      );
      if (
        matchedOption &&
        (matchedOption.category === 'model' ||
          `${matchedOption.key} ${matchedOption.label}`
            .toLowerCase()
            .includes('model'))
      ) {
        void updateBotMutation
          .mutateAsync({
            botId: bot.id,
            request: {
              name: null,
              defaultModel: value || null,
              status: null,
            },
          })
          .catch(() => undefined);
      }

      if (conversationId) {
        void conversationApi
          .setSessionConfigOption({
            conversationId,
            key,
            value,
          })
          .catch(() => undefined);
      }
    },
    [
      bot.id,
      conversationId,
      currentDisplayMode,
      displaySessionConfigOptions,
      effectiveConfigOverrides,
      selectedMode,
      updateBotMutation,
    ]
  );

  const handleSelectInstance = useCallback(
    (instanceId: string) => {
      if (!effectiveAgentId) return;
      const normalized =
        normalizeProviderInstanceIdForApi(instanceId) ?? 'local';
      setInstanceSwitchedScope(
        `${conversationId ?? '__new__'}::${effectiveAgentId}::${normalized}`
      );
      setSelectedMode(null);
      setSelectedConfigValues({});
      engineHandoff.handleChangeProviderInstance(instanceId);
    },
    [conversationId, effectiveAgentId, engineHandoff]
  );

  const providerInstanceConfig = useMemo<SessionProviderInstanceConfig | null>(
    () =>
      providerInstances.hasMultipleInstances
        ? {
            options: providerInstances.options,
            selectedInstanceId: providerInstances.selectedInstanceId,
            disabled,
            onSelectInstance: handleSelectInstance,
          }
        : null,
    [
      disabled,
      handleSelectInstance,
      providerInstances.hasMultipleInstances,
      providerInstances.options,
      providerInstances.selectedInstanceId,
    ]
  );

  const controlsLoading =
    catalogQuery.isLoading ||
    ((isChangingAgent || isChangingInstance || handoffPending) &&
      displaySessionModes.modes.length === 0 &&
      displaySessionConfigOptions.length === 0);

  return useMemo(
    () => ({
      hasAgents: Boolean(effectiveAgentId || selectableAgents.length > 0),
      effectiveAgentId,
      currentAgentIcons,
      displaySessionModes,
      selectedMode,
      onSelectMode: handleSelectMode,
      displaySessionConfigOptions,
      effectiveConfigOverrides,
      onSelectConfigOption: handleSelectConfigOption,
      agentRail,
      providerInstanceConfig,
      controlsLoading,
    }),
    [
      agentRail,
      controlsLoading,
      currentAgentIcons,
      displaySessionConfigOptions,
      displaySessionModes,
      effectiveAgentId,
      effectiveConfigOverrides,
      handleSelectConfigOption,
      handleSelectMode,
      providerInstanceConfig,
      selectableAgents.length,
      selectedMode,
    ]
  );
}

const BotV2SessionSettingsView = memo(function BotV2SessionSettingsView({
  controls,
  disabled = false,
}: {
  controls: BotV2SessionControlsState;
  disabled?: boolean;
}) {
  if (!controls.hasAgents) {
    return null;
  }

  return (
    <SessionSettingsSummary
      sessionModes={controls.displaySessionModes}
      selectedMode={controls.selectedMode}
      onSelectMode={controls.onSelectMode}
      options={controls.displaySessionConfigOptions}
      pending={controls.effectiveConfigOverrides}
      onSelectConfigOption={controls.onSelectConfigOption}
      disabled={disabled}
      dropdownAlign="end"
      agentIcon={controls.effectiveAgentId || null}
      agentIconLight={controls.currentAgentIcons?.iconLight ?? null}
      agentIconDark={controls.currentAgentIcons?.iconDark ?? null}
      agentIconSvg={controls.currentAgentIcons?.iconSvg ?? null}
      agentRail={controls.agentRail}
      providerInstanceConfig={controls.providerInstanceConfig}
      controlsLoading={controls.controlsLoading}
    />
  );
});

const StandaloneBotV2SessionSettings = memo(
  function StandaloneBotV2SessionSettings({
    bot,
    conversationId = null,
    disabled = false,
  }: Omit<BotV2SessionSettingsProps, 'controls'>) {
    const controls = useBotV2SessionControls({
      bot,
      conversationId,
      disabled,
    });
    return (
      <BotV2SessionSettingsView controls={controls} disabled={disabled} />
    );
  }
);

export const BotV2SessionSettings = memo(function BotV2SessionSettings({
  bot,
  conversationId = null,
  disabled = false,
  controls,
}: BotV2SessionSettingsProps) {
  if (controls) {
    return (
      <BotV2SessionSettingsView controls={controls} disabled={disabled} />
    );
  }
  return (
    <StandaloneBotV2SessionSettings
      bot={bot}
      conversationId={conversationId}
      disabled={disabled}
    />
  );
});
