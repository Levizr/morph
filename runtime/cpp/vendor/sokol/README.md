# sokol vendoring

`sokol_gfx.h` in this directory is a **pristine, unmodified** copy of sokol
(https://github.com/floooh/sokol), pinned to:

- Commit: `5dbd803c64d44a7371af06c7c9c7419e698dba05`
- File: `sokol_gfx.h` (single-header library; no other sokol headers are
  vendored — Morph creates its own windows via GLFW and never uses
  `sokol_app.h`)

License: zlib/libpng (see `LICENSE`, Copyright (c) 2018 Andre Weissflog),
which requires that altered sources be plainly marked. Morph policy is to
keep this copy pristine and put all customization in Morph-owned code under
`runtime/cpp/gfx/`. If a change to sokol itself ever becomes unavoidable, it
lands here as a small marked patch and is listed in this file:

- (none — pristine)

Upgrades: replace `sokol_gfx.h` with the new pin, update the commit above,
and re-run the graphics parity suite (see
`docs/future/rendering/graphics-apis.md`).

Build gating: `sokol_gfx.h` is compiled only when the app's
`graphics.fallback` chain selects a sokol backend (see
`crates/morph-config`). A Morph-OpenGL-only build (`"opengl"`, the default)
never compiles or links it — no sokol code, symbols, or strings reach the
binary.
