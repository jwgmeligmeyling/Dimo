import { describe, expect, it } from 'vitest';

import i18n from '@/i18n';
import computerUseManifest from '../../../../plugins/computer-use/.dimo-plugin/plugin.json';
import debuggerManifest from '../../../../plugins/tauri-ui-debugger/.dimo-plugin/plugin.json';
import voiceManifest from '../../../../plugins/voice-input/.dimo-plugin/plugin.json';
import developmentContent from '../../../../plugins/plugin-development/.dimo-plugin/content.index.json';
import { localizedContentTitle } from './officialPluginContentCatalog';

import {
  isOpenSourcePluginOrigin,
  officialConfigFieldCopy,
  officialContributionLabel,
  officialPluginName,
  officialPluginReadme,
  officialPluginSummary,
  pluginCanUninstall,
  pluginInstallSource,
  pluginSourceLabel,
} from './officialPlugins';

const t = i18n.getFixedT('zh-CN', 'settings');
const en = i18n.getFixedT('en', 'settings');

describe('official plugin presentation', () => {
  it('translates debugger settings while preserving manifest enum values', () => {
    const { id, name, description, config } = debuggerManifest;
    expect(officialPluginName(id, name, en)).toBe('UI Debugger');
    expect(officialPluginName(id, name, t)).toBe(name);
    expect(officialPluginReadme(id, '', en)).toContain('# UI Debugger');
    expect(officialPluginReadme(id, '', t)).toContain('# UI 调试器');
    expect(officialPluginSummary(id, description, en)).not.toMatch(/[一-鿿]/);
    expect(officialPluginSummary(id, description, t)).toBe(description);
    for (const [field, schema] of Object.entries(config.schema.properties)) {
      const english = officialConfigFieldCopy(id, field, schema, en);
      const chinese = officialConfigFieldCopy(id, field, schema, t);
      expect(chinese.title).toBe(schema.title);
      expect(chinese.description).toBe(schema.description);
      expect(english.title + english.description).not.toMatch(/[一-鿿]/);
      if ('enum' in schema)
        for (const value of schema.enum) {
          expect(chinese.enumLabel(value)).toBe(value);
          expect(english.enumLabel(value)).not.toMatch(/[一-鿿]/);
        }
    }
  });

  it('localizes official command and status titles in the palette and content browser', () => {
    for (const manifest of [
      computerUseManifest,
      debuggerManifest,
      voiceManifest,
    ]) {
      for (const item of manifest.integrations) {
        const title =
          'label' in item
            ? item.label
            : 'title' in item
              ? item.title
              : undefined;
        if (!title) continue;
        const english = officialContributionLabel(
          manifest.id,
          item.id,
          title,
          en
        );
        expect(english).not.toMatch(/[一-鿿]/);
        expect(officialContributionLabel(manifest.id, item.id, title, t)).toBe(
          title
        );
        expect(
          officialContributionLabel('third.party', item.id, title, en)
        ).toBe(title);
        const path = `app/${item.kind === 'app.status' ? 'status' : 'commands'}/${item.id}.md`;
        expect(localizedContentTitle({ path, title }, en, manifest.id)).toBe(
          english
        );
      }
    }
  });

  it('localizes plugin development references without replacing custom titles', () => {
    for (const doc of developmentContent.items) {
      expect(localizedContentTitle(doc, en)).not.toMatch(/[一-鿿]/);
      expect(localizedContentTitle(doc, t)).toBe(doc.title);
      expect(localizedContentTitle({ ...doc, title: 'Custom' }, en)).toBe(
        'Custom'
      );
    }
  });

  it('localizes official plugin names in the active locale', () => {
    expect(officialPluginName('dimo.office', 'fallback', t)).toBe('办公套件');
    expect(officialPluginName('dimo.workflow-creator', 'fallback', t)).toBe(
      'DAG 工作流编辑器'
    );
    expect(officialPluginName('dimo.session-enhance', 'fallback', t)).toBe(
      '会话增强'
    );
    expect(officialPluginName('dimo.plugin-development', 'fallback', t)).toBe(
      '插件开发'
    );
    expect(officialPluginName('dimo.science', 'fallback', t)).toBe('科学研究');
    expect(officialPluginName('dimo-plugin-computer-use', 'fallback', t)).toBe(
      '电脑控制'
    );
    expect(officialPluginName('dimo.code-completion', 'fallback', t)).toBe(
      'AI代码补全'
    );
    expect(officialPluginName('code-completion', 'fallback', t)).toBe(
      'AI代码补全'
    );
    expect(officialPluginName('third.party', 'Drawio', t)).toBe('Drawio');
    expect(officialPluginName('dimo.office', 'fallback', en)).toBe(
      'Dimo Office'
    );
    expect(officialPluginName('dimo.workflow-creator', 'fallback', en)).toBe(
      'Dimo Workflow Creator'
    );
    expect(officialPluginName('dimo.session-enhance', 'fallback', en)).toBe(
      'Session Enhance'
    );
    expect(officialPluginName('dimo.plugin-development', 'fallback', en)).toBe(
      'Plugin Development'
    );
    expect(officialPluginName('dimo.science', 'fallback', en)).toBe(
      'Scientific Research'
    );
    expect(officialPluginName('dimo-plugin-computer-use', 'fallback', en)).toBe(
      'Computer Use'
    );
    expect(officialPluginName('dimo.code-completion', 'fallback', en)).toBe(
      'AI Code Completion'
    );
  });

  it('localizes official config labels without rewriting user plugins', () => {
    const official = officialConfigFieldCopy(
      'dimo.workflow-creator',
      'defaultCompletionPolicy',
      { title: 'Default Agent Step completion' },
      t
    );
    expect(official.title).toBe('默认 Agent 步骤完成方式');
    expect(official.enumLabel('manual')).toBe('手动确认');

    const thirdParty = officialConfigFieldCopy(
      'third.party',
      'theme',
      { title: 'Theme', description: 'Color theme' },
      t
    );
    expect(thirdParty.title).toBe('Theme');
    expect(thirdParty.description).toBe('Color theme');
  });

  it('classifies install source from the plugin record', () => {
    expect(pluginInstallSource({ builtin: true, sourceKind: 'builtin' })).toBe(
      'builtin'
    );
    expect(
      pluginInstallSource({ builtin: false, sourceKind: 'developer_link' })
    ).toBe('linked');
    expect(
      pluginInstallSource({ builtin: false, sourceKind: 'snapshot' })
    ).toBe('installed');
    expect(pluginSourceLabel('builtin', t)).toBe('内置');
    expect(officialPluginSummary('dimo.office', 'package fallback', t)).toBe(
      '在 Dimo 中创建、编辑、分析和预览 DOCX、XLSX 与 PPTX 文件。'
    );
  });

  it('exposes package structure only for public repository origins', () => {
    expect(isOpenSourcePluginOrigin({ sourceKind: 'github' })).toBe(true);
    expect(
      isOpenSourcePluginOrigin({ sourceKind: 'upload', showTree: true })
    ).toBe(true);
    expect(
      isOpenSourcePluginOrigin({
        sourceKind: 'marketplace',
        sourceShowTree: false,
        sourceOrigin: 'https://github.com/acme/notes',
      })
    ).toBe(false);
    expect(
      isOpenSourcePluginOrigin({
        sourceKind: 'marketplace',
        sourceOrigin: 'https://github.com/acme/notes',
      })
    ).toBe(true);
    expect(isOpenSourcePluginOrigin({ sourceKind: 'snapshot' })).toBe(false);
    expect(isOpenSourcePluginOrigin({ sourceKind: 'archive' })).toBe(false);
    expect(isOpenSourcePluginOrigin({ sourceKind: 'official' })).toBe(false);
    expect(isOpenSourcePluginOrigin({ sourceKind: 'builtin' })).toBe(false);
    expect(
      isOpenSourcePluginOrigin({
        sourceKind: 'marketplace',
        sourceOrigin: 'https://vibex.xforever.xin/marketplace/dimo/office',
      })
    ).toBe(false);
    expect(
      isOpenSourcePluginOrigin({
        sourceKind: 'marketplace',
        sourceOrigin: 'https://dimo-ai.com/marketplace/dimo/office',
      })
    ).toBe(false);
  });

  it('allows uninstall only for non-builtin packages that support it', () => {
    expect(
      pluginCanUninstall({
        builtin: false,
        sourceKind: 'archive',
        uninstallSupported: true,
      })
    ).toBe(true);
    expect(
      pluginCanUninstall({
        builtin: false,
        sourceKind: 'developer_link',
      })
    ).toBe(true);
    expect(pluginCanUninstall({ builtin: true, sourceKind: 'builtin' })).toBe(
      true
    );
    expect(
      pluginCanUninstall({
        builtin: false,
        sourceKind: 'snapshot',
        uninstallSupported: false,
      })
    ).toBe(false);
  });
});
