import { act, render } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import { desktopShellCall, isLocalDesktopHost } from '@/lib/desktopShell';

import { NativeLanguageSync } from './NativeLanguageSync';

vi.mock('@/lib/desktopShell', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/desktopShell')>()),
  desktopShellCall: vi.fn().mockResolvedValue(null),
  isLocalDesktopHost: vi.fn(),
}));

describe('NativeLanguageSync', () => {
  it('sends the initial and changed UI language to local menus', async () => {
    vi.mocked(isLocalDesktopHost).mockReturnValue(true);
    vi.mocked(desktopShellCall).mockRejectedValueOnce(new Error('unavailable'));
    const { container } = render(<NativeLanguageSync />);
    expect(container).toBeEmptyDOMElement();
    expect(desktopShellCall).toHaveBeenCalledWith('set_ui_language', {
      language: 'zh-CN',
    });
    await act(async () => {
      await i18n.changeLanguage('en');
    });
    expect(desktopShellCall).toHaveBeenLastCalledWith('set_ui_language', {
      language: 'en',
    });
  });

  it('skips web and remote hosts', () => {
    vi.mocked(desktopShellCall).mockClear();
    vi.mocked(isLocalDesktopHost).mockReturnValue(false);
    render(<NativeLanguageSync />);
    expect(desktopShellCall).not.toHaveBeenCalled();
  });
});
