"""Runtime test for ``typeof`` / ``instanceof`` (Part 5C).

The fixture builds with ``morph build --self-test`` and runs headlessly. It
covers:

* ``typeof`` on literals, NaN/Infinity, variables, functions, classes,
  builtin constructors, window handles, and class instances;
* ``typeof this`` inside instance and static methods;
* ``typeof`` preserving operand evaluation (side effects run once);
* ``instanceof`` against builtin constructors, local classes, imported
  classes, inherited classes, and barrel re-exports;
* type-narrowing conditions such as ``if (typeof x === "string")``;
* the same operators inside JSX text and event handlers.

Run:  pytest tests/translate/test_typeof_instanceof.py -q
"""
from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
FIXTURE = REPO_ROOT / "tests" / "runtime" / "conformance" / "pass-typeof-instanceof"
MORPH_BIN = REPO_ROOT / "target" / "debug" / "morph"


def _find_morph_bin() -> Path:
    if MORPH_BIN.exists():
        return MORPH_BIN
    found = shutil.which("morph")
    assert found, "morph binary not found, run `cargo build --bin morph` first"
    return Path(found)


def test_typeof_instanceof_subset(tmp_path: Path) -> None:
    if not shutil.which("g++-14") and not shutil.which("g++"):
        pytest.skip("g++ not found")
    project = tmp_path / "typeof-instanceof-subset"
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

    binary = project / ".morph" / "bin" / "release" / "pass-typeof-instanceof"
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
        "typeof-lits number string boolean undefined object",
        "typeof-vars number string boolean object object function",
        "typeof-ctors function function function function",
        "typeof-instances object object object object",
        "typeof-special number number object function",
        "instanceof-builtins true true true true",
        "instanceof-misses false false false",
        "instanceof-classes true true true true",
        "instanceof-imports true false true",
        "instanceof-misses-classes false false",
        "narrow-typeof string number other",
        "narrow-true string",
        "narrow-false number",
        "narrow-instanceof woof",
        "typeof-effect number 1",
    ]:
        assert expected in lines, f"missing {expected!r} in:\n{run.stdout}"

    generated = (project / ".morph" / "gen" / "src" / "app.cpp").read_text()
    # Literal and local-value tags are static strings; only genuinely
    # dynamic operands reach the runtime helper.
    assert '"typeof-lits", "number", "string", "boolean", "undefined", "object"' in generated
    assert "morph::js_typeof(fn)" in generated
    assert '"typeof-instances", "object", "object", "object", "object"' in generated
    # Barrel re-export resolves to the underlying class for construction
    # and for `instanceof`.
    assert "std::shared_ptr<::app::classes::Animal> creature" in generated
    assert "morph::js_new<::app::classes::Animal>" in generated
    assert (
        "morph::js_instanceof_class(creature, "
        "morph::js_constructor_token<::app::classes::Animal>())"
    ) in generated
    assert "morph::js_instanceof_class(creature, morph::js_constructor_token<::app::classes::Dog>())" in generated
    # Builtins map to tags, not to class tokens.
    assert "morph::js_instanceof_builtin(arr, morph::JsBuiltinTag::Array)" in generated
    assert "morph::js_instanceof_builtin(text, morph::JsBuiltinTag::String)" in generated

    # Class identity is RTTI-free: every class carries a virtual token
    # method and derived classes delegate to their base.
    api = (project / ".morph" / "gen" / "include" / "morph" / "api.h").read_text()
    assert "virtual bool __morph_instanceof_impl(const void* __morph_token) const" in api
    assert (
        "return __morph_token == morph::js_constructor_token<::app::classes::Dog>() "
        "|| ::app::classes::Animal::__morph_instanceof_impl(__morph_token);"
    ) in api
