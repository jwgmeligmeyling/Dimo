import { BookmarkPlus, Brain, Copy, CornerUpLeft, Forward } from 'lucide-react';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import i18n from '@/i18n';

export type MessageBubbleMenuCopy = {
  reply: string;
  copy: string;
  forwardTo?: string;
  saveToCollection?: string;
  distillMemory?: string;
};

export const MESSAGE_BUBBLE_MENU_COPY: MessageBubbleMenuCopy = {
  get reply() {
    return i18n.t('panels:collabCopy.reply');
  },
  get copy() {
    return i18n.t('panels:collabCopy.copy');
  },
  get forwardTo() {
    return i18n.t('panels:collabCopy.forwardTo', {
      defaultValue: '转发至',
    });
  },
  get saveToCollection() {
    return i18n.t('panels:collabCopy.saveToCollection', {
      defaultValue: '收藏到本空间',
    });
  },
  get distillMemory() {
    return i18n.t('panels:collabCopy.distillMemory', {
      defaultValue: '提炼为记忆',
    });
  },
};

export type BuildMessageBubbleMenuInput = {
  copy?: MessageBubbleMenuCopy;
  onReply: () => void;
  onCopy: () => void;
  onForward?: () => void;
  onSaveToCollection?: () => void;
  onDistillMemory?: () => void;
};

export function buildMessageBubbleMenuItems({
  copy = MESSAGE_BUBBLE_MENU_COPY,
  onReply,
  onCopy,
  onForward,
  onSaveToCollection,
  onDistillMemory,
}: BuildMessageBubbleMenuInput): ProductContextMenuItem[] {
  const items: ProductContextMenuItem[] = [
    {
      id: 'reply',
      label: copy.reply,
      icon: CornerUpLeft,
      onSelect: onReply,
    },
    {
      id: 'copy',
      label: copy.copy,
      icon: Copy,
      onSelect: onCopy,
    },
  ];

  if (onForward) {
    items.push({
      id: 'forward',
      label: copy.forwardTo ?? MESSAGE_BUBBLE_MENU_COPY.forwardTo ?? '',
      icon: Forward,
      onSelect: onForward,
    });
  }

  if (onSaveToCollection || onDistillMemory) {
    items.push({ type: 'separator', id: 'memory-collection-sep' });
    if (onSaveToCollection) {
      items.push({
        id: 'save-to-collection',
        label:
          copy.saveToCollection ??
          MESSAGE_BUBBLE_MENU_COPY.saveToCollection ??
          '',
        icon: BookmarkPlus,
        onSelect: onSaveToCollection,
      });
    }
    if (onDistillMemory) {
      items.push({
        id: 'distill-memory',
        label:
          copy.distillMemory ?? MESSAGE_BUBBLE_MENU_COPY.distillMemory ?? '',
        icon: Brain,
        onSelect: onDistillMemory,
      });
    }
  }

  return items;
}
