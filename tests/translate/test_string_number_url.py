"""Runtime test for String/Number/URL/Array extras (Part 4E).

The fixture builds with ``morph build --self-test`` and runs headlessly. It
covers:

* ``String.prototype.at``/``codePointAt``/``concat`` and
  ``String.fromCharCode``/``String.raw`` tagged templates;
* UTF-16 code-unit indexing (``length``, ``charAt``, ``slice``, ``split("")``)
  and lone-surrogate escapes;
* ``Number`` safe-integer constants, ``isSafeInteger``, ``parseInt``, and
  ``parseFloat``;
* ``Object.prototype.hasOwnProperty`` over objects, arrays, and strings;
* ``URL`` parsing (absolute/relative), read-only fields, and live
  ``searchParams`` mutation;
* ``URLSearchParams`` constructors, reads, mutations, sorting, and
  iteration helpers;
* the newer ``Array.prototype`` methods (``findLast``, ``findLastIndex``,
  ``reduceRight``, ``toSorted``, ``toReversed``, ``toSpliced``, ``with``,
  and in-place ``copyWithin``);
* module-scope URL/array results, including field reads in JSX.

Run:  pytest tests/translate/test_string_number_url.py -q
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE = REPO_ROOT / "tests" / "runtime" / "conformance" / "pass-string-number-url"
MORPH_BIN = REPO_ROOT / "target" / "debug" / "morph"


def _find_morph_bin() -> Path:
    if MORPH_BIN.exists():
        return MORPH_BIN
    found = shutil.which("morph")
    assert found, "morph binary not found, run `cargo build --bin morph` first"
    return Path(found)


def test_string_number_url_subset(tmp_path: Path) -> None:
    if not shutil.which("g++-14") and not shutil.which("g++"):
        pytest.skip("g++ not found")
    project = tmp_path / "string-number-url-subset"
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

    binary = project / ".morph" / "bin" / "release" / "pass-string-number-url"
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
        "string-at h o undefined",
        "code-point 233 97",
        "utf16 4 true true 4 3",
        "concat ab1true x,y,z",
        "from-char-code Hi!",
        "raw line\\n2 end",
        "safe 9007199254740991 -9007199254740991 true false false",
        "number-parse 42 255 3.5",
        "has-own true false true true",
        (
            "url https://user:pass@example.com/a/c?x=1&y=two#frag https: "
            "user pass example.com example.com  /a/c ?x=1&y=two #frag "
            "https://example.com"
        ),
        "url-relative https://example.com/a/d?q=a+b#h",
        (
            "url-value https://user:pass@example.com/a/c?x=1&y=two#frag "
            "https://user:pass@example.com/a/c?x=1&y=two#frag h"
        ),
        "params 3 1 true 1,2",
        "params-mutate a=9&c=3 a,c 9,3",
        "params-object 2",
        "params-pairs v,w",
        "params-live https://example.com/p?x=1&y=2 2",
        "array-find-last 4 3",
        "array-reduce-right -11 81",
        "array-copy 2,4,5,8 4,8,2,5 5,2,8,4",
        "array-spliced 5,9,8,4 5,2,8,4",
        "array-with 5,0,8,4 5,2,8,0 5,2,8,4",
        "array-copy-within 4,5,3,4,5",
        "array-copy-within-zero 1,2,3",
        "array-spliced-zero 5,2,8,4",
        "module https://example.com/a/b?x=1 4 1,2,3",
    ]:
        assert expected in lines, f"missing {expected!r} in:\n{run.stdout}"
