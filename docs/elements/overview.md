# HTML Elements

Morph renders native elements using OpenGL. Not all HTML elements are supported — here's what works.

## Structural Elements

| Element | Notes |
|---|---|
| `<html>`, `<body>` | Root containers. `<body>` has default `padding: 8px` (not margin). Background fills the window. |
| `<div>` | Block-level container. The workhorse element. |
| `<span>` | Inline text container. |
| `<h1>`–`<h6>` | Headings with default font sizes. |
| `<p>` | Paragraph with bottom margin. |
| `<pre>` | Preformatted text. |
| `<header>`, `<footer>`, `<nav>`, `<section>`, `<article>`, `<aside>`, `<main>` | Semantic block containers (same layout behavior as `<div>`). |
| `<blockquote>`, `<figure>`, `<figcaption>` | Block containers with default margins. |
| `<hr>` | Horizontal rule. |
| `<ul>`, `<ol>`, `<li>` | Lists. |
| `<dl>`, `<dt>`, `<dd>` | Definition lists. |
| `<form>` | Block container (no submit semantics). |
| `<fieldset>`, `<legend>` | Bordered group container + its caption (browser-like default border/padding). |
| `<table>`, `<caption>`, `<thead>`, `<tbody>`, `<tfoot>`, `<tr>`, `<td>`, `<th>` | Rendered as block containers — no table layout yet; use flexbox for grids. `<th>` is bold + centered. |
| `<details>`, `<summary>`, `<dialog>` | Plain block containers (no toggle/modal behavior yet). |

## Text Elements

| Element | Notes |
|---|---|
| `<strong>`, `<b>` | Bold text. |
| `<em>`, `<i>` | Inline text. Italic styling is not implemented yet; they currently render upright. |
| `<small>` | Small text. |
| `<code>`, `<kbd>`, `<samp>` | Inline text. Monospace styling is not implemented yet; they use the default font. |
| `<mark>` | Highlighted text. |
| `<sub>`, `<sup>` | Smaller inline text. Baseline shift is not implemented yet. |
| `<ins>`, `<u>` | Inline text. Underline is not implemented yet. |
| `<del>`, `<s>` | Inline text. Strikethrough is not implemented yet. |
| `<q>` | Inline quotation (styled as inline text). |
| `<br>` | Hard line break. The break survives inline text flow and starts a new line. |
| `<label>` | Label text. Put an `id` on a control and use `htmlFor` (or `for`) so clicking the label focuses it; a wrapping label focuses its first focusable control. |
| `<a>` | Link. `href="/route"` navigates the current window, `target="_blank"` opens a new window, external URLs open in the OS browser. Links are colored but not underlined yet. |

The missing italic, monospace, underline, strikethrough, and baseline effects depend on `font-style`, `font-family`, `text-decoration`, and vertical-align support. Track them in [CSS Finalization for Basic Apps](../future/css/finalization.md#2-typography-and-text-layout).

## Interactive Elements

| Element | Notes |
|---|---|
| `<button>` | Clickable button. Has default hover/active styles; any author `background-color` or `border-color` overrides those built-in state styles. |
| `<input>` | Single-line text field with caret, selection, undo/redo, and clipboard support. |
| `<textarea>` | Multi-line text field with soft wrapping, caret/selection/undo/clipboard, wheel and scrollbar scrolling, and `morphRef()` scroll metrics. |
| `<select>` | Dropdown list. Add `<option>` children; the selection opens a native popup with keyboard navigation. |
| `<img>` | Image display (PNG, JPEG, WebP, GIF, BMP, TGA, PSD, HDR, PNM, PIC, and `.svg` files — see [Images](#images)). |
| `<svg>` | Inline SVG shapes, gradients, clips, masks, patterns, and text (see [SVG](svg.md)). |

### `<input>` Attributes

| Attribute | Type | Notes |
|---|---|---|
| `value` | string | Initial/current text content. |
| `placeholder` | string | Hint text shown when empty. |
| `type` | `"text"` \| `"password"` | `password` masks input characters. |
| `disabled` | boolean | Disables editing and focus. |
| `maxLength` | number | Max characters (browser-parity cap of 524288 when unset). |
| `minLength` | number | Min characters for validation. |

### `<textarea>` Attributes

| Attribute | Type | Notes |
|---|---|---|
| `value` | string | Text content. Newlines (`\n`) create hard line breaks. |
| `rows` | number | Visible line count (default 2). Sets the initial height; omitted `height` in CSS lets it size to the rows. |
| `placeholder` | string | Hint text shown when empty. |
| `disabled` | boolean | Disables editing, focusing, and scrollbar interaction. |
| `maxLength` | number | Max characters (browser-parity cap of 524288 when unset). |
| `minLength` | number | Min characters for validation. |

Text that overflows wraps and scrolls vertically. When the scrollbar is
visible it reserves a gutter on the trailing edge so long lines never run
underneath the thumb. Use [`morphRef()`](refs.md) to read the scroll offset or
move the field from code.

### `<select>` Attributes

| Attribute | Type | Notes |
|---|---|---|
| `value` | string | Selected option value. The first enabled option is selected when omitted. |
| `disabled` | boolean | Disables opening the dropdown. |

Each `<option>` takes `value`, `selected`, and `disabled`; its text content is
the visible label.

## JSX Attributes

### Standard HTML Attributes

| Attribute | Elements | Notes |
|---|---|---|
| `className` | all | CSS class names (space-separated). |
| `class` | all | Alias for `className` — use one or the other, never both (linter: `mx-dup-class`). |
| `id` | all | Element identifier. |
| `style` | all | Inline CSS object: `style={{ color: "red" }}`. |
| `key` | `.map()` lists | List identity for re-renders. |
| `ref` | native elements | Attaches a `morphRef()` scroll handle. See [Scrolling with refs](refs.md). |
| `src` | `<img>` | Image path (relative to the project). |
| `alt` | `<img>` | Alt text (not rendered, but stored). |
| `href` | `<a>` | Link target. |
| `target` | `<a>` | Link target window. |
| `width` | `<img>` | Layout hint for intrinsic sizing. |
| `height` | `<img>` | Layout hint for intrinsic sizing. |
| See [`<input>` attributes](#input-attributes) | `<input>` | `value`, `placeholder`, `type`, `disabled`, `maxLength`, `minLength`. |

### Event Handlers

See [Events](events.md) for the full list.

### Navigation

Navigation uses the standard `<a>` element — there are no `morph-*` action
attributes:

| Markup | Behavior |
|---|---|
| `<a href="/settings">` | Navigate the current window to an internal route |
| `<a href="/settings" target="_blank">` | Open an internal route as a new window |
| `<a href="https://…">` | External URL — opens in the OS browser, never a Morph window |

Internal `href`s are validated against the route manifest (`mx-route-unknown`
on typos). See [Windows & Navigation](../faq/q-windows.md).

## Fragments

Use fragments (`<>...</>`) to wrap multiple children without adding an extra node:

```tsx
return (
  <>
    <div>First</div>
    <div>Second</div>
  </>
)
```

## Images

```tsx
<img src="src/avatar.png" alt="Avatar" />

// State-bound source: follows React identity (same string = no reload)
<img src={avatar} />

// Force a fresh decode of the current path, e.g. after rewriting the file
<img src={avatar} reloadKey={revision} />

// A changed query string is a new cache identity, so this also reloads
<img src={`${avatar}?v=${revision}`} />
```

Only local paths are supported for now. Local images are loaded via
`stb_image` and cached as GPU textures. The source string is the cache key:
moving to a different path loads that path (or reuses its cached texture),
while a state write that resolves to the same path is a no-op. `reloadKey` is
per-node and forces a fresh decode of the same path without disturbing other
nodes using it. If `src` and `reloadKey` change in the same turn, the path
change wins. Query and fragment suffixes (`?v=2`, `#hash`) are stripped for the
file lookup but remain part of the cache identity.

Supported formats: PNG, JPEG, WebP, GIF, BMP, TGA, PSD, HDR, PNM, PIC.
`border-radius` clipping works on images via stencil buffers.

### SVG files

```tsx
<img src="./assets/logo.svg" alt="Logo" />
```

A static `.svg` source (a string literal, or a literal template/prop) is
parsed once at build time by the same engine as inline `<svg>` and baked
into the binary — the file is not read at runtime. Sizing follows the
document's intrinsic size (root `width`/`height`, else the `viewBox`),
with one declared dimension deriving the other from the intrinsic ratio,
exactly like a raster image.

SVG-as-image follows the browser rules: the document is sealed from the
host page. It cannot inherit `currentColor` or page CSS, it does not
animate or respond to pointer events, it runs no scripts, and it may not
load external subresources (a nested raster `<image>` must be a data
URI). Anything outside the supported SVG subset — an unknown element or
attribute, a script, an external reference — is a hard build error naming
the `.svg` file, the element, and the line. Use inline `<svg>` when you
need theming (`currentColor`) or CSS animation.

Because the scene is baked, `reloadKey` does not apply to `.svg` sources
(edit the file and rebuild; `morph dev` watches `.svg` files). A
state-bound source (`src={url}`) stays a raster image: if the state
resolves to an `.svg` path at runtime it will not decode, so keep `.svg`
sources static. See [SVG](svg.md) for the full picture — inline `<svg>`
elements, `currentColor` theming, CSS animation, and how the engine works.

## Implementation Notes

- All elements are implemented as C++ classes in `runtime/cpp/ui/` and `runtime/cpp/widgets/`
- `<button>` → `ButtonNode`, `<input>`/`<textarea>` → `InputNode`, `<select>` → `SelectNode`,
  `<label>` → `LabelNode`, `<li>` → `ListItemNode`, `<br>` → `LineBreakNode`,
  `<img>` → `ImageNode` (`.svg` sources → `SvgNode`, sealed image context),
  `<svg>` → `SvgNode`, `<div>`/`<span>`/`<body>` → `RectNode` + `TextNode`
- Unsupported tags are caught by the linter (`mx-tag` error) with suggestions via string similarity
- Scroll handles are lazy: `MORPH_FEATURE_REF` and the textarea/select/list/label/line-break flags
  are only linked when the app uses them
