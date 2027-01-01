# Bench app

A startup/UI benchmark app matching the Tauri and Electron reference: an
800×600 window titled **Bench app**, a click counter, and a first-frame signal
written to `BENCH_OUT`.

It is a Morph app, so the shipped artifact is one native binary — no webview,
Chromium, or Node runtime. The timestamp write is a small C++ helper imported
directly into `App.mx` (`src/ready.cpp`).

## Behavior

- Shows `Clicks: 0` and an **Add one** button; each click increments the count.
- On the second native frame (after the first frame is presented), writes the
  current Unix epoch milliseconds to the path in `BENCH_OUT`.
- Does nothing when `BENCH_OUT` is unset, just like the reference apps.

## Build and run

From this directory:

```bash
../../target/debug/morph build --release --no-upx
BENCH_OUT=/tmp/bench-ready.txt ./.morph/bin/release/bench
```

`morph run` also works; the environment variable is inherited by the app:

```bash
BENCH_OUT=/tmp/bench-ready.txt ../../target/debug/morph run
```

The benchmark harness reads the timestamp from `BENCH_OUT` and compares it
with its process start time to measure time to first frame.

## Self-contained build and footprint

```bash
../../target/debug/morph build --release --static --no-upx
stat -c%s .morph/bin/release/bench
cp .morph/bin/release/bench /tmp/bench-upx && upx --lzma /tmp/bench-upx
```

Measured on this Linux x86-64 host (X11 + Mesa, 2026-11-26):

| Measurement | Value |
|---|---|
| Static binary (raw) | 874,624 bytes (854 KiB) |
| UPX `--lzma` installer payload | 335,752 bytes (328 KiB) |
| Resident set while running (RSS) | ~83.6 MB |
| Proportional set while running (PSS) | ~44.8 MB |
| Peak RSS | ~83.7 MB |

RSS includes shared X11/OpenGL driver pages; PSS is the closer estimate of
memory attributable to this app. Sample a running instance with:

```bash
awk '/^VmRSS:|^VmHWM:|^VmSize:/{print}' /proc/<pid>/status
awk '/^Pss:/{print}' /proc/<pid>/smaps_rollup
```
