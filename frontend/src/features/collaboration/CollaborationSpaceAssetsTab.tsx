import { useTranslation } from 'react-i18next';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import {
  Bookmark,
  BookOpen,
  Brain,
  Check,
  ChevronDown,
  Copy,
  ExternalLink,
  History,
  Link2,
  Pencil,
  Plus,
  Trash2,
  Upload,
  X,
} from 'lucide-react';

import { AstryxMarkdown } from '@/components/NormalizedConversation/AstryxMarkdown';
import { AttachmentFileCard } from '@/components/NormalizedConversation/attachments/AttachmentFileCard';
import '@/components/previews/markdownFileProse.css';
import { Button } from '@/components/ui/button';
import {
  ContextCardSourcePill,
  resolveContextCardSourceMeta,
} from '@/components/ui/context-cards';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { cn } from '@/lib/utils';
import { MemberBotAvatar } from './MemberBotAvatar';
import { displayName, isHumanPersonLabel } from './spaceModel';
import i18n from '@/i18n';

import {
  SpaceCollectionImagePreview,
  formatCollectionTime,
  formatScopeLabel,
  type SpaceCollectionItemRecord,
} from './CollaborationSpaceCollectionParts';

export function CollaborationSpaceAssetsTab(props: any) {
  const { t } = useTranslation('panels');
  const {
    addFactOpen,
    addFormOpen,
    addTopicOpen,
    assetTab,
    batchDeleteMode,
    budgetChars,
    charCount,
    collapsedItemIds,
    detailsTab,
    editingFactDraft,
    editingFactId,
    editingNoteDraft,
    editingNoteItemId,
    error,
    excludedCollectionIds,
    expandedReadItemIds,
    expandedTopicSlugs,
    fileInputRef,
    getAvatar,
    handleAddFactSubmit,
    handleAddFiles,
    handleAddTextSubmit,
    handleAddTopicSubmit,
    handleCopyItem,
    handleDeleteFact,
    handleDeleteItem,
    handleDeleteSelectedItems,
    handleDeleteTopic,
    handleSaveFactEdit,
    handleSaveNote,
    handleToggleCollectionIndexed,
    isAssistant,
    isNearBudget,
    items,
    loading,
    memoryFacts,
    memoryJournal,
    memorySummary,
    memoryTopics,
    newFactContent,
    newFactScope,
    noteInput,
    panelActions,
    savingNoteItemId,
    selectedItemId,
    selectedItemIds,
    setAddFactOpen,
    setAddFormOpen,
    setAddTopicOpen,
    setAssetTab,
    setBatchDeleteMode,
    setEditingFactDraft,
    setEditingFactId,
    setEditingNoteDraft,
    setEditingNoteItemId,
    setNewFactContent,
    setNewFactScope,
    setNoteInput,
    setSelectedItemId,
    setShowJournal,
    setTextContent,
    setTextName,
    setTopicContentInput,
    setTopicSlugInput,
    setTopicTitleInput,
    showJournal,
    spaceMembers,
    submitting,
    textContent,
    textName,
    toggleItemCollapsed,
    toggleItemSelected,
    toggleReadLog,
    toggleTopicExpanded,
    topicContentInput,
    topicSlugInput,
    topicTitleInput,
    workspacePath,
  } = props;

  return (
    <>
      {detailsTab === 'collection' ? (
        <div
          className={cn(
            'collaboration-group-details-body collaboration-assets-body',
            isAssistant && 'collaboration-assistant-details-body'
          )}
        >
          <input
            ref={fileInputRef}
            type="file"
            multiple
            className="hidden"
            data-testid="collaboration-collection-file-input"
            onChange={(event) => {
              const files = Array.from(event.target.files ?? []);
              event.target.value = '';
              if (files.length > 0) {
                setAssetTab('collection');
                void handleAddFiles(files);
              }
            }}
          />

          <div
            className="collaboration-assets-toolbar"
            data-testid="collaboration-assets-toolbar"
          >
            <SegmentedControl
              value={assetTab}
              onChange={(val) => {
                setAssetTab(val as 'memory' | 'topics' | 'collection');
                setShowJournal(false);
              }}
              label={t('ui.memory.assetCategory')}
              size="sm"
              className="collaboration-compact-segmented collaboration-assets-segmented"
              data-testid="collaboration-assets-segmented"
            >
              <SegmentedControlItem
                value="memory"
                label={t('ui.memory.tabMemory')}
                icon={<Brain className="h-3.5 w-3.5" aria-hidden="true" />}
                data-testid="collaboration-assets-tab-memory"
              />
              <SegmentedControlItem
                value="topics"
                label={t('ui.memory.tabTopics')}
                icon={<BookOpen className="h-3.5 w-3.5" aria-hidden="true" />}
                data-testid="collaboration-assets-tab-topics"
              />
              <SegmentedControlItem
                value="collection"
                label={t('ui.memory.tabCollection')}
                icon={<Bookmark className="h-3.5 w-3.5" aria-hidden="true" />}
                data-testid="collaboration-assets-tab-collection"
              />
            </SegmentedControl>

            <div className="collaboration-assets-toolbar-actions">
              {assetTab === 'memory' ? (
                <>
                  <span
                    className={cn(
                      'collaboration-memory-budget-badge',
                      isNearBudget && 'is-warning'
                    )}
                    data-testid="collaboration-memory-budget"
                  >
                    {charCount} / {budgetChars}
                  </span>
                  <button
                    type="button"
                    className={cn(
                      'collaboration-assets-icon-btn',
                      showJournal && 'is-active'
                    )}
                    data-testid="collaboration-memory-journal-toggle"
                    aria-label={t('ui.memory.changeLog')}
                    title={t('ui.memory.changeLog')}
                    onClick={() => setShowJournal((current: any) => !current)}
                  >
                    <History className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    disabled={submitting}
                    className="collaboration-collection-action-btn"
                    data-testid="collaboration-memory-add-fact-toggle"
                    onClick={() => setAddFactOpen((current: any) => !current)}
                  >
                    <Plus className="mr-1 h-3 w-3" aria-hidden="true" />
                    {t('ui.memory.add')}
                  </Button>
                </>
              ) : assetTab === 'topics' ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  disabled={submitting}
                  className="collaboration-collection-action-btn"
                  data-testid="collaboration-memory-add-topic-toggle"
                  onClick={() => setAddTopicOpen((current: any) => !current)}
                >
                  <Plus className="mr-1 h-3 w-3" aria-hidden="true" />
                  {t('ui.memory.new')}
                </Button>
              ) : (
                <>
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    disabled={submitting}
                    className="collaboration-collection-action-btn"
                    data-testid="collaboration-collection-add-text-toggle"
                    onClick={() => setAddFormOpen((current: any) => !current)}
                  >
                    <Plus className="mr-1 h-3 w-3" aria-hidden="true" />
                    {i18n.t('panels:ui.collection.addText')}
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    disabled={submitting}
                    className="collaboration-collection-action-btn"
                    data-testid="collaboration-collection-upload-file-btn"
                    onClick={() => fileInputRef.current?.click()}
                  >
                    <Upload className="mr-1 h-3 w-3" aria-hidden="true" />
                    {i18n.t('panels:ui.collection.uploadFile')}
                  </Button>
                  <button
                    type="button"
                    className={cn(
                      'collaboration-collection-delete-btn',
                      batchDeleteMode && 'is-active'
                    )}
                    data-testid="collaboration-collection-delete-btn"
                    aria-label={i18n.t('panels:ui.collection.deleteSavedItem')}
                    disabled={submitting || items.length === 0}
                    onClick={(event) => {
                      event.stopPropagation();
                      if (!batchDeleteMode) {
                        setBatchDeleteMode(true);
                        return;
                      }
                      if (selectedItemIds.size > 0) {
                        void handleDeleteSelectedItems();
                      } else {
                        setBatchDeleteMode(false);
                      }
                    }}
                  >
                    <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                </>
              )}
            </div>
          </div>

          {error ? (
            <p
              className="collaboration-error px-3 pt-2 text-xs"
              data-testid="collaboration-collection-error"
            >
              {error}
            </p>
          ) : null}

          <div
            className="collaboration-collection-list"
            data-testid="collaboration-collection-list"
          >
            {assetTab === 'memory' && addFactOpen ? (
              <div
                className="collaboration-collection-add-form"
                data-testid="collaboration-memory-add-fact-form"
              >
                <Textarea
                  aria-label={t('ui.memory.factAria')}
                  value={newFactContent}
                  onChange={(event) => setNewFactContent(event.target.value)}
                  placeholder={t('ui.memory.factPlaceholder')}
                  rows={2}
                  className="min-h-[64px] px-2.5 py-1.5 text-xs"
                  data-testid="collaboration-memory-fact-input"
                />
                <div className="flex items-center justify-between gap-2">
                  {isAssistant ? (
                    <div className="flex items-center gap-1.5 text-xs">
                      <button
                        type="button"
                        className={cn(
                          'collaboration-memory-scope-chip',
                          newFactScope === 'private' && 'is-active'
                        )}
                        onClick={() => setNewFactScope('private')}
                      >
                        {t('ui.memory.scopePrivate')}
                      </button>
                      <button
                        type="button"
                        className={cn(
                          'collaboration-memory-scope-chip',
                          newFactScope === 'global' && 'is-active'
                        )}
                        onClick={() => setNewFactScope('global')}
                      >
                        {t('ui.memory.scopeGlobal')}
                      </button>
                    </div>
                  ) : (
                    <span />
                  )}
                  <div className="flex justify-end gap-1.5">
                    <Button
                      type="button"
                      variant="ghost"
                      size="xs"
                      onClick={() => setAddFactOpen(false)}
                    >
                      {i18n.t('panels:ui.collection.cancel')}
                    </Button>
                    <Button
                      type="button"
                      variant="primary"
                      size="xs"
                      disabled={!newFactContent.trim() || submitting}
                      data-testid="collaboration-memory-submit-fact-btn"
                      onClick={() => {
                        void handleAddFactSubmit();
                      }}
                    >
                      {t('ui.memory.save')}
                    </Button>
                  </div>
                </div>
              </div>
            ) : null}

            {assetTab === 'topics' && addTopicOpen ? (
              <div
                className="collaboration-collection-add-form"
                data-testid="collaboration-memory-add-topic-form"
              >
                <div className="flex gap-1.5">
                  <Input
                    aria-label={t('ui.memory.topicSlugAria')}
                    value={topicSlugInput}
                    onChange={(event) => setTopicSlugInput(event.target.value)}
                    placeholder={t('ui.memory.topicSlugPlaceholder')}
                    className="h-7 flex-1 px-2 text-xs"
                    data-testid="collaboration-memory-topic-slug-input"
                  />
                  <Input
                    aria-label={t('ui.memory.topicTitleAria')}
                    value={topicTitleInput}
                    onChange={(event) => setTopicTitleInput(event.target.value)}
                    placeholder={t('ui.memory.topicTitlePlaceholder')}
                    className="h-7 flex-1 px-2 text-xs"
                    data-testid="collaboration-memory-topic-title-input"
                  />
                </div>
                <Textarea
                  aria-label={t('ui.memory.topicContentAria')}
                  value={topicContentInput}
                  onChange={(event) => setTopicContentInput(event.target.value)}
                  placeholder={t('ui.memory.topicContentPlaceholder')}
                  rows={4}
                  className="text-xs"
                  data-testid="collaboration-memory-topic-content-input"
                />
                <div className="flex justify-end gap-1.5">
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    onClick={() => setAddTopicOpen(false)}
                  >
                    {i18n.t('panels:ui.collection.cancel')}
                  </Button>
                  <Button
                    type="button"
                    variant="primary"
                    size="xs"
                    disabled={
                      !topicSlugInput.trim() ||
                      !topicContentInput.trim() ||
                      submitting
                    }
                    data-testid="collaboration-memory-submit-topic-btn"
                    onClick={() => {
                      void handleAddTopicSubmit();
                    }}
                  >
                    {t('ui.memory.save')}
                  </Button>
                </div>
              </div>
            ) : null}

            {assetTab === 'collection' && addFormOpen ? (
              <div
                className="collaboration-collection-add-form"
                data-testid="collaboration-collection-add-form"
              >
                <Input
                  aria-label={i18n.t('panels:ui.collection.savedItemName')}
                  value={textName}
                  onChange={(event) => setTextName(event.target.value)}
                  placeholder={i18n.t('panels:ui.collection.nameOptionalEGApi')}
                  className="h-7 px-2 text-xs"
                />
                <Textarea
                  aria-label={i18n.t('panels:ui.collection.savedTextContent')}
                  value={textContent}
                  onChange={(event) => setTextContent(event.target.value)}
                  placeholder={i18n.t('panels:ui.collection.enterTextToSave')}
                  rows={3}
                  className="text-xs"
                />
                <Input
                  aria-label={i18n.t('panels:ui.collection.savedItemNote')}
                  value={noteInput}
                  onChange={(event) => setNoteInput(event.target.value)}
                  placeholder={i18n.t('panels:ui.collection.noteOptional')}
                  className="h-7 px-2 text-xs"
                />
                <div className="flex justify-end gap-1.5">
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    onClick={() => setAddFormOpen(false)}
                  >
                    {i18n.t('panels:ui.collection.cancel')}
                  </Button>
                  <Button
                    type="button"
                    variant="primary"
                    size="xs"
                    disabled={!textContent.trim() || submitting}
                    data-testid="collaboration-collection-submit-text-btn"
                    onClick={() => {
                      void handleAddTextSubmit();
                    }}
                  >
                    {i18n.t('panels:ui.collection.addToGroupSaved')}
                  </Button>
                </div>
              </div>
            ) : null}
            {assetTab === 'memory' ? (
              showJournal ? (
                <section
                  className="collaboration-memory-facts-card"
                  data-testid="collaboration-memory-journal-section"
                >
                  {memoryJournal.length === 0 ? (
                    <div className="collaboration-assets-empty">
                      <History
                        className="h-5 w-5 opacity-40"
                        aria-hidden="true"
                      />
                      <span>{t('ui.memory.noChangesYet')}</span>
                    </div>
                  ) : (
                    <div
                      className="collaboration-memory-journal-list"
                      data-testid="collaboration-memory-journal-list"
                    >
                      {memoryJournal.map((entry: any, idx: any) => (
                        <div
                          key={entry.id ?? `${entry.ts}-${idx}`}
                          className="collaboration-memory-journal-row"
                        >
                          <div className="flex items-center justify-between text-[11px] text-muted-foreground">
                            <span>
                              {entry.op.toUpperCase()}
                              {entry.target ? ` · ${entry.target}` : ''}
                            </span>
                            <span className="tabular-nums">
                              {formatCollectionTime(entry.ts)}
                            </span>
                          </div>
                          {entry.before ? (
                            <div className="text-xs text-muted-foreground line-through">
                              {entry.before}
                            </div>
                          ) : null}
                          {entry.after ? (
                            <div className="text-xs text-foreground">
                              {entry.after}
                            </div>
                          ) : null}
                        </div>
                      ))}
                    </div>
                  )}
                </section>
              ) : memoryFacts.length > 0 ? (
                <section
                  className="collaboration-memory-facts-card"
                  data-testid="collaboration-memory-facts-section"
                >
                  <div
                    className="collaboration-memory-fact-list"
                    data-testid="collaboration-memory-fact-list"
                  >
                    {memoryFacts.map((fact: any) => {
                      const isEditing = editingFactId === fact.id;
                      return (
                        <div
                          key={fact.id}
                          className="collaboration-memory-fact-row"
                          data-testid={`memory-fact-item-${fact.id}`}
                        >
                          {isEditing ? (
                            <div className="collaboration-collection-note-editor">
                              <Input
                                aria-label={t('ui.memory.editFactInputAria')}
                                data-testid={`memory-fact-edit-input-${fact.id}`}
                                value={editingFactDraft}
                                autoFocus
                                className="h-6 flex-1 px-2 text-xs"
                                onChange={(event) =>
                                  setEditingFactDraft(event.target.value)
                                }
                                onKeyDown={(event) => {
                                  if (event.key === 'Enter') {
                                    event.preventDefault();
                                    void handleSaveFactEdit(fact.id);
                                  } else if (event.key === 'Escape') {
                                    event.preventDefault();
                                    setEditingFactId(null);
                                  }
                                }}
                              />
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                className="h-6 w-6 shrink-0"
                                aria-label={t('ui.memory.saveFactEditAria')}
                                data-testid={`memory-fact-save-${fact.id}`}
                                onClick={() => {
                                  void handleSaveFactEdit(fact.id);
                                }}
                              >
                                <Check
                                  className="h-3.5 w-3.5"
                                  aria-hidden="true"
                                />
                              </Button>
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                className="h-6 w-6 shrink-0"
                                aria-label={t('ui.memory.cancelEditAria')}
                                onClick={() => setEditingFactId(null)}
                              >
                                <X className="h-3.5 w-3.5" aria-hidden="true" />
                              </Button>
                            </div>
                          ) : (
                            <>
                              <div className="collaboration-memory-fact-main">
                                <p className="collaboration-memory-fact-text">
                                  {fact.content}
                                </p>
                                <div className="collaboration-memory-fact-meta">
                                  <span className="collaboration-memory-scope-badge">
                                    {formatScopeLabel(fact.scope)}
                                  </span>
                                  <span>
                                    {formatCollectionTime(
                                      fact.updatedAt ?? fact.updated_at ?? ''
                                    )}
                                  </span>
                                </div>
                              </div>
                              <div className="collaboration-memory-fact-actions">
                                <button
                                  type="button"
                                  className="collaboration-collection-copy-btn"
                                  aria-label={t('ui.memory.editFactAria')}
                                  data-testid={`memory-fact-edit-${fact.id}`}
                                  onClick={() => {
                                    setEditingFactId(fact.id);
                                    setEditingFactDraft(fact.content);
                                  }}
                                >
                                  <Pencil
                                    className="h-3 w-3"
                                    aria-hidden="true"
                                  />
                                </button>
                                <button
                                  type="button"
                                  className="collaboration-collection-delete-btn"
                                  aria-label={t('ui.memory.deleteFactAria')}
                                  data-testid={`memory-fact-delete-${fact.id}`}
                                  onClick={() => {
                                    void handleDeleteFact(fact.id);
                                  }}
                                >
                                  <Trash2
                                    className="h-3 w-3"
                                    aria-hidden="true"
                                  />
                                </button>
                              </div>
                            </>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </section>
              ) : memorySummary && memorySummary.sections.length > 0 ? (
                <section
                  className="collaboration-memory-summary-card"
                  data-testid="collaboration-memory-summary-card"
                >
                  <div className="collaboration-memory-summary-sections">
                    {memorySummary.sections.map((sec: any) => (
                      <div
                        key={sec.id}
                        className="collaboration-memory-summary-section"
                      >
                        <h4 className="collaboration-memory-summary-section-title">
                          {sec.title}
                        </h4>
                        <ul className="collaboration-memory-summary-bullets">
                          {sec.items.map((bullet: any, idx: any) => (
                            <li key={idx}>{bullet}</li>
                          ))}
                        </ul>
                      </div>
                    ))}
                  </div>
                </section>
              ) : (
                <div className="collaboration-assets-empty">
                  <Brain className="h-5 w-5 opacity-40" aria-hidden="true" />
                  <span>{t('ui.memory.noMemoriesYet')}</span>
                </div>
              )
            ) : assetTab === 'topics' ? (
              memoryTopics.length > 0 ? (
                <section
                  className="collaboration-memory-facts-card"
                  data-testid="collaboration-memory-topics-section"
                >
                  <div
                    className="collaboration-memory-topic-list"
                    data-testid="collaboration-memory-topic-list"
                  >
                    {memoryTopics.map((topicItem: any) => {
                      const isExpanded = expandedTopicSlugs.has(
                        topicItem.topic
                      );
                      const topicSummary =
                        topicItem.summary ?? topicItem.preview ?? '';
                      const topicBody = topicItem.content ?? topicSummary;
                      const topicFilePath =
                        topicItem.filePath ?? topicItem.file_path ?? '';
                      return (
                        <div
                          key={topicItem.topic}
                          className="collaboration-memory-topic-card"
                          data-testid={`memory-topic-item-${topicItem.topic}`}
                        >
                          <div
                            className="collaboration-memory-topic-header"
                            onClick={() => toggleTopicExpanded(topicItem.topic)}
                          >
                            <div className="collaboration-memory-topic-title-wrap">
                              <span className="truncate font-medium">
                                {topicItem.title}
                              </span>
                              <span className="collaboration-memory-topic-chip">
                                #{topicItem.topic}
                              </span>
                            </div>
                            <div className="collaboration-collection-card-header-right">
                              <span className="text-[11px] text-muted-foreground tabular-nums">
                                {t('ui.memory.charCount', {
                                  count:
                                    topicItem.charCount ??
                                    topicItem.char_count ??
                                    topicBody.length,
                                })}
                              </span>
                              {topicFilePath ? (
                                <button
                                  type="button"
                                  className="collaboration-collection-open-tab-btn"
                                  aria-label={i18n.t(
                                    'panels:ui.collection.openInTab'
                                  )}
                                  title={i18n.t(
                                    'panels:ui.collection.openInTab'
                                  )}
                                  data-testid={`memory-topic-open-tab-${topicItem.topic}`}
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    panelActions?.openFilePreview(
                                      topicFilePath,
                                      {
                                        displayPath:
                                          topicItem.title ||
                                          `${topicItem.topic}.md`,
                                      }
                                    );
                                  }}
                                >
                                  <ExternalLink
                                    className="h-3 w-3"
                                    aria-hidden="true"
                                  />
                                </button>
                              ) : null}
                              <button
                                type="button"
                                className="collaboration-collection-copy-btn"
                                aria-label={t('ui.memory.editTopicAria')}
                                data-testid={`memory-topic-edit-${topicItem.topic}`}
                                onClick={(event) => {
                                  event.stopPropagation();
                                  setTopicSlugInput(topicItem.topic);
                                  setTopicTitleInput(topicItem.title);
                                  setTopicContentInput(topicBody);
                                  setAddTopicOpen(true);
                                }}
                              >
                                <Pencil
                                  className="h-3 w-3"
                                  aria-hidden="true"
                                />
                              </button>
                              <button
                                type="button"
                                className="collaboration-collection-delete-btn"
                                aria-label={t('ui.memory.deleteTopicAria')}
                                data-testid={`memory-topic-delete-${topicItem.topic}`}
                                onClick={(event) => {
                                  event.stopPropagation();
                                  void handleDeleteTopic(topicItem.topic);
                                }}
                              >
                                <Trash2
                                  className="h-3 w-3"
                                  aria-hidden="true"
                                />
                              </button>
                              <ChevronDown
                                className={cn(
                                  'h-3.5 w-3.5 transition-transform text-muted-foreground',
                                  !isExpanded && '-rotate-90'
                                )}
                                aria-hidden="true"
                              />
                            </div>
                          </div>
                          {!isExpanded ? (
                            <p className="collaboration-memory-topic-summary">
                              {topicSummary}
                            </p>
                          ) : (
                            <div
                              className="collaboration-collection-text-content collaboration-collection-markdown-preview mt-1.5"
                              data-testid={`memory-topic-content-${topicItem.topic}`}
                            >
                              <AstryxMarkdown
                                className="markdown-file-prose"
                                value={topicBody}
                                workspacePath={workspacePath}
                              />
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </section>
              ) : (
                <div className="collaboration-assets-empty">
                  <BookOpen className="h-5 w-5 opacity-40" aria-hidden="true" />
                  <span>{t('ui.memory.noTopicsYet')}</span>
                </div>
              )
            ) : loading ? (
              <p className="collaboration-preview-empty">
                {i18n.t('panels:ui.collection.loading')}
              </p>
            ) : items.length === 0 ? (
              <div className="collaboration-assets-empty">
                <Bookmark className="h-5 w-5 opacity-40" aria-hidden="true" />
                <span>
                  {i18n.t('panels:ui.collection.nothingSavedInThisGroup')}
                </span>
              </div>
            ) : (
              items.map((item: any, itemIndex: any) => {
                const isCollapsed = collapsedItemIds.has(item.id);
                const isReadsExpanded = expandedReadItemIds.has(item.id);
                const isEditingNote = editingNoteItemId === item.id;
                const isIndexedInMemory = !excludedCollectionIds.includes(
                  item.id
                );
                const isItemSelected = selectedItemIds.has(item.id);
                const itemKind = item.item_kind ?? item.kind ?? 'file';
                const itemName = item.file_name ?? item.name ?? '';
                const itemReads = item.read_receipts ?? item.reads ?? [];
                const itemTextPreview =
                  item.text_content ??
                  (
                    item as SpaceCollectionItemRecord & {
                      text_preview?: string;
                    }
                  ).text_preview ??
                  itemName;
                const kindLabel =
                  itemKind === 'image'
                    ? i18n.t('panels:ui.collection.image')
                    : itemKind === 'file'
                      ? i18n.t('panels:ui.collection.file')
                      : i18n.t('panels:ui.collection.text');
                const rawCreatorNickname = (item.creator_nickname ?? '').trim();
                const rawCreatorConvId = (
                  item.creator_conversation_id ?? ''
                ).trim();
                const matchedCreatorMember = spaceMembers.find(
                  (member: any) =>
                    (rawCreatorConvId &&
                      String(member.conversation_id ?? '').trim() ===
                        rawCreatorConvId) ||
                    (rawCreatorNickname &&
                      (displayName(member) === rawCreatorNickname ||
                        String(member.nickname ?? '').trim() ===
                          rawCreatorNickname))
                );
                const creatorIsHuman =
                  isHumanPersonLabel(rawCreatorNickname) ||
                  (!rawCreatorNickname &&
                    !rawCreatorConvId &&
                    !matchedCreatorMember);
                const creatorDisplay = creatorIsHuman
                  ? 'User'
                  : rawCreatorNickname ||
                    (matchedCreatorMember
                      ? displayName(matchedCreatorMember)
                      : 'User');
                const sourceMeta = resolveContextCardSourceMeta({
                  itemKind,
                  fileName: itemName,
                  textContent: itemKind === 'text' ? itemTextPreview : '',
                  byteSize: item.byte_size,
                });
                return (
                  <div
                    key={item.id}
                    className="collaboration-collection-item-entry"
                    style={{
                      animation: `fade-up 400ms cubic-bezier(0.23,1,0.32,1) ${Math.min(itemIndex, 6) * 50}ms both`,
                    }}
                  >
                    <article
                      className={cn(
                        'collaboration-collection-card',
                        isCollapsed && 'is-collapsed'
                      )}
                      data-testid={`collection-item-${item.id}`}
                      data-collapsed={isCollapsed ? 'true' : 'false'}
                      data-selected={
                        isItemSelected || selectedItemId === item.id
                          ? 'true'
                          : 'false'
                      }
                    >
                      <div
                        className="collaboration-collection-card-header"
                        onClick={() => {
                          setSelectedItemId(item.id);
                          if (batchDeleteMode) {
                            toggleItemSelected(item.id);
                            return;
                          }
                          toggleItemCollapsed(item.id);
                        }}
                      >
                        <div className="collaboration-collection-card-header-left">
                          {batchDeleteMode ? (
                            <button
                              type="button"
                              role="checkbox"
                              aria-checked={isItemSelected}
                              aria-label={t('ui.memory.selectItemAria', {
                                name: itemName || creatorDisplay,
                              })}
                              data-testid={`collection-item-select-${item.id}`}
                              className={cn(
                                'collaboration-collection-select-checkbox',
                                isItemSelected && 'is-checked'
                              )}
                              onClick={(event) => {
                                event.stopPropagation();
                                toggleItemSelected(item.id);
                              }}
                            >
                              {isItemSelected ? (
                                <Check
                                  className="h-2.5 w-2.5 stroke-[3]"
                                  aria-hidden="true"
                                />
                              ) : null}
                            </button>
                          ) : null}
                          <div
                            className="collaboration-collection-creator"
                            data-testid={`collection-item-creator-${item.id}`}
                          >
                            {!creatorIsHuman ? (
                              <MemberBotAvatar
                                config={getAvatar(
                                  matchedCreatorMember?.conversation_id ??
                                    item.creator_conversation_id,
                                  creatorDisplay,
                                  matchedCreatorMember?.identity_member_id
                                )}
                                className="h-4 w-4 shrink-0"
                              />
                            ) : null}
                            <span className="truncate">{creatorDisplay}</span>
                          </div>
                        </div>
                        <div className="collaboration-collection-card-header-right">
                          {sourceMeta.metricLabel ? (
                            <span className="collaboration-collection-metric tabular-nums">
                              {sourceMeta.metricLabel}
                            </span>
                          ) : null}
                          <span
                            className="collaboration-collection-kind-badge"
                            data-testid={`collection-item-kind-${item.id}`}
                          >
                            {kindLabel}
                          </span>
                          {itemKind === 'text' && item.file_path ? (
                            <button
                              type="button"
                              className="collaboration-collection-open-tab-btn"
                              data-testid={`collection-item-open-tab-${item.id}`}
                              aria-label={i18n.t(
                                'panels:ui.collection.openInTab'
                              )}
                              title={i18n.t('panels:ui.collection.openInTab')}
                              onClick={(event) => {
                                event.stopPropagation();
                                panelActions?.openFilePreview(item.file_path, {
                                  displayPath: itemName || undefined,
                                });
                              }}
                            >
                              <ExternalLink
                                className="h-3.5 w-3.5"
                                aria-hidden="true"
                              />
                            </button>
                          ) : null}
                          {itemKind === 'text' || itemKind === 'image' ? (
                            <button
                              type="button"
                              className="collaboration-collection-copy-btn"
                              data-testid={`collection-item-copy-${item.id}`}
                              aria-label={i18n.t(
                                'panels:ui.collection.copySavedItem'
                              )}
                              onClick={(event) => {
                                event.stopPropagation();
                                void handleCopyItem(item);
                              }}
                            >
                              <Copy
                                className="h-3.5 w-3.5"
                                aria-hidden="true"
                              />
                            </button>
                          ) : null}
                          <button
                            type="button"
                            className="collaboration-collection-delete-btn"
                            data-testid={`collection-item-delete-${item.id}`}
                            aria-label={i18n.t(
                              'panels:ui.collection.deleteSavedItem'
                            )}
                            disabled={submitting}
                            onClick={(event) => {
                              event.stopPropagation();
                              void handleDeleteItem(item.id);
                            }}
                          >
                            <Trash2
                              className="h-3.5 w-3.5"
                              aria-hidden="true"
                            />
                          </button>
                          <button
                            type="button"
                            className="collaboration-collection-collapse-btn"
                            data-testid={`collection-item-collapse-toggle-${item.id}`}
                            aria-expanded={!isCollapsed}
                            aria-label={
                              isCollapsed
                                ? i18n.t('panels:ui.collection.expandSavedItem')
                                : i18n.t(
                                    'panels:ui.collection.collapseSavedItem'
                                  )
                            }
                            onClick={(event) => {
                              event.stopPropagation();
                              toggleItemCollapsed(item.id);
                            }}
                          >
                            <ChevronDown
                              className={cn(
                                'h-3.5 w-3.5 transition-transform',
                                isCollapsed && '-rotate-90'
                              )}
                              aria-hidden="true"
                            />
                          </button>
                        </div>
                      </div>

                      {!isCollapsed ? (
                        <>
                          <div
                            className="collaboration-collection-card-content"
                            data-testid={`collection-item-content-${item.id}`}
                          >
                            {itemKind === 'text' ? (
                              <div
                                className="collaboration-collection-text-content collaboration-collection-markdown-preview"
                                data-testid={`collection-item-markdown-preview-${item.id}`}
                              >
                                <AstryxMarkdown
                                  className="markdown-file-prose"
                                  value={itemTextPreview}
                                  workspacePath={workspacePath}
                                />
                              </div>
                            ) : itemKind === 'image' ? (
                              <SpaceCollectionImagePreview
                                filePath={item.file_path}
                                name={itemName}
                              />
                            ) : (
                              <AttachmentFileCard
                                name={itemName}
                                sizeBytes={item.byte_size}
                                modifiedAt={item.created_at}
                                onClick={() =>
                                  panelActions?.openFilePreview(item.file_path)
                                }
                              />
                            )}
                          </div>

                          <div
                            className="collaboration-collection-note"
                            data-testid={`collection-item-note-${item.id}`}
                          >
                            <span className="collaboration-collection-meta-label">
                              {i18n.t('panels:ui.collection.note')}
                            </span>
                            {isEditingNote ? (
                              <div className="collaboration-collection-note-editor">
                                <Input
                                  aria-label={i18n.t(
                                    'panels:ui.collection.editSavedItemNote'
                                  )}
                                  data-testid={`collection-item-note-input-${item.id}`}
                                  value={editingNoteDraft}
                                  disabled={savingNoteItemId === item.id}
                                  autoFocus
                                  placeholder={i18n.t(
                                    'panels:ui.collection.enterANote'
                                  )}
                                  className="h-6 flex-1 px-2 text-xs"
                                  onChange={(event) =>
                                    setEditingNoteDraft(event.target.value)
                                  }
                                  onKeyDown={(event) => {
                                    if (event.key === 'Enter') {
                                      event.preventDefault();
                                      void handleSaveNote(
                                        item.id,
                                        editingNoteDraft
                                      );
                                    } else if (event.key === 'Escape') {
                                      event.preventDefault();
                                      setEditingNoteItemId(null);
                                    }
                                  }}
                                />
                                <Button
                                  type="button"
                                  variant="ghost"
                                  size="icon"
                                  className="h-6 w-6 shrink-0"
                                  aria-label={i18n.t(
                                    'panels:ui.collection.saveNote'
                                  )}
                                  data-testid={`collection-item-note-save-${item.id}`}
                                  disabled={savingNoteItemId === item.id}
                                  onClick={() => {
                                    void handleSaveNote(
                                      item.id,
                                      editingNoteDraft
                                    );
                                  }}
                                >
                                  <Check
                                    className="h-3.5 w-3.5"
                                    aria-hidden="true"
                                  />
                                </Button>
                                <Button
                                  type="button"
                                  variant="ghost"
                                  size="icon"
                                  className="h-6 w-6 shrink-0"
                                  aria-label={i18n.t(
                                    'panels:ui.collection.cancelNoteEdit'
                                  )}
                                  data-testid={`collection-item-note-cancel-${item.id}`}
                                  disabled={savingNoteItemId === item.id}
                                  onClick={() => setEditingNoteItemId(null)}
                                >
                                  <X
                                    className="h-3.5 w-3.5"
                                    aria-hidden="true"
                                  />
                                </Button>
                              </div>
                            ) : (
                              <button
                                type="button"
                                className="collaboration-collection-note-display"
                                data-testid={`collection-item-note-edit-${item.id}`}
                                aria-label={i18n.t(
                                  'panels:ui.collection.editNote'
                                )}
                                title={i18n.t(
                                  'panels:ui.collection.clickToEditNote'
                                )}
                                onClick={() => {
                                  setEditingNoteItemId(item.id);
                                  setEditingNoteDraft(item.note || '');
                                }}
                              >
                                <span className="truncate">
                                  {item.note ||
                                    i18n.t('panels:ui.collection.none')}
                                </span>
                                <Pencil
                                  className="collaboration-collection-note-edit-icon h-3 w-3 shrink-0"
                                  aria-hidden="true"
                                />
                              </button>
                            )}
                          </div>

                          <div className="collaboration-collection-card-footer">
                            <div className="min-w-0 flex-1">
                              {sourceMeta.sourceLabel ? (
                                <ContextCardSourcePill
                                  badge={sourceMeta.badge}
                                  tone={sourceMeta.tone}
                                  source={sourceMeta.sourceLabel}
                                  interactive={Boolean(
                                    item.file_path && panelActions
                                  )}
                                  data-testid={`collection-item-source-pill-${item.id}`}
                                  onClick={() => {
                                    if (item.file_path) {
                                      panelActions?.openFilePreview(
                                        item.file_path,
                                        {
                                          displayPath: itemName || undefined,
                                        }
                                      );
                                    }
                                  }}
                                />
                              ) : null}
                            </div>
                            <div className="flex shrink-0 items-center gap-1.5">
                              <button
                                type="button"
                                className={cn(
                                  'collaboration-memory-index-toggle',
                                  isIndexedInMemory && 'is-indexed'
                                )}
                                data-testid={`collection-item-index-toggle-${item.id}`}
                                title={
                                  isIndexedInMemory
                                    ? t('ui.memory.indexedTooltip')
                                    : t('ui.memory.notIndexedTooltip')
                                }
                                onClick={() => {
                                  void handleToggleCollectionIndexed(item.id);
                                }}
                              >
                                <Link2
                                  className="h-3 w-3 shrink-0"
                                  aria-hidden="true"
                                />
                                <span>
                                  {isIndexedInMemory
                                    ? t('ui.memory.indexed')
                                    : t('ui.memory.index')}
                                </span>
                              </button>
                              <button
                                type="button"
                                className="collaboration-collection-reads-toggle"
                                data-testid={`collection-item-reads-toggle-${item.id}`}
                                aria-expanded={isReadsExpanded}
                                onClick={() => toggleReadLog(item.id)}
                              >
                                <span>
                                  {i18n.t('panels:ui.collection.readsCount', {
                                    count: itemReads.length,
                                  })}
                                </span>
                                <ChevronDown
                                  className={cn(
                                    'h-3 w-3 transition-transform',
                                    isReadsExpanded && 'rotate-180'
                                  )}
                                  aria-hidden="true"
                                />
                              </button>
                            </div>
                          </div>

                          {isReadsExpanded ? (
                            <div
                              className="collaboration-collection-reads-panel"
                              data-testid={`collection-item-reads-list-${item.id}`}
                            >
                              {itemReads.length === 0 ? (
                                <p className="collaboration-collection-reads-empty">
                                  {i18n.t('panels:ui.collection.noBotReadsYet')}
                                </p>
                              ) : (
                                <ul className="collaboration-collection-reads-list">
                                  {itemReads.map(
                                    (read: any, readIndex: any) => (
                                      <li
                                        key={
                                          read.reader_key ??
                                          read.reader_conversation_id ??
                                          `${item.id}-${readIndex}`
                                        }
                                        className="collaboration-collection-read-row"
                                      >
                                        <span className="collaboration-collection-read-member">
                                          <MemberBotAvatar
                                            config={getAvatar(
                                              read.reader_conversation_id,
                                              read.reader_nickname
                                            )}
                                            className="h-3.5 w-3.5 shrink-0"
                                          />
                                          <span className="truncate">
                                            {read.reader_nickname}
                                          </span>
                                        </span>
                                        <span className="collaboration-collection-read-meta">
                                          {i18n.t(
                                            'panels:ui.collection.readTimes',
                                            { count: read.read_count ?? 1 }
                                          )}{' '}
                                          ·{' '}
                                          {formatCollectionTime(
                                            read.last_read_at ??
                                              read.read_at ??
                                              ''
                                          )}
                                        </span>
                                      </li>
                                    )
                                  )}
                                </ul>
                              )}
                            </div>
                          ) : null}
                        </>
                      ) : null}
                    </article>

                    {!isCollapsed ? (
                      <div className="collaboration-collection-outer-time">
                        <span data-testid={`collection-item-time-${item.id}`}>
                          {formatCollectionTime(item.created_at)}
                        </span>
                      </div>
                    ) : null}
                  </div>
                );
              })
            )}
          </div>

          {assetTab === 'collection' ? (
            <div
              role="button"
              tabIndex={0}
              className="collaboration-collection-dropzone"
              data-testid="collaboration-collection-dropzone"
              onClick={() => fileInputRef.current?.click()}
              onKeyDown={(event) => {
                if (event.key === 'Enter' || event.key === ' ') {
                  event.preventDefault();
                  fileInputRef.current?.click();
                }
              }}
            >
              <Upload className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span>{i18n.t('panels:ui.collection.dragAFileHereOr')}</span>
            </div>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
