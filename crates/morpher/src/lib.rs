pub mod codegen;
pub mod error;
pub mod linter;
pub mod parser;

pub use codegen::context::{AccessorFlags, TypeMode};
pub use codegen::cpp::ProgramParts;
pub use error::MorphJsError;
pub use parser::{
    collect_class_metadata, translate_snippet_to_cpp, translate_str, translate_to_cpp,
    translate_to_rust,
};
pub use std::collections::{HashMap, HashSet};

/// Internal marker emitted when the translator cannot lower a construct.
///
/// It is deliberately not valid C++ so a generated-output scan can catch
/// any path that slips past `morph check`; the linter and IR builder reject
/// every reachable shape before a build reaches the compiler.
pub const UNSUPPORTED_MARKER_PREFIX: &str = "/*__MORPH_UNSUPPORTED:";
/// Closing delimiter for [`UNSUPPORTED_MARKER_PREFIX`].
pub const UNSUPPORTED_MARKER_SUFFIX: &str = "__*/";

/// Build the internal marker for one unsupported construct.
#[must_use]
pub fn unsupported_marker(kind: &str) -> String {
    format!("{UNSUPPORTED_MARKER_PREFIX}{kind}{UNSUPPORTED_MARKER_SUFFIX}")
}

/// True when `text` contains any internal unsupported-construct marker.
#[must_use]
pub fn contains_unsupported_marker(text: &str) -> bool {
    text.contains(UNSUPPORTED_MARKER_PREFIX)
}

/// The kind of the first internal unsupported-construct marker in `text`.
#[must_use]
pub fn first_unsupported_marker(text: &str) -> Option<&str> {
    let start = text.find(UNSUPPORTED_MARKER_PREFIX)? + UNSUPPORTED_MARKER_PREFIX.len();
    let rest = &text[start..];
    let end = rest.find(UNSUPPORTED_MARKER_SUFFIX)?;
    Some(&rest[..end])
}

/// Field and accessor metadata for classes visible to a snippet.
///
/// Class bodies are translated separately from the functions that use them
/// (module class declarations vs. function snippets), so the snippet
/// translator needs the metadata the class emitter inferred. Maps are keyed
/// by the class's JS-visible name.
#[derive(Debug, Clone, Default)]
pub struct ClassMetadata {
    pub names: HashSet<String>,
    /// Classes declared inside a function body. Their C++ definitions are
    /// function-local, so the bare type name cannot be spelled in a
    /// signature or declaration outside that function; semantic type
    /// tracking still uses the name for member/accessor lowering.
    pub local_names: HashSet<String>,
    pub field_types: HashMap<String, HashMap<String, String>>,
    pub accessors: HashMap<String, HashMap<String, AccessorFlags>>,
    /// Constructor shapes for classes visible in this translation unit.
    /// Call sites use them to pack rest arguments into one `JsArray`.
    pub constructors: HashMap<String, CallableSignature>,
    /// Recorded return types keyed by method name (`Class.method`) or plain
    /// function name. Chained static factories (`Counter.make(1).inc()`)
    /// need the class pointer shape before the call is emitted.
    pub fn_return_types: HashMap<String, String>,
    /// Visible user functions keyed by their local name. Rest-parameter
    /// declarations need call-site packing even when the call has no spread,
    /// so every direct call must know the callee's shape.
    pub functions: HashMap<String, CallableSignature>,
    /// Visible TypeScript enums keyed by their local name. Member accesses
    /// inline to the recorded values; enum names never become C++ types.
    pub enums: HashMap<String, morph_parser::MxEnum>,
}

impl ClassMetadata {
    /// Drop function-local classes from a snapshot before it crosses a
    /// module boundary: their C++ types are local to the declaring
    /// function and cannot be named by the importing module.
    pub fn retain_exported_classes(&mut self) {
        for name in &self.local_names {
            self.names.remove(name);
            self.field_types.remove(name);
            self.accessors.remove(name);
            self.constructors.remove(name);
            self.fn_return_types.remove(name);
            let method_prefix = format!("{name}.");
            self.fn_return_types.retain(|key, _| !key.starts_with(&method_prefix));
        }
        self.local_names.clear();
    }

    /// Merge `other` into `self`, renaming `from` (the class's declaring
    /// name) to `to` (the local binding name, which differs for aliased
    /// imports).
    pub fn merge_renamed(&mut self, other: &Self, from: &str, to: &str) {
        self.names.insert(to.to_string());
        if other.local_names.contains(from) {
            self.local_names.insert(to.to_string());
        }
        if let Some(fields) = other.field_types.get(from) {
            self.field_types.insert(to.to_string(), fields.clone());
        }
        if let Some(accessors) = other.accessors.get(from) {
            self.accessors.insert(to.to_string(), accessors.clone());
        }
        if let Some(ctor) = other.constructors.get(from) {
            self.constructors.insert(to.to_string(), ctor.clone());
        }
        if let Some(ret) = other.fn_return_types.get(from) {
            self.fn_return_types.insert(to.to_string(), ret.clone());
        }
        let method_prefix = format!("{from}.");
        for (key, ret) in &other.fn_return_types {
            if let Some(method) = key.strip_prefix(&method_prefix) {
                self.fn_return_types.insert(format!("{to}.{method}"), ret.clone());
            }
        }
        if let Some(sig) = other.functions.get(from) {
            self.functions.insert(to.to_string(), sig.clone());
        }
        if let Some(info) = other.enums.get(from) {
            self.enums.insert(to.to_string(), info.clone());
        }
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
            && self.local_names.is_empty()
            && self.field_types.is_empty()
            && self.accessors.is_empty()
            && self.constructors.is_empty()
            && self.fn_return_types.is_empty()
            && self.functions.is_empty()
            && self.enums.is_empty()
    }
}

/// Shape of a user-declared function or constructor at a call site.
///
/// Only the information argument packing needs is recorded: the number of
/// fixed parameters and whether a rest parameter follows them. Rest
/// parameters always lower to one `JsArray`; fixed parameters keep their
/// normal C++ emission and defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallableSignature {
    /// Number of parameters before `...rest`.
    pub fixed: usize,
    /// True when the declaration ends in a rest parameter.
    pub rest: bool,
}

impl CallableSignature {
    pub fn rest(fixed: usize) -> Self {
        Self { fixed, rest: true }
    }
}

/// Options controlling translation.
/// Intent-based codegen (escape analysis, type widening, native types) is
/// always on; there is no optimize flag.
#[derive(Debug, Clone)]
pub struct TranslateOptions {
    /// Type resolution mode (default: Infer)
    pub type_mode: TypeMode,
    /// Absolute path to the runtime cpp directory (used to emit global includes).
    /// If None, relative includes like "../../runtime/cpp/..." are used.
    pub runtime_path: Option<String>,
    /// Indent level for generated code
    pub indent: usize,
    /// Ambient reads: JS name to C++ expression (`count` to `__st_count.get()`).
    /// Used when translating snippets spliced into a larger unit that owns
    /// these names. Empty by default (file translation declares its own).
    pub state_vars: HashMap<String, String>,
    /// Ambient types: JS name to recorded C++ type. Feeds operand classes
    /// (comparisons) and member-access style for ambient reads.
    pub state_types: HashMap<String, String>,
    /// `import * as ns` aliases to their C++ namespace prefix
    /// (`"::app::utils::"`). Member reads/calls/construction resolve
    /// through the prefix; metadata is keyed by dotted names (`ns.value`,
    /// `ns.Class`, `ns.Enum`).
    pub namespace_aliases: HashMap<String, String>,
    /// Classes declared in other translation units (module class
    /// declarations, imported classes). Snippet lowering needs their field
    /// and accessor metadata to emit member calls instead of bracket access.
    pub classes: ClassMetadata,
    /// Omit parameter defaults from top-level forward declarations. Project
    /// builds provide them once in `morph/api.h`; standalone translations
    /// keep them on the prototype and omit them from the definition.
    pub omit_param_defaults: bool,
    /// Hoist program-level `var` bindings to a prelude (default). Module
    /// globals disable this: their declaration sites live at namespace
    /// scope, where an assignment statement is invalid. Late module vars
    /// are moved into the module initializer instead.
    pub hoist_program_vars: bool,
    /// Build-time `import.meta.env` constants from `morph.config.json`.
    /// Known keys lower to their configured string; unknown keys lower to
    /// `undefined` (matching Vite's behavior).
    pub env: HashMap<String, String>,
    /// Per-app identity for file-backed platform APIs (`morphStorage`).
    /// Cleaned from `name` in `morph.config.json`; `"app"` outside a
    /// project build.
    pub app_id: String,
}

impl Default for TranslateOptions {
    fn default() -> Self {
        Self {
            type_mode: TypeMode::default(),
            runtime_path: None,
            indent: 0,
            state_vars: HashMap::new(),
            state_types: HashMap::new(),
            namespace_aliases: HashMap::new(),
            classes: ClassMetadata::default(),
            omit_param_defaults: false,
            hoist_program_vars: true,
            env: HashMap::new(),
            app_id: "app".to_string(),
        }
    }
}

impl TranslateOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

/// High-level translate API used by morphc and other crates.
/// Returns generated C++ code string.
pub fn translate(
    source: &str,
    filename: &str,
    options: TranslateOptions,
) -> Result<String, MorphJsError> {
    parser::translate_to_cpp(source, filename, options)
}

/// Translate with default options (type_mode=Infer, no runtime path)
pub fn translate_default(source: &str, filename: &str) -> Result<String, MorphJsError> {
    translate(source, filename, TranslateOptions::default())
}

/// Translate a file as a linkable fragment for app builds (GUI mode).
/// Same translation as [`translate`], then wrapped so the result links
/// into a larger binary: `#include` lines stay at top level, everything
/// else goes inside a per-file namespace (no `main`, no globals leak).
/// CLI file morphing is untouched and keeps emitting standalone code.
pub fn translate_fragment(
    source: &str,
    filename: &str,
    options: TranslateOptions,
) -> Result<String, MorphJsError> {
    let code = translate_to_cpp(source, filename, options)?;
    Ok(wrap_fragment_namespace(&code, filename))
}

/// Split leading `#include` lines (plus blanks) from the body.
/// Shared by fragment wrapping and snippet output: includes must merge at
/// the top of the hosting unit, never inline where spliced.
fn split_output_includes(code: &str) -> (&str, &str) {
    let mut header_end = 0;
    for line in code.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("#include") {
            header_end += line.len() + 1;
        } else {
            break;
        }
    }
    let header_end = header_end.min(code.len());
    code.split_at(header_end)
}

/// Split leading `#include` lines from the body and wrap the body in a
/// namespace derived from the file stem (`app.ts` → `app_logic`). Nested
/// helper blocks (e.g. `morph::js_cmp`) nest along harmlessly: every use
/// site sits inside the same wrapper, so names keep resolving.
fn wrap_fragment_namespace(code: &str, filename: &str) -> String {
    let stem = std::path::Path::new(filename)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("fragment");
    let mut namespace: String =
        stem.chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
    if namespace.is_empty() || namespace.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        namespace.insert(0, '_');
    }
    namespace.push_str("_logic");

    let (header, body) = split_output_includes(code);
    format!("{}namespace {} {{\n\n{}}} // namespace {}\n", header, namespace, body, namespace)
}

/// A translated snippet: includes merge at the top of the hosting unit,
/// the body splices where the snippet sat.
#[derive(Debug, Clone, Default)]
pub struct SnippetOutput {
    /// Leading `#include` lines (plus blanks) of the translation.
    pub includes: String,
    /// Everything else: statements ready to splice.
    pub body: String,
    /// Inferred C++ return types for functions declared by the snippet.
    pub fn_return_types: HashMap<String, String>,
}

/// A translated standalone expression plus its inferred C++ type.
#[derive(Debug, Clone, Default)]
pub struct ExpressionOutput {
    /// Leading `#include` lines the expression needs.
    pub includes: String,
    /// Namespace-scope helper definitions the expression references
    /// (`morph::js_cmp` when it compares values that need JS semantics).
    pub prelude: String,
    /// The C++ expression, usable as an initializer.
    pub body: String,
    /// Inferred C++ type (`JsObject`, `std::vector<…>`, `bool`, …), when known.
    pub ty: Option<String>,
}

/// Translate `.mx`-embedded logic (handlers, effects, inner functions)
/// against ambient app state. Reads of `options.state_vars` names emit
/// the mapped C++ expressions; `options.state_types` feeds operand
/// classes and member-access style. Names the snippet declares itself
/// translate normally. Writes to ambient state need the app-side setter
/// convention (a Phase-2 build concern), so plain assignments to mapped
/// names are left as-is for the hosting unit to own.
pub fn translate_snippet(
    source: &str,
    filename: &str,
    options: TranslateOptions,
) -> Result<SnippetOutput, MorphJsError> {
    let (code, fn_return_types) =
        parser::translate_snippet_to_cpp_with_types(source, filename, &options)?;
    let (header, body) = split_output_includes(&code);
    Ok(SnippetOutput { includes: header.to_string(), body: body.to_string(), fn_return_types })
}

/// Translate a snippet into separately addressable pieces. `prelude` holds
/// namespace-scope declarations (hoisted `var` bindings, comparison
/// helpers, forward declarations); `body` holds the executable
/// statements. Module initializers place the two at different scopes.
pub fn translate_snippet_parts(
    source: &str,
    filename: &str,
    options: TranslateOptions,
) -> Result<ProgramParts, MorphJsError> {
    parser::translate_snippet_parts_to_cpp(source, filename, &options).map(|(parts, _)| parts)
}

/// Translate one standalone expression against ambient app state.
/// Used for component consts: unlike [`translate_snippet`], an object or
/// array literal is an expression here, not a block statement.
pub fn translate_expression(
    source: &str,
    filename: &str,
    options: TranslateOptions,
) -> Result<ExpressionOutput, MorphJsError> {
    parser::translate_expression_to_cpp(source, filename, options)
}

/// Translate with custom indent and default options
pub fn translate_with_indent(
    source: &str,
    filename: &str,
    indent: usize,
) -> Result<String, MorphJsError> {
    translate(source, filename, TranslateOptions { indent, ..Default::default() })
}

pub fn translate_rust(source: &str, filename: &str) -> Result<String, MorphJsError> {
    parser::translate_to_rust(source, filename, 0)
}

// Re-export for external crates
pub fn translate_file_to_cpp(path: &std::path::Path) -> Result<String, MorphJsError> {
    let source = std::fs::read_to_string(path).map_err(|e| MorphJsError::Io(e.to_string()))?;
    let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("file.ts");
    translate_default(&source, filename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragment_wraps_body_in_file_namespace() {
        let code = translate_fragment(
            "let x = 1;\nconsole.log(x);\n",
            "app.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        assert!(code.contains("namespace app_logic {"));
        assert!(code.ends_with("} // namespace app_logic\n"));
    }

    #[test]
    fn fragment_keeps_includes_at_top_level() {
        let code = translate_fragment(
            "let x = 1;\nconsole.log(x);\n",
            "app.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        let namespace_at = code.find("namespace app_logic").unwrap();
        for line in code[..namespace_at].lines() {
            let trimmed = line.trim();
            assert!(trimmed.is_empty() || trimmed.starts_with("#include"), "line: {line}");
        }
    }

    #[test]
    fn fragment_namespace_sanitizes_stem() {
        let code = translate_fragment("let x = 1;\n", "my-app.v2.ts", TranslateOptions::default())
            .unwrap();
        assert!(code.contains("namespace my_app_v2_logic {"));
    }

    #[test]
    fn fragment_keeps_exe_output_untouched() {
        let source = "let x = 1;\nconsole.log(x);\n";
        let exe = translate(source, "app.ts", TranslateOptions::default()).unwrap();
        assert!(!exe.contains("namespace app_logic"));
    }

    fn snippet_options() -> TranslateOptions {
        TranslateOptions {
            state_vars: [("count".to_string(), "__st_count.get()".to_string())]
                .into_iter()
                .collect(),
            state_types: [("count".to_string(), "JsNumber".to_string())].into_iter().collect(),
            ..Default::default()
        }
    }

    #[test]
    fn snippet_maps_ambient_reads() {
        let out = translate_snippet("console.log(count + 1);\n", "handler.ts", snippet_options())
            .unwrap();
        assert!(out.body.contains("__st_count.get()"), "body: {}", out.body);
        assert!(!out.body.contains("count + 1"));
    }

    #[test]
    fn snippet_splits_includes_from_body() {
        let out =
            translate_snippet("console.log(count);\n", "handler.ts", snippet_options()).unwrap();
        assert!(out.includes.contains("#include"));
        assert!(!out.body.contains("#include"));
    }

    #[test]
    fn snippet_rejects_unparseable_input() {
        let err = translate_snippet("let = ;;;\n", "handler.ts", TranslateOptions::default());
        assert!(err.is_err());
    }

    #[test]
    fn snippet_keeps_bare_string_literal() {
        // `const s = "hi"` sends just the literal through the snippet
        // parser, where it parses as a directive prologue (oxc lifts it
        // out of `body`). The translation must still yield the literal,
        // or the const disappears and JSX references fail to compile.
        let out = translate_snippet("\"hi\"", "snippet.ts", TranslateOptions::default()).unwrap();
        assert_eq!(out.body.trim(), "\"hi\";");
        // Escapes survive through the C++ literal path.
        let out =
            translate_snippet("\"a\\\"b\\n\"", "snippet.ts", TranslateOptions::default()).unwrap();
        assert_eq!(out.body.trim(), "\"a\\\"b\\n\";");
    }

    #[test]
    fn snippet_drops_real_directive_prologues() {
        // Inside a non-empty program the leading literal is a real
        // directive and must not surface as a statement.
        let out = translate_snippet(
            "\"use strict\";\nlet x = 1;\nconsole.log(x);\n",
            "snippet.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        assert!(!out.body.contains("use strict"), "body: {}", out.body);
        assert!(out.body.contains("x = 1"), "body: {}", out.body);
    }

    fn mapped_count(read: &str) -> TranslateOptions {
        let mut options = TranslateOptions::default();
        options.state_vars.insert("count".to_string(), read.to_string());
        options.state_types.insert("count".to_string(), "int".to_string());
        options
    }

    #[test]
    fn snippet_lowers_assignments_to_mapped_signal_setter() {
        // Body-level flow and inner closures write mutable locals through
        // the ambient mapping: `x = v` → `set(v)`, `x += v` reads back
        // through the mapping, `x++` becomes a one-step setter.
        let out = translate_snippet(
            "count = 1;\ncount += 2;\ncount++;\n",
            "body.ts",
            mapped_count("__st_count.get()"),
        )
        .unwrap();
        assert!(out.body.contains("__st_count.set(1);"), "body: {}", out.body);
        assert!(
            out.body.contains("__st_count.set((__st_count.get()) + (2));"),
            "body: {}",
            out.body
        );
        assert!(out.body.contains("__st_count.set((__st_count.get()) + 1);"), "body: {}", out.body);
    }

    #[test]
    fn snippet_lowers_peek_mapped_and_ctx_mapped_assignments() {
        // Body effects read their own locals through `peek()`; route
        // components map onto `ctx->` context members. The setter head is
        // derived by stripping either suffix.
        let out = translate_snippet("count += 2;\n", "body.ts", mapped_count("__st_total.peek()"))
            .unwrap();
        assert!(
            out.body.contains("__st_total.set((__st_total.peek()) + (2));"),
            "body: {}",
            out.body
        );
        let out = translate_snippet("count += 2;\n", "body.ts", mapped_count("ctx->count.get()"))
            .unwrap();
        assert!(
            out.body.contains("ctx->count.set((ctx->count.get()) + (2));"),
            "body: {}",
            out.body
        );
    }

    #[test]
    fn snippet_keeps_plain_assignment_without_mapping() {
        let out = translate_snippet("other += 2;\n", "body.ts", mapped_count("__st_count.get()"))
            .unwrap();
        assert!(!out.body.contains(".set("), "body: {}", out.body);
        assert!(out.body.contains("other += 2"), "body: {}", out.body);
    }

    #[test]
    fn for_of_over_js_sequence_converts_loop_var_in_numeric_context() {
        // `for (auto x : JsArray{...})` binds a JsValue element; `acc += x`
        // must ToNumber it — a raw operator+= cannot bind `JsNumber&` to the
        // element (`acc` is a native int).
        let out = translate_snippet(
            "let acc = 0;\nfor (const x of [1, 2]) {\n  acc += x;\n}\n",
            "body.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        assert!(out.body.contains("std::get<JsNumber>(x.inner).as_int()"), "body: {}", out.body);
        assert!(out.body.contains("for (auto x : JsArray{1, 2})"), "body: {}", out.body);
    }

    #[test]
    fn for_of_over_native_sequence_keeps_plain_element() {
        // A `std::vector<int>` iterable keeps `x` as a plain int: no
        // ToNumber step is added.
        let options = TranslateOptions {
            state_vars: HashMap::from([("nums".to_string(), "nums".to_string())]),
            state_types: HashMap::from([("nums".to_string(), "std::vector<int>".to_string())]),
            ..Default::default()
        };
        let out = translate_snippet(
            "let acc = 0;\nfor (const x of nums) {\n  acc += x;\n}\n",
            "body.ts",
            options,
        )
        .unwrap();
        assert!(!out.body.contains("std::get<JsNumber>(x.inner)"), "body: {}", out.body);
        assert!(out.body.contains("acc += x"), "body: {}", out.body);
    }

    #[test]
    fn effect_cleanup_closure_captures_timer_handle() {
        // Regression for docs/dev/bugs#4: the cleanup arrow must capture
        // the timer handle with shared ownership instead of `[]`, and the
        // void `clearInterval` call must not be `return`ed from `-> auto`.
        let out = translate_snippet(
            "() => {\n  const id = setInterval(() => {}, 1000);\n  return () => clearInterval(id);\n}\n",
            "snippet.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        assert!(out.body.starts_with("[]() -> auto"), "outer keeps `[]`: {}", out.body);
        assert!(
            out.body.contains("std::shared_ptr<int64_t> id = "),
            "handle is shared: {}",
            out.body
        );
        assert!(
            out.body.contains("[&, id]() -> void { morph::clear_timer((*id)); }"),
            "cleanup captures by value: {}",
            out.body
        );
    }

    #[test]
    fn self_referencing_timer_handle_uses_heap_cell_and_shared_capture() {
        // `const interval = setInterval(() => clearInterval(interval), n)`
        // reads the handle from its own initializer. The binding must live
        // in a heap cell captured by the callback, not a stack reference
        // that dangles once the enclosing function returns.
        let out = translate_snippet(
            "function start() {\n  const interval = setInterval(() => {\n    clearInterval(interval);\n  }, 100);\n}\n",
            "snippet.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        assert!(
            out.body.contains("auto __morph_box_0 = std::make_shared<std::shared_ptr<int64_t>>();"),
            "handle lives in a heap cell: {}",
            out.body
        );
        assert!(
            out.body.contains("std::shared_ptr<int64_t>& interval = *__morph_box_0;"),
            "binding names the cell: {}",
            out.body
        );
        assert!(
            out.body.contains("interval = std::make_shared<int64_t>(morph::set_interval("),
            "handle is assigned after the cell exists: {}",
            out.body
        );
        assert!(out.body.contains("[&, __morph_box_0]"), "callback owns the cell: {}", out.body);
        assert!(
            out.body.contains("morph::clear_timer((*interval))"),
            "callback clears the assigned handle: {}",
            out.body
        );
    }

    #[test]
    fn effect_cleanup_with_early_bare_return_uses_cleanup_return_type() {
        // Void-or-cleanup effect shape: a bare early `return;` plus a
        // returned cleanup closure. Inferred `auto` cannot unify `void` with
        // the cleanup callable, so the emitter must declare the cleanup
        // return type (`std::function<void()>`) and let the cleanup overload
        // of create_effect pick the cleanup path.
        let out = translate_snippet(
            "() => {\n  if (secondsLeft <= 0) {\n    return;\n  }\n  const timer = setInterval(() => {}, 1000);\n  return () => clearInterval(timer);\n}\n",
            "snippet.ts",
            TranslateOptions::default(),
        )
        .unwrap();
        assert!(
            out.body.contains("-> std::function<void()>"),
            "cleanup effect uses explicit cleanup return type: {}",
            out.body
        );
        assert!(
            out.body.contains("return std::function<void()>();"),
            "bare early return yields empty cleanup: {}",
            out.body
        );
        assert!(
            out.body.contains("return [&, timer]() -> void { morph::clear_timer((*timer)); };"),
            "cleanup return kept: {}",
            out.body
        );
    }

    #[test]
    fn plain_effect_body_keeps_empty_capture() {
        let out = translate_snippet(
            "() => {\n  console.log(count);\n}\n",
            "handler.ts",
            snippet_options(),
        )
        .unwrap();
        assert!(out.body.starts_with("[]() -> auto"), "body: {}", out.body);
        assert!(!out.body.contains("shared_ptr"), "body: {}", out.body);
    }

    #[test]
    fn snippet_uses_ambient_class_metadata() {
        let class_src = "class Box {\n  value = 0\n  get current(): number { return this.value }\n  set current(v: number) { this.value = v }\n  sum(): number { return this.value + 1 }\n}\n";
        let metadata =
            collect_class_metadata(&[class_src], "classes.ts", &TranslateOptions::default())
                .unwrap();
        assert!(metadata.names.contains("Box"), "{metadata:?}");
        let options = TranslateOptions { classes: metadata, ..Default::default() };
        let out = translate_snippet(
            "const b = new Box();\nb.current = 2;\nb.current += 1;\nconsole.log(b.current, b.sum());\n",
            "snippet.ts",
            options,
        )
        .unwrap();
        assert!(out.body.contains("std::shared_ptr<Box> b"), "{}", out.body);
        assert!(out.body.contains("__morph_recv->current(__morph_value)"), "{}", out.body);
        assert!(out.body.contains("b->sum()"), "{}", out.body);
    }
}
