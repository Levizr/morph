# box-model — margin, padding and content-box parity

Chrome-vs-Morph geometry check for the box-model rules that are easy to get
subtly wrong. Every scene is solid-color boxes; the inline-padding scene uses
same-colored text so the span has a content height without glyph noise, and
the pixel comparison exposes positions and sizes rather than font
rasterization. Each scene has a dark background; `body` is normalized to
Morph's UA defaults (`margin: 0`, `padding: 8px`, DejaVu Sans,
`line-height: 1.4`).

| Scene (`id`) | Rule under test | Correct (browser) geometry |
|---|---|---|
| `neg-scene` | Negative sibling margins | `-10px` + `20px` leaves a **10px** gap (largest positive + smallest negative). Two negative margins use the **most negative** value: `-10px` + `-20px` overlaps by 20px. |
| `bfc-scene` | Formatting-context root | `overflow: hidden` contains the child's `20px` top margin: parent height 50px (30px child + 20px margin), child starts 20px down. |
| `flex-bottom` | Flex cross-axis `margin-top: auto` | Item sits at the **bottom** of the 48px row and is not stretched. |
| `flex-center` | Both cross-axis auto margins | Item is **centered** vertically. |
| `flex-right` | Column cross-axis `margin-left: auto` | Item sits at the **right** edge. |
| `cb-scene` | Content-box min/max | `min-width`/`max-width: 100px` + `padding: 20px` → **140px** border box. `max-height: 44px` + `padding: 20px` → **84px** border box. |
| `inline-scene` | Inline vertical padding | The padded span paints a 16px band above/below the line box; the line box itself stays one line high and the scene height is unchanged. |
| `auto-scene` | Longhand auto reset | `margin: auto` followed by `margin-left: 10px` leaves the box 10px from the left edge; the right margin absorbs the rest. |
| `pad-scene` | Invalid negative padding | `padding: 10px -20px` is dropped whole: the red box is 100×20. The green `padding: 10px` control is 120×40. |

## Verify

`ref.html` links the same `src/style.css` and mirrors `src/App.mx` 1:1.

```bash
# Chrome reference (from this dir):
google-chrome --headless=new --no-sandbox --disable-gpu --hide-scrollbars \
  --force-device-scale-factor=1 --window-size=640,800 \
  --screenshot=screenshot-chrome.png file://$PWD/ref.html

# Morph (X server usually on :0):
/path/to/morph build --no-upx
MORPH_GLFW_X11=1 DISPLAY=:0 ./.morph/bin/release/box-model &
# find the window id:
xwininfo -root -tree | grep "Box Model"
import -window <id> screenshot-morph.png
```

`screenshot-morph.png`, `screenshot-chrome.png` and `diff.png`/`side_by_side.png`
(produced by `tests/runtime/parity/compare.sh`) are the captures for this
fixture. The current whole-image RMSE is 0.033; almost all of it is 1px
edge-antialiasing at box boundaries (interior-box RMSE is 0.005). The inline
padding band is 52px tall vs Chrome's 51px because of font ascent/descent
rounding. All other positions and sizes line up with Chrome.
