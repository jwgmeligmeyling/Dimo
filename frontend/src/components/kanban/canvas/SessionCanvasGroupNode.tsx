import { memo, useCallback, useState } from 'react';
import {
  NodeResizer,
  type Node,
  type NodeProps,
  type NodeResizerProps,
} from '@xyflow/react';
import { Folder } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import {
  GROUP_COLLAPSED_HEIGHT,
  GROUP_HEADER_HEIGHT,
  groupHeightForRows,
  groupWidthForColumns,
  resolveDisplayGroupName,
} from './canvasGrouping';
import { CARD_HEIGHT, CARD_WIDTH } from './canvasModel';
import { useSessionCanvasView } from './CanvasViewContext';
import { cn } from '@/lib/utils';
import { useCanvasNodeContextMenu } from './useCanvasNodeContextMenu';

export interface SessionCanvasGroupData {
  instanceId: string;
  name: string;
  index: number;
  count: number;
  overflow: number;
  placeholderX?: number;
  placeholderY?: number;
  showAll: boolean;
  collapsed: boolean;
  isRunning?: boolean;
  isReviewing?: boolean;
  minWidth?: number;
  minHeight?: number;
  [key: string]: unknown;
}

export type SessionCanvasGroupFlowNode = Node<
  SessionCanvasGroupData,
  'sessionGroup'
>;

export const SessionCanvasGroupNode = memo(
  function SessionCanvasGroupNode({
    data,
    selected,
  }: NodeProps<SessionCanvasGroupFlowNode>) {
    const { t } = useTranslation(['tasks']);
    const displayName = resolveDisplayGroupName(
      data.name,
      t('hubCanvas.defaultGroupName', { defaultValue: 'Group' })
    );
    const {
      renameGroup,
      toggleGroupShowAll,
      beginGroupResize,
      previewGroupResize,
      resizeGroup,
    } = useSessionCanvasView();
    const [initialName, setInitialName] = useState<string | null>(null);
    const [draft, setDraft] = useState(displayName);
    const collapsed = data.collapsed;
    const { openContextMenu, contextMenuElement } = useCanvasNodeContextMenu({
      instanceId: data.instanceId,
      panelTitle: displayName,
    });
    const handleResizeStart = useCallback<
      NonNullable<NodeResizerProps['onResizeStart']>
    >(() => {
      beginGroupResize(data.instanceId);
    }, [beginGroupResize, data.instanceId]);
    const handleResize = useCallback<NonNullable<NodeResizerProps['onResize']>>(
      (_event, params) => {
        previewGroupResize(data.instanceId, params);
      },
      [data.instanceId, previewGroupResize]
    );
    const handleResizeEnd = useCallback<
      NonNullable<NodeResizerProps['onResizeEnd']>
    >(
      (_event, params) => {
        resizeGroup(data.instanceId, params);
      },
      [data.instanceId, resizeGroup]
    );

    return (
      <div className="relative h-full w-full cursor-grab active:cursor-grabbing">
        <div
          className={cn(
            'canvas-board-units canvas-session-group flex h-full w-full cursor-grab flex-col overflow-hidden border bg-[var(--surface-card-strong)] active:cursor-grabbing',
            collapsed ? 'is-collapsed rounded-full' : 'rounded-xl',
            selected && 'is-selected',
            data.isRunning === true && 'is-running',
            data.isReviewing === true && 'is-reviewing'
          )}
        >
          <div
            className={cn(
              'flex shrink-0 items-center gap-2 px-2.5',
              'canvas-card-drag-handle',
              collapsed ? 'h-full' : undefined
            )}
            style={{
              height: collapsed ? GROUP_COLLAPSED_HEIGHT : GROUP_HEADER_HEIGHT,
            }}
            onContextMenu={openContextMenu}
          >
            <Folder className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            {initialName !== null ? (
              <input
                value={draft}
                className="canvas-group-name-input nodrag nopan min-w-0 flex-1 rounded-md bg-[var(--surface-control)] px-1.5 py-0.5 text-[14px] font-semibold text-[var(--text-strong)] outline-none ring-0"
                autoFocus
                onChange={(event) => setDraft(event.target.value)}
                onBlur={() => {
                  if (draft !== initialName)
                    renameGroup(data.instanceId, draft);
                  setInitialName(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    event.currentTarget.blur();
                  }
                  if (event.key === 'Escape') {
                    setDraft(displayName);
                    setInitialName(null);
                  }
                }}
              />
            ) : (
              <button
                type="button"
                className="min-w-0 flex-1 truncate text-left text-[14px] font-semibold text-[var(--text-strong)]"
                onDoubleClick={(event) => {
                  event.stopPropagation();
                  setDraft(displayName);
                  setInitialName(displayName);
                }}
              >
                {displayName}
              </button>
            )}
            <span className="shrink-0 rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-[10px] text-muted-foreground">
              {data.index}
            </span>
            <span className="shrink-0 text-[10px] text-muted-foreground">
              {data.count}
            </span>
          </div>
          {data.count === 0 &&
          !collapsed &&
          typeof data.placeholderX !== 'number' ? (
            <div className="flex flex-1 items-center justify-center p-4">
              <p className="text-xs text-muted-foreground">
                {t('hubCanvas.emptyGroup')}
              </p>
            </div>
          ) : (
            <div className="min-h-0 flex-1" />
          )}
          {data.overflow > 0 && !collapsed ? (
            <button
              type="button"
              className="nodrag nopan flex h-8 shrink-0 items-center justify-center text-xs text-muted-foreground hover:text-foreground"
              onClick={(event) => {
                event.stopPropagation();
                toggleGroupShowAll(data.instanceId);
              }}
            >
              {data.showAll
                ? t('hubCanvas.collapseGroup')
                : t('hubCanvas.groupOverflow', { count: data.overflow })}
            </button>
          ) : null}
        </div>
        {contextMenuElement}
        {typeof data.placeholderX === 'number' &&
        typeof data.placeholderY === 'number' &&
        !collapsed ? (
          <div
            className="canvas-group-slot pointer-events-none absolute"
            style={{
              left: data.placeholderX,
              top: data.placeholderY,
              width: CARD_WIDTH,
              height: CARD_HEIGHT,
            }}
          />
        ) : null}
        {!collapsed ? (
          <NodeResizer
            isVisible={selected}
            autoScale={false}
            minWidth={data.minWidth ?? groupWidthForColumns(1)}
            minHeight={data.minHeight ?? groupHeightForRows(1)}
            lineClassName="canvas-node-resize-line"
            handleClassName="canvas-node-resize-handle"
            onResizeStart={handleResizeStart}
            onResize={handleResize}
            onResizeEnd={handleResizeEnd}
          />
        ) : null}
      </div>
    );
  },
  (previous, next) =>
    previous.data.instanceId === next.data.instanceId &&
    previous.data.name === next.data.name &&
    previous.data.index === next.data.index &&
    previous.data.count === next.data.count &&
    previous.data.overflow === next.data.overflow &&
    previous.data.placeholderX === next.data.placeholderX &&
    previous.data.placeholderY === next.data.placeholderY &&
    previous.data.showAll === next.data.showAll &&
    previous.data.collapsed === next.data.collapsed &&
    previous.data.isRunning === next.data.isRunning &&
    previous.data.isReviewing === next.data.isReviewing &&
    previous.data.minWidth === next.data.minWidth &&
    previous.data.minHeight === next.data.minHeight &&
    previous.selected === next.selected
);
