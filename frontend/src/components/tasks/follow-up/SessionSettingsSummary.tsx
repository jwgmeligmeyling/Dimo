import { Check, ChevronDown, ChevronRight } from 'lucide-react';
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import type { AgentSessionConfigOption } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import {
  normalizeAgentIdentity,
  type ConversationSessionModesState,
} from '@/features/conversation/conversationStore';
import {
  Popover,
  PopoverAnchor,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { canonicalSessionAgentId } from '@/lib/sessionQueryCache';
import type { AgentInstanceOption } from '@/lib/providerInstancesApi';
import { cn } from '@/lib/utils';
import { orderChoicesByEffort } from '@/components/tasks/effort-slider/EffortSlider';
import { AgentRail, type AgentRailProps } from './AgentRail';
import { groupProviderModelChoices } from './ProviderModelChoices';
import {
  configOptionDisplayState,
  currentEffortLabel,
  jsonValueToString,
  presentableSessionConfigOptions,
  resolvedConfigOptionChoices,
  visibleSessionConfigOptions,
  type DisplayChoice,
} from './SessionConfigOptionSelectors';
import {
  presentableSessionModes,
  scoreHighestPermissionMode,
} from './SessionModeSelector';
import { resolveComposerPermissionControl } from './ComposerContextFooter';
import i18n from '@/i18n';

type ConfigRow = {
  option: AgentSessionConfigOption;
  activeLabel: string;
  activeValue: string;
  toggleValues: { off: string; on: string } | null;
};

type SummaryItem = {
  key: string;
  label: string;
  isFast: boolean;
  isModel: boolean;
};

const HOVER_CLOSE_DELAY_MS = 180;
const AGENT_RAIL_DRAG_THRESHOLD_PX = 4;

const SUBMENU_CONTENT_CLASS =
  'z-[10001] max-h-[min(18rem,var(--radix-popover-content-available-height,18rem))] w-auto min-w-[11rem] max-w-[17rem] overflow-y-auto overscroll-contain rounded-lg border border-border/80 bg-popover p-1.5 text-popover-foreground';

export type SessionPersona = {
  name: string;
  teamName?: string;
  summary?: string;
  agentName: string;
};

export type SessionAgentRailConfig = Omit<AgentRailProps, 'disabled'>;

export type SessionProviderInstanceConfig = {
  options: AgentInstanceOption[];
  selectedInstanceId: string;
  disabled?: boolean;
  onSelectInstance: (instanceId: string) => void;
};

function normalizedOption(option: AgentSessionConfigOption) {
  return `${option.category ?? ''} ${option.key} ${option.label}`.toLowerCase();
}

function isModelOption(option: AgentSessionConfigOption) {
  const identity = `${option.key} ${option.label}`.toLowerCase();
  return option.category === 'model' || identity.includes('model');
}

function isModeOption(option: AgentSessionConfigOption) {
  return (
    option.category === 'mode' ||
    (option.key ?? '').toLowerCase() === 'mode' ||
    (option.label ?? '').trim().toLowerCase() === 'mode'
  );
}

function isEffortOption(option: AgentSessionConfigOption) {
  const value = normalizedOption(option);
  return (
    option.category === 'thought_level' ||
    value.includes('thought') ||
    value.includes('effort') ||
    value.includes('reasoning')
  );
}

function isFastOption(option: AgentSessionConfigOption) {
  return normalizedOption(option).includes('fast');
}

function isUnrestrictedMode(mode: { id: string; label?: string | null }) {
  return scoreHighestPermissionMode(mode.id, mode.label) !== null;
}

function toggleValuesForOption(
  option: AgentSessionConfigOption,
  choices: NonNullable<AgentSessionConfigOption['choices']>
): ConfigRow['toggleValues'] {
  if (typeof option.value === 'boolean') {
    return { off: 'false', on: 'true' };
  }
  if (!isFastOption(option)) return null;

  const findChoiceValue = (values: Set<string>) =>
    choices.find((choice) => {
      const value = jsonValueToString(choice.value).trim().toLowerCase();
      const label = (choice.label ?? '').trim().toLowerCase();
      return values.has(value) || values.has(label);
    });
  const offChoice = findChoiceValue(new Set(['false', 'off', 'disabled']));
  const onChoice = findChoiceValue(new Set(['true', 'on', 'enabled']));
  if (!offChoice || !onChoice) return null;

  return {
    off: jsonValueToString(offChoice.value),
    on: jsonValueToString(onChoice.value),
  };
}

function optionPriority(option: AgentSessionConfigOption) {
  if (isModeOption(option)) return 0;
  if (isModelOption(option)) return 10;
  if (isEffortOption(option)) return 20;
  if (isFastOption(option)) return 30;
  return 40;
}

function effortLabel(value: string, fallback: string): string {
  const normalized = `${value} ${fallback}`
    .toLowerCase()
    .replace(/[^a-z]/g, '');

  if (/(ultrathink|ultra)/.test(normalized)) return 'Ultra';
  if (/(maximum|max)/.test(normalized)) return 'Max';
  if (/(xhigh|extrahigh|veryhigh)/.test(normalized))
    return i18n.t('panels:ui.effort.extraHigh');
  if (/(default|auto)/.test(normalized))
    return i18n.t('panels:ui.effort.default');
  if (/high/.test(normalized)) return i18n.t('panels:ui.effort.high');
  if (/(medium|med|mid)/.test(normalized))
    return i18n.t('panels:ui.effort.medium');
  if (/(minimal|min|low)/.test(normalized))
    return i18n.t('panels:ui.effort.low');
  return fallback;
}

export function resolveSessionModelDisplayLabel(
  options: AgentSessionConfigOption[] | undefined,
  pending: Record<string, string> = {}
): string | null {
  if (!options || options.length === 0) return null;
  const visible = visibleSessionConfigOptions(options);
  const modelOption = visible.find(isModelOption);
  if (!modelOption) return null;
  const choices = resolvedConfigOptionChoices(modelOption, visible, pending);
  if (choices.length > 0) {
    const { displayChoices, presentedActiveValue } = configOptionDisplayState(
      modelOption,
      pending[modelOption.key] ?? null,
      choices
    );
    const activeChoice = displayChoices.find(
      (choice) => choice.value === presentedActiveValue
    );
    const label = (activeChoice?.name ?? presentedActiveValue).trim();
    return label || null;
  }
  const fallback = (
    pending[modelOption.key] ?? jsonValueToString(modelOption.value ?? null)
  ).trim();
  return fallback || null;
}

const OPTION_ROW_CLASS =
  'flex w-full items-center justify-between gap-2.5 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50';

/**
 * Compact master-detail entry point for composer session settings.
 * The closed pill surfaces Agent icon, active model/agent name (with Fast flow
 * when active), and reasoning effort; the open popover pairs an icon-only left
 * Agent rail with hover-triggered option flyout menus for Session Mode, Model,
 * Thinking Level, provider instances, and boolean toggles.
 */
export function SessionSettingsSummary({
  sessionModes,
  selectedMode = null,
  onSelectMode,
  options,
  pending,
  onSelectConfigOption,
  persona = null,
  disabled = false,
  dropdownSide = 'top',
  dropdownAlign = 'start',
  agentIcon = null,
  agentIconLight = null,
  agentIconDark = null,
  agentIconSvg = null,
  agentRail = null,
  providerInstanceConfig = null,
  controlsLoading = false,
  showPermissionInSummary = false,
}: {
  sessionModes?: ConversationSessionModesState;
  selectedMode?: string | null;
  onSelectMode?: (modeId: string) => void;
  options: AgentSessionConfigOption[];
  pending: Record<string, string>;
  onSelectConfigOption?: (key: string, value: string) => void;
  persona?: SessionPersona | null;
  disabled?: boolean;
  dropdownSide?: 'top' | 'bottom';
  dropdownAlign?: 'start' | 'center' | 'end';
  agentIcon?: string | null;
  agentIconLight?: string | null;
  agentIconDark?: string | null;
  agentIconSvg?: string | null;
  agentRail?: SessionAgentRailConfig | null;
  providerInstanceConfig?: SessionProviderInstanceConfig | null;
  controlsLoading?: boolean;
  showPermissionInSummary?: boolean;
}) {
  const { t } = useTranslation(['tasks', 'common', 'settings']);
  const [open, setOpen] = useState(false);
  const [activeSubmenu, setActiveSubmenu] = useState<string | null>(null);
  const [activeProvider, setActiveProvider] = useState<string | null>(null);
  const [personaConfigOpen, setPersonaConfigOpen] = useState(false);

  const closeTimerRef = useRef<number | null>(null);
  const providerCloseTimerRef = useRef<number | null>(null);
  const personaCloseTimerRef = useRef<number | null>(null);

  const clearTimer = (ref: { current: number | null }) => {
    if (ref.current !== null) {
      window.clearTimeout(ref.current);
      ref.current = null;
    }
  };

  const clearAllTimers = useCallback(() => {
    clearTimer(closeTimerRef);
    clearTimer(providerCloseTimerRef);
    clearTimer(personaCloseTimerRef);
  }, []);

  useEffect(() => clearAllTimers, [clearAllTimers]);

  const closeAllSubmenus = useCallback(() => {
    clearAllTimers();
    setActiveProvider(null);
    setActiveSubmenu(null);
    setPersonaConfigOpen(false);
  }, [clearAllTimers]);

  const openSubmenu = useCallback((id: string) => {
    clearTimer(closeTimerRef);
    clearTimer(providerCloseTimerRef);
    clearTimer(personaCloseTimerRef);
    setActiveSubmenu((current) => {
      if (current !== id) {
        setActiveProvider(null);
      }
      return id;
    });
  }, []);

  const scheduleCloseSubmenu = useCallback(() => {
    clearTimer(closeTimerRef);
    closeTimerRef.current = window.setTimeout(() => {
      setActiveProvider(null);
      setActiveSubmenu(null);
      closeTimerRef.current = null;
    }, HOVER_CLOSE_DELAY_MS);
  }, []);

  const openProviderSubmenu = useCallback((provider: string) => {
    clearTimer(closeTimerRef);
    clearTimer(providerCloseTimerRef);
    clearTimer(personaCloseTimerRef);
    setActiveProvider(provider);
  }, []);

  const scheduleCloseProvider = useCallback(() => {
    clearTimer(providerCloseTimerRef);
    providerCloseTimerRef.current = window.setTimeout(() => {
      setActiveProvider(null);
      providerCloseTimerRef.current = null;
    }, HOVER_CLOSE_DELAY_MS);
  }, []);

  const openPersonaConfigSubmenu = useCallback(() => {
    clearTimer(personaCloseTimerRef);
    setPersonaConfigOpen(true);
  }, []);

  const scheduleClosePersonaConfig = useCallback(() => {
    clearTimer(personaCloseTimerRef);
    personaCloseTimerRef.current = window.setTimeout(() => {
      setPersonaConfigOpen(false);
      setActiveSubmenu(null);
      setActiveProvider(null);
      personaCloseTimerRef.current = null;
    }, HOVER_CLOSE_DELAY_MS);
  }, []);

  const activeModeId = selectedMode ?? sessionModes?.current ?? null;
  const reasoningLabel = currentEffortLabel();
  const visibleOptions = useMemo(
    () => visibleSessionConfigOptions(options, reasoningLabel),
    [options, reasoningLabel]
  );
  const presentableOptions = useMemo(
    () =>
      presentableSessionConfigOptions(
        options,
        onSelectMode ? (sessionModes?.modes ?? []) : [],
        reasoningLabel
      ),
    [onSelectMode, options, reasoningLabel, sessionModes?.modes]
  );
  const presentableModes = useMemo(
    () => presentableSessionModes(sessionModes?.modes ?? []),
    [sessionModes?.modes]
  );
  const activeMode = presentableModes.find((mode) => mode.id === activeModeId);

  const configRows = useMemo<ConfigRow[]>(() => {
    if (!onSelectConfigOption) return [];

    return presentableOptions
      .map((option) => {
        const choices = resolvedConfigOptionChoices(
          option,
          visibleOptions,
          pending
        );
        const toggleValues = toggleValuesForOption(option, choices);
        if (!toggleValues && choices.length <= 1) return null;

        if (toggleValues) {
          const activeValue =
            pending[option.key] ?? jsonValueToString(option.value ?? null);
          const checked = activeValue === toggleValues.on;
          return {
            option,
            activeLabel: checked
              ? t('sessionSettings.on')
              : t('sessionSettings.off'),
            activeValue,
            toggleValues,
          };
        }

        const { displayChoices, presentedActiveValue } =
          configOptionDisplayState(
            option,
            pending[option.key] ?? null,
            choices
          );
        const activeChoice = displayChoices.find(
          (choice) => choice.value === presentedActiveValue
        );
        return {
          option,
          activeLabel: isEffortOption(option)
            ? effortLabel(
                presentedActiveValue,
                activeChoice?.name ?? jsonValueToString(option.value ?? null)
              )
            : (activeChoice?.name ?? jsonValueToString(option.value ?? null)),
          activeValue: presentedActiveValue,
          toggleValues: null,
        };
      })
      .filter((row): row is ConfigRow => row !== null)
      .sort(
        (left, right) =>
          optionPriority(left.option) - optionPriority(right.option)
      );
  }, [onSelectConfigOption, pending, presentableOptions, t, visibleOptions]);

  const showAgentRail = useMemo(
    () =>
      Boolean(agentRail?.profiles) &&
      (agentRail?.selectableAgents.some(isEnabledInstalledAgent) ?? false),
    [agentRail?.profiles, agentRail?.selectableAgents]
  );
  const showPersonaOnly = Boolean(persona) && !showAgentRail;

  const railSelectedAgentId =
    agentRail?.effectiveExecutorProfile?.executor ?? null;
  const railSelectedAgent = useMemo(() => {
    if (!railSelectedAgentId) return null;
    const canonicalTarget = canonicalSessionAgentId(railSelectedAgentId);
    const normalizedTarget = normalizeAgentIdentity(railSelectedAgentId);
    return (
      agentRail?.selectableAgents.find(
        (agent) =>
          agent.agentId === railSelectedAgentId ||
          canonicalSessionAgentId(agent.agentId) === canonicalTarget ||
          (normalizedTarget !== '' &&
            normalizeAgentIdentity(agent.agentId) === normalizedTarget)
      ) ?? null
    );
  }, [agentRail?.selectableAgents, railSelectedAgentId]);
  const resolvedAgentId = agentIcon ?? railSelectedAgentId;
  const resolvedIconLight =
    agentIconLight ?? railSelectedAgent?.iconLight ?? null;
  const resolvedIconDark = agentIconDark ?? railSelectedAgent?.iconDark ?? null;
  const resolvedIconSvg = agentIconSvg ?? railSelectedAgent?.iconSvg ?? null;
  const selectedAgentLabel =
    railSelectedAgent?.displayName ??
    (resolvedAgentId
      ? getAgentName(resolvedAgentId)
      : t('sessionSettings.title'));

  const summary: SummaryItem[] = [
    ...(activeMode?.label
      ? [
          {
            key: 'session-mode',
            label: activeMode.label,
            isFast: false,
            isModel: false,
          },
        ]
      : []),
    ...configRows.flatMap((row): SummaryItem[] => {
      if (row.toggleValues && row.activeValue !== row.toggleValues.on) {
        return [];
      }

      const isFast = Boolean(row.toggleValues) && isFastOption(row.option);
      return [
        {
          key: row.option.key,
          label: isFast
            ? 'Fast'
            : row.toggleValues
              ? row.option.label
              : row.activeLabel,
          isFast,
          isModel: isModelOption(row.option),
        },
      ];
    }),
  ];

  const showInstanceRow = Boolean(
    providerInstanceConfig && providerInstanceConfig.options.length >= 2
  );
  const activeInstanceOption = useMemo(() => {
    if (!providerInstanceConfig) return null;
    return (
      providerInstanceConfig.options.find(
        (option) =>
          option.instanceId === providerInstanceConfig.selectedInstanceId
      ) ??
      providerInstanceConfig.options[0] ??
      null
    );
  }, [providerInstanceConfig]);

  const hasSessionControls =
    (Boolean(onSelectMode) && presentableModes.length > 0) ||
    configRows.length > 0;

  const permissionControl = showPermissionInSummary
    ? resolveComposerPermissionControl({
        sessionModes,
        selectedMode,
        sessionConfigOptions: options,
        selectedConfigValues: pending,
        defaultTitle: t('sessionModeSelector.title'),
      })
    : null;

  if (
    !showPersonaOnly &&
    !showAgentRail &&
    !showInstanceRow &&
    !hasSessionControls &&
    summary.length === 0 &&
    !permissionControl &&
    !resolvedAgentId
  ) {
    return null;
  }

  const fastEnabled = summary.some((item) => item.isFast);
  const modelRow = configRows.find(
    (row) => isModelOption(row.option) && !row.toggleValues
  );
  const effortRow = configRows.find(
    (row) => isEffortOption(row.option) && !row.toggleValues
  );
  const primaryNameLabel =
    modelRow?.activeLabel ?? (resolvedAgentId ? selectedAgentLabel : null);
  const visibleSummary: Array<{
    key: string;
    label: string;
    isPrimaryName: boolean;
  }> = [
    ...(permissionControl
      ? [
          {
            key:
              permissionControl.source === 'mode'
                ? 'session-mode'
                : (permissionControl.optionKey ?? 'session-permission'),
            label: permissionControl.activeLabel,
            isPrimaryName: false,
          },
        ]
      : []),
    ...(primaryNameLabel
      ? [
          {
            key: modelRow?.option.key ?? 'agent-name',
            label: primaryNameLabel,
            isPrimaryName: true,
          },
        ]
      : []),
    ...(effortRow
      ? [
          {
            key: effortRow.option.key,
            label: effortRow.activeLabel,
            isPrimaryName: false,
          },
        ]
      : []),
  ];
  const summaryText =
    summary.length > 0
      ? summary.map((item) => item.label).join(' · ')
      : permissionControl
        ? permissionControl.activeLabel
        : resolvedAgentId
          ? selectedAgentLabel
          : '';
  const triggerLabel =
    showPersonaOnly && persona
      ? persona.name
      : summaryText
        ? `${t('sessionSettings.title')}: ${summaryText}`
        : t('sessionSettings.title');

  const handleOpenChange = (nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      closeAllSubmenus();
    }
  };

  const closeActiveFlyout = () => {
    clearTimer(closeTimerRef);
    clearTimer(providerCloseTimerRef);
    setActiveProvider(null);
    setActiveSubmenu(null);
  };

  const renderInstanceChoices = () => {
    if (!showInstanceRow || !providerInstanceConfig || !activeInstanceOption) {
      return null;
    }
    return providerInstanceConfig.options.map((option) => {
      const active = option.instanceId === activeInstanceOption.instanceId;
      return (
        <button
          key={option.instanceId}
          type="button"
          role="menuitem"
          data-testid={`session-settings-instance-option-${option.instanceId}`}
          disabled={disabled || providerInstanceConfig.disabled}
          onClick={() => {
            providerInstanceConfig.onSelectInstance(option.instanceId);
            closeActiveFlyout();
          }}
          className={cn(OPTION_ROW_CLASS, active && 'bg-accent/55')}
        >
          <span className="flex min-w-0 flex-1 items-center gap-1.5">
            <span
              className={cn(
                'truncate text-[13px] text-foreground',
                active && 'font-medium'
              )}
            >
              {option.displayName}
            </span>
            {option.isDefault ? (
              <span className="shrink-0 rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                {t('settings:providerInstances.defaultBadge', {
                  defaultValue: '默认',
                })}
              </span>
            ) : null}
          </span>
          {active ? (
            <Check className="h-3.5 w-3.5 shrink-0 text-foreground" />
          ) : null}
        </button>
      );
    });
  };

  const renderOptionChoices = (targetRow: ConfigRow): ReactNode => {
    if (!onSelectConfigOption) return null;
    const rawChoices = resolvedConfigOptionChoices(
      targetRow.option,
      visibleOptions,
      pending
    );
    const { displayChoices, presentedActiveValue } = configOptionDisplayState(
      targetRow.option,
      pending[targetRow.option.key] ?? null,
      rawChoices
    );

    if (isEffortOption(targetRow.option)) {
      const orderedEffortChoices = orderChoicesByEffort(
        displayChoices.map((choice) => ({
          value: choice.value,
          label: effortLabel(choice.value, choice.name),
          description: choice.description,
        }))
      );
      return orderedEffortChoices.map((choice) => (
        <FlyoutOptionItem
          key={choice.value}
          label={choice.label}
          description={choice.description}
          active={choice.value === presentedActiveValue}
          disabled={disabled}
          onClick={() => {
            onSelectConfigOption(targetRow.option.key, choice.value);
            closeActiveFlyout();
          }}
        />
      ));
    }

    const grouped = isModelOption(targetRow.option)
      ? groupProviderModelChoices(displayChoices)
      : null;

    if (grouped) {
      return (
        <>
          {grouped.plain.map((choice) => (
            <FlyoutOptionItem
              key={choice.value}
              label={choice.name}
              description={choice.description}
              active={choice.value === presentedActiveValue}
              disabled={disabled}
              onMouseEnter={() => {
                clearTimer(providerCloseTimerRef);
                setActiveProvider(null);
              }}
              onClick={() => {
                onSelectConfigOption(targetRow.option.key, choice.value);
                closeActiveFlyout();
              }}
            />
          ))}
          {grouped.providers.map((group) => {
            const groupActive = group.models.some(
              (model) => model.value === presentedActiveValue
            );
            const providerOpen = activeProvider === group.provider;
            return (
              <HoverSubmenu
                key={group.provider}
                open={providerOpen}
                ariaLabel={group.provider}
                onContentMouseEnter={() => openProviderSubmenu(group.provider)}
                onContentMouseLeave={() => {
                  scheduleCloseProvider();
                  scheduleCloseSubmenu();
                }}
                trigger={
                  <button
                    type="button"
                    role="menuitem"
                    aria-haspopup="menu"
                    aria-expanded={providerOpen}
                    data-testid={`model-provider-${group.provider}`}
                    title={group.provider}
                    disabled={disabled}
                    onMouseEnter={() => {
                      if (!disabled) openProviderSubmenu(group.provider);
                    }}
                    onMouseLeave={scheduleCloseProvider}
                    onClick={() => {
                      if (!disabled) openProviderSubmenu(group.provider);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === 'ArrowRight' && !disabled) {
                        event.preventDefault();
                        openProviderSubmenu(group.provider);
                      }
                    }}
                    className={cn(
                      OPTION_ROW_CLASS,
                      (groupActive || providerOpen) && 'bg-accent/55',
                      providerOpen && 'bg-accent'
                    )}
                  >
                    <span
                      className={cn(
                        'min-w-0 flex-1 truncate text-[13px] text-foreground',
                        groupActive && 'font-medium'
                      )}
                    >
                      {group.provider}
                    </span>
                    <span className="inline-flex shrink-0 items-center gap-1">
                      {groupActive ? (
                        <Check className="h-3.5 w-3.5 text-foreground" />
                      ) : null}
                      <ChevronRight className="h-3.5 w-3.5 text-muted-foreground" />
                    </span>
                  </button>
                }
              >
                {group.models.map((choice, index) => (
                  <FlyoutOptionItem
                    key={`${choice.value}:${index}`}
                    label={choice.name}
                    description={choice.description}
                    active={choice.value === presentedActiveValue}
                    disabled={disabled}
                    onClick={() => {
                      onSelectConfigOption(targetRow.option.key, choice.value);
                      closeActiveFlyout();
                    }}
                  />
                ))}
              </HoverSubmenu>
            );
          })}
        </>
      );
    }

    return displayChoices.map((choice: DisplayChoice) => (
      <FlyoutOptionItem
        key={choice.value}
        label={choice.name}
        description={choice.description}
        active={choice.value === presentedActiveValue}
        disabled={disabled}
        onClick={() => {
          onSelectConfigOption(targetRow.option.key, choice.value);
          closeActiveFlyout();
        }}
      />
    ));
  };

  const renderSessionControlRows = () => (
    <div className="space-y-0.5 p-1.5">
      {onSelectMode && presentableModes.length > 0 ? (
        <HoverSubmenu
          open={activeSubmenu === 'mode'}
          ariaLabel={t('sessionModeSelector.title')}
          onContentMouseEnter={() => openSubmenu('mode')}
          onContentMouseLeave={scheduleCloseSubmenu}
          trigger={
            <DetailHoverRow
              label={t('sessionModeSelector.title')}
              value={activeMode?.label ?? t('sessionModeSelector.fallbackLabel')}
              highlightWarning={Boolean(
                activeMode && isUnrestrictedMode(activeMode)
              )}
              active={activeSubmenu === 'mode'}
              disabled={disabled}
              onOpen={() => openSubmenu('mode')}
              onScheduleClose={scheduleCloseSubmenu}
            />
          }
        >
          {presentableModes.map((mode) => {
            const active = mode.id === activeModeId;
            const unrestricted = isUnrestrictedMode(mode);
            return (
              <FlyoutOptionItem
                key={mode.id}
                label={mode.label}
                description={mode.description}
                active={active}
                highlightWarning={unrestricted}
                disabled={disabled}
                onClick={() => {
                  onSelectMode(mode.id);
                  closeActiveFlyout();
                }}
              />
            );
          })}
        </HoverSubmenu>
      ) : null}
      {configRows.map((row) =>
        row.toggleValues ? (
          <ToggleRow
            key={row.option.key}
            row={row}
            disabled={disabled}
            onHover={closeActiveFlyout}
            onSelect={onSelectConfigOption!}
          />
        ) : (
          <HoverSubmenu
            key={row.option.key}
            open={activeSubmenu === `option:${row.option.key}`}
            ariaLabel={row.option.label}
            onContentMouseEnter={() => openSubmenu(`option:${row.option.key}`)}
            onContentMouseLeave={scheduleCloseSubmenu}
            trigger={
              <DetailHoverRow
                label={row.option.label}
                value={row.activeLabel}
                active={activeSubmenu === `option:${row.option.key}`}
                disabled={disabled}
                onOpen={() => openSubmenu(`option:${row.option.key}`)}
                onScheduleClose={scheduleCloseSubmenu}
              />
            }
          >
            {renderOptionChoices(row)}
          </HoverSubmenu>
        )
      )}
    </div>
  );

  const preventDismissFromSubmenu = (event: {
    target: EventTarget | null;
    preventDefault: () => void;
  }) => {
    if (
      event.target instanceof Element &&
      event.target.closest('[data-session-settings-submenu]')
    ) {
      event.preventDefault();
    }
  };

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="session-settings-summary"
          disabled={disabled}
          aria-label={triggerLabel}
          title={triggerLabel}
          className={cn(
            'group inline-flex h-8 min-w-0 max-w-[min(29rem,calc(100vw-14rem))] items-center gap-2 rounded-md border-0 bg-transparent px-2.5 text-sm font-medium tracking-[-0.01em] text-foreground transition-colors',
            'hover:bg-muted/60 data-[state=open]:bg-muted/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50',
            'active:scale-[0.98]'
          )}
        >
          {resolvedAgentId ? (
            <AgentIcon
              agent={resolvedAgentId}
              className="h-[18px] w-[18px] shrink-0"
              iconLight={resolvedIconLight}
              iconDark={resolvedIconDark}
              iconSvg={resolvedIconSvg}
            />
          ) : null}
          <span className="truncate">
            {showPersonaOnly && persona
              ? persona.name
              : visibleSummary.length > 0
                ? visibleSummary.map((item, index) => (
                    <span key={item.key}>
                      {index > 0 ? <span aria-hidden="true"> · </span> : null}
                      <span
                        className={cn(
                          fastEnabled &&
                            item.isPrimaryName &&
                            'composer-fast-model-flow'
                        )}
                      >
                        {item.label}
                      </span>
                    </span>
                  ))
                : selectedAgentLabel}
          </span>
          <ChevronDown className="h-4 w-4 shrink-0 text-muted-foreground transition-transform duration-150 group-data-[state=open]:rotate-180" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        side={dropdownSide}
        align={dropdownAlign}
        sideOffset={8}
        onPointerDownOutside={preventDismissFromSubmenu}
        onInteractOutside={preventDismissFromSubmenu}
        onEscapeKeyDown={(event) => {
          if (activeProvider) {
            event.preventDefault();
            clearTimer(providerCloseTimerRef);
            setActiveProvider(null);
            return;
          }
          if (activeSubmenu) {
            event.preventDefault();
            closeActiveFlyout();
            return;
          }
          if (personaConfigOpen) {
            event.preventDefault();
            clearTimer(personaCloseTimerRef);
            setPersonaConfigOpen(false);
          }
        }}
        className={cn(
          'overflow-hidden rounded-lg border border-border/80 bg-popover p-0 text-popover-foreground',
          showAgentRail
            ? 'w-[min(20.5rem,calc(100vw-2rem))]'
            : 'w-[min(18.5rem,calc(100vw-2rem))]'
        )}
      >
        {showPersonaOnly && persona ? (
          <div className="flex max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] flex-col overflow-hidden bg-popover">
            <div className="space-y-0.5 overflow-y-auto p-1.5">
              <PersonaFact
                label={t('sessionSettings.personaName')}
                value={persona.name}
              />
              <PersonaFact
                label={t('sessionSettings.personaAgent')}
                value={
                  <>
                    <AgentIcon
                      agent={persona.agentName}
                      className="h-4 w-4 shrink-0"
                    />
                    <span className="truncate">
                      {getAgentName(persona.agentName)}
                    </span>
                  </>
                }
              />
              {showInstanceRow && activeInstanceOption ? (
                <HoverSubmenu
                  open={activeSubmenu === 'instance'}
                  ariaLabel={t('sessionCreation.instanceLabel', {
                    defaultValue: '实例',
                  })}
                  onContentMouseEnter={() => openSubmenu('instance')}
                  onContentMouseLeave={scheduleCloseSubmenu}
                  trigger={
                    <DetailHoverRow
                      testId="session-settings-instance-trigger"
                      label={t('sessionCreation.instanceLabel', {
                        defaultValue: '实例',
                      })}
                      value={activeInstanceOption.displayName}
                      active={activeSubmenu === 'instance'}
                      disabled={
                        disabled || Boolean(providerInstanceConfig?.disabled)
                      }
                      onOpen={() => openSubmenu('instance')}
                      onScheduleClose={scheduleCloseSubmenu}
                    />
                  }
                >
                  {renderInstanceChoices()}
                </HoverSubmenu>
              ) : null}
              {hasSessionControls ? (
                <>
                  <div className="mx-2 my-1 h-px bg-border/70" />
                  <HoverSubmenu
                    open={personaConfigOpen}
                    ariaLabel={t('sessionSettings.sessionConfig')}
                    contentClassName="w-[min(17rem,calc(100vw-2rem))] p-0"
                    onContentMouseEnter={openPersonaConfigSubmenu}
                    onContentMouseLeave={scheduleClosePersonaConfig}
                    trigger={
                      <DetailHoverRow
                        label={t('sessionSettings.sessionConfig')}
                        value=""
                        active={personaConfigOpen}
                        disabled={disabled}
                        onOpen={openPersonaConfigSubmenu}
                        onScheduleClose={scheduleClosePersonaConfig}
                      />
                    }
                  >
                    {renderSessionControlRows()}
                  </HoverSubmenu>
                </>
              ) : null}
            </div>
          </div>
        ) : showAgentRail && agentRail ? (
          <div
            data-testid="session-settings-layered-shell"
            className="flex min-h-[9.5rem] items-stretch bg-popover"
          >
            <div className="w-11 shrink-0 border-r border-border/70 bg-muted">
              <DragScrollAgentRailContainer>
                <AgentRail
                  profiles={agentRail.profiles}
                  effectiveExecutorProfile={agentRail.effectiveExecutorProfile}
                  onChangeExecutorProfile={(profile) => {
                    closeAllSubmenus();
                    agentRail.onChangeExecutorProfile(profile);
                  }}
                  disabled={disabled}
                  selectableAgents={agentRail.selectableAgents}
                />
              </DragScrollAgentRailContainer>
            </div>
            <div
              data-testid="session-settings-detail-card"
              className="flex max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] min-w-0 flex-1 flex-col overflow-hidden bg-popover"
            >
              <div className="flex items-center justify-between gap-2 border-b border-border/70 px-3 py-2">
                <span className="min-w-0 truncate text-[13px] font-semibold text-foreground">
                  {selectedAgentLabel}
                </span>
                {showInstanceRow && activeInstanceOption ? (
                  <HoverSubmenu
                    open={activeSubmenu === 'instance'}
                    ariaLabel={t('sessionCreation.instanceLabel', {
                      defaultValue: '实例',
                    })}
                    anchorClassName="inline-flex w-auto max-w-[7.5rem] shrink-0"
                    onContentMouseEnter={() => openSubmenu('instance')}
                    onContentMouseLeave={scheduleCloseSubmenu}
                    trigger={
                      <button
                        type="button"
                        aria-haspopup="menu"
                        aria-expanded={activeSubmenu === 'instance'}
                        data-testid="session-settings-instance-trigger"
                        disabled={
                          disabled || Boolean(providerInstanceConfig?.disabled)
                        }
                        onMouseEnter={() => {
                          if (!disabled && !providerInstanceConfig?.disabled) {
                            openSubmenu('instance');
                          }
                        }}
                        onMouseLeave={scheduleCloseSubmenu}
                        onClick={() => {
                          if (!disabled && !providerInstanceConfig?.disabled) {
                            openSubmenu('instance');
                          }
                        }}
                        className={cn(
                          'inline-flex max-w-[7.5rem] shrink-0 items-center gap-0.5 rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50',
                          activeSubmenu === 'instance' && 'bg-accent'
                        )}
                      >
                        <span className="truncate">
                          {activeInstanceOption.displayName}
                        </span>
                        <ChevronRight className="h-3 w-3 shrink-0 text-muted-foreground" />
                      </button>
                    }
                  >
                    {renderInstanceChoices()}
                  </HoverSubmenu>
                ) : null}
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto">
                {hasSessionControls ? (
                  renderSessionControlRows()
                ) : (
                  <div className="px-3 py-2.5 text-xs text-muted-foreground">
                    {controlsLoading
                      ? t('sessionCreation.controlsLoading')
                      : t('sessionSettings.defaultConfig')}
                  </div>
                )}
              </div>
            </div>
          </div>
        ) : (
          <div className="flex max-h-[min(20rem,var(--radix-popover-content-available-height,20rem))] flex-col overflow-hidden bg-popover">
            <div className="border-b border-border/70 px-3 py-2 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">
              {t('sessionSettings.title')}
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto">
              {showInstanceRow && activeInstanceOption ? (
                <div className="border-b border-border/70 p-1.5">
                  <HoverSubmenu
                    open={activeSubmenu === 'instance'}
                    ariaLabel={t('sessionCreation.instanceLabel', {
                      defaultValue: '实例',
                    })}
                    onContentMouseEnter={() => openSubmenu('instance')}
                    onContentMouseLeave={scheduleCloseSubmenu}
                    trigger={
                      <DetailHoverRow
                        testId="session-settings-instance-trigger"
                        label={t('sessionCreation.instanceLabel', {
                          defaultValue: '实例',
                        })}
                        value={activeInstanceOption.displayName}
                        active={activeSubmenu === 'instance'}
                        disabled={
                          disabled || Boolean(providerInstanceConfig?.disabled)
                        }
                        onOpen={() => openSubmenu('instance')}
                        onScheduleClose={scheduleCloseSubmenu}
                      />
                    }
                  >
                    {renderInstanceChoices()}
                  </HoverSubmenu>
                </div>
              ) : null}
              {hasSessionControls ? renderSessionControlRows() : null}
            </div>
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}

function DragScrollAgentRailContainer({ children }: { children: ReactNode }) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const dragStateRef = useRef<{
    startY: number;
    startScrollTop: number;
    dragged: boolean;
  } | null>(null);
  const suppressClickRef = useRef(false);

  useEffect(() => {
    const handlePointerMove = (event: PointerEvent) => {
      const drag = dragStateRef.current;
      const el = scrollRef.current;
      if (!drag || !el) return;
      const deltaY = event.clientY - drag.startY;
      if (!drag.dragged && Math.abs(deltaY) > AGENT_RAIL_DRAG_THRESHOLD_PX) {
        drag.dragged = true;
      }
      if (drag.dragged) {
        el.scrollTop = drag.startScrollTop - deltaY;
      }
    };

    const handlePointerEnd = () => {
      const drag = dragStateRef.current;
      if (!drag) return;
      if (drag.dragged) {
        suppressClickRef.current = true;
      }
      dragStateRef.current = null;
    };

    window.addEventListener('pointermove', handlePointerMove);
    window.addEventListener('pointerup', handlePointerEnd);
    window.addEventListener('pointercancel', handlePointerEnd);
    return () => {
      window.removeEventListener('pointermove', handlePointerMove);
      window.removeEventListener('pointerup', handlePointerEnd);
      window.removeEventListener('pointercancel', handlePointerEnd);
    };
  }, []);

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const el = scrollRef.current;
    if (!el) return;
    suppressClickRef.current = false;
    dragStateRef.current = {
      startY: event.clientY,
      startScrollTop: el.scrollTop,
      dragged: false,
    };
  };

  const handleClickCapture = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      event.preventDefault();
      event.stopPropagation();
    }
  };

  return (
    <div
      ref={scrollRef}
      data-testid="session-settings-agent-rail"
      data-overlay-scrollbar="off"
      onPointerDown={handlePointerDown}
      onClickCapture={handleClickCapture}
      className="max-h-[min(214px,var(--radix-popover-content-available-height,214px))] select-none overflow-y-auto overflow-x-hidden overscroll-contain px-1 py-1.5 [scrollbar-width:none] [-ms-overflow-style:none] [&::-webkit-scrollbar]:hidden [&::-webkit-scrollbar]:h-0 [&::-webkit-scrollbar]:w-0"
    >
      {children}
    </div>
  );
}

function HoverSubmenu({
  open,
  ariaLabel,
  trigger,
  anchorClassName,
  contentClassName,
  onContentMouseEnter,
  onContentMouseLeave,
  children,
}: {
  open: boolean;
  ariaLabel: string;
  trigger: ReactNode;
  anchorClassName?: string;
  contentClassName?: string;
  onContentMouseEnter: () => void;
  onContentMouseLeave: () => void;
  children: ReactNode;
}) {
  return (
    <Popover open={open}>
      <PopoverAnchor className={cn('block w-full', anchorClassName)}>
        {trigger}
      </PopoverAnchor>
      <PopoverContent
        side="right"
        align="start"
        sideOffset={8}
        collisionPadding={8}
        data-session-settings-submenu="true"
        onOpenAutoFocus={(event) => event.preventDefault()}
        onCloseAutoFocus={(event) => event.preventDefault()}
        onMouseEnter={onContentMouseEnter}
        onMouseLeave={onContentMouseLeave}
        className={cn(SUBMENU_CONTENT_CLASS, contentClassName)}
      >
        <div role="menu" aria-label={ariaLabel} className="space-y-0.5">
          {children}
        </div>
      </PopoverContent>
    </Popover>
  );
}

function PersonaFact({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-3 px-2 py-1.5">
      <span className="shrink-0 text-xs text-muted-foreground">{label}</span>
      <span className="inline-flex max-w-[11rem] items-center gap-1.5 truncate text-[13px] font-medium text-foreground">
        {value}
      </span>
    </div>
  );
}

function DetailHoverRow({
  label,
  value,
  highlightWarning = false,
  active = false,
  disabled,
  testId,
  onOpen,
  onScheduleClose,
}: {
  label: string;
  value: string;
  highlightWarning?: boolean;
  active?: boolean;
  disabled: boolean;
  testId?: string;
  onOpen: () => void;
  onScheduleClose: () => void;
}) {
  return (
    <button
      type="button"
      aria-haspopup="menu"
      aria-expanded={active}
      data-testid={testId}
      disabled={disabled}
      onMouseEnter={() => {
        if (!disabled) onOpen();
      }}
      onMouseLeave={onScheduleClose}
      onClick={() => {
        if (!disabled) onOpen();
      }}
      onKeyDown={(event) => {
        if (event.key === 'ArrowRight' && !disabled) {
          event.preventDefault();
          onOpen();
        }
      }}
      className={cn(OPTION_ROW_CLASS, active && 'bg-accent')}
    >
      <span className="shrink-0 text-xs text-muted-foreground">{label}</span>
      <span className="inline-flex min-w-0 items-center gap-1.5">
        {highlightWarning ? (
          <span
            aria-hidden="true"
            className="h-1.5 w-1.5 shrink-0 rounded-full bg-[hsl(var(--warning))]"
          />
        ) : null}
        {value ? (
          <span className="truncate text-[13px] font-medium text-foreground">
            {value}
          </span>
        ) : null}
        <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
      </span>
    </button>
  );
}

function FlyoutOptionItem({
  label,
  description,
  active,
  highlightWarning = false,
  disabled,
  onMouseEnter,
  onClick,
}: {
  label: string;
  description?: string | null;
  active: boolean;
  highlightWarning?: boolean;
  disabled: boolean;
  onMouseEnter?: () => void;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      title={description ?? undefined}
      onMouseEnter={onMouseEnter}
      onClick={onClick}
      className={cn(OPTION_ROW_CLASS, active && 'bg-accent/55')}
    >
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="inline-flex items-center gap-1.5">
          {highlightWarning ? (
            <span
              aria-hidden="true"
              className="h-1.5 w-1.5 shrink-0 rounded-full bg-[hsl(var(--warning))]"
            />
          ) : null}
          <span
            className={cn(
              'truncate text-[13px] text-foreground',
              active && 'font-medium'
            )}
          >
            {label}
          </span>
        </span>
        {description ? (
          <span className="line-clamp-2 text-[11px] leading-snug text-muted-foreground">
            {description}
          </span>
        ) : null}
      </span>
      {active ? (
        <Check className="h-3.5 w-3.5 shrink-0 text-foreground" />
      ) : null}
    </button>
  );
}

function ToggleRow({
  row,
  onHover,
  onSelect,
  disabled,
}: {
  row: ConfigRow;
  onHover?: () => void;
  onSelect: (key: string, value: string) => void;
  disabled: boolean;
}) {
  const toggleValues = row.toggleValues;
  if (!toggleValues) return null;
  const checked = row.activeValue === toggleValues.on;
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onMouseEnter={onHover}
      onClick={() =>
        onSelect(row.option.key, checked ? toggleValues.off : toggleValues.on)
      }
      className={OPTION_ROW_CLASS}
    >
      <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
        {row.option.label}
      </span>
      <span
        aria-hidden="true"
        className={cn(
          'inline-flex h-4 w-7 shrink-0 items-center rounded-full border p-0.5 transition-colors',
          checked
            ? 'border-[var(--switch-checked-border)] bg-[var(--switch-checked-track)]'
            : 'border-border bg-[var(--surface-control)]'
        )}
      >
        <span
          className={cn(
            'block h-3 w-3 rounded-full shadow-[var(--shadow-switch-thumb)] transition-transform',
            checked
              ? 'translate-x-3 bg-[var(--switch-checked-thumb)]'
              : 'translate-x-0 bg-background'
          )}
        />
      </span>
    </button>
  );
}
