# SVG

Morph has its own SVG engine — no third-party renderer, no runtime parsing.
SVG is supported in two contexts, and they follow the same split browsers use:

| | Inline `<svg>` | SVG-as-image (`<img src="…svg">`) |
|---|---|---|
| Where it lives | In your `.mx` JSX | In a `.svg` file |
| Themed by host page | Yes — `currentColor`, CSS classes, animation | No — sealed document |
| Interactive | Hover/active states can style elements | No |
| External subresources | Same-document references only | None (data URIs only) |
| Animated | CSS `@keyframes`/`transition` on paint props | No |

Both contexts share one engine and one scene format, so the same artwork
renders identically either way — the difference is only what the host page
is allowed to reach into.

## Inline `<svg>`

```tsx
export default function App() {
  return (
    <body>
      <svg viewBox="0 0 24 24" width="24" height="24" fill="currentColor">
        <path d="M12 2 L22 22 L2 22 Z" />
      </svg>
    </body>
  )
}
```

Attributes on inline SVG elements must be **static literals** — the scene
is built at compile time, so `d={expr}`, `fill={color}` and other dynamic
attributes are hard build errors **for now**. Dynamic SVG attributes are
planned and will come soon. Layout props on the root (`width`, `height`,
`className`, `style`, event handlers, `ref`) work like on any other
element.

### Supported elements

`svg` (including nested `<svg>`), `g`, `defs`, `symbol`, `use`, `path`,
`rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `text`,
`title`, `desc`, `image`, `linearGradient`, `radialGradient`, `stop`,
`clipPath`, `mask`, `pattern`.

- All path commands (`M L H V C S Q T A Z`, both cases) — arcs included.
- `<use>`/`<symbol>` instantiate same-document `#id` references only.
- `<text>` is a single left-to-right run shaped with the same
  HarfBuzz/FreeType stack as UI text (`textLength`, `lengthAdjust`,
  `text-anchor`, `dx`/`dy`); child elements such as `<tspan>` inside
  `<text>` are rejected.
- `<image>` embeds raster data URIs (same formats as `<img>`) or local
  raster files; network URLs and nested `.svg` sources are rejected.
- `<title>`/`<desc>` are accepted and have no visual effect.

### Presentation attributes

`fill`, `fill-rule`, `fill-opacity`, `stroke`, `stroke-width`,
`stroke-opacity`, `stroke-linecap`, `stroke-linejoin`, `stroke-miterlimit`,
`stroke-dasharray`, `stroke-dashoffset`, `opacity`, `transform`,
`transform-box`, `transform-origin`, `color`, `clip-path`, `mask`,
`font-size`, `font-family`, `font-weight`, `text-anchor`, plus each
element's geometry attributes (`d`, `cx`/`cy`/`r`, `x1`…`y2`, `points`,
gradient coordinates, `viewBox`, `preserveAspectRatio`, …). Paints accept
colors, `none`, `currentColor`, and same-document `url(#id)` paint servers.

Unsupported elements or attributes are **hard build errors** naming the
file, element, and line — Morph never silently misrenders part of a
picture. That includes filters (`feGaussianBlur` and friends),
`foreignObject`, SMIL (`<animate>`, `<animateTransform>`, `<set>`),
`<script>` and `<style>` elements, cross-document references
(`href="other.svg#id"`, external `url(…)`), and event-handler attributes.

### Theming with `currentColor`

`fill="currentColor"` (or `stroke`) resolves against the element's
effective text color, so icons follow your color cascade — including
theme changes at runtime — with zero props:

```tsx
<div style={{ color: "#3366ff" }}>
  <svg viewBox="0 0 24 24" fill="currentColor"><path d="…" /></svg>
</div>
```

### Animating inline SVG

CSS animation targets presentation attributes on SVG descendants
(classes, ids, and inline styles all resolve through the normal cascade):

```css
@keyframes pulse {
  from { fill: #ff0000; opacity: 0.4; }
  to   { fill: #0000ff; opacity: 1; }
}
.dot { animation: pulse 1s ease-in-out infinite alternate; }
.spin { animation: spin 2s linear infinite; transform-box: fill-box; transform-origin: 50% 50%; }
```

Animating `fill`, `stroke`, `fill-opacity`, `stroke-opacity`, `opacity`,
and `transform` is supported, including `:hover`/`:active` transitions.
Not supported (hard diagnostics): animating `d` (path morphing),
keyframe paints that reference paint servers (`url(…)`), and discrete
geometry properties (`stroke-width`, dash, linecap/linejoin,
`transform-box`/`transform-origin`) inside keyframes. SMIL is never
supported — use CSS.

### Sizing

The root `<svg>` behaves like a replaced element. Explicit CSS
`width`/`height` (or the `width`/`height` props) set the box; with only
one dimension, the other derives from the `viewBox` aspect ratio; with
neither, the default box is 300×150. `viewBox` + `preserveAspectRatio`
fit the artwork into the box exactly as in browsers (`meet` letterboxes,
`slice` crops, `none` stretches).

## SVG in `<img>`

```tsx
<img src="./assets/logo.svg" alt="Logo" />
<img src="./assets/logo.svg" width="48" />
```

A **static** source — a string literal, a literal template, or a literal
prop — is parsed once at build time and baked into your binary. The file
is never read at runtime, so the binary is self-contained as always.

- **Paths** resolve relative to the referencing `.mx` file, then the
  project root. `?v=2`/`#hash` suffixes are stripped for the lookup.
  Remote (`http://…`) sources are rejected.
- **Sizing** follows the document's intrinsic size: root
  `width`/`height` attributes win, a single dimension derives from the
  `viewBox` ratio, and a bare `viewBox` supplies both. Declaring one CSS
  dimension derives the other the same way, like a raster image.
- **Sealed context.** The document cannot see the host page: no inherited
  `currentColor` (it resolves to the initial color), no page CSS, no
  animation of its internals (`animation`/`transition` style declarations
  in the file are build errors), no pointer interaction, and no external
  subresources — a nested raster `<image>` must be a data URI.
- **Rebuilds.** Because the scene is baked, `reloadKey` does not apply.
  Edit the file and rebuild; `morph dev` watches `.svg` files and
  hot-reloads. The build fingerprint includes the file's contents, so a
  changed `.svg` always regenerates.
- **Dynamic sources stay raster.** `<img src={url} />` with a state-bound
  path is a raster image; if the value resolves to an `.svg` at runtime
  it will not decode. Keep `.svg` sources static — and use inline `<svg>`
  when you need theming or animation.

## How it works

There is exactly one SVG engine, fed by two frontends:

1. **Frontend → element tree.** Inline JSX is walked by the IR builder;
   `.svg` files go through a small XML parser (`morph-svg`). Both
   produce the same neutral `SvgElement` tree. The file frontend has two
   entry points: the document parser for inline-equivalent scenes, and
   an image-context parser that additionally rejects external
   subresources and animation declarations and strips animation
   metadata before the scene is built.
2. **Scene builder → `SvgScene`.** `morph-svg`'s builder resolves style
   inheritance, groups, transforms, `<use>`/`<symbol>` instantiation,
   paint servers (gradients/patterns), clips, masks, and geometry into a
   flat canonical scene: normalized absolute `M/L/C/Z` paths with folded
   transforms and resolved paints, plus the list of capabilities the
   scene actually uses. Unsupported constructs fail here with
   element-and-line diagnostics.
3. **Codegen.** The scene is emitted as `SvgNode` setup in the
   generated C++ (shapes, gradients, clips, masks, patterns, images).
   The feature scanner turns the scene's capability list into
   `MORPH_FEATURE_SVG_*` defines, so your binary only links the math
   your artwork uses — a path-only icon never links gradient or text
   code. `morph check` prints the same attribution per capability
   (`svg-gradient: linearGradient used by 1 file → +gradient math`).
4. **Runtime.** `SvgNode` rasterizes the scene to an RGBA texture
   (cached per rounded layout size — and, for inline scenes, per
   effective color and animation frame), then composites it as one
   texture quad through the normal MorphNode pipeline: layout, CSS
   sizing, opacity, transforms, `border-radius` clipping, and borders
   all behave like any other element, and resizing simply re-rasterizes
   at the new size, so vectors stay crisp at any density.

Because parsing and lowering happen at build time, aligned with the
rest of the compiler, the runtime never parses SVG text and never pays
per-frame costs for static artwork — animated inline scenes re-sample
only the affected paint/transform values through the shared animation
engine.

## Troubleshooting

- **`unsupported SVG element` / `unsupported attribute`** — the file or
  inline subtree uses a construct outside the supported subset (see
  above). The error names the element and line; convert the construct
  (e.g. outline filtered effects, replace SMIL with CSS keyframes) or
  rasterize that part of the artwork.
- **`<img>` `.svg` shows nothing at runtime** — the source is probably
  state-bound. Make it a static literal, or inline the `<svg>` instead.
- **`currentColor` looks black in an `<img>`** — correct by design: image
  context is sealed. Use inline `<svg>` for themeable icons.
- **Binary grew after adding an SVG** — `morph check` attributes the new
  `MORPH_FEATURE_SVG_*` capability; gradient/mask/text math only links
  when a used scene needs it.
