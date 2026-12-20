# SVG Phase-0 Chrome divergences

`check-svg-parity.py` rasterizes every `svg-corpus/*.svg` case in headless
Chrome (1x reference gate, 2x reference captured for DPR work) and through
the Morph inline `<svg>` path, then gates normalized RMSE at 0.035. The
entries below are the known intentional differences; new cases start
unlisted and must pass the default gate.

| Case / feature | Divergence | Status |
|---|---|---|
| Anti-aliasing | Morph rasterizes with 8 vertical sub-scanlines + analytic horizontal coverage; Chrome uses Skia's analytic AA. Edge pixels differ by a few coverage steps (corpus RMSE stays <= 0.02). | Accepted Phase 0; keep gated |
| `<g opacity>` | The scene builder folds group opacity into each leaf shape's opacity, so overlapping children in one group composite separately instead of through an isolated group layer. | Accepted Phase 0 simplification; Phase 1 tracks group layers |
| Stroke ends/joins | Phase 0 implements butt caps + miter joins (miterlimit 4, bevel fallback). `stroke-linecap`, `stroke-linejoin`, `stroke-miterlimit`, and dash arrays are rejected at build time. | Deferred to Phase 1 |
| DPR / 2x | The runtime has no DPR concept yet and rasterizes at logical CSS px; Chrome 2x references are captured but only the 1x path is gated. | Deferred to HiDPI work |
| Unsupported SVG features | Gradients, clipPath, mask, pattern, `<text>`, nested `<svg>`, `<image>`, filters, animations/SMIL/scripts, and external refs are hard build diagnostics naming element + line (never silently misrendered). | By scope |
