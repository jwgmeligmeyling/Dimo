import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import i18n from '@/i18n';
import {
  resolveDisplayGroupName,
  importSessionsAsGroup,
  uniqueGroupName,
} from './canvasGrouping';
import { SessionCanvasGroupNode } from './SessionCanvasGroupNode';

vi.mock('@xyflow/react', () => ({
  Handle: () => null,
  Position: { Left: 'left', Right: 'right', Top: 'top', Bottom: 'bottom' },
  NodeResizer: () => null,
}));

const renameGroup = vi.fn();
vi.mock('./CanvasViewContext', () => ({
  useSessionCanvasView: () => ({
    renameGroup,
    toggleGroupShowAll: vi.fn(),
    previewGroupResize: vi.fn(),
    beginGroupResize: vi.fn(),
    resizeGroup: vi.fn(),
  }),
}));

const openContextMenu = vi.fn();
vi.mock('./useCanvasNodeContextMenu', () => ({
  useCanvasNodeContextMenu: () => ({
    openContextMenu,
    contextMenuElement: null,
  }),
}));

describe('SessionCanvasGroupNode', () => {
  it('uses a compact header with a larger black group name', () => {
    const { container } = render(
      <SessionCanvasGroupNode
        id="group-1"
        data={{
          instanceId: 'g1',
          name: '分组',
          index: 1,
          count: 2,
          overflow: 0,
          showAll: false,
          collapsed: false,
          isRunning: true,
        }}
        selected
        type="sessionGroup"
        dragging={false}
        draggable
        selectable
        deletable
        zIndex={1}
        isConnectable={false}
        positionAbsoluteX={0}
        positionAbsoluteY={0}
      />
    );

    const name = screen.getByRole('button', { name: '分组' });
    expect(name).toHaveClass('text-[14px]', 'text-[var(--text-strong)]');
    expect(name).not.toHaveClass('nodrag');
    expect(name.parentElement).toHaveStyle({ height: '32px' });
    expect(container.querySelector('.canvas-session-group')).toHaveClass(
      'is-selected',
      'is-running',
      'cursor-grab'
    );
    fireEvent.contextMenu(container.querySelector('.canvas-card-drag-handle')!);
    expect(openContextMenu).toHaveBeenCalledOnce();
  });

  it('marks a group for review breathing when a child needs review', () => {
    const { container } = render(
      <SessionCanvasGroupNode
        id="group-1"
        data={{
          instanceId: 'g1',
          name: '分组',
          index: 1,
          count: 2,
          overflow: 0,
          showAll: false,
          collapsed: false,
          isReviewing: true,
        }}
        selected={false}
        type="sessionGroup"
        dragging={false}
        draggable
        selectable
        deletable
        zIndex={1}
        isConnectable={false}
        positionAbsoluteX={0}
        positionAbsoluteY={0}
      />
    );

    expect(container.querySelector('.canvas-session-group')).toHaveClass(
      'is-reviewing'
    );
  });

  it('uses a thin dark name field while renaming', async () => {
    const user = userEvent.setup();
    render(
      <SessionCanvasGroupNode
        id="group-1"
        data={{
          instanceId: 'g1',
          name: '分组',
          index: 1,
          count: 0,
          overflow: 0,
          showAll: false,
          collapsed: false,
        }}
        selected
        type="sessionGroup"
        dragging={false}
        draggable
        selectable
        deletable
        zIndex={1}
        isConnectable={false}
        positionAbsoluteX={0}
        positionAbsoluteY={0}
      />
    );

    await user.dblClick(screen.getByRole('button', { name: '分组' }));
    expect(screen.getByDisplayValue('分组')).toHaveClass(
      'canvas-group-name-input'
    );
  });

  it('localizes stored default group names from either language while keeping custom names verbatim', async () => {
    const previousLang = i18n.language;
    try {
      await i18n.changeLanguage('en');
      expect(resolveDisplayGroupName('分组')).toBe('Group');
      expect(resolveDisplayGroupName('分组_2')).toBe('Group_2');
      expect(resolveDisplayGroupName('Sprint A')).toBe('Sprint A');

      const { rerender } = render(
        <SessionCanvasGroupNode
          id="group-1"
          data={{
            instanceId: 'g1',
            name: '分组',
            index: 1,
            count: 2,
            overflow: 0,
            showAll: false,
            collapsed: false,
          }}
          selected={false}
          type="sessionGroup"
          dragging={false}
          draggable
          selectable
          deletable
          zIndex={1}
          isConnectable={false}
          positionAbsoluteX={0}
          positionAbsoluteY={0}
        />
      );
      const existing = importSessionsAsGroup([], ['a'], 'Group', {
        x: 0,
        y: 0,
      });
      expect(uniqueGroupName('分组', existing)).toBe('分组_1');
      fireEvent.doubleClick(screen.getByRole('button', { name: 'Group' }));
      fireEvent.blur(screen.getByRole('textbox'));
      expect(renameGroup).not.toHaveBeenCalled();
      expect(screen.getByRole('button', { name: 'Group' })).toBeInTheDocument();

      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
      expect(resolveDisplayGroupName('Group')).toBe('分组');
      expect(resolveDisplayGroupName('Group_3')).toBe('分组_3');

      rerender(
        <SessionCanvasGroupNode
          id="group-1"
          data={{
            instanceId: 'g1',
            name: 'Group',
            index: 1,
            count: 2,
            overflow: 0,
            showAll: false,
            collapsed: false,
          }}
          selected={false}
          type="sessionGroup"
          dragging={false}
          draggable
          selectable
          deletable
          zIndex={1}
          isConnectable={false}
          positionAbsoluteX={0}
          positionAbsoluteY={0}
        />
      );
      expect(screen.getByRole('button', { name: '分组' })).toBeInTheDocument();
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLang);
      });
    }
  });
});
