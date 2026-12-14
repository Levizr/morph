"""Runtime test for the Object/Array statics subset (Part 4D).

The fixture builds with ``morph build --self-test`` and runs headlessly. It
covers:

* ``Object.assign`` with object, array, and ``JSON.parse`` sources, target
  identity, and module-scope results;
* ``Object.fromEntries`` from arrays, ``Map``, and ``Set`` sources;
* ``Object.hasOwn`` over objects, arrays, and ``JsValue`` receivers;
* ``Array.from`` from arrays, strings (code points), array-likes, ``Map``,
  ``Set``, and ``JsValue`` sources;
* ``Array.of`` values, nested array values, and module-scope results;
* own-property key order (indices ascending, then insertion order);
* array holes: length, reads, hole-aware methods, and ``for...in`` enumeration;
* dot access on module-scope statics results (type inference at use sites).

Run:  pytest tests/translate/test_object_array_statics.py -q
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE = REPO_ROOT / "tests" / "runtime" / "conformance" / "pass-object-array-statics"
MORPH_BIN = REPO_ROOT / "target" / "debug" / "morph"


def _find_morph_bin() -> Path:
    if MORPH_BIN.exists():
        return MORPH_BIN
    found = shutil.which("morph")
    assert found, "morph binary not found, run `cargo build --bin morph` first"
    return Path(found)


def test_object_array_statics_subset(tmp_path: Path) -> None:
    if not shutil.which("g++-14") and not shutil.which("g++"):
        pytest.skip("g++ not found")
    project = tmp_path / "object-array-statics-subset"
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

    binary = project / ".morph" / "bin" / "release" / "pass-object-array-statics"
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
        "assign 1 3 2",
        "assign-target 2 2 1",
        "assign-array p q",
        "assign-value 9",
        "entries 1 2",
        "entries-map 3",
        "entries-set s",
        "hasOwn true false true true true",
        "from-array 3 3",
        "from-string 3 😀",
        "from-object 2 b",
        "from-set 2 4,5",
        "from-map 1 m 3",
        "from-value 2 y",
        "of 3 1 two true",
        "of-nested 1 2 2",
        "key-order 1,2,b,a",
        "holes 3 true 2,,6",
        "holes-keys 0,2 true 02",
        "module 1 2 3 4 2 y",
    ]:
        assert expected in lines, f"missing {expected!r} in:\n{run.stdout}"
