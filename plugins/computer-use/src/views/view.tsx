import React, {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { createPortal } from 'react-dom';
import appCss from '../../runtime/app.css?inline';
import { retainStyle } from '../styles/retainStyles';

/** Text in the current UI language; the Host keeps `<html lang>` in sync. */
function tr(en: string, zh: string): string {
  return /^zh\b/i.test(document.documentElement.lang) ? zh : en;
}

function subscribeUiLanguage(onChange: () => void): () => void {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['lang'],
  });
  return () => observer.disconnect();
}

/** The UI language; renders the calling component again when it changes. */
function useUiLanguage(): string {
  return useSyncExternalStore(
    subscribeUiLanguage,
    () => document.documentElement.lang
  );
}

// ============================================================================
// Types matching dimo-computer-helper daemon RPC responses (service.rs)
// ============================================================================

export type GrantLevel = 'none' | 'read' | 'control';
export type ActDelivery = 'background' | 'foreground';

export interface DefaultBlockEntry {
  key: string;
  name: string;
  blocked: boolean;
}

export interface LocalAppEntry {
  name: string;
  identifier: string;
  exeName?: string | null;
  path?: string | null;
  running?: boolean;
}

export interface PickedExecutable {
  canceled: boolean;
  path?: string | null;
  fileName?: string | null;
  name?: string | null;
}

export interface ComputerToolsSettings {
  enabled: boolean;
  envOverride: boolean | null;
  grantTimeoutSecs: number;
  stopShortcut: string;
  defaultStopShortcut: string;
  allowForeground: boolean;
  defaultDelivery: ActDelivery;
  defaultBlocklist: DefaultBlockEntry[];
  customBlocklist: string[];
  launchEnabled: boolean;
  clipboardEnabled: boolean;
  screenEnabled: boolean;
  showIndicator: boolean;
}

export interface PermissionGrant {
  kind: 'accessibility' | 'screen_recording' | 'input_monitoring';
  granted: boolean;
  canPrompt: boolean;
}

export interface PermissionReport {
  required: boolean;
  accessibility: boolean;
  screenRecording: boolean;
}

export interface DimoTccStatus {
  accessibility: boolean;
  screenRecording: boolean;
  selfResponsible: boolean;
}

export interface BackendStatusInfo {
  state?: 'ready' | 'starting' | 'stopped' | 'failed' | string;
  driverVersion?: string | null;
  peer?: string | null;
  detail?: string | null;
}

export interface ComputerStatus {
  enabled: boolean;
  platform: 'macos' | 'windows' | 'linux';
  shipping?: boolean;
  verifiedPlatform?: boolean;
  driverAvailable?: boolean;
  driverPath?: string | null;
  helperBundlePath?: string | null;
  backend?: BackendStatusInfo | null;
  permissions?: PermissionGrant[] | PermissionReport | null;
  dimoTcc?: DimoTccStatus | null;
  dimo?: DimoTccStatus | null;
  shared?: SharedWindow[];
  sharedCount?: number;
  screenOffered?: boolean;
  error?: string | null;
}

export interface WindowBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ShareableWindow {
  targetId: string;
  windowId?: number;
  pid: number;
  appName: string;
  appKey?: string;
  appId?: string | null;
  title: string;
  bounds: WindowBounds;
  onScreen?: boolean;
  minimized: boolean;
  hidden: boolean;
  wholeApp?: boolean;
  wholeScreen?: boolean;
  notGrantable?: 'dimo' | 'blocklist' | 'unidentified' | string | null;
  grantable?: boolean;
  unshareableReason?: string | null;
  level: GrantLevel;
}

export interface SharedWindow {
  targetId: string;
  pid?: number;
  appName: string;
  appKey?: string;
  title: string;
  level: GrantLevel;
  grantedAt?: number;
  lastUsedAt?: number;
  wholeApp?: boolean;
  appId?: string | null;
  wholeScreen?: boolean;
  expiresAtMs?: number | null;
}

export interface SharedApp {
  appId: string;
  pid?: number;
  appName: string;
  appKey?: string;
  level: GrantLevel;
  grantedAt?: number;
  lastUsedAt?: number;
  windows?: number;
  windowCount?: number;
  expiresAtMs?: number | null;
}

export interface SharedScreen {
  targetId?: string;
  level: GrantLevel;
  windows?: number;
  grantedAt?: number;
  lastUsedAt?: number;
  expiresAtMs?: number | null;
}

export interface SharedState {
  shared: SharedWindow[];
  apps: SharedApp[];
  screen?: SharedScreen | null;
}

export type DriverState =
  | 'ready'
  | 'not_installed'
  | 'installing'
  | 'uninstalling'
  | 'unsupported';

export interface DriverTaskInfo {
  kind: 'installing' | 'uninstalling';
  downloadedMb?: number | null;
  totalMb?: number | null;
}

export interface DriverInfo {
  version: string;
  supported: boolean;
  state?: DriverState;
  installed?: string[];
  installedVersion?: string | null;
  path?: string | null;
  binaryPath?: string | null;
  task?: DriverTaskInfo | null;
  downloadedBytes?: number;
  totalBytes?: number | null;
  error?: string | null;
}

export interface StopKeyStatus {
  active?: string | null;
  failed?: string | null;
  detail?: string | null;
}

export interface ComputerActivityPayload {
  id?: string;
  targetId: string;
  app?: string | null;
  appName?: string;
  windowTitle?: string;
  action: string;
  delivery?: ActDelivery | null;
  outcome: 'done' | 'refused' | 'failed';
  at?: number;
  timestampMs?: number;
}

export interface PluginRemoteEnvironment {
  pluginId: string;
  surfaceId: string;
  slot: string;
  workspaceId?: string | null;
  projectId?: string | null;
  invoke: (
    handler: string,
    input?: Record<string, unknown> | null
  ) => Promise<unknown>;
}

// ============================================================================
// Constants & Helpers
// ============================================================================

const KEY_BY_CODE: Record<string, string> = {
  Escape: 'Escape',
  Minus: 'Minus',
  Equal: 'Equal',
  BracketLeft: 'BracketLeft',
  BracketRight: 'BracketRight',
  Backslash: 'Backslash',
  Semicolon: 'Semicolon',
  Quote: 'Quote',
  Backquote: 'Backquote',
  Comma: 'Comma',
  Period: 'Period',
  Slash: 'Slash',
  F1: 'F1',
  F2: 'F2',
  F3: 'F3',
  F4: 'F4',
  F5: 'F5',
  F6: 'F6',
  F7: 'F7',
  F8: 'F8',
  F9: 'F9',
  F10: 'F10',
  F11: 'F11',
  F12: 'F12',
  Digit0: 'Digit0',
  Digit1: 'Digit1',
  Digit2: 'Digit2',
  Digit3: 'Digit3',
  Digit4: 'Digit4',
  Digit5: 'Digit5',
  Digit6: 'Digit6',
  Digit7: 'Digit7',
  Digit8: 'Digit8',
  Digit9: 'Digit9',
  KeyA: 'KeyA',
  KeyB: 'KeyB',
  KeyC: 'KeyC',
  KeyD: 'KeyD',
  KeyE: 'KeyE',
  KeyF: 'KeyF',
  KeyG: 'KeyG',
  KeyH: 'KeyH',
  KeyI: 'KeyI',
  KeyJ: 'KeyJ',
  KeyK: 'KeyK',
  KeyL: 'KeyL',
  KeyM: 'KeyM',
  KeyN: 'KeyN',
  KeyO: 'KeyO',
  KeyP: 'KeyP',
  KeyQ: 'KeyQ',
  KeyR: 'KeyR',
  KeyS: 'KeyS',
  KeyT: 'KeyT',
  KeyU: 'KeyU',
  KeyV: 'KeyV',
  KeyW: 'KeyW',
  KeyX: 'KeyX',
  KeyY: 'KeyY',
  KeyZ: 'KeyZ',
};

const PRETTY_KEY_NAMES: Record<string, string> = {
  Period: '.',
  Comma: ',',
  Slash: '/',
  Semicolon: ';',
  Quote: "'",
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Minus: '-',
  Equal: '=',
  Backquote: '`',
};

const ACTION_LABELS: Record<string, readonly [en: string, zh: string]> = {
  screenshot: ['Screenshot', '截图'],
  snapshot: ['Accessibility snapshot', '无障碍快照'],
  verify: ['Verify element', '元素校验'],
  click: ['Click', '点击'],
  drag: ['Drag', '拖拽'],
  scroll: ['Scroll', '滚动'],
  type: ['Type text', '输入文本'],
  key: ['Press key', '按键'],
  set_value: ['Set value', '设置值'],
  invoke_menu: ['Menu command', '菜单命令'],
  window: ['Adjust window', '调整窗口'],
  launch: ['Launch app', '启动应用'],
  clipboard: ['Clipboard', '剪贴板'],
};

const DEFAULT_BLOCK_LABELS: Record<string, readonly [en: string, zh: string]> =
  {
    'system-settings': ['System Settings', '系统设置 (System Settings)'],
    'credential-prompts': [
      'Password prompts',
      '系统凭据与密码弹窗 (Password prompts)',
    ],
    keychain: ['Keychain Access', '钥匙串访问 (Keychain Access)'],
    seahorse: ['Passwords and Keys', '密码和密钥 (Passwords and Keys)'],
    kwallet: ['KWallet Manager', 'KWallet 密码管理器 (KWallet Manager)'],
    passwords: ['Passwords', '密码 (Passwords)'],
  };

const OPEN_BROKER_KINDS = new Set([
  'settings_page',
  'app_tab',
  'app_panel',
  'kanban_view',
  'app_surface',
]);

type BrokerCatalogItem = {
  pluginId?: string;
  id?: string;
  kind?: string;
  generation?: number;
};

export function catalogItems(catalog: unknown): BrokerCatalogItem[] {
  if (Array.isArray(catalog)) return catalog as BrokerCatalogItem[];
  if (
    catalog &&
    typeof catalog === 'object' &&
    Array.isArray((catalog as { items?: unknown }).items)
  ) {
    return (catalog as { items: BrokerCatalogItem[] }).items;
  }
  return [];
}

/** Status popovers are not App surfaces. Bind their Worker calls to the
 *  plugin's settings page (or another openable surface) instead. */
export function resolveBrokerSurface(
  items: BrokerCatalogItem[],
  pluginId: string,
  requestedId: string
): { id: string; generation: number } {
  const own = items.find(
    (item) => item.pluginId === pluginId && item.id === requestedId
  );
  if (
    own &&
    typeof own.kind === 'string' &&
    OPEN_BROKER_KINDS.has(own.kind) &&
    typeof own.generation === 'number'
  ) {
    return { id: requestedId, generation: own.generation };
  }
  const openable = items.filter(
    (item) =>
      item.pluginId === pluginId &&
      typeof item.id === 'string' &&
      typeof item.kind === 'string' &&
      OPEN_BROKER_KINDS.has(item.kind) &&
      typeof item.generation === 'number'
  );
  const chosen =
    openable.find((item) => item.kind === 'settings_page') ?? openable[0];
  if (chosen?.id && typeof chosen.generation === 'number') {
    return { id: chosen.id, generation: chosen.generation };
  }
  return {
    id: requestedId,
    generation: typeof own?.generation === 'number' ? own.generation : 1,
  };
}

export function formatErrorMessage(err: unknown): string {
  if (err instanceof Error && err.message) return err.message;
  if (typeof err === 'string' && err.trim()) return err;
  if (err && typeof err === 'object') {
    const obj = err as Record<string, unknown>;
    for (const key of [
      'message',
      'error',
      'detail',
      'reason',
      'description',
      'cause',
    ]) {
      const val = obj[key];
      if (typeof val === 'string' && val.trim()) {
        return val;
      }
      if (val && typeof val === 'object') {
        const nested = formatErrorMessage(val);
        if (nested && nested !== '[object Object]') {
          return nested;
        }
      }
    }
    try {
      const json = JSON.stringify(err);
      if (json && json !== '{}') return json;
    } catch {
      // ignore
    }
  }
  return String(err);
}

function settingsEqual(
  a: ComputerToolsSettings | null,
  b: ComputerToolsSettings | null
): boolean {
  if (!a || !b) return false;
  if (
    a.allowForeground !== b.allowForeground ||
    a.defaultDelivery !== b.defaultDelivery ||
    a.launchEnabled !== b.launchEnabled ||
    a.clipboardEnabled !== b.clipboardEnabled ||
    a.stopShortcut !== b.stopShortcut
  ) {
    return false;
  }
  const aCustom = a.customBlocklist ?? [];
  const bCustom = b.customBlocklist ?? [];
  if (aCustom.length !== bCustom.length) return false;
  if (!aCustom.every((item, idx) => item === bCustom[idx])) return false;
  const aDefault = a.defaultBlocklist ?? [];
  const bDefault = b.defaultBlocklist ?? [];
  if (aDefault.length !== bDefault.length) return false;
  return aDefault.every(
    (item, idx) =>
      item.key === bDefault[idx]?.key &&
      item.blocked === bDefault[idx]?.blocked
  );
}

function formatShortcutParts(
  shortcut: string,
  platform: 'macos' | 'windows' | 'linux'
): string[] {
  if (!shortcut) return [];
  return shortcut
    .split('+')
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => {
      const lower = part.toLowerCase();
      if (platform === 'macos') {
        if (lower === 'command' || lower === 'cmd' || lower === 'super')
          return '⌘';
        if (lower === 'option' || lower === 'opt' || lower === 'alt')
          return '⌥';
        if (lower === 'control' || lower === 'ctrl') return '⌃';
        if (lower === 'shift') return '⇧';
      } else {
        if (lower === 'control' || lower === 'ctrl') return 'Ctrl';
        if (lower === 'alt' || lower === 'opt' || lower === 'option')
          return 'Alt';
        if (lower === 'shift') return 'Shift';
        if (lower === 'super' || lower === 'win' || lower === 'meta')
          return 'Win';
      }
      if (part === 'Escape') return 'Esc';
      if (part.startsWith('Key') && part.length === 4) return part.slice(3);
      if (part.startsWith('Digit') && part.length === 6) return part.slice(5);
      return PRETTY_KEY_NAMES[part] ?? part;
    });
}

function formatRelativeTime(timestampMs: number): string {
  if (!Number.isFinite(timestampMs)) return tr('Just now', '刚刚');
  const diffSec = Math.max(0, Math.floor((Date.now() - timestampMs) / 1000));
  if (diffSec < 5) return tr('Just now', '刚刚');
  if (diffSec < 60) return tr(`${diffSec} sec ago`, `${diffSec} 秒前`);
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return tr(`${diffMin} min ago`, `${diffMin} 分钟前`);
  const diffHour = Math.floor(diffMin / 60);
  return tr(`${diffHour} hr ago`, `${diffHour} 小时前`);
}

// ============================================================================
// Tahoe Settings Primitive Components
// ============================================================================

function SwitchControl({
  checked,
  disabled,
  onChange,
  ariaLabel,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
  ariaLabel: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      data-state={checked ? 'checked' : 'unchecked'}
      disabled={disabled}
      onClick={() => !disabled && onChange(!checked)}
      className="peer inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border border-border bg-[var(--surface-control)] transition-colors data-[state=checked]:border-[var(--switch-checked-border)] data-[state=checked]:bg-[var(--switch-checked-track)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] focus-visible:ring-offset-0 disabled:cursor-not-allowed disabled:opacity-50"
    >
      <span
        data-state={checked ? 'checked' : 'unchecked'}
        className="pointer-events-none block h-4 w-4 translate-x-0.5 rounded-full bg-background shadow-[var(--shadow-switch-thumb)] ring-0 transition-transform data-[state=checked]:translate-x-[18px] data-[state=checked]:bg-[var(--switch-checked-thumb)] data-[state=unchecked]:translate-x-0.5"
      />
    </button>
  );
}

function AstryxButton({
  variant = 'secondary',
  size = 'md',
  disabled = false,
  onClick,
  title,
  ariaLabel,
  icon,
  children,
  className = '',
  style,
}: {
  variant?: 'primary' | 'secondary' | 'ghost' | 'destructive';
  size?: 'mini' | 'compact' | 'sm' | 'md';
  disabled?: boolean;
  onClick?: React.MouseEventHandler<HTMLButtonElement>;
  title?: string;
  ariaLabel?: string;
  icon?: React.ReactNode;
  children: React.ReactNode;
  className?: string;
  style?: React.CSSProperties;
}) {
  const variantClasses =
    variant === 'primary'
      ? 'x1ewilqj x17wrial x1ilzqfv xq8i9tn x17nn4n9 xkzo27j x1wfwxd8 x13aywxo'
      : variant === 'ghost'
        ? 'xjbqb8w x1tgivj0 x1ilzqfv xq8i9tn x17nn4n9 xkzo27j x1wfwxd8 x13aywxo'
        : variant === 'destructive'
          ? 'destructive x1pjz0fi x1m024r3 x1ilzqfv xq8i9tn x1p73he7 xkzo27j x1wfwxd8 x13aywxo'
          : 'x17x4s8c x1tgivj0 x1ilzqfv xq8i9tn x17nn4n9 xkzo27j x1wfwxd8 x13aywxo';

  const sizeClass = size === 'md' ? 'x1ueg155' : 'x6k0iem';
  const metrics =
    size === 'mini'
      ? { height: 22, font: '11px', pad: 7, icon: 12, gap: 4 }
      : size === 'compact'
        ? { height: 26, font: '12px', pad: 8, icon: 14, gap: 5 }
        : size === 'sm'
          ? {
              height: 28,
              font: 'var(--text-label-size, 0.875rem)',
              pad: 12,
              icon: 16,
              gap: 8,
            }
          : {
              height: 32,
              font: 'var(--text-label-size, 0.875rem)',
              pad: 12,
              icon: 16,
              gap: 8,
            };
  const disabledClasses = disabled
    ? 'x1h6gzvc xbyyjgo x18o3ruo x1c071of x1pdlv7q'
    : 'x3oybdh xk4oym4';

  const fallbackBg =
    variant === 'primary'
      ? 'var(--color-accent, hsl(var(--primary)))'
      : variant === 'ghost'
        ? 'transparent'
        : variant === 'destructive'
          ? 'var(--color-negative, hsl(var(--destructive)))'
          : 'var(--color-neutral, var(--surface-control-solid, hsl(220 14% 94%)))';

  const fallbackColor =
    variant === 'primary'
      ? 'var(--color-on-accent, hsl(var(--primary-foreground)))'
      : variant === 'destructive'
        ? 'var(--color-on-negative, #ffffff)'
        : 'var(--color-text-primary, var(--text-strong, hsl(var(--foreground))))';

  const resolvedFontSize = metrics.font;

  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      title={title}
      aria-label={ariaLabel}
      data-variant={variant}
      data-size={size}
      className={`astryx-button ${variant} ${size} x1n2onr6 x3nfvp2 x6s0dn4 xl56j7k x1txdalj xce4md1 xrrkdod xc342km xng3xce x1jxw6zd xjb2p0i x1kq96og x1e4wzip xuxw1ft x1ypdohk xrafxwg xuedmi6 x12w9bfk xlr8y92 x1gnnqk1 ${sizeClass} ${variantClasses} ${disabledClasses} ${className}`.trim()}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        justifyContent: 'center',
        gap: `${metrics.gap}px`,
        height: `${metrics.height}px`,
        minHeight: `${metrics.height}px`,
        paddingInline: `${metrics.pad}px`,
        border: 'none',
        borderRadius: 'var(--_button-radius, var(--radius-element, 8px))',
        backgroundColor: fallbackBg,
        color: fallbackColor,
        fontSize: resolvedFontSize,
        fontWeight: 'var(--font-weight-medium, 500)',
        lineHeight: 'var(--text-label-leading, 1.4286)',
        whiteSpace: 'nowrap',
        flexShrink: 0,
        cursor: disabled ? 'not-allowed' : 'pointer',
        opacity: disabled ? 0.5 : 1,
        boxShadow: 'none',
        ...style,
      }}
    >
      {icon ? (
        <span
          className="astryx-button-icon x3nfvp2 x6s0dn4 xl56j7k x2lah0s"
          aria-hidden="true"
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            justifyContent: 'center',
            width: `${metrics.icon}px`,
            height: `${metrics.icon}px`,
            flexShrink: 0,
          }}
        >
          {icon}
        </span>
      ) : null}
      <span
        className="astryx-button-content xjp7ctv"
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          fontSize: resolvedFontSize,
          lineHeight: 1,
        }}
      >
        {children}
      </span>
    </button>
  );
}

function AstryxSearchInput({
  id: idProp,
  value,
  onChange,
  onKeyDown,
  placeholder,
  ariaLabel,
  className = '',
  style,
}: {
  id?: string;
  value: string;
  onChange: (next: string) => void;
  onKeyDown?: React.KeyboardEventHandler<HTMLInputElement>;
  placeholder?: string;
  ariaLabel?: string;
  showSearchIcon?: boolean;
  className?: string;
  style?: React.CSSProperties;
}) {
  const generatedId = useId();
  const inputId = idProp ?? `astryx-ti-${generatedId}`;
  const labelId = `astryx-ti-label-${generatedId}`;
  const inputRef = useRef<HTMLInputElement | null>(null);
  const labelText = ariaLabel || placeholder || tr('Search', '搜索');

  return (
    <div
      className={`astryx-field ${className}`.trim()}
      style={{
        display: 'flex',
        flexDirection: 'column',
        flex: '1 1 200px',
        minWidth: 0,
        width: '100%',
        ...style,
      }}
    >
            <label
        id={labelId}
        htmlFor={inputId}
        className="astryx-field-label"
        style={{
          position: 'absolute',
          width: '1px',
          height: '1px',
          padding: 0,
          margin: '-1px',
          overflow: 'hidden',
          clip: 'rect(0, 0, 0, 0)',
          whiteSpace: 'nowrap',
          border: 0,
        }}
      >
        {labelText}
      </label>
      <div
        data-size="md"
        className="astryx-text-input md"
        onClick={(e) => {
          if ((e.target as HTMLElement).closest('button')) return;
          inputRef.current?.focus();
        }}
      >
        <input
          ref={inputRef}
          id={inputId}
          type="text"
          value={value}
          aria-label={ariaLabel}
          aria-labelledby={labelId}
          onChange={(e) => onChange(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={placeholder}
          className="astryx-text-input__inner"
        />
        {value !== '' ? (
          <button
            type="button"
            className="astryx-text-input__clear"
            aria-label={tr(`Clear ${labelText}`, `清除 ${labelText}`)}
            onClick={(e) => {
              e.stopPropagation();
              onChange('');
              inputRef.current?.focus();
            }}
          >
            <svg
              xmlns="http://www.w3.org/2000/svg"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.5}
              strokeLinecap="round"
              strokeLinejoin="round"
              style={{ width: '16px', height: '16px', display: 'block' }}
              aria-hidden="true"
            >
              <path d="M6 6l12 12M6 18L18 6" />
            </svg>
          </button>
        ) : null}
      </div>
    </div>
  );
}

interface SettingsSelectOption<T extends string | number> {
  value: T;
  label: string;
  disabled?: boolean;
}

function findFixedContainingBlock(startEl: Element | null): HTMLElement | null {
  if (typeof window === 'undefined' || !startEl) return null;
  let curr: HTMLElement | null =
    startEl instanceof HTMLElement ? startEl : startEl.parentElement;
  while (curr && curr !== document.body && curr !== document.documentElement) {
    if (curr.hasAttribute('data-radix-popper-content-wrapper')) {
      return curr;
    }
    const style = window.getComputedStyle(curr);
    const webkitBackdrop = (
      style as unknown as { webkitBackdropFilter?: string }
    ).webkitBackdropFilter;
    if (
      (style.transform && style.transform !== 'none') ||
      (style.translate && style.translate !== 'none') ||
      (style.scale && style.scale !== 'none') ||
      (style.rotate && style.rotate !== 'none') ||
      (style.perspective && style.perspective !== 'none') ||
      (style.backdropFilter && style.backdropFilter !== 'none') ||
      (webkitBackdrop && webkitBackdrop !== 'none') ||
      (style.filter && style.filter !== 'none') ||
      (style.contain && /(paint|layout|strict|content)/.test(style.contain)) ||
      (style.willChange &&
        /(transform|perspective|filter|backdrop-filter)/.test(style.willChange))
    ) {
      return curr;
    }
    curr = curr.parentElement;
  }
  return null;
}

function SettingsSelect<T extends string | number>({
  id,
  value,
  options,
  onChange,
  ariaLabel,
  disabled = false,
  size = 'default',
  width = 220,
}: {
  id?: string;
  value: T;
  options: Array<SettingsSelectOption<T>>;
  onChange: (next: T) => void;
  ariaLabel?: string;
  disabled?: boolean;
  size?: 'default' | 'compact';
  width?: number | string;
}) {
  const rootRef = useRef<HTMLSpanElement>(null);
  const triggerRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuId = useId();
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const [menuPos, setMenuPos] = useState<{
    top: number;
    left: number;
    width: number;
    maxHeight: number;
    viewportTop: number;
    viewportLeft: number;
  } | null>(null);

  const selectedIndex = options.findIndex((opt) => opt.value === value);
  const selected = selectedIndex >= 0 ? options[selectedIndex] : options[0];

  const updatePosition = useCallback(() => {
    const el = triggerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const viewportH =
      typeof window !== 'undefined' ? window.innerHeight || 768 : 768;
    const viewportW =
      typeof window !== 'undefined' ? window.innerWidth || 1024 : 1024;
    const gap = 4;
    const minMenuWidth =
      typeof width === 'number'
        ? Math.max(rect.width, width)
        : Math.max(rect.width, 120);

    const portalEl =
      rootRef.current?.closest(
        '.settings-page, [data-astryx-theme], .legacy-design'
      ) ?? (typeof document !== 'undefined' ? document.body : null);
    const fixedContainer = findFixedContainingBlock(portalEl);

    let offsetLeft = 0;
    let offsetTop = 0;
    if (fixedContainer) {
      const cbRect = fixedContainer.getBoundingClientRect();
      if (
        cbRect.width > 0 ||
        cbRect.height > 0 ||
        cbRect.left !== 0 ||
        cbRect.top !== 0
      ) {
        offsetLeft = cbRect.left;
        offsetTop = cbRect.top;
      }
    }

    let boundsLeft = 0;
    let boundsTop = 0;
    let boundsRight = viewportW;
    let boundsBottom = viewportH;
    if (typeof window !== 'undefined' && portalEl) {
      let clipCurr: HTMLElement | null =
        portalEl instanceof HTMLElement ? portalEl : portalEl.parentElement;
      while (
        clipCurr &&
        clipCurr !== document.body &&
        clipCurr !== document.documentElement
      ) {
        const style = window.getComputedStyle(clipCurr);
        const overflow = `${style.overflow} ${style.overflowX} ${style.overflowY}`;
        if (/(hidden|clip)/.test(overflow)) {
          const clipRect = clipCurr.getBoundingClientRect();
          if (clipRect.width > 0 && clipRect.height > 0) {
            boundsLeft = Math.max(boundsLeft, clipRect.left);
            boundsTop = Math.max(boundsTop, clipRect.top);
            boundsRight = Math.min(boundsRight, clipRect.right);
            boundsBottom = Math.min(boundsBottom, clipRect.bottom);
          }
        }
        if (clipCurr === fixedContainer) break;
        clipCurr = clipCurr.parentElement;
      }
    }

    const spaceBelow = boundsBottom - rect.bottom - gap;
    const spaceAbove = rect.top - boundsTop - gap;
    const openAbove = spaceBelow < 180 && spaceAbove > spaceBelow;
    const maxHeight = Math.min(
      280,
      Math.max(120, openAbove ? spaceAbove - 8 : spaceBelow - 8)
    );
    const estimatedMenuHeight = Math.min(maxHeight, options.length * 32 + 10);
    const viewportTop = openAbove
      ? Math.max(boundsTop + 8, rect.top - gap - estimatedMenuHeight)
      : rect.bottom + gap;
    const viewportLeft = Math.max(
      boundsLeft + 8,
      Math.min(rect.left, boundsRight - minMenuWidth - 8)
    );
    setMenuPos({
      top: viewportTop - offsetTop,
      left: viewportLeft - offsetLeft,
      width: minMenuWidth,
      maxHeight,
      viewportTop,
      viewportLeft,
    });
  }, [options.length, width]);

  useEffect(() => {
    if (!open) return;
    updatePosition();
    window.addEventListener('scroll', updatePosition, true);
    window.addEventListener('resize', updatePosition);
    return () => {
      window.removeEventListener('scroll', updatePosition, true);
      window.removeEventListener('resize', updatePosition);
    };
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open || !menuPos || !menuRef.current) return;
    const actualRect = menuRef.current.getBoundingClientRect();
    if (actualRect.width <= 0 && actualRect.height <= 0) return;
    const deltaLeft = menuPos.viewportLeft - actualRect.left;
    const deltaTop = menuPos.viewportTop - actualRect.top;
    if (Math.abs(deltaLeft) > 1 || Math.abs(deltaTop) > 1) {
      setMenuPos((prev) =>
        prev
          ? {
              ...prev,
              left: prev.left + deltaLeft,
              top: prev.top + deltaTop,
            }
          : prev
      );
    }
  }, [open, menuPos]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent | PointerEvent) => {
      const target = event.target as Node | null;
      if (
        target &&
        (rootRef.current?.contains(target) || menuRef.current?.contains(target))
      ) {
        return;
      }
      setOpen(false);
    };
    document.addEventListener('pointerdown', onPointerDown);
    return () => document.removeEventListener('pointerdown', onPointerDown);
  }, [open]);

  const selectAtIndex = (index: number) => {
    const opt = options[index];
    if (!opt || opt.disabled) return;
    onChange(opt.value);
    setOpen(false);
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (!open) {
        setActiveIndex(selectedIndex >= 0 ? selectedIndex : 0);
        setOpen(true);
      } else {
        setActiveIndex((prev) => (prev + 1) % options.length);
      }
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (!open) {
        setActiveIndex(selectedIndex >= 0 ? selectedIndex : 0);
        setOpen(true);
      } else {
        setActiveIndex((prev) => (prev - 1 + options.length) % options.length);
      }
    } else if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      if (open && activeIndex >= 0) {
        selectAtIndex(activeIndex);
      } else {
        setActiveIndex(selectedIndex >= 0 ? selectedIndex : 0);
        setOpen(true);
      }
    } else if (event.key === 'Escape' && open) {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    }
  };

  const portalRoot =
    rootRef.current?.closest('.settings-page, [data-astryx-theme], .legacy-design') ??
    (typeof document !== 'undefined' ? document.body : null);

  const resolvedFontSize = size === 'compact' ? '11.5px' : '12px';

  const menuNode =
    open && menuPos ? (
      <div
        ref={menuRef}
        id={menuId}
        role="listbox"
        aria-label={ariaLabel}
        data-floating-layer="popover"
        className="astryx-select-menu tahoe-popover x1prclbq x1hviunn x1i5ehqx xrzjruh"
        style={{
          position: 'fixed',
          zIndex: 10005,
          top: `${menuPos.top}px`,
          left: `${menuPos.left}px`,
          width: `${menuPos.width}px`,
          maxHeight: `${menuPos.maxHeight}px`,
          padding: 'var(--spacing-1, 4px)',
          borderRadius: 'var(--radius-container, 12px)',
          backgroundColor:
            'var(--color-background-popover, var(--surface-popover, #ffffff))',
          border:
            '1px solid var(--border-glass, var(--color-border, rgba(0, 0, 0, 0.08)))',
          boxShadow:
            'var(--shadow-popover, var(--shadow-low, 0 8px 24px rgba(0, 0, 0, 0.12)))',
          fontSize: resolvedFontSize,
          lineHeight: 1.35,
          boxSizing: 'border-box',
          overflowY: 'auto',
        }}
        onPointerDown={(e) => {
          e.preventDefault();
          e.stopPropagation();
        }}
        onMouseDown={(e) => {
          e.preventDefault();
          e.stopPropagation();
        }}
      >
        {options.map((opt, idx) => {
          const isSelected = opt.value === value;
          const isActive = activeIndex === idx;
          return (
            <div
              key={String(opt.value)}
              role="option"
              aria-selected={isSelected}
              data-active={isActive ? 'true' : undefined}
              data-disabled={opt.disabled ? 'true' : undefined}
              className={`astryx-select-option x9f619 x78zum5 x6s0dn4 x1qughib x1txdalj xh8yej3 xlsj2fj xh6dtrn x9ynric x1tgivj0 xjbqb8w x1ypdohk x1yc453h x1a2a7pz ${
                size === 'compact' ? 'xu0wf1k xf314gf' : 'x1vofgu7'
              } ${isActive ? 'x1lmrjuc' : ''} ${isSelected ? 'x1e4wzip' : ''}`}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 'var(--spacing-2, 8px)',
                padding:
                  size === 'compact'
                    ? 'var(--spacing-1, 5px) var(--spacing-2, 8px)'
                    : 'var(--spacing-1-5, 6px) var(--spacing-2, 8px)',
                borderRadius: 'var(--radius-element, 8px)',
                fontSize: resolvedFontSize,
                lineHeight: 1.35,
                fontWeight: isSelected
                  ? 'var(--font-weight-medium, 500)'
                  : 'var(--font-weight-normal, 400)',
                color: 'var(--color-text-primary, var(--text-strong))',
                backgroundColor: isActive
                  ? 'var(--color-overlay-hover, var(--surface-control-hover, rgba(0, 0, 0, 0.05)))'
                  : 'transparent',
                cursor: opt.disabled ? 'not-allowed' : 'pointer',
                opacity: opt.disabled ? 0.5 : 1,
                userSelect: 'none',
              }}
              onMouseEnter={() => {
                if (!opt.disabled) setActiveIndex(idx);
              }}
              onClick={() => selectAtIndex(idx)}
            >
              <span
                className="astryx-select-option-label"
                style={{
                  minWidth: 0,
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                  fontSize: resolvedFontSize,
                  lineHeight: 1.35,
                }}
              >
                {opt.label}
              </span>
              {isSelected ? (
                <svg
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                  className="astryx-select-option-check"
                  style={{
                    flexShrink: 0,
                    width: '14px',
                    height: '14px',
                    color: 'var(--color-icon-accent, var(--color-accent, hsl(var(--primary))))',
                  }}
                >
                  <path d="M20 6 9 17l-5-5" />
                </svg>
              ) : null}
            </div>
          );
        })}
      </div>
    ) : null;

  return (
    <span
      ref={rootRef}
      className={`astryx-select ${size === 'compact' ? 'astryx-select--compact' : ''}`}
      style={{
        display: 'inline-block',
        width: typeof width === 'number' ? `${width}px` : width,
        maxWidth: '100%',
        flexShrink: 0,
      }}
    >
      <div
        ref={triggerRef}
        id={id}
        role="combobox"
        tabIndex={disabled ? -1 : 0}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={menuId}
        aria-disabled={disabled || undefined}
        className={`astryx-selector input ${
          size === 'compact' ? 'sm x6k0iem' : 'md x1ueg155'
        } astryx-select-trigger ${
          open ? 'is-open' : ''
        } x9f619 x1n2onr6 x1vjfegm x78zum5 x6s0dn4 x1litavf x1y0btm7 xvy26l8 x6q1khz x1832zxr xvdfih8 x10xzikg x12zzom9 xuedmi6 x12w9bfk xlr8y92 x1gnnqk1 x12y27fx xuihb5h x1a2a7pz x1qughib x1txdalj xh8yej3 xce4md1 xrrkdod x9ynric x1kq96og x1tgivj0 x1ypdohk`}
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: size === 'compact' ? '6px' : 'var(--spacing-2, 8px)',
          width: '100%',
          height:
            size === 'compact'
              ? 'var(--size-element-sm, 28px)'
              : 'var(--size-element-md, 32px)',
          minHeight:
            size === 'compact'
              ? 'var(--size-element-sm, 28px)'
              : 'var(--size-element-md, 32px)',
          paddingInline:
            size === 'compact' ? 'var(--spacing-2, 8px)' : '10px',
          borderRadius: 'var(--_field-radius, var(--radius-element, 10px))',
          fontSize: resolvedFontSize,
          lineHeight: 1.25,
          fontWeight: 'var(--font-weight-normal, 400)',
          userSelect: 'none',
          boxSizing: 'border-box',
          ...(open
            ? {
                borderColor: 'var(--color-accent, hsl(var(--primary)))',
                boxShadow:
                  'inset 0 0 0 2px var(--color-accent-muted, hsl(var(--primary) / 0.16))',
              }
            : {}),
        }}
        onClick={() => {
          if (disabled) return;
          if (open) {
            setOpen(false);
          } else {
            setActiveIndex(selectedIndex >= 0 ? selectedIndex : 0);
            setOpen(true);
          }
        }}
        onKeyDown={handleKeyDown}
      >
        <span
          className="astryx-select-trigger-label x1lliihq x6ikm8r x10wlt62 xlyipyv xuxw1ft"
          style={{
            flex: '1 1 auto',
            minWidth: 0,
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
            fontSize: resolvedFontSize,
            lineHeight: 1.25,
          }}
        >
          {selected ? selected.label : ''}
        </span>
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
          className="astryx-select-chevron"
          style={{
            flexShrink: 0,
            width: size === 'compact' ? '12px' : '14px',
            height: size === 'compact' ? '12px' : '14px',
            color: 'var(--color-icon-secondary, var(--text-muted))',
            transform: open ? 'rotate(180deg)' : 'rotate(0deg)',
            transition: 'transform 150ms cubic-bezier(0.22, 1, 0.36, 1)',
          }}
        >
          <path d="m6 9 6 6 6-6" />
        </svg>
      </div>

      {menuNode
        ? portalRoot
          ? createPortal(menuNode, portalRoot)
          : menuNode
        : null}
    </span>
  );
}

function SectionGroup({
  title,
  description,
  icon,
  action,
  children,
}: {
  title: string;
  description?: string;
  icon: React.ReactNode;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="settings-section space-y-3">
      <div className="flex items-end justify-between gap-3">
        <div className="min-w-0">
          <h3 className="flex items-center gap-2 text-sm font-semibold">
            <span className="inline-flex h-4 w-4 shrink-0 items-center justify-center text-muted-foreground">
              {icon}
            </span>
            <span>{title}</span>
          </h3>
          {description ? (
            <p className="settings-section__description">{description}</p>
          ) : null}
        </div>
        {action ? <div className="shrink-0">{action}</div> : null}
      </div>
      <div className="settings-card rounded-lg border">
        {children}
      </div>
    </section>
  );
}

const Icons = {
  Monitor: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <rect width="20" height="14" x="2" y="3" rx="2" />
      <line x1="8" x2="16" y1="21" y2="21" />
      <line x1="12" x2="12" y1="17" y2="21" />
    </svg>
  ),
  AppWindow: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <rect x="2" y="4" width="20" height="16" rx="2" />
      <path d="M10 4v4" />
      <path d="M2 8h20" />
      <path d="M6 4v4" />
    </svg>
  ),
  Cpu: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <rect width="16" height="16" x="4" y="4" rx="2" />
      <rect width="6" height="6" x="9" y="9" rx="1" />
      <path d="M15 2v2" />
      <path d="M15 20v2" />
      <path d="M2 15h2" />
      <path d="M2 9h2" />
      <path d="M20 15h2" />
      <path d="M20 9h2" />
      <path d="M9 2v2" />
      <path d="M9 20v2" />
    </svg>
  ),
  Shield: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" />
    </svg>
  ),
  MousePointer: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <path d="m3 3 7.07 16.97 2.51-7.39 7.39-2.51L3 3z" />
      <path d="m13 13 6 6" />
    </svg>
  ),
  Ban: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <circle cx="12" cy="12" r="10" />
      <path d="m4.9 4.9 14.2 14.2" />
    </svg>
  ),
  Activity: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-4 w-4"
    >
      <path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2" />
    </svg>
  ),
  Refresh: ({ spinning }: { spinning?: boolean }) => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={`h-3.5 w-3.5 ${spinning ? 'animate-spin' : ''}`}
      style={{ width: '13px', height: '13px' }}
    >
      <path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8" />
      <path d="M21 3v5h-5" />
      <path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16" />
      <path d="M8 16H3v5" />
    </svg>
  ),
  OctagonStop: () => (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      className="h-3.5 w-3.5"
    >
      <polygon points="7.86 2 16.14 2 22 7.86 22 16.14 16.14 22 7.86 22 2 16.14 2 7.86 7.86 2" />
      <rect x="9" y="9" width="6" height="6" rx="1" />
    </svg>
  ),
};

// ============================================================================
// Local Application Scanner & Picker Modal (for "拒绝共享应用名单")
// ============================================================================

function formatAppBlockEntry(app: LocalAppEntry): string {
  const name = app.name.trim();
  const exe = (app.exeName || app.identifier || '').trim();
  if (!exe) return name;
  const stem = exe.replace(/\.(exe|app)$/i, '');
  if (!name || name.toLowerCase() === exe.toLowerCase() || name.toLowerCase() === stem.toLowerCase()) {
    return exe;
  }
  return `${name} (${exe})`;
}

function LocalAppPickerModal({
  open,
  onClose,
  invoke,
  existingMatchers,
  onConfirm,
}: {
  open: boolean;
  onClose: () => void;
  invoke: (
    method: string,
    params?: Record<string, unknown>
  ) => Promise<unknown>;
  existingMatchers: Set<string>;
  onConfirm: (selectedEntries: string[]) => void;
}) {
  const [apps, setApps] = useState<LocalAppEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState('');
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(new Set());

  const scanApps = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = (await invoke('computer.listLocalApps', {})) as
        | LocalAppEntry[]
        | null;
      setApps(Array.isArray(res) ? res : []);
    } catch (err) {
      setError(formatErrorMessage(err));
    } finally {
      setLoading(false);
    }
  }, [invoke]);

  useEffect(() => {
    if (open) {
      setSelectedKeys(new Set());
      setSearchQuery('');
      void scanApps();
    }
  }, [open, scanApps]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  const isAlreadyBlocked = (app: LocalAppEntry): boolean => {
    const formatted = formatAppBlockEntry(app).toLowerCase();
    const nameLower = app.name.trim().toLowerCase();
    const exeLower = (app.exeName || app.identifier || '').trim().toLowerCase();
    const stemLower = exeLower.replace(/\.(exe|app)$/i, '');
    return (
      existingMatchers.has(formatted) ||
      (Boolean(nameLower) && existingMatchers.has(nameLower)) ||
      (Boolean(exeLower) && existingMatchers.has(exeLower)) ||
      (Boolean(stemLower) && existingMatchers.has(stemLower))
    );
  };

  const filteredApps = apps.filter((app) => {
    if (!searchQuery.trim()) return true;
    const q = searchQuery.toLowerCase();
    return (
      app.name.toLowerCase().includes(q) ||
      app.identifier.toLowerCase().includes(q) ||
      (app.exeName && app.exeName.toLowerCase().includes(q)) ||
      (app.path && app.path.toLowerCase().includes(q))
    );
  });

  const toggleSelect = (entryStr: string) => {
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(entryStr)) {
        next.delete(entryStr);
      } else {
        next.add(entryStr);
      }
      return next;
    });
  };

  const handleConfirm = () => {
    if (selectedKeys.size > 0) {
      onConfirm(Array.from(selectedKeys));
    }
    onClose();
  };

  return (
    <div
      data-floating-layer="modal"
      className="fixed inset-0 z-[9999] flex items-center justify-center p-4"
      style={{
        position: 'fixed',
        inset: 0,
        zIndex: 9999,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        padding: '20px',
      }}
    >
      <div
        className="dialog-backdrop fixed inset-0"
        aria-hidden="true"
        style={{ position: 'fixed', inset: 0 }}
        onClick={onClose}
      />
      <div
        role="dialog"
        aria-modal="true"
        aria-label={tr('Choose local apps to block', '选择本机拒绝共享的应用')}
        className="dialog-surface relative z-[9999] flex w-full max-w-xl flex-col overflow-hidden rounded-xl border"
        style={{
          position: 'relative',
          zIndex: 9999,
          display: 'flex',
          flexDirection: 'column',
          width: 'min(100%, 600px)',
          maxHeight: 'min(78vh, 580px)',
          overflow: 'hidden',
          borderRadius: 'var(--radius-container, 12px)',
          border: '1px solid var(--border-glass, hsl(var(--border)))',
          background: 'var(--surface-dialog, hsl(var(--popover)))',
          boxShadow: 'var(--shadow-popover, 0 24px 64px rgba(0, 0, 0, 0.28))',
        }}
      >
        <div
          style={{ flexShrink: 0, padding: '22px 24px 14px' }}
        >
          <h3
            className="text-sm font-semibold"
            style={{
              margin: 0,
              fontSize: '15px',
              fontWeight: 600,
              lineHeight: 1.4,
              color: 'var(--color-text-primary, var(--text-strong))',
            }}
          >
            {tr('Choose local apps', '选择本机应用')}
          </h3>
          <p
            className="text-xs text-muted-foreground"
            style={{
              margin: '4px 0 0',
              fontSize: '12px',
              lineHeight: 1.5,
              color: 'var(--color-text-secondary, var(--text-muted))',
            }}
          >
            {tr(
              'Scans running and installed apps on this computer. Select the apps to add to the blocklist.',
              '扫描本机运行中及已安装的应用，勾选需要加入禁止访问名单的应用。'
            )}
          </p>
        </div>

        <div
          className="flex items-center gap-2.5"
          style={{ flexShrink: 0, padding: '0 24px 14px' }}
        >
          <AstryxSearchInput
            value={searchQuery}
            onChange={setSearchQuery}
            placeholder={tr(
              'Search by app name, executable (.exe), or install path...',
              '搜索应用名称、执行文件名 (.exe) 或安装路径...'
            )}
            ariaLabel={tr('Search local apps', '搜索本机应用')}
            className="min-w-0 flex-1"
            style={{ flex: '1 1 200px', minWidth: 0 }}
          />
          <AstryxButton
            variant="secondary"
            size="md"
            disabled={loading}
            onClick={() => void scanApps()}
            icon={<Icons.Refresh spinning={loading} />}
          >
            {tr('Scan again', '重新扫描')}
          </AstryxButton>
        </div>

        {error ? (
          <div
            className="settings-message settings-message-error px-3 py-2 text-xs"
            role="alert"
            style={{ flexShrink: 0, margin: '0 24px 12px' }}
          >
            {error}
          </div>
        ) : null}

        <div
          className="flex-1 overflow-y-auto"
          style={{
            flex: '1 1 auto',
            minHeight: 0,
            overflowY: 'auto',
            padding: '4px 24px 16px',
          }}
        >
          {loading && apps.length === 0 ? (
            <div className="flex items-center justify-center py-12 text-xs text-muted-foreground">
              {tr('Scanning local apps...', '正在扫描本机应用列表...')}
            </div>
          ) : filteredApps.length === 0 ? (
            <div className="flex flex-col items-center justify-center py-12 text-center text-xs text-muted-foreground">
              <p>
                {tr('No matching local apps found.', '未找到匹配的本机应用。')}
              </p>
              <p className="mt-1">
                {tr(
                  'You can also use "Choose executable" to locate the app\'s .exe file directly.',
                  '您也可以通过「选择执行文件」直接定位应用程序的 .exe 文件。'
                )}
              </p>
            </div>
          ) : (
            <div className="divide-y divide-[var(--border-subtle,hsl(var(--border)))] rounded-lg border border-[var(--border-subtle,hsl(var(--border)))]">
              {filteredApps.map((app) => {
                const entryStr = formatAppBlockEntry(app);
                const already = isAlreadyBlocked(app);
                const checked = already || selectedKeys.has(entryStr);
                return (
                  <label
                    key={`${app.identifier}-${app.path ?? ''}`}
                    className={`flex cursor-pointer items-center justify-between gap-3 px-3 py-2.5 text-xs transition-colors ${
                      already
                        ? 'opacity-60 cursor-default'
                        : checked
                          ? 'bg-primary/5'
                          : 'hover:bg-[var(--surface-control-hover,hsl(var(--muted)/0.4))]'
                    }`}
                  >
                    <div className="flex min-w-0 items-center gap-2.5">
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={already}
                        onChange={() => !already && toggleSelect(entryStr)}
                        className="rounded"
                      />
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="truncate font-medium text-foreground">
                            {app.name}
                          </span>
                          {app.exeName &&
                          app.exeName.toLowerCase() !== app.name.toLowerCase() ? (
                            <span className="settings-meta-chip px-1.5 py-0.2 font-mono text-[11px] text-muted-foreground">
                              {app.exeName}
                            </span>
                          ) : null}
                          {app.running ? (
                            <span className="agent-registry-status settings-status-pill-success">
                              {tr('Running', '运行中')}
                            </span>
                          ) : null}
                        </div>
                        {app.path ? (
                          <p className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">
                            {app.path}
                          </p>
                        ) : null}
                      </div>
                    </div>
                    {already ? (
                      <span className="shrink-0 text-[11px] text-muted-foreground">
                        {tr('Already on the list', '已在名单中')}
                      </span>
                    ) : null}
                  </label>
                );
              })}
            </div>
          )}
        </div>

        <div
          className="flex items-center justify-between border-t border-[var(--border-subtle,hsl(var(--border)))]"
          style={{ flexShrink: 0, padding: '14px 24px' }}
        >
          <span className="text-xs text-muted-foreground">
            {tr(
              `${selectedKeys.size} selected`,
              `已选择 ${selectedKeys.size} 个应用`
            )}
          </span>
          <div className="flex items-center gap-2">
            <AstryxButton variant="secondary" size="md" onClick={onClose}>
              {tr('Cancel', '取消')}
            </AstryxButton>
            <AstryxButton
              variant="primary"
              size="md"
              disabled={selectedKeys.size === 0}
              onClick={handleConfirm}
            >
              {tr('Add', '确定添加')}
            </AstryxButton>
          </div>
        </div>
      </div>
    </div>
  );
}

// ============================================================================
// Main Computer Use Settings View (Tahoe Settings Design System)
// ============================================================================

function sameJson(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  try {
    return JSON.stringify(a) === JSON.stringify(b);
  } catch {
    return false;
  }
}

export default function ComputerUseSettingsView({
  environment,
}: {
  environment?: PluginRemoteEnvironment;
}) {
  const [savedSettings, setSavedSettings] =
    useState<ComputerToolsSettings | null>(null);
  const [draft, setDraft] = useState<ComputerToolsSettings | null>(null);
  const [status, setStatus] = useState<ComputerStatus | null>(null);
  const [stopKeyStatus, setStopKeyStatus] = useState<StopKeyStatus | null>(
    null
  );
  const [activity, setActivity] = useState<ComputerActivityPayload[]>([]);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [appPickerOpen, setAppPickerOpen] = useState(false);
  const [pickingExe, setPickingExe] = useState(false);
  const [recordingShortcut, setRecordingShortcut] = useState(false);
  const [customBlockInput, setCustomBlockInput] = useState('');

  const selectDeliveryId = useId();
  const customBlockInputId = useId();

  useEffect(() => retainStyle('dimo-plugin-computer-use', appCss), [appCss]);

  const invokeQueueRef = useRef<Promise<unknown>>(Promise.resolve());
  const renewedSessionRef = useRef<{
    token: string;
    surfaceId: string;
    generation: number;
    sequence: number;
  } | null>(null);

  const invoke = useCallback(
    async (
      method: string,
      params: Record<string, unknown> = {}
    ): Promise<unknown> => {
      const cleanParams = (
        params && Object.keys(params).length === 0
          ? params
          : JSON.parse(JSON.stringify(params ?? {}))
      ) as Record<string, unknown>;

      const tryRenewedHostInvoke = async (): Promise<unknown> => {
        const electronBackend = (
          globalThis as unknown as {
            dimoDesktop?: {
              backend?: { baseUrl?: string; token?: string };
            };
          }
        ).dimoDesktop?.backend;
        const baseUrl = electronBackend?.baseUrl?.trim().replace(/\/+$/, '');
        const token = electronBackend?.token?.trim();
        if (!baseUrl || !token) {
          throw new Error('Host invoke bridge unavailable');
        }
        const pluginId = environment?.pluginId || 'dimo-plugin-computer-use';
        let surfaceId = environment?.surfaceId || 'computer-use';

        const callAppCmd = async (
          command: string,
          args: Record<string, unknown>
        ) => {
          const response = await fetch(
            `${baseUrl}/api/v1/call/${encodeURIComponent(command)}`,
            {
              method: 'POST',
              headers: {
                'Content-Type': 'application/json',
                Authorization: `Bearer ${token}`,
              },
              body: JSON.stringify({
                operation_id: globalThis.crypto.randomUUID(),
                args,
              }),
            }
          );
          if (!response.ok) {
            throw new Error(`Host command ${command} failed (${response.status})`);
          }
          const envelope = (await response.json()) as { data?: unknown } | unknown;
          return envelope && typeof envelope === 'object' && 'data' in envelope
            ? (envelope as { data: unknown }).data
            : envelope;
        };

        if (!renewedSessionRef.current) {
          let generation = 1;
          try {
            const catalog = await callAppCmd('plugin_contribution_catalog', {});
            const broker = resolveBrokerSurface(
              catalogItems(catalog),
              pluginId,
              surfaceId
            );
            surfaceId = broker.id;
            generation = broker.generation;
          } catch {
            // use the requested surface and generation 1
          }
          const bytes = new Uint8Array(24);
          globalThis.crypto.getRandomValues(bytes);
          const clientToken = Array.from(bytes, (b) =>
            b.toString(16).padStart(2, '0')
          ).join('');
          const opened = (await callAppCmd('plugin_surface_open', {
            pluginId,
            surfaceId,
            generation,
            token: clientToken,
          })) as { token?: string } | null;
          if (!opened?.token) {
            throw new Error('Failed to renew plugin surface session');
          }
          renewedSessionRef.current = {
            token: opened.token,
            surfaceId,
            generation,
            sequence: 0,
          };
        }

        const session = renewedSessionRef.current;
        session.sequence += 1;
        try {
          return await callAppCmd('plugin_surface_invoke', {
            pluginId,
            surfaceId: session.surfaceId,
            generation: session.generation,
            token: session.token,
            requestId: globalThis.crypto.randomUUID(),
            sequence: session.sequence,
            method: 'surface.createSession',
            params: {
              rpcMethod: method,
              rpcParams: cleanParams,
            },
          });
        } catch (err) {
          renewedSessionRef.current = null;
          throw err;
        }
      };

      const run = async () => {
        if (environment?.invoke && !renewedSessionRef.current) {
          try {
            return await environment.invoke('surface.createSession', {
              rpcMethod: method,
              rpcParams: cleanParams,
            });
          } catch (hostErr) {
            const msg = formatErrorMessage(hostErr);
            const isSessionError =
              msg.includes('expired') ||
              msg.includes('revoked') ||
              msg.includes('generation') ||
              msg.includes('sequence') ||
              msg.includes('Worker');
            if (!isSessionError) {
              throw hostErr;
            }
            try {
              return await tryRenewedHostInvoke();
            } catch {
              throw hostErr;
            }
          }
        }

        return await tryRenewedHostInvoke();
      };

      const next = invokeQueueRef.current.then(run, run);
      invokeQueueRef.current = next.catch(() => undefined);
      return await next;
    },
    [environment]
  );

  const refreshLiveState = useCallback(
    async (updateSettings = false) => {
      try {
        const snapshot = (await invoke('computer.snapshotState', {})) as {
          settings?: ComputerToolsSettings;
          status?: ComputerStatus;
          stopKeyStatus?: StopKeyStatus;
          activity?: ComputerActivityPayload[];
        } | null;

        if (snapshot && snapshot.status) {
          if (updateSettings && snapshot.settings) {
            setSavedSettings((prev) =>
              sameJson(prev, snapshot.settings) ? prev : snapshot.settings!
            );
            setDraft((prev) => prev ?? structuredClone(snapshot.settings!));
          }
          setStatus((prev) =>
            sameJson(prev, snapshot.status) ? prev : snapshot.status!
          );
          if (snapshot.stopKeyStatus) {
            setStopKeyStatus((prev) =>
              sameJson(prev, snapshot.stopKeyStatus)
                ? prev
                : snapshot.stopKeyStatus!
            );
          }
          if (Array.isArray(snapshot.activity)) {
            setActivity((prev) =>
              sameJson(prev, snapshot.activity) ? prev : snapshot.activity!
            );
          }
          setError((prev) => (prev === null ? prev : null));
          return;
        }

        const [nextSettings, nextStatus, nextStopKey, nextActivity] =
          (await Promise.all([
            updateSettings
              ? invoke('computer.getSettings')
              : Promise.resolve(null),
            invoke('computer.status'),
            invoke('computer.stopKeyStatus'),
            invoke('computer.activity'),
          ])) as [
            ComputerToolsSettings | null,
            ComputerStatus,
            StopKeyStatus,
            ComputerActivityPayload[],
          ];

        if (nextSettings) {
          setSavedSettings((prev) =>
            sameJson(prev, nextSettings) ? prev : nextSettings
          );
          setDraft((prev) => prev ?? structuredClone(nextSettings));
        }
        if (nextStatus) {
          setStatus((prev) => (sameJson(prev, nextStatus) ? prev : nextStatus));
        }
        if (nextStopKey) {
          setStopKeyStatus((prev) =>
            sameJson(prev, nextStopKey) ? prev : nextStopKey
          );
        }
        if (Array.isArray(nextActivity)) {
          setActivity((prev) =>
            sameJson(prev, nextActivity) ? prev : nextActivity
          );
        }
        setError((prev) => (prev === null ? prev : null));
      } catch (err) {
        if (updateSettings) {
          setError(formatErrorMessage(err));
        }
      } finally {
        setLoading(false);
      }
    },
    [invoke]
  );

  useEffect(() => {
    void refreshLiveState(true);
  }, [refreshLiveState]);

  useEffect(() => {
    const tick = () => {
      if (typeof document !== 'undefined' && document.hidden) return;
      void refreshLiveState(false);
    };
    const timer = setInterval(tick, 4000);
    const onVisibility = () => {
      if (typeof document !== 'undefined' && !document.hidden) {
        void refreshLiveState(false);
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [refreshLiveState]);

  const dirty = useMemo(
    () => !settingsEqual(savedSettings, draft),
    [savedSettings, draft]
  );

  const detectedClientPlatform: 'macos' | 'windows' | 'linux' =
    typeof navigator !== 'undefined' && /Mac|iPhone|iPad/i.test(navigator.userAgent || navigator.platform || '')
      ? 'macos'
      : typeof navigator !== 'undefined' && /Linux/i.test(navigator.userAgent || navigator.platform || '')
        ? 'linux'
        : 'windows';
  const platform: 'macos' | 'windows' | 'linux' =
    status?.platform ?? detectedClientPlatform;

  // Stop shortcut key recorder (matches StopShortcut::parse canonical spelling)
  useEffect(() => {
    if (!recordingShortcut) return;
    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();

      if (
        (event.code === 'Escape' || event.key === 'Escape') &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        !event.shiftKey
      ) {
        setRecordingShortcut(false);
        return;
      }

      if (['Control', 'Shift', 'Alt', 'Meta'].includes(event.key)) {
        return;
      }

      let key = KEY_BY_CODE[event.code];
      if (!key && event.key) {
        if (event.key.length === 1 && /[a-zA-Z]/.test(event.key)) {
          key = `Key${event.key.toUpperCase()}`;
        } else if (event.key.length === 1 && /[0-9]/.test(event.key)) {
          key = `Digit${event.key}`;
        } else if (event.key === 'Escape' || event.key === 'Esc') {
          key = 'Escape';
        } else if (/^F([1-9]|1[0-2])$/i.test(event.key)) {
          key = event.key.toUpperCase();
        }
      }
      if (!key) return;

      const mods: string[] = [];
      if (event.ctrlKey) mods.push('Control');
      if (event.altKey) mods.push('Alt');
      if (event.shiftKey) mods.push('Shift');
      if (platform === 'macos' && event.metaKey) mods.push('Command');

      const hasPrimaryMod =
        mods.includes('Control') ||
        (platform === 'macos' && mods.includes('Command'));
      if (mods.length < 2 || !hasPrimaryMod) {
        return;
      }

      const nextShortcut = [...mods, key].join('+');
      setDraft((prev) =>
        prev ? { ...prev, stopShortcut: nextShortcut } : prev
      );
      setRecordingShortcut(false);
    };

    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () =>
      window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [recordingShortcut, platform]);

  const handleSavePreferences = async () => {
    if (!draft) return;
    setSaving(true);
    setSaveError(null);
    try {
      const unblockedDefaults = draft.defaultBlocklist
        .filter((d) => !d.blocked)
        .map((d) => d.key);
      const nextSettings = (await invoke('computer.setPreferences', {
        stopShortcut: draft.stopShortcut,
        allowForeground: draft.allowForeground,
        defaultDelivery: draft.defaultDelivery,
        unblockedDefaults,
        customBlocklist: draft.customBlocklist,
        launchEnabled: draft.launchEnabled,
        clipboardEnabled: draft.clipboardEnabled,
      })) as ComputerToolsSettings;
      setSavedSettings(nextSettings);
      setDraft(structuredClone(nextSettings));
      await refreshLiveState(false);
    } catch (err) {
      setSaveError(formatErrorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDiscardPreferences = () => {
    if (!savedSettings) return;
    setDraft(structuredClone(savedSettings));
    setSaveError(null);
  };

  const addBlocklistEntries = useCallback((rawList: string[]) => {
    setDraft((prev) => {
      if (!prev) return prev;
      let nextDefaults = [...prev.defaultBlocklist];
      const nextCustom = [...prev.customBlocklist];

      for (const raw of rawList) {
        const trimmed = raw.trim();
        if (!trimmed) continue;
        const lower = trimmed.toLowerCase();
        const stem = lower.replace(/\.(exe|app)$/i, '');

        // Check if it matches an unblocked default entry
        const matchedDefaultIdx = nextDefaults.findIndex(
          (d) =>
            d.key.toLowerCase() === lower ||
            d.key.toLowerCase() === stem ||
            d.name.toLowerCase() === lower ||
            d.name.toLowerCase() === stem
        );
        if (matchedDefaultIdx >= 0) {
          if (!nextDefaults[matchedDefaultIdx].blocked) {
            nextDefaults = nextDefaults.map((d, idx) =>
              idx === matchedDefaultIdx ? { ...d, blocked: true } : d
            );
          }
          continue;
        }

        const existsInCustom = nextCustom.some(
          (item) => item.toLowerCase() === lower
        );
        if (!existsInCustom) {
          nextCustom.push(trimmed);
        }
      }

      return {
        ...prev,
        defaultBlocklist: nextDefaults,
        customBlocklist: nextCustom,
      };
    });
  }, []);

  const handleAddCustomBlockEntry = () => {
    const trimmed = customBlockInput.trim();
    if (!trimmed) return;
    addBlocklistEntries([trimmed]);
    setCustomBlockInput('');
  };

  const handleRemoveDefaultBlockEntry = (key: string) => {
    setDraft((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        defaultBlocklist: prev.defaultBlocklist.map((entry) =>
          entry.key === key ? { ...entry, blocked: false } : entry
        ),
      };
    });
  };

  const handleRemoveCustomBlockEntry = (entry: string) => {
    setDraft((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        customBlocklist: prev.customBlocklist.filter((item) => item !== entry),
      };
    });
  };

  const handleRestoreDefaultBlocklist = () => {
    setDraft((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        defaultBlocklist: prev.defaultBlocklist.map((entry) => ({
          ...entry,
          blocked: true,
        })),
      };
    });
  };

  const handlePickExecutableFile = async () => {
    setPickingExe(true);
    setSaveError(null);
    try {
      const picked = (await invoke(
        'computer.pickExecutableFile',
        {}
      )) as PickedExecutable | null;
      if (picked && !picked.canceled) {
        const fileName = (picked.fileName || '').trim();
        const name = (picked.name || '').trim();
        const path = (picked.path || '').trim();
        const stem = fileName.replace(/\.(exe|app)$/i, '');
        let entry = '';
        if (
          name &&
          fileName &&
          name.toLowerCase() !== fileName.toLowerCase() &&
          name.toLowerCase() !== stem.toLowerCase()
        ) {
          entry = `${name} (${fileName})`;
        } else if (fileName) {
          entry = fileName;
        } else if (path) {
          entry = path;
        }
        if (entry) {
          addBlocklistEntries([entry]);
        }
      }
    } catch (err) {
      setSaveError(formatErrorMessage(err));
    } finally {
      setPickingExe(false);
    }
  };

  const uiLanguage = useUiLanguage();
  const unifiedBlocklist = useMemo(() => {
    if (!draft) return [];
    const items: Array<{
      id: string;
      kind: 'default' | 'custom';
      value: string;
      title: string;
      subtitle: string | null;
    }> = [];

    for (const entry of draft.defaultBlocklist ?? []) {
      if (!entry.blocked) continue;
      const label = DEFAULT_BLOCK_LABELS[entry.key];
      items.push({
        id: `default:${entry.key}`,
        kind: 'default',
        value: entry.key,
        title: label ? tr(...label) : entry.name,
        subtitle: null,
      });
    }

    for (const raw of draft.customBlocklist ?? []) {
      const match = /^(.+?)\s*\(([^()]+)\)$/.exec(raw.trim());
      if (match) {
        items.push({
          id: `custom:${raw}`,
          kind: 'custom',
          value: raw,
          title: match[1].trim(),
          subtitle: match[2].trim(),
        });
      } else {
        items.push({
          id: `custom:${raw}`,
          kind: 'custom',
          value: raw,
          title: raw,
          subtitle: null,
        });
      }
    }

    return items;
  }, [draft, uiLanguage]);

  const existingBlockedMatchers = useMemo(() => {
    const set = new Set<string>();
    if (!draft) return set;
    for (const d of draft.defaultBlocklist ?? []) {
      if (d.blocked) {
        set.add(d.key.toLowerCase());
        set.add(d.name.toLowerCase());
        set.add(`${d.name.toLowerCase()}.exe`);
      }
    }
    for (const c of draft.customBlocklist ?? []) {
      const lower = c.trim().toLowerCase();
      set.add(lower);
      const match = /^(.+?)\s*\(([^()]+)\)$/.exec(lower);
      if (match) {
        set.add(match[1].trim());
        set.add(match[2].trim());
      }
    }
    return set;
  }, [draft]);

  const hasRemovedDefaultBlock = useMemo(
    () => (draft?.defaultBlocklist ?? []).some((d) => !d.blocked),
    [draft?.defaultBlocklist]
  );

  if (loading && !draft) {
    return (
      <div className="settings-page">
        <div className="settings-content flex items-center justify-center py-16 text-sm text-muted-foreground">
          {tr(
            'Connecting to the computer control daemon...',
            '正在连接电脑控制守护进程...'
          )}
        </div>
      </div>
    );
  }

  const shortcutParts = formatShortcutParts(
    draft?.stopShortcut ?? '',
    platform
  );

  return (
    <div className="settings-page">
      <div className="settings-content">
        {error ? (
          <div
            className="settings-message settings-message-error mb-4 px-3.5 py-2.5 text-xs"
            role="alert"
          >
            {error}
          </div>
        ) : null}

        <div className="settings-sections">
          {/* 1. Unified Capability Settings (Stop Key, Delivery, Extended Tools & Blocklist) */}
          <SectionGroup
            icon={<Icons.Shield />}
            title={tr('Capabilities', '能力设置')}
            description={tr(
              'Configure the global emergency stop shortcut, foreground/background input delivery, extended tools, and the app blocklist.',
              '配置全局紧急停止热键、前后台输入投递方式、扩展工具开关及禁止访问应用名单。'
            )}
          >
            <div className="settings-row">
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span className="text-sm font-medium">
                    {tr('Global emergency stop shortcut', '全局紧急停止快捷键')}
                  </span>
                  {stopKeyStatus?.active ? (
                    <span className="agent-registry-status settings-status-pill-success">
                      {tr('Active', '已生效')}
                    </span>
                  ) : stopKeyStatus?.failed ? (
                    <span
                      className="agent-registry-status settings-status-pill-warning"
                      title={stopKeyStatus.detail ?? undefined}
                    >
                      {tr('Shortcut in use', '快捷键被占用')}
                    </span>
                  ) : (
                    <span className="agent-registry-status settings-status-pill-neutral">
                      {tr('Not registered', '未注册')}
                    </span>
                  )}
                </div>
                <p className="settings-row__description">
                  {tr(
                    'Press the shortcut to interrupt the running computer control action immediately (requires at least two modifier keys, including Ctrl or Cmd).',
                    '按下快捷键立即中断正在执行的电脑控制动作（需至少包含两个修饰键且含 Ctrl 或 Cmd）。'
                  )}
                </p>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                {recordingShortcut ? (
                  <span className="rounded-md border border-primary bg-primary/10 px-2.5 py-1 text-xs font-medium text-primary">
                    {tr(
                      'Press a key combination (Esc to cancel)...',
                      '请按下组合键 (Esc 取消)...'
                    )}
                  </span>
                ) : shortcutParts.length > 0 ? (
                  <div className="flex items-center gap-1">
                    {shortcutParts.map((part, idx) => (
                      <kbd
                        key={`${part}-${idx}`}
                        className="settings-kbd px-2 py-1 text-[11px] font-mono"
                      >
                        {part}
                      </kbd>
                    ))}
                  </div>
                ) : (
                  <span className="text-xs text-muted-foreground">
                    {tr('Disabled', '已停用')}
                  </span>
                )}

                <AstryxButton
                  variant="secondary"
                  size="compact"
                  onClick={() => setRecordingShortcut((prev) => !prev)}
                >
                  {recordingShortcut
                    ? tr('Cancel recording', '取消录制')
                    : tr('Record shortcut', '录制快捷键')}
                </AstryxButton>
                {draft &&
                draft.stopShortcut !== draft.defaultStopShortcut ? (
                  <AstryxButton
                    variant="secondary"
                    size="compact"
                    onClick={() =>
                      setDraft((prev) =>
                        prev
                          ? { ...prev, stopShortcut: prev.defaultStopShortcut }
                          : prev
                      )
                    }
                  >
                    {tr('Restore default', '恢复默认')}
                  </AstryxButton>
                ) : null}
                {draft?.stopShortcut ? (
                  <AstryxButton
                    variant="secondary"
                    size="compact"
                    onClick={() =>
                      setDraft((prev) =>
                        prev ? { ...prev, stopShortcut: '' } : prev
                      )
                    }
                  >
                    {tr('Disable', '停用')}
                  </AstryxButton>
                ) : null}
              </div>
            </div>

            <div
              className="settings-row border-t border-[var(--border-subtle,hsl(var(--border)))]"
              style={{ paddingBottom: '4px' }}
            >
              <div>
                <div className="text-sm font-medium">
                  {tr(
                    'Allow foreground input delivery',
                    '允许前台输入投递 (Foreground Delivery)'
                  )}
                </div>
                <p className="settings-row__description">
                  {tr(
                    'By default, windows are operated in the background with accessibility actions and a virtual pointer. When on, apps that do not support background delivery may be brought to the front.',
                    '默认使用无障碍动作与虚拟指针在后台操作窗口；开启后允许在不支持后台投递的应用中将窗口置前操作。'
                  )}
                </p>
              </div>
              <SwitchControl
                checked={draft?.allowForeground ?? true}
                onChange={(next) =>
                  setDraft((prev) =>
                    prev
                      ? {
                          ...prev,
                          allowForeground: next,
                          defaultDelivery: next
                            ? prev.defaultDelivery
                            : 'background',
                        }
                      : prev
                  )
                }
                ariaLabel={tr(
                  'Allow foreground input delivery',
                  '允许前台输入投递'
                )}
              />
            </div>

            <fieldset
              className="settings-subrows"
              disabled={!draft?.allowForeground}
              style={{ marginTop: 0, paddingTop: 0 }}
            >
              <div
                className="settings-row"
                style={{ paddingTop: '4px' }}
              >
                <div className="settings-row__copy">
                  <label
                    htmlFor={selectDeliveryId}
                    className="text-sm font-medium"
                  >
                    {tr('Default input delivery mode', '默认输入投递模式')}
                  </label>
                  <p className="settings-row__description">
                    {tr(
                      'Used when an agent calls a click, type, or key tool without specifying the delivery parameter.',
                      '当 Agent 调用点击、输入或按键工具未显式指定 delivery 参数时采用的默认方式。'
                    )}
                  </p>
                </div>
                <SettingsSelect<ActDelivery>
                  id={selectDeliveryId}
                  ariaLabel={tr(
                    'Default input delivery mode',
                    '默认输入投递模式'
                  )}
                  width={248}
                  disabled={!draft?.allowForeground}
                  value={draft?.defaultDelivery ?? 'background'}
                  options={[
                    {
                      value: 'background',
                      label: tr(
                        'Background (does not take focus)',
                        '后台投递 (Background · 不抢占焦点)'
                      ),
                    },
                    {
                      value: 'foreground',
                      label: tr(
                        'Foreground (brings the window to the front)',
                        '前台投递 (Foreground · 置前窗口)'
                      ),
                    },
                  ]}
                  onChange={(nextDelivery) =>
                    setDraft((prev) =>
                      prev
                        ? {
                            ...prev,
                            defaultDelivery: nextDelivery,
                          }
                        : prev
                    )
                  }
                />
              </div>
            </fieldset>

            <div className="settings-row border-t border-[var(--border-subtle,hsl(var(--border)))]">
              <div>
                <div className="text-sm font-medium">
                  {tr(
                    'Allow launching apps and moving windows',
                    '允许启动应用与调整窗口位置'
                  )}
                </div>
                <p className="settings-row__description">
                  {tr(
                    'Lets agents launch apps and adjust windows (subject to the app blocklist).',
                    '向 Agent 开放应用启动与窗口调整能力（受禁止访问应用名单约束）。'
                  )}
                </p>
              </div>
              <SwitchControl
                checked={draft?.launchEnabled ?? false}
                onChange={(next) =>
                  setDraft((prev) =>
                    prev ? { ...prev, launchEnabled: next } : prev
                  )
                }
                ariaLabel={tr(
                  'Allow launching apps and moving windows',
                  '允许启动应用与调整窗口位置'
                )}
              />
            </div>

            <div className="settings-row border-t border-[var(--border-subtle,hsl(var(--border)))]">
              <div>
                <div className="text-sm font-medium">
                  {tr(
                    'Allow reading and writing the system clipboard',
                    '允许读写系统剪贴板'
                  )}
                </div>
                <p className="settings-row__description">
                  {tr(
                    'Lets agents read from and write to the system clipboard.',
                    '向 Agent 开放系统剪贴板读取与写入能力。'
                  )}
                </p>
              </div>
              <SwitchControl
                checked={draft?.clipboardEnabled ?? false}
                onChange={(next) =>
                  setDraft((prev) =>
                    prev ? { ...prev, clipboardEnabled: next } : prev
                  )
                }
                ariaLabel={tr(
                  'Allow reading and writing the system clipboard',
                  '允许读写系统剪贴板'
                )}
              />
            </div>

            <div className="settings-row settings-row--stacked border-t border-[var(--border-subtle,hsl(var(--border)))]">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="settings-row__stack">
                  <label
                    htmlFor={customBlockInputId}
                    className="text-sm font-medium"
                  >
                    {tr('Blocked apps', '禁止访问的应用名单')} (
                    {unifiedBlocklist.length})
                  </label>
                  <p className="settings-row__description">
                    {tr(
                      'Agents cannot read, capture, or control the apps on this list.',
                      '名单中的应用不会被 Agent 读取、截图或控制。'
                    )}
                  </p>
                </div>
                {hasRemovedDefaultBlock ? (
                  <AstryxButton
                    variant="secondary"
                    size="mini"
                    onClick={handleRestoreDefaultBlocklist}
                  >
                    {tr('Restore default list', '恢复默认名单')}
                  </AstryxButton>
                ) : null}
              </div>

              {unifiedBlocklist.length === 0 ? (
                <div className="mt-2.5 rounded-md border border-dashed border-[var(--border-subtle,hsl(var(--border)))] py-5 text-center text-xs text-muted-foreground">
                  {tr(
                    'The blocklist is empty. Choose a local app or an executable below, or enter an app name.',
                    '当前禁止访问名单为空。可在下方选择本机应用、选择执行文件或输入应用名称添加。'
                  )}
                </div>
              ) : (
                <div
                  className="mt-2.5 divide-y divide-[var(--border-subtle,hsl(var(--border)))] overflow-y-auto rounded-lg border border-[var(--border-subtle,hsl(var(--border)))] bg-[var(--surface-control,transparent)]"
                  style={{ maxHeight: '220px' }}
                >
                  {unifiedBlocklist.map((item) => (
                    <div
                      key={item.id}
                      className="flex items-center justify-between gap-3 px-3 py-2 text-xs"
                    >
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="inline-flex h-4 w-4 shrink-0 items-center justify-center text-muted-foreground">
                          <Icons.Ban />
                        </span>
                        <span className="truncate font-medium text-foreground">
                          {item.title}
                        </span>
                        {item.subtitle ? (
                          <span className="settings-meta-chip shrink-0 px-1.5 py-0.2 font-mono text-[11px] text-muted-foreground">
                            {item.subtitle}
                          </span>
                        ) : null}
                      </div>
                      <AstryxButton
                        variant="secondary"
                        size="mini"
                        ariaLabel={tr(
                          `Remove ${item.title}`,
                          `移除 ${item.title}`
                        )}
                        onClick={() =>
                          item.kind === 'default'
                            ? handleRemoveDefaultBlockEntry(item.value)
                            : handleRemoveCustomBlockEntry(item.value)
                        }
                      >
                        {tr('Remove', '移除')}
                      </AstryxButton>
                    </div>
                  ))}
                </div>
              )}

              <div className="mt-2.5 flex flex-wrap items-center gap-2">
                <AstryxButton
                  variant="secondary"
                  size="compact"
                  onClick={() => setAppPickerOpen(true)}
                  icon={<Icons.AppWindow />}
                >
                  {tr('Choose app...', '选择应用...')}
                </AstryxButton>
                <AstryxButton
                  variant="secondary"
                  size="compact"
                  disabled={pickingExe}
                  onClick={() => void handlePickExecutableFile()}
                >
                  {pickingExe
                    ? tr('Opening...', '正在打开...')
                    : tr('Choose executable...', '选择执行文件...')}
                </AstryxButton>
                <div className="flex min-w-[220px] flex-1 items-center gap-1.5">
                  <AstryxSearchInput
                    id={customBlockInputId}
                    value={customBlockInput}
                    onChange={setCustomBlockInput}
                    showSearchIcon={false}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        handleAddCustomBlockEntry();
                      }
                    }}
                    placeholder={tr(
                      'Or enter an app name, process name (.exe), or bundle ID...',
                      '或输入应用名、进程名 (.exe) / Bundle ID...'
                    )}
                    className="flex-1"
                    style={{ flex: '1 1 0%', minWidth: 0 }}
                  />
                  <AstryxButton
                    variant="secondary"
                    size="compact"
                    onClick={handleAddCustomBlockEntry}
                  >
                    {tr('Add', '添加')}
                  </AstryxButton>
                </div>
              </div>
            </div>
          </SectionGroup>

          {/* 2. Recent Agent Activity Log */}
          <SectionGroup
            icon={<Icons.Activity />}
            title={tr('Recent activity', '最近控制记录')}
            description={tr(
              'Shows the latest window reads and mouse and keyboard actions by agents, live.',
              '实时展示 Agent 最近执行的窗口读取与键鼠动作记录。'
            )}
            action={
              activity.length > 0 ? (
                <AstryxButton
                  variant="secondary"
                  size="mini"
                  onClick={() =>
                    void invoke('computer.clearActivity', {}).then(() =>
                      setActivity([])
                    )
                  }
                >
                  {tr('Clear activity', '清空记录')}
                </AstryxButton>
              ) : undefined
            }
          >
            {activity.length === 0 ? (
              <div className="py-6 text-center text-xs text-muted-foreground">
                {tr(
                  'No computer control activity by agents yet.',
                  '暂无 Agent 电脑控制操作记录。'
                )}
              </div>
            ) : (
              <div className="divide-y divide-[var(--border-subtle,hsl(var(--border)))]">
                {activity.slice(0, 15).map((item, idx) => {
                  const itemTime = item.timestampMs ?? item.at ?? Date.now();
                  return (
                    <div
                      key={item.id ?? `${itemTime}-${idx}`}
                      className="flex items-center justify-between gap-3 py-2 text-xs"
                    >
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="settings-meta-chip shrink-0 px-1.5 py-0.5 font-medium">
                          {ACTION_LABELS[item.action]
                            ? tr(...ACTION_LABELS[item.action])
                            : item.action}
                        </span>
                        <span className="truncate font-medium">
                          {item.windowTitle ||
                            item.appName ||
                            item.app ||
                            item.targetId}
                        </span>
                        {item.delivery ? (
                          <span className="shrink-0 text-[11px] text-muted-foreground">
                            (
                            {item.delivery === 'foreground'
                              ? tr('foreground', '前台')
                              : tr('background', '后台')}
                            )
                          </span>
                        ) : null}
                      </div>
                      <div className="flex shrink-0 items-center gap-2">
                        <span
                          className={`agent-registry-status ${
                            item.outcome === 'done'
                              ? 'settings-status-pill-success'
                              : item.outcome === 'refused'
                                ? 'settings-status-pill-warning'
                                : 'settings-status-pill-danger'
                          }`}
                        >
                          {item.outcome === 'done'
                            ? tr('Done', '已完成')
                            : item.outcome === 'refused'
                              ? tr('Blocked', '已拦截')
                              : tr('Failed', '失败')}
                        </span>
                        <span className="font-mono text-[11px] text-muted-foreground">
                          {formatRelativeTime(itemTime)}
                        </span>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </SectionGroup>
        </div>

        {/* Tahoe Unified Floating Action Bar for Unsaved Preference Changes */}
        {dirty ? (
          <div className="settings-action-bar" data-testid="settings-action-bar">
            <div className="settings-action-bar__stage rounded-xl border border-[var(--border-glass,hsl(var(--border)))] bg-[var(--surface-content,hsl(var(--card)))]/90 shadow-lg">
              <div className="settings-action-bar__inner h-full">
                <span className="settings-action-bar__message">
                  {tr(
                    'Computer control settings changed. They take effect as soon as you save.',
                    '电脑控制偏好设置已修改，保存后立即生效'
                  )}
                </span>
                <div className="settings-action-bar__actions">
                  <AstryxButton
                    variant="secondary"
                    size="mini"
                    disabled={saving}
                    onClick={handleDiscardPreferences}
                  >
                    {tr('Discard changes', '放弃更改')}
                  </AstryxButton>
                  <button
                    type="button"
                    disabled={saving}
                    onClick={() => void handleSavePreferences()}
                    className="inline-flex h-7 items-center rounded-md bg-primary px-3 text-xs font-medium text-primary-foreground hover:opacity-90 disabled:opacity-50"
                  >
                    {saving
                      ? tr('Saving...', '保存中...')
                      : tr('Save changes', '保存更改')}
                  </button>
                </div>
              </div>
            </div>
            {saveError ? (
              <p className="settings-action-bar__error" role="alert">
                {saveError}
              </p>
            ) : null}
          </div>
        ) : null}
      </div>

      <LocalAppPickerModal
        open={appPickerOpen}
        onClose={() => setAppPickerOpen(false)}
        invoke={invoke}
        existingMatchers={existingBlockedMatchers}
        onConfirm={(selectedEntries) => addBlocklistEntries(selectedEntries)}
      />
    </div>
  );
}

