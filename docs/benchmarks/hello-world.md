# Morph vs Qt vs Tauri vs Electron — Hello World Benchmark

Date: 2026-12-18  
Host: Intel Core i5-2320 (4 cores / 4 threads, 3.0 GHz base), 7.6 GiB RAM, Intel HD Graphics 2000 (SNB GT1), Mesa 26.0.8, Ubuntu Linux 7.0.0-43-generic x86_64, X11 session via Xwayland (`DISPLAY=:0`, `XDG_SESSION_TYPE=wayland`).

## What was benchmarked

Same visual app for every framework:

- Window: `800x600`, title `Hello`
- Content: only `hello world` (`<h1>hello world</h1>` equivalent)
- Ready signal: app writes Unix epoch milliseconds to `BENCH_OUT` when the first frame is ready

Framework/tool versions:

- Morph: `morphc 0.5.1` (globally installed), C++ runtime cache `~/.morph/cache/runtimes/cpp/v0.5.0`
- Qt: Qt 6.10.2 (`qmake6`/Qt6 Widgets)
- Tauri: Tauri 2.13.1 (`cargo 1.99.0`, `rustc 1.99.0`)
- Electron: Electron 45.8.1, Node v22.22.1
- UPX: `upx 4.2.4` (`--lzma`)

## Build / variant notes

- **Morph optimized**: normal `morph build` (release-style).  
- **Morph no-opt**: built with a `MORPH_CXX` compiler wrapper that strips `-O0..-O3/-Os/-Oz/-flto` and appends `-O0`.
- **Morph static**: `morph build --static` (bundles GLFW/FreeType/HarfBuzz into the binary; still dynamically links baseline desktop/system libs such as X11/libc/libm/libstdc++/libgcc_s).
- **Morph dynamic**: default dynamic link; needs app-specific shared libs (GLFW/FreeType/Brotli/PNG/BZip2 etc.) in addition to baseline OS libs.
- **Qt optimized**: CMake `Release` (`-O3 -DNDEBUG`).
- **Qt no-opt**: CMake `Debug` (`-g`, no optimization flag).
- **Tauri optimized**: `cargo build --release` with `panic=abort`, `lto=true`, `codegen-units=1`, `strip=true`.
- **Tauri no-opt**: `cargo build` (dev profile, debuginfo).
- **Electron**: no app-level optimization flag (ships prebuilt Chromium/Node runtime). "No-opt/opt" does not apply the same way; UPX was applied only to the main `electron` executable in a copied runtime.
- **UPX**: applied where possible (`upx --lzma`). UPX-compressed ELF executables appear as `statically linked` to `file`/`ldd` because UPX wraps them; the original app binary still has its normal dynamic dependencies before packing.

## "Real standalone size" (what matters on a fresh OS)

Rule used for "standalone size": **do not count dynamic libraries that a fresh OS already has by default** (e.g. X11, libc, libm, libstdc++, libgcc_s). Count app/runtime dependencies that are not a fresh-OS baseline.

| App | Real standalone / app-shipped size | Why |
|---|---:|---|
| **Morph static (opt, no UPX)** | **454,880 B** (single binary) | Real standalone single binary. Bundles Morph app-specific deps (GLFW/FreeType/HarfBuzz etc.). Remaining dynamic deps are baseline OS libs (`libX11`, `libxcb`, `libXau`, `libXdmcp`, `libc`, `libm`, `libstdc++`, `libgcc_s`, ld-linux). |
| Morph static (opt, UPX) | 183,900 B (single binary) | Same standalone story, UPX-compressed. |
| Morph static (no-opt, no UPX) | 850,256 B (single binary) | Standalone single binary, debug/unoptimized build. |
| Morph static (no-opt, UPX) | 228,176 B (single binary) | UPX-compressed no-opt static binary. |
| Morph dynamic (opt, no UPX) | 170,192 B exe + ~1.69 MB extra non-baseline libs = ~1.86 MB | **Dynamic is misleading for "single file" size**: it still needs app-specific shared libs not counted as OS baseline (e.g. `libglfw`, `libfreetype`, `libpng`, `libbrotli*`, `libbz2`). |
| Morph dynamic (no-opt, no UPX) | 555,248 B exe + ~1.69 MB extra non-baseline libs = ~2.23 MB | Same extra runtime deps as dynamic opt. |
| Qt Release (opt, no UPX) | 32,152 B exe + ~67.7 MB non-baseline Qt/runtime libs (ldd closure) = ~67.8 MB+ | Tiny executable, but requires Qt6 runtime/libs not present by default for a Qt app (`QtWidgets/Gui/Core/DBus`, ICU, fontconfig/harfbuzz stack etc.). Real deployment is much larger than the exe. |
| Qt Debug (no-opt, no UPX) | 792,816 B exe + ~67.7 MB non-baseline Qt/runtime libs = ~68.5 MB+ | Same Qt runtime requirement; debug exe is larger. |
| Tauri release (opt, no UPX) | 5,733,600 B exe + ~205.4 MB non-baseline WebKitGTK/GNOME runtime libs (ldd closure) = ~210.9 MB+ | Single app binary, but it depends on WebKitGTK/GTK/soup/javascriptcore and related runtime stack. Not a standalone bundled runtime like Electron. |
| Tauri debug (no-opt, no UPX) | 200,133,880 B exe + ~205.4 MB non-baseline runtime libs = ~396 MB+ | Debug binary is huge due to symbols/debug info; still needs WebKitGTK runtime. |
| Electron unpacked (opt/default, no UPX) | 287,844,091 B runtime folder + 1,581 B app = ~274.5 MB total | **Not a single binary**. This is the Electron runtime folder (`dist`) plus app files. Main `electron` executable alone is 235,658,568 B. |
| Electron unpacked (main exe UPX) | 123,075,715 B runtime folder copy + 1,581 B app = ~117.4 MB total | Main executable compressed with UPX (70,890,192 B); other runtime files unchanged. Still not a single binary. |

Notes on the "extra non-baseline libs" estimates:
- Computed from `ldd` closure, excluding obvious baseline desktop/system libs (ld-linux/libc/libm/libstdc++/libgcc_s/libpthread/libdl/librt/X11/xcb/xau/xdmcp/Xext/Xi/Xfixes/Xrender/Xrandr/Xinerama/Xcursor/Xcomposite/Xdamage/Xxf86vm/Wayland/xkbcommon/GL/EGL/GLX/GLdispatch/drm/gbm/expat/ffi/zlib/selinux/mount/blkid/pcre2-8/libgmodule).
- This is a conservative classification for "fresh OS default"; real packaging may be slightly smaller or larger depending on distro image.
- Qt/Tauri can look smaller on a desktop that already has Qt/WebKitGTK installed, but those are app/framework runtimes, not fresh-OS baseline.

## Measured results (cold + warm startup, idle RAM/CPU)

Startup is wall-clock milliseconds from just before process spawn to the app's ready signal (`BENCH_OUT` timestamp).  

- **Cold start**: 5 runs. Before every run, mapped files used by the app (from a discovery launch) plus app/runtime directories were evicted from page cache with `posix_fadvise(POSIX_FADV_DONTNEED)`. No sudo used.
- **Warm start**: 15 runs after 2 warmup runs, normal page cache.
- **Idle RSS/PSS/CPU**: sampled after ready + settle period over process tree (`/proc`, RSS/PSS summed over tree, CPU% = delta utime+stime / window; 100% = one core). Idle measured with 10s settle, 5s window, 2 repeats (median reported).

| Variant | Link/style | Executable/file size | Cold start median (min–max) | Warm start median (min–max) | Idle RSS | Idle PSS | Idle CPU | PIDs |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| Morph dynamic (optimized, no UPX) | dynamic | 166.2 KB (170,192 B) | 1077.0 ms (1060.6–1102.6, n=5) | 115.4 ms (105.5–143.0, n=15) | 82.8 MB | 24.3 MB | 0.00% | 1 |
| Morph dynamic (optimized, UPX) | dynamic | 60.8 KB (62,280 B) | 1161.8 ms (1127.4–1192.8, n=5) | 117.1 ms (110.4–128.4, n=15) | 82.9 MB | 25.6 MB | 0.00% | 1 |
| Morph static (optimized, no UPX) | static | 444.2 KB (454,880 B) | 1024.7 ms (966.7–1177.4, n=5) | 112.0 ms (102.1–126.5, n=15) | 80.5 MB | 25.1 MB | 0.00% | 1 |
| Morph static (optimized, UPX) | static | 179.6 KB (183,900 B) | 1018.2 ms (1000.1–1071.5, n=5) | 124.8 ms (116.5–137.4, n=15) | 80.5 MB | 25.1 MB | 0.00% | 1 |
| Morph dynamic (no-opt, no UPX) | dynamic | 542.2 KB (555,248 B) | 1198.4 ms (1188.7–1258.5, n=5) | 112.3 ms (105.2–130.2, n=15) | 83.1 MB | 25.9 MB | 0.00% | 1 |
| Morph dynamic (no-opt, UPX) | dynamic | 101.2 KB (103,584 B) | 1189.4 ms (1179.4–1192.1, n=5) | 128.4 ms (112.0–142.8, n=15) | 83.3 MB | 26.0 MB | 0.00% | 1 |
| Morph static (no-opt, no UPX) | static | 830.3 KB (850,256 B) | 1062.7 ms (1049.0–1335.3, n=5) | 108.8 ms (101.6–130.3, n=15) | 80.8 MB | 25.5 MB | 0.00% | 1 |
| Morph static (no-opt, UPX) | static | 222.8 KB (228,176 B) | 1087.1 ms (1026.2–1118.8, n=5) | 132.9 ms (123.1–168.8, n=15) | 80.8 MB | 25.5 MB | 0.00% | 1 |
| Qt Release/optimized (no UPX) | dynamic | 31.4 KB (32,152 B) | 2026.0 ms (1976.2–2062.6, n=5) | 215.0 ms (209.2–220.1, n=15) | 77.8 MB | 42.5 MB | 0.00% | 1 |
| Qt Release/optimized (UPX) | dynamic | 15.5 KB (15,912 B) | 1992.2 ms (1987.4–2018.0, n=5) | 216.2 ms (210.2–218.2, n=15) | 76.9 MB | 42.0 MB | 0.00% | 1 |
| Qt Debug/no-opt (no UPX) | dynamic | 774.2 KB (792,816 B) | 1990.6 ms (1927.3–2032.9, n=5) | 215.9 ms (211.7–219.8, n=15) | 77.8 MB | 43.0 MB | 0.00% | 1 |
| Qt Debug/no-opt (UPX) | dynamic | 212.2 KB (217,252 B) | 2004.8 ms (1958.2–2028.7, n=5) | 217.0 ms (206.3–219.5, n=15) | 76.9 MB | 42.5 MB | 0.00% | 1 |
| Tauri release/optimized (no UPX) | dynamic | 5.47 MB (5,733,600 B) | 4645.1 ms (4524.2–4693.6, n=5) | 647.4 ms (638.5–659.8, n=15) | 423.5 MB | 169.6 MB | 0.20% | 6 |
| Tauri release/optimized (UPX) | dynamic | 1.14 MB (1,192,372 B) | 7612.3 ms (6922.9–7781.6, n=5) | 770.0 ms (752.1–782.1, n=15) | 424.8 MB | 170.7 MB | 0.10% | 6 |
| Tauri debug/no-opt (no UPX) | dynamic | 190.86 MB (200,133,880 B) | 7364.5 ms (7095.0–7780.6, n=5) | 656.8 ms (638.2–675.2, n=15) | 430.8 MB | 176.7 MB | 0.10% | 6 |
| Tauri debug/no-opt (UPX) | dynamic | 26.75 MB (28,054,624 B) | 7463.1 ms (7304.4–7716.4, n=5) | 871.4 ms (855.2–904.1, n=15) | 433.8 MB | 182.6 MB | 5.57%* | 6 |
| Electron unpacked (no UPX) | folder (not single binary) | 274.5 MB folder (235.7 MB main exe) | 8134.0 ms (7935.8–8476.4, n=5) | 516.6 ms (496.3–705.4, n=15) | 678.9 MB | 251.5 MB | 0.30% | 9 |
| Electron unpacked (main exe UPX) | folder (not single binary) | 117.4 MB folder (70.9 MB main exe UPX) | 18451.4 ms (18003.6–19572.9, n=5) | 16195.2 ms (16130.6–17069.3, n=15) | 1651.9 MB | 995.8 MB | 0.00% | 9 |

\*Tauri debug UPX idle CPU was noisy in this environment (2 runs: 0.20%, 10.94%; a separate check showed 0.0–3.8% with a transient `glycin-svg` loader spike). Treat as ~0% at idle with occasional desktop-helper noise, not steady-state app CPU.

## Static-link availability

| Framework | True standalone static single binary? | Status |
|---|---|---|
| Morph | Yes (practical) | `--static` produced a single binary. It still uses baseline OS libs (X11/libc/libm/libstdc++/libgcc_s), which is expected and allowed by the "fresh OS default libs don't count" rule. |
| Qt | Not produced | Static Qt libraries/toolchain were not installed in this environment. Qt builds are dynamically linked to Qt/system libs. |
| Tauri | Not produced | Tauri uses the system WebView (WebKitGTK) on Linux; fully static bundling is not the normal/supported model here. |
| Electron | No | Electron ships a Chromium/Node runtime folder; it cannot be a true single binary. |

## Cold/warm methodology details

- Cold startup used `posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED)` on files mapped by a discovery launch of each config, plus the app/runtime directories. This evicts file-backed page cache without root.
- The benchmark reports this as "cold-ish"/page-cache-cold. It is reproducible and useful, but not identical to a rebooted machine with empty disk cache.
- Warm startup was measured after 2 warmup launches with normal OS cache.
- Bench harness: `scripts/benchmark.py`; raw results: `results/benchmark_results.json`, `results/run_meta.json`.

## Caveats

- Startup signal points are framework-native but equivalent in intent (first-frame/ready): Morph double `requestAnimationFrame`, Qt `showEvent` + double `QTimer::singleShot(0)`, Tauri webview double `requestAnimationFrame` + Rust `invoke('bench_ready')`, Electron `did-finish-load` + renderer double `requestAnimationFrame`.
- All runs were on the same machine, but background desktop activity can affect numbers. A power cut/restart happened mid-session; final results were rerun afterward.
- CPU is old (Sandy Bridge i5-2320, iGPU). Absolute numbers are machine-specific; relative comparisons on this host are meaningful.
- Qt/Tauri/Electron sizes shown as "executable/file size" are not full delivery sizes; see the standalone-size section.
- Electron UPX is experimental for this use (main executable only). It started and signaled ready, but cold/warm startup and idle RSS/PSS were much worse than uncompressed Electron.
