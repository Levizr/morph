# Button Defaults

Visual check that author styles outrank the UA button `:hover` / `:active`
defaults, matching browser cascade origin rules.

## What each row shows

1. **default** — no author background: built-in hover/press shading still applies.
   The 2px raised bevel uses Chrome's default tones (`#a8a8a8` top/left,
   `#545454` bottom/right) and inverts when pressed.
2. **base blue** — author `background-color` only; stays blue while hovered and pressed.
3. **inline blue** — `style={{ backgroundColor }}`; stays blue while pressed.
4. **reactive blue** — state-driven inline background; stays blue while pressed.
5. **hover only** — author base + `:hover` colors; pressing keeps the hover color instead of flashing UA gray.

The "base blue" and "hover only" buttons are the regression checks: before the
fix their press state fell back to the UA `#d4d4d4` background.

## Run

```bash
cd tests/runtime/css/button-defaults
morph run
# headless build check:
morph build --no-upx && ./.morph/bin/release/button-defaults --morph-self-test
```
