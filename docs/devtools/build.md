# Build

The Build tab controls how Morph rebuilds C++ logic during `morph dev`. It is an experimental dev-only workflow for faster iteration when you are changing layout or styles more often than logic.

## What It Does

Morph dev always hot-reloads CSS and layout changes. The Build tab controls whether logic changes are compiled automatically or only when you ask.

| Mode | Behavior |
|---|---|
| **Manual** (default) | CSS/layout edits apply immediately. Logic and markup changes are marked pending until you build. |
| **Auto** | Logic recompiles on every file change (slower reloads, but fully automatic). |

The selected mode is saved in `.morph/devtools.json` (`auto_build_logic`).

## Status

The status card shows the current logic-build state:

| Status | Meaning |
|---|---|
| **Up to date** | The running logic matches the latest build. |
| **Changes pending** | Source changed and a logic build is needed (manual mode). |
| **Building...** | A logic build is running. |
| **Build failed** | The last build failed. Check the terminal/log output, fix the issue, then retry. |

## Build Controls

- **Build logic** button — compiles logic now (or **Retry build** after a failure).
- **Auto-build logic** toggle — switches between manual and automatic logic builds.

When manual mode is active, the tab shows:

> Manual mode skips the C++ logic compile for CSS and layout edits. Logic and markup changes apply after a build.

## Floating Build Button

Dev mode also shows a floating hammer button over the app window. It provides quick access to the same manual build action without opening the Build tab.

- Click the button to request a logic build.
- While building, it shows a spinner.
- Build failures surface as a toast and the Build tab shows **Build failed**.

The button position is saved in `.morph/devtools.json`, and it can be dragged to a convenient spot.

## Notes

- This tab is dev-only; production builds do not include DevTools or the build control.
- CSS/layout hot reload still works in manual mode.
- If a build seems stuck, the dev runtime shows a timeout error so the UI does not stay in a building state forever.
