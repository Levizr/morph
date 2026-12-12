# DevTools

Morph ships a browser-style DevTools panel built into the dev runtime (`morph_devrt`). Press **F12** in a running `morph dev` window to open it — inspect elements, profile the render pipeline, watch network traffic, and read app output without leaving your app.

DevTools only exists in dev mode. Production binaries built with `morph build` contain no DevTools code at all — zero size, zero runtime cost.

## Opening

| Key | Action |
|---|---|
| `F12` | Toggle the DevTools panel |
| `F2` | Toggle element inspect mode |

You can also click the **Inspect Element** button in the panel header instead of pressing `F2`.

## Panel Layout

DevTools docks to the right edge by default. Open the **⋮** menu in the panel header to switch layouts:

| Option | Behavior |
|---|---|
| **Dock right** | Panel takes the right edge; the app reflows beside it |
| **Dock bottom** | Panel spans the bottom edge; the app reflows above it |
| **Undock to window** | Panel moves into its own resizable OS window and the app gets its full viewport back |
| **Close DevTools** | Same as pressing `F12` |

Docked panels never cover app elements — the app's layout is constrained to the remaining content area, so it behaves like a docked browser panel, not an overlay. Undocked panels render into a separate top-level window, just like Chrome's undocked DevTools.

- Drag the divider to resize: the panel's **left edge** when docked right, its **top edge** when docked bottom
- Minimum docked size is 240×200; the app keeps at least 360px beside a right-docked panel and 200px above a bottom-docked one (very small windows favor the panel)
- Panel content scrolls when it overflows — use the mouse wheel over the panel or drag the scrollbar
- Dock mode, panel size, build-button position, and build settings persist in `.morph/devtools.json`
- A floating hammer button gives quick access to manual logic builds (see [Build](build.md))

### Narrow or Short Panels

The tab strip is responsive: it keeps as many full tabs as fit and moves only the hidden ones into the **⋮** overflow menu. The menu disappears entirely when every tab is visible. When the active tab would otherwise be pushed out, the strip scrolls its visible slice to keep the active tab in view.

Short panels (bottom-docked or undocked under 260px tall) switch to a compact header — the logo and wordmark shrink and the subtitle is dropped — so the tab strip and content keep their room. The header wordmark also hides on very narrow panels so the controls stay reachable.

The undocked window keeps rendering the main app at its normal cadence, so inspect hover, FPS, and frame stats stay live while the panel has focus.

## Tabs

| Tab | What it shows | Docs |
|---|---|---|
| **Elements** | Inspect mode, box-model overlay, layout/display/style info | [Elements](elements.md) |
| **Rendering** | Frame stats, layout/paint diagnostics, live renderer switch | [Rendering](rendering.md) |
| **Network** | Every `fetch()` request with status, timing, headers, body | [Network](network.md) |
| **Logs** | App output with levels and timestamps | [Logs](logs.md) |
| **Build** | Manual/auto C++ logic builds, status, and build controls | [Build](build.md) |

## Hot Reload Behavior

DevTools state survives hot reloads — open/closed, active tab, and inspect mode are all preserved. The hovered element reference is cleared because the node tree is rebuilt, so re-hover after a reload.

## Availability

| Mode | DevTools |
|---|---|
| `morph dev` | Full panel |
| `morph build` binary | Compiled out entirely |
