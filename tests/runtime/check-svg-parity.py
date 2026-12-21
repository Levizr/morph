#!/usr/bin/env python3
"""SVG Phase-1 Chrome-look parity harness.

For every `*.svg` in `tests/runtime/parity/svg-corpus`:

1. Capture headless Chrome reference screenshots at 1x and 2x DPR into
   `tests/runtime/parity/svg-reference/<name>@1x.png` and `@2x.png`.
   References use `--disable-lcd-text` to match Morph's grayscale AA.
2. Convert the SVG to an inline `<svg>` Morph app in a temp dir, build it,
   launch it on the X display, and screenshot its client window (1x).
3. Compare the Morph shot against the Chrome 1x reference with ImageMagick
   RMSE. Fail when RMSE exceeds the case tolerance (default 0.035).

Known intentional differences live in `svg-divergences.md`; a case with a
recorded divergence can carry a custom tolerance in `CASE_TOLERANCE` below.

Usage (from repo root, after `cargo build -p morphc`):

    python3 tests/runtime/check-svg-parity.py [name-filter ...]

Environment:
    MORPH_SVG_REFDIR  override reference directory (default repo path)
    MORPH_SVG_WORK    override temp work directory
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
MORPH = os.path.join(ROOT, "target", "debug", "morph")
CORPUS = os.path.join(ROOT, "tests", "runtime", "parity", "svg-corpus")
REFDIR = os.environ.get(
    "MORPH_SVG_REFDIR", os.path.join(ROOT, "tests", "runtime", "parity", "svg-reference")
)
CHROME = shutil.which("google-chrome") or shutil.which("chromium") or shutil.which("chromium-browser")

# Per-case normalized RMSE tolerance (0..1). Keep this tight: the corpus is
# the anti-aliasing/geometry contract, not a loose smoke test.
DEFAULT_TOLERANCE = 0.035
CASE_TOLERANCE = {
    # Known Phase-0 simplification: `<g opacity>` folds into per-shape
    # opacity, so overlapping children composite twice (see divergences).
    "opacity": 0.05,
    "strokes": 0.05,
    "arcs": 0.05,
}


def esc_attr(value: str) -> str:
    return (
        value.replace("&", "&amp;")
        .replace('"', "&quot;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
    )


def node_to_jsx(el: ET.Element, indent: int = 0) -> str:
    pad = "  " * indent
    tag = el.tag.split("}")[-1]
    attrs = []
    for k, v in el.attrib.items():
        if k == "xmlns" or k.startswith("{"):
            continue
        attrs.append(f'{k}="{esc_attr(v)}"')
    attr_str = (" " + " ".join(attrs)) if attrs else ""
    children = list(el)
    text = (el.text or "").strip()
    if not children and not text:
        return f"{pad}<{tag}{attr_str} />"
    lines = [f"{pad}<{tag}{attr_str}>"]
    if text:
        lines.append(f"{pad}  {text}")
    for child in children:
        lines.append(node_to_jsx(child, indent + 1))
    lines.append(f"{pad}</{tag}>")
    return "\n".join(lines)


def svg_size(path):
    root = ET.parse(path).getroot()
    def length(name, default):
        raw = root.attrib.get(name, "").strip()
        if raw.endswith("px"):
            raw = raw[:-2]
        try:
            return int(round(float(raw)))
        except ValueError:
            return default
    return length("width", 300), length("height", 150)


def run(cmd, **kwargs):
    return subprocess.run(cmd, capture_output=True, text=True, **kwargs)


def shoot_chrome(svg_path, out_path, w, h, dpr):
    if not CHROME:
        return False
    url = "file://" + os.path.abspath(svg_path)
    cmd = [
        CHROME,
        "--headless",
        "--disable-gpu",
        "--no-sandbox",
        "--hide-scrollbars",
        # Morph's SVG rasterizer is grayscale AA (no LCD subpixel text);
        # capture Chrome in the same mode so text pixels are comparable.
        "--disable-lcd-text",
        f"--force-device-scale-factor={dpr}",
        "--default-background-color=ffffffff",
        f"--window-size={w},{h}",
        f"--screenshot={out_path}",
        url,
    ]
    if dpr > 1:
        # Headless Chrome sizes the window in DIPs; the screenshot is w*dpr.
        cmd.append("--force-device-scale-factor=2")
    res = run(cmd, timeout=90)
    return os.path.exists(out_path) and res.returncode == 0


def make_morph_app(svg_path, work, name, w, h):
    app_dir = os.path.join(work, name)
    os.makedirs(os.path.join(app_dir, "src"), exist_ok=True)
    root = ET.parse(svg_path).getroot()
    jsx = node_to_jsx(root, 3)
    source = f"""import "./style.css"

export const windowConfig = {{ title: "SVG Parity {name}", width: {w}, height: {h} }}

export default function App() {{
  return (
    <body>
{jsx}
    </body>
  )
}}
"""
    with open(os.path.join(app_dir, "src", "App.mx"), "w") as f:
        f.write(source)
    with open(os.path.join(app_dir, "src", "style.css"), "w") as f:
        f.write("body { margin: 0px; padding: 0px; }\n")
    config = f"""{{"name":"{name}","entry":"src/App.mx","window":{{"width":{w},"height":{h},"title":"SVG Parity {name}"}},"dependencies":{{}},"cpp_sources":[]}}"""
    with open(os.path.join(app_dir, "morph.config.json"), "w") as f:
        f.write(config)
    return app_dir


def shoot_morph(app_dir, title, w, h, out_path):
    build = run([MORPH, "build", "--no-upx"], cwd=app_dir, timeout=600)
    if build.returncode != 0:
        sys.stderr.write(build.stdout[-2000:] + build.stderr[-2000:])
        raise RuntimeError(f"morph build failed for {app_dir}")
    bin_dir = os.path.join(app_dir, ".morph", "bin", "release")
    binary = None
    for entry in os.listdir(bin_dir):
        cand = os.path.join(bin_dir, entry)
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            binary = cand
            break
    if not binary:
        raise RuntimeError(f"no binary produced for {app_dir}")
    env = os.environ.copy()
    env.setdefault("DISPLAY", ":0")
    env.setdefault("MORPH_GLFW_X11", "1")
    proc = subprocess.Popen(
        ["setsid", binary], cwd=app_dir, env=env,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        wid = None
        deadline = time.time() + 20
        while time.time() < deadline and not wid:
            time.sleep(0.25)
            info = run(["xwininfo", "-root", "-tree"], env=env, timeout=10).stdout
            matches = []
            for line in info.splitlines():
                if f'"{title}"' in line and "mutter" not in line:
                    m = re.search(r"^\s*(0x[0-9a-f]+)", line)
                    if m:
                        matches.append(m.group(1))
            if matches:
                # Prefer the largest matching client window.
                best = None
                best_area = -1
                for cand in matches:
                    geo = run(["xwininfo", "-id", cand], env=env, timeout=10).stdout
                    m = re.search(r"Width:\s*(\d+).*?Height:\s*(\d+)", geo, re.S)
                    if m:
                        area = int(m.group(1)) * int(m.group(2))
                        if area > best_area:
                            best_area = area
                            best = cand
                wid = best
        if not wid:
            raise RuntimeError(f"window not found for {title}")
        time.sleep(0.4)
        shot = run(["import", "-window", wid, out_path], env=env, timeout=30)
        if shot.returncode != 0 or not os.path.exists(out_path):
            raise RuntimeError(f"import failed: {shot.stderr.strip()}")
    finally:
        try:
            os.killpg(os.getpgid(proc.pid), 9)
        except Exception:
            proc.kill()
        try:
            proc.wait(timeout=5)
        except Exception:
            pass


def rmse_normalized(a, b):
    # compare prints e.g. "1234.5 (0.01883)" on stderr; normalized value is
    # already in 0..1.
    res = run(["compare", "-metric", "RMSE", a, b, "null:"], timeout=60)
    text = (res.stderr or "") + (res.stdout or "")
    m = re.search(r"\(([0-9.eE+-]+)\)", text)
    if not m:
        raise RuntimeError(f"cannot parse compare output: {text!r}")
    return float(m.group(1))


def main():
    if not os.path.exists(MORPH):
        print(f"missing morph CLI at {MORPH}; run `cargo build -p morphc`", file=sys.stderr)
        return 2
    if not CHROME:
        print("[svg-parity] google-chrome not found; skipping real Chrome comparison")
        return 0
    if not os.environ.get("DISPLAY"):
        print("[svg-parity] DISPLAY not set; skipping Morph window capture")
        return 0
    filters = sys.argv[1:]
    os.makedirs(REFDIR, exist_ok=True)
    work = os.environ.get("MORPH_SVG_WORK") or tempfile.mkdtemp(prefix="morph-svg-parity-")
    os.makedirs(work, exist_ok=True)
    cases = sorted(f[:-4] for f in os.listdir(CORPUS) if f.endswith(".svg"))
    if filters:
        cases = [c for c in cases if any(f in c for f in filters)]
    if not cases:
        print("[svg-parity] no cases matched")
        return 2
    failures = []
    for name in cases:
        svg_path = os.path.join(CORPUS, name + ".svg")
        w, h = svg_size(svg_path)
        ref1 = os.path.join(REFDIR, f"{name}@1x.png")
        ref2 = os.path.join(REFDIR, f"{name}@2x.png")
        # Always refresh references so corpus edits cannot leave stale goldens.
        if not shoot_chrome(svg_path, ref1, w, h, 1):
            failures.append((name, "chrome 1x failed"))
            continue
        shoot_chrome(svg_path, ref2, w, h, 2)
        app_dir = make_morph_app(svg_path, work, name, w, h)
        actual = os.path.join(work, f"{name}.actual.png")
        try:
            shoot_morph(app_dir, f"SVG Parity {name}", w, h, actual)
        except Exception as exc:
            failures.append((name, str(exc)))
            print(f"[svg-parity] {name}: FAIL ({exc})")
            continue
        try:
            score = rmse_normalized(actual, ref1)
        except Exception as exc:
            failures.append((name, str(exc)))
            print(f"[svg-parity] {name}: FAIL ({exc})")
            continue
        tol = CASE_TOLERANCE.get(name, DEFAULT_TOLERANCE)
        status = "OK" if score <= tol else "FAIL"
        print(f"[svg-parity] {name}: RMSE={score:.4f} (tol {tol:.3f}) {status}")
        if status == "FAIL":
            failures.append((name, f"RMSE {score:.4f} > {tol:.3f}"))
            diffdir = os.path.join(work, "diffs")
            os.makedirs(diffdir, exist_ok=True)
            run(["compare", "-metric", "RMSE", actual, ref1,
                 os.path.join(diffdir, f"{name}.diff.png")])
            shutil.copy2(actual, os.path.join(diffdir, f"{name}.actual.png"))
            shutil.copy2(ref1, os.path.join(diffdir, f"{name}.chrome.png"))
    print(f"[svg-parity] {len(cases) - len(failures)}/{len(cases)} cases within tolerance")
    if failures:
        for name, why in failures:
            print(f"[svg-parity] FAILED {name}: {why}")
        print(f"[svg-parity] artifacts: {work}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
