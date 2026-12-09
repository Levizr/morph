"""Runtime test for TypeScript enums (Part 5B).

The fixture builds with ``morph build --self-test`` and runs headlessly. It
covers:

* numeric enums with auto-increment, unary, arithmetic, shift, and bitwise
  initializers;
* string enums and prior-member references;
* ``const enum`` lowering exactly like a regular enum;
* enum annotations on values and parameters;
* cross-file imports and barrel re-exports;
* enum member access inside JSX text and event handlers.

Run:  pytest tests/translate/test_enums.py -q
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE = REPO_ROOT / "tests" / "runtime" / "conformance" / "pass-enums"
MORPH_BIN = REPO_ROOT / "target" / "debug" / "morph"


def _find_morph_bin() -> Path:
    if MORPH_BIN.exists():
        return MORPH_BIN
    found = shutil.which("morph")
    assert found, "morph binary not found, run `cargo build --bin morph` first"
    return Path(found)


def test_enums_subset(tmp_path: Path) -> None:
    if not shutil.which("g++-14") and not shutil.which("g++"):
        pytest.skip("g++ not found")
    project = tmp_path / "enums-subset"
    shutil.copytree(FIXTURE, project, ignore=shutil.ignore_patterns(".morph"))
    morph = str(_find_morph_bin())

    check = subprocess.run(
        [morph, "check"], cwd=project, capture_output=True, text=True, timeout=120
    )
    assert check.returncode == 0, check.stdout + check.stderr

    build = subprocess.run(
        [morph, "build", "--no-upx", "--self-test"],
        cwd=project,
        capture_output=True,
        text=True,
        timeout=600,
    )
    assert build.returncode == 0, build.stdout + build.stderr

    binary = project / ".morph" / "bin" / "release" / "pass-enums"
    assert binary.exists(), f"missing build output: {binary}"
    run = subprocess.run(
        [str(binary), "--morph-self-test"],
        cwd=project,
        capture_output=True,
        text=True,
        timeout=60,
        env=os.environ,
    )
    assert run.returncode == 0, run.stderr + run.stdout
    assert "0 failures" in run.stdout, run.stdout

    lines = run.stdout.splitlines()
    for expected in [
        "enum-num 0 1 2 -2 9",
        "enum-string warm cool warm cool!",
        "enum-cross 20 40 40 15",
        "enum-const 1 1",
        "enum-annotated 2 warm",
    ]:
        assert expected in lines, f"missing {expected!r} in:\n{run.stdout}"

    generated = (project / ".morph" / "gen" / "src" / "app.cpp").read_text()
    # Enum declarations emit no C++ type or runtime object; every use is
    # the member's JavaScript value.
    assert "enum class Local" not in generated
    assert "Local.Two" not in generated
    assert "Tone.Cool" not in generated
    assert "morph::str(2)" in generated
    assert 'morph::str("cool")' in generated
    # Cross-file values inline at the use site, while the function that
    # returns an enum keeps its numeric C++ return type.
    assert "std::println(\"{} {} {} {} {}\", \"enum-cross\", 20, 40, " in generated
    assert "namespace app {namespace colors {int64_t darkShade()" in generated
