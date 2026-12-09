# conditional-flex — hidden conditional branches must not occupy flex slots

Regression check for a state-toggled middle child inside a flex row.

## What it shows

| Row | Layout | Expected |
|---|---|---|
| `gap-row` | fixed-width buttons, `gap: 12px` | With the middle hidden, "Three" moves into its old slot. No phantom 12px gap remains. |
| `plain-row` | normal block flow, inline-block buttons | The three buttons stay on one line while shown. Removing the middle does not break the inline run. |
| `grow-row` | buttons with `flex: 1` | With the middle hidden, "One" and "Three" each expand to half the row. No empty third slot remains. |

Toggle the middle button with the **toggle middle** button and compare the two
rows. Before the fix the conditional mount point stayed in the flex item list
as a `0×0` box, so `gap-row` kept an extra gap and `grow-row` still reserved a
third of the width through the `flex-grow` / `flex-basis` passthrough.

## Run

```bash
cd tests/runtime/layout/conditional-flex
morph run
# headless build check:
morph build --no-upx --self-test && ./.morph/bin/release/conditional-flex --morph-self-test
```
