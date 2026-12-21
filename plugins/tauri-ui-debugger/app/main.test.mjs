import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  buildLabel,
  buildMarkdown,
  formatShortcut,
  isMainWindow,
  matchesShortcut,
  normalizeConfig,
  contentLevel,
  truncate,
} from './main.js';
import plugin from './main.js';

const info = {
  tag: 'button',
  classes: ['raised-control'],
  text: '发送',
  component: 'SendBar',
  chain: ['SendBar', 'Composer', 'ConversationPane'],
  source: 'frontend/src/components/SendBar.tsx:42:7',
  selector: 'main > div.composer > button:nth-of-type(2)',
  rect: { x: 812, y: 640, width: 96, height: 32 },
  styles: 'display:flex; padding:0 12px; border-radius:8px',
};

// Runs `fn` as if the Host UI were in `lang`.
function withUiLanguage(lang, fn) {
  globalThis.document = { documentElement: { lang } };
  try {
    fn();
  } finally {
    delete globalThis.document;
  }
}

test('markdown labels are English unless the UI is Chinese', () => {
  const expected = [
    '[UI element] <button.raised-control> Text: "发送"',
    '- Component chain: SendBar > Composer > ConversationPane',
    '- Source: frontend/src/components/SendBar.tsx:42:7 (data-vx-source, nearest annotated ancestor)',
    '- Selector: main > div.composer > button:nth-of-type(2)',
    '- Size: 96×32 @ (812, 640)',
    '- Key styles: display:flex; padding:0 12px; border-radius:8px',
  ].join('\n');
  withUiLanguage('en', () =>
    assert.equal(
      buildMarkdown({ ...info, sourceIsAncestor: true }, 3),
      expected
    )
  );
});

test('label and markdown match the spec format', () =>
  withUiLanguage('zh-CN', () => {
    assert.equal(buildLabel(info), '<SendBar> SendBar.tsx:42');
    assert.equal(
      buildMarkdown(info, 3),
      [
        '[UI 元素] <button.raised-control> 文本: "发送"',
        '- 组件链: SendBar > Composer > ConversationPane',
        '- 源码: frontend/src/components/SendBar.tsx:42:7 (data-vx-source)',
        '- 选择器: main > div.composer > button:nth-of-type(2)',
        '- 尺寸: 96×32 @ (812, 640)',
        '- 关键样式: display:flex; padding:0 12px; border-radius:8px',
      ].join('\n')
    );
    const level1 = buildMarkdown(info, 1);
    assert.ok(level1.includes('- 源码:'));
    assert.ok(!level1.includes('组件链'));
    assert.ok(!level1.includes('关键样式'));
  }));

test('text truncation at 80 chars', () => {
  assert.equal(Array.from(truncate('字'.repeat(100))).length, 81);
});

test('config normalization and levels', () => {
  const c = normalizeConfig({ ballPosition: 'x', shortcut: '关闭' });
  assert.equal(c.ballPosition, '左下角');
  assert.equal(c.shortcut, '关闭');
  assert.equal(contentLevel(c), 2);
});

test('shortcuts are platform aware', () => {
  assert.equal(formatShortcut('Alt+Shift+C', true), '⌥⇧C');
  assert.equal(formatShortcut('Ctrl+Shift+X', true), '⌘⇧X');
  assert.equal(formatShortcut('Ctrl+Shift+X', false), 'Ctrl+Shift+X');
  const ev = { altKey: true, shiftKey: true, ctrlKey: false, metaKey: false, code: 'KeyC' };
  assert.ok(matchesShortcut(ev, 'Alt+Shift+C', false));
  assert.ok(!matchesShortcut(ev, '关闭', false));
  assert.ok(matchesShortcut({ metaKey: true, shiftKey: true, code: 'KeyX' }, 'Ctrl+Shift+X', true));
});

test('ball mounts only in app windows', () => {
  assert.equal(isMainWindow({ label: 'main', pathname: '/plugins' }), true);
  assert.equal(isMainWindow({ label: 'app-3' }), true);
  assert.equal(isMainWindow({ label: 'settings' }), false);
  assert.equal(isMainWindow({ label: 'settings-host-abc' }), false);
  assert.equal(isMainWindow({ label: 'desktop-toast' }), false);
  // No runtime label: fall back to route prefixes.
  assert.equal(isMainWindow({ pathname: '/' }), true);
  assert.equal(isMainWindow({ pathname: '/settings/plugins' }), false);
  assert.equal(isMainWindow({ pathname: '/plugins/x' }), false);
  assert.equal(isMainWindow({ pathname: '/settingsfoo' }), true);
});

// The few DOM features that the ball, its tooltip and the hint bar use.
class FakeElement extends EventTarget {
  constructor(className = '') {
    super();
    this.className = className;
    this.style = {};
    this.children = [];
    this.attributes = new Map();
    this.text = '';
  }
  get textContent() {
    return this.text + this.children.map((child) => child.textContent).join('');
  }
  set textContent(value) {
    this.text = value;
    this.children = [];
  }
  set innerHTML(_) {
    this.textContent = '';
  }
  append(...nodes) {
    this.children.push(...nodes);
  }
  appendChild(node) {
    this.children.push(node);
  }
  remove() {}
  setAttribute(name, value) {
    this.attributes.set(name, value);
  }
  getAttribute(name) {
    return this.attributes.get(name) ?? null;
  }
  hasAttribute(name) {
    return this.attributes.has(name);
  }
  removeAttribute(name) {
    this.attributes.delete(name);
  }
  querySelector() {
    return null;
  }
  querySelectorAll() {
    return [];
  }
  getBoundingClientRect() {
    return { left: 0, top: 0, right: 40, bottom: 40, width: 40, height: 40 };
  }
}

test('ball tooltip and labels follow the UI language', async () => {
  const elements = [];
  const document = Object.assign(new FakeElement(), {
    documentElement: Object.assign(new FakeElement(), { lang: 'en' }),
    head: new FakeElement(),
    body: new FakeElement(),
    createElement: () => {
      const element = new FakeElement();
      elements.push(element);
      return element;
    },
  });
  const languageObservers = [];
  const globals = {
    document,
    window: Object.assign(new EventTarget(), {
      innerWidth: 1280,
      innerHeight: 800,
      location: { pathname: '/', search: '' },
    }),
    MutationObserver: class {
      constructor(callback) {
        this.callback = callback;
      }
      observe(target) {
        if (target === document.documentElement) languageObservers.push(this.callback);
      }
      disconnect() {}
    },
  };
  const previous = Object.keys(globals).map((key) => [key, globalThis[key]]);
  Object.assign(globalThis, globals);
  let dispose;
  try {
    dispose = plugin.activate({
      settings: { get: async () => ({}), set: async () => undefined },
      conversation: { call: async () => ({ available: true }) },
    });
    // Let the initial config load finish.
    await new Promise((resolve) => setTimeout(resolve, 0));
    const ball = elements.find((element) => element.className === 'vx-dbg-ball');
    const tip = elements.find((element) => element.className === 'vx-dbg-tip');
    const hint = elements.find((element) => element.className === 'vx-dbg-hint');
    const exit = hint.children.at(-1);
    const hover = () => {
      ball.dispatchEvent(new Event('focus'));
      return tip.textContent;
    };

    assert.match(hover(), /^Select UI element/);
    assert.equal(tip.style.display, 'block');
    assert.equal(tip.style.left, '8px');
    assert.equal(exit.textContent, 'Exit');

    document.documentElement.lang = 'zh-CN';
    for (const changed of languageObservers) changed();
    assert.match(hover(), /^选择界面元素/);
    assert.equal(exit.textContent, '退出');
    assert.equal(ball.getAttribute('aria-label'), 'UI 调试器：选择元素');
  } finally {
    dispose?.();
    for (const [key, value] of previous) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  }
});
