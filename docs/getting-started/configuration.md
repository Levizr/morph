# Configuration

All project settings live in `morph.config.json` at the project root.

## Full Reference

```json
{
  "name": "my-app",
  "entry": "src/App.mx",
  "output": ".morph/bin/release",
  "window": {
    "width": 800,
    "height": 600,
    "title": "Morph App",
    "parent": "",
    "modal": false,
    "role": ""
  },
  "renderer": "flash",
  "graphics": { "fallback": ["opengl"] },
  "accessibility": { "engine": "accesskit" },
  "types": "infer",
  "env": {},
  "runtime": {
    "type": "cpp",
    "version": "0.5.0"
  },
  "dependencies": {},
  "cpp_sources": [],
  "native": {
    "include_dirs": [],
    "library_dirs": [],
    "libraries": [],
    "cflags": [],
    "ldflags": []
  },
  "node_bridge": false,
  "build": {
    "wayland": false,
    "system_freetype": false,
    "upx": true,
    "upx_version": "",
    "upx_flags": [],
    "cxx": "",
    "dev_cxx": "",
    "cmake": ""
  },
  "navigation": {
    "cache": 0
  },
  "lint": {
    "disable": [],
    "severities": {}
  }
}
```

## Top-Level Fields

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | `"my-app"` | Project name. Used in window title and build output. |
| `entry` | string | `"src/App.mx"` | Root `.mx` / `.tsx` / `.ts` file to compile. |
| `output` | string | `".morph/bin/release"` | Directory for the compiled binary. `".morph/bin/release"`, `".morph/bin/debug"`, and the legacy `".morph/output"` all mean "unspecified" and follow the build profile: `.morph/bin/debug` for `morph build`, `.morph/bin/release` for `morph build --release`. Any other value is used as-is. |
| `window` | object | (see below) | Native window settings. |
| `renderer` | string | `"flash"` | Renderer backend: `"flash"` (default, lightweight) or `"forge"` (production-grade retained compositor, selectable per app). |
| `graphics` | object | `{ "fallback": ["opengl"] }` | Graphics-backend fallback chain: ordered names (`"opengl"` = Morph's own OpenGL; `"metal"` / `"directx11"` / `"webgpu"` / `"vulkan"` via sokol; `"d3d11"` aliases `"directx11"`; `"auto"` per platform). First backend that initializes wins at startup; when unset, builds use Morph's OpenGL exactly as before — no sokol code is compiled or linked into OpenGL-only binaries (verified with `strings`/`nm`/`ldd`). Config resolution + build gating are implemented; sokol-driven window rendering lands in phases (see [Graphics APIs](../future/rendering/graphics-apis.md)). |
| `accessibility` | object | `{ "engine": "" }` | Screen-reader engine: `"accesskit"` compiles the AccessKit bridge (Windows UIA / macOS AX / Linux AT-SPI) in any profile; `"morph"` is reserved for Morph's own engine (accepted today, builds with a warning and no engine until it lands); unset/`"none"` compiles no accessibility code. Unknown names warn and are ignored. See [Agent Inspection](../future/tooling/agent-inspection.md#accessibility-engines-config-selected). |
| `types` | string | `"infer"` | Type mode for translated logic, same as `morph --types`: `"infer"` (default, analyze code) or `"strict"` (respect annotations). CLI `--types` overrides it. |
| `env` | object | `{}` | Build-time constants exposed as `import.meta.env.KEY`. Values must be strings; unknown keys evaluate to `undefined`. |
| `runtime` | object | (see below) | Runtime type and version to download/use. |
| `dependencies` | object | `{}` | Package dependencies. Semver ranges (`^0.1.0`) resolve through the Morph Registry via `morph install`; local paths (`../pkg`, `file:vendor/pkg`) resolve in place. |
| `cpp_sources` | array | `[]` | C++ source files to include in the build. |
| `native` | object | (see below) | Build options for imported C++ files. |
| `node_bridge` | bool | `false` | Enables the Node bridge integration for native/JS bridge workflows. |
| `build` | object | (see below) | Compiler, linker, and packaging settings. |
| `navigation` | object | (see below) | Navigation and page-cache behavior. |
| `lint` | object | (see below) | Lint rule overrides for `.mx` / `.tsx` / `.ts` files. |

## `window`

| Field | Type | Default | Description |
|---|---|---|---|
| `width` | int | `800` | Window width in CSS pixels. |
| `height` | int | `600` | Window height in CSS pixels. |
| `title` | string | `"Morph App"` | Window title bar text. |
| `parent` | string | `""` | Owner window id/route, or `""` for an independent top-level window. `"auto"` means the most-recently-focused window. |
| `modal` | bool | `false` | Makes the window modal. A modal window requires a resolvable parent. |
| `role` | string | `""` | Presentation hint: `""` / `"default"`, `"dialog"`, or `"popup"`. Roles are hints only; behavior comes from `parent` + `modal`. |

Window size limits (`minWidth`, `minHeight`, `maxWidth`, `maxHeight`) are not read from `morph.config.json` — set them via the `windowConfig` export instead (below).

Window settings can also be overridden per-file by exporting `windowConfig` from your entry file:

```tsx
export const windowConfig = {
  title: "Calculator",
  width: 340,
  height: 500,
  minWidth: 340,
  minHeight: 500,
  maxWidth: 340,
  maxHeight: 500,
}
```

## `dependencies`

Packages are imported by bare specifier. A dependency value is either a
semver range resolved by `morph install` through the Morph Registry
(`https://morph.levizr.com/registry`) or a local path resolved in place:

```json
{
  "dependencies": {
    "morph-icons": "^0.1.0",
    "my-local-kit": "../my-local-kit",
    "vendored-kit": "file:vendor/kit"
  }
}
```

Registry packages are downloaded as release archives, verified against the
registry's SHA-256, and extracted under `.morph/packages/<name>@<version>/`.
Their manifest (`morph.pkg.json`) supplies `js_entry`, `name`, and `version`.
`morph install` pins resolved versions in `morph.lock`.

```tsx
import { SearchIcon } from 'morph-icons'
```

## `env`

Build-time constants for `import.meta.env`. Keys and values are strings and
are inlined during translation, so they cost nothing at runtime and cannot
be changed by the app.

```json
{
  "env": {
    "APP_VERSION": "1.2.3",
    "API_BASE": "https://api.example.com"
  }
}
```

```tsx
const version = import.meta.env.APP_VERSION // "1.2.3"
const missing = import.meta.env.DOES_NOT_EXIST // undefined
```

Static `.KEY` access inlines the configured value. Using bare
`import.meta.env` as a value builds an object of every configured key.
Other `import.meta` fields and writes to `import.meta.env` are rejected by
`morph check`.

## `runtime`

Controls which runtime version is downloaded and linked.

| Field | Type | Default | Description |
|---|---|---|---|
| `type` | string | `"cpp"` | Runtime flavor: `"cpp"` (current) or `"rust"` (future). |
| `version` | string | `"0.5.0"` | Semantic version. Must match a release on GitHub. |

```json
{
  "runtime": {
    "type": "cpp",
    "version": "0.5.0"
  }
}
```

Run `morph install` to download and link the pinned runtime into the project. Run `morph update --runtime` to upgrade to the latest runtime (it rewrites this field and `morph.lock`). The lock file records the exact version + SHA256 hash for reproducibility.

## `native`

Options forwarded to g++/clang++ when importing user C++ files (`import { fn } from './file.cpp'`).

| Field | Type | Default | Description |
|---|---|---|---|
| `include_dirs` | string[] | `[]` | Additional `-I` paths for headers. |
| `library_dirs` | string[] | `[]` | Additional `-L` paths for archives. |
| `libraries` | string[] | `[]` | Libraries to link (`-l` flags without the `-l` prefix). |
| `cflags` | string[] | `[]` | Extra compile flags (e.g. `["-O3"]`). |
| `ldflags` | string[] | `[]` | Extra link flags. |

Example:

```json
{
  "native": {
    "include_dirs": ["libs/include"],
    "libraries": ["png", "z"],
    "cflags": ["-O3", "-march=native"]
  }
}
```

## `build`

| Field | Type | Default | Description |
|---|---|---|---|
| `wayland` | bool | `false` | Enable GLFW Wayland backend (adds ~150 KB + deps). When `false`, the generated app forces GLFW's X11 backend even on a Wayland session, so libdecor/GTK are not loaded. |
| `system_freetype` | bool | `false` | Use system `libfreetype.a` instead of the trimmed self-built copy. |
| `upx` | bool | `true` | Compress the final binary with UPX. |
| `upx_version` | string | `""` | Pin a specific UPX release (e.g. `"4.2.4"`). Empty uses system/default. |
| `upx_flags` | string[] | `[]` | Extra UPX flags (e.g. `["--ultra-brute"]`). Empty = Morph's built-in default (`--lzma`). |
| `cxx` | string | `""` | Compiler for production binaries (`morph build`). Empty = auto (`g++` on Linux, `clang++` on macOS). |
| `dev_cxx` | string | `""` | Compiler for dev-mode hot-reload logic. Empty = auto (`g++` on Linux by default; falls back to an available compiler). |
| `cmake` | string | `""` | CMake binary used to build the dev runtime. Empty = `"cmake"` on PATH. |

### Compilers

Morph uses two independently configurable toolchains:

- **Production (`morph build`, `morph run`)** — uses `build.cxx` if set, otherwise the platform default. Release binaries have one predictable toolchain.
- **Dev hot reload (`morph dev`)** — every logic edit recompiles a small `.so`. The default is `g++` on Linux (GCC 14 parses template-heavy headers ~3.5s vs clang ~4.4s for a small app). Opt into clang if your toolchain differs:

```json
{
  "build": {
    "cxx": "/usr/bin/g++-13",
    "dev_cxx": "/usr/bin/clang++-19",
    "cmake": "/snap/bin/cmake"
  }
}
```

The same values can be set per-session with environment variables (config wins over env, env wins over defaults):

```sh
export MORPH_CXX=/usr/bin/g++-13
export MORPH_DEV_CXX=clang++-17
export MORPH_CMAKE=/usr/local/bin/cmake
```

A configured path that doesn't exist falls back to the platform default with a warning rather than failing the build.

**Faster dev linker (optional):** the hot-reload link step is small (~0.2s), but if you want it anyway, add a faster linker through the existing native flags:

```json
{
  "native": {
    "ldflags": ["-fuse-ld=mold"]
  }
}
```

## `navigation`

Controls page caching for route-based navigation.

| Field | Type | Default | Description |
|---|---|---|---|
| `cache` | number \| `"all"` | `0` | Page-cache policy: `0` disables caching, `N` keeps the last `N` pages (LRU), `"all"` keeps pages unbounded. Cached pages keep tree + state only; window chrome is always freed. |

```json
{
  "navigation": {
    "cache": 3
  }
}
```

Shared [`layout.mx`](../guides/layouts.md#persistent-state) segments are outside this cache: segments still on the route chain stay mounted with their state, and segments that leave the chain are torn down even when the page they showed is cached.

## `lint`

`.mx` / `.tsx` / `.ts` files are checked against the framework's supported surface (elements, props, CSS properties, JS API). Errors block `morph build` and dev-mode reloads (Next.js-style — dev keeps watching and hot-reloads once fixed); warnings are reported only. Run `morph check` for a lint-only pass.

| Field | Type | Default | Description |
|---|---|---|---|
| `disable` | string[] | `[]` | Rule codes to turn off entirely, e.g. `["mx-list-key"]`. |
| `severities` | object | `{}` | Rule code → `"error"` / `"warning"` overrides, e.g. `{"mx-tag-stub": "error"}`. |

Example:

```json
{
  "lint": {
    "disable": ["mx-list-key"],
    "severities": { "mx-tag-stub": "error" }
  }
}
```

### Rule Codes

| Code | Checks | Default |
|---|---|---|
| `mx-export` | Exactly one `export default function` component | error |
| `mx-component-name` | Default export is a named function | error |
| `mx-windowconfig-key` / `mx-windowconfig-type` | Valid `windowConfig` keys and types | error |
| `mx-tag` | Element is in the supported set | error |
| `mx-tag-stub` | `<input>` / `<select>` / `<textarea>` not fully implemented | warning |
| `mx-prop` | Prop is valid for the element | error |
| `mx-img-src` | `<img>` has a `src` | error |
| `mx-event-value` | Event handler is a function | error |
| `mx-morph-action` | `morph-*` value is a static string | error |
| `mx-key-misuse` | `key` only inside `.map()` lists | warning |
| `mx-dup-class` | `className` and `class` not both used | warning |
| `mx-style-prop` | Inline style key is supported | error |
| `mx-style-value` | Inline style value is valid | warning |
| `mx-tailwind-class` | `className` token resolves to a Tailwind class | warning |
| `mx-css-prop` | CSS file property is supported | warning |
| `mx-css-file-missing` | Imported CSS file exists | error |
| `mx-import-morph` | Imported name is exported by `morph` | error |
| `mx-no-morph-import` | Morph API (`morphState`, `morphEffect`, `morphShared`, `morphEvent`, `useWindow`, `Window`, `CSS`) is imported from `'morph'` before use | error |
| `mx-undefined` | Referenced name is declared, imported, or a supported native global | error |
| `mx-import-type` | Import is `.css` / `.cpp` / `morph` (bound unsupported imports error; bare imports warn) | error / warning |
| `mx-state-scope` | `morphState` is called inside a component body | error |
| `mx-shared-scope` | `morphShared` is exported at module scope | error |
| `mx-event-scope` | `morphEvent` is exported at module scope; `.on()` is component top-level | error |
| `mx-api-removed` | Removed string-key/shared/event APIs are not used | error |
| `mx-state-pattern` | `morphState` destructured as `[getter, setter]` | error |
| `mx-effect-cb` | `morphEffect` first arg is a function | error |
| `mx-effect-deps` | Effect deps are state variables | warning |
| `mx-transpile` | JS compiles to C++ — JSX expressions, event/effect bodies, component consts, inner functions, global vars, top-level functions | error |
| `mx-js-global` | Browser/JS globals that are not exposed natively (`document`, `window`, `localStorage`, `sessionStorage`, `navigator`, `location`, `history`, `screen`, `alert`, `prompt`, `confirm`) | error |
| `mx-js-member` | Member access on unsupported JS builtins (`Math.*`, `JSON.*`, `Date.*`, `RegExp.*`, `console.*` other than log/warn/error/info) | error |
| `mx-js-method` | Methods the runtime types don't implement (`.map()`/`.split()`/`.toUpperCase()` on state values or string literals, …) | error |
| `mx-js-op` | Operator shapes the C++ translator can't emit (unsupported `typeof`/`instanceof` operands and `delete` receivers; `void`, `>>>`/`>>>=`, and plain-object `delete` are supported) | error |
| `mx-js-syntax` | JS constructs the translator can't handle (`?.`, destructuring, generators/`yield`, `for...in`/`for...of`, object spread, spread in call args, object methods/getters) | error |
| `mx-list-key` | `.map()` item root has a `key` | warning |

## Build Flags (CLI)

These `morph.config.json` fields can be overridden via CLI flags on `morph build` and `morph run`:

```bash
morph build --release          # release profile (.morph/bin/release, no dev-only agent bridge)
morph build --release --static # static shipping binary
morph build --static           # statically link GLFW/FreeType/HarfBuzz (debug profile)
morph build --no-upx           # skip UPX compression
morph build --upx-version 4.2  # pin UPX version
morph build --output bin/      # custom output directory
morph build --entry src/App.mx # override entry file
```