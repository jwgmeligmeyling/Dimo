import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { UNSAFE_LocationContext } from 'react-router-dom';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import {
  CheckCircle2,
  CircleAlert,
  Globe,
  Laptop,
  Loader2,
  Server,
  Wifi,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import {
  getRemoteAutoConnect,
  setRemoteAutoConnect,
} from '@/components/layout/MobileDeviceConnectBanner';
import { Button } from '@/components/ui/button';
import { toast } from '@/components/ui/toast';
import type { BackendTransport } from '@/lib/backendTransport';
import { isTauriClient } from '@/lib/desktopShell';
import { getErrorMessage } from '@/lib/modals';
import { useBackendTransport } from '@/lib/transport';

import {
  syncCurrentHostRelayLease,
  useDimoAccount,
} from '@/features/model-router';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import {
  hostConnectivityApi,
  hostTunnelApi,
  type HostConnectivityStatus,
  type HostTunnelStatus,
  type PortProbeResult,
  type WebServerStatus,
  type WebServiceConfig,
  webServiceApi,
} from '@/lib/api';
import { SETTINGS_CHANGED_EVENT } from '@/lib/frontendPreferences';
import { cn } from '@/lib/utils';

import { SettingsSection } from './SettingsUi';
import { useLiveSettingsCommit } from './useLiveSettingsCommit';
import { DevicePairingPanel } from './DevicePairingPanel';
import {
  isOfficialCloudTunnel,
  pickPreferredTunnelId,
} from './HostTunnelPanel';
import { RemoteClientSettings } from './RemoteClientSettings';
import { SurfaceLoading } from '@/components/layout/SurfaceLoading';

type RemoteRoleTab = 'server' | 'client';

const DEFAULT_CONFIG: WebServiceConfig = {
  port: 17891,
  token: null,
  auto_start: true,
  allow_lan: true,
};

function sameConfig(a: WebServiceConfig, b: WebServiceConfig): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

function validPort(port: number): boolean {
  return Number.isInteger(port) && port >= 1 && port <= 65535;
}

export function WebServiceSettings({
  transport: transportOverride,
}: {
  transport?: BackendTransport;
} = {}) {
  const contextTransport = useBackendTransport();
  const transport = transportOverride ?? contextTransport;
  const locationContext = useContext(UNSAFE_LocationContext);
  const rawSearch =
    locationContext?.location.search ??
    (typeof window !== 'undefined' ? window.location.search : '');
  const searchParams = useMemo(
    () => new URLSearchParams(rawSearch),
    [rawSearch]
  );
  const requestedRole = searchParams.get('role');
  const requestedAction = searchParams.get('action');
  const prefersClientTab =
    requestedRole === 'client' ||
    requestedAction === 'connect' ||
    requestedAction === 'ssh';
  const { t } = useTranslation(['settings', 'common']);
  const { isSignedIn, overview } = useDimoAccount();
  const hasRelayPermission = Boolean(
    isSignedIn && overview?.relayPermission !== false
  );
  const [draft, setDraft] = useState<WebServiceConfig>(DEFAULT_CONFIG);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const [status, setStatus] = useState<WebServerStatus | null>(null);
  const [headlessStatus, setHeadlessStatus] =
    useState<HostConnectivityStatus | null>(null);
  const [probe, setProbe] = useState<PortProbeResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [statusBusy, setStatusBusy] = useState(false);
  const [probing, setProbing] = useState(false);
  const [tunnelEnabled, setTunnelEnabled] = useState(false);
  const [hasSavedCustomTunnel, setHasSavedCustomTunnel] = useState(false);
  const [showModePrompt, setShowModePrompt] = useState(false);
  const canOfferCloudMode = hasRelayPermission || hasSavedCustomTunnel;
  const syncTunnelSummary = useCallback(
    (tunnelStatus: HostTunnelStatus | null | undefined) => {
      if (!tunnelStatus) return;
      setTunnelEnabled(Boolean(tunnelStatus.enabled && tunnelStatus.active_id));
      setHasSavedCustomTunnel(
        tunnelStatus.saved.some((item) => !isOfficialCloudTunnel(item))
      );
    },
    []
  );
  const [autoConnect, setAutoConnectState] = useState<boolean>(() =>
    getRemoteAutoConnect()
  );
  const hostConsole = isTauriClient(transport.environment);
  const boundToRemote = transport.environment === 'remote-desktop';
  const [role, setRole] = useState<RemoteRoleTab>(() =>
    hostConsole && (boundToRemote || prefersClientTab) ? 'client' : 'server'
  );
  useEffect(() => {
    if (hostConsole && prefersClientTab) {
      setRole('client');
    }
  }, [hostConsole, prefersClientTab]);
  const serviceRunning = hostConsole ? Boolean(status?.running) : true;
  const { writeNow, writeSettled, flush, holdingRef } = useLiveSettingsCommit(
    async (next: WebServiceConfig) => {
      if (!validPort(next.port)) return;
      try {
        const saved = await webServiceApi.updateConfig(next);
        setDraft((current) => {
          if (!sameConfig(current, next)) return current;
          draftRef.current = saved;
          return saved;
        });
        setProbe(null);
        setStatus(await webServiceApi.getStatus());
      } catch (error) {
        toast.error(getErrorMessage(error, t('webService.configSaveFailed')));
        try {
          const [actualConfig, actualStatus] = await Promise.all([
            webServiceApi.getConfig(),
            webServiceApi.getStatus(),
          ]);
          draftRef.current = actualConfig;
          setDraft(actualConfig);
          setStatus(actualStatus);
        } catch {
          // Ignore secondary refresh error
        }
      }
    }
  );
  const commitDraft = useCallback(
    (next: WebServiceConfig, settle = false) => {
      draftRef.current = next;
      setDraft(next);
      if (!validPort(next.port)) return;
      if (settle) writeSettled(next);
      else writeNow(next);
    },
    [writeNow, writeSettled]
  );

  const load = useCallback(
    async (showSpinner = true) => {
      if (boundToRemote) {
        setLoading(false);
        return;
      }
      if (!hostConsole) {
        if (typeof hostConnectivityApi?.getStatus === 'function') {
          const next = await hostConnectivityApi.getStatus().catch(() => null);
          setHeadlessStatus(next);
          if (next?.tunnel) {
            setTunnelEnabled(Boolean(next.tunnel.enabled));
          }
        }
        setLoading(false);
        return;
      }
      if (showSpinner) setLoading(true);
      try {
        const [savedConfig, currentStatus, tunnelStatus] = await Promise.all([
          webServiceApi.getConfig(),
          webServiceApi.getStatus(),
          Promise.resolve(hostTunnelApi.get?.()).catch(() => null),
        ]);
        syncTunnelSummary(tunnelStatus);
        const lanMissing =
          currentStatus.running &&
          savedConfig.allow_lan &&
          !(currentStatus.addresses ?? []).some(
            (address) =>
              !address.includes('127.0.0.1') && !address.includes('localhost')
          );
        let nextStatus = currentStatus;
        if (lanMissing) {
          try {
            nextStatus = await webServiceApi.start();
          } catch (startError) {
            toast.error(
              getErrorMessage(startError, t('webService.startFailed'))
            );
          }
        }
        const effectiveConfig =
          nextStatus.running && validPort(nextStatus.port)
            ? { ...savedConfig, port: nextStatus.port }
            : savedConfig;
        if (!holdingRef.current) {
          draftRef.current = effectiveConfig;
          setDraft(effectiveConfig);
        }
        setStatus(nextStatus);
      } catch (error) {
        toast.error(getErrorMessage(error, t('webService.configLoadFailed')));
      } finally {
        setLoading(false);
      }
    },
    [boundToRemote, holdingRef, hostConsole, syncTunnelSummary, t]
  );

  useEffect(() => {
    if (boundToRemote) setRole('client');
  }, [boundToRemote]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    const reloadFromJson = () => {
      if (!holdingRef.current) void load(false);
    };
    window.addEventListener(SETTINGS_CHANGED_EVENT, reloadFromJson);
    return () =>
      window.removeEventListener(SETTINGS_CHANGED_EVENT, reloadFromJson);
  }, [holdingRef, load]);

  const refreshStatus = useCallback(async () => {
    setStatusBusy(true);
    try {
      if (!hostConsole) {
        if (typeof hostConnectivityApi?.getStatus === 'function') {
          const next = await hostConnectivityApi.getStatus();
          setHeadlessStatus(next);
          setTunnelEnabled(Boolean(next?.tunnel?.enabled));
        }
        return;
      }
      const [nextStatus, tunnelStatus] = await Promise.all([
        webServiceApi.getStatus(),
        hostTunnelApi.get().catch(() => null),
      ]);
      setStatus(nextStatus);
      syncTunnelSummary(tunnelStatus);
    } catch (error) {
      toast.error(getErrorMessage(error, t('webService.statusLoadFailed')));
    } finally {
      setStatusBusy(false);
    }
  }, [hostConsole, syncTunnelSummary, t]);

  const selectConnectionMode = useCallback(
    async (useCloud: boolean) => {
      setShowModePrompt(false);
      setStatusBusy(true);
      try {
        if (useCloud && hasRelayPermission) {
          await syncCurrentHostRelayLease().catch(() => false);
        }
        let updatedTunnel = await hostTunnelApi.setEnabled(useCloud);
        if (
          useCloud &&
          !updatedTunnel.active_id &&
          typeof hostTunnelApi.selectSaved === 'function'
        ) {
          const preferredId = pickPreferredTunnelId(
            updatedTunnel,
            hasRelayPermission
          );
          if (preferredId) {
            updatedTunnel = await hostTunnelApi.selectSaved(preferredId);
          }
        }
        syncTunnelSummary(updatedTunnel);
        window.dispatchEvent(new CustomEvent('dimo:host-tunnel-updated'));
        if (!useCloud && !draftRef.current.allow_lan) {
          commitDraft({ ...draftRef.current, allow_lan: true });
        }
        setStatus(await webServiceApi.getStatus());
      } catch (error) {
        toast.error(getErrorMessage(error, t('webService.tunnelSaveFailed')));
        try {
          const [actualStatus, actualTunnel] = await Promise.all([
            webServiceApi.getStatus(),
            hostTunnelApi.get().catch(() => null),
          ]);
          setStatus(actualStatus);
          syncTunnelSummary(actualTunnel);
        } catch {
          // Preserve current state if secondary refresh fails
        }
        window.dispatchEvent(new CustomEvent('dimo:host-tunnel-updated'));
      } finally {
        setStatusBusy(false);
      }
    },
    [commitDraft, hasRelayPermission, syncTunnelSummary, t]
  );

  const startServer = useCallback(async () => {
    await flush();

    setStatusBusy(true);
    try {
      const next = await webServiceApi.start();
      const saved = await webServiceApi.getConfig();
      const effectiveConfig =
        next.running && validPort(next.port)
          ? { ...saved, port: next.port }
          : saved;
      if (!holdingRef.current) {
        draftRef.current = effectiveConfig;
        setDraft(effectiveConfig);
      }
      setStatus(next);
      setProbe(null);
      toast.success(t('webService.started'));
      return next;
    } catch (error) {
      toast.error(getErrorMessage(error, t('webService.startFailed')));
      return null;
    } finally {
      setStatusBusy(false);
    }
  }, [flush, holdingRef, t]);

  const stopServer = useCallback(async () => {
    setStatusBusy(true);
    try {
      setStatus(await webServiceApi.stop());
      toast.success(t('webService.stopped'));
      setProbe(await webServiceApi.probePort(draft.port));
    } catch (error) {
      toast.error(getErrorMessage(error, t('webService.stopFailed')));
    } finally {
      setStatusBusy(false);
    }
  }, [draft.port, t]);

  const probePort = useCallback(async () => {
    setProbing(true);
    try {
      const [nextStatus, result] = await Promise.all([
        webServiceApi.getStatus(),
        webServiceApi.probePort(draft.port),
      ]);
      setStatus(nextStatus);
      setProbe(result);
      const healthy = Boolean(nextStatus.running) || result.available;
      toast[healthy ? 'success' : 'error'](
        healthy
          ? t('webService.portAvailable')
          : (result.message ?? t('webService.portUnavailable'))
      );
    } catch (error) {
      toast.error(getErrorMessage(error, t('webService.probeFailed')));
    } finally {
      setProbing(false);
    }
  }, [draft.port, t]);

  if (loading) {
    return <SurfaceLoading />;
  }

  const portHealthy =
    serviceRunning &&
    (probe === null || probe.available || status?.port === draft.port);

  return (
    <div className="settings-content">
      <div className="chat-channel-heading">
        <div className="chat-channel-heading__copy">
          <h2>
            <Globe aria-hidden="true" />
            <span>{t('webService.title')}</span>
            <span className="inline-flex items-center rounded-full border border-primary/25 bg-primary/10 px-2 py-0.5 text-[11px] font-semibold leading-none tracking-wide text-primary">
              Beta
            </span>
            <span className="inline-flex items-center rounded-full border border-success/25 bg-success/10 px-2 py-0.5 text-[11px] font-medium leading-none text-success">
              {t('webService.e2eeBadge')}
            </span>
          </h2>
        </div>
        {hostConsole && !boundToRemote ? (
          <div className="chat-channel-heading__actions">
            <SegmentedControl
              value={role}
              onChange={(next) => setRole(next as RemoteRoleTab)}
              label={t('webService.roleTabsAria')}
              className="dsh-plugin-mode-segmented"
            >
              <SegmentedControlItem
                value="server"
                label={t('webService.roleServer')}
                icon={<Server aria-hidden="true" />}
              />
              <SegmentedControlItem
                value="client"
                label={t('webService.roleClient')}
                icon={<Laptop aria-hidden="true" />}
              />
            </SegmentedControl>
          </div>
        ) : null}
      </div>

      {role === 'client' && hostConsole ? <RemoteClientSettings /> : null}

      {!boundToRemote && (role === 'server' || !hostConsole) ? (
        <div className="settings-sections">
          {hostConsole ? (
            <SettingsSection
              icon={Globe}
              title={t('webService.hostSectionTitle')}
              description={t('webService.hostSectionDescription')}
            >
              <div className="settings-item">
                <div className="settings-row">
                  <div>
                    <Label
                      htmlFor={serviceRunning ? 'web-service-port' : undefined}
                    >
                      {t('webService.remoteServiceStatusLabel')}
                    </Label>
                  </div>
                  <div className="flex items-center gap-2">
                    {serviceRunning ? (
                      <div className="relative flex items-center">
                        <Input
                          id="web-service-port"
                          aria-label={t('webService.portLabel')}
                          type="number"
                          min={1}
                          max={65535}
                          value={draft.port || ''}
                          className="h-8 w-32 pr-8 font-mono text-sm"
                          onChange={(event) => {
                            const port = Number(event.target.value);
                            commitDraft({ ...draftRef.current, port }, true);
                          }}
                          onBlur={() => void flush()}
                        />
                        <button
                          type="button"
                          onClick={() => void probePort()}
                          disabled={probing || statusBusy}
                          title={t('webService.refreshStatus')}
                          aria-label={t('webService.refreshStatus')}
                          data-testid="web-service-status-lamp"
                          data-status={portHealthy ? 'healthy' : 'unhealthy'}
                          className={cn(
                            'absolute right-2 inline-flex !h-5 !min-h-0 !w-5 cursor-pointer items-center justify-center border-0 bg-transparent p-0 transition-opacity hover:bg-transparent hover:opacity-80 focus-visible:outline-none',
                            portHealthy ? 'text-success' : 'text-destructive'
                          )}
                        >
                          {probing ? (
                            <Loader2
                              className="vu-toast-status-icon vu-toast-status-icon-loading"
                              aria-hidden="true"
                            />
                          ) : portHealthy ? (
                            <CheckCircle2
                              className="vu-toast-status-icon"
                              aria-hidden="true"
                            />
                          ) : (
                            <CircleAlert
                              className="vu-toast-status-icon"
                              aria-hidden="true"
                            />
                          )}
                        </button>
                      </div>
                    ) : null}
                    <Switch
                      className="settings-switch"
                      checked={serviceRunning}
                      onCheckedChange={(checked: boolean) => {
                        if (checked) {
                          if (canOfferCloudMode) {
                            setShowModePrompt(true);
                            void Promise.resolve(
                              hostTunnelApi.setEnabled?.(false)
                            )
                              .then((next) => {
                                syncTunnelSummary(next);
                                window.dispatchEvent(
                                  new CustomEvent('dimo:host-tunnel-updated')
                                );
                              })
                              .catch((error) => {
                                toast.error(
                                  getErrorMessage(
                                    error,
                                    t('webService.tunnelSaveFailed')
                                  )
                                );
                                window.dispatchEvent(
                                  new CustomEvent('dimo:host-tunnel-updated')
                                );
                              });
                          }
                          void startServer();
                        } else {
                          setShowModePrompt(false);
                          void stopServer();
                        }
                      }}
                      disabled={statusBusy}
                      aria-label={
                        serviceRunning
                          ? t('webService.stop')
                          : t('webService.start')
                      }
                    />
                  </div>
                </div>

                {serviceRunning && showModePrompt && canOfferCloudMode ? (
                  <div
                    data-testid="remote-connection-mode-prompt"
                    className="mt-3 flex flex-col gap-2.5 rounded-lg border border-primary/30 bg-primary/5 p-3.5 text-xs"
                  >
                    <div className="flex flex-col gap-1">
                      <span className="font-semibold text-foreground">
                        {t('webService.cloudModePromptTitle')}
                      </span>
                      <span className="text-muted-foreground">
                        {t('webService.cloudModePromptDescription')}
                      </span>
                    </div>
                    <div className="flex items-center gap-2">
                      <Button
                        type="button"
                        size="sm"
                        className="h-7 px-3 text-xs"
                        disabled={statusBusy}
                        onClick={() => void selectConnectionMode(true)}
                      >
                        {t('webService.useCloudServiceBeta')}
                      </Button>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="h-7 px-3 text-xs"
                        disabled={statusBusy}
                        onClick={() => void selectConnectionMode(false)}
                      >
                        {t('webService.useLanDirect')}
                      </Button>
                    </div>
                  </div>
                ) : null}

                {serviceRunning && !tunnelEnabled ? (
                  <div
                    data-testid="lan-same-network-reminder"
                    className="mt-3 flex items-center gap-2 rounded-lg border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground"
                  >
                    <Wifi
                      className="h-3.5 w-3.5 shrink-0 text-primary"
                      aria-hidden="true"
                    />
                    <span>{t('webService.lanDirectReminder')}</span>
                  </div>
                ) : null}
              </div>

              {serviceRunning ? (
                <>
                  <div className="settings-row">
                    <div>
                      <Label htmlFor="web-service-auto-connect">
                        {t('webService.autoConnectLabel')}
                      </Label>
                      <p className="settings-row__description">
                        {t('webService.autoConnectDescription')}
                      </p>
                    </div>
                    <Switch
                      id="web-service-auto-connect"
                      className="settings-switch"
                      checked={autoConnect}
                      onCheckedChange={(checked: boolean) => {
                        setAutoConnectState(checked);
                        setRemoteAutoConnect(checked);
                      }}
                    />
                  </div>

                  <div className="settings-row">
                    <div>
                      <Label htmlFor="web-service-autostart">
                        {t('webService.autoStartLabel')}
                      </Label>
                      <p className="settings-row__description">
                        {t('webService.autoStartDescription')}
                      </p>
                    </div>
                    <Switch
                      id="web-service-autostart"
                      className="settings-switch"
                      checked={draft.auto_start}
                      onCheckedChange={(checked: boolean) =>
                        commitDraft({
                          ...draftRef.current,
                          auto_start: checked,
                        })
                      }
                    />
                  </div>

                  <div className="settings-row">
                    <div>
                      <Label htmlFor="web-service-lan">
                        {t('webService.allowLanLabel')}
                      </Label>
                      <p className="settings-row__description">
                        {t('webService.allowLanDescription')}
                      </p>
                    </div>
                    <Switch
                      id="web-service-lan"
                      className="settings-switch"
                      checked={Boolean(draft.allow_lan)}
                      onCheckedChange={(checked: boolean) =>
                        commitDraft({ ...draftRef.current, allow_lan: checked })
                      }
                    />
                  </div>
                </>
              ) : null}
            </SettingsSection>
          ) : null}

          {!hostConsole && headlessStatus ? (
            <SettingsSection
              icon={Server}
              title={headlessStatus.host_name || headlessStatus.host_id}
              description={t('webService.headlessHostDescription')}
            >
              <div className="settings-row">
                <div className="min-w-0 flex-1">
                  <Label htmlFor="headless-tunnel-switch">
                    {t('webService.headlessTunnelLabel')}
                  </Label>
                  <p className="settings-row__description break-all font-mono text-xs">
                    {headlessStatus.tunnel?.saved?.find(
                      (item) => item.id === headlessStatus.tunnel?.active_id
                    )?.origin ||
                      (!tunnelEnabled
                        ? t('webService.headlessTunnelDisabled')
                        : headlessStatus.tunnel?.relay_state === 'connected'
                          ? t('webService.headlessTunnelConnected')
                          : headlessStatus.tunnel?.relay_state === 'connecting'
                            ? t('webService.headlessTunnelConnecting')
                            : t('webService.headlessTunnelDisconnected'))}
                  </p>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="h-7 px-2.5 text-xs"
                    disabled={statusBusy || !tunnelEnabled}
                    onClick={() => {
                      setStatusBusy(true);
                      void hostConnectivityApi
                        .reconnectTunnel()
                        .then(() => refreshStatus())
                        .catch((error) =>
                          toast.error(
                            getErrorMessage(
                              error,
                              t('webService.tunnelSaveFailed')
                            )
                          )
                        )
                        .finally(() => setStatusBusy(false));
                    }}
                  >
                    {statusBusy ? (
                      <Loader2
                        className="mr-1 h-3 w-3 animate-spin"
                        aria-hidden="true"
                      />
                    ) : null}
                    {t('common:reconnect')}
                  </Button>
                  <Switch
                    id="headless-tunnel-switch"
                    className="settings-switch"
                    checked={tunnelEnabled}
                    disabled={statusBusy}
                    aria-label={t('webService.headlessTunnelLabel')}
                    onCheckedChange={(checked: boolean) => {
                      setStatusBusy(true);
                      void hostConnectivityApi
                        .setTunnelEnabled(checked)
                        .then(() => refreshStatus())
                        .catch((error) =>
                          toast.error(
                            getErrorMessage(
                              error,
                              t('webService.tunnelSaveFailed')
                            )
                          )
                        )
                        .finally(() => setStatusBusy(false));
                    }}
                  />
                </div>
              </div>
            </SettingsSection>
          ) : null}

          <DevicePairingPanel
            transport={transport}
            hostId={status?.host_id ?? headlessStatus?.host_id}
            hostUrls={
              status?.addresses && status.addresses.length > 0
                ? status.addresses
                : status?.address
                  ? [status.address]
                  : []
            }
            reachability={
              status?.reachability ?? headlessStatus?.endpoints ?? []
            }
            listenAddresses={status?.listen_addresses ?? []}
            serviceRunning={serviceRunning}
            showTunnel={hostConsole}
            onReachabilityChange={() => void refreshStatus()}
          />
        </div>
      ) : null}
    </div>
  );
}
