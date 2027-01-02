pub mod css_fetch;
pub mod dev;
pub mod devrt;
pub mod doctor;
pub mod ipc;
pub mod logic;
pub mod platform;
pub mod static_deps;
pub mod upx;

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub use platform::{
    build_target, current, exe_suffix, is_cross, is_linux, is_macos, is_windows, pick_cpp,
    shared_lib_ext, shared_lib_flag, target_exe_suffix, target_is_macos, target_is_windows,
};

pub fn detect_compiler() -> String {
    pick_cpp()
}

/// Locate the runtime sources (`runtime/cpp`) from a project directory,
/// mirroring the candidate search the build command uses.
pub fn find_runtime_dir(cwd: &Path) -> PathBuf {
    let mut candidates = vec![
        cwd.join("runtime").join("cpp"),
        cwd.join("../runtime").join("cpp"),
        cwd.join("../../runtime").join("cpp"),
        cwd.join("../../../runtime").join("cpp"),
        cwd.join("../../../../runtime").join("cpp"),
        PathBuf::from("runtime/cpp"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("../runtime/cpp"));
            candidates.push(dir.join("../../runtime/cpp"));
            candidates.push(dir.join("../../../runtime/cpp"));
        }
    }
    candidates
        .into_iter()
        .find(|p| p.join("core/window.h").exists() || p.join("include").exists() || p.exists())
        .unwrap_or_else(|| cwd.join("runtime/cpp"))
}

fn which(bin: &str) -> bool {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join(bin).exists() {
                return true;
            }
            if is_windows() && dir.join(format!("{bin}.exe")).exists() {
                return true;
            }
        }
    }
    false
}

pub struct Compiler {
    pub gpp: String,
    pub silent: bool,
}

/// External native build options from `morph.config.json` (`native` key).
/// Mirrors Python `NativeConfig` → `_native_flags`.
#[derive(Debug, Clone, Default)]
pub struct NativeFlags {
    pub include_dirs: Vec<String>,
    pub library_dirs: Vec<String>,
    pub libraries: Vec<String>,
    pub cflags: Vec<String>,
    pub ldflags: Vec<String>,
}

/// Link/build options for [`Compiler::compile_with_options`].
/// Mirrors the `static` / `wayland` / `system_freetype` / `native` arguments
/// of Python `Compiler.compile`.
#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    /// Bundle GLFW/FreeType/HarfBuzz as static archives (`--static`).
    pub static_mode: bool,
    /// Build GLFW with the Wayland backend plus X11 (Linux only).
    pub wayland: bool,
    /// Prefer the system FreeType archive instead of building the trimmed one.
    pub system_freetype: bool,
    /// Enable C++ exceptions (landing pads + unwind tables, ~16KB static).
    /// Set when the app needs them: fetch error paths, regex guards, or
    /// user try/catch/throw. Otherwise shipped apps run -fno-exceptions.
    pub exceptions: bool,
    /// Generated include roots (for example `.morph/gen/include`) searched
    /// before every other `-I`. The source directory still follows, so
    /// quoted includes next to the entry keep working.
    pub include_dirs: Vec<PathBuf>,
    /// User include dirs / libraries / extra flags.
    pub native: NativeFlags,
}

/// Link libraries for the compiled sokol backend. Empty unless the app's
/// graphics chain selected a sokol backend (`MORPH_GFX_SOKOL` define
/// present) — OpenGL-only builds link exactly what they always have, with
/// no sokol library or framework anywhere on the line. The GLCORE parity
/// backend rides Morph's existing GL link; native WebGPU is deferred and
/// has no libs yet.
fn sokol_link_libs(defines: &[String]) -> Vec<String> {
    let has = |flag: &str| defines.iter().any(|d| d == flag);
    if !has("MORPH_GFX_SOKOL") {
        return Vec::new();
    }
    if target_is_macos() && has("MORPH_GFX_SOKOL_METAL") {
        return vec![
            "-framework".into(),
            "Metal".into(),
            "-framework".into(),
            "QuartzCore".into(),
        ];
    }
    if target_is_windows() && has("MORPH_GFX_SOKOL_D3D11") {
        return vec!["-ld3d11".into(), "-ldxgi".into()];
    }
    if has("MORPH_GFX_SOKOL_VULKAN") {
        return vec!["-lvulkan".into()];
    }
    Vec::new()
}

fn backend_defines(opts: &BuildOptions) -> Vec<String> {
    // `build.wayland: false` means X11-only — for dynamic builds as much as
    // static ones. Without the define, a dynamic system GLFW auto-prefers
    // Wayland on a Wayland session and pulls libdecor + GTK into the process
    // even though the project (and build banner) says X11 only. Generated
    // mains force GLFW_PLATFORM_X11 under this define.
    // Windows targets (native or cross) never take the X11 define.
    if target_is_windows() {
        Vec::new()
    } else if opts.wayland {
        Vec::new()
    } else {
        vec!["-DMORPH_GLFW_X11_ONLY".into()]
    }
}

/// Locate a MinGW cross compiler for Windows targets: `$MORPH_TOOLCHAIN_BIN`
/// first (e.g. a user-local LLVM-MinGW install), then PATH.
fn cross_windows_compiler() -> Option<String> {
    if let Ok(dir) = std::env::var("MORPH_TOOLCHAIN_BIN") {
        if !dir.is_empty() {
            for name in ["x86_64-w64-mingw32-clang++", "x86_64-w64-mingw32-g++"] {
                let cand = Path::new(&dir).join(name);
                if cand.exists() {
                    return Some(cand.display().to_string());
                }
            }
        }
    }
    for name in ["x86_64-w64-mingw32-clang++", "x86_64-w64-mingw32-g++"] {
        if which(name) {
            return Some(name.to_string());
        }
    }
    None
}

impl Compiler {
    pub fn new(cxx: Option<String>) -> Self {
        // Cross-building for Windows from a non-Windows host defaults to
        // the MinGW cross compiler; MORPH_GPP overrides everything except
        // an explicit configured cxx.
        let default = if is_cross() && target_is_windows() {
            cross_windows_compiler().unwrap_or_else(pick_cpp)
        } else {
            pick_cpp()
        };
        let env_gpp = std::env::var("MORPH_GPP").ok().filter(|v| !v.is_empty());
        let gpp = if let Some(c) = cxx {
            if which(&c) {
                c
            } else {
                eprintln!("  ⚠ configured compiler '{c}' not found — falling back to '{default}'");
                default
            }
        } else if let Some(c) = env_gpp {
            if which(&c) {
                c
            } else {
                eprintln!("  ⚠ MORPH_GPP compiler '{c}' not found — falling back to '{default}'");
                default
            }
        } else {
            default
        };
        Self { gpp, silent: false }
    }

    /// Suppress printing of the raw compiler command line.
    pub const fn silent(mut self) -> Self {
        self.silent = true;
        self
    }

    /// The runtime sources that must be compiled and linked alongside the
    /// generated translation units (mirrors morph/build/compiler.py runtime_sources).
    fn runtime_sources(&self, runtime_dir: &Path) -> Vec<PathBuf> {
        self.runtime_sources_with_features(runtime_dir, &[])
    }

    /// Runtime C/C++/Objective-C++ sources minus whole TUs whose feature define
    /// is absent. `defines` are the `-D` strings (e.g. `MORPH_FEATURE_NET`)
    /// so callers pass straight through what they already computed.
    /// Skipped TUs also build faster; belt-and-suspenders with the
    /// whole-file `#ifdef`s inside each skipped TU.
    fn runtime_sources_with_features(
        &self,
        runtime_dir: &Path,
        defines: &[String],
    ) -> Vec<PathBuf> {
        let has = |flag: &str| defines.iter().any(|d| d == flag);
        let node_dir = runtime_dir.join("core/node");
        let mut srcs = vec![
            node_dir.join("node.cpp"),
            node_dir.join("events.cpp"),
            node_dir.join("flatten.cpp"),
            node_dir.join("style.cpp"),
            node_dir.join("animation.cpp"),
            node_dir.join("layout.cpp"),
            node_dir.join("paint_order.cpp"),
            runtime_dir.join("core/window.cpp"),
            runtime_dir.join("render/gl_renderer.cpp"),
            runtime_dir.join("core/compositor.cpp"),
            runtime_dir.join("renderers/renderer.cpp"),
            runtime_dir.join("renderers/flash/flash.cpp"),
            runtime_dir.join("renderers/forge/forge.cpp"),
            runtime_dir.join("renderers/forge/damage.cpp"),
            runtime_dir.join("renderers/forge/tile_pool.cpp"),
            runtime_dir.join("renderers/forge/scroll_shift.cpp"),
            runtime_dir.join("renderers/forge/mover_layer.cpp"),
        ];
        // Unused renderer backend: the dispatch in window.cpp is
        // compile-time (activeRenderMode), so forge.cpp is dead weight
        // unless chosen. damage.cpp serves both backends (flash damage
        // tracking) and always stays.
        if has("MORPH_RENDERER_FORGE") {
            srcs.retain(|p| !p.ends_with("flash/flash.cpp"));
        } else {
            srcs.retain(|p| {
                !p.ends_with("forge/forge.cpp")
                    && !p.ends_with("forge/tile_pool.cpp")
                    && !p.ends_with("forge/scroll_shift.cpp")
                    && !p.ends_with("forge/mover_layer.cpp")
            });
        }
        // Reactive machinery only when something is reactive: the
        // template omits the pump calls, so these TUs would link
        // dead code otherwise.
        if has("MORPH_FEATURE_REACTIVITY") {
            srcs.push(runtime_dir.join("reactivity/effect.cpp"));
        }
        // sokol_gfx + the Morph gfx layer: compiled ONLY when the app's
        // graphics fallback chain selected a sokol backend
        // (MORPH_GFX_SOKOL). OpenGL-only builds ("opengl" / unset) never
        // see these paths, so no sokol code, symbols, or strings can
        // reach the binary — the trace-free guarantee. The whole-file
        // #ifdef guards inside each TU are belt-and-suspenders.
        if has("MORPH_GFX_SOKOL") {
            srcs.push(runtime_dir.join("gfx/sokol_impl.cpp"));
            srcs.push(runtime_dir.join("gfx/sokol_renderer.cpp"));
            // Platform glue: exactly one backend TU (compile-time
            // selected, whole-file guarded by its SOKOL_* define).
            if has("MORPH_GFX_SOKOL_VULKAN") {
                srcs.push(runtime_dir.join("gfx/glue_vulkan.cpp"));
            } else if has("MORPH_GFX_SOKOL_METAL") {
                srcs.push(runtime_dir.join("gfx/glue_metal.mm"));
            } else if has("MORPH_GFX_SOKOL_D3D11") {
                srcs.push(runtime_dir.join("gfx/glue_d3d11.cpp"));
            }
        }
        // <viewport> runtime (node + texture registry): only when the
        // app uses <viewport>. Same lean-binary rule as the other
        // feature TUs.
        if has("MORPH_FEATURE_VIEWPORT") {
            srcs.push(runtime_dir.join("viewport/viewport_texture.cpp"));
            srcs.push(runtime_dir.join("viewport/viewport_node.cpp"));
        }
        // Agent inspection bridge: only debug-profile app builds and
        // morph dev's devrt define MORPH_FEATURE_AGENT (never --release),
        // so release binaries carry no listener, socket, or strings.
        if has("MORPH_FEATURE_AGENT") {
            srcs.push(runtime_dir.join("agent/agent_bridge.cpp"));
            srcs.push(runtime_dir.join("agent/agent_semantic.cpp"));
        }
        // Task scheduler only for timers/async/fetch-driven resumes.
        if has("MORPH_FEATURE_TASKS") {
            srcs.push(runtime_dir.join("reactivity/task.cpp"));
        }
        // Frame scheduler only when the app schedules requestAnimationFrame
        // callbacks.
        if has("MORPH_FEATURE_ANIMATION_FRAME") {
            srcs.push(runtime_dir.join("core/animation_frame.cpp"));
        }
        // Fetch stack only when `fetch(` appears in the project.
        if has("MORPH_FEATURE_NET") {
            srcs.push(runtime_dir.join("net/net.cpp"));
        }
        // macOS dialogs use AppKit from an Objective-C++ translation unit.
        if is_macos() && has("MORPH_FEATURE_DIALOG") {
            srcs.push(runtime_dir.join("core/dialog_macos.mm"));
        }
        // macOS clipboard uses NSPasteboard from its own Objective-C++ TU.
        if is_macos() {
            srcs.push(runtime_dir.join("core/clipboard_macos.mm"));
        }
        // Only include sources that actually exist (some may be optional)
        srcs.retain(|p| p.exists());
        srcs
    }

    /// Optimization flag derived from the feature defines the caller
    /// already computed: apps with perf-sensitive content (animations,
    /// transforms, lists, forge rendering) get -O2, everything else -Os.
    /// Derived, never user-set — same rule as every MORPH_FEATURE_*.
    fn opt_flag(defines: &[String]) -> &'static str {
        let has = |flag: &str| defines.iter().any(|d| d == flag);
        if has("MORPH_FEATURE_ANIMATION")
            || has("MORPH_FEATURE_TRANSFORM")
            || has("MORPH_RENDERER_FORGE")
            || has("MORPH_FEATURE_LIST")
        {
            "-O2"
        } else {
            "-Oz"
        }
    }

    /// Compile `source_path` → `binary_path` (executable)
    pub fn compile(
        &self,
        source_path: &Path,
        binary_path: &Path,
        runtime_dir: &Path,
        defines: &[String],
        extra_sources: &[PathBuf],
    ) -> Result<()> {
        self.compile_with_options(
            source_path,
            binary_path,
            runtime_dir,
            defines,
            extra_sources,
            &BuildOptions::default(),
        )
    }

    /// Compile `source_path` → `binary_path` with static/wayland/native options.
    pub fn compile_with_options(
        &self,
        source_path: &Path,
        binary_path: &Path,
        runtime_dir: &Path,
        defines: &[String],
        extra_sources: &[PathBuf],
        opts: &BuildOptions,
    ) -> Result<()> {
        // Cross builds (MORPH_BUILD_TARGET): only Windows-from-Linux today.
        // They always link the self-built static archives and a static
        // runtime, so the .exe runs on a stock Windows machine with no
        // setup. Host pkg-config results never apply to a foreign target.
        let cross_windows = is_cross() && target_is_windows();
        if is_cross() && !cross_windows {
            anyhow::bail!(
                "cross-building for '{}' is not supported yet (only windows from a linux host, via LLVM-MinGW)",
                build_target()
            );
        }
        let mut owned_opts = opts.clone();
        if cross_windows {
            owned_opts.static_mode = true;
            owned_opts.wayland = false;
        }
        let opts = &owned_opts;

        let mut cmd = vec![self.gpp.clone()];
        if cross_windows {
            // Static stdlib without global -static: the -Wl,-Bdynamic
            // around the static archives would otherwise flip the
            // driver's implicit -lc++ back to the shared build (the .exe
            // then needs libc++.dll at runtime). -static-libstdc++ wins
            // against -Bdynamic; static unwind is appended at the end of
            // the link line below.
            cmd.push("-static-libstdc++".into());
        }
        cmd.extend(backend_defines(opts));
        // C++23: generated code uses std::println (<print>), which does not
        // exist in C++20 mode. pick_cpp already prefers g++-14 for this.
        cmd.push("-std=c++23".into());
        if opts.static_mode {
            let (opt, size_flags) = static_size_flags(&self.gpp);
            // Same per-app rule as dynamic links: static content ships
            // -Oz, perf content keeps -O2. The -s/-flto extras always apply.
            let opt = if opt.is_empty() { opt } else { Self::opt_flag(defines).to_string() };
            if !opt.is_empty() {
                cmd.push(opt);
            }
            cmd.extend(size_flags);
        } else {
            // Per-app optimization: static content pays nothing to be
            // made "faster". Animations, transforms, forge rendering,
            // and lists are where -O2's unrolling/inlining earn back
            // their bytes — everything else ships -Oz. LTO + ICF fold
            // duplicated template instantiations across TUs (slower
            // links accepted — size is the promise).
            cmd.push(Self::opt_flag(defines).into());
            cmd.push("-flto".into());
        }
        cmd.push("-ffunction-sections".into());
        cmd.push("-fdata-sections".into());
        // Exceptions only when the app needs them (fetch error paths,
        // regex guards, user try/catch): landing pads + .eh_frame cost
        // ~16KB static. -fno-rtti always: nothing in the runtime uses it.
        if !opts.exceptions {
            cmd.push("-fno-exceptions".into());
            cmd.push("-fno-asynchronous-unwind-tables".into());
        }
        cmd.push("-fno-rtti".into());
        cmd.push("-fmerge-constants".into());
        // Generated include roots FIRST: user `#include "morph/api.h"` must
        // resolve to the per-project generated header, which shadows the
        // runtime base header by include order (and re-includes the same
        // runtime subpaths explicitly, so it is a strict superset).
        for dir in &opts.include_dirs {
            cmd.push(format!("-I{}", dir.display()));
        }
        // The entry TU's own directory (`.morph/gen`) follows so quoted
        // includes placed next to the generated source still resolve.
        if let Some(out_dir) = source_path.parent() {
            cmd.push(format!("-I{}", out_dir.display()));
        }
        // Include runtime headers
        cmd.push(format!("-I{}", runtime_dir.display()));
        cmd.push(format!("-I{}", runtime_dir.join("include").display()));
        cmd.push(format!("-I{}", runtime_dir.join("vendor").display()));
        cmd.push(format!("-I{}", runtime_dir.join("renderers").display()));
        // Generated app source
        cmd.push(source_path.display().to_string());
        // Translated TypeScript fragments linked into the app
        for extra in extra_sources {
            cmd.push(extra.display().to_string());
        }
        // Runtime sources (feature-gated TUs drop out via defines)
        for s in self.runtime_sources_with_features(runtime_dir, defines) {
            cmd.push(s.display().to_string());
        }
        // Vendor C sources
        let vendor_glad = runtime_dir.join("vendor/glad/glad.c");
        let vendor_stb = runtime_dir.join("vendor/stb_image.c");
        if vendor_glad.exists() {
            cmd.push(vendor_glad.display().to_string());
        }
        if vendor_stb.exists() {
            cmd.push(vendor_stb.display().to_string());
        }
        // Output
        cmd.push("-o".into());
        cmd.push(binary_path.display().to_string());
        // GC dead code eliminated by the renderer backend dispatch.
        // (Linker ICF would fold identical template instantiations,
        // but the bundled ld predates it — LTO + GC carry the weight.)
        cmd.push(if target_is_macos() {
            "-Wl,-dead_strip".to_string()
        } else {
            "-Wl,--gc-sections".to_string()
        });
        // Size debugging: MORPH_LINK_MAP=<path> emits a GNU ld link map
        // for per-object attribution (see docs/future/tooling/lean-binaries.md).
        // Never on by default — the map itself costs link time.
        if let Ok(map_path) = std::env::var("MORPH_LINK_MAP") {
            if !map_path.is_empty() && !target_is_macos() && !cross_windows {
                cmd.push(format!("-Wl,-Map,{map_path}"));
            }
        }

        // Platform libs: static archives are bundled into the binary so the
        // app runs on a stock machine; only the universal base (GL,
        // X11/Cocoa/Win32, libc, libstdc++) stays dynamic.
        let mut archives: std::collections::HashMap<String, static_deps::DepInfo> =
            std::collections::HashMap::new();
        if opts.static_mode {
            archives = resolve_static_archives(&self.gpp, opts, self.silent, defines)?;
            let ft = archives.get("freetype");
            let hb = archives.get("harfbuzz");
            let glfw =
                archives.get("glfw").with_context(|| "static build is missing the GLFW archive")?;
            let mut static_libs = vec![glfw.archive.display().to_string()];
            if let Some(ft) = ft {
                static_libs.push(ft.archive.display().to_string());
                if !ft.self_built {
                    // Transitive static closure for the freetype static
                    // archive on Debian/Ubuntu.
                    static_libs.extend(
                        ["-lbz2", "-lz", "-lpng16", "-lbrotlidec", "-lbrotlicommon"]
                            .iter()
                            .map(ToString::to_string),
                    );
                }
            }
            if let Some(hb) = hb {
                static_libs.push(hb.archive.display().to_string());
            }
            let dynamic: Vec<String> = if target_is_macos() {
                vec![
                    "-framework",
                    "Cocoa",
                    "-framework",
                    "OpenGL",
                    "-framework",
                    "IOKit",
                    "-framework",
                    "CoreVideo",
                    "-lpthread",
                ]
            } else if target_is_windows() {
                vec![
                    "-lopengl32",
                    "-lgdi32",
                    "-lshell32",
                    "-luser32",
                    "-lcomdlg32",
                    "-lole32",
                    "-lsetupapi",
                    "-lws2_32",
                    "-lpthread",
                    "-lm",
                ]
            } else {
                let mut d = vec![
                    "-lGL",
                    "-lX11",
                    "-lXrandr",
                    "-lXinerama",
                    "-lXcursor",
                    "-lXi",
                    "-lrt",
                    "-lpthread",
                    "-ldl",
                    "-lm",
                ];
                if opts.wayland {
                    // GLFW Wayland backend: EGL + wayland-client/xkbcommon
                    // stay dynamic (they are system libs, like X11/GL).
                    d.splice(
                        1..1,
                        [
                            "-lwayland-client",
                            "-lwayland-cursor",
                            "-lwayland-egl",
                            "-lxkbcommon",
                            "-lEGL",
                        ],
                    );
                }
                d
            }
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<String>>();
            // sokol backend libs ride the dynamic side (system libs, like GL).
            let dynamic: Vec<String> =
                dynamic.into_iter().chain(sokol_link_libs(defines)).collect();
            if target_is_macos() {
                // ld64 has no -Bstatic; pass the archives directly.
                cmd.extend(static_libs);
                cmd.extend(dynamic);
            } else {
                cmd.push("-Wl,-Bstatic".into());
                cmd.extend(static_libs);
                cmd.push("-Wl,-Bdynamic".into());
                cmd.extend(dynamic);
            }
        } else if target_is_macos() {
            cmd.extend([
                "-framework".into(),
                "Cocoa".into(),
                "-framework".into(),
                "OpenGL".into(),
                "-framework".into(),
                "IOKit".into(),
                "-framework".into(),
                "CoreVideo".into(),
                "-lpthread".into(),
            ]);
            cmd.extend(sokol_link_libs(defines));
        } else if target_is_windows() {
            cmd.extend([
                "-lopengl32".into(),
                "-lgdi32".into(),
                "-lshell32".into(),
                "-luser32".into(),
                "-lcomdlg32".into(),
                "-lole32".into(),
                "-lws2_32".into(),
                "-lpthread".into(),
                "-lm".into(),
            ]);
            cmd.extend(sokol_link_libs(defines));
        } else {
            cmd.extend([
                "-lglfw".into(),
                "-lGL".into(),
                "-lX11".into(),
                "-lXrandr".into(),
                "-lXinerama".into(),
                "-lXcursor".into(),
                "-lXi".into(),
                "-lrt".into(),
                "-lpthread".into(),
                "-ldl".into(),
                "-lm".into(),
            ]);
            // The native clipboard backend talks to Wayland directly when
            // the project enables the Wayland window backend.
            if opts.wayland {
                cmd.push("-lwayland-client".into());
            }
            cmd.extend(sokol_link_libs(defines));
        }

        // Feature defines
        for d in defines {
            cmd.push(format!("-D{d}"));
        }

        // FreeType/HarfBuzz: self-built static prefixes contribute only their
        // include dir (the archive itself is already on the link line);
        // otherwise pkg-config as usual, with the same fallbacks as Python
        // (`-lfreetype` / `-lharfbuzz` + system include roots).
        // Self-built GLFW contributes its prefix include root (cross builds
        // have no system GLFW headers to fall back on).
        if archives.get("glfw").is_some_and(|d| d.self_built) {
            if let Some(dir) = archives.get("glfw").and_then(|d| d.include_dir.clone()) {
                cmd.push(format!("-I{}", dir.display()));
            }
        }
        let ft_self = archives.get("freetype").is_some_and(|d| d.self_built);
        let hb_self = archives.get("harfbuzz").is_some_and(|d| d.self_built);
        if ft_self {
            if let Some(dir) = archives.get("freetype").and_then(|d| d.include_dir.clone()) {
                cmd.push(format!("-I{}", dir.display()));
            }
        } else {
            let have_cflags =
                !cross_windows && append_pkg_config(&mut cmd, "freetype2", "--cflags");
            if !opts.static_mode {
                if !append_pkg_config(&mut cmd, "freetype2", "--libs") {
                    cmd.push("-lfreetype".into());
                }
                if !have_cflags {
                    cmd.extend(system_include_dirs().iter().map(|d| format!("-I{d}/freetype2")));
                }
            } else if !have_cflags {
                cmd.extend(system_include_dirs().iter().map(|d| format!("-I{d}/freetype2")));
            }
        }
        if hb_self {
            if let Some(dir) = archives.get("harfbuzz").and_then(|d| d.include_dir.clone()) {
                cmd.push(format!("-I{}", dir.display()));
            }
        } else {
            let have_cflags =
                !cross_windows && append_pkg_config(&mut cmd, "harfbuzz", "--cflags");
            // HarfBuzz links only when the app shapes complex content
            // (MORPH_FEATURE_HARFBUZZ) — otherwise neither the lib nor
            // its headers ride along, so the dep need not be installed.
            if defines.iter().any(|d| d == "MORPH_FEATURE_HARFBUZZ") {
                if !opts.static_mode {
                    if !append_pkg_config(&mut cmd, "harfbuzz", "--libs") {
                        cmd.push("-lharfbuzz".into());
                    }
                    if !have_cflags {
                        cmd.extend(system_include_dirs().iter().map(|d| format!("-I{d}/harfbuzz")));
                    }
                } else if !have_cflags {
                    // Static system archive: the archive is already on the link
                    // line, only the headers still need a fallback path.
                    cmd.extend(system_include_dirs().iter().map(|d| format!("-I{d}/harfbuzz")));
                }
            }
        }

        // User native build options (external includes/libs/cflags).
        for d in &opts.native.include_dirs {
            if !d.is_empty() {
                cmd.push("-I".to_string());
                cmd.push(d.clone());
            }
        }
        for d in &opts.native.library_dirs {
            if !d.is_empty() {
                cmd.push("-L".to_string());
                cmd.push(d.clone());
            }
        }
        for lib in &opts.native.libraries {
            if !lib.is_empty() {
                cmd.push(format!("-l{lib}"));
            }
        }
        cmd.extend(opts.native.cflags.iter().cloned());
        cmd.extend(opts.native.ldflags.iter().cloned());

        if cross_windows {
            // Trailing static unwind: libc++abi's implicit -lunwind lands
            // after our -Bdynamic segment and would import libunwind.dll;
            // an explicit static archive here satisfies it first.
            cmd.push("-Wl,-Bstatic".into());
            cmd.push("-lunwind".into());
            cmd.push("-Wl,-Bdynamic".into());
        }

        if !self.silent {
            println!("  $ {}", cmd.join(" "));
        }

        let status = std::process::Command::new(&cmd[0])
            .args(&cmd[1..])
            .status()
            .with_context(|| format!("failed to execute compiler: {}", cmd[0]))?;

        if !status.success() {
            anyhow::bail!("compilation failed with status: {status}");
        }
        // Strip symbols: a release binary ships no symtab (tens of KB on
        // small apps). Debug info was never emitted (no -g), so this only
        // drops the symbol table + unneeded symbols, never debug data.
        // MORPH_NO_STRIP=1 keeps symbols (size attribution via nm).
        if std::env::var("MORPH_NO_STRIP").is_ok() {
            return Ok(());
        }
        // Cross builds strip with the toolchain's llvm-strip (host `strip`
        // cannot read PE); when none sits next to the cross compiler the
        // binary keeps its symbols rather than failing the build.
        let strip_bin: Option<String> = if cross_windows {
            let gpp_path = Path::new(&self.gpp);
            match gpp_path.parent() {
                Some(dir) if !dir.as_os_str().is_empty() => {
                    let cand = dir.join("llvm-strip");
                    if cand.exists() {
                        Some(cand.display().to_string())
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            Some("strip".to_string())
        };
        let Some(strip_bin) = strip_bin else {
            if !self.silent {
                eprintln!("  ⚠ cross build: no llvm-strip next to {}; keeping symbols", self.gpp);
            }
            return Ok(());
        };
        let strip_status = std::process::Command::new(&strip_bin)
            .args(if target_is_macos() { vec!["-u", "-r"] } else { vec!["--strip-unneeded"] })
            .arg(binary_path)
            .status()
            .with_context(|| format!("failed to execute strip ({strip_bin})"))?;
        if !strip_status.success() {
            anyhow::bail!("strip failed with status: {strip_status}");
        }
        Ok(())
    }
}

pub fn build_project(project_dir: &Path) -> Result<()> {
    println!("  Building project at {}", project_dir.display());
    println!("  Using compiler: {}", detect_compiler());
    Ok(())
}

pub fn check_system() -> Result<Vec<(&'static str, bool, String)>> {
    let checks = vec![
        ("g++", which("g++"), get_version("g++", "--version")),
        ("clang++", which("clang++"), get_version("clang++", "--version")),
        ("cmake", which("cmake"), get_version("cmake", "--version")),
        ("pkg-config", which("pkg-config"), get_version("pkg-config", "--version")),
    ];
    Ok(checks)
}

fn get_version(bin: &str, arg: &str) -> String {
    std::process::Command::new(bin)
        .arg(arg)
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(ToString::to_string))
        .unwrap_or_default()
}

/// `pkg-config --cflags/--libs` for one package; appends on success.
/// Returns true when pkg-config knew the package.
fn append_pkg_config(cmd: &mut Vec<String>, pkg: &str, flag: &str) -> bool {
    let out = std::process::Command::new("pkg-config").args([flag, pkg]).output();
    match out {
        Ok(o) if o.status.success() => {
            if let Ok(s) = String::from_utf8(o.stdout) {
                for f in s.split_whitespace() {
                    cmd.push(f.to_string());
                }
            }
            true
        }
        _ => false,
    }
}

/// OS-appropriate fallback include roots when pkg-config is missing.
fn system_include_dirs() -> Vec<&'static str> {
    if is_macos() {
        vec!["/opt/homebrew/include", "/usr/local/include"]
    } else if is_windows() {
        vec![]
    } else {
        vec!["/usr/include"]
    }
}

/// Size flags for `--static` builds: `-Os -s` (+ `-flto` unless clang),
/// overridable wholesale via `MORPH_STATIC_CFLAGS`. Returns (opt, extras).
fn static_size_flags(gpp: &str) -> (String, Vec<String>) {
    if let Ok(override_flags) = std::env::var("MORPH_STATIC_CFLAGS") {
        let extras: Vec<String> = override_flags.split_whitespace().map(str::to_string).collect();
        return (String::new(), extras);
    }
    let mut extras = vec!["-s".to_string()];
    if !gpp.contains("clang") {
        extras.insert(0, "-flto".to_string());
    }
    ("-Os".to_string(), extras)
}

/// Locate (or build from source) the static archives for a `--static` build.
/// Order matters: freetype resolves before harfbuzz, because a self-built
/// freetype is what harfbuzz links its shape engine against.
fn resolve_static_archives(
    gpp: &str,
    opts: &BuildOptions,
    silent: bool,
    defines: &[String],
) -> Result<std::collections::HashMap<String, static_deps::DepInfo>> {
    let mut deps = static_deps::StaticDeps::new(gpp, opts.wayland);
    if silent {
        deps = deps.silent();
    }
    let mut info = std::collections::HashMap::new();
    // Cross builds never reuse host archives (wrong object format): the
    // source builds below run under the cross compiler instead.
    let cross = is_cross();
    resolve_one(&mut info, &mut deps, "glfw", cross)?;
    // Default: build the trimmed freetype ourselves (smallest result).
    // system_freetype prefers the system archive instead.
    resolve_one(&mut info, &mut deps, "freetype", cross || !opts.system_freetype)?;
    // HarfBuzz only when the app shapes complex content (emoji, complex
    // scripts, dynamic text, inputs) — otherwise the whole meson build
    // (35MB source) is skipped. Text shaping falls back to FreeType.
    if defines.iter().any(|d| d == "MORPH_FEATURE_HARFBUZZ") {
        resolve_one(&mut info, &mut deps, "harfbuzz", cross)?;
    } else if !silent {
        eprintln!("  skipping harfbuzz static build (no shaping content detected)");
    }
    Ok(info)
}

fn resolve_one(
    info: &mut std::collections::HashMap<String, static_deps::DepInfo>,
    deps: &mut static_deps::StaticDeps,
    key: &str,
    force_build: bool,
) -> Result<()> {
    let names: &[&str] = match key {
        "glfw" => &["libglfw3.a", "libglfw.a"],
        "harfbuzz" => &["libharfbuzz.a"],
        _ => &["libfreetype.a"],
    };
    if !force_build {
        if let Some(found) = find_static_archive(names, &deps_gpp(deps)) {
            info.insert(
                key.to_string(),
                static_deps::DepInfo { archive: found, self_built: false, include_dir: None },
            );
            return Ok(());
        }
    }
    if std::env::var("MORPH_NO_BUILD_DEPS").is_ok() {
        anyhow::bail!(
            "Static build needs a static archive for {} ({}). Install it \
             (e.g. libglfw3-dev, libharfbuzz-dev) or build it and point \
             MORPH_STATIC_LIBDIRS at its directory.",
            key,
            names.join(" / ")
        );
    }
    match deps.build(key) {
        Ok(built) => {
            info.insert(key.to_string(), built);
            Ok(())
        }
        Err(e) => {
            // Fall back to a system archive if the source build failed.
            if let Some(fallback) = find_static_archive(names, &deps_gpp(deps)) {
                eprintln!(
                    "  ⚠ Could not build {} from source ({}) — falling back to {} \
                     (bigger binary, fewer size optimizations).",
                    key,
                    e,
                    fallback.display()
                );
                info.insert(
                    key.to_string(),
                    static_deps::DepInfo {
                        archive: fallback,
                        self_built: false,
                        include_dir: None,
                    },
                );
                return Ok(());
            }
            Err(e)
        }
    }
}

fn static_lib_dirs(gpp: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(env) = std::env::var("MORPH_STATIC_LIBDIRS") {
        dirs.extend(std::env::split_paths(&env));
    }
    if is_macos() {
        dirs.extend(["/opt/homebrew/lib", "/usr/local/lib", "/usr/lib"].iter().map(PathBuf::from));
    } else if is_windows() {
        // MinGW static archives live alongside the compiler install.
        if let Some(exe) = path_which(gpp) {
            if let Some(base) = exe
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
            {
                dirs.push(base.join("lib"));
                dirs.push(base.join("x86_64-w64-mingw32").join("lib"));
            }
        }
        for cand in ["/mingw64/lib", "/mingw32/lib"] {
            let p = PathBuf::from(cand);
            if p.is_dir() {
                dirs.push(p);
            }
        }
    } else {
        dirs.extend(
            [
                "/usr/lib/x86_64-linux-gnu",
                "/usr/lib/aarch64-linux-gnu",
                "/usr/lib/arm-linux-gnueabihf",
                "/usr/local/lib",
                "/usr/lib",
            ]
            .iter()
            .map(PathBuf::from),
        );
    }
    dirs
}

fn deps_gpp(deps: &static_deps::StaticDeps) -> String {
    deps.compiler().to_string()
}

fn find_static_archive(names: &[&str], gpp: &str) -> Option<PathBuf> {
    for d in static_lib_dirs(gpp) {
        for n in names {
            let p = d.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn path_which(bin: &str) -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join(bin);
            if cand.is_file() {
                return Some(cand);
            }
            if is_windows() {
                let exe = dir.join(format!("{bin}.exe"));
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// `MORPH_STATIC_CFLAGS` is process-global; keep env-touching tests
    /// from observing a value another test set concurrently.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn opt_flag_picks_size_by_default_and_speed_for_perf_features() {
        assert_eq!(Compiler::opt_flag(&[]), "-Oz");
        assert_eq!(Compiler::opt_flag(&["MORPH_FEATURE_TEXT".to_string()]), "-Oz");
        for flag in [
            "MORPH_FEATURE_ANIMATION",
            "MORPH_FEATURE_TRANSFORM",
            "MORPH_RENDERER_FORGE",
            "MORPH_FEATURE_LIST",
        ] {
            assert_eq!(Compiler::opt_flag(&[flag.to_string()]), "-O2", "{flag}");
        }
    }

    #[test]
    fn static_flags_default_to_os_and_strip() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (opt, extras) = static_size_flags("g++");
        assert_eq!(opt, "-Os");
        assert!(extras.contains(&"-s".to_string()));
        assert!(extras.contains(&"-flto".to_string()));
    }

    #[test]
    fn static_flags_skip_lto_under_clang() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (opt, extras) = static_size_flags("clang++");
        assert_eq!(opt, "-Os");
        assert!(!extras.contains(&"-flto".to_string()));
    }

    #[test]
    fn static_flags_env_override_replaces_all() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("MORPH_STATIC_CFLAGS", "-Oz -g0");
        let (opt, extras) = static_size_flags("g++");
        std::env::remove_var("MORPH_STATIC_CFLAGS");
        assert!(opt.is_empty());
        assert_eq!(extras, vec!["-Oz".to_string(), "-g0".to_string()]);
    }

    #[test]
    fn build_options_default_to_dynamic() {
        let opts = BuildOptions::default();
        assert!(!opts.static_mode);
        assert!(!opts.wayland);
        assert!(!opts.system_freetype);
    }

    #[test]
    fn sokol_sources_and_libs_only_when_define_present() {
        // OpenGL-only builds: no sokol libs, ever.
        assert!(sokol_link_libs(&[]).is_empty());
        assert!(sokol_link_libs(&["MORPH_FEATURE_TEXT".to_string()]).is_empty());
        // Vulkan chain: the loader lib joins (on every platform sokol
        // supports it — linux/windows; the helper is OS-gated for the
        // other backends, so only assert the vulkan lib here when built
        // on a vulkan host).
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let libs = sokol_link_libs(&[
                "MORPH_GFX_SOKOL".to_string(),
                "MORPH_GFX_SOKOL_VULKAN".to_string(),
            ]);
            assert_eq!(libs, vec!["-lvulkan".to_string()]);
        }

        // Source gating over a synthetic runtime tree: the gfx TUs appear
        // iff MORPH_GFX_SOKOL is in the define set.
        let root = std::env::temp_dir()
            .join(format!("morph_sokol_gate_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for f in [
            "core/node/node.cpp",
            "core/node/events.cpp",
            "core/node/flatten.cpp",
            "core/node/style.cpp",
            "core/node/animation.cpp",
            "core/node/layout.cpp",
            "core/node/paint_order.cpp",
            "core/window.cpp",
            "render/gl_renderer.cpp",
            "core/compositor.cpp",
            "renderers/renderer.cpp",
            "renderers/flash/flash.cpp",
            "gfx/sokol_impl.cpp",
            "gfx/sokol_renderer.cpp",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let c = Compiler::new(None);
        let plain = c.runtime_sources_with_features(&root, &[]);
        assert!(plain.iter().all(|p| !p.to_string_lossy().contains("gfx/")), "{plain:?}");
        let sokol =
            c.runtime_sources_with_features(&root, &["MORPH_GFX_SOKOL".to_string()]);
        assert!(sokol.iter().any(|p| p.ends_with("gfx/sokol_impl.cpp")), "{sokol:?}");
        assert!(
            sokol.iter().any(|p| p.ends_with("gfx/sokol_renderer.cpp")),
            "{sokol:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn x11_only_defines_backend_guard() {
        // Both dynamic and static X11-only builds must force GLFW's X11
        // backend; otherwise a Wayland session auto-selects Wayland and
        // loads libdecor/GTK into an app that declared "X11 only".
        let dynamic_x11 = BuildOptions::default();
        assert_eq!(backend_defines(&dynamic_x11), vec!["-DMORPH_GLFW_X11_ONLY"]);

        let static_x11 = BuildOptions { static_mode: true, ..BuildOptions::default() };
        assert_eq!(backend_defines(&static_x11), vec!["-DMORPH_GLFW_X11_ONLY"]);

        let with_wayland = BuildOptions { wayland: true, ..BuildOptions::default() };
        assert_eq!(backend_defines(&with_wayland), Vec::<String>::new());
    }
}
