---
name: ui-element-tokens
description: How to read "[UI element]" (Chinese UI: "[UI 元素]") tokens inserted by the UI Debugger plugin and jump to the referenced source.
---
# UI element tokens

A `[UI element]` token describes a UI element the user picked in the running Dimo dev window. Labels follow the UI language; the Chinese labels are in parentheses (`[UI 元素]` for the token itself):

- `Source` (`源码`) is `relative/path:line:col` from the dev-only `data-vx-source` annotation; open that file first.
- `Component chain` (`组件链`) lists React components from innermost to outermost.
- `Selector` / `Size` / `Key styles` (`选择器` / `尺寸` / `关键样式`) describe the rendered DOM node; prefer design tokens (`var(--*)`) when changing styles.
