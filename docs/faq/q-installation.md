# How Do I Install Morph?

Morph is distributed as a single native binary called `morph`, provided by the
`morphc` package on crates.io. No Python, no Node.js. The C++ runtime sources
are downloaded per project with `morph install`.

## Quick Install

### One-line installer (Recommended)

```bash
curl -fsSL https://morph.levizr.com/install.sh | sh
```

Auto-detects Linux (x64/arm64), macOS (arm64), or Windows (x64), installs
`morph` to `~/.local/bin`, verifies the archive against the release's
`checksums.txt`, and refuses to install on a mismatch. Pin a version with:

```bash
curl -fsSL https://morph.levizr.com/install.sh | MORPH_VERSION=0.5.1 sh
```

Change the install directory with `MORPH_INSTALL_DIR=/path/to/bin`.

### Cargo (crates.io)

```bash
cargo install morphc
```

This installs the `morphc` package, which provides the `morph` binary. Rust
1.85+ is required. First build takes ~1–2 minutes; subsequent runs are instant.

### Prebuilt binaries

Download `morph-<os>-<arch>.tar.gz` from the
[Releases page](https://github.com/Levizr/morph/releases) for Linux
(x64/arm64), macOS (arm64), or Windows (x64), verify it against the release's
`checksums.txt`, and put `morph` on your `PATH`. Intel Macs have no prebuilt
binary — use `cargo install morphc` there.

## System Requirements

You only need a C++ compiler with C++23 support and the build/graphics/text
libraries below. Prebuilt binaries and the one-line installer do not need a
Rust toolchain; Cargo installs require Rust 1.85+.

### Linux (Debian/Ubuntu)

```bash
sudo apt install g++-14 cmake make pkg-config libglfw3-dev libgl1-mesa-dev libx11-dev libfreetype-dev libharfbuzz-dev
```

### macOS

```bash
xcode-select --install
brew install glfw freetype harfbuzz cmake pkg-config
```

### Windows

Use MSVC (Visual Studio 2022+) or MinGW with C++23 support. GLFW, FreeType, and
HarfBuzz are bundled — no manual installation needed.

## First Project Setup

```bash
morph new my-app
cd my-app
morph install    # if you declined the prompt or used `morph new -y`
morph dev
```

`morph new` offers to install runtime sources interactively (default: yes). If
you skip that prompt or pass `-y`, run `morph install` first — `morph dev` and
`morph build` require the runtime to be cached. Commit the generated
`morph.lock`.

## Verify Installation

```bash
morph --version
morph doctor
```

`morph doctor` checks your toolchain (C++ compiler with g++-14+ / C++23
support, cmake, make, pkg-config), graphics libs (GLFW, OpenGL/X11 on Linux),
and text libs (FreeType, HarfBuzz).

```bash
morph doctor -v    # show detailed version info
```

> Note: `morph doctor -y` auto-installs missing system packages via your native
> package manager (no prompt). Without `-y`, doctor prompts before installing.

## Update Morph

```bash
morph update              # show current + available versions
morph update --self       # update the morph binary (verifies checksums.txt)
morph update --runtime    # update the project runtime and rewrite morph.lock
```

Cargo installs can be upgraded by rerunning `cargo install morphc`.

## From Source (Latest Features)

```bash
git clone https://github.com/Levizr/morph.git
cd morph
cargo install --path crates/morphc
```

## What Gets Installed

- `morph` binary (~10-15 MB) — the compiler and CLI, provided by the `morphc` package
- No Python dependencies
- No Node.js / npm
- C++ runtime sources are downloaded by `morph install` (or the prompt during
  `morph new`) and cached globally at `~/.morph/cache/runtimes/cpp/vX.Y.Z/`
