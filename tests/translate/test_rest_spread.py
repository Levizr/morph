"""Runtime test for rest parameters and general spread (Part 5A).

The fixture builds with ``morph build --self-test`` and runs headlessly. It
covers:

* rest parameters on top-level module functions and class constructors;
* zero, plain, spread, and mixed call tails packed into one ``JsArray``;
* fixed parameters followed by a rest parameter (including a constructor
  body that reads its fixed parameter);
* constructors with only a rest parameter;
* left-to-right evaluation of plain and spread tail elements;
* rest callables used as ``on*`` handler refs and inside handler arrows.

Run:  pytest tests/translate/test_rest_spread.py -q
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE = REPO_ROOT / "tests" / "runtime" / "conformance" / "pass-rest-spread"
MORPH_BIN = REPO_ROOT / "target" / "debug" / "morph"


def _find_morph_bin() -> Path:
    if MORPH_BIN.exists():
        return MORPH_BIN
    found = shutil.which("morph")
    assert found, "morph binary not found, run `cargo build --bin morph` first"
    return Path(found)


def test_rest_and_spread_subset(tmp_path: Path) -> None:
    if not shutil.which("g++-14") and not shutil.which("g++"):
        pytest.skip("g++ not found")
    project = tmp_path / "rest-spread-subset"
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

    binary = project / ".morph" / "bin" / "release" / "pass-rest-spread"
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
        "rest-zero 0",
        "rest-plain 6",
        "rest-spread 9",
        "rest-mixed 15",
        "rest-fixed - -ab",
        "ctor-zero 10",
        "ctor-fixed 13",
        "ctor-spread 22",
        "ctor-rest-only 3",
        "rest-order 1,2,3|1,2,3",
    ]:
        assert expected in lines, f"missing {expected!r} in:\n{run.stdout}"

    generated = (project / ".morph" / "gen" / "src" / "app.cpp").read_text()
    # Every rest call packs a trailing JsArray in source order.
    assert (
        "sum(morph::js_array_pack({morph::js_value_from(1), "
        "morph::js_value_from(2), morph::js_value_from(3)}))"
    ) in generated
    assert (
        "sum(morph::js_array_pack({morph::js_value_from(1), "
        "morph::js_spread(JsArray{2, 3}), morph::js_value_from(4), "
        "morph::js_spread(JsArray{5})}))"
    ) in generated
    # Event handler refs and handler arrows get the same packing.
    assert "logAll(morph::js_array_pack({morph::js_value_from(e)}))" in generated
    assert (
        "sum(morph::js_array_pack({morph::js_value_from(6), "
        "morph::js_value_from(7)}))"
    ) in generated
