import type { ExecutorProfileId } from 'shared/types';
import i18n from '@/i18n';

function getDefaultSessionLabel(): string {
  return i18n.t('tasks:composer.defaultSessionLabel', {
    defaultValue: 'Session',
  });
}

type SessionLabelLike = {
  id: string;
  displayName: string;
};

export function getComposerWorkspaceId({
  activeWorktreeId,
  routeWorkspaceId,
  workspaceIdProp,
  sessionWorkspaceId,
  preferSessionWorkspace = false,
}: {
  activeWorktreeId: string | null | undefined;
  routeWorkspaceId: string | null | undefined;
  workspaceIdProp: string | null | undefined;
  sessionWorkspaceId: string | null | undefined;
  preferSessionWorkspace?: boolean;
}): string | null {
  if (preferSessionWorkspace) {
    return (
      sessionWorkspaceId ??
      workspaceIdProp ??
      activeWorktreeId ??
      routeWorkspaceId ??
      null
    );
  }
  return (
    activeWorktreeId ??
    routeWorkspaceId ??
    workspaceIdProp ??
    sessionWorkspaceId ??
    null
  );
}

export function getComposerSessionId({
  isNewSessionMode,
  sessionId,
}: {
  isNewSessionMode: boolean;
  sessionId: string | null | undefined;
}): string | undefined {
  return isNewSessionMode ? undefined : (sessionId ?? undefined);
}

export function getComposerScratchTargetId({
  isNewSessionMode,
  workspaceId,
  sessionId,
}: {
  isNewSessionMode: boolean;
  workspaceId: string | null | undefined;
  sessionId: string | null | undefined;
}): string | undefined {
  return isNewSessionMode
    ? (workspaceId ?? undefined)
    : (sessionId ?? undefined);
}

export function getComposerSessionSelectionNotification({
  sessionId,
  workspaceId,
}: {
  sessionId: string;
  workspaceId: string | null | undefined;
}): {
  sessionId: string;
  workspaceId: string;
} | null {
  if (!workspaceId) return null;
  return { sessionId, workspaceId };
}

export function getCreatedSessionProfileMemoryUpdate({
  sessionId,
  profile,
}: {
  sessionId: string;
  profile: Partial<ExecutorProfileId> | null;
}): {
  sessionId: string;
  profile: ExecutorProfileId;
} | null {
  if (!profile?.executor) return null;
  return { sessionId, profile: profile as ExecutorProfileId };
}

export function truncateComposerSessionLabel(
  label: string,
  maxUnits = 8
): string {
  if (!label) return getDefaultSessionLabel();

  let units = 0;
  let compact = '';

  for (const char of label) {
    const nextUnits = (char.codePointAt(0) ?? 0) > 255 ? 2 : 1;
    if (units + nextUnits > maxUnits) {
      break;
    }
    compact += char;
    units += nextUnits;
  }

  return compact || label;
}

export function getComposerSessionLabels({
  sessions,
  selectedSessionId,
  isNewSessionMode,
}: {
  sessions: readonly SessionLabelLike[];
  selectedSessionId: string | undefined;
  isNewSessionMode: boolean;
}): {
  selectedSessionLabel: string;
  compactSessionLabel: string;
} {
  const defaultLabel = getDefaultSessionLabel();
  if (isNewSessionMode) {
    const label = `${defaultLabel}${sessions.length + 1}`;
    return {
      selectedSessionLabel: label,
      compactSessionLabel: truncateComposerSessionLabel(label),
    };
  }

  const selectedSessionSummary = sessions.find(
    (session) => session.id === selectedSessionId
  );
  const selectedSessionLabel =
    selectedSessionSummary?.displayName ?? defaultLabel;
  const compactSource = selectedSessionSummary?.displayName ?? defaultLabel;

  return {
    selectedSessionLabel,
    compactSessionLabel: truncateComposerSessionLabel(compactSource),
  };
}

export type AutoCreatedComposerSession = {
  sessionId: string;
  executor: string;
};

export type ComposerControlScopeSnapshot = {
  sessionId: string | undefined;
  targetExecutor: string | null | undefined;
  resolvedSessionExecutor: string | null | undefined;
  providerInstanceId?: string | null;
};

export function resolveComposerControlScopeTransition({
  previous,
  current,
  autoCreatedSession,
}: {
  previous: ComposerControlScopeSnapshot | null;
  current: ComposerControlScopeSnapshot;
  autoCreatedSession: AutoCreatedComposerSession | null;
}): {
  shouldReset: boolean;
  shouldPersistToAutoCreatedSession: boolean;
  nextAutoCreatedSession: AutoCreatedComposerSession | null;
} {
  if (!previous) {
    return {
      shouldReset: true,
      shouldPersistToAutoCreatedSession: false,
      nextAutoCreatedSession: autoCreatedSession,
    };
  }

  const unchanged =
    previous.sessionId === current.sessionId &&
    previous.targetExecutor === current.targetExecutor &&
    previous.resolvedSessionExecutor === current.resolvedSessionExecutor &&
    (previous.providerInstanceId ?? null) ===
      (current.providerInstanceId ?? null);
  if (unchanged) {
    return {
      shouldReset: false,
      shouldPersistToAutoCreatedSession: false,
      nextAutoCreatedSession: autoCreatedSession,
    };
  }

  if (
    autoCreatedSession &&
    current.sessionId === autoCreatedSession.sessionId &&
    current.targetExecutor === autoCreatedSession.executor &&
    (current.resolvedSessionExecutor == null ||
      current.resolvedSessionExecutor === autoCreatedSession.executor)
  ) {
    const isInitialActivation = previous.sessionId === undefined;
    const isHydrated =
      current.resolvedSessionExecutor === autoCreatedSession.executor;
    return {
      shouldReset: false,
      shouldPersistToAutoCreatedSession: isInitialActivation,
      nextAutoCreatedSession: isHydrated ? null : autoCreatedSession,
    };
  }

  return {
    shouldReset: true,
    shouldPersistToAutoCreatedSession: false,
    nextAutoCreatedSession: null,
  };
}

export function persistPendingSessionControls({
  conversationId,
  selectedMode,
  selectedConfigValues,
  setSessionMode,
  setSessionConfigOption,
}: {
  conversationId: string;
  selectedMode: string | null;
  selectedConfigValues: Record<string, string>;
  setSessionMode: (args: {
    conversationId: string;
    modeId: string;
  }) => Promise<unknown>;
  setSessionConfigOption: (args: {
    conversationId: string;
    key: string;
    value: string;
  }) => Promise<unknown>;
}): void {
  if (selectedMode) {
    void setSessionMode({ conversationId, modeId: selectedMode }).catch(
      () => {}
    );
  }
  for (const [key, value] of Object.entries(selectedConfigValues)) {
    if (!key || !value) continue;
    void setSessionConfigOption({ conversationId, key, value }).catch(() => {});
  }
}
