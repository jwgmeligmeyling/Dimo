import { useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import {
  ChevronRight,
  Plug,
  Puzzle,
  RotateCw,
  Settings2,
  Terminal,
  Unplug,
} from 'lucide-react';

import { BUILTIN_CONNECTOR_CATALOG } from '@/components/connectors/connectorCatalog';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { Switch } from '@/components/ui/switch';
import { useUserSystem } from '@/components/ConfigProvider';
import { mcpMarketApi, type LocalMcpServer } from '@/lib/api';
import { openSettingsSurface } from '@/lib/api/settingsWindow';
import { HOST_MULTI_AGENT_ID, createPluginControlApi } from '@/lib/api/plugins';
import type {
  PluginCliCatalog,
  PluginMcpPluginStatus,
  PluginMcpStatusReport,
} from '@/lib/api/plugins';
import { getInvokeErrorMessage } from '@/lib/errors';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { useWindowVisible } from '@/stores/windowFocusStore';
import type { Config } from 'shared/types';
import {
  officialPluginName,
  officialPluginSummary,
} from '@/pages/plugins/officialPlugins';
import { pluginCatalogQueryKey } from '@/pages/plugins/pluginQueries';

export type McpExposureMode = 'auto' | 'full' | 'deferred_proxy';

export type AgentToolingMode =
  | 'hybrid_cli_first'
  | 'mcp_legacy'
  | 'cli_only_internal';

type ConfigWithToolingModes = Config & {
  mcp_exposure_mode?: McpExposureMode;
  agent_tooling_mode?: AgentToolingMode;
};

const MCP_EXPOSURE_OPTIONS: ReadonlyArray<{
  value: McpExposureMode;
  labelKey:
    | 'mcp.exposureMode.auto'
    | 'mcp.exposureMode.compact'
    | 'mcp.exposureMode.full';
}> = [
  { value: 'auto', labelKey: 'mcp.exposureMode.auto' },
  { value: 'deferred_proxy', labelKey: 'mcp.exposureMode.compact' },
  { value: 'full', labelKey: 'mcp.exposureMode.full' },
];

const AGENT_TOOLING_OPTIONS: ReadonlyArray<{
  value: 'hybrid_cli_first' | 'mcp_legacy';
  labelKey: 'mcp.toolingMode.cliFirst' | 'mcp.toolingMode.mcpLegacy';
}> = [
  { value: 'hybrid_cli_first', labelKey: 'mcp.toolingMode.cliFirst' },
  { value: 'mcp_legacy', labelKey: 'mcp.toolingMode.mcpLegacy' },
];

function isMcpExposureMode(value: unknown): value is McpExposureMode {
  return value === 'auto' || value === 'full' || value === 'deferred_proxy';
}

function readMcpExposureMode(
  config: ConfigWithToolingModes | null | undefined
): McpExposureMode {
  return isMcpExposureMode(config?.mcp_exposure_mode)
    ? config.mcp_exposure_mode
    : 'auto';
}

function createMcpExposureModePatch(mode: McpExposureMode): Partial<Config> {
  const patch: Partial<ConfigWithToolingModes> = {
    mcp_exposure_mode: mode,
  };
  return patch;
}

function isAgentToolingMode(value: unknown): value is AgentToolingMode {
  return (
    value === 'hybrid_cli_first' ||
    value === 'mcp_legacy' ||
    value === 'cli_only_internal'
  );
}

function readAgentToolingMode(
  config: ConfigWithToolingModes | null | undefined
): AgentToolingMode {
  return isAgentToolingMode(config?.agent_tooling_mode)
    ? config.agent_tooling_mode
    : 'hybrid_cli_first';
}

function createAgentToolingModePatch(mode: AgentToolingMode): Partial<Config> {
  const patch: Partial<ConfigWithToolingModes> = {
    agent_tooling_mode: mode,
  };
  return patch;
}

const POLL_MS = 60_000;
export const pluginMcpStatusQueryKey = ['plugin-mcp-status'] as const;
export const pluginCliCatalogQueryKey = ['plugin-cli-catalog'] as const;
export const localMcpServersQueryKey = ['local-mcp-servers'] as const;
export const LOCAL_MCP_SERVERS_CHANGED_EVENT = 'dimo:local-mcp-servers-changed';

export function notifyLocalMcpServersChanged() {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(LOCAL_MCP_SERVERS_CHANGED_EVENT));
  }
}

const INTERNAL_MCP_SERVER_IDS = new Set([
  'Dimo-superagent-mcp',
  'dimo-superagent-mcp',
  'dimo-delegation-mcp',
  'dimo-session-mcp',
  'dimo-workflow-mcp',
  'VibeX-superagent-mcp',
  'vibex-superagent-mcp',
  'vibex-delegation-mcp',
  'vibex-session-mcp',
  'vibex-workflow-mcp',
]);

const EMPTY_REPORT: PluginMcpStatusReport = {
  state: 'empty',
  listening: false,
  plugins: [],
};

function connectionDot(connection: PluginMcpPluginStatus['connection']) {
  switch (connection) {
    case 'running':
      return 'bg-[hsl(var(--success))]';
    case 'unavailable':
      return 'bg-destructive';
    case 'stopped':
      return 'bg-warning';
    default:
      return 'bg-muted-foreground/40';
  }
}

function connectionLabelKey(connection: PluginMcpPluginStatus['connection']) {
  switch (connection) {
    case 'running':
      return 'mcp.state.running';
    case 'disabled':
      return 'mcp.state.stopped';
    case 'unavailable':
      return 'mcp.state.unavailable';
    default:
      return 'mcp.connection.stopped';
  }
}

function pluginDisplayName(
  plugin: PluginMcpPluginStatus,
  t: (key: string) => string,
  tSettings: ReturnType<typeof useTranslation<'settings'>>['t']
) {
  if (plugin.pluginId === HOST_MULTI_AGENT_ID) {
    return t('mcp.hostCollaboration');
  }
  return officialPluginName(plugin.pluginId, plugin.name, tSettings);
}

function localServerDisplayName(server: LocalMcpServer): string {
  const lower = server.id.toLowerCase();
  const matched = BUILTIN_CONNECTOR_CATALOG.find(
    (entry) =>
      entry.id.toLowerCase() === lower || entry.serverId.toLowerCase() === lower
  );
  return matched?.name ?? server.id;
}

function localServerSpecSummary(server: LocalMcpServer): string {
  const spec = server.spec ?? {};
  const type = typeof spec.type === 'string' ? spec.type : 'stdio';
  if (type === 'http' || type === 'sse') {
    return typeof spec.url === 'string' ? spec.url : type;
  }
  const command = typeof spec.command === 'string' ? spec.command : '';
  const args = Array.isArray(spec.args)
    ? spec.args.filter((item): item is string => typeof item === 'string')
    : [];
  return [command, ...args].filter(Boolean).join(' ') || type;
}

export function StatusBarMcp() {
  const { t } = useTranslation('statusbar');
  const { t: tSettings } = useTranslation('settings');
  const navigate = useNavigate();
  const transport = useBackendTransport();
  const { config, updateAndSaveConfig } = useUserSystem();
  const api = useMemo(() => createPluginControlApi(transport), [transport]);
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [descriptionOpen, setDescriptionOpen] = useState<string | null>(null);
  const [pending, setPending] = useState<Record<string, boolean>>({});
  const [pendingExposureMode, setPendingExposureMode] =
    useState<McpExposureMode | null>(null);
  const [pendingToolingMode, setPendingToolingMode] =
    useState<AgentToolingMode | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  const exposureMode = pendingExposureMode ?? readMcpExposureMode(config);
  const windowVisible = useWindowVisible();
  const toolingMode = pendingToolingMode ?? readAgentToolingMode(config);
  const isCliFirst = toolingMode !== 'mcp_legacy';

  const query = useQuery({
    queryKey: pluginMcpStatusQueryKey,
    queryFn: () => api.mcpStatus(),
    refetchInterval: windowVisible ? POLL_MS : false,
    refetchOnWindowFocus: true,
    meta: { suppressGlobalError: true },
  });

  const localQuery = useQuery({
    queryKey: localMcpServersQueryKey,
    queryFn: async () => {
      try {
        return (await mcpMarketApi.scanLocal()) ?? [];
      } catch {
        return [];
      }
    },
    refetchInterval: windowVisible ? POLL_MS : false,
    refetchOnWindowFocus: true,
    meta: { suppressGlobalError: true },
  });

  const cliCatalogQuery = useQuery<PluginCliCatalog>({
    queryKey: pluginCliCatalogQueryKey,
    queryFn: async () => {
      if (typeof api.cliCatalog !== 'function') {
        return { canonicalEntries: [], namespaces: {}, conflicts: [] };
      }
      try {
        const res = await api.cliCatalog();
        return {
          canonicalEntries: res?.canonicalEntries ?? [],
          namespaces: res?.namespaces ?? {},
          conflicts: res?.conflicts ?? [],
        };
      } catch {
        return { canonicalEntries: [], namespaces: {}, conflicts: [] };
      }
    },
    refetchInterval: windowVisible ? POLL_MS : false,
    refetchOnWindowFocus: true,
    meta: { suppressGlobalError: true },
  });

  useEffect(() => {
    const handleLocalChanged = () => {
      void queryClient.invalidateQueries({ queryKey: localMcpServersQueryKey });
    };
    window.addEventListener(
      LOCAL_MCP_SERVERS_CHANGED_EVENT,
      handleLocalChanged
    );
    return () => {
      window.removeEventListener(
        LOCAL_MCP_SERVERS_CHANGED_EVENT,
        handleLocalChanged
      );
    };
  }, [queryClient]);

  const report = query.data ?? EMPTY_REPORT;
  const connectedLocalServers = useMemo(() => {
    const pluginServerIds = new Set(
      report.plugins.flatMap((plugin) =>
        plugin.servers.map((server) => server.id.toLowerCase())
      )
    );
    return (localQuery.data ?? []).filter((server) => {
      const lower = server.id.toLowerCase();
      if (INTERNAL_MCP_SERVER_IDS.has(lower)) return false;
      if (pluginServerIds.has(lower)) return false;
      if (lower.startsWith('dimo-plugin-')) return false;
      return true;
    });
  }, [localQuery.data, report.plugins]);

  const rawState = query.isError ? 'unknown' : report.state;
  const state =
    rawState === 'empty' && connectedLocalServers.length > 0
      ? 'running'
      : rawState;
  const down = state === 'stopped' || state === 'unavailable';
  const TriggerIcon = down ? Unplug : Plug;

  const handleToggle = async (
    plugin: PluginMcpPluginStatus,
    enabled: boolean
  ) => {
    setActionError(null);
    setPending((current) => ({ ...current, [plugin.pluginId]: enabled }));
    try {
      if (plugin.pluginId === HOST_MULTI_AGENT_ID) {
        const saved = await updateAndSaveConfig({
          multi_agent_enabled: enabled,
        });
        if (!saved) {
          throw new Error(t('mcp.saveFailed'));
        }
      } else {
        await api.setEnabled(plugin.pluginId, enabled);
      }
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: pluginMcpStatusQueryKey }),
        queryClient.invalidateQueries({ queryKey: pluginCliCatalogQueryKey }),
        queryClient.invalidateQueries({ queryKey: pluginCatalogQueryKey }),
      ]);
    } catch (error) {
      setActionError(
        t('mcp.actionFailed', { message: getInvokeErrorMessage(error) })
      );
    } finally {
      setPending((current) => {
        const next = { ...current };
        delete next[plugin.pluginId];
        return next;
      });
    }
  };

  const handleDisconnectLocal = async (server: LocalMcpServer) => {
    const pendingKey = `local:${server.id}`;
    setActionError(null);
    setPending((current) => ({ ...current, [pendingKey]: false }));
    try {
      await mcpMarketApi.uninstall(server.id);
      notifyLocalMcpServersChanged();
      await queryClient.invalidateQueries({
        queryKey: localMcpServersQueryKey,
      });
    } catch (error) {
      setActionError(
        t('mcp.actionFailed', { message: getInvokeErrorMessage(error) })
      );
    } finally {
      setPending((current) => {
        const next = { ...current };
        delete next[pendingKey];
        return next;
      });
    }
  };

  const handleExposureModeChange = async (mode: McpExposureMode) => {
    if (mode === exposureMode || pendingExposureMode !== null) {
      return;
    }
    setActionError(null);
    setPendingExposureMode(mode);
    try {
      const saved = await updateAndSaveConfig(createMcpExposureModePatch(mode));
      if (!saved) {
        throw new Error(t('mcp.saveFailed'));
      }
    } catch (error) {
      setActionError(
        t('mcp.actionFailed', { message: getInvokeErrorMessage(error) })
      );
    } finally {
      setPendingExposureMode(null);
    }
  };

  const handleToolingModeChange = async (mode: AgentToolingMode) => {
    if (mode === toolingMode || pendingToolingMode !== null) {
      return;
    }
    setActionError(null);
    setPendingToolingMode(mode);
    try {
      const saved = await updateAndSaveConfig(
        createAgentToolingModePatch(mode)
      );
      if (!saved) {
        throw new Error(t('mcp.saveFailed'));
      }
    } catch (error) {
      setActionError(
        t('mcp.actionFailed', { message: getInvokeErrorMessage(error) })
      );
    } finally {
      setPendingToolingMode(null);
    }
  };

  const cliEntries = cliCatalogQuery.data?.canonicalEntries ?? [];
  const cliNamespaces = cliCatalogQuery.data?.namespaces ?? {};
  const isFetchingAny =
    query.isFetching || localQuery.isFetching || cliCatalogQuery.isFetching;
  const hasMcpItems =
    report.plugins.length > 0 || connectedLocalServers.length > 0;
  const hasAnyItems = hasMcpItems || cliEntries.length > 0;
  const totalTools = useMemo(
    () =>
      report.plugins.reduce(
        (sum, plugin) =>
          sum +
          plugin.servers.reduce(
            (serverSum, server) => serverSum + server.tools.length,
            0
          ),
        0
      ) +
      connectedLocalServers.reduce(
        (sum, server) => sum + (server.tools?.length ?? 0),
        0
      ),
    [connectedLocalServers, report.plugins]
  );

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (next) {
          void query.refetch();
          void localQuery.refetch();
          void cliCatalogQuery.refetch();
        }
      }}
    >
      <PopoverTrigger asChild>
        <button
          type="button"
          title={t('mcp.title')}
          aria-label={`${t('mcp.title')} — ${t(`mcp.state.${state}`)}`}
          className="inline-flex h-4 items-center justify-center rounded-sm text-secondary-foreground opacity-80 transition-opacity hover:opacity-100"
        >
          <TriggerIcon className="h-3 w-3" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        side="top"
        sideOffset={6}
        data-total-tools={totalTools}
        className="flex w-[22.5rem] max-h-[min(32rem,calc(100vh-3.5rem))] flex-col gap-2.5 overflow-hidden border border-border bg-background p-3 shadow-md backdrop-blur-none"
      >
        <div className="flex items-center justify-between gap-2">
          <div className="min-w-0 text-[0.8125rem] font-semibold tracking-[-0.01em] text-foreground">
            {t('mcp.title')}
          </div>
          <button
            type="button"
            title={t('mcp.refresh')}
            aria-label={t('mcp.refresh')}
            className="rounded-sm p-1 text-muted-foreground transition-colors hover:bg-accent/70 hover:text-foreground"
            onClick={() => {
              void query.refetch();
              void localQuery.refetch();
              void cliCatalogQuery.refetch();
            }}
          >
            <RotateCw
              className={cn('h-3.5 w-3.5', isFetchingAny && 'animate-spin')}
            />
          </button>
        </div>
        <div className="flex flex-col gap-1.5 rounded-lg border border-border bg-[var(--surface-control)] px-2 py-1.5">
          <div className="flex items-center justify-between gap-2">
            <span className="inline-flex min-w-0 items-center gap-1.5 text-xs font-medium text-muted-foreground">
              <Terminal className="h-3 w-3 shrink-0" />
              <span className="truncate">{t('mcp.toolingMode.label')}</span>
            </span>
            <div
              role="radiogroup"
              aria-label={t('mcp.toolingMode.label')}
              data-testid="agent-tooling-mode-selector"
              className="inline-flex shrink-0 items-center gap-0.5 rounded-md bg-background/70 p-0.5"
            >
              {AGENT_TOOLING_OPTIONS.map((option) => {
                const selected =
                  option.value === 'hybrid_cli_first'
                    ? isCliFirst
                    : toolingMode === 'mcp_legacy';
                return (
                  <button
                    key={option.value}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    disabled={pendingToolingMode !== null}
                    onClick={() => void handleToolingModeChange(option.value)}
                    className={cn(
                      'rounded-sm px-2 py-0.5 text-[11px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                      selected
                        ? 'bg-[var(--surface-raised-control)] text-foreground shadow-sm'
                        : 'text-muted-foreground hover:text-foreground'
                    )}
                  >
                    {t(option.labelKey)}
                  </button>
                );
              })}
            </div>
          </div>
          <div
            data-testid="host-cli-status"
            className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground"
          >
            <span className="font-mono text-[10px] text-foreground">
              {t('mcp.hostCli.label')}
            </span>
            <span className="inline-flex items-center gap-1">
              <span
                aria-hidden="true"
                className={cn(
                  'size-1.5 rounded-full',
                  isCliFirst
                    ? 'bg-[hsl(var(--success))]'
                    : 'bg-muted-foreground/40'
                )}
              />
              {isCliFirst
                ? toolingMode === 'cli_only_internal'
                  ? t('mcp.hostCli.cliOnly')
                  : t('mcp.hostCli.ready')
                : t('mcp.hostCli.mcpFallback')}
            </span>
          </div>
        </div>
        <div className="flex items-center justify-between gap-2 rounded-lg border border-border bg-[var(--surface-control)] px-2 py-1.5">
          <span className="text-xs font-medium text-muted-foreground">
            {t('mcp.exposureMode.label')}
          </span>
          <div
            role="radiogroup"
            aria-label={t('mcp.exposureMode.label')}
            data-testid="mcp-exposure-mode-selector"
            className="inline-flex items-center gap-0.5 rounded-md bg-background/70 p-0.5"
          >
            {MCP_EXPOSURE_OPTIONS.map((option) => {
              const selected = exposureMode === option.value;
              return (
                <button
                  key={option.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={pendingExposureMode !== null}
                  onClick={() => void handleExposureModeChange(option.value)}
                  className={cn(
                    'rounded-sm px-2 py-0.5 text-[11px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                    selected
                      ? 'bg-[var(--surface-raised-control)] text-foreground shadow-sm'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  {t(option.labelKey)}
                </button>
              );
            })}
          </div>
        </div>
        {cliEntries.length > 0 ? (
          <div
            data-testid="plugin-cli-extensions-section"
            className="flex flex-col gap-1 rounded-lg border border-border bg-background"
          >
            <div className="flex items-center justify-between gap-2 border-b border-border bg-[var(--surface-control)] px-2 py-1 text-[11px] font-medium text-muted-foreground">
              <span className="inline-flex items-center gap-1.5">
                <Terminal className="h-3 w-3 shrink-0" />
                <span>{t('mcp.pluginCli.title')}</span>
              </span>
              <span className="font-mono text-[10px] text-foreground">
                {cliEntries.length}
              </span>
            </div>
            <div className="max-h-36 overflow-y-auto overflow-x-hidden">
              {cliEntries.map((entry, index) => {
                const itemKey = `cli:${entry.canonicalKey}`;
                const isOpen = expanded === itemKey;
                const resolution = cliNamespaces[entry.namespace];
                const isConflict = resolution?.status === 'conflict';
                const isPinned =
                  resolution?.status === 'pinned' &&
                  resolution.canonicalKey === entry.canonicalKey;
                return (
                  <div
                    key={itemKey}
                    className={cn(index > 0 && 'border-t border-border')}
                  >
                    <button
                      type="button"
                      aria-expanded={isOpen}
                      aria-label={`dimo x ${entry.namespace}`}
                      className="flex w-full items-center gap-2 px-2 py-1.5 text-left transition-colors hover:bg-accent/40"
                      onClick={() =>
                        setExpanded((current) =>
                          current === itemKey ? null : itemKey
                        )
                      }
                    >
                      <span className="min-w-0 flex-1">
                        <span className="flex items-center gap-1.5">
                          <span className="truncate font-mono text-[0.75rem] font-medium text-foreground">
                            dimo x {entry.namespace}
                          </span>
                          {isConflict ? (
                            <span
                              data-testid={`plugin-cli-conflict-${entry.namespace}`}
                              className="shrink-0 rounded-full border border-destructive/40 bg-destructive/10 px-1.5 py-0.2 text-[10px] font-medium text-destructive"
                            >
                              {t('mcp.pluginCli.conflict')}
                            </span>
                          ) : isPinned ? (
                            <span className="shrink-0 rounded-full border border-border bg-muted/50 px-1.5 py-0.2 text-[10px] text-muted-foreground">
                              {t('mcp.pluginCli.pinned')}
                            </span>
                          ) : null}
                        </span>
                        <span className="mt-0.5 flex items-center gap-1.5 text-[11px] text-muted-foreground">
                          <span className="truncate font-mono text-[10px]">
                            {entry.canonicalKey}
                          </span>
                          <span className="shrink-0">
                            {t('mcp.pluginCli.commandCount', {
                              count: entry.commands.length,
                            })}
                          </span>
                        </span>
                      </span>
                      <ChevronRight
                        className={cn(
                          'h-3.5 w-3.5 shrink-0 text-muted-foreground transition-transform',
                          isOpen && 'rotate-90'
                        )}
                      />
                    </button>
                    {isOpen ? (
                      <div className="space-y-1 border-t border-border bg-background px-2 py-1.5">
                        {isConflict ? (
                          <div className="rounded-md border border-destructive/30 bg-destructive/5 px-2 py-1 font-mono text-[10px] text-destructive">
                            {t('mcp.pluginCli.useCanonical', {
                              canonicalKey: entry.canonicalKey,
                            })}
                          </div>
                        ) : null}
                        <div className="max-h-36 space-y-1 overflow-y-auto overscroll-contain">
                          {entry.commands.map((cmd) => (
                            <div
                              key={`${entry.canonicalKey}:${cmd.name}`}
                              className="flex items-center gap-2 px-1 py-0.5"
                            >
                              <span className="shrink-0 rounded-full border border-border bg-background px-1.5 py-0.5 font-mono text-[10px] text-foreground">
                                {cmd.name}
                              </span>
                              <span className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">
                                {cmd.summary}
                              </span>
                            </div>
                          ))}
                        </div>
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          </div>
        ) : null}
        {query.isError ? (
          <p className="text-[0.75rem] text-destructive">
            {t('mcp.loadFailed', {
              message: getInvokeErrorMessage(query.error),
            })}
          </p>
        ) : null}

        {query.isError ? null : !hasAnyItems ? (
          <p className="text-[0.75rem] text-muted-foreground">
            {t('mcp.hint.empty')}
          </p>
        ) : !hasMcpItems ? null : (
          <div className="min-h-0 overflow-y-auto overflow-x-hidden rounded-lg border border-border bg-background">
            {report.plugins.map((plugin, index) => {
              const isOpen = expanded === plugin.pluginId;
              const toolCount = plugin.servers.reduce(
                (sum, server) => sum + server.tools.length,
                0
              );
              const checked = pending[plugin.pluginId] ?? plugin.enabled;
              const name = pluginDisplayName(plugin, t, tSettings);
              const description =
                plugin.pluginId === HOST_MULTI_AGENT_ID
                  ? t('mcp.hostCollaborationDescription')
                  : plugin.description
                    ? officialPluginSummary(
                        plugin.pluginId,
                        plugin.description,
                        tSettings
                      )
                    : plugin.description;
              return (
                <div
                  key={plugin.pluginId}
                  className={cn(index > 0 && 'border-t border-border')}
                >
                  <div className="flex items-center gap-2 px-2 py-1.5">
                    <button
                      type="button"
                      aria-expanded={isOpen}
                      aria-label={name}
                      className="flex min-w-0 flex-1 items-center gap-2 text-left"
                      onClick={() => {
                        setExpanded((current) =>
                          current === plugin.pluginId ? null : plugin.pluginId
                        );
                        setDescriptionOpen((current) =>
                          current === plugin.pluginId ? null : current
                        );
                      }}
                    >
                      <span className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-primary/10 text-primary">
                        <Puzzle className="size-3.5" />
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-[0.75rem] font-medium text-foreground">
                          {name}
                        </span>
                        <span className="mt-0.5 flex items-center gap-1.5 text-xs text-muted-foreground">
                          <span>
                            {t('mcp.mcpCount', { count: plugin.mcpCount })}
                          </span>
                          <span
                            className="inline-flex items-center gap-1"
                            data-testid={`mcp-plugin-status-${plugin.pluginId}`}
                          >
                            <span
                              aria-hidden="true"
                              className={cn(
                                'size-1.5 rounded-full',
                                connectionDot(plugin.connection)
                              )}
                            />
                            {t(connectionLabelKey(plugin.connection))}
                          </span>
                        </span>
                      </span>
                      <ChevronRight
                        className={cn(
                          'h-3.5 w-3.5 shrink-0 text-muted-foreground transition-transform',
                          isOpen && 'rotate-90'
                        )}
                      />
                    </button>
                    <Switch
                      checked={checked}
                      disabled={
                        !plugin.enableSupported || plugin.pluginId in pending
                      }
                      aria-label={name}
                      onCheckedChange={(next) => {
                        void handleToggle(plugin, next);
                      }}
                    />
                  </div>
                  {isOpen ? (
                    <div className="space-y-1.5 border-t border-border bg-background px-2 py-1.5">
                      {description ? (
                        <div>
                          <button
                            type="button"
                            className="text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
                            aria-expanded={descriptionOpen === plugin.pluginId}
                            onClick={() =>
                              setDescriptionOpen((current) =>
                                current === plugin.pluginId
                                  ? null
                                  : plugin.pluginId
                              )
                            }
                          >
                            {t('mcp.viewDescription')}
                          </button>
                          {descriptionOpen === plugin.pluginId ? (
                            <div className="mt-1 rounded-md border border-border bg-background px-2 py-1.5 text-xs leading-4 text-muted-foreground">
                              {description}
                            </div>
                          ) : null}
                        </div>
                      ) : null}
                      {toolCount === 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {t('mcp.noTools')}
                        </p>
                      ) : (
                        <div
                          data-testid="mcp-plugin-tools"
                          className="max-h-64 space-y-1.5 overflow-y-auto overscroll-contain"
                        >
                          {plugin.servers.flatMap((server) =>
                            server.tools.map((tool) => (
                              <div
                                key={`${server.id}:${tool.name}`}
                                className="flex items-center gap-2 px-1 py-1"
                              >
                                <div className="min-w-0 flex-1 truncate text-[0.75rem] text-foreground">
                                  {t(`mcp.tools.${tool.name}`, {
                                    defaultValue: tool.name,
                                  })}
                                </div>
                                <span className="max-w-[9.5rem] shrink-0 truncate rounded-full border border-border bg-background px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                                  {tool.name}
                                </span>
                              </div>
                            ))
                          )}
                        </div>
                      )}
                    </div>
                  ) : null}
                </div>
              );
            })}
            {connectedLocalServers.map((server, index) => {
              const itemKey = `local:${server.id}`;
              const isOpen = expanded === itemKey;
              const name = localServerDisplayName(server);
              const checked = pending[itemKey] ?? true;
              const summary = localServerSpecSummary(server);
              const tools = server.tools ?? [];
              const hasTopBorder = report.plugins.length > 0 || index > 0;
              return (
                <div
                  key={itemKey}
                  className={cn(hasTopBorder && 'border-t border-border')}
                >
                  <div className="flex items-center gap-2 px-2 py-1.5">
                    <button
                      type="button"
                      aria-expanded={isOpen}
                      aria-label={name}
                      className="flex min-w-0 flex-1 items-center gap-2 text-left"
                      onClick={() => {
                        setExpanded((current) =>
                          current === itemKey ? null : itemKey
                        );
                      }}
                    >
                      <span className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-primary/10 text-primary">
                        <Plug className="size-3.5" />
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-[0.75rem] font-medium text-foreground">
                          {name}
                        </span>
                        <span className="mt-0.5 flex items-center gap-1.5 text-xs text-muted-foreground">
                          <span>{t('mcp.mcpCount', { count: 1 })}</span>
                          {tools.length > 0 ? (
                            <span>
                              {t('mcp.toolCount', { count: tools.length })}
                            </span>
                          ) : null}
                          <span
                            className="inline-flex items-center gap-1"
                            data-testid={`mcp-local-status-${server.id}`}
                          >
                            <span
                              aria-hidden="true"
                              className="size-1.5 rounded-full bg-[hsl(var(--success))]"
                            />
                            {t('mcp.state.running')}
                          </span>
                        </span>
                      </span>
                      <ChevronRight
                        className={cn(
                          'h-3.5 w-3.5 shrink-0 text-muted-foreground transition-transform',
                          isOpen && 'rotate-90'
                        )}
                      />
                    </button>
                    <Switch
                      checked={checked}
                      disabled={itemKey in pending}
                      aria-label={name}
                      onCheckedChange={(next) => {
                        if (!next) {
                          void handleDisconnectLocal(server);
                        }
                      }}
                    />
                  </div>
                  {isOpen ? (
                    <div className="space-y-1.5 border-t border-border bg-background px-2 py-1.5">
                      {tools.length > 0 ? (
                        <div
                          data-testid="mcp-plugin-tools"
                          className="max-h-64 space-y-1.5 overflow-y-auto overscroll-contain"
                        >
                          {tools.map((toolName) => (
                            <div
                              key={`${server.id}:${toolName}`}
                              className="flex items-center gap-2 px-1 py-1"
                            >
                              <div className="min-w-0 flex-1 truncate text-[0.75rem] text-foreground">
                                {t(`mcp.tools.${toolName}`, {
                                  defaultValue: toolName,
                                })}
                              </div>
                              <span className="max-w-[9.5rem] shrink-0 truncate rounded-full border border-border bg-background px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                                {toolName}
                              </span>
                            </div>
                          ))}
                        </div>
                      ) : (
                        <div className="rounded-md border border-border bg-muted/30 px-2 py-1 font-mono text-[11px] break-all text-muted-foreground">
                          {summary}
                        </div>
                      )}
                      <button
                        type="button"
                        className="text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
                        onClick={() => {
                          setOpen(false);
                          openSettingsSurface(navigate, '/settings/mcp');
                        }}
                      >
                        {t('mcp.manageConnector', {
                          defaultValue: '管理连接器配置',
                        })}
                      </button>
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        )}

        {actionError ? (
          <p className="mt-2 text-[0.75rem] text-destructive">{actionError}</p>
        ) : null}

        {report.plugins.length > 0 &&
        !report.listening &&
        report.state !== 'unavailable' ? (
          <button
            type="button"
            className="mt-3 inline-flex h-8 w-full items-center justify-center gap-1.5 rounded-xl bg-primary text-[0.75rem] font-medium text-primary-foreground transition-opacity hover:opacity-90 disabled:opacity-50"
            disabled={starting}
            onClick={() => {
              setStarting(true);
              setActionError(null);
              void api
                .ensureMcpRunning()
                .then(() =>
                  queryClient.invalidateQueries({
                    queryKey: pluginMcpStatusQueryKey,
                  })
                )
                .catch((error) => {
                  setActionError(
                    t('mcp.actionFailed', {
                      message: getInvokeErrorMessage(error),
                    })
                  );
                })
                .finally(() => setStarting(false));
            }}
          >
            <Plug className="h-3.5 w-3.5" />
            {starting ? t('mcp.starting') : t('mcp.startService')}
          </button>
        ) : null}

        <button
          type="button"
          className="mt-3 inline-flex h-8 w-full items-center justify-center gap-1.5 rounded-xl border border-border bg-[var(--surface-control)] text-[0.75rem] font-medium text-foreground transition-colors hover:bg-accent/70"
          onClick={() => {
            setOpen(false);
            openSettingsSurface(navigate, '/plugins');
          }}
        >
          <Settings2 className="h-3.5 w-3.5" />
          {t('mcp.openPlugins')}
        </button>
      </PopoverContent>
    </Popover>
  );
}
