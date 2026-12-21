import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

import i18n, { loadLocaleBundle, NAMESPACES } from './index';
import { SUPPORTED_LANGUAGES } from '@/lib/uiLanguage';
import {
  ALL_CONNECTOR_CATEGORIES,
  BUILTIN_CONNECTOR_CATALOG,
} from '@/components/connectors/connectorCatalog';
import { buildAutomationAgentPrompt } from '@/components/kanban/automation/automationAgentBridge';
import {
  SESSION_STATUS_LABELS,
  SESSION_STATUS_ORDER,
  getSessionStatusLabel,
} from '@/components/kanban/session-hub/utils';
import { buildCollabDmBootstrapPrompt } from '@/features/collaboration/spaceModelChatList';

const HAN_RE = /[\u3400-\u9fff]/;
const UNICODE_ESCAPE_RE = /\\u(?:[0-9a-fA-F]{4}|\{[0-9a-fA-F]+\})/;
const HTML_ENTITY_RE = /&#(?:x([0-9a-fA-F]+)|(\d+));/g;
const ALLOWED_EN_LANGUAGE_NAMES = new Set(['简体中文', '繁體中文', '中文']);

/**
 * Reviewed allow-list of non-test TS/TSX files that legitimately contain Han
 * string/JSX literals outside `t()` defaultValue arguments. Every entry must
 * state why the Chinese literal is required.
 */
const HAN_LITERAL_ALLOWLIST: Readonly<Record<string, string>> = {
  // Owned by another slice (excluded from this slice; tighten at integration)
  'features/conversation/sessionNoticeCopy.ts': 'owned by another slice',
  'pages/settings/AgentOperationProgress.tsx': 'owned by another slice',
  'pages/settings/useAgentProviderInstances.ts': 'owned by another slice',
  'pages/settings/agentPreflightSnapshot.ts': 'owned by another slice',
  'pages/settings/agentSettingsPreflightHelpers.ts': 'owned by another slice',
  'lib/gitHostUiErrors.ts': 'owned by another slice',

  // Genuine language names and CJK font/formatting data
  'lib/uiLanguage.ts': 'native language name (简体中文) in language selector',
  'pages/settings/ChatChannelSettings.tsx':
    'native language name (简体中文) in channel language option',
  'components/NormalizedConversation/MermaidDiagram.tsx':
    'CJK font family fallback name (思源黑体)',

  // Bilingual prompt/copy/brand tables (both en and zh halves live side-by-side)
  'components/kanban/automation/automationAgentBridge.ts':
    'zh half of bilingual automation agent prompts',
  'components/kanban/automation/automationModels.ts':
    'zh half of bilingual automation trigger templates',
  'components/onboarding/hero/EquationLine.tsx':
    'zh half of bilingual onboarding hero tagline slots',
  'features/bots/automations/scheduleFormat.ts':
    'zh half of bilingual cron schedule formatter',
  'features/collaboration/spaceModelChatList.ts':
    'zh half of bilingual DM bootstrap prompt and human/master matchers',
  'features/collaboration/spaceModelCopyAndTags.ts':
    'zh half of bilingual default Master bot persona prompt',
  'features/host-browser/addressSuggestions.ts':
    'zh brand names in bilingual site table for zh display and cross-language search',
  'features/workflow/useCollaborationBotRoster.ts':
    'zh half of bilingual example workflow bot roster',

  // Cross-language matchers, parsers, aliases, and legacy persisted sentinels
  'components/connectors/connectorCatalog.ts':
    'zh category aliases for normalizing connector metadata',
  'components/kanban/canvas/canvasGroupingCore.ts':
    'legacy zh default group name sentinel (分组) localized at render time',
  'components/tasks/follow-up/ComposerContextFooter.tsx':
    'zh unrestricted permission mode label matcher (完全访问)',
  'components/tasks/follow-up/SessionModeSelector.tsx':
    'zh unrestricted permission mode label matchers',
  'components/tasks/follow-up/agentQuestionModel.ts':
    'zh recommended-option marker matcher ((推荐)/(推薦))',
  'components/tasks/follow-up/sessionComposerStructuredTokens.ts':
    'zh @all mention aliases (全体成员/全体)',
  'components/tasks/follow-up/useComposerAtReferencePanel.ts':
    'zh @all mention aliases (全体成员/全体)',
  'components/workspace-session-list/SessionPowerSearchDialog.tsx':
    'zh typeahead search field aliases',
  'features/basic-guide/GuideCopy.tsx':
    'zh action verb highlighter for Chinese guide copy',
  'features/collaboration/MemberMentionChip.tsx':
    'zh @all mention aliases (全体成员/全体)',
  'features/collaboration/collaborationComposerSend.ts':
    'zh natural-language intent keywords for /automate parser',
  'features/collaboration/spaceModelCore.ts':
    'zh persisted human/all-member aliases and legacy envelope matchers',
  'features/conversation/inlineRuntimeStatus.ts':
    'zh backend connecting status matcher',
  'features/conversation/sessionNoticeNeedsRebind.ts':
    'zh backend cold-start notice matcher',
  'features/workflow/canvasDraft.ts':
    'legacy zh unnamed workflow sentinel and canonical draft path',
  'hooks/useKanbanProjectSessions.ts':
    'zh default session title placeholder matchers',
  'lib/hideBotSessions.ts':
    'zh backend collaboration bootstrap prompt matchers',
  'lib/sessionUiErrors.ts': 'zh backend session error matchers',
  'pages/settings/AgentPreflightCheckItem.tsx':
    'zh backend preflight label matchers (ACP 适配器/原生引擎运行时)',
  'pages/settings/useProviderCatalogList.ts':
    'zh builtin provider name lookup keys mapped to i18n keys',

  // Static fallback / descriptor tables translated through i18n at render time
  'components/connectors/ConnectorMarketplace.tsx':
    'zh fallback map for connector categories (verified in both locales)',
  'components/layout/WorkspaceActivityRail.tsx':
    'zh fallback map for builtin kanban rail views (t() resolves both locales)',
  'components/plugins/CodeCompletionStatusPopover.tsx':
    'zh fallback descriptors passed into officialPluginName/officialConfigFieldCopy',
  'features/plugins/coreFoundationCatalogData.ts':
    'core foundation plugin descriptors localized through official plugin i18n',
  'features/plugins/coreFoundationCatalogExecutionAndUi.ts':
    'core foundation plugin descriptors localized through official plugin i18n',
  'pages/plugins/officialPluginContentCatalog.ts':
    'official plugin content catalog with bilingual zh/en fields',
  'pages/plugins/officialPlugins.ts':
    'zh category fallback map and normalization aliases (verified in both locales)',
};

function decodeHtmlEntities(text: string): string {
  return text.replace(HTML_ENTITY_RE, (_, hex?: string, dec?: string) => {
    const cp = hex ? Number.parseInt(hex, 16) : Number.parseInt(dec ?? '', 10);
    return Number.isFinite(cp) ? String.fromCodePoint(cp) : _;
  });
}

function decodeCssUnicodeEscapes(text: string): string {
  return text.replace(/\\([0-9a-fA-F]{1,6})\s?/g, (match, hex: string) => {
    const cp = Number.parseInt(hex, 16);
    if (!Number.isFinite(cp) || cp <= 0 || cp > 0x10ffff) return match;
    return String.fromCodePoint(cp);
  });
}

function collectStringLeaves(
  obj: unknown,
  prefix = ''
): Array<{ path: string; value: string }> {
  if (typeof obj === 'string') return [{ path: prefix, value: obj }];
  if (obj === null || typeof obj !== 'object') return [];
  return Object.entries(obj as Record<string, unknown>).flatMap(([k, v]) =>
    collectStringLeaves(v, prefix ? `${prefix}.${k}` : k)
  );
}

function hasLocaleKey(
  bundle: Record<string, Record<string, unknown>>,
  ns: string,
  key: string
): boolean {
  let current: unknown = bundle[ns];
  if (!current || typeof current !== 'object') return false;
  for (const part of key.split('.')) {
    if (
      current &&
      typeof current === 'object' &&
      Object.prototype.hasOwnProperty.call(current, part)
    ) {
      current = (current as Record<string, unknown>)[part];
    } else {
      return false;
    }
  }
  return (
    typeof current === 'string' ||
    typeof current === 'number' ||
    typeof current === 'boolean'
  );
}

function walkFilesByExt(dir: string, exts: RegExp): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === '__tests__' || entry.name === 'tests') continue;
      out.push(...walkFilesByExt(full, exts));
    } else if (
      exts.test(entry.name) &&
      !/\.(test|spec)\.(ts|tsx)$/.test(entry.name)
    ) {
      out.push(full);
    }
  }
  return out;
}

function walkSourceFiles(dir: string): string[] {
  return walkFilesByExt(dir, /\.(ts|tsx)$/);
}

function findUnresolvedChineseDefaultTCallsInSource(
  relPath: string,
  source: string,
  enBundle: Record<string, Record<string, unknown>>
): string[] {
  if (!HAN_RE.test(source) && !UNICODE_ESCAPE_RE.test(source)) return [];
  const violations: string[] = [];
  const sf = ts.createSourceFile(relPath, source, ts.ScriptTarget.Latest, true);

  const hasHanInExpr = (node: ts.Node): boolean => {
    let found = false;
    const scan = (n: ts.Node) => {
      if (found) return;
      if (
        ts.isStringLiteralLike(n) ||
        ts.isNoSubstitutionTemplateLiteral(n) ||
        ts.isTemplateHead(n) ||
        ts.isTemplateMiddle(n) ||
        ts.isTemplateTail(n)
      ) {
        if (HAN_RE.test(n.text)) found = true;
        return;
      }
      ts.forEachChild(n, scan);
    };
    scan(node);
    return found;
  };

  const resolveNsFromType = (typeNode?: ts.TypeNode): string[] | null => {
    if (!typeNode || !ts.isTypeReferenceNode(typeNode)) return null;
    if (typeNode.typeName.getText(sf) !== 'TFunction') return null;
    const arg0 = typeNode.typeArguments?.[0];
    if (!arg0) return ['common'];
    if (ts.isLiteralTypeNode(arg0) && ts.isStringLiteral(arg0.literal)) {
      return [arg0.literal.text];
    }
    if (ts.isTupleTypeNode(arg0)) {
      return arg0.elements
        .filter(
          (el): el is ts.LiteralTypeNode =>
            ts.isLiteralTypeNode(el) && ts.isStringLiteral(el.literal)
        )
        .map((el) => (el.literal as ts.StringLiteral).text);
    }
    return null;
  };

  const visit = (node: ts.Node, scope: Map<string, string[]>) => {
    let nextScope = scope;
    if (ts.isFunctionLike(node) && node.parameters.length > 0) {
      nextScope = new Map(scope);
      for (const param of node.parameters) {
        if (ts.isIdentifier(param.name) && param.type) {
          const nss = resolveNsFromType(param.type);
          if (nss) nextScope.set(param.name.text, nss);
        }
      }
    }
    if (ts.isBlock(node) || ts.isSourceFile(node)) {
      if (nextScope === scope) nextScope = new Map(scope);
      for (const stmt of node.statements) {
        if (!ts.isVariableStatement(stmt)) continue;
        for (const decl of stmt.declarationList.declarations) {
          if (!decl.initializer || !ts.isCallExpression(decl.initializer)) {
            continue;
          }
          const callExpr = decl.initializer.expression;
          if (ts.isIdentifier(callExpr) && callExpr.text === 'useTranslation') {
            const arg0 = decl.initializer.arguments[0];
            const nss: string[] = [];
            if (!arg0) {
              nss.push('common');
            } else if (ts.isStringLiteralLike(arg0)) {
              nss.push(arg0.text);
            } else if (ts.isArrayLiteralExpression(arg0)) {
              for (const el of arg0.elements) {
                if (ts.isStringLiteralLike(el)) nss.push(el.text);
              }
            }
            if (ts.isObjectBindingPattern(decl.name)) {
              for (const el of decl.name.elements) {
                const propName = el.propertyName
                  ? el.propertyName.getText(sf)
                  : el.name.getText(sf);
                if (propName === 't') {
                  nextScope.set(el.name.getText(sf), nss);
                }
              }
            }
          } else if (
            ts.isPropertyAccessExpression(callExpr) &&
            callExpr.name.text === 'getFixedT' &&
            ts.isIdentifier(decl.name)
          ) {
            const nsArg = decl.initializer.arguments[1];
            if (nsArg && ts.isStringLiteralLike(nsArg)) {
              nextScope.set(decl.name.text, [nsArg.text]);
            }
          }
        }
      }
    }

    if (ts.isCallExpression(node) && node.arguments.length >= 2) {
      const expr = node.expression;
      let callerNss: string[] | null = null;
      if (ts.isIdentifier(expr) && nextScope.has(expr.text)) {
        callerNss = nextScope.get(expr.text) ?? null;
      } else if (
        ts.isPropertyAccessExpression(expr) &&
        expr.name.text === 't' &&
        ts.isIdentifier(expr.expression) &&
        expr.expression.text === 'i18n'
      ) {
        callerNss = ['common'];
      }

      if (callerNss) {
        const [arg0, arg1, arg2] = node.arguments;
        let hasHanDefault = false;
        let explicitNs: string | null = null;

        if (ts.isStringLiteralLike(arg1) || ts.isTemplateLiteral(arg1)) {
          hasHanDefault = hasHanInExpr(arg1);
        } else if (ts.isObjectLiteralExpression(arg1)) {
          for (const prop of arg1.properties) {
            if (!ts.isPropertyAssignment(prop) || !ts.isIdentifier(prop.name))
              continue;
            if (prop.name.text === 'defaultValue') {
              hasHanDefault = hasHanDefault || hasHanInExpr(prop.initializer);
            } else if (
              prop.name.text === 'ns' &&
              ts.isStringLiteralLike(prop.initializer)
            ) {
              explicitNs = prop.initializer.text;
            }
          }
        }
        if (arg2 && ts.isObjectLiteralExpression(arg2)) {
          for (const prop of arg2.properties) {
            if (!ts.isPropertyAssignment(prop) || !ts.isIdentifier(prop.name))
              continue;
            if (
              prop.name.text === 'ns' &&
              ts.isStringLiteralLike(prop.initializer)
            ) {
              explicitNs = prop.initializer.text;
            } else if (prop.name.text === 'defaultValue') {
              hasHanDefault = hasHanDefault || hasHanInExpr(prop.initializer);
            }
          }
        }

        if (hasHanDefault && ts.isStringLiteralLike(arg0)) {
          const rawKey = arg0.text;
          let key = rawKey;
          let ns = explicitNs;
          if (rawKey.includes(':')) {
            const colon = rawKey.indexOf(':');
            ns = rawKey.slice(0, colon);
            key = rawKey.slice(colon + 1);
          }
          // react-i18next uses default nsMode ('default', not 'fallback'), so
          // for an array like useTranslation(['a', 'b']), only the first
          // namespace resolves an unprefixed key.
          const targetNs = ns ?? callerNss[0] ?? 'common';
          if (!hasLocaleKey(enBundle, targetNs, key)) {
            const { line } = sf.getLineAndCharacterOfPosition(
              node.getStart(sf)
            );
            violations.push(
              `${relPath}:${line + 1} key=${JSON.stringify(rawKey)} targetNs=${JSON.stringify(targetNs)}`
            );
          }
        }
      }
    }

    ts.forEachChild(node, (child) => visit(child, nextScope));
  };

  visit(sf, new Map());
  return violations;
}

function findUnresolvedChineseDefaultTCalls(
  srcRoot: string,
  enBundle: Record<string, Record<string, unknown>>
): string[] {
  const violations: string[] = [];
  for (const filePath of walkSourceFiles(srcRoot)) {
    const source = fs.readFileSync(filePath, 'utf8');
    const rel = path.relative(srcRoot, filePath).replace(/\\/g, '/');
    violations.push(
      ...findUnresolvedChineseDefaultTCallsInSource(rel, source, enBundle)
    );
  }
  return violations;
}

function findHanLiteralsOutsideTInSource(
  relPath: string,
  source: string
): string[] {
  if (
    !HAN_RE.test(source) &&
    !UNICODE_ESCAPE_RE.test(source) &&
    !source.includes('&#')
  ) {
    return [];
  }
  const hits: string[] = [];
  const sf = ts.createSourceFile(relPath, source, ts.ScriptTarget.Latest, true);

  const isInsideTDefaultArg = (node: ts.Node): boolean => {
    let cur: ts.Node | undefined = node;
    while (cur?.parent) {
      const parent: ts.Node = cur.parent;
      if (ts.isCallExpression(parent) && parent.arguments.length >= 2) {
        const expr = parent.expression;
        const isTCall =
          (ts.isIdentifier(expr) &&
            (expr.text === 't' || /^t[A-Z]/.test(expr.text))) ||
          (ts.isPropertyAccessExpression(expr) && expr.name.text === 't');
        if (isTCall) {
          const argIdx = parent.arguments.indexOf(cur as ts.Expression);
          if (argIdx >= 1) return true;
        }
      }
      cur = parent;
    }
    return false;
  };

  const visit = (node: ts.Node) => {
    if (
      ts.isStringLiteral(node) ||
      ts.isNoSubstitutionTemplateLiteral(node) ||
      ts.isTemplateHead(node) ||
      ts.isTemplateMiddle(node) ||
      ts.isTemplateTail(node) ||
      ts.isJsxText(node)
    ) {
      const text = ts.isJsxText(node)
        ? decodeHtmlEntities(node.text)
        : node.text;
      if (HAN_RE.test(text) && !isInsideTDefaultArg(node)) {
        const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
        hits.push(
          `${relPath}:${line + 1} ${JSON.stringify(text.trim().slice(0, 60))}`
        );
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);
  return hits;
}

function findUnlocalizedCssContentHanInSource(
  relPath: string,
  source: string
): string[] {
  const withoutComments = source.replace(/\/\*[\s\S]*?\*\//g, (match) =>
    match.replace(/[^\n]/g, ' ')
  );
  if (
    !HAN_RE.test(withoutComments) &&
    !/\\[0-9a-fA-F]{4,6}/.test(withoutComments)
  ) {
    return [];
  }

  const violations: string[] = [];
  const ruleRe = /([^{}]+)\{([^{}]*)\}/g;
  let ruleMatch: RegExpExecArray | null;
  while ((ruleMatch = ruleRe.exec(withoutComments)) !== null) {
    const rawSelector = ruleMatch[1].trim();
    const body = ruleMatch[2];
    const contentRe = /(?:^|;)\s*content\s*:\s*([^;]+)/gi;
    let contentMatch: RegExpExecArray | null;
    while ((contentMatch = contentRe.exec(body)) !== null) {
      const decoded = decodeCssUnicodeEscapes(contentMatch[1]);
      if (!HAN_RE.test(decoded)) continue;
      const selectors = rawSelector
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      const allZhScoped =
        selectors.length > 0 &&
        selectors.every((selector) =>
          /:lang\(\s*zh(?:-[a-z]+)?\s*\)/i.test(selector)
        );
      if (!allZhScoped) {
        const prefix = withoutComments.slice(0, ruleMatch.index);
        const line = prefix.split('\n').length;
        violations.push(
          `${relPath}:${line} selector=${JSON.stringify(rawSelector)} content=${JSON.stringify(decoded.trim())}`
        );
      }
    }
  }
  return violations;
}

/** Recursively collect the leaf key paths of a nested resource object. */
function keyPaths(obj: unknown, prefix = ''): string[] {
  if (obj === null || typeof obj !== 'object') return [prefix];
  return Object.entries(obj as Record<string, unknown>).flatMap(([k, v]) =>
    keyPaths(v, prefix ? `${prefix}.${k}` : k)
  );
}

/** Detect duplicate keys inside any JSON object (which JSON.parse silently overwrites). */
function findDuplicateJsonKeys(source: string): string[] {
  let i = 0;
  const n = source.length;
  const duplicates: string[] = [];

  const skipWs = () => {
    while (i < n && /\s/.test(source[i])) i += 1;
  };

  const readString = (): string => {
    const start = i;
    i += 1;
    while (i < n && source[i] !== '"') {
      i += source[i] === '\\' ? 2 : 1;
    }
    i += 1;
    return JSON.parse(source.slice(start, i)) as string;
  };

  const parseValue = (keyPath: string) => {
    skipWs();
    if (source[i] === '{') {
      i += 1;
      const seen = new Set<string>();
      skipWs();
      if (source[i] === '}') {
        i += 1;
        return;
      }
      while (i < n) {
        skipWs();
        const key = readString();
        const nextPath = keyPath ? `${keyPath}.${key}` : key;
        if (seen.has(key)) {
          duplicates.push(nextPath);
        } else {
          seen.add(key);
        }
        skipWs();
        i += 1; // ':'
        parseValue(nextPath);
        skipWs();
        if (source[i] === ',') {
          i += 1;
          continue;
        }
        if (source[i] === '}') {
          i += 1;
          return;
        }
      }
    } else if (source[i] === '[') {
      i += 1;
      skipWs();
      if (source[i] === ']') {
        i += 1;
        return;
      }
      while (i < n) {
        parseValue(`${keyPath}[]`);
        skipWs();
        if (source[i] === ',') {
          i += 1;
          continue;
        }
        if (source[i] === ']') {
          i += 1;
          return;
        }
      }
    } else if (source[i] === '"') {
      readString();
    } else {
      while (i < n && !/[,\]}\s]/.test(source[i])) i += 1;
    }
  };

  parseValue('');
  return duplicates;
}

describe('i18n resources', () => {
  it('registers both supported languages', async () => {
    for (const lang of SUPPORTED_LANGUAGES) {
      const bundle = await loadLocaleBundle(lang);
      expect(bundle).toBeDefined();
    }
  });

  // Every string that exists in one language MUST exist in the other, or a
  // switch to that language silently falls back / shows a raw key. This guards
  // the progressive-migration invariant: converted screens stay fully bilingual.
  it.each(NAMESPACES)(
    'has identical key sets across languages for "%s"',
    async (ns) => {
      const [zhBundle, enBundle] = await Promise.all([
        loadLocaleBundle('zh-CN'),
        loadLocaleBundle('en'),
      ]);
      const zh = keyPaths(zhBundle[ns]).sort();
      const en = keyPaths(enBundle[ns]).sort();
      expect(en).toEqual(zh);
    }
  );

  it.each(NAMESPACES)(
    'has no duplicate JSON keys in raw locale files for "%s"',
    (ns) => {
      for (const lang of SUPPORTED_LANGUAGES) {
        const filePath = path.resolve(__dirname, 'locales', lang, `${ns}.json`);
        const raw = fs.readFileSync(filePath, 'utf8');
        expect(findDuplicateJsonKeys(raw), `${lang}/${ns}.json`).toEqual([]);
      }
    }
  );

  it('resolves a known key in both languages and syncs documentElement.lang', async () => {
    await i18n.changeLanguage('zh-CN');
    expect(i18n.t('common:save')).toBe('保存');
    expect(document.documentElement.lang).toBe('zh-CN');
    await i18n.changeLanguage('en');
    expect(i18n.t('common:save')).toBe('Save');
    expect(document.documentElement.lang).toBe('en');
    await i18n.changeLanguage('zh-CN');
    expect(document.documentElement.lang).toBe('zh-CN');
  });

  it('interpolates variables', async () => {
    await i18n.changeLanguage('en');
    expect(i18n.t('settings:automations.saveFailed', { error: 'boom' })).toBe(
      'Save failed: boom'
    );
    await i18n.changeLanguage('zh-CN');
  });

  it('guards en locale values against Han characters and t() Chinese defaults against missing en keys', async () => {
    const enBundle = (await loadLocaleBundle('en')) as unknown as Record<
      string,
      Record<string, unknown>
    >;

    const enHanViolations: string[] = [];
    for (const ns of NAMESPACES) {
      for (const leaf of collectStringLeaves(enBundle[ns])) {
        if (!HAN_RE.test(leaf.value)) continue;
        if (ALLOWED_EN_LANGUAGE_NAMES.has(leaf.value.trim())) continue;
        enHanViolations.push(
          `en/${ns}.json:${leaf.path} = ${JSON.stringify(leaf.value)}`
        );
      }
    }
    expect(enHanViolations).toEqual([]);

    const srcRoot = path.resolve(__dirname, '..');
    const missingKeyViolations = findUnresolvedChineseDefaultTCalls(
      srcRoot,
      enBundle
    );
    expect(missingKeyViolations).toEqual([]);
  });

  it('guards non-test TS/TSX source and CSS content against unallowlisted Han literals (including unicode escapes)', () => {
    const srcRoot = path.resolve(__dirname, '..');
    const tsViolations: string[] = [];
    const seenAllowlisted = new Set<string>();

    for (const filePath of walkSourceFiles(srcRoot)) {
      const rel = path.relative(srcRoot, filePath).replace(/\\/g, '/');
      const source = fs.readFileSync(filePath, 'utf8');
      const hits = findHanLiteralsOutsideTInSource(rel, source);
      if (hits.length === 0) continue;
      if (Object.prototype.hasOwnProperty.call(HAN_LITERAL_ALLOWLIST, rel)) {
        seenAllowlisted.add(rel);
      } else {
        tsViolations.push(...hits);
      }
    }
    expect(tsViolations).toEqual([]);

    // Keep the allow-list tight: fail if a reviewed entry no longer needs an exemption
    // (entries marked 'owned by another slice' stay reserved until integration).
    const staleAllowlistEntries = Object.entries(HAN_LITERAL_ALLOWLIST)
      .filter(
        ([rel, reason]) =>
          reason !== 'owned by another slice' && !seenAllowlisted.has(rel)
      )
      .map(([rel]) => rel);
    expect(staleAllowlistEntries).toEqual([]);

    const cssViolations: string[] = [];
    for (const cssPath of walkFilesByExt(srcRoot, /\.css$/)) {
      const rel = path.relative(srcRoot, cssPath).replace(/\\/g, '/');
      const source = fs.readFileSync(cssPath, 'utf8');
      cssViolations.push(...findUnlocalizedCssContentHanInSource(rel, source));
    }
    expect(cssViolations).toEqual([]);
  });

  it('guard scanners catch \\uXXXX Han escapes, strict first-namespace lookups, JSX text, and unlocalized CSS content', () => {
    const miniBundle = {
      common: { onlyInCommon: 'Common' },
      tasks: { onlyInTasks: 'Tasks' },
    };
    // \uXXXX-escaped Han default in t() for a key only in the 2nd namespace must fail
    const tCallViolations = findUnresolvedChineseDefaultTCallsInSource(
      'sample.tsx',
      `function C() {
        const { t } = useTranslation(['tasks', 'common']);
        return t('onlyInCommon', '\\u4fdd\\u5b58');
      }`,
      miniBundle
    );
    expect(tCallViolations).toHaveLength(1);

    // \uXXXX string literal and JSX text outside t() must be caught, comments ignored
    const astHits = findHanLiteralsOutsideTInSource(
      'sample.tsx',
      `// 注释里的中文不应报错
      const a = '\\u538b\\u7f29';
      const el = <span>中文文本</span>;`
    );
    expect(astHits).toHaveLength(2);

    // CSS content with Han or CSS hex escape outside :lang(zh) must fail; :lang(zh) passes
    expect(
      findUnlocalizedCssContentHanInSource(
        'bad.css',
        `.drop::after { content: '拖放到此'; }
         .esc::after { content: '\\62d6\\653e'; }`
      )
    ).toHaveLength(2);
    expect(
      findUnlocalizedCssContentHanInSource(
        'good.css',
        `/* 中文注释 */
         .drop::after { content: 'Drop here'; }
         :lang(zh) .drop::after { content: '拖放到此'; }`
      )
    ).toEqual([]);
  });

  it('verifies dynamic-key maps exist in both locales without leaking Han in English', async () => {
    const [enBundle, zhBundle] = (await Promise.all([
      loadLocaleBundle('en'),
      loadLocaleBundle('zh-CN'),
    ])) as unknown as [
      Record<string, Record<string, unknown>>,
      Record<string, Record<string, unknown>>,
    ];

    for (const categoryId of ALL_CONNECTOR_CATEGORIES) {
      const key = `mcp.marketplace.categories.${categoryId}`;
      expect(hasLocaleKey(enBundle, 'settings', key), `en ${key}`).toBe(true);
      expect(hasLocaleKey(zhBundle, 'settings', key), `zh-CN ${key}`).toBe(
        true
      );
      const enVal = (
        (enBundle.settings.mcp as Record<string, unknown>)
          .marketplace as Record<string, unknown>
      ).categories as Record<string, string>;
      expect(enVal[categoryId]).not.toMatch(HAN_RE);
    }

    for (const entry of BUILTIN_CONNECTOR_CATALOG) {
      expect(entry.description, `builtin connector ${entry.id}`).not.toMatch(
        HAN_RE
      );
    }

    const pluginCategories = [
      'design',
      'development',
      'science',
      'ai-enhancement',
      'utilities',
      'aigc',
      'other',
    ] as const;
    expect(hasLocaleKey(enBundle, 'settings', 'plugins.allCategory')).toBe(
      true
    );
    expect(hasLocaleKey(zhBundle, 'settings', 'plugins.allCategory')).toBe(
      true
    );
    for (const cat of pluginCategories) {
      const key = `plugins.listingCategory.${cat}`;
      expect(hasLocaleKey(enBundle, 'settings', key), `en ${key}`).toBe(true);
      expect(hasLocaleKey(zhBundle, 'settings', key), `zh-CN ${key}`).toBe(
        true
      );
    }

    await i18n.changeLanguage('en');
    for (const status of SESSION_STATUS_ORDER) {
      expect(getSessionStatusLabel(status)).not.toMatch(HAN_RE);
      expect(SESSION_STATUS_LABELS[status]).toBe(getSessionStatusLabel(status));
    }
    await i18n.changeLanguage('zh-CN');
    for (const status of SESSION_STATUS_ORDER) {
      expect(getSessionStatusLabel(status)).toMatch(HAN_RE);
      expect(SESSION_STATUS_LABELS[status]).toBe(getSessionStatusLabel(status));
    }
  });

  it('builds bilingual frontend agent prompts without leaking Han characters in English', () => {
    const automationInput = {
      mode: 'create' as const,
      instruction: 'Check CI failures and open a fix PR',
      agentId: 'claude-code',
    };
    const enAutomation = buildAutomationAgentPrompt(automationInput, 'en');
    const zhAutomation = buildAutomationAgentPrompt(automationInput, 'zh-CN');
    expect(enAutomation).not.toMatch(HAN_RE);
    expect(enAutomation).toContain('pulse-workflow-author');
    expect(enAutomation).toContain('workflow_publish');
    expect(enAutomation).toContain('[vibex-studio:v1]');
    expect(enAutomation).toContain('not_bot_actor');
    expect(zhAutomation).toContain('请使用 `pulse-workflow-author`');
    expect(zhAutomation).toContain('## 执行要求');

    const enDmMaster = buildCollabDmBootstrapPrompt({
      isMaster: true,
      language: 'en',
    });
    const zhDmMaster = buildCollabDmBootstrapPrompt({
      isMaster: true,
      language: 'zh-CN',
    });
    expect(enDmMaster).not.toMatch(HAN_RE);
    expect(enDmMaster).toContain('Supervisor Bot');
    expect(zhDmMaster).toContain('你刚被设为用户的总管 Bot');

    const enDmBot = buildCollabDmBootstrapPrompt({
      creatorName: 'Master',
      language: 'en',
    });
    const zhDmBot = buildCollabDmBootstrapPrompt({
      creatorName: 'Master',
      language: 'zh-CN',
    });
    expect(enDmBot).not.toMatch(HAN_RE);
    expect(enDmBot).toContain('Master just created you');
    expect(zhDmBot).toContain('Master 刚为用户创建了你');
  });
});
