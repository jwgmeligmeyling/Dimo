import {
  CoreFoundationInventoryView,
  MarketplacePluginDetailPage,
  PluginDetailPage,
} from './ProductPluginDetails';
import { getDesktopShell } from '@/lib/desktopShell';
import { pickHostDirectory, pickHostFile } from '@/lib/hostFs';
import { AlertTriangle, Loader2, Puzzle, Search } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate, useSearchParams } from 'react-router-dom';

import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Switch } from '@/components/ui/switch';
import { toast } from '@/components/ui/toast';
import {
  clearPluginCrashState,
  getPluginQuarantineReason,
  isPluginQuarantined,
} from '@/components/plugins/PluginBoundary';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { syncMonorepoPluginRuntime } from '@/features/plugins/monorepoPluginBootstrap';
import {
  createPluginControlApi,
  type CatalogListing,
  type CatalogPage,
  type PluginControlItem,
  type PluginImportPreview,
} from '@/lib/api/plugins';
import { useBackendCapabilities, useBackendTransport } from '@/lib/transport';
import {
  OFFICIAL_MARKETPLACE_WEB_URL,
  PluginCatalogActions,
  PluginCatalogLoading,
  PluginDropOverlay,
} from './PluginCatalogControls';
import { usePluginUpdates } from '@/hooks/usePluginUpdates';
import {
  PluginUpdateDialog,
  usePluginUpdateConfirmation,
} from './PluginUpdateDialog';
import { PluginInstallTrustDialog } from './PluginInstallTrustDialog';
import {
  PluginInstallProgressBar,
  usePluginInstallProgress,
} from './PluginInstallProgress';
import {
  PluginCatalogModeTabs,
  PluginMarketplaceList,
  type PluginCatalogMode,
} from './PluginMarketplace';
import { findInstalledPluginForListing } from './marketplaceListing';
import { PluginProductIcon } from './OfficialPluginIcon';
import { PluginRowMetaColumns } from './PluginAttributeBadges';
import {
  PLUGIN_CATEGORY_ORDER,
  officialListingName,
  officialPluginName,
  officialPluginSummary,
  pluginCanUninstall,
  pluginCategoryLabel,
  resolvePluginCategory,
  type PluginCategoryKey,
} from './officialPlugins';
import { errorMessage, useProductPluginCatalog } from './pluginQueries';
import { EmptyState } from '@/components/ui/empty-state';

export function usePluginControl() {
  const transport = useBackendTransport();
  const api = useMemo(() => createPluginControlApi(transport), [transport]);
  const catalog = useProductPluginCatalog(api);
  return { api, ...catalog };
}

export function resolvePluginQuarantine(plugin: PluginControlItem): {
  quarantined: boolean;
  reason: string | null;
} {
  const localQuarantined = isPluginQuarantined(plugin.id);
  const localReason = getPluginQuarantineReason(plugin.id);
  const quarantined = Boolean(
    plugin.quarantined || plugin.quarantineReason || localQuarantined
  );
  const reason =
    plugin.quarantineReason ??
    localReason ??
    (quarantined ? (plugin.warnings?.[0]?.message ?? null) : null);
  return { quarantined, reason };
}

export function replacePlugin(
  plugins: PluginControlItem[],
  replacement: PluginControlItem
) {
  return plugins.map((plugin) =>
    plugin.id === replacement.id ? replacement : plugin
  );
}

export function upsertPlugin(
  plugins: PluginControlItem[],
  replacement: PluginControlItem
) {
  return plugins.some((plugin) => plugin.id === replacement.id)
    ? replacePlugin(plugins, replacement)
    : [...plugins, replacement];
}

type PluginActivationApi = {
  setEnabled: (
    pluginId: string,
    enabled: boolean
  ) => Promise<PluginControlItem>;
  configureAgents: (
    pluginId: string,
    allAgents: boolean,
    agents: string[]
  ) => Promise<unknown>;
  configureMcp: (
    pluginId: string,
    allAgents: boolean,
    agents: string[]
  ) => Promise<unknown>;
};

export async function activateInstalledPlugin(
  plugin: PluginControlItem,
  deps: {
    api: PluginActivationApi;
    supports: (capability: string) => boolean;
  }
): Promise<{ plugin: PluginControlItem; configureError?: unknown }> {
  if (plugin.enableSupported === false) {
    return { plugin };
  }
  const wasQuarantined = resolvePluginQuarantine(plugin).quarantined;
  clearPluginCrashState(plugin.id);
  const rawUpdated =
    plugin.enabled && !wasQuarantined
      ? plugin
      : await deps.api.setEnabled(plugin.id, true);
  const updated: PluginControlItem = {
    ...rawUpdated,
    quarantined: false,
    quarantineReason: null,
  };
  await syncMonorepoPluginRuntime(plugin.id, true);
  try {
    if (deps.supports('plugin.write')) {
      if (plugin.skills.length > 0) {
        await deps.api.configureAgents(plugin.id, true, []);
      }
      if ((plugin.mcpCount ?? plugin.mcpServers?.length ?? 0) > 0) {
        await deps.api.configureMcp(plugin.id, true, []);
      }
    }
    return { plugin: updated };
  } catch (configureError) {
    return { plugin: updated, configureError };
  }
}

function isVxpPackagePath(path: string) {
  return path.toLocaleLowerCase().endsWith('.vxp');
}

export function pluginsCatalogPath(mode: PluginCatalogMode = 'installed') {
  if (mode === 'marketplace') return '/plugins?tab=marketplace';
  if (mode === 'core') return '/plugins?tab=core';
  return '/plugins';
}

export function PluginCatalogPage() {
  const { t } = useTranslation('settings');
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const { supports } = useBackendCapabilities();
  const { api, plugins, setPlugins, loading, refresh } = usePluginControl();
  const canInstall = supports('plugin.write');
  const [query, setQuery] = useState('');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [dropActive, setDropActive] = useState(false);
  const importingRef = useRef(false);
  const tabParam = searchParams.get('tab');
  const catalogMode: PluginCatalogMode =
    tabParam === 'marketplace'
      ? 'marketplace'
      : tabParam === 'core'
        ? 'core'
        : 'installed';
  const setCatalogMode = (mode: PluginCatalogMode) => {
    setSearchParams(mode === 'installed' ? {} : { tab: mode }, {
      replace: true,
    });
  };
  const [marketPage, setMarketPage] = useState<CatalogPage | null>(null);
  const [marketLoading, setMarketLoading] = useState(
    () => searchParams.get('tab') === 'marketplace'
  );
  const [marketError, setMarketError] = useState<string | null>(null);
  const [marketReloadKey, setMarketReloadKey] = useState(0);
  const [pendingListing, setPendingListing] = useState<CatalogListing | null>(
    null
  );
  const [pendingPath, setPendingPath] = useState<string | null>(null);
  const [installingId, setInstallingId] = useState<string | null>(null);
  const { updates, checking, check, error: updateError } = usePluginUpdates();
  const update = usePluginUpdateConfirmation(api, async () => {
    await refresh(false);
  });
  const [replacement, setReplacement] = useState<{
    path: string;
    preview: PluginImportPreview;
  } | null>(null);
  const {
    progress: installProgress,
    begin: beginInstallProgress,
    advance: advanceInstallProgress,
    reset: resetInstallProgress,
  } = usePluginInstallProgress(
    Boolean(installingId || (importing && replacement))
  );
  const [contextMenu, setContextMenu] = useState<{
    plugin: PluginControlItem;
    x: number;
    y: number;
  } | null>(null);
  const [uninstallTarget, setUninstallTarget] =
    useState<PluginControlItem | null>(null);
  const [deletePluginData, setDeletePluginData] = useState(false);

  const checkPluginUpdate = useCallback(
    async (plugin: PluginControlItem) => {
      const name = officialPluginName(plugin.id, plugin.name, t);
      const latest = await check();
      if (!latest) {
        toast.error(t('plugins.updateCheckFailed'));
        return;
      }
      const status = latest.find((item) => item.pluginId === plugin.id);
      if (status?.updateAvailable) {
        await update.prepare(plugin.id);
        return;
      }
      if (status?.status === 'failed') {
        toast.error(t('plugins.updateCheckFailed'), {
          description: status.error ?? undefined,
        });
        return;
      }
      if (status?.status === 'unsupported') {
        toast.info(t('plugins.updateUnsupported', { name }));
        return;
      }
      toast.success(t('plugins.pluginUpToDate', { name }));
    },
    [check, t, update]
  );

  const contextMenuItems = useMemo<ProductContextMenuItem[]>(() => {
    if (!contextMenu) return [];
    const items: ProductContextMenuItem[] = [
      {
        id: 'open-plugin',
        label: t('plugins.openPlugin'),
        onSelect: () => {
          navigate(`/plugins/${encodeURIComponent(contextMenu.plugin.id)}`);
        },
      },
    ];
    if (canInstall) {
      items.push({
        id: 'check-plugin-update',
        label: t(checking ? 'plugins.checkingUpdates' : 'plugins.checkUpdates'),
        disabled: checking,
        onSelect: () => {
          void checkPluginUpdate(contextMenu.plugin);
        },
      });
    }
    if (canInstall && pluginCanUninstall(contextMenu.plugin)) {
      items.push({
        id: 'uninstall-plugin',
        label: t('plugins.uninstall'),
        danger: true,
        onSelect: () => {
          setUninstallTarget(contextMenu.plugin);
        },
      });
    }
    return items;
  }, [canInstall, checkPluginUpdate, checking, contextMenu, navigate, t]);

  useEffect(() => {
    if (catalogMode !== 'marketplace') return;
    let cancelled = false;
    setMarketLoading(true);
    setMarketError(null);
    void api
      .marketplaceCatalog()
      .then((page) => {
        if (!cancelled) setMarketPage(page);
      })
      .catch((error) => {
        if (!cancelled) {
          setMarketError(errorMessage(error));
          toast.error(t('plugins.marketplaceFailed'), {
            description: errorMessage(error),
          });
        }
      })
      .finally(() => {
        if (!cancelled) setMarketLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [api, catalogMode, marketReloadKey, t]);

  const visible = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    if (!needle) return plugins;
    return plugins.filter((plugin) =>
      [
        officialPluginName(plugin.id, plugin.name, t),
        officialPluginSummary(plugin.id, plugin.description, t),
        plugin.publisher,
        plugin.id,
      ]
        .filter(Boolean)
        .some((value) => String(value).toLocaleLowerCase().includes(needle))
    );
  }, [plugins, query, t]);

  const groupedByCategory = useMemo(() => {
    const map = new Map<PluginCategoryKey, PluginControlItem[]>();
    for (const cat of PLUGIN_CATEGORY_ORDER) {
      map.set(cat, []);
    }
    for (const item of visible) {
      const cat = resolvePluginCategory(item.id, {
        publisher: item.publisher,
        builtin: item.builtin,
      });
      const list = map.get(cat) ?? [];
      list.push(item);
      map.set(cat, list);
    }
    return PLUGIN_CATEGORY_ORDER.map((category) => ({
      category,
      items: map.get(category) ?? [],
    })).filter((group) => group.items.length > 0);
  }, [visible]);

  const applyEnabled = useCallback(
    async (plugin: PluginControlItem, enabled: boolean) => {
      const name = officialPluginName(plugin.id, plugin.name, t);
      setBusyId(plugin.id);
      try {
        if (!enabled) {
          const updated = await api.setEnabled(plugin.id, false);
          await syncMonorepoPluginRuntime(plugin.id, false);
          setPlugins((current) => replacePlugin(current, updated));
          toast.success(t('plugins.productDisabled', { name }));
          return;
        }
        const result = await activateInstalledPlugin(plugin, { api, supports });
        setPlugins((current) => replacePlugin(current, result.plugin));
        if (result.configureError) {
          toast.error(t('plugins.productEnableFailed', { name }), {
            description: errorMessage(result.configureError),
          });
          return;
        }
        toast.success(t('plugins.productEnabled', { name }));
      } catch (error) {
        toast.error(t('plugins.productEnableFailed', { name }), {
          description: errorMessage(error),
        });
      } finally {
        setBusyId(null);
      }
    },
    [api, setPlugins, supports, t]
  );

  const requestEnabled = useCallback(
    (plugin: PluginControlItem, enabled: boolean) => {
      if (!enabled) {
        void applyEnabled(plugin, false);
        return;
      }
      void applyEnabled(plugin, true);
    },
    [applyEnabled]
  );

  const listingFromPreview = useCallback(
    (path: string, preview: PluginImportPreview): CatalogListing => ({
      owner: preview.plugin.publisher ?? 'local',
      pluginName: preview.plugin.id,
      tag: preview.plugin.version,
      version: preview.plugin.version,
      displayName: preview.plugin.name,
      summary: preview.plugin.description ?? '',
      category: 'community',
      sourceKind: 'snapshot',
      homepage: path,
      hasMcp:
        (preview.plugin.mcpCount ?? preview.plugin.mcpServers?.length ?? 0) > 0,
      hasApp: (preview.plugin.appContributions?.length ?? 0) > 0,
      hasWorker: Boolean(preview.plugin.runtimes?.length),
      opens: (preview.plugin.appContributions ?? [])
        .filter((item) => item.kind === 'file_opener')
        .map((item) => item.label),
    }),
    []
  );

  const installPlugin = useCallback(
    async (path: string) => {
      if (importingRef.current) return;
      importingRef.current = true;
      setImporting(true);
      try {
        const preview = await api.previewImport(path, false, 'dimo');
        if (preview.conflict) {
          setReplacement({ path, preview });
          return;
        }
        setPendingPath(path);
        setPendingListing(listingFromPreview(path, preview));
      } catch (error) {
        toast.error(t('plugins.productImportFailed'), {
          description: errorMessage(error),
        });
      } finally {
        importingRef.current = false;
        setImporting(false);
      }
    },
    [api, listingFromPreview, t]
  );

  const replacePluginPackage = useCallback(async () => {
    if (!replacement || importingRef.current) return;
    importingRef.current = true;
    setImporting(true);
    beginInstallProgress('inspecting', 20);
    try {
      const permissionIds = (replacement.preview.plugin.permissionDelta ?? [])
        .filter((permission) => !permission.optional)
        .map((permission) => permission.id);
      const imported = await api.import(
        replacement.path,
        false,
        'replace',
        'dimo',
        permissionIds
      );
      advanceInstallProgress('activating', 92);
      setPlugins((current) => upsertPlugin(current, imported));
      await refresh(false);
      advanceInstallProgress('completed', 100);
      setReplacement(null);
      toast.success(
        t('plugins.productInstalled', {
          name: officialPluginName(imported.id, imported.name, t),
        })
      );
    } catch (error) {
      toast.error(t('plugins.productImportFailed'), {
        description: errorMessage(error),
      });
    } finally {
      importingRef.current = false;
      setImporting(false);
      resetInstallProgress();
    }
  }, [
    advanceInstallProgress,
    api,
    beginInstallProgress,
    refresh,
    replacement,
    resetInstallProgress,
    setPlugins,
    t,
  ]);

  const confirmMarketplaceInstall = useCallback(async () => {
    if (!pendingListing || installingId) return;
    const listing = pendingListing;
    const path = pendingPath;
    const id = `${listing.owner}/${listing.pluginName}`;
    const name = officialListingName(listing, t);
    setInstallingId(id);
    beginInstallProgress(path ? 'inspecting' : 'downloading', path ? 20 : 10);
    try {
      const already = Boolean(findInstalledPluginForListing(listing, plugins));
      const imported = path
        ? await api.import(path, false, already ? 'replace' : 'reject', 'dimo')
        : await api.marketplaceInstall(
            listing.owner,
            listing.pluginName,
            listing.tag,
            already ? 'replace' : 'reject'
          );
      advanceInstallProgress('activating', 92);
      setPlugins((current) => upsertPlugin(current, imported));
      await refresh(false);
      if (!already)
        try {
          const { plugin: activated } = await activateInstalledPlugin(
            imported,
            {
              api,
              supports,
            }
          );
          setPlugins((current) => upsertPlugin(current, activated));
        } catch (error) {
          toast.error(t('plugins.productEnableFailed', { name }), {
            description: errorMessage(error),
          });
        }
      advanceInstallProgress('completed', 100);
      toast.success(t('plugins.productInstalled', { name }));
    } catch (error) {
      toast.error(t('plugins.productImportFailed'), {
        description: errorMessage(error),
      });
    } finally {
      setInstallingId(null);
      setPendingListing(null);
      setPendingPath(null);
      resetInstallProgress();
    }
  }, [
    advanceInstallProgress,
    api,
    beginInstallProgress,
    installingId,
    pendingListing,
    pendingPath,
    plugins,
    refresh,
    resetInstallProgress,
    setPlugins,
    supports,
    t,
  ]);

  const addPlugin = useCallback(async () => {
    try {
      const selected = await pickHostFile({
        title: 'Select plugin package',
        extensions: ['vxp', 'zip'],
      });
      if (!selected || Array.isArray(selected)) return;
      await installPlugin(selected);
    } catch (error) {
      toast.error(t('plugins.productImportFailed'), {
        description: errorMessage(error),
      });
    }
  }, [installPlugin, t]);

  const addPluginDirectory = useCallback(async () => {
    try {
      const selected = await pickHostDirectory({
        title: t('pluginsUi.add.localDirectoryTitle'),
      });
      if (!selected) return;
      await installPlugin(selected);
    } catch (error) {
      toast.error(t('plugins.productImportFailed'), {
        description: errorMessage(error),
      });
    }
  }, [installPlugin, t]);

  const pullGithubRepo = useCallback(
    async (repoUrl: string) => {
      return api.previewImport(repoUrl, false, 'dimo');
    },
    [api]
  );

  const confirmGithubInstall = useCallback(
    (preview: PluginImportPreview, repoUrl: string) => {
      const resolvedPath = preview.plugin.sourcePath || repoUrl;
      if (preview.conflict) {
        setReplacement({ path: resolvedPath, preview });
        return;
      }
      setPendingPath(resolvedPath);
      setPendingListing({
        ...listingFromPreview(repoUrl, preview),
        repo: repoUrl,
        sourceKind: 'github',
      });
    },
    [listingFromPreview]
  );

  const openExternalMarketplace = useCallback(async () => {
    if (supports('desktop.tauri')) {
      try {
        await getDesktopShell().shell.openExternal(
          OFFICIAL_MARKETPLACE_WEB_URL
        );
        return;
      } catch {
        // Fallback to window.open below
      }
    }
    if (typeof window !== 'undefined') {
      window.open(
        OFFICIAL_MARKETPLACE_WEB_URL,
        '_blank',
        'noopener,noreferrer'
      );
    }
  }, [supports]);

  useEffect(() => {
    if (!canInstall) {
      setDropActive(false);
      return;
    }

    let disposed = false;
    let unlisten: (() => void) | undefined;

    void getDesktopShell()
      .window.onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === 'enter') {
          // Chromium/Electron withholds dropped file paths until `drop`, so
          // `paths` is empty on `dragenter` even for valid file drags. Show
          // the highlight overlay when paths are unavailable and keep strict
          // `.vxp`/`.zip` pre-filtering when eager paths are supplied.
          setDropActive(
            payload.paths.length === 0 ||
              (payload.paths.length === 1 &&
                isVxpPackagePath(payload.paths[0] ?? ''))
          );
          return;
        }
        if (payload.type === 'leave') {
          setDropActive(false);
          return;
        }
        if (payload.type !== 'drop') return;

        setDropActive(false);
        const path = payload.paths[0];
        if (payload.paths.length !== 1 || !path || !isVxpPackagePath(path)) {
          toast.error(t('plugins.productDropInvalid'));
          return;
        }
        void installPlugin(path);
      })
      .then((stopListening) => {
        if (disposed) stopListening();
        else unlisten = stopListening;
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [canInstall, installPlugin, t]);

  const uninstallPlugin = useCallback(async () => {
    if (!uninstallTarget || !canInstall) return;
    const target = uninstallTarget;
    const name = officialPluginName(target.id, target.name, t);
    setBusyId(target.id);
    try {
      await api.uninstall(target.id, !deletePluginData);
      await syncMonorepoPluginRuntime(target.id, false);
      setUninstallTarget(null);
      setPlugins((current) =>
        current.filter((plugin) => plugin.id !== target.id)
      );
      toast.success(t('plugins.productUninstalled', { name }));
      await refresh(false);
    } catch (error) {
      toast.error(t('plugins.productUninstallFailed', { name }), {
        description: errorMessage(error),
      });
    } finally {
      setBusyId(null);
    }
  }, [
    api,
    canInstall,
    deletePluginData,
    refresh,
    setPlugins,
    t,
    uninstallTarget,
  ]);

  const renderInstalledPluginRow = (plugin: PluginControlItem) => {
    const { quarantined: isQuarantined, reason: quarantineReason } =
      resolvePluginQuarantine(plugin);
    const hasWarning = !isQuarantined && (plugin.warnings?.length ?? 0) > 0;
    return (
      <div
        key={`${plugin.publisher ?? 'local'}:${plugin.id}`}
        className="product-plugin-row dsh-plugin-card"
        data-plugin-card={plugin.id}
        data-quarantined={isQuarantined ? 'true' : undefined}
        onContextMenu={(event) => {
          event.preventDefault();
          event.stopPropagation();
          setContextMenu({
            plugin,
            x: event.clientX,
            y: event.clientY,
          });
        }}
      >
        <button
          type="button"
          className="product-plugin-open"
          onClick={() => navigate(`/plugins/${encodeURIComponent(plugin.id)}`)}
        >
          <PluginProductIcon pluginId={plugin.id} />
          <span className="product-plugin-row-copy">
            <span className="product-plugin-row-title">
              <strong>{officialPluginName(plugin.id, plugin.name, t)}</strong>
              {isQuarantined ? (
                <span
                  className="dsh-status-tag"
                  data-tone="danger"
                  data-plugin-quarantined-badge={plugin.id}
                  title={quarantineReason ?? undefined}
                >
                  {t('plugins.statusQuarantined')}
                </span>
              ) : hasWarning ? (
                <span className="dsh-status-tag" data-tone="danger">
                  {t('plugins.statusProblem')}
                </span>
              ) : null}
            </span>
            <span className="product-plugin-row-summary">
              {officialPluginSummary(plugin.id, plugin.description, t)}
            </span>
            {isQuarantined && quarantineReason ? (
              <span
                className="product-plugin-row-quarantine-reason text-xs text-destructive"
                data-plugin-quarantine-reason={plugin.id}
              >
                {quarantineReason}
              </span>
            ) : null}
          </span>
        </button>
        <PluginRowMetaColumns
          pluginId={plugin.id}
          owner={plugin.publisher}
          version={plugin.version}
          sourceOrigin={plugin.sourceOrigin}
        />
        <span className="product-plugin-row-actions dsh-row-action-slot">
          {busyId === plugin.id ? (
            <Loader2
              className="product-plugin-row-spinner"
              aria-hidden="true"
            />
          ) : null}
          {isQuarantined ? (
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-plugin-recover={plugin.id}
              disabled={
                busyId === plugin.id ||
                !supports('plugin.write') ||
                !plugin.enableSupported
              }
              onClick={() => requestEnabled(plugin, true)}
            >
              {t('plugins.recoverQuarantined')}
            </Button>
          ) : null}
          {updates.some(
            (item) => item.pluginId === plugin.id && item.updateAvailable
          ) ? (
            <Button
              type="button"
              variant="outline"
              disabled={!canInstall || busyId === plugin.id || update.busy}
              onClick={() => void update.prepare(plugin.id)}
            >
              {t('plugins.updateAvailable')}
            </Button>
          ) : null}
          <Switch
            className="dsh-switch"
            aria-label={t('plugins.enableNamed', {
              name: officialPluginName(plugin.id, plugin.name, t),
            })}
            checked={plugin.enabled}
            disabled={
              busyId === plugin.id ||
              !supports('plugin.write') ||
              !plugin.enableSupported
            }
            onCheckedChange={(enabled) => requestEnabled(plugin, enabled)}
          />
        </span>
      </div>
    );
  };

  return (
    <main className="product-plugins-page dsh-plugins-page">
      <header className="product-plugins-header">
        <div className="chat-channel-heading">
          <div className="chat-channel-heading__actions">
            <PluginCatalogActions
              canAdd={canInstall}
              adding={importing}
              search={
                <label
                  className="product-plugin-search"
                  data-control-frame="single"
                >
                  <Search aria-hidden="true" />
                  <input
                    type="search"
                    className="product-plugin-search-input"
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    placeholder={t('plugins.productSearchPlaceholder')}
                    aria-label={t('plugins.productSearchPlaceholder')}
                  />
                </label>
              }
              onAdd={() => void addPlugin()}
              onAddDirectory={() => void addPluginDirectory()}
              onPullGithubRepo={pullGithubRepo}
              onConfirmGithubInstall={confirmGithubInstall}
              onOpenExternalMarketplace={openExternalMarketplace}
            />
            <PluginCatalogModeTabs
              value={catalogMode}
              onChange={setCatalogMode}
            />
          </div>
        </div>
      </header>

      {updateError ? <p role="alert">{updateError}</p> : null}
      {catalogMode === 'marketplace' ? (
        <section
          className="product-plugin-catalog-body"
          aria-label={t('plugins.marketplaceTab')}
        >
          <PluginMarketplaceList
            official={marketPage?.official ?? []}
            community={marketPage?.community ?? []}
            plugins={plugins}
            query={query}
            loading={marketLoading}
            error={marketPage ? null : marketError}
            onRetry={() => setMarketReloadKey((key) => key + 1)}
            installingId={installingId}
            canInstall={canInstall}
            onInstall={setPendingListing}
          />
        </section>
      ) : catalogMode === 'core' ? (
        <section
          className="product-plugin-catalog-body product-plugin-list dsh-core-inventory-body"
          aria-label={t('plugins.coreModulesTab')}
        >
          <CoreFoundationInventoryView query={query} />
        </section>
      ) : (
        <section
          className="product-plugin-catalog-body product-plugin-list dsh-plugin-catalog-list"
          aria-busy={loading || importing}
          aria-label={t('plugins.catalogAria')}
        >
          <PluginDropOverlay active={dropActive} installing={importing} />
          {loading ? <PluginCatalogLoading /> : null}
          {!loading && groupedByCategory.length > 0 ? (
            <div className="dsh-plugin-groups">
              {groupedByCategory.map(({ category, items }) => (
                <section
                  key={category}
                  className="dsh-plugin-group"
                  data-plugin-group={category}
                >
                  <div className="dsh-plugin-group-head">
                    <h3 className="dsh-plugin-group-title">
                      {pluginCategoryLabel(category, t)}
                    </h3>
                  </div>
                  <div className="dsh-plugin-group-cards">
                    {items.map((item) => renderInstalledPluginRow(item))}
                  </div>
                </section>
              ))}
            </div>
          ) : null}
          {!loading && visible.length === 0 ? (
            <EmptyState
              className="product-plugin-empty-state min-h-[220px]"
              icon={<Puzzle />}
              title={t('plugins.productEmpty')}
              description={
                query.trim() ? t('plugins.productEmptySearchHint') : undefined
              }
              action={
                query.trim() ? null : (
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => setCatalogMode('marketplace')}
                  >
                    {t('plugins.marketplaceTab')}
                  </Button>
                )
              }
            />
          ) : null}
        </section>
      )}

      <PluginUpdateDialog {...update} />
      <PluginInstallTrustDialog
        listing={pendingListing}
        installing={Boolean(installingId)}
        progress={installProgress}
        onCancel={() => {
          if (installingId) return;
          setPendingListing(null);
          setPendingPath(null);
        }}
        onConfirm={() => void confirmMarketplaceInstall()}
      />

      {contextMenu ? (
        <ProductContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          items={contextMenuItems}
          ariaLabel={officialPluginName(
            contextMenu.plugin.id,
            contextMenu.plugin.name,
            t
          )}
          onClose={() => setContextMenu(null)}
        />
      ) : null}

      <Dialog
        open={Boolean(replacement)}
        onOpenChange={(open) => {
          if (!open && !importing) setReplacement(null);
        }}
      >
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>
              {importing
                ? t('plugins.installingPluginTitle')
                : t('plugins.importTitle', {
                    name: replacement
                      ? officialPluginName(
                          replacement.preview.plugin.id,
                          replacement.preview.plugin.name,
                          t
                        )
                      : '',
                  })}
            </DialogTitle>
            <DialogDescription>
              {t('plugins.sameIdConflictDescription')}
            </DialogDescription>
          </DialogHeader>
          {importing ? (
            <PluginInstallProgressBar progress={installProgress} />
          ) : replacement?.preview.conflict ? (
            <div className="plugin-import-conflict" role="alert">
              <AlertTriangle aria-hidden="true" />
              <div>
                <strong>{t('plugins.sameIdConflict')}</strong>
                <p>
                  {replacement.preview.plugin.id} · v
                  {replacement.preview.plugin.version}
                </p>
                <code>{replacement.preview.conflict.installedSource}</code>
                <p className="product-plugin-trust-warning">
                  {t('plugins.fullTrustConfirm')}
                </p>
              </div>
            </div>
          ) : null}
          <DialogFooter>
            <Button
              variant="outline"
              onClick={() => setReplacement(null)}
              disabled={importing}
            >
              {t('plugins.keepInstalled')}
            </Button>
            <Button
              onClick={() => void replacePluginPackage()}
              disabled={importing}
            >
              {importing ? (
                <>
                  <Loader2
                    className="h-3.5 w-3.5 animate-spin"
                    aria-hidden="true"
                  />
                  {t('plugins.installingStatus')}
                </>
              ) : (
                t('plugins.replaceInstall')
              )}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={Boolean(uninstallTarget)}
        onOpenChange={(open) => {
          if (!open) {
            setUninstallTarget(null);
            setDeletePluginData(false);
          }
        }}
        aria-labelledby="plugin-uninstall-title"
      >
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle id="plugin-uninstall-title">
              {t('plugins.uninstallTitle', {
                name: uninstallTarget
                  ? officialPluginName(
                      uninstallTarget.id,
                      uninstallTarget.name,
                      t
                    )
                  : '',
              })}
            </DialogTitle>
            <DialogDescription>
              {t(
                uninstallTarget?.sourceKind === 'developer_link'
                  ? 'plugins.uninstallLinkedDescription'
                  : deletePluginData
                    ? 'plugins.uninstallDeleteDataDescription'
                    : 'plugins.uninstallDescription',
                {
                  name: uninstallTarget
                    ? officialPluginName(
                        uninstallTarget.id,
                        uninstallTarget.name,
                        t
                      )
                    : '',
                }
              )}
            </DialogDescription>
          </DialogHeader>
          {uninstallTarget?.sourceKind !== 'developer_link' ? (
            <label className="product-plugin-delete-data">
              <input
                type="checkbox"
                checked={deletePluginData}
                onChange={(event) => setDeletePluginData(event.target.checked)}
              />
              {t('plugins.deletePluginData')}
            </label>
          ) : null}
          <DialogFooter>
            <Button
              variant="outline"
              onClick={() => setUninstallTarget(null)}
              disabled={busyId === uninstallTarget?.id}
            >
              {t('common:cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => void uninstallPlugin()}
              disabled={busyId === uninstallTarget?.id}
            >
              {busyId === uninstallTarget?.id ? (
                <Loader2 className="animate-spin" />
              ) : null}
              {t('plugins.confirmUninstall')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </main>
  );
}

export { MarketplacePluginDetailPage, PluginDetailPage };
