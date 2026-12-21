import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { QueryClientContext } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  Check,
  Code2,
  Copy,
  ExternalLink,
  Maximize2,
  Minimize2,
  RotateCcw,
  ShieldCheck,
} from 'lucide-react';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { fileContentKeys } from '@/hooks/useFileContent';
import { useTemporaryFlag } from '@/hooks/useTemporaryFlag';
import { fileTreeApi } from '@/lib/api';
import { buildGeneratedVisualPath } from '@/lib/conversation-rendering/visuals/splitMessageVisualSegments';
import type { VisualCspMode } from '@/lib/conversation-rendering/visuals/visualCsp';
import {
  extractStaticAnchorUrls,
  hasLocalVisualImageReferences,
  inlineLocalVisualImages,
} from '@/lib/conversation-rendering/visuals/visualImages';
import { isCompleteHtmlDocument } from '@/lib/conversation-rendering/visuals/visualShell';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { useVisualTheme } from './useVisualTheme';
import { VisualSandboxFrame } from './VisualSandboxFrame';

export type InlineVisualBlockProps = {
  code?: string;
  filePath?: string;
  displayPath?: string;
  title?: string;
  workspacePath?: string | null;
  standalone?: boolean;
  silentOnError?: boolean;
  onShowSource?: () => void;
};

type PreparedVisualState = {
  sourceHtml: string;
  html: string;
  cspMode: VisualCspMode;
  staticAllowedLinks: ReadonlySet<string>;
};

type PopoverCapableElement = HTMLElement & {
  showPopover?: () => void;
  hidePopover?: () => void;
};

function buildCleanPersistedHtml(rawCode: string): string {
  const trimmed = rawCode.trim();
  if (isCompleteHtmlDocument(trimmed)) {
    return trimmed;
  }
  return `<!DOCTYPE html>\n<html>\n<head>\n<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1">\n</head>\n<body>\n${trimmed}\n</body>\n</html>\n`;
}

/**
 * Full-width inline chat visual container:
 * - Lazy-mounts the sandboxed iframe when near the viewport (`IntersectionObserver`)
 *   and keeps it mounted once visible so interactive state survives scrolling.
 * - Reads workspace `.html` files on demand and live-reloads when React Query
 *   invalidates `fileContentKeys` (deduplicating identical file bytes).
 * - Inlines local workspace images as `data:` URIs and automatically switches
 *   CSP to fail-closed `isolated` mode whenever local images are present.
 * - Exposes a hover/focus toolbar above the visual frame (never occluding content)
 *   and dynamically promotes the frame into Chromium's Top Layer via HTML Popover
 *   API (`popover="auto"`) for zero-reload fullscreen without closed-state popover
 *   side effects.
 */
export const InlineVisualBlock = memo(function InlineVisualBlock({
  code: suppliedCode,
  filePath: suppliedFilePath,
  displayPath: suppliedDisplayPath,
  title: suppliedTitle,
  workspacePath,
  standalone = true,
  silentOnError = false,
  onShowSource,
}: InlineVisualBlockProps) {
  const { t } = useTranslation('conversation');
  const panelActions = useOptionalPanelActionsContext();
  const queryClient = useContext(QueryClientContext);
  const theme = useVisualTheme();

  const shellRef = useRef<HTMLElement | null>(null);
  const persistedInlineKeyRef = useRef<string | null>(null);
  const [copied, triggerCopied] = useTemporaryFlag(1200);
  const [fullscreen, setFullscreen] = useState(false);
  const [reservedHeight, setReservedHeight] = useState<number | null>(null);
  const [reloadTick, setReloadTick] = useState(0);

  // Lazy mount on scroll-into-view; mount immediately when already within the
  // viewport buffer (or in layout-less test environments), and stay mounted
  // once ever visible so interactive state survives scrolling.
  const [hasBeenVisible, setHasBeenVisible] = useState<boolean>(
    () => typeof IntersectionObserver === 'undefined'
  );

  useEffect(() => {
    if (hasBeenVisible) return;
    const node = shellRef.current;
    if (!node || typeof IntersectionObserver === 'undefined') {
      setHasBeenVisible(true);
      return;
    }

    const rect = node.getBoundingClientRect();
    const viewportHeight = window.innerHeight || 800;
    const isLayoutless =
      rect.width === 0 &&
      rect.height === 0 &&
      rect.top === 0 &&
      rect.bottom === 0;
    const isNearViewport =
      rect.top <= viewportHeight + 240 && rect.bottom >= -240;

    if (isLayoutless || isNearViewport) {
      setHasBeenVisible(true);
      return;
    }

    try {
      const observer = new IntersectionObserver(
        (entries) => {
          if (entries.some((entry) => entry.isIntersecting)) {
            setHasBeenVisible(true);
            observer.disconnect();
          }
        },
        { rootMargin: '240px 0px' }
      );
      if (typeof observer.observe !== 'function') {
        setHasBeenVisible(true);
        return;
      }
      observer.observe(node);
      return () => {
        if (typeof observer.disconnect === 'function') {
          observer.disconnect();
        }
      };
    } catch {
      setHasBeenVisible(true);
      return undefined;
    }
  }, [hasBeenVisible]);

  // Subscribe to React Query fileContentKeys invalidations/updates so edits to
  // a workspace visual `.html` file live-reload automatically.
  useEffect(() => {
    if (!queryClient || !suppliedFilePath || suppliedCode !== undefined) {
      return;
    }
    const targetKey = fileContentKeys.byPath(suppliedFilePath);
    const unsubscribe = queryClient.getQueryCache().subscribe((event) => {
      if (event.type !== 'updated') return;
      const actionType = (event as { action?: { type?: string } }).action?.type;
      if (actionType !== 'invalidate' && actionType !== 'success') return;
      const key = event.query.queryKey;
      if (
        Array.isArray(key) &&
        key[0] === targetKey[0] &&
        (key[1] === targetKey[1] || key.length === 1)
      ) {
        setReloadTick((tick) => tick + 1);
      }
    });
    return unsubscribe;
  }, [queryClient, suppliedCode, suppliedFilePath]);

  const resolvedMeta = useMemo(() => {
    if (suppliedFilePath) {
      const display = suppliedDisplayPath ?? suppliedFilePath;
      const fileName = display.split(/[\\/]/).pop() ?? display;
      return {
        filePath: suppliedFilePath,
        displayPath: display,
        title: suppliedTitle ?? fileName,
      };
    }
    const generated = buildGeneratedVisualPath(
      suppliedCode ?? '',
      workspacePath
    );
    return {
      ...generated,
      title: suppliedTitle?.trim() || generated.title,
    };
  }, [
    suppliedCode,
    suppliedDisplayPath,
    suppliedFilePath,
    suppliedTitle,
    workspacePath,
  ]);

  const [loadedFileCode, setLoadedFileCode] = useState<string | null>(null);
  const [fileLoadState, setFileLoadState] = useState<
    'idle' | 'loading' | 'ready' | 'error'
  >(suppliedCode !== undefined ? 'ready' : 'idle');

  useEffect(() => {
    if (suppliedCode !== undefined) {
      setLoadedFileCode(null);
      setFileLoadState('ready');
      return;
    }
    if (!suppliedFilePath || !hasBeenVisible) {
      return;
    }
    let cancelled = false;
    setFileLoadState((prev) => (prev === 'ready' ? 'ready' : 'loading'));
    void fileTreeApi
      .readFile(suppliedFilePath)
      .then((content) => {
        if (!cancelled) {
          setLoadedFileCode((prev) => (prev === content ? prev : content));
          setFileLoadState('ready');
        }
      })
      .catch(() => {
        if (!cancelled) {
          setFileLoadState('error');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [hasBeenVisible, reloadTick, suppliedCode, suppliedFilePath]);

  const rawHtml = suppliedCode ?? loadedFileCode ?? '';

  const needsAsyncImageInlining = useMemo(
    () =>
      Boolean(suppliedFilePath) ||
      hasLocalVisualImageReferences(rawHtml, suppliedFilePath, workspacePath),
    [rawHtml, suppliedFilePath, workspacePath]
  );

  // Inline code without local images is prepared synchronously with zero effect hop.
  const inlinePrepared = useMemo<PreparedVisualState | null>(() => {
    if (needsAsyncImageInlining) return null;
    return {
      sourceHtml: rawHtml,
      html: rawHtml,
      cspMode: 'standard',
      staticAllowedLinks: extractStaticAnchorUrls(rawHtml),
    };
  }, [needsAsyncImageInlining, rawHtml]);

  // File-backed visuals and inline visuals with local image references resolve
  // images asynchronously and wait until ready before mounting the iframe,
  // avoiding blank double-mounts.
  const [filePrepared, setFilePrepared] = useState<PreparedVisualState | null>(
    null
  );

  useEffect(() => {
    if (
      !needsAsyncImageInlining ||
      !hasBeenVisible ||
      fileLoadState !== 'ready'
    ) {
      return;
    }

    let cancelled = false;
    void inlineLocalVisualImages({
      html: rawHtml,
      htmlFilePath: suppliedFilePath,
      workspacePath,
      loadAsset: (path, maxBytes) =>
        fileTreeApi.readBinaryAsset(path, maxBytes),
    }).then((result) => {
      if (cancelled) return;
      setFilePrepared({
        sourceHtml: rawHtml,
        html: result.html,
        cspMode: result.hasInlinedLocalImages ? 'isolated' : 'standard',
        staticAllowedLinks: result.staticAllowedLinks,
      });
    });

    return () => {
      cancelled = true;
    };
  }, [
    fileLoadState,
    hasBeenVisible,
    needsAsyncImageInlining,
    rawHtml,
    suppliedFilePath,
    workspacePath,
  ]);

  const prepared = needsAsyncImageInlining ? filePrepared : inlinePrepared;
  const isPreparedReady =
    Boolean(prepared) && prepared?.sourceHtml === rawHtml && hasBeenVisible;

  const exitFullscreenState = useCallback(() => {
    const node = shellRef.current as PopoverCapableElement | null;
    if (node) {
      node.removeAttribute('popover');
    }
    setFullscreen(false);
    setReservedHeight(null);
  }, []);

  // Sync native Popover light-dismiss / Escape close back to React state.
  useEffect(() => {
    const node = shellRef.current;
    if (!node) return;
    const handleToggle = (event: Event) => {
      const nextState = (event as Event & { newState?: string }).newState;
      if (nextState === 'open') {
        setFullscreen(true);
      } else if (nextState === 'closed') {
        exitFullscreenState();
      }
    };
    node.addEventListener('toggle', handleToggle);
    return () => node.removeEventListener('toggle', handleToggle);
  }, [exitFullscreenState]);

  // Support Escape key close even when Popover API falls back to CSS fullscreen.
  useEffect(() => {
    if (!fullscreen) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      const node = shellRef.current as PopoverCapableElement | null;
      if (
        node &&
        typeof node.hidePopover === 'function' &&
        node.hasAttribute('popover')
      ) {
        try {
          node.hidePopover();
        } catch {
          // Ignore if already closed
        }
      }
      exitFullscreenState();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [exitFullscreenState, fullscreen]);

  const handleToggleFullscreen = useCallback(() => {
    const node = shellRef.current as PopoverCapableElement | null;
    if (fullscreen) {
      if (
        node &&
        typeof node.hidePopover === 'function' &&
        node.hasAttribute('popover')
      ) {
        try {
          node.hidePopover();
        } catch {
          // Ignore if already closed
        }
      }
      exitFullscreenState();
      return;
    }

    if (node) {
      const rect = node.getBoundingClientRect();
      if (rect.height > 0) {
        setReservedHeight(Math.ceil(rect.height));
      }
      if (typeof node.showPopover === 'function') {
        try {
          node.setAttribute('popover', 'auto');
          node.showPopover();
          setFullscreen(true);
          return;
        } catch {
          node.removeAttribute('popover');
        }
      }
    }
    setFullscreen(true);
  }, [exitFullscreenState, fullscreen]);

  const ensureInlineFilePersisted = useCallback(async () => {
    const targetPath = resolvedMeta.filePath;
    if (!targetPath) return '';
    if (suppliedCode !== undefined && !suppliedFilePath) {
      const persistenceKey = `${targetPath}\0${suppliedCode}`;
      if (persistedInlineKeyRef.current !== persistenceKey) {
        try {
          await fileTreeApi.saveFile(
            targetPath,
            buildCleanPersistedHtml(suppliedCode)
          );
          persistedInlineKeyRef.current = persistenceKey;
        } catch {
          // Proceed even if persistence is unavailable in mocked/test environments.
        }
      }
    }
    return targetPath;
  }, [resolvedMeta.filePath, suppliedCode, suppliedFilePath]);

  const handleOpenInTab = useCallback(async () => {
    const targetPath = await ensureInlineFilePersisted();
    if (!targetPath) return;
    panelActions?.openFilePreview(targetPath, {
      displayPath: resolvedMeta.displayPath,
      title: resolvedMeta.displayPath,
    });
  }, [ensureInlineFilePersisted, panelActions, resolvedMeta.displayPath]);

  const handleCopyPath = useCallback(async () => {
    const targetPath = await ensureInlineFilePersisted();
    if (!targetPath) return;
    await writeClipboardViaBridge(targetPath);
    triggerCopied();
  }, [ensureInlineFilePersisted, triggerCopied]);

  const handleReload = useCallback(() => {
    setReloadTick((tick) => tick + 1);
  }, []);

  const cacheKey = useMemo(() => {
    const base =
      suppliedFilePath || resolvedMeta.filePath || resolvedMeta.title;
    return `${base}:${rawHtml.length}`;
  }, [
    rawHtml.length,
    resolvedMeta.filePath,
    resolvedMeta.title,
    suppliedFilePath,
  ]);

  if (fileLoadState === 'error' && !rawHtml.trim()) {
    if (silentOnError) {
      return null;
    }
    return (
      <figure
        ref={shellRef}
        className={`conv-visual-shell${standalone ? ' is-standalone' : ''}`}
        data-testid="inline-visual-block"
        data-file-path={resolvedMeta.filePath}
      >
        <div className="conv-visual-status" role="status">
          <span>
            {t('visual.loadFileFailed', { path: resolvedMeta.displayPath })}
          </span>
          <button
            type="button"
            className="conv-visual-action-btn"
            onClick={handleReload}
          >
            <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{t('visual.retry')}</span>
          </button>
        </div>
      </figure>
    );
  }

  const activeCspMode: VisualCspMode = prepared?.cspMode ?? 'standard';

  return (
    <div
      className="conv-visual-anchor"
      style={
        fullscreen && reservedHeight
          ? { minHeight: `${reservedHeight}px` }
          : undefined
      }
    >
      <figure
        ref={shellRef}
        className={`conv-visual-shell${standalone ? ' is-standalone' : ''}${fullscreen ? ' is-fullscreen' : ''}`}
        data-testid="inline-visual-block"
        data-file-path={resolvedMeta.filePath}
        data-expanded={fullscreen ? 'true' : 'false'}
        data-csp-mode={activeCspMode}
      >
        <div
          className="conv-visual-toolbar"
          role="toolbar"
          aria-label={t('visual.toolbarAria')}
          data-testid="visual-toolbar"
        >
          <div className="conv-visual-toolbar-meta">
            <span
              className="conv-visual-toolbar-title"
              title={resolvedMeta.displayPath}
            >
              {resolvedMeta.title}
            </span>
            {activeCspMode === 'isolated' ? (
              <span
                className="conv-visual-isolated-badge"
                title={t('visual.isolatedTooltip')}
                data-testid="visual-isolated-badge"
              >
                <ShieldCheck className="h-3 w-3" aria-hidden="true" />
                <span>{t('visual.isolated')}</span>
              </span>
            ) : null}
          </div>
          <div className="conv-visual-toolbar-actions">
            {onShowSource ? (
              <button
                type="button"
                className="conv-visual-action-btn"
                onClick={onShowSource}
                title={t('visual.viewSource')}
                aria-label={t('visual.viewSource')}
                data-testid="visual-toggle-source"
              >
                <Code2 className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('visual.source')}</span>
              </button>
            ) : null}
            {suppliedFilePath ? (
              <button
                type="button"
                className="conv-visual-action-btn"
                onClick={handleReload}
                title={t('visual.refreshView')}
                aria-label={t('visual.refreshView')}
                data-testid="visual-reload"
              >
                <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            ) : null}
            <button
              type="button"
              className="conv-visual-action-btn"
              onClick={() => void handleOpenInTab()}
              title={t('visual.openInTab')}
              aria-label={t('visual.openInTab')}
              data-testid="visual-open-tab"
            >
              <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
            </button>
            <button
              type="button"
              className={`conv-visual-action-btn${copied ? ' is-active' : ''}`}
              onClick={() => void handleCopyPath()}
              title={
                copied ? t('visual.pathCopied') : t('visual.copyAbsolutePath')
              }
              aria-label={
                copied ? t('visual.pathCopied') : t('visual.copyAbsolutePath')
              }
              data-testid="visual-copy-path"
            >
              {copied ? (
                <Check className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <Copy className="h-3.5 w-3.5" aria-hidden="true" />
              )}
            </button>
            <button
              type="button"
              className={`conv-visual-action-btn${fullscreen ? ' is-active' : ''}`}
              onClick={handleToggleFullscreen}
              title={
                fullscreen
                  ? t('visual.exitFullscreen')
                  : t('visual.enterFullscreen')
              }
              aria-label={
                fullscreen
                  ? t('visual.exitFullscreen')
                  : t('visual.enterFullscreen')
              }
              aria-pressed={fullscreen}
              data-testid="visual-toggle-fullscreen"
            >
              {fullscreen ? (
                <Minimize2 className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <Maximize2 className="h-3.5 w-3.5" aria-hidden="true" />
              )}
            </button>
          </div>
        </div>

        <div className="conv-visual-canvas">
          {!isPreparedReady || !prepared ? (
            <div className="conv-visual-status" role="status">
              {t('visual.loadingView')}
            </div>
          ) : (
            <VisualSandboxFrame
              html={prepared.html}
              title={resolvedMeta.title || t('visual.htmlViewTitle')}
              cacheKey={cacheKey}
              cspMode={prepared.cspMode}
              staticAllowedLinks={prepared.staticAllowedLinks}
              theme={theme}
              fullscreen={fullscreen}
              onReloadRequest={suppliedFilePath ? handleReload : undefined}
            />
          )}
        </div>
      </figure>
    </div>
  );
});
