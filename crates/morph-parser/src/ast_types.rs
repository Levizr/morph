use std::collections::HashMap;

use crate::enums::MxEnum;

/// A parsed .mx source file.
#[derive(Debug, Clone)]
pub struct MxSource {
    pub filename: String,
    pub imports: Vec<MxImport>,
    pub window_config: Option<WindowConfig>,
    pub components: Vec<MxComponent>,
    /// JSX spread attributes the walker could not expand into explicit
    /// props. The linter reports each one as `mx-js-syntax`; dropping them
    /// silently would make `morph check` disagree with the generated app.
    pub jsx_spread_issues: Vec<JsxSpreadIssue>,
    /// Exported top-level `const [getter, setter] = morphShared<T>(init)`.
    pub shared_bindings: Vec<SharedBinding>,
    /// Exported top-level `const name = morphEvent<T>()`.
    pub event_bindings: Vec<EventBinding>,
    pub state_vars: Vec<StateVar>,
    pub effects: Vec<MxEffect>,
    pub inner_functions: Vec<InnerFunction>,
    pub function_declarations: Vec<InnerFunction>,
    /// Top-level `class C { ... }` declarations (any module kind).
    pub class_declarations: Vec<ClassDecl>,
    /// Top-level TypeScript enum declarations with evaluated member values.
    pub enum_declarations: Vec<MxEnum>,
    /// Top-level exported `const`/`let` bindings (non-component,
    /// non-destructured): `{name, declarator source}`.
    pub exported_vars: Vec<ExportedVar>,
    /// `export { local as exported }` without a `from` clause.
    pub named_exports: Vec<(String, String)>,
    /// Declared name behind `export default` (`None` when anonymous).
    pub default_export: Option<String>,
    /// `export ... from './path'` re-exports (resolved into the graph).
    pub re_exports: Vec<ReExport>,
    pub global_vars: Vec<String>,
    /// Names bound by top-level plain variable declarations (the same
    /// declarations whose statements live in [`Self::global_vars`]).
    pub global_var_names: Vec<String>,
    /// Top-level statements that run once when the module initializes, in
    /// source order: bare statements plus `var` declarations whose
    /// initializer runs after a top-level read. Imported modules execute
    /// these in dependency order.
    pub module_statements: Vec<String>,
    /// C++ types for top-level plain bindings whose initializer is always
    /// a JS dynamic value (`JsObject`/`JsValue`). Member access on these
    /// bindings must use bracket lookups even when the declaration lives
    /// in another module or in the module initializer.
    pub global_var_types: HashMap<String, String>,
    pub console_logs: Vec<String>,
    pub extra_headers: Vec<String>,
    pub cpp_imports: Vec<CppImport>,
}

#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub min_width: Option<u32>,
    pub min_height: Option<u32>,
    pub visible: bool,
    pub modal: bool,
    /// Owner id/route, `""` = none, `"auto"` = most-recently-focused.
    /// String literals only; anything else is ignored (consistent with
    /// the other keys — dynamic values cannot lower to WIDs).
    pub parent: String,
    /// Presentation role literal (`""` = default). Validated at lowering.
    pub role: String,
}

#[derive(Debug, Clone)]
pub enum MxImportKind {
    CssLocal {
        path: String,
    },
    CssUrl {
        url: String,
    },
    CppLocal {
        path: String,
        specifiers: Vec<String>,
    },
    /// Module import: `default` is the local name of a default import;
    /// `specifiers` are `(local, imported)` pairs (`import { a as b }`
    /// records `("b", "a")`; non-aliased pairs repeat the name).
    /// `namespace` is the local name of `import * as ns` (member accesses
    /// rewrite to the module's C++ namespace).
    Component {
        path: String,
        default: Option<String>,
        namespace: Option<String>,
        specifiers: Vec<(String, String)>,
    },
}

impl MxImportKind {
    /// Raw module path, if this import references a file/module.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::CssLocal { path }
            | Self::CppLocal { path, .. }
            | Self::Component { path, .. } => Some(path),
            Self::CssUrl { .. } => None,
        }
    }

    /// True for `.mx` component-module imports.
    pub fn is_mx(&self) -> bool {
        matches!(self, Self::Component { path, .. } if std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mx")))
    }

    /// True for the `morph` runtime module.
    pub fn is_morph_module(&self) -> bool {
        matches!(self, Self::Component { path, .. } if path == "morph")
    }

    /// True for TypeScript helper imports (`.ts`, but not `.tsx`: the
    /// extension check alone preserves that distinction).
    pub fn is_ts(&self) -> bool {
        matches!(self, Self::Component { path, .. } if std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ts")))
    }

    /// True for `.tsx` helper imports.
    pub fn is_tsx(&self) -> bool {
        matches!(self, Self::Component { path, .. } if std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("tsx")))
    }

    /// True for bare package specifiers (`morph-icons`, `@scope/pkg`,
    /// `morph-icons/search`): no leading `.`/`/`, not the `morph` runtime.
    /// These resolve against `morph.config.json` dependency paths or
    /// `node_modules/<name>` (see `resolve.rs`).
    pub fn is_bare_package(&self) -> bool {
        matches!(self, Self::Component { path, .. }
            if path != "morph"
                && !path.starts_with('.')
                && !path.starts_with('/')
                && !path.starts_with('\\')
                && !path.contains("://"))
    }

    /// True for morph module imports that carry user bindings: `.mx`, `.ts`,
    /// or `.tsx` component modules, plus bare package specifiers
    /// (everything except the `morph` runtime).
    pub fn is_module_source(&self) -> bool {
        self.is_mx() || self.is_ts() || self.is_tsx() || self.is_bare_package()
    }
}

#[derive(Debug, Clone)]
pub struct MxImport {
    pub kind: MxImportKind,
    pub style: String, // "import" | "css_load"
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct CppImport {
    pub path: String,
    pub specifiers: Vec<String>,
}

/// One declared prop of a reusable component. `prop_type` is the raw TS
/// annotation text, interpreted by IR/codegen.
#[derive(Debug, Clone)]
pub struct ComponentProp {
    pub name: String,
    /// Local binding name for a destructured prop (`{ title: t }` binds
    /// `t`); empty means the local is `name` itself.
    pub local: String,
    pub prop_type: String,
    pub optional: bool,
}

impl ComponentProp {
    /// Name the component body reads this prop by.
    pub fn local_name(&self) -> &str {
        if self.local.is_empty() {
            &self.name
        } else {
            &self.local
        }
    }

    /// Best-effort check for callable prop types.
    pub fn is_function(&self) -> bool {
        let t = self.prop_type.trim();
        if t.is_empty() {
            return false;
        }
        // Top-level `=>` outside any brackets means a function type.
        let mut depth = 0i32;
        let mut chars = t.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '<' | '(' | '[' | '{' => depth += 1,
                '>' | ')' | ']' | '}' => depth -= 1,
                '=' if depth == 0 && chars.peek() == Some(&'>') => return true,
                '"' | '\'' => {
                    chars.by_ref().find(|nc| *nc == c);
                }
                _ => {}
            }
        }
        t == "Function" || t.starts_with("Function<") || t.starts_with("(...")
    }
}

#[derive(Debug, Clone)]
pub struct MxComponent {
    pub name: String,
    pub exported: bool,
    /// Statement-level `<event>.on(handler)` subscriptions.
    pub event_subs: Vec<EventSub>,
    /// True for the module's default export.
    pub is_default: bool,
    /// Props parameter name when declared as an identifier; empty when
    /// destructured or absent.
    pub props_param: String,
    /// Declared props; empty when the component takes no props or is untyped.
    pub props: Vec<ComponentProp>,
    /// Local name of a destructured `...rest` props binding
    /// (`{ children, ...rest }`); `None` when the pattern has no rest.
    pub rest_prop: Option<String>,
    /// Declared prop names, derived from `props`.
    pub params: Vec<String>,
    pub jsx: JsxNode,
    pub state_vars: Vec<StateVar>,
    /// `const name = morphRef()` declarations in the component body.
    pub refs: Vec<String>,
    pub effects: Vec<MxEffect>,
    pub inner_functions: Vec<InnerFunction>,
    pub consts: Vec<ComponentConst>,
    pub console_logs: Vec<String>,
    /// Body-level statements the declarative collectors do not own — the
    /// `if`/`for`/`while`/`switch` flow and plain expression statements
    /// between the declarations. Lowered into a setup effect that re-runs
    /// on whatever state it reads.
    pub body_stmts: Vec<String>,
    /// `let` locals reassigned by `body_stmts` (or a nested closure).
    /// They move out of `consts` into signals so statements can write
    /// them and JSX reads stay reactive.
    pub mutable_locals: Vec<MutableLocal>,
}

impl MxComponent {
    /// Declared prop by name.
    pub fn prop(&self, name: &str) -> Option<&ComponentProp> {
        self.props.iter().find(|p| p.name == name)
    }

    /// True when callers may nest JSX inside this component: it either
    /// declares a `children` prop (`MorphChildren`) or renders a children
    /// slot somewhere in its JSX (the untyped destructured form).
    pub fn accepts_children(&self) -> bool {
        self.prop("children").is_some() || jsx_contains_children(&self.jsx)
    }

    /// Source accessors that name this component's children slot in its
    /// own JSX: `children` for the destructured form and `<param>.children`
    /// for the identifier form. Used to reject runtime-value uses of the
    /// slot (it is substituted at compile time, never a JS value).
    pub fn children_accessors(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(children) = self.prop("children") {
            if !self.props_param.is_empty() {
                out.push(format!("{}.children", self.props_param));
            }
            out.push("children".to_string());
            // Renamed destructure (`{ children: kids }`): the local
            // name is the slot accessor the body reads.
            let local = children.local_name();
            if local != "children" && !out.iter().any(|a| a == local) {
                out.push(local.to_string());
            }
        } else if !self.props_param.is_empty() && self.props.is_empty() {
            // Untyped `props` parameter: `props.children` is the slot.
            out.push(format!("{}.children", self.props_param));
        }
        if jsx_contains_children(&self.jsx) && out.is_empty() {
            out.push("children".to_string());
        }
        out
    }
}

/// Whether a JSX tree renders a children slot (`{children}` /
/// `{props.children}`) anywhere, including conditional/list branches.
pub fn jsx_contains_children(node: &JsxNode) -> bool {
    match node {
        JsxNode::Children => true,
        JsxNode::Element { children, .. } | JsxNode::Fragment { children, .. } => {
            children.iter().any(jsx_contains_children)
        }
        JsxNode::Conditional { then_branch, else_branch, .. } => {
            then_branch.iter().chain(else_branch).any(jsx_contains_children)
        }
        JsxNode::List { item_template, .. } => jsx_contains_children(item_template),
        JsxNode::Text(_) | JsxNode::Expression(_) | JsxNode::LayoutSlot => false,
    }
}

#[derive(Debug, Clone)]
pub struct StateVar {
    pub getter: String,
    pub setter: String,
    pub init: String,
    /// Raw text of the explicit type argument, e.g. `number` from
    /// `morphState<number>(0)`. Empty when omitted.
    pub type_arg: Option<String>,
}

/// An exported top-level `const [getter, setter] = morphShared<T>(init)`.
///
/// `morphShared` may only appear at module scope; the binding is shared by
/// importing its getter/setter names from this file.
#[derive(Debug, Clone)]
pub struct SharedBinding {
    pub getter: String,
    pub setter: String,
    pub type_arg: Option<String>,
    pub init: String,
    pub line: usize,
    pub col: usize,
}

/// An exported top-level `const name = morphEvent<T>()` channel.
#[derive(Debug, Clone)]
pub struct EventBinding {
    pub name: String,
    pub type_arg: Option<String>,
    pub line: usize,
    pub col: usize,
}

/// A statement-level `<event>.on(handler)` subscription inside a component
/// body, with the raw handler source.
#[derive(Debug, Clone)]
pub struct EventSub {
    pub event: String,
    pub handler: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct MxEffect {
    pub callback: String,
    pub deps: String,
}

#[derive(Debug, Clone)]
pub struct InnerFunction {
    pub name: String,
    pub source: String,
    /// True when declared with an `export` keyword (importable cross-file).
    /// Component-inner helpers are never exported.
    pub exported: bool,
}

/// A top-level `class C { ... }` declaration with its source span.
#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub source: String,
    pub exported: bool,
}

/// A top-level exported `const`/`let` binding with its declarator source.
#[derive(Debug, Clone)]
pub struct ExportedVar {
    pub name: String,
    pub source: String,
}

/// An `export ... from './path'` re-export: `(original, exported)` name
/// pairs (`star` for `export *`, with optional `export * as ns` target).
#[derive(Debug, Clone)]
pub struct ReExport {
    pub path: String,
    pub names: Vec<(String, String)>,
    pub star: bool,
    pub star_as: Option<String>,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct ComponentConst {
    pub name: String,
    pub rhs: String,
    /// Names declared inside the initializer that must shadow ambient
    /// bindings of the same name (destructuring sources).
    pub local_bindings: Vec<String>,
}

/// A component-body local that body-level flow reassigns.
///
/// Declared as `let total = 0` and written by e.g. `total += n` inside a
/// loop. Backed by a signal: body statements write it through the setter
/// lowering, JSX reads stay reactive.
#[derive(Debug, Clone)]
pub struct MutableLocal {
    pub name: String,
    /// Initializer source text (used to infer the signal's C++ type).
    pub init: String,
    /// The local is later assigned a Window handle (`win = new Window()`),
    /// so it lowers to a JS-visible `JsWindowHandle` signal instead of a
    /// value inferred from its initializer.
    pub window: bool,
    /// The local is written through an array/object assignment pattern.
    /// Destructuring can store any JS value in it, so the signal stays a
    /// `JsValue` instead of narrowing to the initializer's native type.
    pub dynamic: bool,
}

/// Intermediate JSX representation (mirrors Python's dict-based IR).
#[derive(Debug, Clone)]
pub enum JsxNode {
    Element {
        tag: String,
        props: HashMap<String, JsxPropValue>,
        children: Vec<Self>,
        self_closing: bool,
        line: usize,
        col: usize,
    },
    Fragment {
        props: HashMap<String, JsxPropValue>,
        children: Vec<Self>,
        line: usize,
        col: usize,
    },
    Text(String),
    Expression(String),
    /// A compile-time children slot reference (`{children}` or
    /// `{props.children}`) where the enclosing component declared a
    /// `children` prop. The IR builder substitutes the caller's JSX
    /// tree here; this is never a runtime value.
    Children,
    /// Synthetic mount point emitted only by the IR builder when a
    /// layout segment is built standalone: the persistent child
    /// segment attaches here at runtime. The parser never produces it.
    LayoutSlot,
    Conditional {
        condition: String,
        then_branch: Vec<Self>,
        else_branch: Vec<Self>,
        line: usize,
        col: usize,
    },
    List {
        array_expr: String,
        item_param: String,
        index_param: String,
        key_expr: String,
        item_template: Box<Self>,
        line: usize,
        col: usize,
    },
}

/// Lint diagnostic — mirrors Python's LintError
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LintError {
    pub severity: String, // "error" | "warning"
    pub code: String,
    pub message: String,
    pub suggestion: Option<String>,
    pub file_path: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub enum JsxPropValue {
    String(String),
    Expr(String),
    Ref(String),
    Fn(String),
    Template(String),
    Style(HashMap<String, StyleValue>),
    Bool,
}

/// One JSX spread attribute that could not be lowered to explicit props.
#[derive(Debug, Clone)]
pub struct JsxSpreadIssue {
    pub tag: String,
    pub message: String,
    pub suggestion: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub enum StyleValue {
    Static(String),
    Expr(String),
}

/// A width-based media query resolved at parse time.
///
/// `None` bounds are unbounded; `supported == false` marks conditions this
/// engine cannot evaluate (orientation, pointer, `not`, `or`, ...), whose
/// rules are skipped rather than applied unconditionally.
#[derive(Debug, Clone, PartialEq)]
pub struct CssMedia {
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    pub supported: bool,
}

impl CssMedia {
    /// Whether a viewport width (CSS px) satisfies this condition.
    pub fn matches(&self, width: f32) -> bool {
        if !self.supported {
            return false;
        }
        self.min_width.is_none_or(|v| width >= v) && self.max_width.is_none_or(|v| width <= v)
    }
}

/// A single CSS style rule: its selector plus its declarations in source
/// order (later declarations win, so `margin: auto; margin-left: 10px`
/// keeps the 10px margin). `media` is `None` for top-level rules and
/// carries the enclosing `@media` condition for nested rules.
#[derive(Debug, Clone)]
pub struct CssRule {
    pub selector: String,
    pub properties: Vec<(String, String)>,
    pub media: Option<CssMedia>,
}

/// A single `@keyframes` entry: a selector offset (0..1) plus its declarations.
#[derive(Debug, Clone)]
pub struct CssKeyframe {
    pub offset: f32,
    pub properties: HashMap<String, String>,
}

/// The result of parsing a CSS file: style rules in source order (so equal
/// specificity resolves by last-write like a browser), and the raw `@keyframes`
/// registry keyed by animation name.
#[derive(Debug, Clone, Default)]
pub struct CssData {
    pub rules: Vec<(String, CssRule)>,
    pub keyframes: HashMap<String, Vec<CssKeyframe>>,
}
