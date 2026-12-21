import { act, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import debuggerManifest from '../../../../plugins/tauri-ui-debugger/.dimo-plugin/plugin.json';
import { PluginSchemaSettingsForm } from './PluginSchemaSettingsForm';

const initialLanguage = i18n.language;

describe('PluginSchemaSettingsForm localization', () => {
  afterEach(async () => {
    await act(async () => {
      await i18n.changeLanguage(initialLanguage);
    });
  });

  it('localizes official plugin fields and keeps the heading of the page', async () => {
    const callHost = vi.fn().mockResolvedValue({});

    await act(async () => {
      await i18n.changeLanguage('en');
    });
    const { container, rerender } = render(
      <PluginSchemaSettingsForm
        pluginId={debuggerManifest.id}
        title="Shortcuts"
        schema={debuggerManifest.config.schema}
        callHost={callHost}
      />
    );

    expect(await screen.findByText('Show floating button')).toBeVisible();
    expect(screen.getByText('Shortcuts')).toBeVisible();
    expect(container.textContent).not.toMatch(/[\u3400-\u9fff]/u);

    await act(async () => {
      await i18n.changeLanguage('zh-CN');
    });
    rerender(
      <PluginSchemaSettingsForm
        pluginId={debuggerManifest.id}
        title="Shortcuts"
        schema={debuggerManifest.config.schema}
        callHost={callHost}
      />
    );

    expect(await screen.findByText('显示悬浮球')).toBeVisible();
    expect(screen.getByText('Shortcuts')).toBeVisible();
  });
});
