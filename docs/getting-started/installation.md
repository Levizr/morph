# Installation

Morph's CLI is a single native binary named `morph`, provided by the `morphc`
crate. It has no Python or Node.js dependencies. The C++ runtime sources are
downloaded separately per project by `morph install` and cached globally.

Morph 0.5.1 is published on crates.io and as checksum-verified binaries on the
releases page.

## Prerequisites

You only need a C++ compiler with C++23 support and the build, graphics, and
text libraries below. The one-line installer and prebuilt releases do not need
a Rust toolchain; installing with Cargo requires Rust 1.85+.

### Linux (Debian/Ubuntu)

```bash
# C++ toolchain (g++-14+ required for C++23)
sudo apt install g++-14 cmake make pkg-config

# Graphics
sudo apt install libglfw3-dev libgl1-mesa-dev libx11-dev

# Text rendering
sudo apt install libfreetype-dev libharfbuzz-dev
```

### macOS

```bash
# C++ toolchain (Xcode includes clang++)
xcode-select --install

# Graphics + text
brew install glfw freetype harfbuzz cmake pkg-config
```

### Windows

Use MSVC (Visual Studio 2022+) or MinGW with C++23 support. GLFW, FreeType, and
HarfBuzz are bundled with the runtime build — no manual installation needed.

## Install Morph

### One-line installer (Recommended)

Auto-detects your platform and installs the latest prebuilt binary:

```bash
curl -fsSL https://morph.levizr.com/install.sh | sh
```

- Supports Linux (x64/arm64), macOS (arm64), and Windows (x64).
- Resolves the highest `vX.Y.Z` compiler release (runtime releases use a
  separate `runtime-cpp-v*` tag and are ignored here).
- Installs `morph` (`morph.exe` on Windows) to `~/.local/bin` and prints PATH
  setup instructions when needed.
- Downloads the release's `checksums.txt`, verifies the archive's SHA-256 hash,
  and refuses to install on a mismatch.
- Pin an exact version with `MORPH_VERSION`:

  ```bash
  curl -fsSL https://morph.levizr.com/install.sh | MORPH_VERSION=0.5.1 sh
  ```

- Change the install directory with `MORPH_INSTALL_DIR=/path/to/bin`.
- If no prebuilt binary exists for your platform (for example Intel Macs), the
  script prints Cargo and source-build instructions instead.

### Cargo (crates.io)

Morph is published on crates.io as the `morphc` package, which provides the
`morph` binary:

```bash
cargo install morphc
```

This downloads and compiles the Rust binary. The first build takes 1–2 minutes;
subsequent runs are instant. Rust 1.85+ is required.

The workspace libraries are also published on crates.io: `morph-config`,
`morph-parser`, `morpher`, `morph-ir`, `morph-codegen`, `morph-build`, and
`morph-cache`.

### Prebuilt Binaries

Download an archive from the [Releases page](https://github.com/Levizr/morph/releases)
and put the `morph` binary on your `PATH`.

| Platform | Archive |
|---|---|
| Linux x64 | `morph-linux-x64.tar.gz` |
| Linux arm64 | `morph-linux-arm64.tar.gz` |
| macOS arm64 | `morph-macos-arm64.tar.gz` |
| Windows x64 | `morph-windows-x64.tar.gz` |

Intel Macs have no prebuilt binary — use `cargo install morphc` there.

Every release also publishes `checksums.txt` and `install.sh`. Verify the
archive against `checksums.txt` before extracting it:

```bash
VERSION=0.5.1
ASSET=morph-linux-x64.tar.gz
BASE="https://github.com/Levizr/morph/releases/download/v$VERSION"

curl -fsSLO "$BASE/$ASSET"
curl -fsSLO "$BASE/checksums.txt"
grep "  $ASSET" checksums.txt | sha256sum -c -

tar -xzf "$ASSET"
install -m 755 morph ~/.local/bin/morph
```

On macOS, use `shasum -a 256 -c -` instead of `sha256sum -c -`. On Windows,
compare `Get-FileHash -Algorithm SHA256 morph-windows-x64.tar.gz` with the
entry in `checksums.txt`, then extract the archive and place `morph.exe` on
your `PATH`.

### From Source (Latest Features)

```bash
git clone https://github.com/Levizr/morph.git
cd morph
cargo install --path crates/morphc
```

## Verify Your System

```bash
morph --version
morph doctor
```

`morph doctor` checks your toolchain (a C++23 compiler, cmake, make,
pkg-config), graphics libraries (GLFW, OpenGL/X11 on Linux), and text libraries
(FreeType, HarfBuzz).

```bash
morph doctor -v    # show detailed version info
```

> Note: `morph doctor -y` auto-installs missing system packages via your native
> package manager (no prompt). Without `-y`, doctor prompts before installing.

## Create Your First Project

`morph new` offers to download the C++ runtime for your project (default: yes).
Accept it, or install the runtime explicitly before running `morph dev` or
`morph build`:

```bash
morph new my-app
cd my-app
morph install    # if you declined the prompt or used `morph new -y`
morph dev
```

`morph install` reads `runtime.version` from `morph.config.json`, downloads the
matching runtime into the global cache, links it at `.morph/runtime/`, and
installs any registry packages listed in `dependencies` under
`.morph/packages/`. It writes `morph.lock` with the runtime and package pins.
Commit `morph.lock` so builds stay reproducible. `morph dev` and `morph build`
require the runtime to be cached and will point you at `morph install` if it is
missing.

Packages are published from public GitHub repositories with a `morph.pkg.json`
manifest at a release tag; browse or register one at
[morph.levizr.com/registry](https://morph.levizr.com/registry). Sign-in uses
Levizr Accounts and requires a linked, verified GitHub identity.

## Updating Morph

```bash
morph update              # show installed and available CLI + runtime versions
morph update --self       # update the morph binary (verifies checksums.txt)
morph update --runtime    # update the project runtime and rewrite morph.lock
```

If you installed with Cargo, rerun `cargo install morphc` to upgrade the
binary. If you used the installer, rerun the one-line installer (or pin a
version with `MORPH_VERSION=0.5.1`). For a v0.1.0 → v0.5.1 upgrade, see the
[migration guide](../guides/migration.md) and the
[CHANGELOG](../../CHANGELOG.md).

## Supported Package Managers (for `morph doctor -y`)

| Manager | OS |
|---|---|
| apt | Debian, Ubuntu |
| dnf | Fedora |
| pacman | Arch |
| zypper | openSUSE |
| apk | Alpine |
| brew | macOS |
| winget | Windows |
| choco | Windows |

## What Gets Installed

- `morph` binary (~10-15 MB) — the compiler and CLI, provided by the `morphc` package
- No Python dependencies
- No Node.js / npm
- C++ runtime sources are downloaded by `morph install` (or the prompt during
  `morph new`) and cached globally at `~/.morph/cache/runtimes/cpp/vX.Y.Z/`,
  then symlinked into `.morph/runtime/`
