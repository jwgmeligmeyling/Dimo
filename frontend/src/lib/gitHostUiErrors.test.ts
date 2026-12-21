import { afterEach, describe, expect, it } from 'vitest';
import i18n from '@/i18n';
import { getGitHostErrorPresentation } from './gitHostUiErrors';

const initialLanguage = i18n.language;

describe('getGitHostErrorPresentation', () => {
  afterEach(async () => {
    await i18n.changeLanguage(initialLanguage);
  });

  it('maps missing remote configuration to a localized explanation', () => {
    expect(
      getGitHostErrorPresentation(
        'Internal error: Invalid repository: No remotes configured',
        'Issues'
      )
    ).toEqual({
      title: '无法加载Issues：当前仓库还没有配置远程仓库。',
      hint: '解决方法：先为仓库添加 origin 等远程地址，例如执行 git remote add origin <仓库地址>，然后再点击刷新。',
    });
  });

  it('falls back to a generic localized message for unknown errors', () => {
    expect(getGitHostErrorPresentation('boom', 'PRs')).toEqual({
      title: '无法加载PRs。',
      hint: 'boom',
    });
  });

  it('localizes GitHub CLI setup/auth errors from app.json in both en and zh-CN', async () => {
    await i18n.changeLanguage('en');
    const enIssues = getGitHostErrorPresentation(
      new Error('GitHub CLI (`gh`) executable not found or not runnable'),
      'Issues'
    );
    expect(enIssues).toEqual({
      title:
        'Unable to load Issues: GitHub CLI (gh) must be installed and signed in',
      hint: 'Install or check GitHub CLI (gh) and sign in to your GitHub account to view this.',
      requiresGhSetup: true,
    });
    expect(`${enIssues?.title ?? ''}${enIssues?.hint ?? ''}`).not.toMatch(
      /[\u3400-\u9fff]/u
    );

    await i18n.changeLanguage('zh-CN');
    const zhPrs = getGitHostErrorPresentation(
      new Error('GitHub CLI (`gh`) executable not found or not runnable'),
      'PRs'
    );
    expect(zhPrs).toEqual({
      title: '暂无法加载 PRs：需要安装并登录 GitHub CLI (gh)',
      hint: '请检查或安装 GitHub CLI (gh)，并完成 GitHub 账号登录后即可查看。',
      requiresGhSetup: true,
    });
  });
});
