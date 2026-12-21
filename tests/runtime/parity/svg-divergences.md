# SVG Chrome divergences (Phase 1)

`check-svg-parity.py` rasterizes every `svg-corpus/*.svg` case in headless
Chrome (1x reference gate, 2x reference captured for DPR work) and through
the Morph inline `<svg>` path, then gates normalized RMSE at 0.035. The
entries below are the known intentional differences; new cases start
unlisted and must pass the default gate.

| Case / feature | Divergence | Status |
|---|---|---|
| Anti-aliasing | Morph rasterizes with 8 vertical sub-scanlines + analytic horizontal coverage; Chrome uses Skia's analytic AA. Edge pixels differ by a few coverage steps (corpus RMSE stays <= 0.02). | Accepted; keep gated |
| Text AA mode | Morph's SVG rasterizer uses grayscale coverage AA; it does not perform LCD subpixel text rendering. Chrome references are captured with `--disable-lcd-text` so both sides rasterize grayscale text (Chrome does the same on macOS/HiDPI). With matching hinting, text corpus cases land at RMSE ~0.01-0.015. | Accepted; harness captures grayscale references |
| Text hinting | `<text>` uses FreeType's light hinting (`FT_LOAD_TARGET_LIGHT`, matching Chrome's Linux slight-hint fontconfig default) with HarfBuzz shaping and grayscale outline rasterization. | Accepted |
| `font-family` on `<text>` | The attribute is parsed and carried in the scene, but glyphs resolve through the same font candidate list as UI text (DejaVu Sans / Liberation Sans / Arial candidates) until UI `font-family`/`@font-face` support lands. Bold uses the bold candidate face. Parity corpus uses `font-family="DejaVu Sans"` to match the runtime face. | Accepted until UI font-family lands |
| `<text>` subset | Single-run left-to-right text only: no `textPath`, positioned `<tspan>`, bidi edge cases, or color/emoji fonts. `<tspan>` and other non-`title`/`desc` child elements are hard build diagnostics. | By scope (Phase 1) |
| `<image>` sources | Base64 data URIs and local file paths are supported (same formats as `<img>` via stb_image). Remote URL/external image references are hard build diagnostics. Parity corpus uses embedded data URIs. | By scope (Phase 1) |
| `<g opacity>` | The scene builder folds group opacity into each leaf shape's opacity, so overlapping children in one group composite separately instead of through an isolated group layer. | Accepted simplification |
| DPR / 2x | The runtime has no DPR concept yet and rasterizes at logical CSS px; Chrome 2x references are captured but only the 1x path is gated. | Deferred to HiDPI work |
| Unsupported SVG features | Filters (`feGaussianBlur`+), `foreignObject`, SMIL/scripts, external refs, and deferred `<text>` child positioning are hard build diagnostics naming file + element + line (never silently misrendered). | By scope |
