---
name: ui-element-tokens
description: How to read "[UI element]" tokens inserted by the UI Debugger plugin and jump to the referenced source.
---
# UI element tokens

A `[UI element]` token describes a UI element the user picked in the running Dimo dev window:

- `Source` is `relative/path:line:col` from the dev-only `data-vx-source` annotation; open that file first.
- `Component chain` lists React components from innermost to outermost.
- `Selector` / `Size` / `Key styles` describe the rendered DOM node; prefer design tokens (`var(--*)`) when changing styles.
