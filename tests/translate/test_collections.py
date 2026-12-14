"""Runtime test for the native Map/Set subset (Part 4C).

The fixture builds with ``morph build --self-test`` and runs headlessly. It
covers:

* ``new Map()`` / ``new Set()`` from array literals, including duplicate
  keys/values and same-value-zero (``NaN``) keys;
* ``get``/``set``/``has``/``delete``/``clear``/``size``;
* chainable ``set``/``add`` returning the collection;
* ``keys``/``values``/``entries`` and direct ``for...of`` iteration;
* ``forEach`` with zero, one, and two callback parameters;
* aliases, reassignment, module-scope collections, and component consts.

Run:  pytest tests/translate/test_collections.py -q
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE = REPO_ROOT / "tests" / "runtime" / "conformance" / "pass-collections"
MORPH_BIN = REPO_ROOT / "target" / "debug" / "morph"


def _find_morph_bin() -> Path:
    if MORPH_BIN.exists():
        return MORPH_BIN
    found = shutil.which("morph")
    assert found, "morph binary not found, run `cargo build --bin morph` first"
    return Path(found)


def test_collections_subset(tmp_path: Path) -> None:
    if not shutil.which("g++-14") and not shutil.which("g++"):
        pytest.skip("g++ not found")
    project = tmp_path / "collections-subset"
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

    binary = project / ".morph" / "bin" / "release" / "pass-collections"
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
        "size 4 1 true true",
        "chain 3 4",
        "delete true 3 false false",
        "clear 0",
        "nan true nan",
        "object-key obj true",
        "set 4 true false",
        "set-chain true true",
        "set-delete true 3 false",
        "set-clear 0",
        "entries 2 20",
        "pair x 10",
        "pair y 20",
        "key x",
        "key y",
        "value 10",
        "value 20",
        "set-item 4",
        "set-item 5",
        "each x 10",
        "each y 20",
        "each-value 10",
        "each-value 20",
        "each-none",
        "alias 3 30",
        "entry-pair x 10 3",
        "reassign 2",
        "module 2 2 4 true",
    ]:
        assert expected in lines, f"missing {expected!r} in:\n{run.stdout}"
