#!/usr/bin/env python3
"""Check/build parity sweep for common JS spellings.

For every case: write a fresh fixture, run `morph check`. If check is clean
(no errors, exit 0), run `morph build --no-upx`. A `BUILD-FAIL` line is a
check/build parity gap: check said the program was valid, but codegen or the
C++ compiler rejected it. Cases in `EXPECTED_REJECTIONS` must fail check with
the listed codes; any other check error is an `UNEXPECTED-CHECK-ERROR` gap —
supported syntax must not be rejected.

Usage (from the repo root, after `cargo build --bin morph`):

    python3 tests/runtime/check-parity.py [name-filter ...]

Fixtures are generated under the system temp directory (override with
MORPH_PARITY_DIR).
"""
import concurrent.futures as cf
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
MORPH = os.path.join(ROOT, "target", "debug", "morph")
BASE = os.environ.get("MORPH_PARITY_DIR") or os.path.join(
    tempfile.gettempdir(), "morph-js-corpus"
)
ANSI = re.compile(r"\x1b\[[0-9;]*m")

CONFIG = (
    '{"name":"%s","entry":"src/App.mx","window":{"width":420,"height":320,'
    '"title":"%s"},"dependencies":{},"cpp_sources":[]}'
)
WIN = 'export const windowConfig = { title: "%s", width: 420, height: 320 }\n'


def app(body, imports=""):
    return WIN % "t" + imports + "\n" + textwrap.dedent(body)


CASES = {}

# Constructs check must reject before build. Every other case must pass
# check: a supported spelling regressing to a check error is a parity bug.
# Values are the error codes check must report.
EXPECTED_REJECTIONS = {
    "array_sort": {"mx-js-method"},
    "class_component_body": {"mx-js-syntax"},
    "class_expr_const": {"mx-js-syntax"},
    "local_class_duplicate": {"mx-js-syntax"},
    "local_class_module_binding": {"mx-js-syntax"},
    "local_class_shadow": {"mx-js-syntax"},
    "collection_annotation": {"mx-js-syntax"},
    "collection_condition": {"mx-js-syntax"},
    "collection_copy": {"mx-js-syntax"},
    "collection_destructure": {"mx-js-syntax"},
    "collection_export": {"mx-js-syntax"},
    "collection_field": {"mx-js-syntax"},
    "collection_foreach": {"mx-js-syntax"},
    "collection_member": {"mx-js-member"},
    "collection_method": {"mx-js-syntax"},
    "collection_mutate": {"mx-js-syntax"},
    "collection_op": {"mx-js-op"},
    "collection_value": {"mx-js-syntax"},
    "statics_assign_target": {"mx-js-syntax"},
    "statics_assign_source": {"mx-js-syntax"},
    "statics_assign_spread": {"mx-js-syntax"},
    "statics_entries_arg": {"mx-js-syntax"},
    "statics_entries_arity": {"mx-js-syntax"},
    "statics_entries_spread": {"mx-js-syntax"},
    "statics_hasown_receiver": {"mx-js-syntax"},
    "statics_hasown_key": {"mx-js-syntax"},
    "statics_hasown_arity": {"mx-js-syntax"},
    "statics_from_callback": {"mx-js-syntax"},
    "statics_from_arg": {"mx-js-syntax"},
    "statics_from_spread": {"mx-js-syntax"},
    "statics_of_spread": {"mx-js-syntax"},
    "statics_value": {"mx-js-syntax"},
    "statics_computed": {"mx-js-syntax"},
    "url_no_args": {"mx-js-syntax"},
    "url_arity": {"mx-js-syntax"},
    "url_spread": {"mx-js-syntax"},
    "url_field": {"mx-js-syntax"},
    "url_member": {"mx-js-member"},
    "url_params_arity": {"mx-js-syntax"},
    "url_params_field": {"mx-js-syntax"},
    "url_params_member": {"mx-js-member"},
    "url_params_method_arity": {"mx-js-syntax"},
    "string_raw_call": {"mx-js-syntax"},
    "string_static_value": {"mx-js-syntax"},
    "number_static_value": {"mx-js-syntax"},
    "hasown_prop_receiver": {"mx-js-method"},
    "array_extras_receiver": {"mx-js-method"},
    "array_extras_arity": {"mx-js-syntax"},
    "cpp_keyword_fn": {"mx-js-syntax"},
    "cpp_keyword_name": {"mx-js-syntax"},
    "delete_array_op": {"mx-js-op"},
    "delete_nested_op": {"mx-js-op"},
    "delete_reassigned_op": {"mx-js-op"},
    "import_meta_url": {"mx-js-syntax"},
    "enum_reverse": {"mx-js-syntax"},
    "enum_unknown_member": {"mx-js-syntax"},
    "enum_value": {"mx-js-syntax"},
    "enum_mixed": {"mx-js-syntax"},
    "enum_computed": {"mx-js-syntax"},
    "enum_assign": {"mx-js-syntax"},
    "filter_non_jsx": {"mx-js-method"},
    "find_non_jsx": {"mx-js-method"},
    "for_in_pattern_body": {"mx-js-syntax"},
    "forEach_body": {"mx-js-method"},
    "map_non_jsx": {"mx-js-method"},
    "pow_op": {"mx-js-op"},
    "reduce_non_jsx": {"mx-js-method"},
    "regex_literal": {"mx-js-syntax"},
    "regexp_annotation": {"mx-js-syntax"},
    "regexp_exec_sink": {"mx-js-syntax"},
    "regexp_flags": {"mx-js-syntax"},
    "regexp_generic": {"mx-js-syntax"},
    "regexp_lookbehind": {"mx-js-syntax"},
    "regexp_member": {"mx-js-member"},
    "regexp_new": {"mx-js-member"},
    "rest_param_arrow": {"mx-js-syntax"},
    "rest_param_ctor_fixed_spread": {"mx-js-syntax"},
    "rest_param_ctor_missing": {"mx-js-syntax"},
    "rest_param_fixed_spread": {"mx-js-syntax"},
    "rest_param_jsx": {"mx-js-syntax"},
    "rest_param_method": {"mx-js-syntax"},
    "rest_param_missing_fixed": {"mx-js-syntax"},
    "rest_param_nested": {"mx-js-syntax"},
    "rest_param_pattern": {"mx-js-syntax"},
    "rest_param_nonrest_spread": {"mx-js-syntax"},
    "rest_param_value": {"mx-js-syntax"},
    "tag_member": {"mx-js-syntax"},
    "tag_computed": {"mx-js-syntax"},
    "tag_dynamic": {"mx-js-syntax"},
    "tag_async": {"mx-js-syntax"},
    "tag_generic": {"mx-js-syntax"},
    "tag_component": {"mx-js-syntax"},
    "tag_arity": {"mx-js-syntax"},
    "arguments_module": {"mx-js-syntax"},
    "arguments_no_rest": {"mx-js-syntax"},
    "arguments_nested": {"mx-js-syntax"},
    "arguments_param": {"mx-js-syntax"},
    "arguments_bind": {"mx-js-syntax"},
    "arguments_assign": {"mx-js-syntax"},
    "arguments_super": {"mx-js-syntax"},
    "arguments_unboxable": {"mx-js-syntax"},
    "some_every": {"mx-js-method"},
    "storage_member": {"mx-js-member"},
    "storage_property": {"mx-js-member"},
    "storage_bracket": {"mx-js-member"},
    "storage_arity": {"mx-js-syntax"},
    "storage_spread": {"mx-js-syntax"},
    "storage_value": {"mx-js-member"},
    "storage_missing_import": {"mx-no-morph-import"},
    "clipboard_member": {"mx-js-member"},
    "clipboard_property": {"mx-js-member"},
    "clipboard_bracket": {"mx-js-member"},
    "clipboard_arity": {"mx-js-syntax"},
    "clipboard_spread": {"mx-js-syntax"},
    "clipboard_html_arity": {"mx-js-syntax"},
    "clipboard_html_property": {"mx-js-member"},
    "clipboard_html_spread": {"mx-js-syntax"},
    "clipboard_value": {"mx-js-member"},
    "clipboard_missing_import": {"mx-no-morph-import"},
    "animation_frame_arity": {"mx-js-syntax"},
    "animation_frame_spread": {"mx-js-syntax"},
    "animation_frame_value": {"mx-js-member"},
    "animation_frame_callback": {"mx-js-syntax"},
    "animation_frame_params": {"mx-js-syntax"},
    "animation_frame_cancel_value": {"mx-js-member"},
    "animation_frame_cancel_arg": {"mx-js-syntax"},
    "animation_frame_noncallable": {"mx-js-syntax"},
    "animation_frame_named_params": {"mx-js-syntax"},
    "animation_frame_handle_write": {"mx-js-syntax"},
    "animation_frame_nested_named": {"mx-js-syntax"},
    "animation_frame_async": {"mx-js-syntax"},
    "animation_frame_cancel_fraction": {"mx-js-syntax"},
    "animation_frame_callable_write": {"mx-js-syntax"},
    "dialog_member": {"mx-js-member"},
    "dialog_property": {"mx-js-member"},
    "dialog_bracket": {"mx-js-member"},
    "dialog_arity": {"mx-js-syntax"},
    "dialog_spread": {"mx-js-syntax"},
    "dialog_value": {"mx-js-member"},
    "dialog_options": {"mx-js-syntax"},
    "dialog_option_key": {"mx-js-member"},
    "dialog_option_spread": {"mx-js-syntax"},
    "dialog_option_computed": {"mx-js-member"},
    "dialog_missing_import": {"mx-no-morph-import"},
    "js_global_value": {"mx-js-member"},
    "js_global_spread": {"mx-js-syntax"},
    "js_global_arity": {"mx-js-syntax"},
    "js_clone_arity": {"mx-js-syntax"},
    "js_clone_native": {"mx-js-syntax"},
    "js_microtask_callback": {"mx-js-syntax"},
    "js_microtask_async": {"mx-js-syntax"},
    "js_microtask_local": {"mx-js-syntax"},
    "js_crypto_member": {"mx-js-member"},
    "js_console_method": {"mx-js-member"},
    "jsx_spread_native": {"mx-js-syntax"},
    "jsx_spread_opaque": {"mx-js-syntax"},
    "jsx_spread_shadow": {"mx-js-syntax"},
    "jsx_spread_shape": {"mx-js-syntax"},
    "jsx_spread_unknown": {"mx-component-prop"},
    "jsx_spread_missing": {"mx-component-required"},
    "component_children": {"mx-component-children"},
    "component_children_value": {"mx-component-children"},
    "static_block": {"mx-js-syntax"},
    "private_in": {"mx-js-syntax"},
    "auto_accessor": {"mx-js-syntax"},
    "string_destructure": {"mx-js-syntax"},
    "class_object_rest": {"mx-js-syntax"},
    "computed_class_write": {"mx-js-syntax"},
    "computed_class_read": {"mx-js-syntax"},
    "object_super": {"mx-js-syntax"},
    "for_init_destructure": {"mx-js-syntax"},
}


def case(name, body, imports=""):
    CASES[name] = {"src/App.mx": app(body, imports)}


def module_case(name, files):
    CASES[name] = files


# ── component const forms ──
case(
    "arrow_const_handler",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [count, setCount] = morphState(0)
      const inc = () => setCount(count + 1)
      const twice = () => count * 2
      const add = (n: number) => count + n
      return (<body><text>{twice()} {add(2)}</text><button onClick={inc}>+</button></body>)
    }
    """,
)
case(
    "fn_expr_const_handler",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [count, setCount] = morphState(0)
      const inc = function() { setCount(count + 1) }
      const read = function() { return count }
      return (<body><text>{read()}</text><button onClick={inc}>+</button></body>)
    }
    """,
)
case(
    "generic_arrow_const",
    """
    export default function App() {
      const id = <T,>(x: T) => x
      return (<body><text>{id(2)}</text></body>)
    }
    """,
)
case(
    "arrow_const_block",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [count, setCount] = morphState(0)
      const inc = () => { setCount(count + 2) }
      return (<body><text>{count}</text><button onClick={inc}>+</button></body>)
    }
    """,
)
case(
    "object_const",
    """
    export default function App() {
      const user = { name: "ada", age: 3 }
      return (<body><text>{user.name}</text></body>)
    }
    """,
)
case(
    "object_nested",
    """
    export default function App() {
      const user = { name: "ada", address: { city: "paris" } }
      return (<body><text>{user.address.city}</text></body>)
    }
    """,
)
case(
    "arrow_returns_object",
    """
    export default function App() {
      const make = () => ({ name: "ada" })
      return (<body><text>{make().name}</text></body>)
    }
    """,
)
case(
    "object_shorthand",
    """
    export default function App() {
      const name = "ada"
      const user = { name }
      return (<body><text>{user.name}</text></body>)
    }
    """,
)
case(
    "object_method",
    """
    export default function App() {
      const user = { name: "ada", greet() { return "hi " + this.name } }
      return (<body><text>{user.greet()}</text></body>)
    }
    """,
)
case(
    "object_this_computed_write",
    """
    const box = {
      x: 1,
      set(k: string, v: number) { this[k] = v },
    }
    export default function App() {
      box.set("x", 2)
      return (<body><text>{`${box.x}`}</text></body>)
    }
    """,
)
case(
    "object_fn_capture",
    """
    function greet(name: string): string { return "hi " + name }
    const handlers = { label: greet, add: (a: number, b: number) => a + b }
    export default function App() {
      return (<body><text>{handlers.label("ada")} {handlers.add(2, 3)}</text></body>)
    }
    """,
)
case(
    "object_array_member",
    """
    export default function App() {
      const users = [{ name: "ada" }, { name: "bob" }]
      return (<body><text>{users[0].name}</text></body>)
    }
    """,
)
case(
    "object_array_handler",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      const users = [{ name: "ada" }]
      return (<body><button onClick={() => setMsg(users[0].name)}>{msg}</button></body>)
    }
    """,
)
case(
    "object_condition",
    """
    export default function App() {
      const user = { age: 3 }
      return (<body>{user.age > 2 ? <text>old</text> : <text>young</text>}</body>)
    }
    """,
)
case(
    "class_expr_const",
    """
    export default function App() {
      const C = class { greet() { return "hi" } }
      const c = new C()
      return (<body><text>{c.greet()}</text></body>)
    }
    """,
)
case(
    "cpp_keyword_name",
    """
    export default function App() {
      const double = 2
      return (<body><text>{double}</text></body>)
    }
    """,
)
case(
    "cpp_keyword_fn",
    """
    export default function App() {
      const double = () => 2
      return (<body><text>{double()}</text></body>)
    }
    """,
)

# ── statements in component bodies ──
case(
    "switch_body",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [n, setN] = morphState(0)
      let label = "zero"
      switch (n) {
        case 0: label = "zero"; break
        case 1: label = "one"; break
        default: label = "many"
      }
      return (<body><text>{label}</text></body>)
    }
    """,
)
case(
    "try_catch_body",
    """
    export default function App() {
      let label = "ok"
      try { throw new Error("x") } catch (e) { label = "caught" }
      return (<body><text>{label}</text></body>)
    }
    """,
)
case(
    "for_loop_body",
    """
    export default function App() {
      let total = 0
      for (let i = 0; i < 4; i++) { total = total + i }
      return (<body><text>{total}</text></body>)
    }
    """,
)
case(
    "while_loop_body",
    """
    export default function App() {
      let n = 0
      while (n < 3) { n = n + 1 }
      return (<body><text>{n}</text></body>)
    }
    """,
)
case(
    "for_of_body",
    """
    export default function App() {
      let total = 0
      for (const x of [1, 2, 3]) { total = total + x }
      return (<body><text>{total}</text></body>)
    }
    """,
)
case(
    "destructuring_assignment_body",
    """
    export default function App() {
      let a = 1
      let b = 2
      ;[a, b] = [b, a]
      let first = 0
      let rest = [0]
      ;[first, ...rest] = [3, 4, 5]
      const user = { name: "ada", extra: { city: "paris" } }
      let name = ""
      let city = ""
      ;({ name, extra: { city } } = user)
      const key = "name"
      let picked = ""
      ;({ [key]: picked } = user)
      return (<body><text>{a} {b} {first} {rest.length} {name} {city} {picked}</text></body>)
    }
    """,
)
case(
    "for_of_pattern_body",
    """
    export default function App() {
      let total = 0
      for (const { value } of [{ value: 1 }, { value: 2 }]) { total = total + value }
      let left = 0
      let right = 0
      for ([left, right] of [[3, 4]]) { total = total + left + right }
      return (<body><text>{total} {left} {right}</text></body>)
    }
    """,
)
case(
    "for_in_pattern_body",
    """
    export default function App() {
      const source = { a: 1 }
      for (const [key] in source) { console.log(key) }
      return (<body><text>rejected</text></body>)
    }
    """,
)
case(
    "forEach_body",
    """
    export default function App() {
      let total = 0
      ;[1, 2, 3].forEach((x) => { total = total + x })
      return (<body><text>{total}</text></body>)
    }
    """,
)
case(
    "map_non_jsx",
    """
    export default function App() {
      const doubled = [1, 2, 3].map((x) => x * 2)
      return (<body><text>{doubled.length}</text></body>)
    }
    """,
)
case(
    "filter_non_jsx",
    """
    export default function App() {
      const evens = [1, 2, 3].filter((x) => x % 2 === 0)
      return (<body><text>{evens.length}</text></body>)
    }
    """,
)
case(
    "find_non_jsx",
    """
    export default function App() {
      const found = [1, 2, 3].find((x) => x > 1)
      return (<body><text>{found}</text></body>)
    }
    """,
)
case(
    "reduce_non_jsx",
    """
    export default function App() {
      const total = [1, 2, 3].reduce((a, b) => a + b, 0)
      return (<body><text>{total}</text></body>)
    }
    """,
)
case(
    "some_every",
    """
    export default function App() {
      const anyBig = [1, 2, 3].some((x) => x > 2)
      return (<body><text>{anyBig}</text></body>)
    }
    """,
)
case(
    "array_sort",
    """
    export default function App() {
      const xs = [3, 1, 2]
      xs.sort((a, b) => a - b)
      return (<body><text>{xs.join(",")}</text></body>)
    }
    """,
)

# ── state update forms ──
case(
    "functional_updater",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [count, setCount] = morphState(0)
      return (<body><button onClick={() => setCount((c) => c + 1)}>{count}</button></body>)
    }
    """,
)
case(
    "set_timeout",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [done, setDone] = morphState(false)
      return (<body><button onClick={() => setTimeout(() => setDone(true), 100)}>{done}</button></body>)
    }
    """,
)
case(
    "async_handler",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      const load = async () => { setMsg("loaded") }
      return (<body><button onClick={load}>{msg}</button></body>)
    }
    """,
)
case(
    "await_fetch",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      async function load() { const r = await fetch("http://127.0.0.1/"); setMsg(r.text()) }
      return (<body><button onClick={load}>{msg}</button></body>)
    }
    """,
)
case(
    "fetch_request",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      async function load() {
        const r = await fetch("http://127.0.0.1/echo", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ name: "Ada" }),
        })
        console.log(r.status, r.ok(), r.headers.get("content-type"))
        const data = r.json()
        setMsg(data.name)
      }
      return (<body><button onClick={load}>{msg}</button></body>)
    }
    """,
)
case(
    "await_arrow_const",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      const load = async () => { const r = await fetch("http://127.0.0.1/"); setMsg(r.text()) }
      return (<body><button onClick={load}>{msg}</button></body>)
    }
    """,
)
case(
    "promise_static",
    """
    import { morphState } from 'morph'
    export default function App() {
      async function load() {
        const one = await Promise.resolve(1)
        const xs = await Promise.all([one, Promise.resolve(2)])
        console.log(xs.join(","))
      }
      return (<body><button onClick={load}>load</button></body>)
    }
    """,
)

# ── expressions ──
case(
    "json_stringify",
    """
    export default function App() {
      return (<body><text>{JSON.stringify({ a: 1 })}</text></body>)
    }
    """,
)
case(
    "math_max",
    """
    export default function App() {
      return (<body><text>{Math.max(1, 2)}</text></body>)
    }
    """,
)
case(
    "template_literal",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [n, setN] = morphState(2)
      return (<body><text>{`n=${n}`}</text></body>)
    }
    """,
)
case(
    "optional_chain",
    """
    export default function App() {
      const user = { name: "ada" }
      return (<body><text>{user?.name}</text></body>)
    }
    """,
)
case(
    "nullish",
    """
    export default function App() {
      const x = null
      return (<body><text>{x ?? "fallback"}</text></body>)
    }
    """,
)
case(
    "pow_op",
    """
    export default function App() {
      return (<body><text>{2 ** 3}</text></body>)
    }
    """,
)
case(
    "typeof_op",
    """
    export default function App() {
      return (<body><text>{typeof 1}</text></body>)
    }
    """,
)
case(
    "instanceof_op",
    """
    export default function App() {
      return (<body><text>{String(1) instanceof String}</text></body>)
    }
    """,
)
case(
    "delete_op",
    """
    export default function App() {
      const o = { a: 1, b: 2 }
      delete o.a
      const key = "b"
      delete o[key]
      return (<body><text>{Object.keys(o).length}</text></body>)
    }
    """,
)
case(
    "delete_array_op",
    """
    export default function App() {
      const xs = [1, 2]
      delete xs[0]
      return (<body><text>{xs.length}</text></body>)
    }
    """,
)
case(
    "delete_nested_op",
    """
    export default function App() {
      const o = { inner: { a: 1 } }
      delete o.inner.a
      return (<body><text>{o.inner.a}</text></body>)
    }
    """,
)
case(
    "delete_reassigned_op",
    """
    export default function App() {
      let o = { a: 1 }
      o = { a: 2 }
      delete o.a
      return (<body><text>{o.a}</text></body>)
    }
    """,
)
case(
    "unsigned_shift",
    """
    export default function App() {
      const x = -1 >>> 0
      const y = -1 >>> 1
      let z = -1
      z >>>= 0
      return (<body><text>{x} {y} {z} {8 >>> 2}</text></body>)
    }
    """,
)
case(
    "void_op",
    """
    let calls = 0
    function bump() { calls = calls + 1; return 42 }
    export default function App() {
      const ignored = void bump()
      return (<body><text>{calls} {ignored === undefined}</text></body>)
    }
    """,
)
case(
    "import_meta_env",
    """
    export default function App() {
      const v = import.meta.env.MISSING
      return (<body><text>{v === undefined}</text></body>)
    }
    """,
)
case(
    "import_meta_url",
    """
    export default function App() {
      const v = import.meta.url
      return (<body><text>{v}</text></body>)
    }
    """,
)

# ── JSX forms ──
case(
    "map_jsx",
    """
    export default function App() {
      const items = ["a", "b"]
      return (<body>{items.map((x) => <text>{x}</text>)}</body>)
    }
    """,
)
case(
    "map_jsx_key",
    """
    export default function App() {
      const items = ["a", "b"]
      return (<body>{items.map((x) => <text key={x}>{x}</text>)}</body>)
    }
    """,
)
case(
    "keys_map_jsx",
    """
    export default function App() {
      const obj = { a: 1, b: 2 }
      return (<body>{Object.keys(obj).map((k) => <text>{k}</text>)}</body>)
    }
    """,
)
case(
    "conditional_ternary_jsx",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [on, setOn] = morphState(true)
      return (<body>{on ? <text>yes</text> : <text>no</text>}</body>)
    }
    """,
)
case(
    "logical_and_jsx",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [on, setOn] = morphState(true)
      return (<body>{on && <text>yes</text>}</body>)
    }
    """,
)
case(
    "fragment",
    """
    export default function App() {
      return (<body><><text>a</text><text>b</text></></body>)
    }
    """,
)
case(
    "inline_style",
    """
    export default function App() {
      return (<body><text style={{ color: "red" }}>hi</text></body>)
    }
    """,
)
case(
    "style_const",
    """
    export default function App() {
      const st = { color: "red" }
      return (<body><text style={st}>hi</text></body>)
    }
    """,
)
case(
    "handler_param",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      return (<body><button onClick={(e) => setMsg("clicked")}>{msg}</button></body>)
    }
    """,
)

# ── helpers / params / types ──
case(
    "default_param_helper",
    """
    function greet(name: string = "there") { return "hi " + name }
    export default function App() {
      return (<body><text>{greet()}</text></body>)
    }
    """,
)
case(
    "default_param_comparison",
    """
    function pick(n: number = 1 < 2 ? 3 : 4, suffix: string = "x") { return suffix }
    export default function App() {
      return (<body><text>{pick()}</text></body>)
    }
    """,
)
case(
    "optional_param_helper",
    """
    function greet(name?: string) { return "hi" }
    export default function App() {
      return (<body><text>{greet()}</text></body>)
    }
    """,
)
case(
    "rest_param_helper",
    """
    function sum(...xs: number[]) { let t = 0; for (const x of xs) { t = t + x } return t }
    function run() { console.log("sum", sum(), sum(1, 2), sum(...[3, 4])) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_fixed",
    """
    function label(prefix: string, ...parts: string[]) { return prefix + parts.join("") }
    function run() { console.log(label("-"), label("-", "a", ...[ "b" ], "c")) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_component",
    """
    function sum(...xs: number[]) { return xs.length }
    class Bag {
      total: number = 0
      constructor(base: number, ...items: number[]) { this.total = base + items.length }
    }
    export default function App() {
      const total = sum(1, 2)
      const bag = new Bag(10, ...[1, 2])
      return (<body><text>{total + bag.total}</text></body>)
    }
    """,
)
case(
    "rest_param_event",
    """
    function logAll(...args: any[]) { console.log(args.length) }
    function sum(...xs: number[]) { return xs.length }
    export default function App() {
      return (<body>
        <button onClick={logAll}>log</button>
        <button onClick={() => console.log(sum(1, 2))}>sum</button>
      </body>)
    }
    """,
)
case(
    "rest_param_arrow",
    """
    const collect = (...xs: number[]) => xs.length
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_method",
    """
    class Box {
      count = 0
      add(...xs: number[]) { this.count = xs.length }
    }
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_nested",
    """
    function outer() {
      function inner(...xs: number[]) { return xs.length }
      return inner(1)
    }
    export default function App() {
      return (<body><text>{outer()}</text></body>)
    }
    """,
)
case(
    "rest_param_pattern",
    """
    function pair(...[a, b]: number[]) { return a + b }
    function run() { console.log(pair(1, 2)) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_fixed_spread",
    """
    function label(prefix: string, ...parts: string[]) { return prefix + parts.join("") }
    function run() { const args = ["-"]; console.log(label(...args, "a")) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_missing_fixed",
    """
    function label(prefix: string, ...parts: string[]) { return prefix + parts.join("") }
    function run() { console.log(label()) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_value",
    """
    function sum(...xs: number[]) { return xs.length }
    function run() { const fn = sum; console.log(fn(1, 2)) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_jsx",
    """
    function sum(...xs: number[]) { return xs.length }
    export default function App() {
      return (<body><text>{sum(1, 2)}</text></body>)
    }
    """,
)
case(
    "rest_param_ctor_missing",
    """
    class Bag {
      total: number = 0
      constructor(base: number, ...items: number[]) { this.total = base + items.length }
    }
    function run() { const bag = new Bag(); console.log(bag.total) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_ctor_fixed_spread",
    """
    class Bag {
      total: number = 0
      constructor(base: number) { this.total = base }
    }
    function run() { const args = [1]; const bag = new Bag(...args); console.log(bag.total) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "rest_param_nonrest_spread",
    """
    function add(a: number, b: number) { return a + b }
    function run() { const args = [1, 2]; console.log(add(...args)) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "tagged_template_rest",
    """
    function collect(strings: string[], ...values: string[]) {
      return strings.join("|") + "#" + values.join(",")
    }
    function run() { console.log(collect`a${'x'}b${'y'}c`, collect`plain`) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "tagged_template_fixed",
    """
    function fixed(strings: string[], a: string, b: string = "B") {
      return strings.join("|") + ":" + a + ":" + b
    }
    function run() { console.log(fixed`p${'A'}q`, fixed`p${'A'}q${'C'}r`) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "tagged_template_arrow",
    """
    const arrowTag = (strings: string[], value: number) => strings[0] + value + strings[1]
    function run() { console.log(arrowTag`n=${3}!`) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "tagged_template_raw",
    """
    function rawSegments(strings: string[], value: string) {
      const raw = strings.raw
      return raw[0] + "~" + strings[0] + "~" + value
    }
    function run() { console.log(rawSegments`a\\n${'X'}b`, String.raw`a\\n${4}b`) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "arguments_rest",
    """
    function summary(prefix: string, ...values: number[]) {
      return prefix + arguments.length + ":" + arguments[0] + ":" + values.join(",")
    }
    function count(...values: number[]) { return arguments.length }
    function run() { console.log(summary("p", 1, 2), count(), count(9, 8, 7)) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "arguments_arrow",
    """
    function capture(...values: number[]) {
      const read = () => arguments[0]
      const joined = () => arguments.join(",")
      return read() + ":" + joined()
    }
    function run() { console.log(capture(7, 8)) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "arguments_ctor",
    """
    class Box {
      count = 0
      first = ""
      constructor(label: string, ...items: number[]) {
        this.count = arguments.length
        this.first = label + arguments[1]
      }
    }
    function run() { const box = new Box("c", 5, 6); console.log(box.count, box.first) }
    run()
    export default function App() {
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "tag_member",
    """
    const tags = { wrap: (strings: string[]) => strings[0] }
    export default function App() {
      return (<body><text>{tags.wrap`x`}</text></body>)
    }
    """,
)
case(
    "tag_computed",
    """
    const tags = [(strings: string[]) => strings[0]]
    const key = 0
    export default function App() {
      return (<body><text>{tags[key]`x`}</text></body>)
    }
    """,
)
case(
    "tag_dynamic",
    """
    function render(tag: (strings: string[]) => string) { return tag`x` }
    export default function App() {
      return (<body><text>{render((strings: string[]) => strings[0])}</text></body>)
    }
    """,
)
case(
    "tag_async",
    """
    async function tag(strings: string[]) { return strings[0] }
    export default function App() {
      return (<body><text>{tag`x`}</text></body>)
    }
    """,
)
case(
    "tag_generic",
    """
    function tag<T>(strings: string[]) { return strings[0] }
    export default function App() {
      return (<body><text>{tag`x`}</text></body>)
    }
    """,
)
case(
    "tag_component",
    """
    function Wrap(strings: string[]) { return <text>{strings[0]}</text> }
    export default function App() {
      return (<body><text>{Wrap`x`}</text></body>)
    }
    """,
)
case(
    "tag_arity",
    """
    function pair(strings: string[], first: string) { return first + strings.join("") }
    export default function App() {
      return (<body><text>{pair`x${'a'}${'b'}`}</text></body>)
    }
    """,
)
case(
    "arguments_module",
    """
    const first = arguments[0]
    export default function App() {
      return (<body><text>{String(first)}</text></body>)
    }
    """,
)
case(
    "arguments_no_rest",
    """
    function first(value: number) { return arguments[0] }
    export default function App() {
      return (<body><text>{first(1)}</text></body>)
    }
    """,
)
case(
    "arguments_nested",
    """
    function outer(...rest: number[]) {
      function inner() { return arguments.length }
      return inner() + rest.length
    }
    export default function App() {
      return (<body><text>{outer(1, 2)}</text></body>)
    }
    """,
)
case(
    "arguments_param",
    """
    function first(value = arguments[0], ...rest: number[]) { return value + rest.length }
    export default function App() {
      return (<body><text>{first(1, 2)}</text></body>)
    }
    """,
)
case(
    "arguments_bind",
    """
    export default function App() {
      const arguments = 1
      return (<body><text>{arguments}</text></body>)
    }
    """,
)
case(
    "arguments_assign",
    """
    function count(...values: number[]) { arguments = values; return values.length }
    export default function App() {
      return (<body><text>{count(1, 2)}</text></body>)
    }
    """,
)
case(
    "arguments_super",
    """
    class Base {
      label = ""
      constructor(label: string) { this.label = label }
    }
    class Child extends Base {
      constructor(...rest: number[]) { super(String(arguments[0])) }
    }
    export default function App() {
      const child = new Child(1, 2)
      return (<body><text>{child.label}</text></body>)
    }
    """,
)
case(
    "arguments_unboxable",
    """
    function count(values: string[], ...rest: number[]) { return arguments.length }
    export default function App() {
      return (<body><text>{count(['a'], 1)}</text></body>)
    }
    """,
)
case(
    "generic_helper",
    """
    function id<T>(x: T): T { return x }
    export default function App() {
      return (<body><text>{id("hi")}</text></body>)
    }
    """,
)
case(
    "enum_decl",
    """
    enum Color { Red, Green = Red + 2, Blue = 1 << 2 }
    enum Tone { Warm = "warm", Cool = "cool" }
    const c: Color = Color.Green
    function shade(t: Tone): string { return t + "!" }
    export default function App() {
      return (<body><text>{c} {Color.Blue} {shade(Tone.Cool)}</text></body>)
    }
    """,
)
module_case(
    "enum_reexport",
    {
        "src/App.mx": app(
            """
            import { Shade, ShadeAlias } from './barrel.ts'
            const c: Shade = Shade.Dark
            export default function App() {
              return (<body><text>{c} {ShadeAlias.Mid}</text></body>)
            }
            """
        ),
        "src/colors.ts": """
export enum Shade { Light = 10, Mid = Light + 10, Dark = Mid << 1 }
""",
        "src/barrel.ts": "export { Shade as ShadeAlias, Shade } from './colors.ts'\n",
    },
)
case(
    "enum_reverse",
    """
    enum Color { Red }
    const name = Color[0]
    export default function App() {
      return (<body><text>{name}</text></body>)
    }
    """,
)
case(
    "enum_unknown_member",
    """
    enum Color { Red }
    const missing = Color.Blue
    export default function App() {
      return (<body><text>{missing}</text></body>)
    }
    """,
)
case(
    "enum_value",
    """
    enum Color { Red }
    const palette = Color
    export default function App() {
      return (<body><text>{palette.Red}</text></body>)
    }
    """,
)
case(
    "enum_mixed",
    """
    enum Color { Red = 1, Blue = "blue" }
    export default function App() {
      return (<body><text>{Color.Red}</text></body>)
    }
    """,
)
case(
    "enum_computed",
    """
    enum Color { Red = Math.random() }
    export default function App() {
      return (<body><text>{Color.Red}</text></body>)
    }
    """,
)
case(
    "enum_assign",
    """
    enum Color { Red }
    function paint() { Color.Red = 2 }
    export default function App() {
      return (<body><button onClick={paint}>paint</button></body>)
    }
    """,
)
case(
    "type_alias",
    """
    type User = { name: string }
    export default function App() {
      const u: User = { name: "ada" }
      return (<body><text>{u.name}</text></body>)
    }
    """,
)
case(
    "as_cast",
    """
    export default function App() {
      const x = 1
      return (<body><text>{(x as number) + 1}</text></body>)
    }
    """,
)
case(
    "non_null",
    """
    export default function App() {
      const o: { name?: string } = { name: "ada" }
      return (<body><text>{o.name!}</text></body>)
    }
    """,
)
case(
    "class_decl",
    """
    class Greeter {
      name: string
      constructor(name: string) { this.name = name }
      greet() { return "hi " + this.name }
    }
    export default function App() {
      const g = new Greeter("ada")
      return (<body><text>{g.greet()}</text></body>)
    }
    """,
)
case(
    "class_handler",
    """
    import { morphState } from 'morph'
    class Counter {
      n: number
      constructor(n: number) { this.n = n }
      inc() { this.n = this.n + 1 }
      get() { return this.n }
    }
    export default function App() {
      const [count, setCount] = morphState(0)
      const c = new Counter(1)
      return (<body><button onClick={() => { c.inc(); setCount(c.get()) }}>{count}</button></body>)
    }
    """,
)
case(
    "inner_default_param",
    """
    export default function App() {
      function greet(name: string = "there") { return "hi " + name }
      return (<body><text>{greet()}</text></body>)
    }
    """,
)
case(
    "inner_optional_param",
    """
    export default function App() {
      function greet(name?: string) { return "hi" }
      return (<body><text>{greet()}</text></body>)
    }
    """,
)
case(
    "module_calls_default",
    """
    function greet(name: string = "there") { return "hi " + name }
    function welcome() { return greet() }
    export default function App() {
      return (<body><text>{welcome()}</text></body>)
    }
    """,
)
module_case(
    "module_object_factory",
    {
        "src/helpers.ts": 'export function makeUser() { return { name: "ada" } }\n',
        "src/App.mx": app(
            """
            import { makeUser } from './helpers.ts'
            export default function App() {
              return (<body><text>{makeUser().name}</text></body>)
            }
            """
        ),
    },
)
case(
    "regex_literal",
    """
    export default function App() {
      const re = /ab+c/
      return (<body><text>{"abc".match(re) ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "regexp_subset",
    """
    export default function App() {
      const re = /ab+c/i
      const alias = re
      const ok = alias.test("xABBC")
      const m = re.exec("xABBC")
      return (
        <body>
          <text>{ok ? m[0] : ""} {m ? m.index : -1} {m ? m.length : 0}</text>
        </body>
      )
    }
    """,
)
case(
    "regexp_flags",
    """
    export default function App() {
      const re = /ab+c/g
      return (<body><text>{re.test("abc") ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "regexp_lookbehind",
    """
    export default function App() {
      const re = /(?<=a)b/
      return (<body><text>{re.test("ab") ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "regexp_generic",
    """
    export default function App() {
      const re = /a/
      console.log(re)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "regexp_member",
    """
    export default function App() {
      const re = /a/
      console.log(re.source)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "regexp_new",
    """
    export default function App() {
      const re = new RegExp("a")
      return (<body><text>{re.test("a") ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "regexp_annotation",
    """
    export default function App() {
      const re: RegExp = /a/
      return (<body><text>{re.test("a") ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "regexp_exec_sink",
    """
    export default function App() {
      const re = /a/
      const m = re.exec("a")
      console.log(m)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_subset",
    """
    export default function App() {
      const m = new Map([["a", 1], ["b", 2]])
      m.set("c", 3)
      const s = new Set([1, 2, 2])
      s.add(3)
      const keys = m.keys()
      const total = m.size + s.size + keys.length
      for (const [k, v] of m) {
        console.log(k, v)
      }
      m.forEach((value, key) => console.log(key, value))
      return (<body><text>{total}</text></body>)
    }
    """,
)
case(
    "collection_module",
    """
    const registry = new Map()
    registry.set("a", 1)
    const seen = new Set([1, 2])
    export default function App() {
      registry.set("b", 2)
      seen.add(3)
      return (<body><text>{registry.size} {seen.size}</text></body>)
    }
    """,
)
case(
    "collection_annotation",
    """
    export default function App() {
      const m: Map<string, number> = new Map()
      return (<body><text>{m.size}</text></body>)
    }
    """,
)
case(
    "collection_condition",
    """
    export default function App() {
      const m = new Map()
      if (m) {
        console.log(1)
      }
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_copy",
    """
    export default function App() {
      const a = new Map()
      const b = new Map(a)
      return (<body><text>{b.size}</text></body>)
    }
    """,
)
case(
    "collection_destructure",
    """
    export default function App() {
      const m = new Map()
      const { size } = m
      return (<body><text>{size}</text></body>)
    }
    """,
)
case(
    "collection_export",
    """
    export const m = new Map()
    export default function App() {
      return (<body><text>{m.size}</text></body>)
    }
    """,
)
case(
    "collection_field",
    """
    class Store {
      m = new Map()
    }
    export default function App() {
      const store = new Store()
      return (<body><text>{store.m.size}</text></body>)
    }
    """,
)
case(
    "collection_foreach",
    """
    export default function App() {
      const m = new Map()
      m.forEach((v, k, extra) => console.log(v, k, extra))
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_member",
    """
    export default function App() {
      const f = Map
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_method",
    """
    export default function App() {
      const m = new Map()
      m.foo()
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_mutate",
    """
    export default function App() {
      const m = new Map([["a", 1], ["b", 2]])
      for (const [k, v] of m) {
        m.delete(k)
        console.log(k, v)
      }
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_op",
    """
    export default function App() {
      const m = new Map()
      m += 1
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "collection_value",
    """
    export default function App() {
      console.log(new Map())
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "statics_subset",
    """
    export default function App() {
      const defaults = { a: 1, b: 2 }
      const merged = Object.assign({}, defaults, { b: 3 })
      const fromArray = Object.assign({}, ["p", "q"])
      const parsed = JSON.parse('{"q":9}')
      const fromValue = Object.assign({}, parsed)
      const pairs = [["k", 1], ["j", 2]]
      const fromPairs = Object.fromEntries(pairs)
      const fromMap = Object.fromEntries(new Map([["m", 3]]))
      const fromSet = Object.fromEntries(new Set(["s"]))
      const has = Object.hasOwn(merged, "a") && Object.hasOwn(pairs, 0) && Object.hasOwn(parsed, "q")
      const arr = Array.from([1, 2])
      const chars = Array.from("a😀b")
      const fromObject = Array.from({ length: 2, 0: "a", 1: "b" })
      const fromSetArr = Array.from(new Set([4, 5]))
      const fromMapArr = Array.from(new Map([["m", 3]]))
      const fromValueArr = Array.from(JSON.parse('["x","y"]'))
      const of = Array.of(1, "two", true)
      const nested = Array.of([1, 2])
      console.log(
        merged.b, fromArray[0], fromValue.q, fromPairs.k, fromMap.m, fromSet.s,
        has, arr.length, chars.length, fromObject.length, fromSetArr.length,
        fromMapArr.length, fromValueArr.length, of.length, nested[0].length,
      )
      return (<body><text>{merged.b}</text></body>)
    }
    """,
)
case(
    "statics_module",
    """
    const moduleBase = { a: 1 }
    const moduleMerged = Object.assign({}, moduleBase, { b: 2 })
    const moduleEntries = Object.fromEntries([["m", 3]])
    const moduleFrom = Array.from([1, 2])
    const moduleOf = Array.of("x", "y")
    export default function App() {
      console.log(moduleMerged.a, moduleMerged.b, moduleEntries.m, moduleFrom.length, moduleOf[1])
      return (<body><text>{moduleMerged.b}</text></body>)
    }
    """,
)
case(
    "statics_assign_target",
    """
    export default function App() {
      const merged = Object.assign(1, { a: 1 })
      return (<body><text>{merged.a}</text></body>)
    }
    """,
)
case(
    "statics_assign_source",
    """
    export default function App() {
      const merged = Object.assign({}, 1)
      return (<body><text>{merged.a}</text></body>)
    }
    """,
)
case(
    "statics_assign_spread",
    """
    export default function App() {
      const sources = [{ a: 1 }]
      const merged = Object.assign({}, ...sources)
      return (<body><text>{merged.a}</text></body>)
    }
    """,
)
case(
    "statics_entries_arg",
    """
    export default function App() {
      const obj = Object.fromEntries("nope")
      return (<body><text>{obj.a}</text></body>)
    }
    """,
)
case(
    "statics_entries_arity",
    """
    export default function App() {
      const obj = Object.fromEntries([], [])
      return (<body><text>{obj.a}</text></body>)
    }
    """,
)
case(
    "statics_entries_spread",
    """
    export default function App() {
      const pairs = [["a", 1]]
      const obj = Object.fromEntries(...pairs)
      return (<body><text>{obj.a}</text></body>)
    }
    """,
)
case(
    "statics_hasown_receiver",
    """
    export default function App() {
      const has = Object.hasOwn("nope", "a")
      return (<body><text>{has ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "statics_hasown_key",
    """
    export default function App() {
      const has = Object.hasOwn({ a: 1 }, { a: 1 })
      return (<body><text>{has ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "statics_hasown_arity",
    """
    export default function App() {
      const has = Object.hasOwn({ a: 1 })
      return (<body><text>{has ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "statics_from_callback",
    """
    export default function App() {
      const doubled = Array.from([1, 2], (n) => n * 2)
      return (<body><text>{doubled.length}</text></body>)
    }
    """,
)
case(
    "statics_from_arg",
    """
    export default function App() {
      const items = Array.from(1)
      return (<body><text>{items.length}</text></body>)
    }
    """,
)
case(
    "statics_from_spread",
    """
    export default function App() {
      const sources = [[1, 2]]
      const items = Array.from(...sources)
      return (<body><text>{items.length}</text></body>)
    }
    """,
)
case(
    "statics_of_spread",
    """
    export default function App() {
      const items = [1, 2]
      const out = Array.of(...items)
      return (<body><text>{out.length}</text></body>)
    }
    """,
)
case(
    "statics_value",
    """
    export default function App() {
      const assign = Object.assign
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "statics_computed",
    """
    export default function App() {
      const merged = Object["assign"]({}, { a: 1 })
      return (<body><text>{merged.a}</text></body>)
    }
    """,
)
case(
    "string_helpers",
    """
    export default function App() {
      const word = "hello"
      const last = word.at(-1)
      const first = word.at(0)
      const code = "héllo".codePointAt(1)
      const joined = "a".concat("b", 1, true)
      const chars = String.fromCharCode(72, 105, 33)
      console.log(last, first, code, joined, chars, word.at(9))
      return (<body><text>{last} {joined} {chars}</text></body>)
    }
    """,
)
case(
    "string_raw",
    """
    export default function App() {
      const text = String.raw`line\n${1 + 1} end`
      console.log(text)
      return (<body><text>{text}</text></body>)
    }
    """,
)
case(
    "number_helpers",
    """
    const maxSafe = Number.MAX_SAFE_INTEGER
    const minSafe = Number.MIN_SAFE_INTEGER
    const epsilon = Number.EPSILON
    const maxValue = Number.MAX_VALUE
    const minValue = Number.MIN_VALUE
    const notANumber = Number.NaN

    export default function App() {
      const safe = Number.isSafeInteger(9007199254740991)
      const unsafe = Number.isSafeInteger(9007199254740992)
      const fractional = Number.isSafeInteger(1.5)
      const parsed = Number.parseInt("ff", 16)
      const decimal = Number.parseFloat("3.5x")
      console.log(
        maxSafe, minSafe, epsilon, maxValue, minValue, notANumber,
        safe, unsafe, fractional, parsed, decimal,
      )
      return (<body><text>{maxSafe} {safe ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "url_subset",
    """
    export default function App() {
      const url = new URL("https://user:pass@Example.COM:443/a/./b/../c?x=1&y=two#frag")
      const relative = new URL("../d?q=a+b#h", "https://example.com/a/b/c")
      const params = url.searchParams
      params.append("z", "3")
      const query = new URLSearchParams("a=1&a=2&b=x+y")
      query.set("a", "9")
      query.delete("b")
      query.sort()
      console.log(
        url.href, url.protocol, url.username, url.password, url.hostname,
        url.host, url.port, url.pathname, url.search, url.hash, url.origin,
        relative.href, query.get("a"), query.getAll("a").join(","),
        query.has("b"), query.size, query.toString(),
      )
      return (<body><text>{url.hostname} {relative.pathname} {query.size}</text></body>)
    }
    """,
)
case(
    "url_module",
    """
    const moduleUrl = new URL("https://example.com/a/b?x=1")
    const moduleParams = new URLSearchParams("m=3&n=4")
    export default function App() {
      console.log(moduleUrl.href, moduleUrl.pathname, moduleParams.get("n"), moduleParams.size)
      return (<body><text>{moduleUrl.host} {moduleParams.get("m")}</text></body>)
    }
    """,
)
case(
    "array_extras",
    """
    export default function App() {
      const values = [5, 2, 8, 4]
      const last = values.findLast((x) => x < 6)
      const lastIndex = values.findLastIndex((x) => x % 2 === 0)
      const sorted = values.toSorted((a, b) => a - b)
      const reversed = values.toReversed()
      const spliced = values.toSpliced(1, 2, 9, 8)
      const replaced = values.with(-1, 0)
      const sum = values.reduceRight((acc, x) => acc - x)
      const copy = [1, 2, 3, 4, 5]
      copy.copyWithin(0, 3)
      const untouched = [1, 2, 3]
      untouched.copyWithin()
      const splicedZero = values.toSpliced()
      console.log(
        last, lastIndex, sorted.join(","), reversed.join(","),
        spliced.join(","), replaced.join(","), sum, copy.join(","),
        untouched.join(","), splicedZero.join(","), values.join(","),
      )
      return (<body><text>{sorted.join(",")} {last}</text></body>)
    }
    """,
)
case(
    "url_no_args",
    """
    export default function App() {
      const u = new URL()
      return (<body><text>{u.href}</text></body>)
    }
    """,
)
case(
    "url_arity",
    """
    export default function App() {
      const u = new URL("https://a.test", "https://b.test", "c")
      return (<body><text>{u.href}</text></body>)
    }
    """,
)
case(
    "url_spread",
    """
    export default function App() {
      const parts = ["https://a.test"]
      const u = new URL(...parts)
      return (<body><text>{u.href}</text></body>)
    }
    """,
)
case(
    "url_field",
    """
    export default function App() {
      const u = new URL("https://a.test/a")
      u.href = "https://a.test/b"
      return (<body><text>{u.href}</text></body>)
    }
    """,
)
case(
    "url_member",
    """
    export default function App() {
      const u = new URL("https://a.test/a")
      return (<body><text>{u.portNumber}</text></body>)
    }
    """,
)
case(
    "url_params_arity",
    """
    export default function App() {
      const p = new URLSearchParams("a=1", "b=2")
      return (<body><text>{p.size}</text></body>)
    }
    """,
)
case(
    "url_params_field",
    """
    export default function App() {
      const p = new URLSearchParams("a=1")
      p.size = 2
      return (<body><text>{p.size}</text></body>)
    }
    """,
)
case(
    "url_params_member",
    """
    export default function App() {
      const p = new URLSearchParams("a=1")
      p.clear()
      return (<body><text>{p.toString()}</text></body>)
    }
    """,
)
case(
    "url_params_method_arity",
    """
    export default function App() {
      const p = new URLSearchParams("a=1")
      p.append("b")
      return (<body><text>{p.toString()}</text></body>)
    }
    """,
)
case(
    "string_raw_call",
    """
    export default function App() {
      const text = String.raw("a\\nb")
      return (<body><text>{text}</text></body>)
    }
    """,
)
case(
    "string_static_value",
    """
    export default function App() {
      const f = String.fromCharCode
      return (<body><text>{f(65)}</text></body>)
    }
    """,
)
case(
    "number_static_value",
    """
    export default function App() {
      const f = Number.parseInt
      return (<body><text>{f("42")}</text></body>)
    }
    """,
)
case(
    "hasown_prop_receiver",
    """
    export default function App() {
      const has = (1).hasOwnProperty("a")
      return (<body><text>{has ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "array_extras_receiver",
    """
    export default function App() {
      const sorted = "abc".toSorted()
      return (<body><text>{sorted}</text></body>)
    }
    """,
)
case(
    "array_extras_arity",
    """
    export default function App() {
      const next = [1, 2, 3].with(0)
      return (<body><text>{next.join(",")}</text></body>)
    }
    """,
)
case(
    "date_now",
    """
    export default function App() {
      return (<body><text>{Date.now() > 0 ? "yes" : "no"}</text></body>)
    }
    """,
)
case(
    "date_subset",
    """
    export default function App() {
      const epoch = new Date(0)
      const parsed = new Date("2020-01-02T03:04:05.006Z")
      const parts = new Date(2021, 5, 15, 10, 20, 30, 400)
      const stamp = Date.parse("2020-01-02")
      return (
        <body>
          <text>{epoch.toISOString()} {parsed.getUTCFullYear()} {parts.getFullYear()} {stamp}</text>
        </body>
      )
    }
    """,
)
case(
    "throw_error",
    """
    import { morphState } from 'morph'
    export default function App() {
      const [msg, setMsg] = morphState("")
      function boom() { if (msg === "") { throw new Error("empty") } }
      return (<body><button onClick={boom}>{msg}</button></body>)
    }
    """,
)
case(
    "console_log",
    """
    export default function App() {
      console.log("hello")
      return (<body><text>hi</text></body>)
    }
    """,
)

# ── imports / exports ──
module_case(
    "import_type",
    {
        "src/lib.ts": 'export type User = { name: string }\nexport const token = "x"\n',
        "src/App.mx": app(
            """
            import type { User } from './lib.ts'
            import { token } from './lib.ts'
            export default function App() {
              const u: User = { name: "ada" }
              return (<body><text>{u.name} {token}</text></body>)
            }
            """
        ),
    },
)
module_case(
    "export_type",
    {
        "src/lib.ts": "export type User = { name: string }\n",
        "src/App.mx": app(
            """
            import type { User } from './lib.ts'
            export default function App() {
              const u: User = { name: "ada" }
              return (<body><text>{u.name}</text></body>)
            }
            """
        ),
    },
)
module_case(
    "inline_type_import",
    {
        "src/lib.ts": 'export type User = { name: string }\nexport const token = "x"\n',
        "src/App.mx": app(
            """
            import { token, type User } from './lib.ts'
            export default function App() {
              const u: User = { name: "ada" }
              return (<body><text>{u.name} {token}</text></body>)
            }
            """
        ),
    },
)
module_case(
    "namespace_import",
    {
        "src/lib.ts": (
            'export const token = "x"\n'
            'export function greet() { return "hi" }\n'
            'export function sum(...nums: number[]): number { return nums.length }\n'
            'export class Dog {\n'
            '  static count = 0\n'
            '  name = "rex"\n'
            '  static get label() { return "dogs" }\n'
            '  speak() { return "woof" }\n'
            '}\n'
            'export enum Kind { Red = 1, Blue = 2 }\n'
        ),
        "src/App.mx": app(
            """
            import * as lib from './lib.ts'
            export default function App() {
              const dog = new lib.Dog()
              const n = lib.sum(1, 2)
              const isDog = dog instanceof lib.Dog
              const tag = typeof lib.greet
              return (<body><text>{lib.token} {lib.greet()} {lib.Kind.Blue} {lib.Dog.label} {dog.speak()} {n} {isDog} {tag}</text></body>)
            }
            """
        ),
    },
)


case(
    "storage_api",
    """
    function probe() {
      morphStorage.clear()
      const ok = morphStorage.setItem("k", "v")
      const value = morphStorage.getItem("k")
      const first = morphStorage.key(0)
      const size = morphStorage.length()
      morphStorage.removeItem("k")
      return String(ok) + String(value) + String(first) + String(size)
    }
    export default function App() {
      const save = () => {
        morphStorage.setItem("clicked", "yes")
        console.log(morphStorage.getItem("clicked"))
      }
      return (<body><text>{probe()} {morphStorage.length()}</text><button onClick={save}>save</button></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_member",
    """
    export default function App() {
      const value = morphStorage.getItemX("alpha")
      return (<body><text>{value}</text></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_property",
    """
    export default function App() {
      const size = morphStorage.length
      return (<body><text>{size}</text></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_bracket",
    """
    export default function App() {
      const value = morphStorage["getItem"]("alpha")
      return (<body><text>{value}</text></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_arity",
    """
    export default function App() {
      const value = morphStorage.getItem()
      return (<body><text>{value}</text></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_spread",
    """
    export default function App() {
      const args = ["alpha", "one"]
      const ok = morphStorage.setItem(...args)
      return (<body><text>{ok}</text></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_value",
    """
    export default function App() {
      const store = morphStorage
      return (<body><text>{store}</text></body>)
    }
    """,
    imports="import { morphStorage } from 'morph'",
)
case(
    "storage_missing_import",
    """
    export default function App() {
      const value = morphStorage.getItem("alpha")
      return (<body><text>{value}</text></body>)
    }
    """,
)
case(
    "clipboard_api",
    """
    function probe() {
      const wrote = morphClipboard.writeText("hello")
      const text = morphClipboard.readText()
      const number = morphClipboard.writeText(42)
      const flag = morphClipboard.writeText(true)
      return String(wrote) + text + String(number) + String(flag)
    }
    export default function App() {
      const copy = () => {
        morphClipboard.writeText("clicked")
        console.log(morphClipboard.readText().toUpperCase())
      }
      return (<body><text>{probe()}</text><button onClick={copy}>copy</button></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_html_api",
    """
    function probe() {
      const wrote = morphClipboard.writeHtml("<b>hello</b>")
      const html = morphClipboard.readHtml()
      const has = morphClipboard.hasHtml()
      const text = morphClipboard.readText().toUpperCase()
      const size = morphClipboard.readHtml().length
      return String(wrote) + html + String(has) + text + String(size)
    }
    export default function App() {
      const copy = () => {
        morphClipboard.writeHtml("<i>clicked</i>")
        console.log(morphClipboard.readHtml(), String(morphClipboard.hasHtml()))
      }
      return (<body><text>{probe()}</text><button onClick={copy}>copy</button></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_html_arity",
    """
    export default function App() {
      const ok = morphClipboard.writeHtml()
      return (<body><text>{ok}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_html_property",
    """
    export default function App() {
      const reader = morphClipboard.readHtml
      return (<body><text>{reader()}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_html_spread",
    """
    export default function App() {
      const parts = ["<b>x</b>"]
      const ok = morphClipboard.writeHtml(...parts)
      return (<body><text>{ok}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_member",
    """
    export default function App() {
      const value = morphClipboard.readTextX()
      return (<body><text>{value}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_property",
    """
    export default function App() {
      const reader = morphClipboard.readText
      return (<body><text>{reader()}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_bracket",
    """
    export default function App() {
      const value = morphClipboard["readText"]()
      return (<body><text>{value}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_arity",
    """
    export default function App() {
      const ok = morphClipboard.writeText()
      return (<body><text>{ok}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_spread",
    """
    export default function App() {
      const args = ["pasted"]
      const ok = morphClipboard.writeText(...args)
      return (<body><text>{ok}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_value",
    """
    export default function App() {
      const clip = morphClipboard
      return (<body><text>{clip}</text></body>)
    }
    """,
    imports="import { morphClipboard } from 'morph'",
)
case(
    "clipboard_missing_import",
    """
    export default function App() {
      const value = morphClipboard.readText()
      return (<body><text>{value}</text></body>)
    }
    """,
)
case(
    "animation_frame_api",
    """
    const initial = requestAnimationFrame((timestamp) => {
      console.log("frame", timestamp >= 0)
    })
    function named(timestamp: number) {
      console.log("named", timestamp >= 0)
    }
    export default function App() {
      const zero = requestAnimationFrame(() => console.log("zero"))
      const typed = requestAnimationFrame((timestamp: number) => {
        console.log("typed", timestamp >= 0)
      })
      requestAnimationFrame(named)
      cancelAnimationFrame(initial)
      cancelAnimationFrame(zero)
      cancelAnimationFrame(typed)
      return (<body><text>{String(initial > 0)}</text></body>)
    }
    """,
)
case(
    "animation_frame_cancel_arg",
    """
    export default function App() {
      cancelAnimationFrame("1")
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_noncallable",
    """
    export default function App() {
      const handle = requestAnimationFrame(() => console.log("frame"))
      requestAnimationFrame(handle)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_named_params",
    """
    function tick(timestamp) {
      console.log(timestamp)
    }
    export default function App() {
      requestAnimationFrame(tick)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_handle_write",
    """
    export default function App() {
      let handle = requestAnimationFrame(() => console.log("frame"))
      handle = "not a handle"
      cancelAnimationFrame(handle)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_nested_named",
    """
    export default function App() {
      const start = () => {
        function tick() {
          console.log("frame")
        }
        requestAnimationFrame(tick)
      }
      return (<body><button onClick={start}>go</button></body>)
    }
    """,
)
case(
    "animation_frame_async",
    """
    async function tick(timestamp: number) {
      console.log(timestamp)
    }
    export default function App() {
      requestAnimationFrame(async (timestamp) => {
        await Promise.resolve(timestamp)
        console.log(timestamp)
      })
      requestAnimationFrame(tick)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_cancel_fraction",
    """
    export default function App() {
      cancelAnimationFrame(1.5)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_callable_write",
    """
    function tick(timestamp: number) {
      console.log(timestamp)
    }
    export default function App() {
      tick = () => console.log("replaced")
      requestAnimationFrame(tick)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_arity",
    """
    export default function App() {
      requestAnimationFrame()
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_spread",
    """
    export default function App() {
      const callbacks = [() => console.log("frame")]
      requestAnimationFrame(...callbacks)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_value",
    """
    export default function App() {
      const raf = requestAnimationFrame
      raf(() => console.log("frame"))
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_callback",
    """
    export default function App() {
      requestAnimationFrame(42)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_params",
    """
    export default function App() {
      requestAnimationFrame((a, b) => console.log(a, b))
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "animation_frame_cancel_value",
    """
    export default function App() {
      const stop = cancelAnimationFrame
      stop(1)
      return (<body><text>x</text></body>)
    }
    """,
)
case(
    "dialog_api",
    """
    const early = morphDialog.showOpen({ title: "Open early", filter: "Text | *.txt" })
    export default function App() {
      const available = morphDialog.isAvailable()
      const selected = morphDialog.showOpen({ title: "Open", filter: "Markdown | *.md" })
      const target = morphDialog.showSave({ title: "Save", defaultName: "note.md" })
      const shown = morphDialog.showMessage({ title: "Saved", message: "Done" })
      const confirmed = morphDialog.showConfirm({ title: "Delete", message: "Sure?" })
      const entered = morphDialog.showPrompt({
        title: "Rename",
        message: "New name",
        defaultValue: "note",
      })
      console.log(available, selected, target, shown, confirmed, entered, early)
      return (<body><text>{selected}</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_member",
    """
    export default function App() {
      morphDialog.open({ title: "Open" })
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_property",
    """
    export default function App() {
      const open = morphDialog.showOpen
      return (<body><text>{String(open)}</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_bracket",
    """
    export default function App() {
      morphDialog["showOpen"]({ title: "Open" })
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_arity",
    """
    export default function App() {
      morphDialog.showOpen()
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_spread",
    """
    export default function App() {
      const args = [{ title: "Open" }]
      morphDialog.showOpen(...args)
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_value",
    """
    export default function App() {
      const dialogs = morphDialog
      return (<body><text>{String(dialogs)}</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_missing_import",
    """
    export default function App() {
      const available = morphDialog.isAvailable()
      return (<body><text>{String(available)}</text></body>)
    }
    """,
)
case(
    "dialog_options",
    """
    export default function App() {
      morphDialog.showOpen("Open")
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_option_key",
    """
    export default function App() {
      morphDialog.showOpen({ title: "Open", path: "/tmp" })
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_option_spread",
    """
    export default function App() {
      const extra = { title: "Open" }
      morphDialog.showOpen({ ...extra })
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "dialog_option_computed",
    """
    export default function App() {
      const key = "title"
      morphDialog.showOpen({ [key]: "Open" })
      morphDialog.showOpen({ ["title"]: "Open" })
      return (<body><text>x</text></body>)
    }
    """,
    imports="import { morphDialog } from 'morph'",
)
case(
    "js_globals_api",
    """
    const id = crypto.randomUUID()
    const clone = structuredClone({ name: "Ada", nested: { count: 1 } })
    queueMicrotask(() => console.log("microtask", id.length))

    function probe() {
      const decoded = decodeURIComponent(encodeURIComponent("a b/c?d#é"))
      console.log(
        "probe",
        decoded,
        encodeURI("a b/c?d#e"),
        btoa("hello"),
        atob("aGVsbG8="),
        isNaN("abc"),
        isFinite("10"),
        typeof crypto,
      )
      console.log("clone", clone.name, clone.nested.count)
      console.debug("debug")
      console.assert(true, "never")
      console.assert(false, "assert", 1)
      return String(clone.name) + decoded
    }
    export default function App() {
      const run = () => {
        queueMicrotask(() => {
          console.log("clicked")
        })
        console.log(probe())
      }
      return (<body><text>{id}</text><button onClick={run}>run</button></body>)
    }
    """,
)
case(
    "js_globals_shadow",
    """
    const isNaN = (value: string) => value
    const encoded = encodeURIComponent("a b")
    const label = isNaN("shadow")
    console.log("shadow", label.length, encoded)

    export default function App() {
      return (<body><text>{label} {encoded}</text></body>)
    }
    """,
)
case(
    "js_global_value",
    """
    export default function App() {
      const parse = isNaN
      return (<body><text>{parse("x")}</text></body>)
    }
    """,
)
case(
    "js_global_spread",
    """
    export default function App() {
      const values = ["x"]
      const result = isNaN(...values)
      return (<body><text>{result}</text></body>)
    }
    """,
)
case(
    "js_global_arity",
    """
    export default function App() {
      const result = encodeURIComponent("a", "b")
      return (<body><text>{result}</text></body>)
    }
    """,
)
case(
    "js_clone_arity",
    """
    export default function App() {
      const result = structuredClone()
      return (<body><text>{result}</text></body>)
    }
    """,
)
case(
    "js_clone_native",
    """
    export default function App() {
      const result = structuredClone(new Date())
      return (<body><text>{result}</text></body>)
    }
    """,
)
case(
    "js_microtask_callback",
    """
    export default function App() {
      queueMicrotask((value: number) => console.log(value))
      return (<body><text>microtask</text></body>)
    }
    """,
)
case(
    "js_microtask_async",
    """
    export default function App() {
      queueMicrotask(async () => {
        console.log("async")
      })
      return (<body><text>microtask</text></body>)
    }
    """,
)
case(
    "js_microtask_local",
    """
    export default function App() {
      const run = () => {
        const value = "local"
        const callback = () => console.log(value)
        queueMicrotask(callback)
      }
      return (<body><button onClick={run}>run</button></body>)
    }
    """,
)
case(
    "js_crypto_member",
    """
    export default function App() {
      const values = new ArrayBuffer(8)
      crypto.getRandomValues(values)
      return (<body><text>crypto</text></body>)
    }
    """,
)
case(
    "js_console_method",
    """
    export default function App() {
      console.table([1, 2])
      return (<body><text>console</text></body>)
    }
    """,
)

# ── JSX spread props ──
case(
    "jsx_spread_literal",
    """
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}: {props.count}</text></div>)
    }
    export default function App() {
      return (<body><Card {...{ title: "inline", count: 1 }} /></body>)
    }
    """,
)
case(
    "jsx_spread_module_const",
    """
    const base = { title: "module", count: 2 }
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}: {props.count}</text></div>)
    }
    export default function App() {
      return (<body><Card {...base} /></body>)
    }
    """,
)
case(
    "jsx_spread_local_const",
    """
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}: {props.count}</text></div>)
    }
    export default function App() {
      const base = { title: "local", count: 3 }
      return (<body><Card {...base} /></body>)
    }
    """,
)
case(
    "jsx_spread_props",
    """
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}: {props.count}</text></div>)
    }
    function Wrapper(props: { title: string, count: number }) {
      return <Card {...props} />
    }
    export default function App() {
      return (<body><Wrapper title="forwarded" count={4} /></body>)
    }
    """,
)
case(
    "jsx_spread_override",
    """
    const base = { title: "base", count: 5 }
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}: {props.count}</text></div>)
    }
    export default function App() {
      return (<body><Card title="first" {...base} /><Card {...base} title="second" /></body>)
    }
    """,
)
module_case(
    "jsx_spread_import",
    {
        "src/Card.mx": """
export function Card(props: { title: string, count: number }) {
  return (<div><text>{props.title}: {props.count}</text></div>)
}
export function Wrapper(props: { title: string, count: number }) {
  return <Card {...props} />
}
""",
        "src/App.mx": app(
            """
            import { Card, Wrapper } from './Card.mx'
            const base = { title: "imported", count: 6 }
            export default function App() {
              return (<body><Card {...base} /><Wrapper {...base} /></body>)
            }
            """
        ),
    },
)
case(
    "jsx_spread_native",
    """
    const box = { width: 10 }
    export default function App() {
      return (<body><div {...box} /></body>)
    }
    """,
)
case(
    "jsx_spread_opaque",
    """
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}</text></div>)
    }
    function makeProps() { return { title: "opaque", count: 1 } }
    export default function App() {
      return (<body><Card {...makeProps()} /></body>)
    }
    """,
)
case(
    "jsx_spread_shadow",
    """
    const base = { title: "module", count: 1 }
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}</text></div>)
    }
    export default function App() {
      const items = ["a", "b"]
      return (<body>{items.map((base) => <Card {...base} />)}</body>)
    }
    """,
)
case(
    "jsx_spread_shape",
    """
    const base = { title: "base", count: 1 }
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}</text></div>)
    }
    export default function App() {
      return (<body><Card {...{ ...base }} /></body>)
    }
    """,
)
case(
    "jsx_spread_unknown",
    """
    const extra = { title: "extra", count: 1, subtitle: "unused" }
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}</text></div>)
    }
    export default function App() {
      return (<body><Card {...extra} /></body>)
    }
    """,
)
case(
    "jsx_spread_missing",
    """
    function Card(props: { title: string, count: number }) {
      return (<div><text>{props.title}</text></div>)
    }
    export default function App() {
      return (<body><Card {...{ title: "missing" }} /></body>)
    }
    """,
)

# ── Component children (v1 rejection) ──
case(
    "component_children",
    """
    function Card() {
      return (<div><text>card</text></div>)
    }
    export default function App() {
      return (<body><Card><text>nested</text></Card></body>)
    }
    """,
)
case(
    "component_children_empty",
    """
    function Card() {
      return (<div><text>card</text></div>)
    }
    export default function App() {
      return (<body><Card></Card><Card>{/* empty */}</Card></body>)
    }
    """,
)
case(
    "component_children_slot",
    """
    function Card({ children }: { children: MorphChildren }) {
      return (<div>{children}</div>)
    }
    function Gate(props: { children: MorphChildren }) {
      const [on, setOn] = morphState(true)
      return (<div><button onClick={() => setOn(!on)}>t</button>{on ? props.children : <text>off</text>}</div>)
    }
    function Banner({ children }: { children: MorphChildren }) {
      const [on, setOn] = morphState(true)
      return (<div><button onClick={() => setOn(!on)}>t</button>{on && children}</div>)
    }
    function Frame({ children }: { children: MorphChildren }) {
      return (<Card>{children}</Card>)
    }
    export default function App() {
      return (
        <body>
          <Card><text>slot</text></Card>
          <Frame><text>forwarded</text></Frame>
          <Gate><text>ternary</text></Gate>
          <Banner><text>and</text></Banner>
        </body>
      )
    }
    """,
    imports="import { morphState } from 'morph'",
)
case(
    "component_children_value",
    """
    function Wrap({ children }: { children: MorphChildren }) {
      return (<div>{children.length > 0 ? children : <text>empty</text>}</div>)
    }
    export default function App() {
      return (<body><Wrap><text>nested</text></Wrap></body>)
    }
    """,
)
module_case(
    "layout_route_groups",
    {
        "src/layout.mx": """
export default function RootLayout({ children }: { children: MorphChildren }) {
  return (<div className="shell">{children}</div>)
}
""",
        "src/(public)/layout.mx": """
export default function PublicLayout({ children }: { children: MorphChildren }) {
  return (<div className="public-shell">{children}</div>)
}
""",
        "src/(public)/dashboard/route.mx": """
export default function DashboardPage() {
  return (<body><div>dashboard</div></body>)
}
""",
        "src/(security)/auth/login/route.mx": """
export const windowConfig = { title: "Login", width: 480, height: 360 }
export default function LoginPage() {
  return (<body><div>login</div></body>)
}
""",
        "src/App.mx": """
export default function App() {
  return (<body><div>home</div></body>)
}
""",
    },
)
case(
    "local_class_escape",
    """
    function makeCounter() {
      class Counter {
        x = 0
        get twice(): number { return this.x * 2 }
        set twice(v: number) { this.x = v }
        bump(): number { this.x += 1; return this.x }
      }
      return new Counter()
    }
    function read(): number {
      const c = makeCounter()
      c.x = 3
      c.bump()
      return c.x + c.twice
    }
    function readDirect(): number {
      return makeCounter().x
    }
    export default function App() {
      const c = makeCounter()
      c.x = 4
      return (<body><text>{`${read()}:${readDirect()}:${c.twice}`}</text></body>)
    }
    """,
)
case(
    "local_class_caller_first",
    """
    function readDirect(): number {
      return makeCounter().x
    }
    function makeCounter() {
      class Counter {
        x = 0
      }
      return new Counter()
    }
    export default function App() {
      return (<body><text>{`${readDirect()}:${makeCounter().x}`}</text></body>)
    }
    """,
)
case(
    "class_component_body",
    """
    export default function App() {
      class C {
        x = 0
      }
      const c = new C()
      return (<body><text>{`${c.x}`}</text></body>)
    }
    """,
)
case(
    "local_class_module_binding",
    """
    function make() {
      class C {
        x = 0
      }
      return new C()
    }
    const c = make()
    export default function App() {
      return (<body><text>{`${c.x}`}</text></body>)
    }
    """,
)
case(
    "local_class_duplicate",
    """
    function first() {
      class C {
        x = 1
      }
      return new C()
    }
    function second() {
      class C {
        x = "s"
      }
      return new C()
    }
    export default function App() {
      return (<body><text>{`${first().x}:${second().x}`}</text></body>)
    }
    """,
)
case(
    "local_class_shadow",
    """
    class C {
      value = 1
    }
    function make() {
      class C {
        local = 2
      }
      return new C()
    }
    export default function App() {
      return (<body><text>{`${make().local}`}</text></body>)
    }
    """,
)

# ── optional-chain non-null and codegen gap rejections ──
case(
    "chain_nonnull",
    """
    class Box {
      x = 7
    }
    function readBox(): number {
      const box = new Box()
      return box?.x!
    }
    export default function App() {
      return (<body><text>{`${readBox()}`}</text></body>)
    }
    """,
)
case(
    "static_block",
    """
    class Counter {
      static count = 0
      static {
        Counter.count = 1
      }
    }
    export default function App() {
      return (<body><text>{`${Counter.count}`}</text></body>)
    }
    """,
)
case(
    "private_in",
    """
    class Token {
      #value = 1
      has(other: Token): boolean {
        return #value in other
      }
    }
    export default function App() {
      const token = new Token()
      return (<body><text>{`${token.has(token)}`}</text></body>)
    }
    """,
)
case(
    "auto_accessor",
    """
    class Model {
      accessor value = 1
    }
    export default function App() {
      const model = new Model()
      return (<body><text>{`${model.value}`}</text></body>)
    }
    """,
)
case(
    "string_destructure",
    """
    function initials(): string {
      const [first, second] = "hi"
      return `${first}${second}`
    }
    export default function App() {
      return (<body><text>{initials()}</text></body>)
    }
    """,
)
case(
    "class_object_rest",
    """
    class Point {
      x = 1
      y = 2
    }
    function restOf(point: Point): string {
      const { x, ...rest } = point
      return `${x}:${rest.y}`
    }
    export default function App() {
      return (<body><text>{restOf(new Point())}</text></body>)
    }
    """,
)
case(
    "computed_class_write",
    """
    class Box {
      x = 1
    }
    function writeComputed(): number {
      const box = new Box()
      const key = "x"
      box[key] = 2
      return box.x
    }
    export default function App() {
      return (<body><text>{`${writeComputed()}`}</text></body>)
    }
    """,
)
case(
    "computed_class_read",
    """
    class Box {
      x = 1
    }
    function readComputed(): number {
      const box = new Box()
      const key = "x"
      return box[key]
    }
    export default function App() {
      return (<body><text>{`${readComputed()}`}</text></body>)
    }
    """,
)
case(
    "object_super",
    """
    const helper = {
      describe(): string {
        return `object:${super.toString()}`
      },
    }
    export default function App() {
      return (<body><text>{helper.describe()}</text></body>)
    }
    """,
)
case(
    "for_init_destructure",
    """
    function run(): string {
      const source = { a: 1 }
      let out = ""
      for (const { a } = source; out.length < 1; out += "x") {
        out += `${a}`
      }
      return out
    }
    export default function App() {
      return (<body><text>{run()}</text></body>)
    }
    """,
)


def run(cmd, cwd, timeout=900):
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    return p.returncode, ANSI.sub("", p.stdout + p.stderr)


def prepare(name, files):
    root = os.path.join(BASE, name)
    shutil.rmtree(root, ignore_errors=True)
    os.makedirs(os.path.join(root, "src"), exist_ok=True)
    with open(os.path.join(root, "morph.config.json"), "w") as f:
        f.write(CONFIG % (name, name))
    for rel, content in files.items():
        path = os.path.join(root, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(content)
    return root


def check_case(name):
    root = prepare(name, CASES[name])
    rc, out = run([MORPH, "check"], root)
    clean = rc == 0 and "All " in out and "passed." in out
    if clean:
        return (name, "check-clean", "", root)
    codes = set(re.findall(r"error : (mx-[a-z-]+)", out))
    expected = EXPECTED_REJECTIONS.get(name)
    if expected:
        missing = expected - codes
        if not missing:
            return (name, "rejected", ",".join(sorted(codes)), "")
        return (
            name,
            "WRONG-ERROR",
            f"want {','.join(sorted(expected))} got {','.join(sorted(codes)) or 'no code'}",
            "",
        )
    detail = ""
    if not codes:
        lines = [l.strip() for l in out.splitlines() if "error" in l.lower()]
        detail = lines[-1] if lines else "check failed"
    return (name, "UNEXPECTED-CHECK-ERROR", ",".join(sorted(codes)) or detail, "")


def build_case(result):
    name, status, codes, root = result
    if status != "check-clean":
        return result
    rc, out = run([MORPH, "build", "--no-upx"], root)
    if rc == 0:
        return (name, "built", codes, "")
    tail = "\n".join([l for l in out.splitlines() if "error" in l.lower()][-4:])
    return (name, "BUILD-FAIL", codes, tail)


def main():
    filters = sys.argv[1:]
    names = sorted(n for n in CASES if not filters or any(f in n for f in filters))
    print(f"{len(names)} cases", flush=True)
    results = []
    with cf.ThreadPoolExecutor(max_workers=8) as ex:
        for r in ex.map(check_case, names):
            results.append(r)
    with cf.ThreadPoolExecutor(max_workers=2) as ex:
        results = list(ex.map(build_case, results))
    print("\n===== SUMMARY =====")
    build_gaps = []
    check_gaps = []
    for name, status, codes, tail in results:
        print(f"{status:20} {name:28} {codes}")
        if status == "BUILD-FAIL":
            build_gaps.append((name, tail))
        elif status in ("UNEXPECTED-CHECK-ERROR", "WRONG-ERROR"):
            check_gaps.append((status, name, codes))
    print(f"\n{len(build_gaps)} check-pass/build-fail gaps")
    print(f"{len(check_gaps)} unexpected check rejections")
    for name, tail in build_gaps:
        print(f"\n--- {name} ---\n{tail}")
    for status, name, codes in check_gaps:
        print(f"\n--- {status}: {name} ---\n{codes}")
    return 1 if build_gaps or check_gaps else 0


if __name__ == "__main__":
    sys.exit(main())
