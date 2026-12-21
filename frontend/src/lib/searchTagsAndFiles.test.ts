import { describe, expect, it, vi } from 'vitest';

const apiMocks = vi.hoisted(() => ({
  listTags: vi.fn(),
  searchFiles: vi.fn(),
  searchProjectFiles: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  tagsApi: {
    list: apiMocks.listTags,
  },
  searchApi: {
    searchFiles: apiMocks.searchFiles,
  },
  projectsApi: {
    searchFiles: apiMocks.searchProjectFiles,
  },
}));

import i18n from '@/i18n';
import { searchTagsAndFiles } from './searchTagsAndFiles';

describe('searchTagsAndFiles', () => {
  it('includes the built-in review changes tag preset', async () => {
    apiMocks.listTags.mockResolvedValue([]);

    const results = await searchTagsAndFiles('审查', {
      includeTags: true,
      includeFiles: false,
    });

    const reviewTag = results.find(
      (item) => item.type === 'tag' && item.tag?.id === 'builtin:review-changes'
    )?.tag;

    expect(reviewTag?.tag_name).toBe('审查变更');
    expect(reviewTag?.content).toContain('未提交代码变更');
  });

  it('does not reuse cached built-in tags after a language switch', async () => {
    apiMocks.listTags.mockResolvedValue([]);
    const previous = i18n.language;
    const reviewTagName = async () =>
      (
        await searchTagsAndFiles('', { includeTags: true, includeFiles: false })
      ).find((item) => item.tag?.id === 'builtin:review-changes')?.tag
        ?.tag_name;
    try {
      await i18n.changeLanguage('zh-CN');
      const chinese = await reviewTagName();
      await i18n.changeLanguage('en');
      const english = await reviewTagName();
      expect(chinese).toBe('审查变更');
      expect(english).not.toBe(chinese);
      expect(english).not.toMatch(/[\u3400-\u9fff]/);
    } finally {
      await i18n.changeLanguage(previous);
    }
  });
});
