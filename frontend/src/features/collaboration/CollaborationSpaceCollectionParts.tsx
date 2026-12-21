import { useEffect, useState, type CSSProperties } from 'react';
import '@/components/previews/markdownFileProse.css';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { hostFileSrc, releaseHostFileSrc } from '@/lib/hostAsset';
import { cn } from '@/lib/utils';
import { MemberBotAvatar, type MemberBotAvatarConfig } from './MemberBotAvatar';
import { SPACE_TAG_PRESETS } from './spaceModel';
import i18n from '@/i18n';

export function CollaborationSpaceIcon({
  avatars,
  tagPreset,
  className,
}: {
  avatars: readonly MemberBotAvatarConfig[];
  tagPreset?: (typeof SPACE_TAG_PRESETS)[number];
  className?: string;
}) {
  const isSingle = avatars.length === 1;
  const gridCols = avatars.length > 4 ? 3 : 2;
  const cellCount = gridCols * gridCols;

  return (
    <span
      className={cn(
        'collaboration-space-icon',
        isSingle
          ? 'collaboration-space-icon--single'
          : 'collaboration-space-icon--grid',
        className
      )}
      data-testid="collaboration-space-icon"
      data-tag-color={tagPreset?.id}
      data-grid-size={isSingle ? 1 : cellCount}
      style={
        tagPreset
          ? ({
              '--space-icon-bg': `hsl(${tagPreset.hue})`,
              backgroundColor: `hsl(${tagPreset.hue})`,
            } as CSSProperties)
          : undefined
      }
      aria-hidden="true"
    >
      {isSingle ? (
        <MemberBotAvatar
          config={avatars[0]}
          animated={false}
          className="collaboration-space-icon-single-avatar"
        />
      ) : (
        <span
          className={cn(
            'collaboration-space-icon-grid',
            gridCols === 3
              ? 'collaboration-space-icon-grid--3x3'
              : 'collaboration-space-icon-grid--2x2'
          )}
        >
          {Array.from({ length: cellCount }, (_, index) => {
            const avatar = avatars[index];
            return (
              <span
                key={index}
                className="collaboration-space-icon-cell"
                data-testid="collaboration-space-icon-cell"
              >
                {avatar ? (
                  <MemberBotAvatar
                    config={avatar}
                    animated={false}
                    className="collaboration-space-icon-cell-avatar"
                  />
                ) : null}
              </span>
            );
          })}
        </span>
      )}
    </span>
  );
}

export const SPACE_COLLECTION_MAX_BYTES = 200 * 1024 * 1024;
export const COLLECTION_POLL_MS = 2500;

export type SpaceCollectionReadRecord = {
  reader_key?: string;
  reader_kind?: string;
  reader_conversation_id?: string | null;
  reader_nickname: string;
  read_count?: number;
  first_read_at?: string;
  last_read_at?: string;
  read_at?: string;
};

export type SpaceCollectionItemRecord = {
  id: string;
  space_id: string;
  project_id: string;
  creator_conversation_id?: string | null;
  creator_nickname: string;
  item_kind?: 'text' | 'image' | 'file' | string;
  kind?: 'text' | 'image' | 'file' | string;
  file_name?: string;
  name?: string;
  file_path: string;
  mime_type?: string | null;
  byte_size: number;
  note: string;
  created_at: string;
  text_content?: string | null;
  read_receipts?: SpaceCollectionReadRecord[];
  reads?: SpaceCollectionReadRecord[];
};

export type SpaceMemoryFactRecord = {
  id: number;
  memberId?: string;
  member_id?: string;
  content: string;
  scope: string;
  sourceThreadId?: string | null;
  source_thread_id?: string | null;
  origin: string;
  updatedAt?: string;
  updated_at?: string;
};

export type SpaceMemoryTopicRecord = {
  topic: string;
  title: string;
  summary?: string;
  preview?: string;
  content?: string;
  charCount?: number;
  char_count?: number;
  byteSize?: number;
  byte_size?: number;
  updatedAt?: string;
  updated_at?: string;
  filePath?: string;
  file_path?: string;
};

export type SpaceMemoryJournalRecord = {
  id: string;
  ts: string;
  spaceId?: string;
  actor: string;
  op: string;
  scope: string;
  target: string;
  before?: string | null;
  after?: string | null;
};

export type SpaceMemorySummarySection = {
  id: string;
  title: string;
  items: string[];
};

export type SpaceMemorySummaryCard = {
  sections: SpaceMemorySummarySection[];
  charCount?: number;
  char_count?: number;
  budgetChars?: number;
  budget_chars?: number;
  updatedAt?: string;
  updated_at?: string;
};

export type SpaceMemoryViewPayload = {
  spaceId?: string;
  memberId?: string | null;
  memoryFilePath?: string;
  memory_file_path?: string;
  summary?: SpaceMemorySummaryCard;
  facts?: SpaceMemoryFactRecord[];
  topics?: SpaceMemoryTopicRecord[];
  journal?: SpaceMemoryJournalRecord[];
  excludedCollectionIds?: string[];
  excluded_collection_ids?: string[];
};

export type SpaceCollectionPanelParams = {
  spaceId: string;
  spaceName?: string;
  spaceAvatars?: MemberBotAvatarConfig[];
  tagColorId?: string;
  projectId?: string;
  workspaceId?: string;
  workspacePath?: string;
  variant?: 'group' | 'assistant';
  memberId?: string;
  conversationId?: string;
  memberAvatar?: MemberBotAvatarConfig;
  initialTab?: 'details' | 'collection' | 'tasks' | 'members' | 'customize';
  initialTaskCreateKind?: 'event' | 'schedule' | null;
  navigationNonce?: number;
  originThreadId?: string | null;
};

export function spaceCollectionPreviewPanelId(spaceId: string): string {
  return `collaboration-collection:${spaceId}`;
}

export function formatCollectionTime(iso: string): string {
  if (!iso) return '-';
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return iso;
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${parsed.getFullYear()}-${pad(parsed.getMonth() + 1)}-${pad(parsed.getDate())} ${pad(parsed.getHours())}:${pad(parsed.getMinutes())}`;
}

export function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = typeof reader.result === 'string' ? reader.result : '';
      const commaIndex = result.indexOf(',');
      resolve(commaIndex >= 0 ? result.slice(commaIndex + 1) : result);
    };
    reader.onerror = () =>
      reject(reader.error ?? new Error('Failed to read file'));
    reader.readAsDataURL(file);
  });
}

export function formatScopeLabel(scope: string): string {
  if (scope === 'global') return i18n.t('panels:ui.memory.scopeGlobal');
  if (scope === 'private') return i18n.t('panels:ui.memory.scopePrivate');
  if (scope.startsWith('thread:')) return i18n.t('panels:ui.memory.scopeGroup');
  return scope;
}

export function SpaceCollectionImagePreview({
  filePath,
  name,
}: {
  filePath: string;
  name: string;
}) {
  const panelActions = useOptionalPanelActionsContext();
  const [src, setSrc] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    void hostFileSrc(filePath)
      .then((resolved) => {
        if (active) setSrc(resolved || filePath);
      })
      .catch(() => {
        if (active) setSrc(filePath);
      });
    return () => {
      active = false;
      releaseHostFileSrc(filePath);
    };
  }, [filePath]);

  return (
    <div className="collaboration-collection-image-wrap">
      <button
        type="button"
        className="collaboration-collection-image-btn"
        aria-label={i18n.t('panels:ui.collection.previewImageName', {
          name: name,
        })}
        onClick={() => {
          panelActions?.openImagePreview(src || filePath, { title: name });
        }}
      >
        {src ? <img src={src} alt={name} loading="lazy" /> : null}
      </button>
      <span className="truncate text-xs text-muted-foreground">{name}</span>
    </div>
  );
}
