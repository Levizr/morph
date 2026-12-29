use std::collections::{HashMap, HashSet};

use crate::ast_types::{JsxNode, JsxPropValue, LintError, MxImportKind, MxSource};
use crate::enums::MxEnum;
use crate::js_walker::window_config_object;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, ScopeId, Scoping, SemanticBuilder};
use oxc_span::{GetSpan, LabeledSpan};
use oxc_syntax::reference::ReferenceFlags;
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::{SymbolFlags, SymbolId};

#[allow(dead_code)]
fn offset_to_line_col(source: &str, offset: u32) -> (usize, usize) {
    let offset = offset as usize;
    let mut line = 1usize;
    let mut last = 0usize;
    for (i, ch) in source.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            last = i + 1;
        }
    }
    (line, offset.saturating_sub(last) + 1)
}

/// Names usable without import or declaration (runtime-supported globals).
const NATIVE_GLOBALS: &[&str] = &[
    "undefined",
    "NaN",
    "Infinity",
    "console",
    "Promise",
    "Error",
    "fetch",
    "setTimeout",
    "setInterval",
    "clearTimeout",
    "clearInterval",
    "requestAnimationFrame",
    "cancelAnimationFrame",
    "parseInt",
    "parseFloat",
    "isNaN",
    "isFinite",
    "encodeURI",
    "encodeURIComponent",
    "decodeURI",
    "decodeURIComponent",
    "atob",
    "btoa",
    "structuredClone",
    "queueMicrotask",
    "crypto",
    "Date",
    "URL",
    "URLSearchParams",
    "Object",
    "Array",
    "Function",
    "String",
    "Number",
    "Boolean",
    "RegExp",
    "Map",
    "Set",
    "arguments",
];

/// Morph APIs that must be imported from 'morph' (bare use is an error).
/// This is also the complete set of value exports from the runtime module.
const MORPH_BUILTINS: &[&str] = &[
    "morphState",
    "morphEffect",
    "morphShared",
    "morphEvent",
    "morphRef",
    "morphStorage",
    "morphClipboard",
    "morphDialog",
    "useWindow",
    "Window",
    "CSS",
];

/// Keys codegen reads from `export const windowConfig = {...}`.
const WINDOW_CONFIG_KEYS: &[&str] = &[
    "title",
    "width",
    "height",
    "minWidth",
    "minHeight",
    "maxWidth",
    "maxHeight",
    "visible",
    "modal",
    "parent",
    "role",
];

/// Extensions that resolve to a JavaScript/TypeScript module in the graph.
fn is_source_module(path: &str) -> bool {
    // Remote URLs never resolve to a module node, even when the path ends in
    // `.ts`/`.tsx`/`.mx`. Check this before looking at the extension.
    if path.contains("://") {
        return false;
    }
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "mx" | "ts" | "tsx"))
}

/// Bare package specifiers (`morph-icons`, `@scope/pkg/sub`) resolve
/// against config dependencies / `node_modules` — supported import type.
fn is_bare_package_path(path: &str) -> bool {
    path != "morph"
        && !path.starts_with('.')
        && !path.starts_with('/')
        && !path.starts_with('\\')
        && !path.contains("://")
}

/// Component imports resolve to `'morph'`, a bare package, or another
/// source module. CSS and
/// native modules are represented by their own `MxImportKind` variants.
fn is_supported_component_import(path: &str) -> bool {
    path == "morph" || is_source_module(path) || is_bare_package_path(path)
}

/// AST positions that are never value references: JSX tag names
/// (lowercase intrinsics like `<div>`, and component tags like `<Card>` —
/// unknown components get the precise `mx-component-unknown` instead of
/// a duplicate `mx-undefined`) and type-name ranges (`x: int`, `as Foo`,
/// generics). A real variable sharing an intrinsic's name is still
/// checked — only its own tag-position span is skipped.
struct SkipSpans {
    intrinsics: HashSet<u32>,
    tags: HashSet<u32>,
    type_ranges: Vec<(u32, u32)>,
}

fn collect_skip_spans(program: &Program) -> SkipSpans {
    struct Collector {
        out: SkipSpans,
    }
    impl<'a> Visit<'a> for Collector {
        fn visit_jsx_element_name(&mut self, name: &JSXElementName<'a>) {
            // Lowercase tags (`<div>`) parse as `Identifier`, capitalized
            // ones (`<Frob>`) as `IdentifierReference` — every tag position
            // is skipped for `mx-undefined`: intrinsics never resolve, and
            // unknown components report the precise `mx-component-unknown`.
            match name {
                JSXElementName::Identifier(id) => {
                    self.out.tags.insert(id.span.start);
                    if id.name.as_str().starts_with(|c: char| c.is_ascii_lowercase()) {
                        self.out.intrinsics.insert(id.span.start);
                    }
                }
                JSXElementName::IdentifierReference(id) => {
                    self.out.tags.insert(id.span.start);
                }
                JSXElementName::NamespacedName(n) => {
                    self.out.tags.insert(n.name.span.start);
                }
                JSXElementName::MemberExpression(m) => {
                    let mut obj = &m.object;
                    loop {
                        match obj {
                            JSXMemberExpressionObject::IdentifierReference(id) => {
                                self.out.tags.insert(id.span.start);
                                break;
                            }
                            JSXMemberExpressionObject::MemberExpression(inner) => {
                                obj = &inner.object;
                            }
                            JSXMemberExpressionObject::ThisExpression(_) => break,
                        }
                    }
                }
                JSXElementName::ThisExpression(_) => {}
            }
            // Continue into member expressions (`<Foo.Bar>` resolves Foo).
            oxc_ast_visit::walk::walk_jsx_element_name(self, name);
        }
        fn visit_ts_type_reference(&mut self, ty: &TSTypeReference<'a>) {
            let span = ty.type_name.span();
            self.out.type_ranges.push((span.start, span.end));
            oxc_ast_visit::walk::walk_ts_type_reference(self, ty);
        }
    }
    let mut collector = Collector {
        out: SkipSpans {
            intrinsics: HashSet::new(),
            tags: HashSet::new(),
            type_ranges: Vec::new(),
        },
    };
    collector.visit_program(program);
    collector.out
}

/// `mx-undefined` / `mx-no-morph-import`: every referenced name must be
/// declared (locals, params, imports, components) or imported from
/// 'morph' (for Morph APIs) or a supported native global. Uses real
/// scope resolution — shadowing, params, and imports all count.
fn check_unresolved(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    let mut out = Vec::new();
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let skip = collect_skip_spans(program);
    let declared: Vec<&str> = scoping.symbol_names().collect();
    let mut seen = HashSet::new();
    let mut names: Vec<(&str, Vec<Span>)> = Vec::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        let mut spans = Vec::new();
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            spans.push(semantic.nodes().get_node(node_id).span());
        }
        names.push((atom, spans));
    }
    names.sort_by(|a, b| a.0.cmp(b.0));
    for (name, spans) in names {
        if name.contains('-') {
            continue;
        }
        for span in spans {
            if skip.intrinsics.contains(&span.start) {
                continue;
            }
            if skip.tags.contains(&span.start) {
                continue;
            }
            if skip.type_ranges.iter().any(|(s, e)| span.start >= *s && span.end <= *e) {
                continue;
            }
            if !seen.insert((name.to_string(), span.start)) {
                continue;
            }
            let (line, col) = offset_to_line_col_fast(offsets, span.start);
            if MORPH_BUILTINS.contains(&name) {
                out.push(LintError {
                    severity: "error".into(),
                    code: "mx-no-morph-import".into(),
                    message: format!("`{name}` is used but never imported"),
                    suggestion: Some(format!("Add `import {{ {name} }} from 'morph'`")),
                    file_path: file_path.into(),
                    line,
                    col,
                });
                continue;
            }
            if NATIVE_GLOBALS.contains(&name) {
                continue;
            }
            // Known-but-unsupported JS builtins report `mx-js-member`
            // (with the member when one is accessed) — never mx-undefined.
            if UNSUPPORTED_JS_ROOTS.contains(&name) {
                continue;
            }
            // Browser-only globals are owned by `mx-js-global` (span-precise
            // AST detection) — never mx-undefined on top.
            if UNSUPPORTED_GLOBALS.contains(&name) {
                continue;
            }
            let mut best: Option<(&str, f64)> = None;
            for candidate in
                declared.iter().chain(NATIVE_GLOBALS.iter()).chain(MORPH_BUILTINS.iter())
            {
                let score = strsim::jaro_winkler(name, candidate);
                if score > best.map_or(0.0, |(_, s)| s) {
                    best = Some((candidate, score));
                }
            }
            let suggestion = match best {
                Some((s, score)) if score > 0.7 => Some(format!("Did you mean `{s}`?")),
                _ => None,
            };
            out.push(LintError {
                severity: "error".into(),
                code: "mx-undefined".into(),
                message: format!("`{name}` is not defined here and not imported"),
                suggestion,
                file_path: file_path.into(),
                line,
                col,
            });
        }
    }
    out
}

/// Drill a member/call chain to its root identifier, through wrappers:
/// `JSON.parse`, `JSON["parse"]`, `(JSON as any).parse`, `JSON?.parse`.
/// Returns the root name plus the span start of the root identifier, so
/// locally shadowed names (which resolve, unlike true globals) are skipped.
fn member_root_name<'a>(mut cur: &'a Expression<'a>) -> Option<(&'a str, u32)> {
    loop {
        match cur {
            Expression::StaticMemberExpression(s) => cur = &s.object,
            Expression::ComputedMemberExpression(c) => cur = &c.object,
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(call) => cur = &call.callee,
                ChainElement::TSNonNullExpression(n) => cur = &n.expression,
                _ => match ch.expression.as_member_expression() {
                    Some(MemberExpression::StaticMemberExpression(s)) => cur = &s.object,
                    Some(MemberExpression::ComputedMemberExpression(c)) => cur = &c.object,
                    _ => return None,
                },
            },
            Expression::TSAsExpression(a) => cur = &a.expression,
            Expression::TSNonNullExpression(n) => cur = &n.expression,
            Expression::ParenthesizedExpression(p) => cur = &p.expression,
            Expression::Identifier(id) => return Some((id.name.as_str(), id.span.start)),
            _ => return None,
        }
    }
}

/// Property label for a member access: `min` in `Math.min` / `JSON["parse"]`.
/// Dynamic keys (`JSON[k]`) have no label — the root alone is reported.
fn member_prop_label(me: &MemberExpression) -> Option<String> {
    match me {
        MemberExpression::StaticMemberExpression(s) => Some(s.property.name.as_str().to_string()),
        MemberExpression::ComputedMemberExpression(c) => match &c.expression {
            Expression::StringLiteral(s) => Some(s.value.to_string()),
            _ => None,
        },
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// The receiver of a member access, regardless of member spelling.
fn member_object<'a, 'b>(me: &'b MemberExpression<'a>) -> &'b Expression<'a> {
    match me {
        MemberExpression::StaticMemberExpression(s) => &s.object,
        MemberExpression::ComputedMemberExpression(c) => &c.object,
        MemberExpression::PrivateFieldExpression(p) => &p.object,
    }
}

/// True when the expression is itself a member access. The nested access
/// is checked when its subtree is visited, so an outer property belongs to
/// the resulting value (`Math.PI.toFixed`) rather than the builtin root.
fn is_member_access(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_))
}

/// Root for a member's *object*, skipping nested accesses whose own
/// property is checked by the subtree walk.
fn direct_member_root<'a>(expr: &'a Expression<'a>) -> Option<(&'a str, u32)> {
    if is_member_access(expr) {
        None
    } else {
        member_root_name(expr)
    }
}

/// `mx-js-member`: JS builtins with no native counterpart. The translator
/// passes them through verbatim so they fail the C++ compile; flagging
/// them here (instead of the misleading `mx-undefined`) tells the user
/// what is actually wrong. Member accesses report the full `Root.prop`
/// span; bare references report the root. Locally shadowed names are the
/// user's own and stay quiet.
struct JsMemberVisitor {
    unresolved: HashSet<u32>,
    // Reported member spans, so bare references inside them stay quiet.
    members: Vec<(u32, u32)>,
    // Call-callee spans for lowered conversions (String(x), parseInt(...)):
    // the bare loop must not flag the callee itself. `new` forms are
    // never recorded, so they keep erroring.
    allowed_calls: HashSet<u32>,
    // `new Map(...)` / `new Set(...)` callee spans. The dedicated
    // collection pass owns their shape/position diagnostics; this visitor
    // only keeps the bare-root rejection quiet for them.
    allowed_new_callees: HashSet<u32>,
    // Supported `Promise.<static>(...)` call spans. The dedicated Promise
    // pass owns their shape/position diagnostics; this visitor only keeps
    // the generic `Promise.<member>` rejection quiet for them.
    allowed_promise_calls: HashSet<u32>,
    out: Vec<(u32, String, String)>,
}
impl JsMemberVisitor {
    fn check_root(&mut self, root: Option<(&str, u32)>, span: (u32, u32), prop: Option<String>) {
        let Some((name, start)) = root else { return };
        if !self.unresolved.contains(&start) {
            return;
        }
        if name == "console" {
            if let Some(p) = prop {
                if !CONSOLE_METHODS.contains(&p.as_str()) {
                    self.members.push(span);
                    self.out.push((span.0, "console".into(), format!("console.{p}")));
                }
            }
            return;
        }
        // `Promise<T>` is a type and `new Promise(...)` lowers, but the
        // static combinators/helpers have no runtime counterpart. Reject
        // them here instead of emitting `Promise.resolve` as raw C++.
        if name == "Promise" {
            if let Some(p) = prop {
                self.members.push(span);
                self.out.push((span.0, "Promise".into(), format!("Promise.{p}")));
            }
            return;
        }
        // `Date` is a native global, but only `Date.now` / `Date.parse`
        // have runtime lowering. Everything else (`Date.prototype`,
        // `Date.UTC`, ...) is rejected here.
        if name == "Date" {
            if let Some(p) = prop {
                if supported_builtin_member("Date", &p) {
                    self.members.push(span);
                    return;
                }
                self.members.push(span);
                self.out.push((span.0, "Date".into(), format!("Date.{p}")));
            }
            return;
        }
        if let Some(p) = prop.as_ref() {
            if supported_builtin_member(name, p) {
                self.members.push(span);
                return;
            }
        }
        if UNSUPPORTED_JS_ROOTS.contains(&name) {
            self.members.push(span);
            let label = prop.map_or_else(|| name.to_string(), |p| format!("{name}.{p}"));
            self.out.push((span.0, name.to_string(), label));
        }
    }
}
impl<'a> Visit<'a> for JsMemberVisitor {
    fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
        // The object subtree still needs visiting (deeper roots live
        // there); each node is visited once, so nothing double-reports.
        let root = direct_member_root(&e.object);
        let prop = Some(e.property.name.as_str().to_string());
        self.check_root(root, (e.span.start, e.span.end), prop);
        self.visit_expression(&e.object);
    }
    fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
        let root = direct_member_root(&e.object);
        let prop = match &e.expression {
            Expression::StringLiteral(s) => Some(s.value.to_string()),
            _ => None,
        };
        self.check_root(root, (e.span.start, e.span.end), prop);
        self.visit_expression(&e.expression);
    }
    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        // `JSON.parse(x)`: the callee carries the member span.
        if let Some(me) = e.callee.as_member_expression() {
            let (root, prop) = match me {
                MemberExpression::StaticMemberExpression(s) => {
                    (direct_member_root(&s.object), Some(s.property.name.as_str().to_string()))
                }
                MemberExpression::ComputedMemberExpression(c) => (
                    direct_member_root(&c.object),
                    match &c.expression {
                        Expression::StringLiteral(s) => Some(s.value.to_string()),
                        _ => None,
                    },
                ),
                MemberExpression::PrivateFieldExpression(_) => (None, None),
            };
            let promise_call_allowed = self.allowed_promise_calls.contains(&e.span.start)
                && matches!(&root, Some((name, _)) if *name == "Promise");
            if !promise_call_allowed {
                self.check_root(root, (me.span().start, me.span().end), prop);
            }
            // Recurse into the callee object: f(Math.max(1, 2)) and
            // Math.sqrt(2).toFixed(3) must see the inner roots too.
            match me {
                MemberExpression::StaticMemberExpression(m) => {
                    self.visit_expression(&m.object);
                }
                MemberExpression::ComputedMemberExpression(m) => {
                    self.visit_expression(&m.object);
                    self.visit_expression(&m.expression);
                }
                MemberExpression::PrivateFieldExpression(m) => {
                    self.visit_expression(&m.object);
                }
            }
        }
        // Lowered conversions (String(x), parseInt(...)): the bare callee
        // is allowed here so the bare-builtin rule stays quiet for it.
        if let Expression::Identifier(id) = &e.callee {
            if CONVERSION_CALLS.contains(&id.name.as_str()) {
                self.allowed_calls.insert(e.callee.span().start);
            }
        }
        for arg in &e.arguments {
            self.visit_argument(arg);
        }
    }
    fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee {
            let name = id.name.as_str();
            if matches!(name, "Map" | "Set" | "URL" | "URLSearchParams")
                && self.unresolved.contains(&id.span.start)
            {
                self.allowed_new_callees.insert(id.span.start);
            }
        }
        if let Some(me) = e.callee.as_member_expression() {
            let root = match me {
                MemberExpression::StaticMemberExpression(s) => direct_member_root(&s.object),
                MemberExpression::ComputedMemberExpression(c) => direct_member_root(&c.object),
                MemberExpression::PrivateFieldExpression(_) => None,
            };
            self.check_root(root, (me.span().start, me.span().end), member_prop_label(me));
        }
        for arg in &e.arguments {
            self.visit_argument(arg);
        }
    }
    fn visit_chain_expression(&mut self, e: &ChainExpression<'a>) {
        match &e.expression {
            ChainElement::CallExpression(call) => {
                if let Some(me) = call.callee.as_member_expression() {
                    let root = match me {
                        MemberExpression::StaticMemberExpression(s) => {
                            direct_member_root(&s.object)
                        }
                        MemberExpression::ComputedMemberExpression(c) => {
                            direct_member_root(&c.object)
                        }
                        MemberExpression::PrivateFieldExpression(_) => None,
                    };
                    self.check_root(root, (me.span().start, me.span().end), member_prop_label(me));
                }
                for arg in &call.arguments {
                    self.visit_argument(arg);
                }
            }
            _ => {
                if let Some(me) = e.expression.as_member_expression() {
                    let root = match me {
                        MemberExpression::StaticMemberExpression(s) => {
                            direct_member_root(&s.object)
                        }
                        MemberExpression::ComputedMemberExpression(c) => {
                            direct_member_root(&c.object)
                        }
                        MemberExpression::PrivateFieldExpression(_) => None,
                    };
                    self.check_root(root, (e.span.start, e.span.end), member_prop_label(me));
                }
            }
        }
    }
}

fn check_js_members(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    // Bare builtin roots that are direct `typeof` operands or `instanceof`
    // right-hand sides are owned by `check_js_operators` (which knows the
    // supported set) instead of the generic unsupported-member rule.
    struct OperatorBareVisitor {
        spans: HashSet<u32>,
    }
    impl<'a> Visit<'a> for OperatorBareVisitor {
        fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
            if e.operator == UnaryOperator::Typeof {
                if let Some(id) = direct_identifier(&e.argument) {
                    self.spans.insert(id.span.start);
                }
            }
            oxc_ast_visit::walk::walk_unary_expression(self, e);
        }
        fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
            if e.operator == BinaryOperator::Instanceof {
                if let Some(id) = direct_identifier(&e.right) {
                    self.spans.insert(id.span.start);
                }
            }
            oxc_ast_visit::walk::walk_binary_expression(self, e);
        }
    }
    fn direct_identifier<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b IdentifierReference<'a>> {
        match expr {
            Expression::Identifier(id) => Some(id),
            Expression::ParenthesizedExpression(p) => direct_identifier(&p.expression),
            Expression::TSAsExpression(a) => direct_identifier(&a.expression),
            Expression::TSSatisfiesExpression(s) => direct_identifier(&s.expression),
            Expression::TSNonNullExpression(n) => direct_identifier(&n.expression),
            Expression::TSTypeAssertion(t) => direct_identifier(&t.expression),
            Expression::TSInstantiationExpression(i) => direct_identifier(&i.expression),
            _ => None,
        }
    }
    let mut operator_bare = OperatorBareVisitor { spans: HashSet::new() };
    operator_bare.visit_program(program);

    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut unresolved = HashSet::new();
    let mut bare: Vec<(&str, Vec<Span>)> = Vec::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        let mut spans = Vec::new();
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            let span = semantic.nodes().get_node(node_id).span();
            unresolved.insert(span.start);
            spans.push(span);
        }
        bare.push((atom, spans));
    }
    let promise_bindings = collect_promise_bindings(program, scoping);
    let promise = collect_promise_statics(program, scoping, &promise_bindings);
    let PromiseStaticInfo { recognized: promise_calls, errors: promise_errors, .. } = promise;
    let mut visitor = JsMemberVisitor {
        unresolved,
        members: Vec::new(),
        allowed_calls: HashSet::new(),
        allowed_new_callees: HashSet::new(),
        allowed_promise_calls: promise_calls,
        out: Vec::new(),
    };
    visitor.visit_program(program);
    let skip = collect_skip_spans(program);
    let mut out = Vec::new();
    for (start, message, hint) in &promise_errors {
        let (line, col) = offset_to_line_col_fast(offsets, *start);
        out.push(LintError {
            severity: "error".into(),
            code: "mx-js-syntax".into(),
            message: message.clone(),
            suggestion: Some(hint.clone()),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    for (start, root, label) in &visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, *start);
        let suggestion = if root == "console" {
            "Use console.log/warn/error/info/debug/assert instead".to_string()
        } else if root == "Promise" {
            "Await a runtime task (`fetch(...)`) or use `new Promise(...)`".to_string()
        } else {
            "Replace with runtime-type methods or plain operators (docs/javascript/types.md)"
                .to_string()
        };
        out.push(LintError {
            severity: "error".into(),
            code: "mx-js-member".into(),
            message: format!("Unsupported member `{label}` — no native counterpart"),
            suggestion: Some(suggestion),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    // Bare references (`const f = JSON`): same rule, root-only label.
    // `console` alone is fine — only unknown methods are flagged above.
    for (name, spans) in bare {
        if !UNSUPPORTED_JS_ROOTS.contains(&name) {
            continue;
        }
        // Lowered conversion calls (String(x), Number(x), parseInt(...)):
        // the callee span is recorded by the visitor, not an error.
        for span in spans {
            if CONVERSION_CALLS.contains(&name) && visitor.allowed_calls.contains(&span.start) {
                continue;
            }
            if matches!(name, "Map" | "Set" | "URL" | "URLSearchParams")
                && visitor.allowed_new_callees.contains(&span.start)
            {
                continue;
            }
            if operator_bare.spans.contains(&span.start) {
                continue;
            }
            if skip.intrinsics.contains(&span.start) {
                continue;
            }
            if skip.tags.contains(&span.start) {
                continue;
            }
            if skip.type_ranges.iter().any(|(s, e)| span.start >= *s && span.end <= *e) {
                continue;
            }
            if visitor.members.iter().any(|(s, e)| span.start >= *s && span.end <= *e) {
                continue;
            }
            let (line, col) = offset_to_line_col_fast(offsets, span.start);
            out.push(LintError {
                severity: "error".into(),
                code: "mx-js-member".into(),
                message: format!("Unsupported builtin `{name}` — no native counterpart"),
                suggestion: Some(
                    "Replace with runtime-type methods or plain operators (docs/javascript/types.md)"
                        .to_string(),
                ),
                file_path: file_path.into(),
                line,
                col,
            });
        }
    }
    out
}

/// `mx-js-op`: operators the C++ translator cannot emit. `>>>`/`>>>=` and
/// `void`/`delete` have no C++ counterpart. `typeof` and `instanceof` are
/// lowered (runtime tags/class tokens), but operands that cannot be
/// represented — type-only bindings, enums, namespaces, unsupported
/// constructors, non-identifier right-hand sides — are rejected here.
/// `in` lowers to `js_has_property` and stays allowed. `**`/`**=` and the
/// logical assignments lower through runtime helpers.
/// Builtin constructors that `instanceof` can compare against.
const INSTANCEOF_BUILTINS: &[&str] = &[
    "Object",
    "Array",
    "Function",
    "String",
    "Number",
    "Boolean",
    "Date",
    "RegExp",
    "Map",
    "Set",
    "URL",
    "URLSearchParams",
];

/// Globals whose `typeof` tag is statically known and representable.
const TYPEOF_SUPPORTED_GLOBALS: &[&str] = &[
    "undefined",
    "NaN",
    "Infinity",
    "console",
    "Object",
    "Array",
    "Function",
    "String",
    "Number",
    "Boolean",
    "Date",
    "RegExp",
    "Map",
    "Set",
    "URL",
    "URLSearchParams",
    "Promise",
    "Error",
    "fetch",
    "setTimeout",
    "setInterval",
    "clearTimeout",
    "clearInterval",
    "requestAnimationFrame",
    "cancelAnimationFrame",
    "parseInt",
    "parseFloat",
    "isNaN",
    "isFinite",
    "encodeURI",
    "encodeURIComponent",
    "decodeURI",
    "decodeURIComponent",
    "atob",
    "btoa",
    "structuredClone",
    "queueMicrotask",
    "crypto",
];

/// What the declarations prove about a `delete` receiver's runtime shape.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeleteReceiverKind {
    PlainObject,
    Array,
    Other,
}

/// Classify a binding from its initializer and annotation. Object literals
/// and `{}` / `object` annotations lower to `JsObject`; everything else is
/// unproven (params, class instances, records, reassigned bindings).
fn delete_receiver_kind(d: &VariableDeclarator<'_>) -> DeleteReceiverKind {
    if let Some(init) = &d.init {
        match unwrap_ts_expr(init) {
            Expression::ObjectExpression(_) => return DeleteReceiverKind::PlainObject,
            Expression::ArrayExpression(_) => return DeleteReceiverKind::Array,
            _ => {}
        }
    }
    let Some(annotation) = &d.type_annotation else {
        return DeleteReceiverKind::Other;
    };
    match &annotation.type_annotation {
        TSType::TSTypeLiteral(_) | TSType::TSObjectKeyword(_) => DeleteReceiverKind::PlainObject,
        TSType::TSArrayType(_) => DeleteReceiverKind::Array,
        _ => DeleteReceiverKind::Other,
    }
}

fn check_js_operators(
    program: &Program,
    file_path: &str,
    offsets: &[usize],
    imported_classes: &HashSet<String>,
    imported_enums: &HashMap<String, MxEnum>,
) -> Vec<LintError> {
    fn strip<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
        match expr {
            Expression::ParenthesizedExpression(p) => strip(&p.expression),
            Expression::TSAsExpression(a) => strip(&a.expression),
            Expression::TSSatisfiesExpression(s) => strip(&s.expression),
            Expression::TSNonNullExpression(n) => strip(&n.expression),
            Expression::TSTypeAssertion(t) => strip(&t.expression),
            Expression::TSInstantiationExpression(i) => strip(&i.expression),
            _ => expr,
        }
    }
    fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    }
    /// Root identifier of a member chain (`lib` in `lib.a.b`).
    fn member_root<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b IdentifierReference<'a>> {
        let mut current = strip(expr);
        loop {
            match current {
                Expression::StaticMemberExpression(m) => current = strip(&m.object),
                Expression::ComputedMemberExpression(m) => current = strip(&m.object),
                Expression::Identifier(id) => return Some(id),
                _ => return None,
            }
        }
    }
    /// Dotted name of a member chain rooted at a namespace alias
    /// (`lib.token`, `lib.Kind.Red`). `None` for other roots.
    fn namespace_dotted(
        expr: &Expression<'_>,
        aliases: &HashMap<SymbolId, String>,
        scoping: &Scoping,
    ) -> Option<String> {
        let mut parts = Vec::new();
        let mut current = strip(expr);
        loop {
            match current {
                Expression::StaticMemberExpression(m) => {
                    parts.push(m.property.name.to_string());
                    current = strip(&m.object);
                }
                Expression::Identifier(id) => {
                    let symbol = symbol_of(scoping, id)?;
                    let alias = aliases.get(&symbol)?;
                    parts.push(alias.clone());
                    parts.reverse();
                    return Some(parts.join("."));
                }
                _ => return None,
            }
        }
    }

    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    // Namespace import bindings, keyed by symbol so shadowed locals with
    // the same name are never mistaken for the namespace.
    let mut namespaces: HashMap<SymbolId, String> = HashMap::new();
    for stmt in &program.body {
        let Statement::ImportDeclaration(d) = stmt else { continue };
        if matches!(d.import_kind, ImportOrExportKind::Type)
            || !is_source_module(d.source.value.as_str())
        {
            continue;
        }
        let Some(specifiers) = &d.specifiers else { continue };
        for spec in specifiers {
            let ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) = spec else {
                continue;
            };
            if let Some(symbol) = ns.local.symbol_id.get() {
                namespaces.insert(symbol, ns.local.name.to_string());
            }
        }
    }
    // Every identifier that is the root of a member chain. A namespace
    // binding is only meaningful there (`lib.x`); bare uses have no C++.
    let mut member_roots: HashSet<u32> = HashSet::new();
    struct RootCollector<'r> {
        out: &'r mut HashSet<u32>,
    }
    impl<'a> Visit<'a> for RootCollector<'_> {
        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            if let Some(root) = member_root(&m.object) {
                self.out.insert(root.span.start);
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, m);
        }
        fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
            if let Some(root) = member_root(&m.object) {
                self.out.insert(root.span.start);
            }
            oxc_ast_visit::walk::walk_computed_member_expression(self, m);
        }
        fn visit_jsx_member_expression(&mut self, m: &JSXMemberExpression<'a>) {
            let mut object = &m.object;
            loop {
                match object {
                    JSXMemberExpressionObject::IdentifierReference(id) => {
                        self.out.insert(id.span.start);
                        break;
                    }
                    JSXMemberExpressionObject::MemberExpression(inner) => {
                        object = &inner.object;
                    }
                    JSXMemberExpressionObject::ThisExpression(_) => break,
                }
            }
            oxc_ast_visit::walk::walk_jsx_member_expression(self, m);
        }
    }
    Visit::visit_program(&mut RootCollector { out: &mut member_roots }, program);
    // `delete` is only sound on plain objects: arrays cannot represent
    // holes, and class/unknown receivers may not even be JsObject. Record
    // what each binding's declarations prove, plus bindings reassigned
    // anywhere (whose later shape we cannot see).
    let mut delete_receivers: HashMap<SymbolId, DeleteReceiverKind> = HashMap::new();
    let mut written_receivers: HashSet<SymbolId> = HashSet::new();
    struct DeleteReceiverScan<'s> {
        scoping: &'s Scoping,
        kinds: &'s mut HashMap<SymbolId, DeleteReceiverKind>,
        written: &'s mut HashSet<SymbolId>,
    }
    impl<'a> Visit<'a> for DeleteReceiverScan<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(symbol) = id.symbol_id.get() {
                    self.kinds.entry(symbol).or_insert_with(|| delete_receiver_kind(d));
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if let Some(symbol) = symbol_of(self.scoping, id) {
                if let Some(reference) = id.reference_id.get() {
                    if self.scoping.get_reference(reference).flags().contains(ReferenceFlags::Write)
                    {
                        self.written.insert(symbol);
                    }
                }
            }
            oxc_ast_visit::walk::walk_identifier_reference(self, id);
        }
    }
    Visit::visit_program(
        &mut DeleteReceiverScan {
            scoping: &scoping,
            kinds: &mut delete_receivers,
            written: &mut written_receivers,
        },
        program,
    );

    struct Visitor<'s> {
        scoping: &'s Scoping,
        imported_classes: &'s HashSet<String>,
        imported_enums: &'s HashMap<String, MxEnum>,
        namespaces: &'s HashMap<SymbolId, String>,
        member_roots: &'s HashSet<u32>,
        delete_receivers: &'s HashMap<SymbolId, DeleteReceiverKind>,
        written_receivers: &'s HashSet<SymbolId>,
        // (span start, message, hint)
        out: Vec<(u32, String, String)>,
    }
    impl<'a> Visitor<'_> {
        fn push(&mut self, start: u32, message: impl Into<String>, hint: impl Into<String>) {
            self.out.push((start, message.into(), hint.into()));
        }

        /// `delete` is sound only for `obj.key` / `obj[key]` where `obj` is
        /// a binding proven to hold a plain object and never reassigned.
        fn check_delete(&mut self, e: &UnaryExpression<'a>) {
            let target = strip(&e.argument);
            let key_desc = match target {
                Expression::StaticMemberExpression(m) => m.property.name.to_string(),
                Expression::ComputedMemberExpression(_) => "[…]".to_string(),
                _ => String::new(),
            };
            let receiver = match target {
                Expression::StaticMemberExpression(m) => &m.object,
                Expression::ComputedMemberExpression(m) => &m.object,
                Expression::Identifier(_) => {
                    self.push(
                        e.span.start,
                        "`delete` on a variable binding is not supported",
                        "Only object properties can be deleted (`delete obj.key`)",
                    );
                    return;
                }
                _ => {
                    self.push(
                        e.span.start,
                        "`delete` supports only `obj.key` or `obj[key]` on a plain object binding",
                        "Assign the object to a const first, then delete its properties",
                    );
                    return;
                }
            };
            let Expression::Identifier(id) = strip(receiver) else {
                self.push(
                    e.span.start,
                    "`delete` requires the property to be read directly from an object binding",
                    "Delete the property in a separate statement (`delete obj.key`)",
                );
                return;
            };
            let Some(symbol) = symbol_of(self.scoping, id) else {
                self.push(
                    e.span.start,
                    format!(
                        "`delete {}.{}` is not supported: `{}` is not a plain object binding",
                        id.name, key_desc, id.name
                    ),
                    "Initialize it with an object literal (`const obj = { ... }`) first",
                );
                return;
            };
            if self.written_receivers.contains(&symbol) {
                self.push(
                    e.span.start,
                    format!(
                        "`delete` requires `{}` to be a binding that is never reassigned",
                        id.name
                    ),
                    "Declare a dedicated const object for the property, or annotate it `{}` / `object`",
                );
                return;
            }
            match self.delete_receivers.get(&symbol) {
                Some(DeleteReceiverKind::PlainObject) => {}
                Some(DeleteReceiverKind::Array) => self.push(
                    e.span.start,
                    format!(
                        "`delete` on an array element is not supported: `{}` is an array and Morph arrays have no holes",
                        id.name
                    ),
                    "Use `arr.splice(index, 1)` to remove an element, or `arr.filter(...)` to build a new one",
                ),
                Some(DeleteReceiverKind::Other) | None => self.push(
                    e.span.start,
                    format!("`delete` requires `{}` to be a plain object binding", id.name),
                    "Initialize it with an object literal (`const obj = { ... }`) or annotate it `{}` / `object`",
                ),
            }
        }

        fn check_instanceof_namespace(&mut self, rhs: &Expression<'a>, start: u32) {
            let Some(key) = namespace_dotted(rhs, self.namespaces, self.scoping) else {
                self.push(
                    start,
                    "`instanceof` requires a class identifier on the right-hand side",
                    "Use `value instanceof SomeClass` or a supported builtin constructor",
                );
                return;
            };
            if self.imported_classes.contains(&key) {
                return;
            }
            let root = key.split('.').next().unwrap_or(&key);
            self.push(
                start,
                format!(
                    "`instanceof {key}` is not supported: `{key}` is not a class export of `{root}`"
                ),
                "Import the class by name, or use a class the namespace exports",
            );
        }

        fn check_namespace_write(
            &mut self,
            target: Option<&SimpleAssignmentTarget<'a>>,
            start: u32,
        ) {
            let Some(target) = target else { return };
            let Some(key) = self.assigned_namespace_key(target) else { return };
            self.push(
                start,
                format!("`{key}` is a namespace member and cannot be assigned"),
                "Imported namespace bindings are read-only; copy the value into a local first",
            );
        }

        fn assigned_namespace_key(&self, target: &SimpleAssignmentTarget<'a>) -> Option<String> {
            match target {
                SimpleAssignmentTarget::StaticMemberExpression(m) => {
                    let base = namespace_dotted(&m.object, self.namespaces, self.scoping)?;
                    Some(format!("{base}.{}", m.property.name))
                }
                SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                    namespace_dotted(&m.object, self.namespaces, self.scoping)
                }
                SimpleAssignmentTarget::TSAsExpression(a) => {
                    let expr = strip(&a.expression);
                    namespace_dotted(expr, self.namespaces, self.scoping)
                }
                SimpleAssignmentTarget::TSSatisfiesExpression(a) => {
                    let expr = strip(&a.expression);
                    namespace_dotted(expr, self.namespaces, self.scoping)
                }
                SimpleAssignmentTarget::TSNonNullExpression(a) => {
                    let expr = strip(&a.expression);
                    namespace_dotted(expr, self.namespaces, self.scoping)
                }
                SimpleAssignmentTarget::TSTypeAssertion(a) => {
                    let expr = strip(&a.expression);
                    namespace_dotted(expr, self.namespaces, self.scoping)
                }
                _ => None,
            }
        }

        fn check_instanceof_rhs(&mut self, id: &IdentifierReference<'a>, start: u32) {
            let name = id.name.as_str();
            let Some(symbol) = symbol_of(self.scoping, id) else {
                if !INSTANCEOF_BUILTINS.contains(&name) {
                    self.push(
                        start,
                        format!("`instanceof {name}` has no runtime counterpart"),
                        "Right-hand side must be a class name or one of: Object, Array, Function, String, Number, Boolean, Date, RegExp, Map, Set, URL, URLSearchParams",
                    );
                }
                return;
            };
            let flags = self.scoping.symbol_flags(symbol);
            if flags.is_class() && !flags.contains(SymbolFlags::TypeImport) {
                return;
            }
            if flags.contains(SymbolFlags::Import) && self.imported_classes.contains(name) {
                return;
            }
            let what = if flags.contains(SymbolFlags::Interface) {
                "an interface"
            } else if flags.intersects(SymbolFlags::RegularEnum | SymbolFlags::ConstEnum) {
                "an enum"
            } else if flags.contains(SymbolFlags::TypeAlias) {
                "a type alias"
            } else if flags.intersects(SymbolFlags::TypeImport | SymbolFlags::TypeParameter) {
                "a type-only binding"
            } else if flags.intersects(SymbolFlags::NamespaceModule | SymbolFlags::ValueModule) {
                "a namespace"
            } else {
                "a value binding"
            };
            self.push(
                start,
                format!("`instanceof {name}` is not supported: `{name}` is {what}"),
                "Use a class declared or imported in this module, or a supported builtin constructor",
            );
        }

        fn check_typeof_operand(&mut self, operand: &Expression<'a>, start: u32) {
            let operand = strip(operand);
            if let Expression::StaticMemberExpression(_) = operand {
                let Some(key) = namespace_dotted(operand, self.namespaces, self.scoping) else {
                    return;
                };
                if self.imported_enums.contains_key(&key) {
                    self.push(
                        start,
                        format!("`typeof {key}` cannot be emitted: `{key}` is an enum"),
                        "Enums inline to their member values and have no runtime object",
                    );
                }
                return;
            }
            let Expression::Identifier(id) = operand else {
                return;
            };
            let name = id.name.as_str();
            if let Some(symbol) = symbol_of(self.scoping, id) {
                let flags = self.scoping.symbol_flags(symbol);
                if flags.intersects(
                    SymbolFlags::Interface | SymbolFlags::TypeAlias | SymbolFlags::TypeParameter,
                ) || flags.intersects(SymbolFlags::RegularEnum | SymbolFlags::ConstEnum)
                {
                    self.push(
                        start,
                        format!("`typeof {name}` cannot be emitted: `{name}` is a type, not a value"),
                        "Enums inline to their member values and interfaces/types have no runtime object",
                    );
                } else if flags.contains(SymbolFlags::TypeImport) {
                    self.push(
                        start,
                        format!(
                            "`typeof {name}` cannot be emitted: `{name}` is a type-only import"
                        ),
                        "Import the value normally, or remove the `type` modifier",
                    );
                } else if flags.intersects(SymbolFlags::NamespaceModule | SymbolFlags::ValueModule)
                    && !flags.intersects(SymbolFlags::Class | SymbolFlags::Function)
                {
                    self.push(
                        start,
                        format!("`typeof {name}` cannot be emitted: `{name}` is a namespace"),
                        "Reference a concrete exported value instead",
                    );
                }
                return;
            }
            if TYPEOF_SUPPORTED_GLOBALS.contains(&name) {
                return;
            }
            if UNSUPPORTED_JS_ROOTS.contains(&name) {
                self.push(
                    start,
                    format!("`typeof {name}` is not supported: `{name}` has no native counterpart"),
                    "Use variables, classes, functions, or the supported runtime globals",
                );
            }
        }
    }
    impl<'a> Visit<'a> for Visitor<'_> {
        fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
            if e.operator == BinaryOperator::Instanceof {
                let right = strip(&e.right);
                match right {
                    Expression::Identifier(id) => self.check_instanceof_rhs(id, e.span.start),
                    Expression::StaticMemberExpression(_) => {
                        self.check_instanceof_namespace(right, e.span.start);
                    }
                    _ => self.push(
                        e.span.start,
                        "`instanceof` requires a class identifier on the right-hand side",
                        "Use `value instanceof SomeClass` or a supported builtin constructor",
                    ),
                }
            }
            oxc_ast_visit::walk::walk_binary_expression(self, e);
        }
        fn visit_assignment_expression(&mut self, e: &AssignmentExpression<'a>) {
            self.check_namespace_write(e.left.as_simple_assignment_target(), e.span.start);
            oxc_ast_visit::walk::walk_assignment_expression(self, e);
        }
        fn visit_update_expression(&mut self, e: &UpdateExpression<'a>) {
            self.check_namespace_write(Some(&e.argument), e.span.start);
            oxc_ast_visit::walk::walk_update_expression(self, e);
        }
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if let Some(symbol) = symbol_of(self.scoping, id) {
                if let Some(alias) = self.namespaces.get(&symbol) {
                    if !self.member_roots.contains(&id.span.start) {
                        self.push(
                            id.span.start,
                            format!(
                                "`{alias}` is a namespace import; only member access is supported"
                            ),
                            "Reference a concrete export (`ns.name`) instead of the namespace object",
                        );
                    }
                }
            }
            oxc_ast_visit::walk::walk_identifier_reference(self, id);
        }
        fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
            match e.operator {
                UnaryOperator::Typeof => self.check_typeof_operand(&e.argument, e.span.start),
                UnaryOperator::Delete => self.check_delete(e),
                _ => {}
            }
            oxc_ast_visit::walk::walk_unary_expression(self, e);
        }
    }
    let mut visitor = Visitor {
        scoping,
        imported_classes,
        imported_enums,
        namespaces: &namespaces,
        member_roots: &member_roots,
        delete_receivers: &delete_receivers,
        written_receivers: &written_receivers,
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor
        .out
        .iter()
        .map(|(start, message, hint)| {
            let (line, col) = offset_to_line_col_fast(offsets, *start);
            LintError {
                severity: "error".into(),
                code: "mx-js-op".into(),
                message: message.clone(),
                suggestion: Some(hint.clone()),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

/// C++ keywords that can appear as JS identifiers or as member/property
/// names. A binding emits an identifier the C++ compiler rejects
/// (`auto double`); a class field or method named `delete` fails the same
/// way, even though `delete` is a legal JS property key.
pub(crate) const CPP_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "and",
    "and_eq",
    "asm",
    "auto",
    "bitand",
    "bitor",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "char8_t",
    "char16_t",
    "char32_t",
    "class",
    "co_await",
    "co_return",
    "co_yield",
    "compl",
    "concept",
    "const",
    "const_cast",
    "consteval",
    "constexpr",
    "constinit",
    "continue",
    "decltype",
    "default",
    "delete",
    "do",
    "double",
    "dynamic_cast",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "float",
    "for",
    "friend",
    "goto",
    "if",
    "import",
    "inline",
    "int",
    "long",
    "module",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "not",
    "not_eq",
    "nullptr",
    "operator",
    "or",
    "or_eq",
    "private",
    "protected",
    "public",
    "register",
    "reinterpret_cast",
    "requires",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "static_cast",
    "struct",
    "switch",
    "template",
    "this",
    "thread_local",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "unsigned",
    "using",
    "virtual",
    "void",
    "volatile",
    "wchar_t",
    "while",
    "xor",
    "xor_eq",
];

/// `mx-js-syntax`: syntax constructs the translator cannot handle. Every
/// entry below was verified to produce uncompilable C++ or silently
/// dropped code (see the translator probes, not the stale coverage doc:
/// `?.`, destructuring, for-of/in, spreads in *arrays* and getters all
/// lower correctly and stay allowed).
struct JsSyntaxVisitor<'s> {
    // (span start, construct text, hint)
    out: Vec<(u32, &'static str, &'static str)>,
    function_symbols: &'s HashSet<SymbolId>,
    /// Declaration shapes for function-valued bindings referenced by
    /// object literal properties.
    function_shapes: &'s HashMap<SymbolId, FunctionShape>,
    scoping: &'s Scoping,
    /// Class expressions directly assigned to a `const`/`let` binding;
    /// those lower to a named class declaration.
    class_expression_starts: &'s HashSet<u32>,
    /// `.then`/`.catch` call spans that lower to an inline `co_await`
    /// chain (statement-level `fetch(...).then(...).catch(...)` inside an
    /// async function). Everything else keeps the Part 0 rejection.
    allowed_then_chains: &'s HashSet<u32>,
    /// Top-level rest-function symbols and their fixed-parameter counts.
    rest_functions: &'s HashMap<SymbolId, usize>,
    /// Top-level classes whose constructor has a rest parameter.
    rest_constructors: &'s HashMap<SymbolId, usize>,
    /// Rest-parameter spans that belong to supported module helpers or
    /// constructors. Every other rest declaration stays rejected.
    allowed_rest_spans: &'s HashSet<u32>,
    /// Identifier spans where a rest callable is used as a first-class
    /// value on purpose: `on*` handler refs and `export default f`.
    allowed_rest_value_spans: &'s HashSet<u32>,
    /// Identifiers already consumed as a direct callee or `new` target.
    consumed_rest_refs: HashSet<u32>,
    /// Depth of JSX expression containers translated as raw render
    /// expressions (children, conditions, list sources). Those translations
    /// have no callable metadata, so rest calls there are rejected.
    raw_jsx_depth: usize,
    /// Depth inside a JSX `on*` attribute value. Handler capture lowers to
    /// a snippet that keeps the full callable metadata, so rest calls are
    /// allowed there.
    jsx_attr_depth: usize,
    /// Function nesting depth. Module-scope global initializers are
    /// emitted before function definitions, so a stored function reference
    /// there needs a declared return type.
    function_depth: usize,
    /// Nearest non-arrow function frames for `arguments`. Arrows inherit
    /// the enclosing frame because they capture its `arguments`.
    arguments_frames: Vec<ArgumentsFrame>,
    /// While inside a function/arrow parameter list: `arguments` there
    /// has no synthetic local in our lowering.
    parameter_depth: usize,
    /// While walking `super(...)` arguments, which lower into the C++
    /// constructor initializer list before the body's `arguments` exists.
    super_call_depth: usize,
    /// `import.meta` occurrences that are the base of `.env`, the only
    /// supported build-time form.
    allowed_import_meta: &'s HashSet<u32>,
}

/// Collect class expressions that appear directly as a `const`/`let`
/// initializer (through parentheses and TS wrappers). Only those have a
/// well-defined C++ class name; every other position stays rejected.
struct AllowedClassExpressions {
    starts: HashSet<u32>,
    /// Class expressions inside a function body lower to a local C++ class
    /// whose metadata cannot follow the value out of the function. Only
    /// module-scope initializers get a module-visible class definition.
    function_depth: usize,
}

fn unwrap_class_expression<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b Class<'a>> {
    match expr {
        Expression::ClassExpression(class) => Some(class),
        Expression::ParenthesizedExpression(p) => unwrap_class_expression(&p.expression),
        Expression::TSAsExpression(a) => unwrap_class_expression(&a.expression),
        Expression::TSSatisfiesExpression(s) => unwrap_class_expression(&s.expression),
        Expression::TSNonNullExpression(n) => unwrap_class_expression(&n.expression),
        Expression::TSTypeAssertion(t) => unwrap_class_expression(&t.expression),
        _ => None,
    }
}

impl<'a> Visit<'a> for AllowedClassExpressions {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.function_depth += 1;
        oxc_ast_visit::walk::walk_function(self, function, flags);
        self.function_depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        self.function_depth += 1;
        oxc_ast_visit::walk::walk_arrow_function_expression(self, function);
        self.function_depth -= 1;
    }

    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        if self.function_depth == 0
            && matches!(decl.kind, VariableDeclarationKind::Const | VariableDeclarationKind::Let)
        {
            for d in &decl.declarations {
                if let Some(init) = &d.init {
                    if let Some(class) = unwrap_class_expression(init) {
                        self.starts.insert(class.span.start);
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declaration(self, decl);
    }
}

/// Function-local classes are emitted in place, but the module-wide
/// class metadata table is keyed by the JS-visible class name. Two
/// different local classes with the same name (or a local class shadowing
/// a module-scope class) would merge field/accessor shapes that belong to
/// different C++ types. Reject the collision instead of miscompiling.
#[derive(Default)]
struct LocalClassNames {
    function_depth: usize,
    top_level: HashSet<String>,
    local: HashMap<String, Vec<u32>>,
    /// Top-level functions that declare a class and return `new` instances
    /// of it. Their C++ return type is local to the function.
    local_factories: HashSet<String>,
    /// Module-scope initializers that call a top-level function directly.
    /// Resolved against `local_factories` after the walk (declarations
    /// hoist, so the factory may appear after its call site).
    module_calls: Vec<(u32, String)>,
}

/// Classes declared directly in one function plus the shape of every
/// return. Nested functions, arrows, and class bodies are skipped: their
/// returns belong to other callables.
#[derive(Default)]
struct LocalClassScan {
    classes: HashSet<String>,
    returned: Option<String>,
    saw_return: bool,
    saw_other_return: bool,
}

impl LocalClassScan {
    fn returns_new_local_class(&self) -> bool {
        self.saw_return
            && !self.saw_other_return
            && self.returned.as_ref().is_some_and(|name| self.classes.contains(name))
    }
}

impl<'a> Visit<'a> for LocalClassScan {
    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _function: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, class: &Class<'a>) {
        if let Some(id) = &class.id {
            self.classes.insert(id.name.to_string());
        }
        // Methods have their own returns; do not descend.
    }

    fn visit_return_statement(&mut self, ret: &ReturnStatement<'a>) {
        self.saw_return = true;
        let Some(arg) = &ret.argument else {
            self.saw_other_return = true;
            return;
        };
        if let Expression::NewExpression(new_expr) = unwrap_ts_expr(arg) {
            if let Expression::Identifier(id) = unwrap_ts_expr(&new_expr.callee) {
                match &self.returned {
                    None => self.returned = Some(id.name.to_string()),
                    Some(previous) if previous == id.name.as_str() => {}
                    Some(_) => self.saw_other_return = true,
                }
                return;
            }
        }
        self.saw_other_return = true;
    }
}

impl<'a> Visit<'a> for LocalClassNames {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if self.function_depth == 0 {
            if let (Some(id), Some(body)) = (&function.id, &function.body) {
                let mut scan = LocalClassScan::default();
                scan.visit_function_body(body);
                if scan.returns_new_local_class() {
                    self.local_factories.insert(id.name.to_string());
                }
            }
        }
        self.function_depth += 1;
        oxc_ast_visit::walk::walk_function(self, function, flags);
        self.function_depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        self.function_depth += 1;
        oxc_ast_visit::walk::walk_arrow_function_expression(self, function);
        self.function_depth -= 1;
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        if let Some(id) = &class.id {
            let name = id.name.to_string();
            if self.function_depth > 0 {
                self.local.entry(name).or_default().push(id.span.start);
            } else {
                self.top_level.insert(name);
            }
        }
        oxc_ast_visit::walk::walk_class(self, class);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if self.function_depth == 0 {
            if let (BindingPattern::BindingIdentifier(id), Some(init)) =
                (&declarator.id, &declarator.init)
            {
                if unwrap_class_expression(init).is_some() {
                    self.top_level.insert(id.name.to_string());
                }
                if let Expression::CallExpression(call) = unwrap_ts_expr(init) {
                    if let Expression::Identifier(callee) = unwrap_ts_expr(&call.callee) {
                        self.module_calls.push((call.span.start, callee.name.to_string()));
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, declarator);
    }
}

/// Class names whose local metadata would collide in the module-wide table.
fn local_class_conflicts(program: &Program) -> Vec<(u32, &'static str, &'static str)> {
    let mut scan = LocalClassNames::default();
    scan.visit_program(program);
    let mut out = Vec::new();
    for (name, spans) in &scan.local {
        if scan.top_level.contains(name) {
            for span in spans {
                out.push((
                    *span,
                    "a function-local class that shadows a module-scope class",
                    "Rename the local class so field and accessor metadata stays unambiguous",
                ));
            }
        } else {
            for span in spans.iter().skip(1) {
                out.push((
                    *span,
                    "a duplicate function-local class name",
                    "Rename one of the classes so field and accessor metadata stays unambiguous",
                ));
            }
        }
    }
    for (span, factory) in &scan.module_calls {
        if scan.local_factories.contains(factory) {
            out.push((
                *span,
                "a module-scope binding initialized from a function-local class factory",
                "Move the class to module scope, or initialize the binding inside a function",
            ));
        }
    }
    out.sort_by_key(|(span, _, _)| *span);
    out
}

/// `import.meta` is only supported as the base of `import.meta.env` (and
/// `import.meta.env.KEY`). Every other form stays rejected at lint time.
struct AllowedImportMeta {
    spans: HashSet<u32>,
}

impl<'a> Visit<'a> for AllowedImportMeta {
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if m.property.name.as_str() == "env" {
            if let Expression::ImportMeta(meta) = unwrap_ts_expr(&m.object) {
                self.spans.insert(meta.span.start);
            }
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, m);
    }
}

/// Collect `.then`/`.catch` calls that lower to an inline `co_await` chain.
/// Only statement-level `fetch(...)` chains inside an async function are
/// supported: the chain is flattened into `co_await fetch_response(...)`
/// followed by the callbacks, so ordering and error propagation match JS.
struct AllowedThenChains {
    starts: HashSet<u32>,
    /// `true` for the innermost function/arrow when it is async. A chain in
    /// a nested non-async arrow is rejected even inside an async function.
    function_async: Vec<bool>,
}

impl<'a> Visit<'a> for AllowedThenChains {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.function_async.push(function.r#async);
        oxc_ast_visit::walk::walk_function(self, function, flags);
        self.function_async.pop();
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        self.function_async.push(function.r#async);
        oxc_ast_visit::walk::walk_arrow_function_expression(self, function);
        self.function_async.pop();
    }

    fn visit_expression_statement(&mut self, stmt: &ExpressionStatement<'a>) {
        if self.function_async.last().copied().unwrap_or(false) {
            if let Some(spans) = supported_then_chain(&stmt.expression) {
                self.starts.extend(spans);
            }
        }
        oxc_ast_visit::walk::walk_expression_statement(self, stmt);
    }
}

/// Spans of the `.then`/`.catch` calls in a supported chain, or `None` when
/// the shape is outside the lowering. Supported: `fetch(...)` optionally
/// followed by one `.then(callback)` and one `.catch(callback)`, in that
/// order, with non-async arrow callbacks of at most one parameter.
fn supported_then_chain(expr: &Expression<'_>) -> Option<Vec<u32>> {
    // Walk outside-in, then reverse into source order before validating.
    let mut steps: Vec<(&str, u32)> = Vec::new();
    let mut cur = expr;
    loop {
        let Expression::CallExpression(call) = cur else { break };
        let Some(MemberExpression::StaticMemberExpression(member)) =
            call.callee.as_member_expression()
        else {
            break;
        };
        let prop = member.property.name.as_str();
        if prop != "then" && prop != "catch" {
            return None;
        }
        // A second `.then` argument is the onRejected callback; the inline
        // lowering cannot run it, so reject rather than drop it. Optional
        // calls have different short-circuit semantics.
        if call.optional || member.optional || call.arguments.len() != 1 {
            return None;
        }
        if !supported_then_callback(call.arguments.first()) {
            return None;
        }
        steps.push((prop, call.span.start));
        cur = &member.object;
    }
    let Expression::CallExpression(root) = cur else { return None };
    if !matches!(&root.callee, Expression::Identifier(id) if id.name.as_str() == "fetch") {
        return None;
    }
    steps.reverse();
    let supported = match steps.as_slice() {
        [(prop, _)] => matches!(*prop, "then" | "catch"),
        [(then_prop, _), (catch_prop, _)] => *then_prop == "then" && *catch_prop == "catch",
        _ => false,
    };
    supported.then(|| steps.into_iter().map(|(_, span)| span).collect())
}

fn supported_then_callback(arg: Option<&Argument<'_>>) -> bool {
    let Some(Argument::ArrowFunctionExpression(arrow)) = arg else {
        return false;
    };
    if arrow.r#async || arrow.params.rest.is_some() || arrow.params.items.len() > 1 {
        return false;
    }
    arrow
        .params
        .items
        .first()
        .is_none_or(|p| matches!(p.pattern, BindingPattern::BindingIdentifier(_)))
}

const PROMISE_STATICS: &[&str] = &["resolve", "all", "allSettled", "race", "any"];

/// The supported `Promise.<static>(...)` call behind a callee expression.
/// Optional calls and computed members stay outside the lowering.
fn promise_static_callee<'a>(call: &'a CallExpression<'a>) -> Option<&'a str> {
    if call.optional {
        return None;
    }
    let MemberExpression::StaticMemberExpression(member) = call.callee.as_member_expression()?
    else {
        return None;
    };
    if member.optional {
        return None;
    }
    let Expression::Identifier(id) = unwrap_ts_expr(&member.object) else {
        return None;
    };
    if id.name.as_str() != "Promise" {
        return None;
    }
    let prop = member.property.name.as_str();
    PROMISE_STATICS.contains(&prop).then_some(prop)
}

fn is_fetch_call(call: &CallExpression<'_>) -> bool {
    !call.optional
        && matches!(unwrap_ts_expr(&call.callee), Expression::Identifier(id) if id.name.as_str() == "fetch")
}

fn is_promise_constructor(new: &NewExpression<'_>) -> bool {
    matches!(unwrap_ts_expr(&new.callee), Expression::Identifier(id) if id.name.as_str() == "Promise")
}

fn reference_symbol(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    let reference_id = id.reference_id.get()?;
    scoping.get_reference(reference_id).symbol_id()
}

/// Symbols bound to async functions. A binding initialized from a call to
/// one of these holds pending `Result` work, not a settled value.
#[derive(Default)]
struct AsyncFunctionSymbols {
    out: HashSet<SymbolId>,
}

impl<'a> Visit<'a> for AsyncFunctionSymbols {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if function.r#async {
            if let Some(id) = &function.id {
                if let Some(symbol) = id.symbol_id.get() {
                    self.out.insert(symbol);
                }
            }
        }
        oxc_ast_visit::walk::walk_function(self, function, flags);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
            let async_fn = match unwrap_ts_expr(init) {
                Expression::ArrowFunctionExpression(f) => f.r#async,
                Expression::FunctionExpression(f) => f.r#async,
                _ => false,
            };
            if async_fn {
                if let Some(symbol) = id.symbol_id.get() {
                    self.out.insert(symbol);
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }
}

fn is_promise_type(ty: &TSType<'_>) -> bool {
    matches!(
        ty,
        TSType::TSTypeReference(reference)
            if matches!(&reference.type_name, TSTypeName::IdentifierReference(id) if id.name.as_str() == "Promise")
    )
}

/// `void` or `Promise<void>`: the generated coroutine is a fire-and-forget
/// `Task` and cannot hold a returned value.
fn is_void_return_type(ty: &TSType<'_>) -> bool {
    if matches!(ty, TSType::TSVoidKeyword(_)) {
        return true;
    }
    let TSType::TSTypeReference(reference) = ty else {
        return false;
    };
    if !matches!(&reference.type_name, TSTypeName::IdentifierReference(id) if id.name.as_str() == "Promise")
    {
        return false;
    }
    reference
        .type_arguments
        .as_ref()
        .and_then(|args| args.params.first())
        .is_some_and(|inner| matches!(inner, TSType::TSVoidKeyword(_)))
}

fn async_call_result(
    call: &CallExpression<'_>,
    scoping: &Scoping,
    async_fns: &HashSet<SymbolId>,
) -> bool {
    match unwrap_ts_expr(&call.callee) {
        Expression::Identifier(id) => {
            reference_symbol(scoping, id).is_some_and(|symbol| async_fns.contains(&symbol))
        }
        Expression::ArrowFunctionExpression(f) => f.r#async,
        Expression::FunctionExpression(f) => f.r#async,
        _ => false,
    }
}

#[derive(Default)]
struct PromiseBindings {
    /// Bindings known to hold an already-resolved promise (`Promise.resolve`,
    /// `new Promise`). Their value can be copied by `promise_resolve`.
    resolved: HashSet<SymbolId>,
    /// Bindings known to hold pending work (`fetch`, combinators). Copying
    /// their frame would lose the eventual value, so `Promise.resolve` on
    /// them is rejected.
    pending: HashSet<SymbolId>,
    aliases: Vec<(SymbolId, SymbolId)>,
}

impl PromiseBindings {
    fn resolve_aliases(&mut self) {
        loop {
            let mut changed = false;
            let mut remaining = Vec::new();
            for (dst, src) in self.aliases.drain(..) {
                if self.resolved.contains(&src) {
                    changed |= self.resolved.insert(dst);
                } else if self.pending.contains(&src) {
                    changed |= self.pending.insert(dst);
                } else {
                    remaining.push((dst, src));
                }
            }
            self.aliases = remaining;
            if !changed {
                break;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PromiseOrigin {
    Resolved,
    Pending,
    Alias(SymbolId),
}

fn promise_origin(
    expr: &Expression<'_>,
    scoping: &Scoping,
    async_fns: &HashSet<SymbolId>,
) -> Option<PromiseOrigin> {
    match unwrap_ts_expr(expr) {
        Expression::CallExpression(call) => {
            if is_fetch_call(call) {
                return Some(PromiseOrigin::Pending);
            }
            if let Some(prop) = promise_static_callee(call) {
                return Some(if prop == "resolve" {
                    PromiseOrigin::Resolved
                } else {
                    PromiseOrigin::Pending
                });
            }
            async_call_result(call, scoping, async_fns).then_some(PromiseOrigin::Pending)
        }
        Expression::NewExpression(new) if is_promise_constructor(new) => {
            Some(PromiseOrigin::Resolved)
        }
        Expression::Identifier(id) => reference_symbol(scoping, id).map(PromiseOrigin::Alias),
        _ => None,
    }
}

/// Track promise-valued bindings so `Promise.resolve(p)` can distinguish an
/// already-resolved promise (safe to copy) from pending `fetch` work.
struct PromiseBindingCollector<'s> {
    scoping: &'s Scoping,
    async_fns: &'s HashSet<SymbolId>,
    bindings: PromiseBindings,
}

impl PromiseBindingCollector<'_> {
    fn record(&mut self, symbol: SymbolId, origin: PromiseOrigin) {
        match origin {
            PromiseOrigin::Resolved => {
                self.bindings.pending.remove(&symbol);
                self.bindings.resolved.insert(symbol);
            }
            PromiseOrigin::Pending => {
                self.bindings.resolved.remove(&symbol);
                self.bindings.pending.insert(symbol);
            }
            PromiseOrigin::Alias(src) => {
                self.bindings.resolved.remove(&symbol);
                self.bindings.pending.remove(&symbol);
                self.bindings.aliases.push((symbol, src));
            }
        }
    }
}

impl<'a> Visit<'a> for PromiseBindingCollector<'_> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
            if let Some(symbol) = id.symbol_id.get() {
                if let Some(origin) = promise_origin(init, self.scoping, self.async_fns) {
                    self.record(symbol, origin);
                } else if d
                    .type_annotation
                    .as_ref()
                    .is_some_and(|annotation| is_promise_type(&annotation.type_annotation))
                {
                    // A `Promise<T>` annotation without a settled initializer
                    // may still be pending work; copying it would lose the
                    // eventual value.
                    self.record(symbol, PromiseOrigin::Pending);
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_formal_parameter(&mut self, param: &FormalParameter<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &param.pattern {
            if param
                .type_annotation
                .as_ref()
                .is_some_and(|annotation| is_promise_type(&annotation.type_annotation))
            {
                if let Some(symbol) = id.symbol_id.get() {
                    self.record(symbol, PromiseOrigin::Pending);
                }
            }
        }
        oxc_ast_visit::walk::walk_formal_parameter(self, param);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if a.operator == AssignmentOperator::Assign {
            if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
                if let Some(symbol) = reference_symbol(self.scoping, id) {
                    if let Some(origin) = promise_origin(&a.right, self.scoping, self.async_fns) {
                        self.record(symbol, origin);
                    } else {
                        self.bindings.resolved.remove(&symbol);
                        self.bindings.pending.remove(&symbol);
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, a);
    }
}

fn collect_promise_bindings(program: &Program, scoping: &Scoping) -> PromiseBindings {
    let mut async_fns = AsyncFunctionSymbols::default();
    async_fns.visit_program(program);
    let mut collector = PromiseBindingCollector {
        scoping,
        async_fns: &async_fns.out,
        bindings: PromiseBindings::default(),
    };
    collector.visit_program(program);
    collector.bindings.resolve_aliases();
    collector.bindings
}

fn is_promise_symbol(
    expr: &Expression<'_>,
    scoping: &Scoping,
    symbols: &HashSet<SymbolId>,
) -> bool {
    let Expression::Identifier(id) = unwrap_ts_expr(expr) else {
        return false;
    };
    reference_symbol(scoping, id).is_some_and(|symbol| symbols.contains(&symbol))
}

/// Validate the argument of `Promise.resolve(value)`. Pending promises and
/// nested awaits cannot be represented by the eager `Result` helper.
fn promise_resolve_arg_error(
    expr: &Expression<'_>,
    scoping: &Scoping,
    bindings: &PromiseBindings,
) -> Option<(&'static str, &'static str)> {
    match unwrap_ts_expr(expr) {
        Expression::AwaitExpression(_) => Some((
            "`await` inside `Promise.resolve(...)`",
            "Await the value first, then pass the resolved value",
        )),
        Expression::CallExpression(call) if is_fetch_call(call) => Some((
            "`Promise.resolve(fetch(...))`",
            "Await the fetch directly or put it inside `Promise.all([...])`",
        )),
        Expression::CallExpression(call)
            if promise_static_callee(call).is_some_and(|prop| prop != "resolve") =>
        {
            Some((
                "`Promise.resolve` of a Promise combinator",
                "Await the combinator directly instead of wrapping it",
            ))
        }
        Expression::Identifier(_) if is_promise_symbol(expr, scoping, &bindings.pending) => Some((
            "`Promise.resolve` of pending promise work",
            "Await the promise directly; only already-resolved promises can be copied",
        )),
        _ => None,
    }
}

/// Element shapes accepted by `Promise.all` / `Promise.allSettled`.
fn promise_all_element_error(
    expr: &Expression<'_>,
    scoping: &Scoping,
    bindings: &PromiseBindings,
    prop: &str,
) -> Option<(&'static str, &'static str)> {
    match unwrap_ts_expr(expr) {
        Expression::CallExpression(call) if is_fetch_call(call) => {
            if matches!(prop, "race" | "any") {
                Some((
                    "pending `fetch(...)` inside `Promise.race`/`Promise.any`",
                    "Use only already-settled values (`Promise.resolve(value)` or plain values)",
                ))
            } else {
                None
            }
        }
        Expression::CallExpression(call) => {
            let inner_prop = promise_static_callee(call)?;
            if inner_prop == "resolve" {
                match call.arguments.first() {
                    None => None,
                    Some(Argument::SpreadElement(_)) => {
                        Some(("spread arguments in `Promise.resolve(...)`", "Pass a single value"))
                    }
                    Some(arg) => arg
                        .as_expression()
                        .and_then(|expr| promise_resolve_arg_error(expr, scoping, bindings)),
                }
            } else {
                Some((
                    "a Promise combinator nested inside another combinator",
                    "Await each combinator separately and combine the values",
                ))
            }
        }
        Expression::NewExpression(new) if is_promise_constructor(new) => Some((
            "`new Promise(...)` inside a Promise combinator",
            "Use `Promise.resolve(value)` for already-settled values",
        )),
        Expression::AwaitExpression(_) => Some((
            "`await` inside a Promise combinator element",
            "Await the value before the combinator call",
        )),
        Expression::Identifier(_)
            if is_promise_symbol(expr, scoping, &bindings.resolved)
                || is_promise_symbol(expr, scoping, &bindings.pending) =>
        {
            Some((
                "a promise-valued identifier inside a Promise combinator",
                "Use `Promise.resolve(value)` or `fetch(...)` as the element",
            ))
        }
        _ => None,
    }
}

struct PromiseStaticInfo {
    /// Supported static calls: `mx-js-member` stays quiet, and the dedicated
    /// syntax check owns any remaining rejection.
    recognized: HashSet<u32>,
    /// Calls in a position the codegen lowers.
    allowed: HashSet<u32>,
    errors: Vec<(u32, String, String)>,
}

/// Return-type facts for the function/lambda currently being visited.
/// `Promise.resolve(value)` in a return position needs a value slot; a
/// fire-and-forget `Task`/`void` function has none.
#[derive(Clone, Copy)]
struct FunctionReturn {
    is_async: bool,
    is_arrow: bool,
    has_annotation: bool,
    void_annotation: bool,
}

impl FunctionReturn {
    fn function(function: &Function<'_>) -> Self {
        let annotation = function.return_type.as_ref();
        Self {
            is_async: function.r#async,
            is_arrow: false,
            has_annotation: annotation.is_some(),
            void_annotation: annotation.is_some_and(|a| is_void_return_type(&a.type_annotation)),
        }
    }

    fn arrow(function: &ArrowFunctionExpression<'_>) -> Self {
        let annotation = function.return_type.as_ref();
        Self {
            is_async: function.r#async,
            is_arrow: true,
            has_annotation: annotation.is_some(),
            void_annotation: annotation.is_some_and(|a| is_void_return_type(&a.type_annotation)),
        }
    }

    const fn cannot_hold_value(self) -> bool {
        self.void_annotation || (self.is_async && self.is_arrow && !self.has_annotation)
    }
}

/// Collect supported `Promise.resolve` calls and directly-awaited
/// combinators. `Promise.resolve` lowers anywhere an expression can; the
/// combinators lower only as the whole `await` of a const/let declaration or
/// an expression statement inside an async function.
struct PromiseStaticCollector<'s> {
    scoping: &'s Scoping,
    bindings: &'s PromiseBindings,
    functions: Vec<FunctionReturn>,
    info: PromiseStaticInfo,
    combinator_calls: Vec<(u32, String)>,
}

impl PromiseStaticCollector<'_> {
    fn async_context(&self) -> bool {
        self.functions.last().is_some_and(|function| function.is_async)
    }

    fn cannot_hold_value(&self) -> bool {
        self.functions.last().is_some_and(|function| function.cannot_hold_value())
    }

    fn validate_resolve(&mut self, call: &CallExpression<'_>) {
        if call.arguments.len() > 1 {
            self.info.errors.push((
                call.span.start,
                "`Promise.resolve` with more than one argument".into(),
                "Pass a single value".into(),
            ));
            return;
        }
        if let Some(arg) = call.arguments.first() {
            if let Argument::SpreadElement(_) = arg {
                self.info.errors.push((
                    call.span.start,
                    "spread arguments in `Promise.resolve(...)`".into(),
                    "Pass a single value".into(),
                ));
                return;
            }
            if let Some(expr) = arg.as_expression() {
                if let Some((what, hint)) =
                    promise_resolve_arg_error(expr, self.scoping, self.bindings)
                {
                    self.info.errors.push((
                        call.span.start,
                        format!("{what} cannot be lowered"),
                        hint.into(),
                    ));
                }
            }
        }
        self.info.allowed.insert(call.span.start);
    }

    fn validate_combinator(&mut self, call: &CallExpression<'_>, prop: &str) {
        let Some(expr) = call.arguments.first().and_then(Argument::as_expression) else {
            self.info.errors.push((
                call.span.start,
                format!("`Promise.{prop}` requires exactly one array literal"),
                "Pass an array literal, e.g. `Promise.all([fetch(url), 1])`".into(),
            ));
            return;
        };
        if call.arguments.len() != 1 {
            self.info.errors.push((
                call.span.start,
                format!("`Promise.{prop}` with extra arguments"),
                "Pass exactly one array literal".into(),
            ));
            return;
        }
        let Expression::ArrayExpression(array) = unwrap_ts_expr(expr) else {
            self.info.errors.push((
                call.span.start,
                format!("`Promise.{prop}` of a non-array value"),
                "Pass an array literal so the elements can be lowered in order".into(),
            ));
            return;
        };
        if matches!(prop, "race" | "any") && array.elements.is_empty() {
            self.info.errors.push((
                call.span.start,
                format!("empty `Promise.{prop}([])`"),
                "Provide at least one already-settled value".into(),
            ));
            return;
        }
        for element in &array.elements {
            let Some(expr) = element.as_expression() else {
                self.info.errors.push((
                    call.span.start,
                    format!("spread or elided element in `Promise.{prop}([...])`"),
                    "List each element explicitly".into(),
                ));
                return;
            };
            if let Some((what, hint)) =
                promise_all_element_error(expr, self.scoping, self.bindings, prop)
            {
                self.info.errors.push((
                    expr.span().start,
                    format!("{what} cannot be lowered"),
                    hint.into(),
                ));
                return;
            }
        }
        self.combinator_calls.push((call.span.start, prop.to_string()));
    }
}

fn awaited_combinator<'a>(expr: &'a Expression<'a>) -> Option<&'a CallExpression<'a>> {
    let Expression::AwaitExpression(awaited) = unwrap_ts_expr(expr) else {
        return None;
    };
    let Expression::CallExpression(call) = unwrap_ts_expr(&awaited.argument) else {
        return None;
    };
    promise_static_callee(call).filter(|prop| *prop != "resolve")?;
    Some(call)
}

impl<'a> Visit<'a> for PromiseStaticCollector<'_> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.functions.push(FunctionReturn::function(function));
        oxc_ast_visit::walk::walk_function(self, function, flags);
        self.functions.pop();
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        let context = FunctionReturn::arrow(function);
        // An expression-bodied arrow must be able to return the resolved
        // value. Fire-and-forget `Task`/`void` arrows have no value slot,
        // and an annotated arrow has no value for a zero-argument resolve.
        if let Some(Expression::CallExpression(call)) =
            function.body.as_expression().map(unwrap_ts_expr)
        {
            if promise_static_callee(call) == Some("resolve") {
                if context.cannot_hold_value() {
                    self.info.errors.push((
                        call.span.start,
                        "`Promise.resolve(...)` as an expression body of a function that returns no value"
                            .into(),
                        "Annotate the arrow `async (): Promise<T> => ...` or use an async function declaration"
                            .into(),
                    ));
                } else if context.has_annotation && call.arguments.is_empty() {
                    self.info.errors.push((
                        call.span.start,
                        "`Promise.resolve()` as an arrow expression body".into(),
                        "Return a value (`Promise.resolve(value)`) or use a block body".into(),
                    ));
                }
            }
        }
        self.functions.push(context);
        oxc_ast_visit::walk::walk_arrow_function_expression(self, function);
        self.functions.pop();
    }

    fn visit_statement(&mut self, stmt: &Statement<'a>) {
        if self.async_context() {
            if let Statement::VariableDeclaration(decl) = stmt {
                if matches!(
                    decl.kind,
                    VariableDeclarationKind::Const | VariableDeclarationKind::Let
                ) {
                    for d in &decl.declarations {
                        if let (BindingPattern::BindingIdentifier(_), Some(init)) = (&d.id, &d.init)
                        {
                            if let Some(call) = awaited_combinator(init) {
                                self.info.allowed.insert(call.span.start);
                            }
                        }
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_statement(self, stmt);
    }

    fn visit_expression_statement(&mut self, stmt: &ExpressionStatement<'a>) {
        if self.async_context() {
            if let Some(call) = awaited_combinator(&stmt.expression) {
                self.info.allowed.insert(call.span.start);
            }
        }
        oxc_ast_visit::walk::walk_expression_statement(self, stmt);
    }

    fn visit_return_statement(&mut self, stmt: &ReturnStatement<'a>) {
        // `return Promise.resolve()` has no value to adopt. A return from a
        // fire-and-forget `Task`/`void` function has no value slot either.
        if let Some(Expression::CallExpression(call)) = stmt.argument.as_ref().map(unwrap_ts_expr) {
            if promise_static_callee(call) == Some("resolve") {
                if call.arguments.is_empty() {
                    self.info.errors.push((
                        call.span.start,
                        "`return Promise.resolve()` without a value".into(),
                        "Return a value (`return Promise.resolve(value)`) or use a bare `return`"
                            .into(),
                    ));
                } else if self.cannot_hold_value() {
                    self.info.errors.push((
                        call.span.start,
                        "`return Promise.resolve(...)` from a function that returns no value"
                            .into(),
                        "Annotate the function `Promise<T>` or use an async function declaration"
                            .into(),
                    ));
                }
            }
        }
        oxc_ast_visit::walk::walk_return_statement(self, stmt);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Some(prop) = promise_static_callee(e) {
            self.info.recognized.insert(e.span.start);
            if prop == "resolve" {
                self.validate_resolve(e);
            } else {
                self.validate_combinator(e, prop);
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, e);
    }
}

fn collect_promise_statics(
    program: &Program,
    scoping: &Scoping,
    bindings: &PromiseBindings,
) -> PromiseStaticInfo {
    let mut collector = PromiseStaticCollector {
        scoping,
        bindings,
        functions: Vec::new(),
        info: PromiseStaticInfo {
            recognized: HashSet::new(),
            allowed: HashSet::new(),
            errors: Vec::new(),
        },
        combinator_calls: Vec::new(),
    };
    collector.visit_program(program);
    for (start, prop) in collector.combinator_calls {
        if !collector.info.allowed.contains(&start) {
            collector.info.errors.push((
                start,
                format!(
                    "`Promise.{prop}(...)` outside a supported await position"
                ),
                "Use it as the whole `await` of a const/let declaration or an expression statement inside an async function"
                    .to_string(),
            ));
        }
    }
    collector.info.errors.sort_by_key(|(start, _, _)| *start);
    collector.info
}

/// Trailing timer arguments are captured at scheduling time and forwarded to
/// an inline arrow callback. The callback must be able to receive them: no
/// rest parameter (Morph passes a rest array as one value) and no more
/// parameters than trailing arguments. Extras beyond the parameter list are
/// evaluated and ignored, matching JS.
fn supported_timer_args(args: &[Argument<'_>]) -> bool {
    let Some(Argument::ArrowFunctionExpression(arrow)) = args.first() else {
        return false;
    };
    if arrow.params.rest.is_some() {
        return false;
    }
    args.len().saturating_sub(2) >= arrow.params.items.len()
}

/// Spread call arguments lower only where the runtime helper is variadic:
/// `push`/`unshift`/`splice`/`concat` on arrays and `Math.min`/`Math.max`.
/// Every other call would pass the spread array as one argument, so the
/// checker rejects it instead of emitting a wrong call.
fn call_spread_supported(call: &CallExpression<'_>) -> bool {
    let Some(MemberExpression::StaticMemberExpression(member)) = call.callee.as_member_expression()
    else {
        return false;
    };
    match member.property.name.as_str() {
        "push" | "unshift" | "splice" | "concat" => true,
        "min" | "max" => {
            matches!(&member.object, Expression::Identifier(id) if id.name.as_str() == "Math")
        }
        _ => false,
    }
}

impl<'a> Visit<'a> for JsSyntaxVisitor<'_> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if id.name.as_str() == "arguments" {
            self.check_arguments_reference(id.span.start);
            return;
        }
        let Some(symbol) = self.reference_symbol(id) else {
            return;
        };
        let rest_fn = self.rest_functions.contains_key(&symbol);
        let rest_ctor = self.rest_constructors.contains_key(&symbol);
        if !rest_fn && !rest_ctor {
            return;
        }
        if self.consumed_rest_refs.contains(&id.span.start)
            || self.allowed_rest_value_spans.contains(&id.span.start)
        {
            return;
        }
        self.out.push((
            id.span.start,
            if rest_fn {
                "rest-parameter function used as a value (`f`)"
            } else {
                "class with a rest-parameter constructor used as a value"
            },
            "Call it directly; rest arguments cannot be forwarded through a function value",
        ));
    }

    fn visit_jsx_attribute(&mut self, attr: &JSXAttribute<'a>) {
        let name = match &attr.name {
            JSXAttributeName::Identifier(id) => id.name.as_str(),
            JSXAttributeName::NamespacedName(_) => "",
        };
        let is_event =
            name.len() > 2 && name.starts_with("on") && name.as_bytes()[2].is_ascii_uppercase();
        if is_event {
            self.jsx_attr_depth += 1;
            oxc_ast_visit::walk::walk_jsx_attribute(self, attr);
            self.jsx_attr_depth -= 1;
        } else {
            oxc_ast_visit::walk::walk_jsx_attribute(self, attr);
        }
    }

    fn visit_jsx_expression_container(&mut self, e: &JSXExpressionContainer<'a>) {
        // Event handler values keep full metadata through `capture_raw`'s
        // handler path; every other JSX expression is emitted by the raw
        // renderer, which has no callable metadata.
        let raw = self.jsx_attr_depth == 0;
        if raw {
            self.raw_jsx_depth += 1;
        }
        oxc_ast_visit::walk::walk_jsx_expression_container(self, e);
        if raw {
            self.raw_jsx_depth -= 1;
        }
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if self.raw_jsx_depth > 0 {
            if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
                let is_rest =
                    self.rest_symbol(id).is_some_and(|s| self.rest_functions.contains_key(&s));
                if is_rest {
                    self.out.push((
                        e.span.start,
                        "call to a rest-parameter function inside a JSX expression",
                        "Call it from a module function or an event handler, then read the result",
                    ));
                    self.consumed_rest_refs.insert(id.span.start);
                }
            }
        }
        // A direct call is the one supported use of a rest callable. Mark
        // the callee so the bare-reference pass above stays quiet.
        if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
            self.consumed_rest_refs.insert(id.span.start);
        }
        let has_spread = e.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_)));
        if has_spread && !call_spread_supported(e) && !self.rest_call_accepts_spread(e) {
            self.out.push((
                e.span.start,
                "spread call arguments (`f(...args)`)",
                "Spread into a rest-parameter function or constructor, or use push/unshift/splice/concat/Math.min/Math.max",
            ));
        }
        if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
            if let Some(fixed) = self.rest_symbol(id).and_then(|s| self.rest_functions.get(&s)) {
                if e.arguments.len() < *fixed {
                    self.out.push((
                        e.span.start,
                        "call to a rest-parameter function without its fixed arguments",
                        "Pass every fixed parameter before the values collected by `...rest`",
                    ));
                }
            }
        }
        if let Some(me) = e.callee.as_member_expression() {
            let prop = member_prop_label(me);
            if matches!(prop.as_deref(), Some("then" | "catch"))
                && !self.allowed_then_chains.contains(&e.span.start)
            {
                self.out.push((
                    e.span.start,
                    "Promise `.then`/`.catch` chains",
                    "Use `async`/`await` and `try`/`catch`; statement-level `fetch(...).then(...).catch(...)` inside an async function is supported",
                ));
            }
            if let Some((root, _)) = member_root_name(member_object(me)) {
                if root == "JSON" {
                    match prop.as_deref() {
                        Some("parse") if e.arguments.len() > 1 => {
                            self.out.push((
                                e.span.start,
                                "`JSON.parse` reviver arguments",
                                "Pass only the text; transform the parsed value afterwards",
                            ));
                        }
                        Some("stringify") if e.arguments.len() > 1 => {
                            self.out.push((
                                e.span.start,
                                "`JSON.stringify` replacer/space arguments",
                                "Pass only the value; format the result yourself",
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
            if matches!(id.name.as_str(), "setTimeout" | "setInterval")
                && e.arguments.len() > 2
                && !supported_timer_args(&e.arguments)
            {
                self.out.push((
                    e.span.start,
                    "timer callback arguments (`setTimeout(fn, ms, ...args)`)",
                    "Use an inline arrow callback with no more parameters than trailing arguments, or pass values through a closure",
                ));
            }
        }
        if matches!(&e.callee, Expression::Super(_)) {
            // `super(...)` lowers into the C++ constructor initializer list,
            // before the body's synthetic `arguments` exists.
            self.super_call_depth += 1;
            oxc_ast_visit::walk::walk_call_expression(self, e);
            self.super_call_depth -= 1;
        } else {
            oxc_ast_visit::walk::walk_call_expression(self, e);
        }
    }
    fn visit_for_in_statement(&mut self, f: &ForInStatement<'a>) {
        let pattern_binding = match &f.left {
            ForStatementLeft::VariableDeclaration(declaration) => declaration
                .declarations
                .iter()
                .any(|declarator| !matches!(&declarator.id, BindingPattern::BindingIdentifier(_))),
            _ => f.left.as_assignment_target().is_some_and(|target| {
                matches!(
                    target,
                    AssignmentTarget::ArrayAssignmentTarget(_)
                        | AssignmentTarget::ObjectAssignmentTarget(_)
                )
            }),
        };
        if pattern_binding {
            self.out.push((
                f.left.span().start,
                "`for...in` with a destructuring binding",
                "Bind the key with a plain name, then destructure the value inside the loop body",
            ));
        }
        oxc_ast_visit::walk::walk_for_in_statement(self, f);
    }
    fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
        if self.raw_jsx_depth > 0 {
            if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
                let is_rest =
                    self.rest_symbol(id).is_some_and(|s| self.rest_constructors.contains_key(&s));
                if is_rest {
                    self.out.push((
                        e.span.start,
                        "rest-parameter constructor inside a JSX expression",
                        "Construct it in a module function or an event handler, then read the result",
                    ));
                    self.consumed_rest_refs.insert(id.span.start);
                }
            }
        }
        if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
            self.consumed_rest_refs.insert(id.span.start);
        }
        let has_spread = e.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_)));
        let rest_ctor = if let Expression::Identifier(id) = unwrap_ts_expr(&e.callee) {
            self.rest_symbol(id).and_then(|s| self.rest_constructors.get(&s).copied())
        } else {
            None
        };
        let spread_ok = rest_ctor.is_some_and(|fixed| {
            e.arguments
                .iter()
                .enumerate()
                .all(|(i, arg)| !matches!(arg, Argument::SpreadElement(_)) || i >= fixed)
        });
        if has_spread && !spread_ok {
            self.out.push((
                e.span.start,
                "spread constructor arguments (`new C(...args)`)",
                "Spread into a class constructor with a rest parameter, or pass each argument explicitly",
            ));
        }
        if let Some(fixed) = rest_ctor {
            if e.arguments.len() < fixed {
                self.out.push((
                    e.span.start,
                    "constructor call without its fixed arguments",
                    "Pass every fixed constructor parameter before the values collected by `...rest`",
                ));
            }
        }
        oxc_ast_visit::walk::walk_new_expression(self, e);
    }
    fn visit_expression(&mut self, e: &Expression<'a>) {
        match e {
            Expression::YieldExpression(y) => {
                self.out.push((
                    y.span.start,
                    "`yield`",
                    "Use an explicit state machine or an array you index through",
                ));
            }
            Expression::ImportMeta(m) => {
                if !self.allowed_import_meta.contains(&m.span.start) {
                    self.out.push((
                        m.span.start,
                        "`import.meta` (only `import.meta.env.KEY` is supported)",
                        "Configure env values in morph.config.json, or pass values in through imports or constants",
                    ));
                }
            }
            Expression::ClassExpression(c)
                if !self.class_expression_starts.contains(&c.span.start) =>
            {
                self.out.push((
                    c.span.start,
                    "class expression",
                    "Use a class declaration, or a module-scope const/let initializer",
                ));
            }
            _ => {}
        }
        oxc_ast_visit::walk::walk_expression(self, e);
    }
    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if let Some(target) = a.left.as_simple_assignment_target() {
            if target_roots_at_import_meta(target) {
                self.out.push((
                    a.span.start,
                    "`import.meta.env` assignment (build-time constants are read-only)",
                    "Remove the assignment; env values are configured in morph.config.json",
                ));
            }
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, a);
    }
    fn visit_update_expression(&mut self, u: &UpdateExpression<'a>) {
        if target_roots_at_import_meta(&u.argument) {
            self.out.push((
                u.span.start,
                "`import.meta.env` update (build-time constants are read-only)",
                "Remove the update; env values are configured in morph.config.json",
            ));
        }
        oxc_ast_visit::walk::walk_update_expression(self, u);
    }
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        if f.generator {
            self.out.push((
                f.span.start,
                "generator function",
                "Use an explicit state machine or an array you index through",
            ));
            return;
        }
        self.function_depth += 1;
        self.arguments_frames.push(arguments_frame(&f.params));
        oxc_ast_visit::walk::walk_function(self, f, flags);
        self.arguments_frames.pop();
        self.function_depth -= 1;
    }
    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        self.function_depth += 1;
        // Arrows keep the nearest non-arrow frame: their `arguments` is the
        // enclosing function's array.
        oxc_ast_visit::walk::walk_arrow_function_expression(self, f);
        self.function_depth -= 1;
    }
    fn visit_formal_parameters(&mut self, params: &FormalParameters<'a>) {
        // Default initializers run before our synthetic `arguments` local
        // exists; reject reads there instead of emitting an undeclared name.
        self.parameter_depth += 1;
        oxc_ast_visit::walk::walk_formal_parameters(self, params);
        self.parameter_depth -= 1;
    }
    fn visit_with_statement(&mut self, e: &WithStatement<'a>) {
        self.out.push((
            e.span.start,
            "`with` statement",
            "Name the object explicitly instead of opening its scope",
        ));
    }
    fn visit_break_statement(&mut self, e: &BreakStatement<'a>) {
        if e.label.is_some() {
            self.out.push((
                e.span.start,
                "labeled `break`",
                "Restructure with a flag variable or an early return",
            ));
        }
    }
    fn visit_continue_statement(&mut self, e: &ContinueStatement<'a>) {
        if e.label.is_some() {
            self.out.push((
                e.span.start,
                "labeled `continue`",
                "Restructure with a flag variable or filter the loop input",
            ));
        }
    }
    fn visit_object_expression(&mut self, e: &ObjectExpression<'a>) {
        for prop in &e.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = prop {
                if let Some((what, hint)) = self.function_value_issue(p) {
                    self.out.push((p.span.start, what, hint));
                }
            }
        }
        oxc_ast_visit::walk::walk_object_expression(self, e);
    }
    fn visit_import_expression(&mut self, e: &ImportExpression<'a>) {
        self.out.push((
            e.span.start,
            "dynamic `import()`",
            "Import statically at the top of the file instead",
        ));
        oxc_ast_visit::walk::walk_import_expression(self, e);
    }
    fn visit_decorator(&mut self, e: &Decorator<'a>) {
        self.out.push((
            e.span.start,
            "decorator",
            "Inline the decorator's effect — decorators are dropped",
        ));
    }
    fn visit_declaration(&mut self, d: &Declaration<'a>) {
        if let Declaration::TSNamespaceDeclaration(n) = d {
            self.out.push((
                n.span.start,
                "`namespace` block",
                "Export plain functions and constants instead",
            ));
            return;
        }
        oxc_ast_visit::walk::walk_declaration(self, d);
    }
    fn visit_import_declaration(&mut self, d: &ImportDeclaration<'a>) {
        // Type-only imports are erased before codegen; their names never
        // become C++ bindings, so they cannot collide with keywords.
        if matches!(d.import_kind, ImportOrExportKind::Type) {
            return;
        }
        // `import * as ns` from a source module is supported: member
        // reads/calls/construction resolve to the module's C++ namespace.
        // Namespace imports from anywhere else have no lowering (the
        // runtime modules are named-binding surfaces).
        let has_namespace = d.specifiers.as_ref().is_some_and(|specs| {
            specs
                .iter()
                .any(|s| matches!(s, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)))
        });
        if has_namespace && !is_source_module(d.source.value.as_str()) {
            self.out.push((
                d.span.start,
                "`import * as` is only supported for source modules",
                "Import the names explicitly from runtime modules",
            ));
            return;
        }
        oxc_ast_visit::walk::walk_import_declaration(self, d);
    }
    fn visit_import_specifier(&mut self, s: &ImportSpecifier<'a>) {
        if matches!(s.import_kind, ImportOrExportKind::Type) {
            return;
        }
        oxc_ast_visit::walk::walk_import_specifier(self, s);
    }
    // Type-only syntax is erased before codegen. Its contents never
    // become runtime bindings, so rest params / keyword names inside a
    // type alias or annotation must not reject an otherwise valid file.
    fn visit_ts_type_alias_declaration(&mut self, _d: &TSTypeAliasDeclaration<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _d: &TSInterfaceDeclaration<'a>) {}
    fn visit_ts_type_annotation(&mut self, _a: &TSTypeAnnotation<'a>) {}
    fn visit_formal_parameter_rest(&mut self, p: &FormalParameterRest<'a>) {
        if !self.allowed_rest_spans.contains(&p.span.start) {
            self.out.push((
                p.span.start,
                "rest parameter (`...args`)",
                "Rest parameters are supported only as plain identifiers (`...args`) on module-level function declarations and class constructors",
            ));
        }
        oxc_ast_visit::walk::walk_formal_parameter_rest(self, p);
    }
    fn visit_binding_identifier(&mut self, id: &BindingIdentifier<'a>) {
        if id.name.as_str() == "arguments" {
            self.out.push((
                id.span.start,
                "binding named `arguments`",
                "`arguments` is the implicit call-value array; rename the binding",
            ));
        }
        if CPP_KEYWORDS.contains(&id.name.as_str()) {
            self.out.push((
                id.span.start,
                "C++ keyword as a binding name",
                "Rename the binding — C++ reserves this word",
            ));
        }
    }
    fn visit_simple_assignment_target(&mut self, target: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = target {
            if id.name.as_str() == "arguments" {
                self.out.push((
                    id.span.start,
                    "assignment to `arguments`",
                    "`arguments` is read-only in the supported lowering; copy it to a local first",
                ));
                return;
            }
        }
        oxc_ast_visit::walk::walk_simple_assignment_target(self, target);
    }
    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        // A tag identifier is a direct call target, not a rest callable
        // escaping as a value.
        if let Expression::Identifier(id) = unwrap_ts_expr(&t.tag) {
            self.consumed_rest_refs.insert(id.span.start);
        }
        self.check_tagged_template(t);
        oxc_ast_visit::walk::walk_tagged_template_expression(self, t);
    }
    fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
        self.check_member_key(&p.key);
        oxc_ast_visit::walk::walk_property_definition(self, p);
    }
    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        self.check_member_key(&m.key);
        oxc_ast_visit::walk::walk_method_definition(self, m);
    }
}

impl JsSyntaxVisitor<'_> {
    /// Rejection for an object property whose value is a function the
    /// codegen cannot preserve. Supported shapes: inline arrows, function
    /// expressions, method shorthand, and references to typed local
    /// functions. Unsupported semantics are rejected instead of emitting a
    /// callable that loses `this`, captures, or argument behavior.
    fn function_value_issue(
        &self,
        property: &ObjectProperty<'_>,
    ) -> Option<(&'static str, &'static str)> {
        if property.method {
            let value = unwrap_ts_expr(&property.value);
            return match value {
                Expression::FunctionExpression(f) => Self::function_shape_issue(
                    function_shape_of_function(f, FunctionShapeKind::Expression),
                    false,
                ),
                _ => None,
            };
        }
        let value = unwrap_ts_expr(&property.value);
        match value {
            Expression::ArrowFunctionExpression(f) => {
                Self::function_shape_issue(function_shape_of_arrow(f), true)
            }
            Expression::FunctionExpression(f) => Self::function_shape_issue(
                function_shape_of_function(f, FunctionShapeKind::Expression),
                true,
            ),
            Expression::Identifier(id) => {
                let symbol = self.reference_symbol(id)?;
                let shape = self.function_shapes.get(&symbol).copied()?;
                Self::function_shape_issue(shape, false).or_else(|| {
                    (self.function_depth == 0 && !shape.has_return_type).then_some((
                        "module-scope function-valued object property without a return type",
                        "Annotate the stored function's return type; global initializers run before its definition",
                    ))
                })
            }
            Expression::ConditionalExpression(_)
            | Expression::LogicalExpression(_)
            | Expression::SequenceExpression(_)
                if self.expression_contains_function(value) =>
            {
                Some((
                    "computed function-valued object property",
                    "Store one function directly; branching between closures has no single C++ callable type",
                ))
            }
            _ => None,
        }
    }

    fn function_shape_issue(
        shape: FunctionShape,
        inline: bool,
    ) -> Option<(&'static str, &'static str)> {
        if shape.is_async {
            return Some((
                "async function-valued object property",
                "Remove `async`; stored functions are called synchronously",
            ));
        }
        if shape.generic {
            return Some((
                "generic function-valued object property",
                "Remove type parameters; stored functions receive dynamic JS arguments",
            ));
        }
        if shape.has_rest {
            return Some((
                "rest-parameter function-valued object property",
                "Use a fixed-arity function; rest parameters are not supported in stored closures",
            ));
        }
        if !inline && shape.untyped_params > 0 {
            return Some((
                "untyped function-valued object property",
                "Annotate the stored function's parameters, or inline the closure at the property",
            ));
        }
        None
    }

    /// Validate one use of the implicit `arguments` binding. The lowering
    /// materializes a `JsArray` at the top of rest-parameter functions and
    /// constructors; every other position has no such local.
    fn check_arguments_reference(&mut self, start: u32) {
        if self.parameter_depth > 0 {
            self.out.push((
                start,
                "`arguments` in a parameter list",
                "Read `arguments` from the function body; parameter defaults run before the synthetic array exists",
            ));
            return;
        }
        if self.super_call_depth > 0 {
            self.out.push((
                start,
                "`arguments` in `super(...)` arguments",
                "`super(...)` runs in the C++ initializer list; forward values through constructor parameters instead",
            ));
            return;
        }
        let Some(frame) = self.arguments_frames.last() else {
            self.out.push((
                start,
                "`arguments` outside a function",
                "Use it inside a function or constructor that declares a rest parameter",
            ));
            return;
        };
        if !frame.has_rest {
            self.out.push((
                start,
                "`arguments` in a function without a rest parameter",
                "Add a rest parameter (`...rest`) so the call values can be packed",
            ));
            return;
        }
        if !frame.fixed_boxable {
            self.out.push((
                start,
                "`arguments` with unboxable fixed parameters",
                "Annotate every fixed parameter with a JS-boxable type (string, number, boolean, any, object, or a literal/union of those)",
            ));
        }
    }

    /// `String.raw` is built in; every other tag must be a local
    /// declaration/arrow the lowering can call with the strings array.
    fn is_string_raw_builtin_tag(&self, tag: &Expression<'_>) -> bool {
        let Expression::StaticMemberExpression(member) = unwrap_ts_expr(tag) else {
            return false;
        };
        let Expression::Identifier(root) = &member.object else {
            return false;
        };
        root.name.as_str() == "String"
            && member.property.name.as_str() == "raw"
            && self.reference_symbol(root).is_none()
    }

    /// Reject tagged templates whose tag or substitution count has no
    /// correct C++ call shape. Values are staged in source order by codegen.
    fn check_tagged_template(&mut self, t: &TaggedTemplateExpression<'_>) {
        if self.is_string_raw_builtin_tag(&t.tag) {
            return;
        }
        if t.type_arguments.is_some() {
            self.out.push((
                t.span.start,
                "tagged template with type arguments",
                "Remove the explicit type arguments; the tag is called with the strings array and substitutions",
            ));
            return;
        }
        let shape = match unwrap_ts_expr(&t.tag) {
            Expression::ArrowFunctionExpression(f) => function_shape_of_arrow(f),
            Expression::Identifier(id) => {
                let Some(symbol) = self.reference_symbol(id) else {
                    self.out.push((
                        t.span.start,
                        "template tag that is not a local function declaration",
                        "Use a local function or const arrow as the tag, or `String.raw`",
                    ));
                    return;
                };
                let Some(shape) = self.function_shapes.get(&symbol).copied() else {
                    self.out.push((
                        t.span.start,
                        "template tag that is not a local function declaration",
                        "Use a local function or const arrow as the tag, or `String.raw`",
                    ));
                    return;
                };
                if shape.kind == FunctionShapeKind::Expression {
                    self.out.push((
                        t.span.start,
                        "function-expression template tag",
                        "Bind the tag as a function declaration or a const arrow",
                    ));
                    return;
                }
                shape
            }
            _ => {
                self.out.push((
                    t.span.start,
                    "template tag other than a local function or inline arrow",
                    "Use a local function, const arrow, inline arrow, or `String.raw`",
                ));
                return;
            }
        };
        if shape.is_async {
            self.out.push((
                t.span.start,
                "async template tag",
                "Template tags run synchronously; remove `async`",
            ));
            return;
        }
        if shape.generic {
            self.out.push((
                t.span.start,
                "generic template tag",
                "Remove type parameters; tags receive the strings array and dynamic substitutions",
            ));
            return;
        }
        if shape.contains_jsx {
            self.out.push((
                t.span.start,
                "component used as a template tag",
                "Use a plain function returning a value, not a JSX component",
            ));
            return;
        }
        let substitutions = t.quasi.expressions.len();
        if shape.has_rest {
            let required = shape.fixed.saturating_sub(1);
            if substitutions < required {
                self.out.push((
                    t.span.start,
                    "tagged template missing fixed tag arguments",
                    "Pass a substitution for every parameter before `...rest`",
                ));
            }
        } else {
            let total = 1 + substitutions;
            let required = shape.fixed.saturating_sub(shape.trailing_defaults);
            if total < required {
                self.out.push((
                    t.span.start,
                    "tagged template missing required parameters",
                    "Pass a substitution for every tag parameter that has no default",
                ));
            } else if total > shape.fixed {
                self.out.push((
                    t.span.start,
                    "tagged template with too many substitutions",
                    "Remove extra substitutions; fixed tags ignore them in JS but C++ calls cannot",
                ));
            }
        }
    }

    /// True when an expression may evaluate to a function at runtime. Used
    /// to reject conditional/logical function values, which have no single
    /// C++ callable type.
    fn expression_contains_function(&self, expr: &Expression<'_>) -> bool {
        match unwrap_ts_expr(expr) {
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
            Expression::Identifier(id) => self.reference_is_function(id),
            Expression::ConditionalExpression(c) => {
                self.expression_contains_function(&c.consequent)
                    || self.expression_contains_function(&c.alternate)
            }
            Expression::LogicalExpression(l) => {
                self.expression_contains_function(&l.left)
                    || self.expression_contains_function(&l.right)
            }
            Expression::SequenceExpression(s) => {
                s.expressions.last().is_some_and(|e| self.expression_contains_function(e))
            }
            _ => false,
        }
    }

    fn reference_is_function(&self, id: &IdentifierReference<'_>) -> bool {
        let Some(reference_id) = id.reference_id.get() else { return false };
        let Some(symbol_id) = self.scoping.get_reference(reference_id).symbol_id() else {
            return false;
        };
        self.function_symbols.contains(&symbol_id)
    }

    /// Resolve a reference to the symbol it binds to.
    fn reference_symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference_id = id.reference_id.get()?;
        self.scoping.get_reference(reference_id).symbol_id()
    }

    fn rest_symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        self.reference_symbol(id)
    }

    /// True when a spread call targets a known rest-parameter function and
    /// every spread lands in the rest region (after the fixed parameters).
    fn rest_call_accepts_spread(&self, call: &CallExpression<'_>) -> bool {
        let Expression::Identifier(id) = unwrap_ts_expr(&call.callee) else {
            return false;
        };
        let Some(symbol) = self.rest_symbol(id) else { return false };
        let Some(fixed) = self.rest_functions.get(&symbol) else { return false };
        call.arguments
            .iter()
            .enumerate()
            .all(|(i, arg)| !matches!(arg, Argument::SpreadElement(_)) || i >= *fixed)
    }

    fn check_member_key(&mut self, key: &PropertyKey<'_>) {
        let (name, start) = match key {
            PropertyKey::StaticIdentifier(id) => (id.name.as_str(), id.span.start),
            PropertyKey::Identifier(id) => (id.name.as_str(), id.span.start),
            _ => return,
        };
        if CPP_KEYWORDS.contains(&name) {
            self.out.push((
                start,
                "C++ keyword as a class member name",
                "Rename the field or method — C++ reserves this word",
            ));
        }
    }
}

/// True when the expression is rooted at `import.meta` (possibly through
/// member access, e.g. `import.meta.env`).
fn import_meta_rooted(expr: &Expression<'_>) -> bool {
    match unwrap_ts_expr(expr) {
        Expression::ImportMeta(_) => true,
        Expression::StaticMemberExpression(m) => import_meta_rooted(&m.object),
        Expression::ComputedMemberExpression(m) => import_meta_rooted(&m.object),
        _ => false,
    }
}

fn target_roots_at_import_meta(target: &SimpleAssignmentTarget<'_>) -> bool {
    match target {
        SimpleAssignmentTarget::StaticMemberExpression(m) => import_meta_rooted(&m.object),
        SimpleAssignmentTarget::ComputedMemberExpression(m) => import_meta_rooted(&m.object),
        _ => false,
    }
}

/// Strip TypeScript/parenthesis wrappers that do not change the runtime value.
fn unwrap_ts_expr<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(paren) => unwrap_ts_expr(&paren.expression),
        Expression::TSAsExpression(ts) => unwrap_ts_expr(&ts.expression),
        Expression::TSSatisfiesExpression(ts) => unwrap_ts_expr(&ts.expression),
        Expression::TSNonNullExpression(ts) => unwrap_ts_expr(&ts.expression),
        _ => expr,
    }
}

/// Symbols bound to a function value so object literals can reject
/// `{ handler: save }` before codegen emits a `JsObject` it cannot build.
#[derive(Clone, Copy, Default)]
struct FunctionShape {
    kind: FunctionShapeKind,
    is_async: bool,
    has_rest: bool,
    generic: bool,
    /// Explicit return annotation. Module-scope global initializers run
    /// before function definitions, so storing a function reference needs
    /// a return type the prototype can carry.
    has_return_type: bool,
    /// Plain identifier parameters without an annotation. Identifier
    /// references to these become generic C++ lambdas, which the runtime
    /// call adapter cannot inspect.
    untyped_params: usize,
    /// Total parameters before `...rest`.
    fixed: usize,
    /// Trailing parameters with a default or `?`: a tag may omit these
    /// and let the C++ default fill in.
    trailing_defaults: usize,
    /// Function bodies that render JSX are components, not helpers or
    /// template tags.
    contains_jsx: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum FunctionShapeKind {
    #[default]
    Unknown,
    Declaration,
    Expression,
    Arrow,
}

/// Nearest non-arrow function's ability to expose `arguments`. Arrows do
/// not push a frame: they capture the enclosing function's array.
#[derive(Clone, Copy)]
struct ArgumentsFrame {
    has_rest: bool,
    /// Every fixed parameter can be boxed into `JsValue` for the packed
    /// array. Unannotated or destructured fixed parameters stay rejected.
    fixed_boxable: bool,
}

fn arguments_frame(params: &FormalParameters<'_>) -> ArgumentsFrame {
    ArgumentsFrame {
        has_rest: params.rest.is_some(),
        fixed_boxable: params.items.iter().all(|p| {
            matches!(p.pattern, BindingPattern::BindingIdentifier(_))
                && p.type_annotation.as_ref().is_some_and(|a| js_boxable_type(&a.type_annotation))
        }),
    }
}

/// Types whose C++ representation converts to `JsValue`, so the synthetic
/// `arguments` array can hold fixed parameters.
fn js_boxable_type(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSAnyKeyword(_)
        | TSType::TSUnknownKeyword(_)
        | TSType::TSStringKeyword(_)
        | TSType::TSNumberKeyword(_)
        | TSType::TSBooleanKeyword(_)
        | TSType::TSObjectKeyword(_)
        | TSType::TSUndefinedKeyword(_)
        | TSType::TSNullKeyword(_)
        | TSType::TSVoidKeyword(_)
        | TSType::TSTypeLiteral(_)
        | TSType::TSLiteralType(_) => true,
        TSType::TSUnionType(union) => union.types.iter().all(js_boxable_type),
        TSType::TSParenthesizedType(paren) => js_boxable_type(&paren.type_annotation),
        TSType::TSTypeOperatorType(op) if op.operator == TSTypeOperatorOperator::Readonly => {
            js_boxable_type(&op.type_annotation)
        }
        TSType::TSTypeReference(reference) => match &reference.type_name {
            TSTypeName::IdentifierReference(id) => matches!(
                id.name.as_str(),
                "any"
                    | "unknown"
                    | "string"
                    | "number"
                    | "boolean"
                    | "object"
                    | "String"
                    | "Number"
                    | "Boolean"
                    | "undefined"
                    | "null"
            ),
            TSTypeName::QualifiedName(_) => false,
            TSTypeName::ThisExpression(_) => false,
        },
        _ => false,
    }
}

fn function_shape_of_arrow(f: &ArrowFunctionExpression<'_>) -> FunctionShape {
    function_shape(
        &f.params,
        f.r#async,
        f.type_parameters.is_some(),
        f.return_type.is_some(),
        FunctionShapeKind::Arrow,
        arrow_contains_jsx(f),
    )
}

fn function_shape_of_function(f: &Function<'_>, kind: FunctionShapeKind) -> FunctionShape {
    function_shape(
        &f.params,
        f.r#async,
        f.type_parameters.is_some(),
        f.return_type.is_some(),
        kind,
        function_contains_jsx(f),
    )
}

fn function_shape(
    params: &FormalParameters<'_>,
    is_async: bool,
    generic: bool,
    has_return_type: bool,
    kind: FunctionShapeKind,
    contains_jsx: bool,
) -> FunctionShape {
    let trailing_defaults =
        params.items.iter().rev().take_while(|p| p.initializer.is_some() || p.optional).count();
    FunctionShape {
        kind,
        is_async,
        has_rest: params.rest.is_some(),
        generic,
        has_return_type,
        untyped_params: params
            .items
            .iter()
            .filter(|p| {
                p.type_annotation.is_none()
                    && matches!(p.pattern, BindingPattern::BindingIdentifier(_))
            })
            .count(),
        fixed: params.items.len(),
        trailing_defaults,
        contains_jsx,
    }
}

struct FunctionSymbolCollector {
    out: HashSet<SymbolId>,
    shapes: HashMap<SymbolId, FunctionShape>,
}

impl<'a> Visit<'a> for FunctionSymbolCollector {
    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) =
            (&declarator.id, &declarator.init)
        {
            let shape = match unwrap_ts_expr(init) {
                Expression::ArrowFunctionExpression(f) => Some(function_shape_of_arrow(f)),
                Expression::FunctionExpression(f) => {
                    Some(function_shape_of_function(f, FunctionShapeKind::Expression))
                }
                _ => None,
            };
            if let Some(shape) = shape {
                if let Some(symbol_id) = id.symbol_id.get() {
                    self.out.insert(symbol_id);
                    self.shapes.insert(symbol_id, shape);
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, declarator);
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &function.id {
            if let Some(symbol_id) = id.symbol_id.get() {
                self.out.insert(symbol_id);
                self.shapes.insert(
                    symbol_id,
                    function_shape_of_function(function, FunctionShapeKind::Declaration),
                );
            }
        }
        oxc_ast_visit::walk::walk_function(self, function, flags);
    }
}

/// Rest shapes of functions and constructors imported into one module.
///
/// The per-file linter cannot see another module's declarations, so callers
/// that resolved a [`crate::resolve::ModuleGraph`] seed these by import
/// binding name. Only rest declarations matter: spreads into ordinary
/// imported functions stay rejected by the same rule as local calls.
#[derive(Debug, Default, Clone)]
pub struct ImportedRestSignatures {
    pub functions: HashMap<String, usize>,
    pub constructors: HashMap<String, usize>,
}

impl ImportedRestSignatures {
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.constructors.is_empty()
    }

    /// Deterministic digest for the lint cache. Whether a spread call is
    /// valid depends on the imported declaration, so a cache keyed only by
    /// the linted file's content would keep stale diagnostics after the
    /// target module changes.
    pub fn fingerprint(&self) -> String {
        let mut parts: Vec<String> =
            self.functions.iter().map(|(name, fixed)| format!("f:{name}={fixed}")).collect();
        parts.extend(self.constructors.iter().map(|(name, fixed)| format!("c:{name}={fixed}")));
        parts.sort();
        parts.join(";")
    }
}

/// Resolve the rest shapes of every function/class imported by `module`.
/// Re-export chains are followed to the declaring module; unresolved
/// imports and non-rest declarations are simply absent.
pub fn imported_rest_signatures(
    graph: &crate::resolve::ModuleGraph,
    module: &std::path::Path,
) -> ImportedRestSignatures {
    let module = std::fs::canonicalize(module).unwrap_or_else(|_| module.to_path_buf());
    let Some(resolved) = graph.get(&module) else {
        return ImportedRestSignatures::default();
    };
    let mut out = ImportedRestSignatures::default();
    for imp in &resolved.source.imports {
        if !imp.kind.is_module_source() {
            continue;
        }
        let MxImportKind::Component { path, default, specifiers, namespace } = &imp.kind else {
            continue;
        };
        let Some((_, target)) = resolved.module_imports.iter().find(|(p, _)| p == path) else {
            continue;
        };
        let mut record = |local: &str, imported: &str| match rest_export(
            graph,
            target,
            imported,
            &mut HashSet::new(),
        ) {
            Some(RestExport::Function(fixed)) => {
                out.functions.insert(local.to_string(), fixed);
            }
            Some(RestExport::Constructor(fixed)) => {
                out.constructors.insert(local.to_string(), fixed);
            }
            None => {}
        };
        if let Some(local) = default {
            record(local, "default");
        }
        for (local, imported) in specifiers {
            record(local, imported);
        }
        if let Some(ns) = namespace {
            for name in namespace_export_names(graph, target) {
                record(&format!("{ns}.{name}"), &name);
            }
        }
    }
    out
}

/// Enum exports visible to one module by its local import names. The linter
/// uses this to validate member access in a file that only imports an enum.
pub fn imported_enum_exports(
    graph: &crate::resolve::ModuleGraph,
    module: &std::path::Path,
) -> HashMap<String, MxEnum> {
    let module = std::fs::canonicalize(module).unwrap_or_else(|_| module.to_path_buf());
    let Some(resolved) = graph.get(&module) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for imp in &resolved.source.imports {
        if !imp.kind.is_module_source() {
            continue;
        }
        let MxImportKind::Component { path, default, specifiers, namespace } = &imp.kind else {
            continue;
        };
        let Some((_, target)) = resolved.module_imports.iter().find(|(p, _)| p == path) else {
            continue;
        };
        if let Some(local) = default {
            if let Some(info) = crate::resolve_enum_export(graph, target, "default") {
                out.insert(local.clone(), info);
            }
        }
        for (local, imported) in specifiers {
            if let Some(info) = crate::resolve_enum_export(graph, target, imported) {
                out.insert(local.clone(), info);
            }
        }
        if let Some(ns) = namespace {
            for name in namespace_export_names(graph, target) {
                if let Some(info) = crate::resolve_enum_export(graph, target, &name) {
                    out.insert(format!("{ns}.{name}"), info);
                }
            }
        }
    }
    out
}

/// Stable cache key for imported enum metadata (values affect lowering).
pub fn enum_exports_fingerprint(enums: &HashMap<String, MxEnum>) -> String {
    let mut entries: Vec<_> = enums.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = String::new();
    for (local, info) in entries {
        out.push_str(local);
        out.push('=');
        out.push_str(&info.name);
        for member in &info.members {
            out.push(',');
            out.push_str(&member.name);
            out.push(':');
            match &member.value {
                crate::enums::EnumValue::Number(n) => out.push_str(&n.to_string()),
                crate::enums::EnumValue::String(s) => {
                    out.push('"');
                    out.push_str(s);
                    out.push('"');
                }
            }
        }
        out.push(';');
    }
    out
}

/// Class exports visible to one module by their local import names.
/// `instanceof` needs this because imported bindings carry only a symbol
/// flag, not the target module's declaration kind.
#[derive(Debug, Clone, Default)]
pub struct ImportedClassExports {
    pub classes: HashSet<String>,
}

impl ImportedClassExports {
    pub fn is_empty(&self) -> bool {
        self.classes.is_empty()
    }

    /// Deterministic digest for the lint cache: whether an imported name is
    /// a class changes whether `instanceof` is accepted.
    pub fn fingerprint(&self) -> String {
        let mut names: Vec<&str> = self.classes.iter().map(String::as_str).collect();
        names.sort_unstable();
        names.join(",")
    }
}

/// Resolve the class exports of every module imported by `module`.
pub fn imported_class_exports(
    graph: &crate::resolve::ModuleGraph,
    module: &std::path::Path,
) -> ImportedClassExports {
    let module = std::fs::canonicalize(module).unwrap_or_else(|_| module.to_path_buf());
    let Some(resolved) = graph.get(&module) else {
        return ImportedClassExports::default();
    };
    let mut out = ImportedClassExports::default();
    for imp in &resolved.source.imports {
        if !imp.kind.is_module_source() {
            continue;
        }
        let MxImportKind::Component { path, default, specifiers, namespace } = &imp.kind else {
            continue;
        };
        let Some((_, target)) = resolved.module_imports.iter().find(|(p, _)| p == path) else {
            continue;
        };
        if let Some(local) = default {
            if crate::resolve_class_export(graph, target, "default") {
                out.classes.insert(local.clone());
            }
        }
        for (local, imported) in specifiers {
            if crate::resolve_class_export(graph, target, imported) {
                out.classes.insert(local.clone());
            }
        }
        if let Some(ns) = namespace {
            for name in namespace_export_names(graph, target) {
                if crate::resolve_class_export(graph, target, &name) {
                    out.classes.insert(format!("{ns}.{name}"));
                }
            }
        }
    }
    out
}

/// Every name an `import * as ns` alias exposes from `target`, including
/// `export *` and explicit re-export chains. Namespace imports seed
/// metadata for each name so dotted members resolve like named imports.
fn namespace_export_names(
    graph: &crate::resolve::ModuleGraph,
    target: &std::path::Path,
) -> Vec<String> {
    let mut names = HashSet::new();
    collect_namespace_export_names(graph, target, &mut names, &mut HashSet::new());
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort();
    names
}

fn collect_namespace_export_names(
    graph: &crate::resolve::ModuleGraph,
    target: &std::path::Path,
    names: &mut HashSet<String>,
    visited: &mut HashSet<std::path::PathBuf>,
) {
    let Some(resolved) = graph.get(target) else {
        return;
    };
    let source = &resolved.source;
    for c in &source.components {
        if c.exported {
            names.insert(c.name.clone());
        }
    }
    for sb in &source.shared_bindings {
        names.insert(sb.getter.clone());
        if !sb.setter.is_empty() {
            names.insert(sb.setter.clone());
        }
    }
    for eb in &source.event_bindings {
        names.insert(eb.name.clone());
    }
    for fd in &source.function_declarations {
        if fd.exported {
            names.insert(fd.name.clone());
        }
    }
    for ev in &source.exported_vars {
        names.insert(ev.name.clone());
    }
    for cd in &source.class_declarations {
        if cd.exported {
            names.insert(cd.name.clone());
        }
    }
    for e in &source.enum_declarations {
        if e.exported {
            names.insert(e.name.clone());
        }
    }
    for (_, exported) in &source.named_exports {
        names.insert(exported.clone());
    }
    if source.default_export.is_some() {
        names.insert("default".to_string());
    }
    for re in &source.re_exports {
        if re.star_as.is_some() {
            continue;
        }
        let Some((_, next)) = resolved.module_imports.iter().find(|(p, _)| p == &re.path) else {
            continue;
        };
        if re.star {
            if visited.insert(next.clone()) {
                collect_namespace_export_names(graph, next, names, visited);
            }
        } else {
            for (_, exported) in &re.names {
                names.insert(exported.clone());
            }
        }
    }
}

enum RestExport {
    Function(usize),
    Constructor(usize),
}

/// Rest shape of `name` as exported from `module`, following local export
/// aliases, re-export lists, and `export *` chains.
fn rest_export(
    graph: &crate::resolve::ModuleGraph,
    module: &std::path::Path,
    name: &str,
    seen: &mut HashSet<(std::path::PathBuf, String)>,
) -> Option<RestExport> {
    if !seen.insert((module.to_path_buf(), name.to_string())) {
        return None;
    }
    let resolved = graph.get(module)?;
    let source = &resolved.source;
    if name == "default" {
        let local = source.default_export.as_deref()?;
        return declared_rest_export(source, local);
    }
    let local = source
        .named_exports
        .iter()
        .find(|(_, exported)| exported == name)
        .map_or(name, |(local, _)| local.as_str());
    if let Some(sig) = declared_rest_export(source, local) {
        return Some(sig);
    }
    for re in &source.re_exports {
        if let Some((original, _)) = re.names.iter().find(|(_, exported)| exported == name) {
            let target = resolved.module_imports.iter().find(|(p, _)| p == &re.path);
            return target.and_then(|(_, t)| rest_export(graph, t, original, seen));
        }
    }
    for re in &source.re_exports {
        if !re.star {
            continue;
        }
        let Some(target) = resolved.module_imports.iter().find(|(p, _)| p == &re.path) else {
            continue;
        };
        if let Some(sig) = rest_export(graph, &target.1, name, seen) {
            return Some(sig);
        }
    }
    None
}

fn declared_rest_export(source: &MxSource, name: &str) -> Option<RestExport> {
    if let Some(fd) = source.function_declarations.iter().find(|f| f.name == name) {
        if let Some(fixed) = function_rest_fixed(&fd.source) {
            return Some(RestExport::Function(fixed));
        }
    }
    if let Some(cd) = source.class_declarations.iter().find(|c| c.name == name) {
        if let Some(fixed) = class_constructor_rest_fixed(&cd.source) {
            return Some(RestExport::Constructor(fixed));
        }
    }
    None
}

fn function_rest_fixed(source: &str) -> Option<usize> {
    let allocator = Allocator::default();
    let source_type = SourceType::from_path("f.ts").unwrap().with_typescript(true);
    let ret = Parser::new(&allocator, source, source_type).parse();
    if ret.panicked || !ret.diagnostics.is_empty() {
        return None;
    }
    ret.program.body.iter().find_map(|stmt| match stmt {
        Statement::FunctionDeclaration(f) if f.params.rest.is_some() => Some(f.params.items.len()),
        Statement::ExportDeclaration(e) => match &e.declaration {
            Declaration::FunctionDeclaration(f) if f.params.rest.is_some() => {
                Some(f.params.items.len())
            }
            _ => None,
        },
        _ => None,
    })
}

fn class_constructor_rest_fixed(source: &str) -> Option<usize> {
    let allocator = Allocator::default();
    let source_type = SourceType::from_path("c.ts").unwrap().with_typescript(true);
    let ret = Parser::new(&allocator, source, source_type).parse();
    if ret.panicked || !ret.diagnostics.is_empty() {
        return None;
    }
    let class = ret.program.body.iter().find_map(|stmt| match stmt {
        Statement::ClassDeclaration(class) => Some(class.as_ref()),
        Statement::ExportDeclaration(e) => match &e.declaration {
            Declaration::ClassDeclaration(class) => Some(class.as_ref()),
            _ => None,
        },
        _ => None,
    })?;
    class.body.body.iter().find_map(|el| match el {
        ClassElement::MethodDefinition(m)
            if m.kind == MethodDefinitionKind::Constructor && m.value.params.rest.is_some() =>
        {
            Some(m.value.params.items.len())
        }
        _ => None,
    })
}

/// Top-level rest declarations that Part 5A can lower. Rest parameters
/// elsewhere (arrows, methods, function expressions, nested functions,
/// components) have no C++ lowering and stay rejected.
struct RestCallableScan {
    functions: HashMap<SymbolId, usize>,
    constructors: HashMap<SymbolId, usize>,
    allowed_spans: HashSet<u32>,
}

impl RestCallableScan {
    fn scan(program: &Program<'_>, imported: &ImportedRestSignatures) -> Self {
        let mut out = Self {
            functions: HashMap::new(),
            constructors: HashMap::new(),
            allowed_spans: HashSet::new(),
        };
        out.seed_imports(program, imported);
        for stmt in &program.body {
            match stmt {
                Statement::FunctionDeclaration(f) => out.function(f),
                Statement::ClassDeclaration(c) => out.class(c),
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::FunctionDeclaration(f) => out.function(f),
                    Declaration::ClassDeclaration(c) => out.class(c),
                    _ => {}
                },
                Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => out.function(f),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => out.class(c),
                    _ => {}
                },
                _ => {}
            }
        }
        out
    }

    /// Bind rest signatures from other modules to this file's import
    /// symbols. Keying by symbol (not name) keeps local shadowing correct.
    fn seed_imports(&mut self, program: &Program<'_>, imported: &ImportedRestSignatures) {
        if imported.is_empty() {
            return;
        }
        for stmt in &program.body {
            let Statement::ImportDeclaration(decl) = stmt else {
                continue;
            };
            if decl.import_kind == ImportOrExportKind::Type {
                continue;
            }
            let Some(specifiers) = &decl.specifiers else {
                continue;
            };
            for spec in specifiers {
                let local = match spec {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                        if s.import_kind == ImportOrExportKind::Type {
                            continue;
                        }
                        &s.local
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => &s.local,
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => continue,
                };
                let Some(symbol) = local.symbol_id.get() else {
                    continue;
                };
                let name = local.name.as_str();
                if let Some(fixed) = imported.functions.get(name) {
                    self.functions.insert(symbol, *fixed);
                }
                if let Some(fixed) = imported.constructors.get(name) {
                    self.constructors.insert(symbol, *fixed);
                }
            }
        }
    }

    fn function(&mut self, f: &Function<'_>) {
        let (Some(id), Some(rest)) = (&f.id, &f.params.rest) else {
            return;
        };
        if function_contains_jsx(f) || !rest_binds_plain_identifier(rest) {
            return;
        }
        if let Some(symbol) = id.symbol_id.get() {
            self.functions.insert(symbol, f.params.items.len());
            self.allowed_spans.insert(rest.span.start);
        }
    }

    fn class(&mut self, c: &Class<'_>) {
        let Some(id) = &c.id else {
            return;
        };
        let Some(params) = c.body.body.iter().find_map(|el| match el {
            ClassElement::MethodDefinition(m)
                if m.kind == MethodDefinitionKind::Constructor && m.value.params.rest.is_some() =>
            {
                Some(&m.value.params)
            }
            _ => None,
        }) else {
            return;
        };
        if let Some(symbol) = id.symbol_id.get() {
            self.constructors.insert(symbol, params.items.len());
            if let Some(rest) = &params.rest {
                if rest_binds_plain_identifier(rest) {
                    self.allowed_spans.insert(rest.span.start);
                }
            }
        }
    }
}

/// Codegen lowers a rest parameter to one `JsArray` bound to its source
/// name. Destructuring rest patterns have no such binding, so they stay
/// rejected instead of emitting references to unbound locals.
const fn rest_binds_plain_identifier(rest: &FormalParameterRest<'_>) -> bool {
    matches!(rest.rest.argument, BindingPattern::BindingIdentifier(_))
}

/// True when a function declares JSX anywhere in its body. Such functions
/// are components, not module helpers, and do not accept rest parameters.
fn function_contains_jsx(f: &Function<'_>) -> bool {
    struct Finder {
        found: bool,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_jsx_element(&mut self, _e: &JSXElement<'a>) {
            self.found = true;
        }
        fn visit_jsx_fragment(&mut self, _f: &JSXFragment<'a>) {
            self.found = true;
        }
    }
    let mut finder = Finder { found: false };
    if let Some(body) = &f.body {
        for stmt in &body.statements {
            finder.visit_statement(stmt);
        }
    }
    finder.found
}

/// True when an arrow body renders JSX. Arrow components are components,
/// not helpers or template tags.
fn arrow_contains_jsx(f: &ArrowFunctionExpression<'_>) -> bool {
    struct Finder {
        found: bool,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_jsx_element(&mut self, _e: &JSXElement<'a>) {
            self.found = true;
        }
        fn visit_jsx_fragment(&mut self, _f: &JSXFragment<'a>) {
            self.found = true;
        }
    }
    let mut finder = Finder { found: false };
    if let Some(expr) = f.body.as_expression() {
        finder.visit_expression(expr);
    } else if let Some(body) = f.body.as_function_body() {
        for stmt in &body.statements {
            finder.visit_statement(stmt);
        }
    }
    finder.found
}

/// Identifier spans where a rest callable may appear as a first-class
/// value: `on*` JSX handler refs (codegen synthesizes a direct call with
/// the event argument, which rest packing understands) and export
/// positions, which move the symbol but never evaluate it.
#[derive(Default)]
struct AllowedRestValueSpans {
    spans: HashSet<u32>,
}

impl<'a> Visit<'a> for AllowedRestValueSpans {
    fn visit_jsx_attribute(&mut self, attr: &JSXAttribute<'a>) {
        if let JSXAttributeName::Identifier(name) = &attr.name {
            let n = name.name.as_str();
            let is_event =
                n.len() > 2 && n.starts_with("on") && n.as_bytes()[2].is_ascii_uppercase();
            if is_event {
                if let Some(JSXAttributeValue::ExpressionContainer(container)) = &attr.value {
                    if let Some(Expression::Identifier(id)) = container.expression.as_expression() {
                        self.spans.insert(id.span.start);
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_jsx_attribute(self, attr);
    }

    fn visit_export_default_declaration(&mut self, decl: &ExportDefaultDeclaration<'a>) {
        if let Some(Expression::Identifier(id)) = decl.declaration.as_expression() {
            self.spans.insert(id.span.start);
        }
        oxc_ast_visit::walk::walk_export_default_declaration(self, decl);
    }

    fn visit_export_specifier(&mut self, spec: &ExportSpecifier<'a>) {
        if let ModuleExportName::IdentifierReference(id) = &spec.local {
            self.spans.insert(id.span.start);
        }
        oxc_ast_visit::walk::walk_export_specifier(self, spec);
    }
}

/// Validate top-level TypeScript enums and every value use of one.
///
/// Enums inline to their member values, so `Color.Red` is fine but the enum
/// object itself has no runtime representation: reverse mapping, dynamic
/// lookup, unknown members, and using `Color` as a value are rejected here
/// instead of producing uncompilable or wrong C++.
fn check_enums(
    program: &Program<'_>,
    file_path: &str,
    offsets: &[usize],
    imported: &HashMap<String, MxEnum>,
) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();

    let mut imported_by_symbol: HashMap<SymbolId, MxEnum> = HashMap::new();
    for stmt in &program.body {
        let Statement::ImportDeclaration(import) = stmt else { continue };
        if matches!(import.import_kind, ImportOrExportKind::Type) {
            continue;
        }
        let Some(specifiers) = &import.specifiers else { continue };
        for specifier in specifiers {
            match specifier {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                    if let Some(info) = imported.get(s.local.name.as_str()) {
                        if let Some(symbol) = s.local.symbol_id.get() {
                            imported_by_symbol.insert(symbol, info.clone());
                        }
                    }
                }
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    if matches!(s.import_kind, ImportOrExportKind::Type) {
                        continue;
                    }
                    if let Some(info) = imported.get(s.local.name.as_str()) {
                        if let Some(symbol) = s.local.symbol_id.get() {
                            imported_by_symbol.insert(symbol, info.clone());
                        }
                    }
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {}
            }
        }
    }

    let mut out: Vec<(u32, String, String)> = Vec::new();
    let mut by_symbol: HashMap<SymbolId, MxEnum> = HashMap::new();
    let mut invalid_symbols: HashSet<SymbolId> = HashSet::new();
    let mut top_spans: HashSet<u32> = HashSet::new();
    for stmt in &program.body {
        let decl = match stmt {
            Statement::TSEnumDeclaration(e) => e,
            Statement::ExportDeclaration(d) => {
                let Declaration::TSEnumDeclaration(e) = &d.declaration else { continue };
                e
            }
            _ => continue,
        };
        top_spans.insert(decl.span.start);
        match crate::enums::evaluate_enum(decl) {
            Ok(info) => {
                if let Some(symbol) = decl.id.symbol_id.get() {
                    by_symbol.insert(symbol, info);
                }
            }
            Err(err) => {
                if let Some(symbol) = decl.id.symbol_id.get() {
                    invalid_symbols.insert(symbol);
                }
                out.push((err.span, err.message, err.hint));
            }
        }
    }

    struct NestedEnums<'a> {
        top: &'a HashSet<u32>,
        out: Vec<(u32, String, String)>,
    }
    impl<'a> Visit<'a> for NestedEnums<'_> {
        fn visit_ts_enum_declaration(&mut self, decl: &TSEnumDeclaration<'a>) {
            if !self.top.contains(&decl.span.start) {
                self.out.push((
                    decl.span.start,
                    "nested `enum` declaration".to_string(),
                    "Move the enum to module scope — enums lower to compile-time constants"
                        .to_string(),
                ));
            }
        }
    }
    let mut nested = NestedEnums { top: &top_spans, out: Vec::new() };
    nested.visit_program(program);
    out.extend(nested.out);

    struct EnumUses<'s> {
        by_symbol: &'s HashMap<SymbolId, MxEnum>,
        imported_by_symbol: &'s HashMap<SymbolId, MxEnum>,
        invalid: &'s HashSet<SymbolId>,
        scoping: &'s Scoping,
        consumed: HashSet<u32>,
        out: Vec<(u32, String, String)>,
    }
    impl EnumUses<'_> {
        fn enum_for(&self, id: &IdentifierReference<'_>) -> Option<&MxEnum> {
            let reference_id = id.reference_id.get()?;
            let symbol = self.scoping.get_reference(reference_id).symbol_id()?;
            if self.invalid.contains(&symbol) {
                return None;
            }
            self.by_symbol.get(&symbol).or_else(|| self.imported_by_symbol.get(&symbol))
        }
    }
    impl<'a> Visit<'a> for EnumUses<'_> {
        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            if let Expression::Identifier(id) = &m.object {
                if let Some(info) = self.enum_for(id) {
                    let known = info.member(m.property.name.as_str()).is_some();
                    let enum_name = info.name.clone();
                    let names: Vec<String> =
                        info.members.iter().map(|member| member.name.clone()).collect();
                    self.consumed.insert(id.span.start);
                    if !known {
                        self.out.push((
                            m.span.start,
                            format!(
                                "`{}.{}` is not a member of enum `{}`",
                                id.name, m.property.name, enum_name
                            ),
                            if names.is_empty() {
                                "The enum has no members".to_string()
                            } else {
                                format!("Use one of: {}", names.join(", "))
                            },
                        ));
                    }
                    return;
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, m);
        }

        fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
            if let Expression::Identifier(id) = &m.object {
                if let Some(info) = self.enum_for(id) {
                    let enum_name = info.name.clone();
                    self.consumed.insert(id.span.start);
                    self.out.push((
                        m.span.start,
                        format!("computed access on enum `{}` (`{}[...]`)", enum_name, id.name),
                        "Enums have no runtime object; reverse mapping and dynamic lookup are unsupported — use `Enum.Member`"
                            .to_string(),
                    ));
                    return;
                }
            }
            oxc_ast_visit::walk::walk_computed_member_expression(self, m);
        }

        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if !self.consumed.contains(&id.span.start) {
                if let Some(info) = self.enum_for(id) {
                    self.out.push((
                        id.span.start,
                        format!("enum object `{}` used as a value", info.name),
                        "Access a member (`Color.Red`) or inline the underlying number/string; enums have no runtime object"
                            .to_string(),
                    ));
                }
            }
        }

        fn visit_simple_assignment_target(&mut self, target: &SimpleAssignmentTarget<'a>) {
            if let SimpleAssignmentTarget::StaticMemberExpression(m) = target {
                if let Expression::Identifier(id) = &m.object {
                    if let Some(info) = self.enum_for(id) {
                        self.out.push((
                            m.span.start,
                            format!("assignment to enum member `{}.{}`", id.name, m.property.name),
                            format!(
                                "Enum members are constant values — assign to a variable instead (enum `{}`)",
                                info.name
                            ),
                        ));
                        self.consumed.insert(id.span.start);
                        return;
                    }
                }
            }
            oxc_ast_visit::walk::walk_simple_assignment_target(self, target);
        }

        // Types are erased and enums are validated separately; do not treat
        // a type annotation or an enum initializer as a value use.
        fn visit_ts_type_annotation(&mut self, _annotation: &TSTypeAnnotation<'a>) {}
        fn visit_ts_type_alias_declaration(&mut self, _decl: &TSTypeAliasDeclaration<'a>) {}
        fn visit_ts_interface_declaration(&mut self, _decl: &TSInterfaceDeclaration<'a>) {}
        fn visit_ts_enum_declaration(&mut self, _decl: &TSEnumDeclaration<'a>) {}
        fn visit_export_specifier(&mut self, _specifier: &ExportSpecifier<'a>) {}

        fn visit_export_default_declaration(&mut self, decl: &ExportDefaultDeclaration<'a>) {
            if matches!(&decl.declaration, ExportDefaultDeclarationKind::Identifier(_)) {
                return;
            }
            oxc_ast_visit::walk::walk_export_default_declaration(self, decl);
        }
    }

    let mut uses = EnumUses {
        by_symbol: &by_symbol,
        imported_by_symbol: &imported_by_symbol,
        invalid: &invalid_symbols,
        scoping,
        consumed: HashSet::new(),
        out: Vec::new(),
    };
    uses.visit_program(program);
    out.extend(uses.out);

    out.into_iter()
        .map(|(start, message, hint)| {
            let (line, col) = offset_to_line_col_fast(offsets, start);
            LintError {
                severity: "error".into(),
                code: "mx-js-syntax".into(),
                message,
                suggestion: Some(hint),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

fn check_js_syntax(
    program: &Program,
    file_path: &str,
    offsets: &[usize],
    imported: &ImportedRestSignatures,
) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let mut functions = FunctionSymbolCollector { out: HashSet::new(), shapes: HashMap::new() };
    functions.visit_program(program);
    let mut allowed_classes = AllowedClassExpressions { starts: HashSet::new(), function_depth: 0 };
    allowed_classes.visit_program(program);
    let mut allowed_chains =
        AllowedThenChains { starts: HashSet::new(), function_async: Vec::new() };
    allowed_chains.visit_program(program);
    let mut allowed_values = AllowedRestValueSpans::default();
    allowed_values.visit_program(program);
    let mut allowed_import_meta = AllowedImportMeta { spans: HashSet::new() };
    allowed_import_meta.visit_program(program);
    let rest_calls = RestCallableScan::scan(program, imported);
    let mut st = JsSyntaxVisitor {
        out: Vec::new(),
        function_symbols: &functions.out,
        function_shapes: &functions.shapes,
        scoping: semantic.scoping(),
        class_expression_starts: &allowed_classes.starts,
        allowed_then_chains: &allowed_chains.starts,
        rest_functions: &rest_calls.functions,
        rest_constructors: &rest_calls.constructors,
        allowed_rest_spans: &rest_calls.allowed_spans,
        allowed_rest_value_spans: &allowed_values.spans,
        consumed_rest_refs: HashSet::new(),
        raw_jsx_depth: 0,
        jsx_attr_depth: 0,
        function_depth: 0,
        arguments_frames: Vec::new(),
        parameter_depth: 0,
        super_call_depth: 0,
        allowed_import_meta: &allowed_import_meta.spans,
    };
    st.visit_program(program);
    st.out
        .iter()
        .map(|(start, what, hint)| {
            let (line, col) = offset_to_line_col_fast(offsets, *start);
            LintError {
                severity: "error".into(),
                code: "mx-js-syntax".into(),
                message: format!("{what} cannot be translated to C++"),
                suggestion: Some((*hint).into()),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

/// Reject shapes that the C++ translator can only represent with an
/// internal placeholder. Every rule here has a matching fail fixture and
/// keeps `morph check` in agreement with `morph build`.
fn check_codegen_gaps(
    program: &Program,
    source: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut names = ClassNameCollector { names: HashSet::new() };
    names.visit_program(program);
    let mut instances = ClassInstanceCollector {
        source,
        scoping,
        classes: &names.names,
        instances: HashMap::new(),
    };
    instances.visit_program(program);
    let mut visitor = CodegenGapVisitor {
        scoping,
        classes: &names.names,
        instances: &instances.instances,
        this_is_class: Vec::new(),
        computed_write_spans: HashSet::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor
        .out
        .into_iter()
        .map(|(start, what, hint)| {
            let (line, col) = offset_to_line_col_fast(offsets, start);
            LintError {
                severity: "error".into(),
                code: "mx-js-syntax".into(),
                message: format!("{what} cannot be translated to C++"),
                suggestion: Some(hint.into()),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

/// Class names declared in the file, including `const C = class { … }`.
struct ClassNameCollector {
    names: HashSet<String>,
}

impl<'a> Visit<'a> for ClassNameCollector {
    fn visit_class(&mut self, class: &Class<'a>) {
        if let Some(id) = &class.id {
            self.names.insert(id.name.to_string());
        }
        oxc_ast_visit::walk::walk_class(self, class);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &d.id {
            if let Some(init) = &d.init {
                if unwrap_class_expression(init).is_some() {
                    self.names.insert(id.name.to_string());
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }
}

/// Symbols that hold a class instance: `new C()`, `const c = other`, and
/// parameters annotated with a class name.
struct ClassInstanceCollector<'s> {
    source: &'s str,
    scoping: &'s Scoping,
    classes: &'s HashSet<String>,
    instances: HashMap<SymbolId, String>,
}

impl<'a> Visit<'a> for ClassInstanceCollector<'_> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &d.id {
            if let Some(symbol) = id.symbol_id.get() {
                if let Some(init) = &d.init {
                    if let Some(class) = self.class_of(init) {
                        self.instances.insert(symbol, class);
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &p.pattern {
            if let Some(symbol) = id.symbol_id.get() {
                if let Some(ann) = &p.type_annotation {
                    let text = gap_annotation_text(self.source, ann);
                    if self.classes.contains(text) {
                        self.instances.insert(symbol, text.to_string());
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_formal_parameter(self, p);
    }
}

impl ClassInstanceCollector<'_> {
    fn class_of(&self, expr: &Expression<'_>) -> Option<String> {
        match unwrap_ts_expr(expr) {
            Expression::NewExpression(n) => match unwrap_ts_expr(&n.callee) {
                Expression::Identifier(id) if self.classes.contains(id.name.as_str()) => {
                    Some(id.name.to_string())
                }
                _ => None,
            },
            Expression::Identifier(id) => {
                let symbol = gap_reference_symbol(self.scoping, id)?;
                self.instances.get(&symbol).cloned()
            }
            _ => None,
        }
    }
}

/// Finds `super` in an object-literal method. Nested classes are skipped:
/// their `super` belongs to the class, not the object literal.
struct ObjectSuperFinder {
    found: bool,
}

impl<'a> Visit<'a> for ObjectSuperFinder {
    fn visit_expression(&mut self, e: &Expression<'a>) {
        if matches!(e, Expression::Super(_)) {
            self.found = true;
            return;
        }
        oxc_ast_visit::walk::walk_expression(self, e);
    }

    fn visit_class(&mut self, _class: &Class<'a>) {}
}

struct CodegenGapVisitor<'s> {
    scoping: &'s Scoping,
    classes: &'s HashSet<String>,
    instances: &'s HashMap<SymbolId, String>,
    /// Whether `this` in the current scope is a class instance. Object-literal
    /// methods push `false`: their `this` is a `JsObject`, and computed writes
    /// lower through `_jsThis[key]`.
    this_is_class: Vec<bool>,
    /// Computed assignment targets already reported as writes; their span is
    /// visited again as a read by `walk_assignment_expression`.
    computed_write_spans: HashSet<u32>,
    out: Vec<(u32, &'static str, &'static str)>,
}

impl CodegenGapVisitor<'_> {
    fn class_instance(&self, expr: &Expression<'_>) -> Option<String> {
        match unwrap_ts_expr(expr) {
            Expression::NewExpression(n) => match unwrap_ts_expr(&n.callee) {
                Expression::Identifier(id) if self.classes.contains(id.name.as_str()) => {
                    Some(id.name.to_string())
                }
                _ => None,
            },
            Expression::Identifier(id) => {
                let symbol = gap_reference_symbol(self.scoping, id)?;
                self.instances.get(&symbol).cloned()
            }
            // `this[key]` has no valid C++ lowering in a class method;
            // object-literal methods lower it through `_jsThis[key]`.
            Expression::ThisExpression(_) if self.this_is_class.last() == Some(&true) => {
                Some("this".to_string())
            }
            _ => None,
        }
    }

    fn is_string_like(&self, expr: &Expression<'_>) -> bool {
        matches!(
            unwrap_ts_expr(expr),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
        )
    }
}

impl<'a> Visit<'a> for CodegenGapVisitor<'_> {
    fn visit_class(&mut self, class: &Class<'a>) {
        for element in &class.body.body {
            match element {
                ClassElement::StaticBlock(b) => {
                    self.out.push((
                        b.span.start,
                        "class static initialization block",
                        "Move the statements into a static method or module-level initialization",
                    ));
                }
                ClassElement::AccessorProperty(a) => {
                    self.out.push((
                        a.span.start,
                        "auto-accessor property (`accessor x`)",
                        "Use an explicit getter/setter pair or a plain field",
                    ));
                }
                _ => {}
            }
        }
        self.this_is_class.push(true);
        oxc_ast_visit::walk::walk_class(self, class);
        self.this_is_class.pop();
    }

    fn visit_expression(&mut self, e: &Expression<'a>) {
        if let Expression::PrivateInExpression(p) = e {
            self.out.push((
                p.span.start,
                "private brand check (`#field in object`)",
                "Use `instanceof` to test whether a value is an instance of the class",
            ));
        }
        oxc_ast_visit::walk::walk_expression(self, e);
    }

    fn visit_object_expression(&mut self, e: &ObjectExpression<'a>) {
        for property in &e.properties {
            match property {
                ObjectPropertyKind::ObjectProperty(p) => {
                    let mut finder = ObjectSuperFinder { found: false };
                    finder.visit_expression(&p.value);
                    if finder.found {
                        self.out.push((
                            p.span.start,
                            "`super` in an object-literal method",
                            "Call the base method from a class method, or name the object explicitly",
                        ));
                    }
                    if let Some(key) = p.key.as_expression() {
                        self.visit_expression(key);
                    }
                    // Methods and function-valued properties bind their own
                    // `this` to the object; arrows inherit the surrounding one.
                    let own_this = matches!(&p.value, Expression::FunctionExpression(_));
                    if own_this {
                        self.this_is_class.push(false);
                    }
                    self.visit_expression(&p.value);
                    if own_this {
                        self.this_is_class.pop();
                    }
                }
                ObjectPropertyKind::SpreadProperty(s) => self.visit_expression(&s.argument),
            }
        }
    }

    fn visit_for_statement(&mut self, s: &ForStatement<'a>) {
        if let Some(ForStatementInit::VariableDeclaration(decl)) = &s.init {
            if decl
                .declarations
                .iter()
                .any(|d| !matches!(&d.id, BindingPattern::BindingIdentifier(_)))
            {
                self.out.push((
                    s.span.start,
                    "destructuring in a for-loop initializer",
                    "Declare and destructure the values before the loop, then use the bound names in the initializer",
                ));
            }
        }
        oxc_ast_visit::walk::walk_for_statement(self, s);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let Some(init) = &d.init {
            match &d.id {
                BindingPattern::ArrayPattern(_) if self.is_string_like(init) => {
                    self.out.push((
                        d.span.start,
                        "string/iterable destructuring",
                        "Index the string explicitly (`text[0]`) or destructure an array",
                    ));
                }
                BindingPattern::ObjectPattern(object)
                    if object.rest.is_some() && self.class_instance(init).is_some() =>
                {
                    self.out.push((
                        d.span.start,
                        "object rest from a class instance",
                        "Read the fields individually; class instances have no runtime property bag",
                    ));
                }
                _ => {}
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
        if !self.computed_write_spans.contains(&m.span.start)
            && self.class_instance(&m.object).is_some()
        {
            self.out.push((
                m.span.start,
                "computed access on a class instance (`obj[key]`)",
                "Use a declared field name; class instances have fixed C++ members",
            ));
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, m);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        match &a.left {
            AssignmentTarget::ComputedMemberExpression(m)
                if self.class_instance(&m.object).is_some() =>
            {
                self.computed_write_spans.insert(m.span.start);
                self.out.push((
                    a.span.start,
                    "computed write to a class instance (`obj[key] = value`)",
                    "Use a declared field name; class instances have fixed C++ members",
                ));
            }
            AssignmentTarget::ArrayAssignmentTarget(_) if self.is_string_like(&a.right) => {
                self.out.push((
                    a.span.start,
                    "string/iterable destructuring assignment",
                    "Index the string explicitly (`text[0]`) or destructure an array",
                ));
            }
            AssignmentTarget::ObjectAssignmentTarget(object)
                if object.rest.is_some() && self.class_instance(&a.right).is_some() =>
            {
                self.out.push((
                    a.span.start,
                    "object rest assignment from a class instance",
                    "Read the fields individually; class instances have no runtime property bag",
                ));
            }
            _ => {}
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, a);
    }
}

fn gap_annotation_text<'s>(source: &'s str, ann: &TSTypeAnnotation<'_>) -> &'s str {
    let span = ann.span();
    source
        .get(span.start as usize..span.end as usize)
        .unwrap_or_default()
        .trim_start_matches(':')
        .trim()
}

fn gap_reference_symbol(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
}

/// Collector for `Date` reference spans used in unsupported positions.
/// Supported positions (`new Date(...)`, direct `Date.now()` /
/// `Date.parse(...)` calls, and statics owned by `mx-js-member`) mark
/// their reference consumed so the bare-reference pass stays quiet.
struct DateUsageVisitor<'s> {
    date_spans: &'s HashSet<u32>,
    consumed: HashSet<u32>,
    out: Vec<(u32, String, &'static str, &'static str)>,
}

impl<'a> Visit<'a> for DateUsageVisitor<'_> {
    fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee {
            if id.name.as_str() == "Date" && self.date_spans.contains(&id.span.start) {
                self.consumed.insert(id.span.start);
                if e.arguments.len() > 7 {
                    self.out.push((
                        e.span.start,
                        "`new Date(...)` with more than seven arguments".to_string(),
                        "Pass at most year, month, day, hours, minutes, seconds, and milliseconds",
                        "mx-js-syntax",
                    ));
                }
            }
        }
        oxc_ast_visit::walk::walk_new_expression(self, e);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee {
            if id.name.as_str() == "Date" && self.date_spans.contains(&id.span.start) {
                self.consumed.insert(id.span.start);
                self.out.push((
                    e.span.start,
                    "`Date()` without `new` returns a string".to_string(),
                    "Use `new Date(...)` for a Date value, or `Date.now()` for a timestamp",
                    "mx-js-syntax",
                ));
            }
        }
        if let Expression::StaticMemberExpression(m) = &e.callee {
            if let Expression::Identifier(id) = &m.object {
                if id.name.as_str() == "Date" && self.date_spans.contains(&id.span.start) {
                    let prop = m.property.name.as_str();
                    if matches!(prop, "now" | "parse") {
                        self.consumed.insert(id.span.start);
                        let max = usize::from(prop != "now");
                        if e.arguments.len() > max {
                            let message = if prop == "now" {
                                "`Date.now(...)` takes no arguments".to_string()
                            } else {
                                "`Date.parse(...)` takes a single string argument".to_string()
                            };
                            self.out.push((
                                e.span.start,
                                message,
                                "Remove the extra arguments",
                                "mx-js-syntax",
                            ));
                        }
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, e);
    }

    fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(id) = &e.object {
            if id.name.as_str() == "Date" && self.date_spans.contains(&id.span.start) {
                let prop = e.property.name.as_str();
                if matches!(prop, "now" | "parse") {
                    // Call callees were consumed by the parent call;
                    // a remaining reference is the function value.
                    if !self.consumed.contains(&id.span.start) {
                        self.out.push((
                            e.span.start,
                            format!("`Date.{prop}` used as a value"),
                            "Call it directly: `Date.now()` or `Date.parse(text)`",
                            "mx-js-member",
                        ));
                    }
                }
                // Either way the member visitor owns unsupported statics;
                // the Date reference itself is explained.
                self.consumed.insert(id.span.start);
            }
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, e);
    }
}

/// `Date` subset gates: only `new Date(...)` (up to seven calendar parts)
/// and direct `Date.now()` / `Date.parse(text)` calls lower. `Date()`
/// without `new`, over-arity constructors, static call arity, and bare
/// `Date` / `Date.now` / `Date.parse` values are rejected here. Instance
/// methods are owned by `mx-js-method`; unsupported statics by
/// `mx-js-member`.
fn check_date_usage(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    // A user binding named `Date` shadows the builtin for the whole file
    // (the translator disables its Date lowering in that case too).
    if scoping.symbol_names().any(|name| name == "Date") {
        return Vec::new();
    }
    let mut date_spans = HashSet::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        if atom != "Date" {
            continue;
        }
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            date_spans.insert(semantic.nodes().get_node(node_id).span().start);
        }
    }
    if date_spans.is_empty() {
        return Vec::new();
    }
    let skip = collect_skip_spans(program);
    let mut visitor =
        DateUsageVisitor { date_spans: &date_spans, consumed: HashSet::new(), out: Vec::new() };
    visitor.visit_program(program);
    for start in date_spans.difference(&visitor.consumed) {
        if skip.type_ranges.iter().any(|(s, e)| *start >= *s && *start < *e) {
            continue;
        }
        if skip.tags.contains(start) || skip.intrinsics.contains(start) {
            continue;
        }
        visitor.out.push((
            *start,
            "`Date` used as a value".to_string(),
            "Use `new Date(...)`, `Date.now()`, or `Date.parse(text)`",
            "mx-js-member",
        ));
    }
    visitor.out.sort_by_key(|(start, ..)| *start);
    let mut out = Vec::new();
    for (start, message, hint, code) in visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        out.push(LintError {
            severity: "error".into(),
            code: code.into(),
            message,
            suggestion: Some(hint.into()),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// Collect every identifier bound by a binding pattern.
fn collect_pattern_identifiers<'b, 'a>(
    pattern: &'b BindingPattern<'a>,
    out: &mut Vec<&'b BindingIdentifier<'a>>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id),
        BindingPattern::AssignmentPattern(assign) => {
            collect_pattern_identifiers(&assign.left, out);
        }
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                collect_pattern_identifiers(&property.value, out);
            }
            if let Some(rest) = &object.rest {
                collect_pattern_identifiers(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array.elements.iter().flatten() {
                collect_pattern_identifiers(element, out);
            }
            if let Some(rest) = &array.rest {
                collect_pattern_identifiers(&rest.argument, out);
            }
        }
    }
}

/// True when `ref_scope` sits inside a function/arrow nested under
/// `decl_scope`. References in nested functions run later (or on demand),
/// so they neither prove a TDZ hit nor force a `var` to start `undefined`.
fn is_nested_execution_scope(scoping: &Scoping, ref_scope: ScopeId, decl_scope: ScopeId) -> bool {
    if ref_scope == decl_scope {
        return false;
    }
    for scope in scoping.scope_ancestors(ref_scope) {
        if scope == decl_scope {
            return false;
        }
        if scoping.scope_flags(scope).is_var() {
            return true;
        }
    }
    false
}

/// Initializers a hoisted `var` cannot represent once it must start as
/// `undefined`: lambdas, class instances, and heap values have no
/// `JsValue` conversion.
fn unsupported_late_var_init(expr: &Expression) -> bool {
    match expr {
        Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::NewExpression(_) => true,
        Expression::ParenthesizedExpression(p) => unsupported_late_var_init(&p.expression),
        Expression::TSAsExpression(e) => unsupported_late_var_init(&e.expression),
        Expression::TSSatisfiesExpression(e) => unsupported_late_var_init(&e.expression),
        Expression::TSNonNullExpression(e) => unsupported_late_var_init(&e.expression),
        _ => false,
    }
}

struct DeclarationCheckVisitor<'s, 'a> {
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'a>,
    out: Vec<(u32, String, String)>,
}

impl<'a> Visit<'a> for DeclarationCheckVisitor<'_, 'a> {
    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        let lexical = decl.kind.is_lexical();
        for declarator in &decl.declarations {
            let mut ids = Vec::new();
            collect_pattern_identifiers(&declarator.id, &mut ids);
            let init_span = declarator.init.as_ref().map(GetSpan::span);
            let destructured = !matches!(&declarator.id, BindingPattern::BindingIdentifier(_));
            for id in ids {
                let Some(symbol_id) = id.symbol_id.get() else { continue };
                let decl_scope = self.scoping.symbol_scope_id(symbol_id);
                let decl_pos = id.span.start;
                let mut tdz_start: Option<u32> = None;
                let mut late = false;
                for &reference_id in self.scoping.get_resolved_reference_ids(symbol_id) {
                    let reference = self.scoping.get_reference(reference_id);
                    let span = self.nodes.get_node(reference.node_id()).span();
                    let in_own_init = init_span
                        .is_some_and(|init| span.start >= init.start && span.end <= init.end);
                    let nested =
                        is_nested_execution_scope(self.scoping, reference.scope_id(), decl_scope);
                    if lexical {
                        if nested {
                            continue;
                        }
                        if span.start < decl_pos || in_own_init {
                            tdz_start.get_or_insert(span.start);
                        }
                    } else {
                        let read_before = !nested && reference.is_read() && span.start < decl_pos;
                        let read_own_init = !nested && reference.is_read() && in_own_init;
                        let nested_outside_init = nested && !in_own_init;
                        if read_before || read_own_init || nested_outside_init {
                            late = true;
                        }
                    }
                }
                if lexical {
                    if let Some(start) = tdz_start {
                        self.out.push((
                            start,
                            format!(
                                "`{}` is used before its declaration (temporal dead zone)",
                                id.name
                            ),
                            "Move the declaration before the first use, or use `var`".into(),
                        ));
                    }
                    continue;
                }
                if destructured {
                    self.out.push((
                        declarator.id.span().start,
                        "destructured `var` declarations are not supported".into(),
                        "Use `let` or `const` destructuring instead".into(),
                    ));
                }
                if declarator.init.is_some() {
                    let flags = self.scoping.symbol_flags(symbol_id);
                    if flags.intersects(SymbolFlags::Function | SymbolFlags::Class) {
                        self.out.push((
                            declarator.span().start,
                            format!(
                                "`var {}` redeclares a function or class in the same scope",
                                id.name
                            ),
                            "Rename the binding, or use `let`/`const`".into(),
                        ));
                    }
                }
                if late {
                    if let Some(init) = &declarator.init {
                        if unsupported_late_var_init(init) {
                            self.out.push((
                                init.span().start,
                                format!(
                                    "`var {}` is read before its declaration and its initializer cannot start as `undefined`",
                                    id.name
                                ),
                                "Move the declaration before the first use, or use `let`/`const`"
                                    .into(),
                            ));
                        }
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declaration(self, decl);
    }
}

fn check_js_declarations(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let mut visitor = DeclarationCheckVisitor {
        scoping: semantic.scoping(),
        nodes: semantic.nodes(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor
        .out
        .iter()
        .map(|(start, message, hint)| {
            let (line, col) = offset_to_line_col_fast(offsets, *start);
            LintError {
                severity: "error".into(),
                code: "mx-js-syntax".into(),
                message: message.clone(),
                suggestion: Some(hint.clone()),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

/// Receiver kinds the method rule can prove: literals, and state
/// bindings whose type argument or initializer pins them down.
/// Anything else (params, call results, reassigned bindings) stays
/// quiet — an unprovable receiver is never an error.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecvKind {
    Str,
    Arr,
    Obj,
    Num,
    Bool,
    Date,
    Url,
    UrlParams,
}

/// Builtin namespace members with native lowering (mirrors the
/// translator's emit_js_builtin): anything else on these roots stays
/// an mx-js-member error.
fn supported_builtin_member(root: &str, member: &str) -> bool {
    matches!(
        (root, member),
        (
            "Math",
            "PI" | "E"
                | "LN2"
                | "LN10"
                | "LOG2E"
                | "LOG10E"
                | "SQRT1_2"
                | "SQRT2"
                | "min"
                | "max"
                | "abs"
                | "floor"
                | "ceil"
                | "round"
                | "pow"
                | "sqrt"
                | "trunc"
                | "sign"
                | "cbrt"
                | "exp"
                | "expm1"
                | "log"
                | "log2"
                | "log10"
                | "log1p"
                | "sin"
                | "cos"
                | "tan"
                | "asin"
                | "acos"
                | "atan"
                | "atan2"
                | "sinh"
                | "cosh"
                | "tanh"
                | "hypot"
                | "fround"
                | "random"
        ) | ("JSON", "parse" | "stringify")
            | (
                "Number",
                "isFinite"
                    | "isNaN"
                    | "isInteger"
                    | "isSafeInteger"
                    | "parseInt"
                    | "parseFloat"
                    | "MAX_SAFE_INTEGER"
                    | "MIN_SAFE_INTEGER"
                    | "EPSILON"
                    | "MAX_VALUE"
                    | "MIN_VALUE"
                    | "POSITIVE_INFINITY"
                    | "NEGATIVE_INFINITY"
                    | "NaN"
            )
            | ("String", "fromCharCode" | "raw")
            | ("Object", "keys" | "values" | "entries" | "assign" | "fromEntries" | "hasOwn")
            | ("Array", "isArray" | "from" | "of")
            | ("Date", "now" | "parse")
    )
}

/// Value conversions and numeric globals lowered by the translator
/// (call form only — `new String()` stays an error).
const CONVERSION_CALLS: &[&str] = &["String", "Number", "Boolean", "parseInt", "parseFloat"];

/// Supported methods per receiver kind, mirroring the translator:
/// string helpers (`StringMethod`), `JsArray::{push,pop}`,
/// `JsObject::{has,keys,get}`, numbers/booleans (`toString`).
/// Mirrors `morph::Date` in runtime/cpp/types/js_date.h. Timezone-aware
/// formatting (toString/toLocaleString) is intentionally absent.
const DATE_METHODS: &[&str] = &[
    "getTime",
    "valueOf",
    "toISOString",
    "getFullYear",
    "getMonth",
    "getDate",
    "getDay",
    "getHours",
    "getMinutes",
    "getSeconds",
    "getMilliseconds",
    "getUTCFullYear",
    "getUTCMonth",
    "getUTCDate",
    "getUTCDay",
    "getUTCHours",
    "getUTCMinutes",
    "getUTCSeconds",
    "getUTCMilliseconds",
];

const fn supported_methods(kind: RecvKind) -> &'static [&'static str] {
    match kind {
        RecvKind::Str => &[
            "toUpperCase",
            "toLowerCase",
            "charAt",
            "indexOf",
            "lastIndexOf",
            "substring",
            "substr",
            "slice",
            "trim",
            "trimStart",
            "trimEnd",
            "replace",
            "replaceAll",
            "split",
            "match",
            "matchAll",
            "search",
            "padStart",
            "padEnd",
            "repeat",
            "startsWith",
            "endsWith",
            "includes",
            "localeCompare",
            "normalize",
            "toLocaleUpperCase",
            "toLocaleLowerCase",
            "toString",
            "at",
            "codePointAt",
            "concat",
            "hasOwnProperty",
        ],
        RecvKind::Arr => &[
            "push",
            "pop",
            "join",
            "slice",
            "concat",
            "includes",
            "indexOf",
            "lastIndexOf",
            "at",
            "reverse",
            "map",
            "filter",
            "forEach",
            "reduce",
            "find",
            "findIndex",
            "some",
            "every",
            "sort",
            "splice",
            "shift",
            "unshift",
            "fill",
            "flat",
            "flatMap",
            "toString",
            "findLast",
            "findLastIndex",
            "reduceRight",
            "toSorted",
            "toReversed",
            "toSpliced",
            "with",
            "copyWithin",
            "hasOwnProperty",
        ],
        RecvKind::Obj => &["has", "keys", "get", "values", "entries", "hasOwnProperty"],
        RecvKind::Num => &["toString", "toFixed", "toPrecision", "toExponential"],
        RecvKind::Bool => &["toString"],
        RecvKind::Date => DATE_METHODS,
        RecvKind::Url => &["toString"],
        RecvKind::UrlParams => &[
            "append", "delete", "get", "getAll", "has", "set", "sort", "keys", "values", "entries",
            "forEach", "toString",
        ],
    }
}

const fn recv_kind_name(kind: RecvKind) -> &'static str {
    match kind {
        RecvKind::Str => "strings",
        RecvKind::Arr => "arrays",
        RecvKind::Obj => "objects",
        RecvKind::Num => "numbers",
        RecvKind::Bool => "booleans",
        RecvKind::Date => "dates",
        RecvKind::Url => "URLs",
        RecvKind::UrlParams => "URLSearchParams",
    }
}

fn sniff_state_kind(type_arg: Option<&str>, init: &str) -> Option<RecvKind> {
    if let Some(t) = type_arg.map(str::trim) {
        match t {
            "string" | "String" => return Some(RecvKind::Str),
            "number" | "Number" => return Some(RecvKind::Num),
            "boolean" | "Boolean" => return Some(RecvKind::Bool),
            "Date" => return Some(RecvKind::Date),
            _ => {}
        }
        if t.starts_with("Array") || t.ends_with("[]") {
            return Some(RecvKind::Arr);
        }
        if t.starts_with('{') || t == "object" || t == "Object" {
            return Some(RecvKind::Obj);
        }
        return None;
    }
    let init = init.trim();
    if init.starts_with('"') || init.starts_with('\'') || init.starts_with('`') {
        Some(RecvKind::Str)
    } else if init.starts_with('[') {
        Some(RecvKind::Arr)
    } else if init.starts_with('{') {
        Some(RecvKind::Obj)
    } else if init == "true" || init == "false" {
        Some(RecvKind::Bool)
    } else if init.parse::<f64>().is_ok() {
        Some(RecvKind::Num)
    } else if init.starts_with("new Date(") || init.starts_with("new Date (") {
        Some(RecvKind::Date)
    } else {
        None
    }
}

/// Date values are native value types, not `JsValue`s. Contexts that would
/// require JS object coercion (string/number conversion, template
/// interpolation, operators, conditions, switch, unsupported members) have
/// no lowering; reject them instead of emitting C++ that cannot compile.
fn check_date_values(
    program: &Program,
    content: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    // ---- shared helpers -------------------------------------------------
    fn span_text<'s>(content: &'s str, start: u32, end: u32) -> &'s str {
        content.get(start as usize..end as usize).unwrap_or("").trim()
    }
    fn annotation_text<'s>(content: &'s str, ann: &TSTypeAnnotation<'_>) -> &'s str {
        span_text(content, ann.span().start, ann.span().end).trim_start_matches(':').trim()
    }
    fn strip<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
        match expr {
            Expression::ParenthesizedExpression(p) => strip(&p.expression),
            Expression::TSAsExpression(a) => strip(&a.expression),
            Expression::TSSatisfiesExpression(s) => strip(&s.expression),
            Expression::TSNonNullExpression(n) => strip(&n.expression),
            Expression::TSTypeAssertion(t) => strip(&t.expression),
            Expression::TSInstantiationExpression(i) => strip(&i.expression),
            _ => expr,
        }
    }
    fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    }
    fn target_symbol(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    }
    fn binding_name<'a>(pat: &'a BindingPattern<'_>) -> Option<&'a str> {
        match pat {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            BindingPattern::AssignmentPattern(a) => binding_name(&a.left),
            _ => None,
        }
    }
    fn property_name(key: &PropertyKey<'_>) -> Option<String> {
        match key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
            PropertyKey::StringLiteral(s) => Some(s.value.to_string()),
            PropertyKey::NumericLiteral(n) => Some(
                n.raw.as_ref().map(|raw| raw.to_string()).unwrap_or_else(|| n.value.to_string()),
            ),
            PropertyKey::PrivateIdentifier(p) => Some(format!("#{}", p.name)),
            _ => None,
        }
    }

    // ---- facts ----------------------------------------------------------
    #[derive(Clone, PartialEq, Eq)]
    enum ParamKind {
        Date,
        Other,
        Unknown,
        Callback(FnFact),
    }

    #[derive(Clone, PartialEq, Eq)]
    struct ParamFact {
        kind: ParamKind,
        defaulted: bool,
        optional: bool,
    }

    #[derive(Clone, PartialEq, Eq)]
    struct FnFact {
        params: Vec<ParamFact>,
        /// `Some(true)` for an exact `: Date` return, `Some(false)` for any
        /// other annotation, `None` when unannotated.
        return_annotation: Option<bool>,
    }

    impl FnFact {
        fn returns_date(&self) -> bool {
            self.return_annotation == Some(true)
        }
    }

    #[derive(Default)]
    struct Facts {
        date_global: bool,
        dates: HashSet<SymbolId>,
        functions: HashMap<SymbolId, FnFact>,
        methods: HashMap<(String, String), FnFact>,
        constructors: HashMap<String, FnFact>,
        class_date_fields: HashMap<String, HashSet<String>>,
        class_private_date_fields: HashMap<String, HashSet<String>>,
        class_instance_fields: HashMap<String, HashMap<String, String>>,
        instance_classes: HashMap<SymbolId, String>,
        function_aliases: HashMap<SymbolId, SymbolId>,
        class_aliases: HashMap<String, String>,
        class_names: HashSet<String>,
        class_by_span: HashMap<u32, String>,
    }

    fn resolve_class<'f>(facts: &'f Facts, name: &str) -> Option<&'f str> {
        let mut current: &'f str = match facts.class_aliases.get(name) {
            Some(next) => next.as_str(),
            None => return facts.class_names.get(name).map(String::as_str),
        };
        for _ in 0..8 {
            match facts.class_aliases.get(current) {
                Some(next) => current = next.as_str(),
                None => break,
            }
        }
        facts.class_names.get(current).map(String::as_str)
    }

    fn resolve_fn_alias(facts: &Facts, symbol: SymbolId) -> SymbolId {
        let mut current = symbol;
        for _ in 0..8 {
            match facts.function_aliases.get(&current) {
                Some(next) => current = *next,
                None => break,
            }
        }
        current
    }

    fn return_annotation(ann: Option<&TSTypeAnnotation<'_>>, content: &str) -> Option<bool> {
        ann.map(|ann| annotation_text(content, ann) == "Date")
    }

    fn params_facts(params: &FormalParameters<'_>, content: &str) -> Vec<ParamFact> {
        let mut out = Vec::new();
        for param in &params.items {
            let kind = match param.type_annotation.as_deref() {
                Some(ann) => {
                    let text = annotation_text(content, ann);
                    if text == "Date" {
                        ParamKind::Date
                    } else if let TSType::TSFunctionType(f) = &ann.type_annotation {
                        ParamKind::Callback(FnFact {
                            params: params_facts(&f.params, content),
                            return_annotation: return_annotation(Some(&f.return_type), content),
                        })
                    } else {
                        ParamKind::Other
                    }
                }
                None => ParamKind::Unknown,
            };
            out.push(ParamFact {
                kind,
                defaulted: param.initializer.is_some(),
                optional: param.optional,
            });
        }
        if let Some(rest) = &params.rest {
            let kind = match rest.type_annotation.as_deref() {
                Some(ann) => {
                    if annotation_text(content, ann) == "Date" {
                        ParamKind::Date
                    } else {
                        ParamKind::Other
                    }
                }
                None => ParamKind::Unknown,
            };
            out.push(ParamFact { kind, defaulted: false, optional: true });
        }
        out
    }

    fn function_fact_from_expr(expr: &Expression<'_>, content: &str) -> Option<FnFact> {
        match strip(expr) {
            Expression::FunctionExpression(f) => Some(FnFact {
                params: params_facts(&f.params, content),
                return_annotation: return_annotation(f.return_type.as_deref(), content),
            }),
            Expression::ArrowFunctionExpression(a) => Some(FnFact {
                params: params_facts(&a.params, content),
                return_annotation: return_annotation(a.return_type.as_deref(), content),
            }),
            _ => None,
        }
    }

    fn is_new_date(facts: &Facts, scoping: &Scoping, n: &NewExpression<'_>) -> bool {
        if !facts.date_global {
            return false;
        }
        match strip(&n.callee) {
            Expression::Identifier(id) => {
                id.name.as_str() == "Date" && symbol_of(scoping, id).is_none()
            }
            _ => false,
        }
    }

    fn class_of_expr<'f>(
        facts: &'f Facts,
        scoping: &Scoping,
        expr: &Expression<'_>,
        current_class: Option<&'f str>,
    ) -> Option<&'f str> {
        match strip(expr) {
            Expression::ThisExpression(_) => current_class,
            Expression::Identifier(id) => {
                let symbol = symbol_of(scoping, id)?;
                facts.instance_classes.get(&symbol).map(String::as_str)
            }
            Expression::NewExpression(n) => match strip(&n.callee) {
                Expression::Identifier(id) => {
                    if id.name.as_str() == "Date"
                        && facts.date_global
                        && symbol_of(scoping, id).is_none()
                    {
                        return None;
                    }
                    resolve_class(facts, id.name.as_str())
                }
                _ => None,
            },
            Expression::StaticMemberExpression(m) => {
                let class = class_of_expr(facts, scoping, &m.object, current_class)?;
                facts
                    .class_instance_fields
                    .get(class)?
                    .get(m.property.name.as_str())
                    .map(String::as_str)
            }
            Expression::PrivateFieldExpression(p) => {
                let class = class_of_expr(facts, scoping, &p.object, current_class)?;
                let key = format!("#{}", p.field.name);
                facts.class_instance_fields.get(class)?.get(&key).map(String::as_str)
            }
            _ => None,
        }
    }

    fn member_is_date_field(
        facts: &Facts,
        scoping: &Scoping,
        member: &StaticMemberExpression<'_>,
        current_class: Option<&str>,
    ) -> bool {
        let Some(class) = class_of_expr(facts, scoping, &member.object, current_class) else {
            return false;
        };
        facts
            .class_date_fields
            .get(class)
            .is_some_and(|fields| fields.contains(member.property.name.as_str()))
    }

    fn private_member_is_date(
        facts: &Facts,
        scoping: &Scoping,
        member: &PrivateFieldExpression<'_>,
        current_class: Option<&str>,
    ) -> bool {
        let Some(class) = class_of_expr(facts, scoping, &member.object, current_class) else {
            return false;
        };
        let key = format!("#{}", member.field.name);
        facts.class_private_date_fields.get(class).is_some_and(|fields| fields.contains(&key))
    }

    fn call_returns_date(
        facts: &Facts,
        scoping: &Scoping,
        call: &CallExpression<'_>,
        current_class: Option<&str>,
    ) -> bool {
        match strip(&call.callee) {
            Expression::Identifier(id) => {
                let Some(symbol) = symbol_of(scoping, id) else { return false };
                let symbol = resolve_fn_alias(facts, symbol);
                facts.functions.get(&symbol).is_some_and(FnFact::returns_date)
            }
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str();
                if let Expression::ThisExpression(_) = strip(&m.object) {
                    if let Some(class) = current_class {
                        return facts
                            .methods
                            .get(&(class.to_string(), prop.to_string()))
                            .is_some_and(FnFact::returns_date);
                    }
                }
                let Some(class) = class_of_expr(facts, scoping, &m.object, current_class) else {
                    return false;
                };
                facts
                    .methods
                    .get(&(class.to_string(), prop.to_string()))
                    .is_some_and(FnFact::returns_date)
            }
            _ => false,
        }
    }

    fn is_date_expr(
        facts: &Facts,
        scoping: &Scoping,
        expr: &Expression<'_>,
        current_class: Option<&str>,
    ) -> bool {
        match strip(expr) {
            Expression::NewExpression(n) => is_new_date(facts, scoping, n),
            Expression::Identifier(id) => {
                symbol_of(scoping, id).is_some_and(|symbol| facts.dates.contains(&symbol))
            }
            Expression::CallExpression(c) => call_returns_date(facts, scoping, c, current_class),
            Expression::StaticMemberExpression(m) => {
                member_is_date_field(facts, scoping, m, current_class)
            }
            Expression::PrivateFieldExpression(p) => {
                private_member_is_date(facts, scoping, p, current_class)
            }
            Expression::SequenceExpression(s) => s
                .expressions
                .last()
                .is_some_and(|last| is_date_expr(facts, scoping, last, current_class)),
            Expression::ConditionalExpression(c) => {
                is_date_expr(facts, scoping, &c.consequent, current_class)
                    && is_date_expr(facts, scoping, &c.alternate, current_class)
            }
            _ => false,
        }
    }

    // ---- collection -----------------------------------------------------
    struct ClassCollector {
        class_names: HashSet<String>,
        class_by_span: HashMap<u32, String>,
    }

    impl<'a> Visit<'a> for ClassCollector {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(init) = &d.init {
                    if let Some(class) = unwrap_class_expression(init) {
                        self.class_by_span.insert(class.span.start, id.name.to_string());
                        self.class_names.insert(id.name.to_string());
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }

        fn visit_class(&mut self, c: &Class<'a>) {
            let name = self
                .class_by_span
                .get(&c.span.start)
                .cloned()
                .or_else(|| c.id.as_ref().map(|id| id.name.to_string()));
            if let Some(name) = name {
                self.class_by_span.insert(c.span.start, name.clone());
                self.class_names.insert(name);
            }
            oxc_ast_visit::walk::walk_class(self, c);
        }
    }

    struct ClassAliasCollector<'s> {
        class_names: &'s HashSet<String>,
        aliases: HashMap<String, String>,
    }

    impl<'a> Visit<'a> for ClassAliasCollector<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(Expression::Identifier(src)) = d.init.as_ref() {
                    if self.class_names.contains(src.name.as_str())
                        && !self.class_names.contains(id.name.as_str())
                    {
                        self.aliases.insert(id.name.to_string(), src.name.to_string());
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
    }

    struct FactCollector<'s> {
        content: &'s str,
        scoping: &'s Scoping,
        facts: Facts,
        class_stack: Vec<String>,
    }

    impl<'s> FactCollector<'s> {
        fn collect_class(&mut self, class: &Class<'_>, name: &str) {
            for element in &class.body.body {
                match element {
                    ClassElement::PropertyDefinition(p) => {
                        let Some(field) = property_name(&p.key) else { continue };
                        let private = matches!(&p.key, PropertyKey::PrivateIdentifier(_));
                        let annotation = p
                            .type_annotation
                            .as_deref()
                            .map(|ann| annotation_text(self.content, ann));
                        let annotated_date =
                            annotation.is_some_and(|text| text == "Date" && self.facts.date_global);
                        let annotated_class = annotation
                            .and_then(|text| resolve_class(&self.facts, text))
                            .map(str::to_string);
                        let init_class = p
                            .value
                            .as_ref()
                            .and_then(|value| {
                                class_of_expr(&self.facts, self.scoping, value, Some(name))
                            })
                            .map(str::to_string);
                        if annotated_date {
                            if private {
                                self.facts
                                    .class_private_date_fields
                                    .entry(name.to_string())
                                    .or_default()
                                    .insert(field.clone());
                            } else {
                                self.facts
                                    .class_date_fields
                                    .entry(name.to_string())
                                    .or_default()
                                    .insert(field.clone());
                            }
                        }
                        if let Some(class) = annotated_class.or(init_class) {
                            let key = if private { format!("#{field}") } else { field };
                            self.facts
                                .class_instance_fields
                                .entry(name.to_string())
                                .or_default()
                                .insert(key, class);
                        }
                    }
                    ClassElement::MethodDefinition(m) => {
                        let Some(method) = property_name(&m.key) else { continue };
                        let fact = FnFact {
                            params: params_facts(&m.value.params, self.content),
                            return_annotation: return_annotation(
                                m.value.return_type.as_deref(),
                                self.content,
                            ),
                        };
                        match m.kind {
                            MethodDefinitionKind::Constructor => {
                                self.facts.constructors.insert(name.to_string(), fact);
                                for param in &m.value.params.items {
                                    if param.accessibility.is_none() {
                                        continue;
                                    }
                                    let Some(field) = binding_name(&param.pattern) else {
                                        continue;
                                    };
                                    let annotation = param
                                        .type_annotation
                                        .as_deref()
                                        .map(|ann| annotation_text(self.content, ann));
                                    if annotation.is_some_and(|text| {
                                        text == "Date" && self.facts.date_global
                                    }) {
                                        self.facts
                                            .class_date_fields
                                            .entry(name.to_string())
                                            .or_default()
                                            .insert(field.to_string());
                                    } else if let Some(class) = annotation.and_then(|text| {
                                        resolve_class(&self.facts, text).map(str::to_string)
                                    }) {
                                        self.facts
                                            .class_instance_fields
                                            .entry(name.to_string())
                                            .or_default()
                                            .insert(field.to_string(), class);
                                    }
                                }
                            }
                            MethodDefinitionKind::Get => {
                                if fact.returns_date() {
                                    self.facts
                                        .class_date_fields
                                        .entry(name.to_string())
                                        .or_default()
                                        .insert(method.clone());
                                }
                                self.facts.methods.insert((name.to_string(), method), fact);
                            }
                            _ => {
                                self.facts.methods.insert((name.to_string(), method), fact);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    impl<'a> Visit<'a> for FactCollector<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(symbol) = id.symbol_id.get() {
                    if let Some(ann) = d.type_annotation.as_deref() {
                        let text = annotation_text(self.content, ann);
                        if text == "Date" && self.facts.date_global {
                            self.facts.dates.insert(symbol);
                        } else if let Some(class) =
                            resolve_class(&self.facts, text).map(str::to_string)
                        {
                            self.facts.instance_classes.insert(symbol, class);
                        }
                        if let TSType::TSFunctionType(f) = &ann.type_annotation {
                            self.facts.functions.insert(
                                symbol,
                                FnFact {
                                    params: params_facts(&f.params, self.content),
                                    return_annotation: return_annotation(
                                        Some(&f.return_type),
                                        self.content,
                                    ),
                                },
                            );
                        }
                    }
                    if let Some(fact) =
                        d.init.as_ref().and_then(|init| function_fact_from_expr(init, self.content))
                    {
                        self.facts.functions.entry(symbol).or_insert(fact);
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }

        fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                if let Some(symbol) = id.symbol_id.get() {
                    if let Some(ann) = p.type_annotation.as_deref() {
                        let text = annotation_text(self.content, ann);
                        if text == "Date" && self.facts.date_global {
                            self.facts.dates.insert(symbol);
                        } else if let Some(class) =
                            resolve_class(&self.facts, text).map(str::to_string)
                        {
                            self.facts.instance_classes.insert(symbol, class);
                        }
                        if let TSType::TSFunctionType(f) = &ann.type_annotation {
                            self.facts.functions.entry(symbol).or_insert(FnFact {
                                params: params_facts(&f.params, self.content),
                                return_annotation: return_annotation(
                                    Some(&f.return_type),
                                    self.content,
                                ),
                            });
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_formal_parameter(self, p);
        }

        fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
            if let Some(id) = &f.id {
                if let Some(symbol) = id.symbol_id.get() {
                    self.facts.functions.entry(symbol).or_insert(FnFact {
                        params: params_facts(&f.params, self.content),
                        return_annotation: return_annotation(
                            f.return_type.as_deref(),
                            self.content,
                        ),
                    });
                }
            }
            oxc_ast_visit::walk::walk_function(self, f, flags);
        }

        fn visit_class(&mut self, c: &Class<'a>) {
            let name = self.facts.class_by_span.get(&c.span.start).cloned();
            if let Some(name) = &name {
                self.class_stack.push(name.clone());
                self.collect_class(c, name);
            }
            oxc_ast_visit::walk::walk_class(self, c);
            if name.is_some() {
                self.class_stack.pop();
            }
        }
    }

    struct Propagator<'s> {
        facts: &'s mut Facts,
        scoping: &'s Scoping,
        class_stack: Vec<String>,
        changed: bool,
    }

    impl<'a> Visit<'a> for Propagator<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(symbol) = id.symbol_id.get() {
                    if let Some(init) = &d.init {
                        let current = self.class_stack.last().map(String::as_str);
                        let is_date = is_date_expr(self.facts, self.scoping, init, current);
                        if is_date && self.facts.dates.insert(symbol) {
                            self.changed = true;
                        }
                        let class = class_of_expr(self.facts, self.scoping, init, current)
                            .map(str::to_string);
                        if let Some(class) = class {
                            if self.facts.instance_classes.get(&symbol) != Some(&class) {
                                self.facts.instance_classes.insert(symbol, class);
                                self.changed = true;
                            }
                        }
                        if let Expression::Identifier(src) = strip(init) {
                            if let Some(src_symbol) = symbol_of(self.scoping, src) {
                                let src_symbol = resolve_fn_alias(self.facts, src_symbol);
                                if let Some(fact) = self.facts.functions.get(&src_symbol).cloned() {
                                    if !self.facts.functions.contains_key(&symbol) {
                                        self.facts.functions.insert(symbol, fact);
                                        self.changed = true;
                                    }
                                    if src_symbol != symbol
                                        && self.facts.function_aliases.get(&symbol)
                                            != Some(&src_symbol)
                                    {
                                        self.facts.function_aliases.insert(symbol, src_symbol);
                                        self.changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }

        fn visit_class(&mut self, c: &Class<'a>) {
            let name = self.facts.class_by_span.get(&c.span.start).cloned();
            if let Some(name) = &name {
                self.class_stack.push(name.clone());
                for element in &c.body.body {
                    if let ClassElement::PropertyDefinition(p) = element {
                        if let (Some(field), Some(value)) =
                            (property_name(&p.key), p.value.as_ref())
                        {
                            let current = Some(name.as_str());
                            let class = class_of_expr(self.facts, self.scoping, value, current)
                                .map(str::to_string);
                            if let Some(class) = class {
                                let key = if matches!(&p.key, PropertyKey::PrivateIdentifier(_)) {
                                    format!("#{field}")
                                } else {
                                    field
                                };
                                let fields = self
                                    .facts
                                    .class_instance_fields
                                    .entry(name.clone())
                                    .or_default();
                                if fields.get(&key) != Some(&class) {
                                    fields.insert(key, class);
                                    self.changed = true;
                                }
                            }
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_class(self, c);
            if name.is_some() {
                self.class_stack.pop();
            }
        }
    }

    // ---- fact assembly --------------------------------------------------
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let has_date_binding = scoping.symbol_names().any(|name| name == "Date");
    let has_date_reference = scoping.root_unresolved_references().keys().any(|atom| atom == "Date");
    let date_global = !has_date_binding && has_date_reference;

    let mut classes = ClassCollector { class_names: HashSet::new(), class_by_span: HashMap::new() };
    classes.visit_program(program);
    let mut aliases =
        ClassAliasCollector { class_names: &classes.class_names, aliases: HashMap::new() };
    aliases.visit_program(program);

    let mut facts = Facts {
        date_global,
        class_names: classes.class_names.clone(),
        class_by_span: classes.class_by_span,
        class_aliases: aliases.aliases,
        ..Facts::default()
    };
    let mut collector =
        FactCollector { content, scoping, facts: Facts::default(), class_stack: Vec::new() };
    collector.facts = std::mem::take(&mut facts);
    collector.visit_program(program);
    let mut facts = collector.facts;

    for _ in 0..16 {
        let mut propagator =
            Propagator { facts: &mut facts, scoping, class_stack: Vec::new(), changed: false };
        propagator.visit_program(program);
        if !propagator.changed {
            break;
        }
    }

    // ---- value-position visitor ----------------------------------------
    // Member expressions used as call callees are owned by
    // `check_js_method_calls`; the member-value gate must not duplicate them.
    struct Callees {
        spans: HashSet<u32>,
    }

    impl<'a> Visit<'a> for Callees {
        fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
            if let Some(member) = e.callee.as_member_expression() {
                self.spans.insert(member.span().start);
            }
            oxc_ast_visit::walk::walk_call_expression(self, e);
        }
        fn visit_chain_expression(&mut self, e: &ChainExpression<'a>) {
            if let ChainElement::CallExpression(call) = &e.expression {
                if let Some(member) = call.callee.as_member_expression() {
                    self.spans.insert(member.span().start);
                }
            }
            oxc_ast_visit::walk::walk_chain_expression(self, e);
        }
    }

    let mut callees = Callees { spans: HashSet::new() };
    callees.visit_program(program);
    let state_kinds = collect_state_kinds(program, content);

    #[derive(Clone, Copy)]
    struct FnCtx {
        return_date: bool,
    }

    struct Visitor<'s> {
        facts: &'s Facts,
        scoping: &'s Scoping,
        content: &'s str,
        callees: &'s HashSet<u32>,
        state_kinds: &'s HashMap<String, RecvKind>,
        class_stack: Vec<String>,
        fn_stack: Vec<FnCtx>,
        out: Vec<(u32, String, String, &'static str)>,
    }

    impl<'s> Visitor<'s> {
        fn current_class(&self) -> Option<&str> {
            self.class_stack.iter().rev().find(|class| !class.is_empty()).map(String::as_str)
        }
        fn is_date(&self, expr: &Expression<'_>) -> bool {
            is_date_expr(self.facts, self.scoping, expr, self.current_class())
        }
        fn gate(
            &mut self,
            start: u32,
            message: impl Into<String>,
            hint: impl Into<String>,
            code: &'static str,
        ) {
            self.out.push((start, message.into(), hint.into(), code));
        }
        fn gate_condition(&mut self, expr: &Expression<'_>) {
            if self.is_date(expr) {
                self.gate(
                    expr.span().start,
                    "Date values cannot be used as conditions",
                    "Date values are always truthy; compare `.getTime()` explicitly",
                    "mx-js-syntax",
                );
            }
        }
        fn method_checker_covers(&self, object: &Expression<'_>) -> bool {
            match strip(object) {
                Expression::NewExpression(n) => is_new_date(self.facts, self.scoping, n),
                Expression::Identifier(id) => {
                    self.state_kinds.get(id.name.as_str()) == Some(&RecvKind::Date)
                }
                _ => false,
            }
        }
        fn is_date_returning_callback(&self, expr: &Expression<'_>) -> bool {
            match strip(expr) {
                Expression::ArrowFunctionExpression(a) => {
                    return_annotation(a.return_type.as_deref(), self.content) == Some(true)
                }
                Expression::FunctionExpression(f) => {
                    return_annotation(f.return_type.as_deref(), self.content) == Some(true)
                }
                Expression::Identifier(id) => symbol_of(self.scoping, id).is_some_and(|symbol| {
                    let symbol = resolve_fn_alias(self.facts, symbol);
                    self.facts.functions.get(&symbol).is_some_and(FnFact::returns_date)
                }),
                _ => false,
            }
        }
        fn check_args_against(
            &mut self,
            args: &[&Expression<'_>],
            params: &[ParamFact],
            fallback_span: u32,
            callee: &str,
        ) {
            for (index, arg) in args.iter().enumerate() {
                let is_date = self.is_date(arg);
                match params.get(index) {
                    Some(param) if param.kind == ParamKind::Date => {
                        if !is_date {
                            self.gate(
                                arg.span().start,
                                format!("`{callee}` expects a Date at argument {}", index + 1),
                                "Pass a Date value or call `.getTime()`",
                                "mx-js-syntax",
                            );
                        }
                    }
                    Some(_) | None => {
                        if is_date {
                            self.gate(
                                arg.span().start,
                                format!(
                                    "Date values cannot be passed to `{callee}` without a `: Date` parameter"
                                ),
                                "Annotate the parameter with `: Date` or pass `.getTime()`",
                                "mx-js-syntax",
                            );
                        }
                    }
                }
            }
            for (index, param) in params.iter().enumerate() {
                if param.kind == ParamKind::Date
                    && index >= args.len()
                    && !param.defaulted
                    && !param.optional
                {
                    self.gate(
                        fallback_span,
                        format!("`{callee}` is missing its Date argument"),
                        "Pass a Date value",
                        "mx-js-syntax",
                    );
                }
            }
        }
        fn check_date_receiver_call(&mut self, call: &CallExpression<'_>) -> bool {
            let Expression::StaticMemberExpression(member) = strip(&call.callee) else {
                return false;
            };
            if !self.is_date(&member.object) {
                return false;
            }
            let prop = member.property.name.as_str();
            if DATE_METHODS.contains(&prop) {
                if !call.arguments.is_empty() {
                    self.gate(
                        call.span.start,
                        format!("Date method `.{prop}()` takes no arguments"),
                        "Remove the extra arguments",
                        "mx-js-syntax",
                    );
                }
            } else if !self.method_checker_covers(&member.object) {
                self.gate(
                    member.span.start,
                    format!("Method `.{prop}()` is not implemented for dates"),
                    "Use a supported Date method or a `.cpp` helper",
                    "mx-js-method",
                );
            }
            true
        }
        fn check_call(&mut self, call: &CallExpression<'_>) {
            let args: Vec<&Expression<'_>> =
                call.arguments.iter().filter_map(|arg| arg.as_expression()).collect();
            if self.check_date_receiver_call(call) {
                return;
            }
            let callee = strip(&call.callee);
            if let Expression::StaticMemberExpression(member) = callee {
                if let Expression::Identifier(object) = strip(&member.object) {
                    if object.name.as_str() == "console" {
                        return;
                    }
                }
                let prop = member.property.name.as_str();
                let date_arg = args.first().is_some_and(|arg| self.is_date(arg));
                let any_date_arg = args.iter().any(|arg| self.is_date(arg));
                let specific = match (
                    match strip(&member.object) {
                        Expression::Identifier(object) => Some(object.name.as_str()),
                        _ => None,
                    },
                    prop,
                ) {
                    (Some("Math"), _) if any_date_arg => Some((
                        "`Math` functions cannot take Date values",
                        "Call `.getTime()` first",
                    )),
                    (Some("JSON"), "stringify") if date_arg => Some((
                        "`JSON.stringify(Date)` is not supported",
                        "Serialize `.toISOString()` explicitly",
                    )),
                    (Some("JSON"), "parse") if date_arg => {
                        Some(("`JSON.parse(Date)` is not supported", "Pass a string explicitly"))
                    }
                    (Some("Number"), "isNaN" | "isFinite" | "isInteger") if date_arg => {
                        Some(("`Number` checks cannot take Date values", "Call `.getTime()` first"))
                    }
                    (Some("Array"), "isArray") if date_arg => Some((
                        "`Array.isArray(Date)` is not supported",
                        "Date values are not arrays",
                    )),
                    (Some("Object"), "keys" | "values" | "entries") if date_arg => Some((
                        "`Object` enumeration cannot take Date values",
                        "Date values have no supported enumerable members",
                    )),
                    (Some("Date"), "parse") if self.facts.date_global && date_arg => {
                        Some(("`Date.parse(Date)` is not supported", "Call `.toISOString()` first"))
                    }
                    _ => None,
                };
                if let Some((message, hint)) = specific {
                    self.gate(call.span.start, message, hint, "mx-js-syntax");
                    return;
                }
                if any_date_arg {
                    let params = class_of_expr(
                        self.facts,
                        self.scoping,
                        &member.object,
                        self.current_class(),
                    )
                    .and_then(|class| {
                        self.facts.methods.get(&(class.to_string(), prop.to_string()))
                    })
                    .cloned();
                    if let Some(fact) = params {
                        let label = format!(".{prop}()");
                        self.check_args_against(&args, &fact.params, call.span.start, &label);
                    } else {
                        for arg in &args {
                            if self.is_date(arg) {
                                self.gate(
                                    arg.span().start,
                                    format!(
                                        "Date values cannot be passed to `.{prop}()` without a `: Date` parameter"
                                    ),
                                    "Pass `.getTime()` or annotate the parameter",
                                    "mx-js-syntax",
                                );
                            }
                        }
                    }
                }
                if !matches!(prop, "setTimeout" | "setInterval") {
                    for arg in &args {
                        if self.is_date_returning_callback(arg) {
                            self.gate(
                                arg.span().start,
                                "Date-returning callbacks are not supported here",
                                "Return `.getTime()` or annotate the callback as returning a supported value",
                                "mx-js-syntax",
                            );
                        }
                    }
                }
                return;
            }
            if let Expression::Identifier(id) = callee {
                let name = id.name.as_str();
                if matches!(name, "String" | "Number" | "Boolean" | "parseInt" | "parseFloat") {
                    if args.first().is_some_and(|arg| self.is_date(arg)) {
                        let (message, hint) = match name {
                            "String" => (
                                "`String(Date)` is not supported".to_string(),
                                "Call `.toISOString()` or `.getTime()` explicitly".to_string(),
                            ),
                            "Number" => (
                                "`Number(Date)` is not supported".to_string(),
                                "Call `.getTime()` for the timestamp".to_string(),
                            ),
                            "Boolean" => (
                                "`Boolean(Date)` is not supported".to_string(),
                                "Date values are always truthy; compare explicitly".to_string(),
                            ),
                            _ => (
                                format!("`{name}(Date)` is not supported"),
                                "Call `.toISOString()` first".to_string(),
                            ),
                        };
                        self.gate(call.span.start, message, hint, "mx-js-syntax");
                    }
                    return;
                }
                if matches!(name, "setTimeout" | "setInterval") {
                    for arg in &args {
                        if self.is_date(arg) {
                            self.gate(
                                arg.span().start,
                                "Date values cannot be used as timer callbacks or delays",
                                "Pass `.getTime()` for a delay",
                                "mx-js-syntax",
                            );
                        }
                    }
                    return;
                }
                if matches!(name, "clearTimeout" | "clearInterval") {
                    for arg in &args {
                        if self.is_date(arg) {
                            self.gate(
                                arg.span().start,
                                "Date values cannot be used as timer handles",
                                "Pass the handle returned by `setTimeout`/`setInterval`",
                                "mx-js-syntax",
                            );
                        }
                    }
                    return;
                }
                let symbol = symbol_of(self.scoping, id);
                if let Some(symbol) = symbol {
                    let symbol = resolve_fn_alias(self.facts, symbol);
                    if let Some(fact) = self.facts.functions.get(&symbol).cloned() {
                        self.check_args_against(&args, &fact.params, call.span.start, name);
                        return;
                    }
                }
                for arg in &args {
                    if self.is_date(arg) {
                        self.gate(
                            arg.span().start,
                            format!(
                                "Date values cannot be passed to `{name}` without a known `: Date` parameter"
                            ),
                            "Annotate the callee parameter with `: Date` or pass `.getTime()`",
                            "mx-js-syntax",
                        );
                    }
                }
                for arg in &args {
                    if self.is_date_returning_callback(arg) {
                        self.gate(
                            arg.span().start,
                            "Date-returning callbacks are not supported here",
                            "Return `.getTime()` or annotate the callback as returning a supported value",
                            "mx-js-syntax",
                        );
                    }
                }
                return;
            }
            // Unknown callee shape: no parameter facts, so Date arguments
            // cannot cross this boundary safely.
            for arg in &args {
                if self.is_date(arg) {
                    self.gate(
                        arg.span().start,
                        "Date values cannot be passed through this call",
                        "Pass `.getTime()` or annotate a supported parameter",
                        "mx-js-syntax",
                    );
                }
            }
            for arg in &args {
                if self.is_date_returning_callback(arg) {
                    self.gate(
                        arg.span().start,
                        "Date-returning callbacks are not supported here",
                        "Return `.getTime()` or annotate the callback as returning a supported value",
                        "mx-js-syntax",
                    );
                }
            }
        }
        fn target_is_date(&self, target: &AssignmentTarget<'_>) -> bool {
            match target {
                AssignmentTarget::AssignmentTargetIdentifier(id) => target_symbol(self.scoping, id)
                    .is_some_and(|symbol| self.facts.dates.contains(&symbol)),
                AssignmentTarget::StaticMemberExpression(member) => {
                    member_is_date_field(self.facts, self.scoping, member, self.current_class())
                }
                AssignmentTarget::PrivateFieldExpression(private) => {
                    private_member_is_date(self.facts, self.scoping, private, self.current_class())
                }
                _ => false,
            }
        }
        fn check_return_expr(&mut self, expr: &Expression<'_>) {
            let Some(ctx) = self.fn_stack.last().copied() else { return };
            let is_date = self.is_date(expr);
            if is_date && !ctx.return_date {
                self.gate(
                    expr.span().start,
                    "Date values cannot be returned without an explicit `: Date` return type",
                    "Annotate the function with `: Date` or return `.getTime()`",
                    "mx-js-syntax",
                );
            } else if !is_date && ctx.return_date {
                self.gate(
                    expr.span().start,
                    "A `: Date` function must return a Date value",
                    "Return a Date or change the return annotation",
                    "mx-js-syntax",
                );
            }
        }
        fn class_carries_date(&self, name: &str) -> bool {
            self.facts.class_date_fields.get(name).is_some_and(|fields| !fields.is_empty())
                || self
                    .facts
                    .class_private_date_fields
                    .get(name)
                    .is_some_and(|fields| !fields.is_empty())
                || self
                    .facts
                    .methods
                    .iter()
                    .any(|((class, _), fact)| class == name && fact.returns_date())
        }

        fn class_body_carries_date(&self, class: &Class<'_>) -> bool {
            for element in &class.body.body {
                match element {
                    ClassElement::PropertyDefinition(property) => {
                        let annotated = property.type_annotation.as_deref().is_some_and(|ann| {
                            annotation_text(self.content, ann) == "Date" && self.facts.date_global
                        });
                        let initialized =
                            property.value.as_ref().is_some_and(|value| self.is_date(value));
                        if annotated || initialized {
                            return true;
                        }
                    }
                    ClassElement::MethodDefinition(method) => {
                        if self.facts.date_global
                            && return_annotation(method.value.return_type.as_deref(), self.content)
                                == Some(true)
                        {
                            return true;
                        }
                        if method.kind == MethodDefinitionKind::Constructor {
                            for param in &method.value.params.items {
                                if param.accessibility.is_none() {
                                    continue;
                                }
                                let annotated =
                                    param.type_annotation.as_deref().is_some_and(|ann| {
                                        annotation_text(self.content, ann) == "Date"
                                            && self.facts.date_global
                                    });
                                let initialized = param
                                    .initializer
                                    .as_ref()
                                    .is_some_and(|init| self.is_date(init));
                                if annotated || initialized {
                                    return true;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            false
        }

        fn gate_date_export(&mut self, span: u32) {
            self.gate(
                span,
                "Date values cannot be exported across modules",
                "Convert to `.getTime()` or `.toISOString()` before exporting",
                "mx-js-syntax",
            );
        }

        fn check_export_declaration(&mut self, declaration: &Declaration<'_>, span: u32) {
            match declaration {
                Declaration::VariableDeclaration(vars) => {
                    for declarator in &vars.declarations {
                        let annotated = declarator.type_annotation.as_deref().is_some_and(|ann| {
                            annotation_text(self.content, ann) == "Date" && self.facts.date_global
                        });
                        let init_date =
                            declarator.init.as_ref().is_some_and(|init| self.is_date(init));
                        let class_date = declarator
                            .init
                            .as_ref()
                            .and_then(|init| unwrap_class_expression(init))
                            .is_some_and(|class| self.class_body_carries_date(class));
                        if annotated || init_date || class_date {
                            self.gate_date_export(span);
                            return;
                        }
                    }
                }
                Declaration::FunctionDeclaration(function) => {
                    if self.facts.date_global
                        && return_annotation(function.return_type.as_deref(), self.content)
                            == Some(true)
                    {
                        self.gate_date_export(span);
                    }
                }
                Declaration::ClassDeclaration(class) => {
                    if self.class_body_carries_date(class) {
                        self.gate_date_export(span);
                    }
                }
                _ => {}
            }
        }
    }

    impl<'a> Visit<'a> for Visitor<'_> {
        fn visit_export_declaration(&mut self, e: &ExportDeclaration<'a>) {
            self.check_export_declaration(&e.declaration, e.span.start);
            oxc_ast_visit::walk::walk_export_declaration(self, e);
        }

        fn visit_export_default_declaration(&mut self, e: &ExportDefaultDeclaration<'a>) {
            match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    if self.facts.date_global
                        && return_annotation(function.return_type.as_deref(), self.content)
                            == Some(true)
                    {
                        self.gate_date_export(e.span.start);
                    }
                }
                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    if self.class_body_carries_date(class) {
                        self.gate_date_export(e.span.start);
                    }
                }
                other => {
                    if let Some(expr) = other.as_expression() {
                        if self.is_date(expr) {
                            self.gate_date_export(e.span.start);
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_export_default_declaration(self, e);
        }

        fn visit_export_named_declaration(&mut self, e: &ExportNamedDeclaration<'a>) {
            for specifier in &e.specifiers {
                let ModuleExportName::IdentifierReference(id) = &specifier.local else {
                    continue;
                };
                let symbol = symbol_of(self.scoping, id);
                let is_date = symbol.is_some_and(|symbol| self.facts.dates.contains(&symbol));
                let returns_date = symbol
                    .map(|symbol| resolve_fn_alias(self.facts, symbol))
                    .and_then(|symbol| self.facts.functions.get(&symbol))
                    .is_some_and(FnFact::returns_date);
                if is_date || returns_date || self.class_carries_date(id.name.as_str()) {
                    self.gate_date_export(specifier.span.start);
                }
            }
            oxc_ast_visit::walk::walk_export_named_declaration(self, e);
        }

        fn visit_class(&mut self, c: &Class<'a>) {
            let name = self.facts.class_by_span.get(&c.span.start).cloned();
            self.class_stack.push(name.unwrap_or_default());
            oxc_ast_visit::walk::walk_class(self, c);
            self.class_stack.pop();
        }

        fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
            let return_date = return_annotation(f.return_type.as_deref(), self.content)
                == Some(true)
                && self.facts.date_global;
            self.fn_stack.push(FnCtx { return_date });
            oxc_ast_visit::walk::walk_function(self, f, flags);
            self.fn_stack.pop();
        }

        fn visit_arrow_function_expression(&mut self, a: &ArrowFunctionExpression<'a>) {
            let return_date = return_annotation(a.return_type.as_deref(), self.content)
                == Some(true)
                && self.facts.date_global;
            self.fn_stack.push(FnCtx { return_date });
            if let Some(body) = a.body.as_expression() {
                self.check_return_expr(body);
            }
            oxc_ast_visit::walk::walk_arrow_function_expression(self, a);
            self.fn_stack.pop();
        }

        fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
            if let Some(argument) = &r.argument {
                self.check_return_expr(argument);
            } else if self.fn_stack.last().is_some_and(|ctx| ctx.return_date) {
                self.gate(
                    r.span.start,
                    "A `: Date` function must return a Date value",
                    "Return a Date or change the return annotation",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_return_statement(self, r);
        }

        fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
            if p.accessibility.is_none() {
                let annotation =
                    p.type_annotation.as_deref().map(|ann| annotation_text(self.content, ann));
                let annotated_date =
                    annotation.is_some_and(|text| text == "Date" && self.facts.date_global);
                let init_date = p.initializer.as_deref().is_some_and(|init| self.is_date(init));
                if annotated_date {
                    if !matches!(p.pattern, BindingPattern::BindingIdentifier(_)) {
                        self.gate(
                            p.span.start,
                            "Date parameters cannot be destructured",
                            "Take a single `: Date` binding instead",
                            "mx-js-syntax",
                        );
                    }
                    if let Some(init) = &p.initializer {
                        if !init_date {
                            self.gate(
                                init.span().start,
                                "A `: Date` parameter default must be a Date value",
                                "Use `new Date(...)` or change the annotation",
                                "mx-js-syntax",
                            );
                        }
                    }
                } else if init_date {
                    self.gate(
                        p.span.start,
                        "A parameter holding a Date needs a `: Date` annotation",
                        "Annotate the parameter with `: Date`",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_formal_parameter(self, p);
        }

        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(_) = &d.id {
                let annotation =
                    d.type_annotation.as_deref().map(|ann| annotation_text(self.content, ann));
                let annotated_date =
                    annotation.is_some_and(|text| text == "Date" && self.facts.date_global);
                let annotated_class = annotation.and_then(|text| resolve_class(self.facts, text));
                let init_date = d.init.as_ref().is_some_and(|init| self.is_date(init));
                if annotated_date {
                    match &d.init {
                        None => self.gate(
                            d.span.start,
                            "A `: Date` variable needs an initializer",
                            "Initialize with `new Date(...)` or a Date value",
                            "mx-js-syntax",
                        ),
                        Some(init) if !init_date => self.gate(
                            init.span().start,
                            "A `: Date` variable must be initialized with a Date value",
                            "Use `new Date(...)` or a Date-typed value",
                            "mx-js-syntax",
                        ),
                        _ => {}
                    }
                } else if annotated_class.is_some() {
                    if let Some(init) = &d.init {
                        if init_date {
                            self.gate(
                                init.span().start,
                                "A class-typed variable cannot be initialized with a Date",
                                "Use the class constructor or change the annotation",
                                "mx-js-syntax",
                            );
                        }
                    }
                }
            } else if let Some(init) = &d.init {
                if self.is_date(init) {
                    self.gate(
                        d.span.start,
                        "Destructuring a Date value is not supported",
                        "Read `.getTime()` or `.toISOString()` first",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }

        fn visit_assignment_pattern(&mut self, p: &AssignmentPattern<'a>) {
            if self.is_date(&p.right) {
                self.gate(
                    p.right.span().start,
                    "Date values cannot be used as destructuring defaults",
                    "Use `.getTime()` or a plain value",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_assignment_pattern(self, p);
        }

        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
            let right_date = self.is_date(&a.right);
            let target_date = self.target_is_date(&a.left);
            if a.operator != AssignmentOperator::Assign {
                if right_date || target_date {
                    self.gate(
                        a.span.start,
                        format!(
                            "Operator `{}` cannot be applied to Date values",
                            a.operator.as_str()
                        ),
                        "Use `.getTime()` for arithmetic",
                        "mx-js-op",
                    );
                }
            } else if right_date && !target_date {
                match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(_) => self.gate(
                        a.span.start,
                        "Date values cannot be assigned to an untyped target",
                        "Declare the target with `: Date`",
                        "mx-js-syntax",
                    ),
                    AssignmentTarget::StaticMemberExpression(member) => self.gate(
                        a.span.start,
                        format!(
                            "Date values cannot be assigned to field `{}` without a `: Date` annotation",
                            member.property.name
                        ),
                        "Declare the field with `: Date`",
                        "mx-js-syntax",
                    ),
                    AssignmentTarget::PrivateFieldExpression(_) => self.gate(
                        a.span.start,
                        "Date values cannot be assigned to an untyped private field",
                        "Declare the field with `: Date`",
                        "mx-js-syntax",
                    ),
                    _ => self.gate(
                        a.span.start,
                        "Destructuring assignment from a Date value is not supported",
                        "Read `.getTime()` or `.toISOString()` first",
                        "mx-js-syntax",
                    ),
                }
            } else if !right_date && target_date {
                self.gate(
                    a.span.start,
                    "A Date target cannot be assigned a non-Date value",
                    "Assign a Date value or change the target type",
                    "mx-js-syntax",
                );
            }
            if let Some(object) = assignment_target_object(&a.left) {
                if self.is_date(object) {
                    self.gate(
                        a.left.span().start,
                        "Date values have no supported writable members",
                        "Use a supported Date method",
                        "mx-js-member",
                    );
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, a);
        }

        fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
            let args: Vec<&Expression<'a>> =
                n.arguments.iter().filter_map(|arg| arg.as_expression()).collect();
            if is_new_date(self.facts, self.scoping, n) {
                if args.len() > 1 {
                    for arg in &args {
                        if self.is_date(arg)
                            && !matches!(
                                strip(arg),
                                Expression::Identifier(_) | Expression::NewExpression(_)
                            )
                        {
                            self.gate(
                                arg.span().start,
                                "Date parts in `new Date(...)` must be Date bindings or `new Date(...)`",
                                "Call `.getTime()` on other Date expressions",
                                "mx-js-syntax",
                            );
                        }
                    }
                }
                oxc_ast_visit::walk::walk_new_expression(self, n);
                return;
            }
            if let Expression::Identifier(id) = strip(&n.callee) {
                if let Some(class) = resolve_class(self.facts, id.name.as_str()) {
                    if let Some(fact) = self.facts.constructors.get(class).cloned() {
                        let label = id.name.to_string();
                        self.check_args_against(&args, &fact.params, n.span.start, &label);
                    } else {
                        for arg in &args {
                            if self.is_date(arg) {
                                self.gate(
                                    arg.span().start,
                                    format!("`{}` has no constructor that accepts a Date", id.name),
                                    "Pass `.getTime()` or add a `: Date` constructor parameter",
                                    "mx-js-syntax",
                                );
                            }
                        }
                    }
                    oxc_ast_visit::walk::walk_new_expression(self, n);
                    return;
                }
            }
            for arg in &args {
                if self.is_date(arg) {
                    self.gate(
                        arg.span().start,
                        "Date values cannot be passed to this constructor",
                        "Pass `.getTime()` or a supported value",
                        "mx-js-syntax",
                    );
                }
            }
            for arg in &args {
                if self.is_date_returning_callback(arg) {
                    self.gate(
                        arg.span().start,
                        "Date-returning callbacks are not supported in constructors",
                        "Return `.getTime()` or annotate the constructor parameter",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_new_expression(self, n);
        }

        fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
            self.check_call(e);
            oxc_ast_visit::walk::walk_call_expression(self, e);
        }

        fn visit_template_literal(&mut self, e: &TemplateLiteral<'a>) {
            if e.expressions.iter().any(|expr| self.is_date(expr)) {
                self.gate(
                    e.span.start,
                    "Date values cannot be interpolated into template literals",
                    "Call `.toISOString()` or `.getTime()` first",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_template_literal(self, e);
        }

        fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
            if e.operator != BinaryOperator::Instanceof
                && (self.is_date(&e.left) || self.is_date(&e.right))
            {
                let hint = if e.operator.is_equality() {
                    "Date identity comparisons are not supported; compare `.getTime()` values for time equality"
                } else if e.operator.is_compare() {
                    "Compare `.getTime()` values"
                } else {
                    "Call `.getTime()` or `.toISOString()` first"
                };
                self.gate(
                    e.span.start,
                    format!("Operator `{}` cannot be applied to Date values", e.operator.as_str()),
                    hint,
                    "mx-js-op",
                );
            }
            oxc_ast_visit::walk::walk_binary_expression(self, e);
        }

        fn visit_logical_expression(&mut self, e: &LogicalExpression<'a>) {
            if self.is_date(&e.left) || self.is_date(&e.right) {
                self.gate(
                    e.span.start,
                    format!("Operator `{}` cannot be applied to Date values", e.operator.as_str()),
                    "Date values are always truthy; use an explicit comparison",
                    "mx-js-op",
                );
            }
            oxc_ast_visit::walk::walk_logical_expression(self, e);
        }

        fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
            if !matches!(
                e.operator,
                UnaryOperator::Typeof | UnaryOperator::Void | UnaryOperator::Delete
            ) && self.is_date(&e.argument)
            {
                self.gate(
                    e.span.start,
                    format!("Operator `{}` cannot be applied to Date values", e.operator.as_str()),
                    "Call `.getTime()` first",
                    "mx-js-op",
                );
            }
            oxc_ast_visit::walk::walk_unary_expression(self, e);
        }

        fn visit_if_statement(&mut self, s: &IfStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_if_statement(self, s);
        }
        fn visit_while_statement(&mut self, s: &WhileStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_while_statement(self, s);
        }
        fn visit_do_while_statement(&mut self, s: &DoWhileStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_do_while_statement(self, s);
        }
        fn visit_for_statement(&mut self, s: &ForStatement<'a>) {
            if let Some(test) = &s.test {
                self.gate_condition(test);
            }
            oxc_ast_visit::walk::walk_for_statement(self, s);
        }
        fn visit_conditional_expression(&mut self, e: &ConditionalExpression<'a>) {
            self.gate_condition(&e.test);
            let consequent = self.is_date(&e.consequent);
            let alternate = self.is_date(&e.alternate);
            if consequent != alternate {
                self.gate(
                    e.span.start,
                    "Conditional branches cannot mix Date and non-Date values",
                    "Convert both branches to `.getTime()` or make both Dates",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_conditional_expression(self, e);
        }
        fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
            self.gate_condition(&s.discriminant);
            oxc_ast_visit::walk::walk_switch_statement(self, s);
        }
        fn visit_switch_case(&mut self, c: &SwitchCase<'a>) {
            if let Some(test) = &c.test {
                if self.is_date(test) {
                    self.gate(
                        test.span().start,
                        "Date values cannot be used as switch cases",
                        "Switch on `.getTime()` or `.toISOString()`",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_switch_case(self, c);
        }

        fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
            if !self.callees.contains(&e.span.start) && self.is_date(&e.object) {
                let prop = e.property.name.as_str();
                if DATE_METHODS.contains(&prop) {
                    self.gate(
                        e.span.start,
                        format!("Date method `{prop}` used as a value"),
                        "Call the method directly",
                        "mx-js-member",
                    );
                } else {
                    self.gate(
                        e.span.start,
                        format!("Unsupported Date member `{prop}`"),
                        "Use a supported Date method or a `.cpp` helper",
                        "mx-js-member",
                    );
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, e);
        }

        fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
            if self.is_date(&e.object) {
                self.gate(
                    e.span.start,
                    "Computed member access on Date values is not supported",
                    "Use a supported Date method directly",
                    "mx-js-member",
                );
            }
            if self.is_date(&e.expression) {
                self.gate(
                    e.expression.span().start,
                    "Date values cannot be used as property keys",
                    "Convert to `.getTime()` or a string first",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_computed_member_expression(self, e);
        }

        fn visit_private_field_expression(&mut self, e: &PrivateFieldExpression<'a>) {
            if self.is_date(&e.object) {
                self.gate(
                    e.span.start,
                    "Private fields on Date values are not supported",
                    "Use a supported Date method",
                    "mx-js-member",
                );
            }
            oxc_ast_visit::walk::walk_private_field_expression(self, e);
        }

        fn visit_array_expression(&mut self, e: &ArrayExpression<'a>) {
            for element in &e.elements {
                if let Some(expr) = element.as_expression() {
                    if self.is_date(expr) {
                        self.gate(
                            expr.span().start,
                            "Date values cannot be stored in array literals",
                            "Store `.getTime()` timestamps instead",
                            "mx-js-syntax",
                        );
                    }
                }
            }
            oxc_ast_visit::walk::walk_array_expression(self, e);
        }

        fn visit_object_expression(&mut self, e: &ObjectExpression<'a>) {
            for property in &e.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = property {
                    if p.computed {
                        if let Some(key) = p.key.as_expression() {
                            if self.is_date(key) {
                                self.gate(
                                    key.span().start,
                                    "Date values cannot be used as property keys",
                                    "Convert to `.getTime()` or a string first",
                                    "mx-js-syntax",
                                );
                            }
                        }
                    }
                    if self.is_date(&p.value) {
                        self.gate(
                            p.value.span().start,
                            "Date values cannot be stored in object literals",
                            "Store `.getTime()` or `.toISOString()` values instead",
                            "mx-js-syntax",
                        );
                    }
                }
            }
            oxc_ast_visit::walk::walk_object_expression(self, e);
        }

        fn visit_spread_element(&mut self, e: &SpreadElement<'a>) {
            if self.is_date(&e.argument) {
                self.gate(
                    e.span.start,
                    "Date values cannot be spread",
                    "Pass `.getTime()` values instead",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_spread_element(self, e);
        }

        fn visit_jsx_expression_container(&mut self, e: &JSXExpressionContainer<'a>) {
            if let Some(expr) = e.expression.as_expression() {
                if self.is_date(expr) {
                    self.gate(
                        e.span.start,
                        "Date values cannot be used directly in JSX",
                        "Call `.toISOString()` or `.getTime()` first",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_jsx_expression_container(self, e);
        }

        fn visit_jsx_spread_attribute(&mut self, a: &JSXSpreadAttribute<'a>) {
            if self.is_date(&a.argument) {
                self.gate(
                    a.argument.span().start,
                    "Date values cannot be spread into JSX attributes",
                    "Pass `.getTime()` or an object of supported values",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_jsx_spread_attribute(self, a);
        }

        fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
            if self.is_date(&s.right) {
                self.gate(
                    s.right.span().start,
                    "Date values are not iterable",
                    "Iterate over an array of timestamps instead",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_for_of_statement(self, s);
        }

        fn visit_for_in_statement(&mut self, s: &ForInStatement<'a>) {
            if self.is_date(&s.right) {
                self.gate(
                    s.right.span().start,
                    "Date values have no supported enumerable properties",
                    "Enumerate an object of timestamps instead",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_for_in_statement(self, s);
        }

        fn visit_throw_statement(&mut self, s: &ThrowStatement<'a>) {
            if self.is_date(&s.argument) {
                self.gate(
                    s.argument.span().start,
                    "Date values cannot be thrown directly",
                    "Throw a string or Error object instead",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_throw_statement(self, s);
        }

        fn visit_await_expression(&mut self, e: &AwaitExpression<'a>) {
            if self.is_date(&e.argument) {
                self.gate(
                    e.argument.span().start,
                    "Date values cannot be awaited",
                    "Await a Promise or use `.getTime()` directly",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_await_expression(self, e);
        }

        fn visit_yield_expression(&mut self, e: &YieldExpression<'a>) {
            if let Some(argument) = &e.argument {
                if self.is_date(argument) {
                    self.gate(
                        argument.span().start,
                        "Date values cannot be yielded",
                        "Yield `.getTime()` or a supported value",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_yield_expression(self, e);
        }

        fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
            if p.declare {
                oxc_ast_visit::walk::walk_property_definition(self, p);
                return;
            }
            if p.computed {
                if let Some(key) = p.key.as_expression() {
                    if self.is_date(key) {
                        self.gate(
                            key.span().start,
                            "Date values cannot be used as property keys",
                            "Convert to `.getTime()` or a string first",
                            "mx-js-syntax",
                        );
                    }
                }
            }
            let annotation =
                p.type_annotation.as_deref().map(|ann| annotation_text(self.content, ann));
            let annotated_date =
                annotation.is_some_and(|text| text == "Date" && self.facts.date_global);
            let init_date = p.value.as_ref().is_some_and(|value| self.is_date(value));
            if p.r#static && (annotated_date || init_date) {
                self.gate(
                    p.span.start,
                    "Static Date fields are not supported",
                    "Use an instance field or a `.cpp` helper",
                    "mx-js-syntax",
                );
            } else if annotated_date {
                match &p.value {
                    None => self.gate(
                        p.span.start,
                        "A `: Date` field needs an initializer",
                        "Initialize with `new Date(...)`",
                        "mx-js-syntax",
                    ),
                    Some(value) if !init_date => self.gate(
                        value.span().start,
                        "A `: Date` field must be initialized with a Date value",
                        "Use `new Date(...)` or change the annotation",
                        "mx-js-syntax",
                    ),
                    _ => {}
                }
            } else if let Some(value) = &p.value {
                if init_date {
                    self.gate(
                        value.span().start,
                        "A class field holding a Date needs a `: Date` annotation",
                        "Annotate the field with `: Date`",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_property_definition(self, p);
        }

        fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
            if m.computed {
                if let Some(key) = m.key.as_expression() {
                    if self.is_date(key) {
                        self.gate(
                            key.span().start,
                            "Date values cannot be used as property keys",
                            "Convert to `.getTime()` or a string first",
                            "mx-js-syntax",
                        );
                    }
                }
            }
            if m.kind == MethodDefinitionKind::Constructor {
                for param in &m.value.params.items {
                    if param.accessibility.is_none() {
                        continue;
                    }
                    let annotation = param
                        .type_annotation
                        .as_deref()
                        .map(|ann| annotation_text(self.content, ann));
                    let annotated_date =
                        annotation.is_some_and(|text| text == "Date" && self.facts.date_global);
                    let init_date =
                        param.initializer.as_deref().is_some_and(|init| self.is_date(init));
                    if annotated_date {
                        if let Some(init) = &param.initializer {
                            if !init_date {
                                self.gate(
                                    init.span().start,
                                    "A `: Date` parameter property default must be a Date value",
                                    "Use `new Date(...)` or change the annotation",
                                    "mx-js-syntax",
                                );
                            }
                        }
                    } else if init_date {
                        self.gate(
                            param.span.start,
                            "A constructor parameter property holding a Date needs a `: Date` annotation",
                            "Annotate the parameter with `: Date`",
                            "mx-js-syntax",
                        );
                    }
                }
            }
            oxc_ast_visit::walk::walk_method_definition(self, m);
        }
    }

    fn assignment_target_object<'a, 'b>(
        target: &'b AssignmentTarget<'a>,
    ) -> Option<&'b Expression<'a>> {
        match target {
            AssignmentTarget::StaticMemberExpression(member) => Some(&member.object),
            AssignmentTarget::ComputedMemberExpression(member) => Some(&member.object),
            AssignmentTarget::PrivateFieldExpression(private) => Some(&private.object),
            _ => None,
        }
    }

    let mut visitor = Visitor {
        facts: &facts,
        scoping,
        content,
        callees: &callees.spans,
        state_kinds: &state_kinds,
        class_stack: Vec::new(),
        fn_stack: Vec::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor.out.sort_by_key(|(start, ..)| *start);
    let mut out = Vec::new();
    for (start, message, hint, code) in visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        out.push(LintError {
            severity: "error".into(),
            code: code.into(),
            message,
            suggestion: Some(hint),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// Regex literals lower to the native `morph::RegExp` value type, which
/// matches UTF-16 code units through `std::wregex`. Only the shapes the
/// runtime implements are accepted: literals bound to a local, aliases of
/// those bindings, and direct `.test`/`.exec` calls. An `.exec` result is an
/// array-like `JsValue`, so it may be indexed, read through its standard
/// properties, compared with `null`, used as a truthiness condition, aliased,
/// or reassigned to another exec-result local. Every other position is a
/// check error, never a silent C++ compile failure.
fn check_regexp_usage(
    program: &Program,
    content: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    // ---- shared helpers -------------------------------------------------
    fn span_text<'s>(content: &'s str, start: u32, end: u32) -> &'s str {
        content.get(start as usize..end as usize).unwrap_or("").trim()
    }
    fn annotation_text<'s>(content: &'s str, ann: &TSTypeAnnotation<'_>) -> &'s str {
        span_text(content, ann.span().start, ann.span().end).trim_start_matches(':').trim()
    }
    fn mentions_regexp(text: &str) -> bool {
        text.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
            .any(|part| part == "RegExp")
    }
    fn strip<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
        match expr {
            Expression::ParenthesizedExpression(p) => strip(&p.expression),
            Expression::TSAsExpression(a) => strip(&a.expression),
            Expression::TSSatisfiesExpression(s) => strip(&s.expression),
            Expression::TSNonNullExpression(n) => strip(&n.expression),
            Expression::TSTypeAssertion(t) => strip(&t.expression),
            Expression::TSInstantiationExpression(i) => strip(&i.expression),
            _ => expr,
        }
    }
    fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    }
    fn binding_symbol(id: &BindingIdentifier<'_>) -> Option<SymbolId> {
        id.symbol_id.get()
    }
    fn null_literal(expr: &Expression<'_>) -> bool {
        matches!(strip(expr), Expression::NullLiteral(_))
    }
    fn assignment_target_object<'a, 'b>(
        target: &'b AssignmentTarget<'a>,
    ) -> Option<&'b Expression<'a>> {
        match target {
            AssignmentTarget::StaticMemberExpression(member) => Some(&member.object),
            AssignmentTarget::ComputedMemberExpression(member) => Some(&member.object),
            AssignmentTarget::PrivateFieldExpression(private) => Some(&private.object),
            _ => None,
        }
    }

    // ---- facts ----------------------------------------------------------
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum RegexKind {
        Regex,
        ExecResult,
    }

    #[derive(Default)]
    struct Facts {
        kinds: HashMap<SymbolId, RegexKind>,
    }

    impl Facts {
        fn kind_of(&self, scoping: &Scoping, expr: &Expression<'_>) -> Option<RegexKind> {
            match strip(expr) {
                Expression::RegExpLiteral(_) => Some(RegexKind::Regex),
                Expression::Identifier(id) => {
                    symbol_of(scoping, id).and_then(|symbol| self.kinds.get(&symbol).copied())
                }
                Expression::CallExpression(call) => {
                    let Expression::StaticMemberExpression(member) = &call.callee else {
                        return None;
                    };
                    if member.property.name.as_str() == "exec"
                        && self.kind_of(scoping, &member.object) == Some(RegexKind::Regex)
                    {
                        Some(RegexKind::ExecResult)
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
    }

    // ---- collection -----------------------------------------------------
    struct FactCollector<'s> {
        scoping: &'s Scoping,
        facts: &'s mut Facts,
        changed: bool,
    }

    impl<'a> Visit<'a> for FactCollector<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(symbol) = binding_symbol(id) {
                    if !self.facts.kinds.contains_key(&symbol) {
                        if let Some(init) = &d.init {
                            if let Some(kind) = self.facts.kind_of(self.scoping, init) {
                                self.facts.kinds.insert(symbol, kind);
                                self.changed = true;
                            }
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
    }

    struct RegexLiteralCollector<'b> {
        out: &'b mut Vec<u32>,
    }

    impl<'a> Visit<'a> for RegexLiteralCollector<'_> {
        fn visit_reg_exp_literal(&mut self, literal: &RegExpLiteral<'a>) {
            self.out.push(literal.span.start);
        }
    }

    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();

    let mut facts = Facts::default();
    loop {
        let mut collector = FactCollector { scoping, facts: &mut facts, changed: false };
        collector.visit_program(program);
        if !collector.changed {
            break;
        }
    }

    // ---- value-position visitor ----------------------------------------
    struct Visitor<'s> {
        facts: &'s Facts,
        scoping: &'s Scoping,
        content: &'s str,
        /// Regex literals accepted as initializers or direct call receivers.
        allowed_literals: HashSet<u32>,
        /// Literal spans whose pattern/flags were already validated.
        validated_literals: HashSet<u32>,
        /// Member-expression spans used as the callee of `.test`/`.exec`.
        allowed_callees: HashSet<u32>,
        out: Vec<(u32, String, String, &'static str)>,
    }

    impl<'s> Visitor<'s> {
        fn gate(
            &mut self,
            start: u32,
            message: impl Into<String>,
            hint: impl Into<String>,
            code: &'static str,
        ) {
            self.out.push((start, message.into(), hint.into(), code));
        }
        fn is_regex(&self, expr: &Expression<'_>) -> bool {
            self.facts.kind_of(self.scoping, expr) == Some(RegexKind::Regex)
        }
        fn is_exec_result(&self, expr: &Expression<'_>) -> bool {
            self.facts.kind_of(self.scoping, expr) == Some(RegexKind::ExecResult)
        }
        fn is_regex_or_exec(&self, expr: &Expression<'_>) -> bool {
            self.facts.kind_of(self.scoping, expr).is_some()
        }
        fn validate_literal(&mut self, literal: &RegExpLiteral<'_>) {
            if !self.validated_literals.insert(literal.span.start) {
                return;
            }
            let flags = literal.regex.flags.to_string();
            if let Err(error) =
                crate::regexp::translate(literal.regex.pattern.text.as_str(), &flags)
            {
                self.gate(
                    literal.span.start,
                    error.message,
                    "Rewrite the pattern using the supported ECMAScript subset",
                    "mx-js-syntax",
                );
            }
        }
        fn gate_annotation(&mut self, annotation: Option<&TSTypeAnnotation<'_>>, span: u32) {
            if let Some(annotation) = annotation {
                let text = annotation_text(self.content, annotation);
                if mentions_regexp(text) {
                    self.gate(
                        span,
                        "`RegExp` type annotations are not supported",
                        "Bind a regex literal to a local and let Morph infer its type",
                        "mx-js-syntax",
                    );
                }
            }
        }
        fn gate_type_text(&mut self, text: &str, span: u32) {
            if mentions_regexp(text) {
                self.gate(
                    span,
                    "`RegExp` type annotations are not supported",
                    "Bind a regex literal to a local and let Morph infer its type",
                    "mx-js-syntax",
                );
            }
        }
        fn gate_condition(&mut self, expr: &Expression<'_>) {
            if self.is_regex(expr) {
                self.gate(
                    expr.span().start,
                    "RegExp values cannot be used as conditions",
                    "Call `.test(...)` or `.exec(...)` explicitly",
                    "mx-js-syntax",
                );
            }
        }
        fn gate_value(&mut self, expr: &Expression<'_>, context: &str) {
            if self.is_regex(expr) {
                self.gate(
                    expr.span().start,
                    format!("RegExp values cannot be used {context}"),
                    "Bind the literal to a local and call `.test(...)` or `.exec(...)` directly",
                    "mx-js-syntax",
                );
            } else if self.is_exec_result(expr) {
                self.gate(
                    expr.span().start,
                    format!("RegExp exec results cannot be used {context}"),
                    "Read `[0]`, `.index`, `.input`, or compare against `null`",
                    "mx-js-syntax",
                );
            }
        }
        fn gate_export(&mut self, span: u32) {
            self.gate(
                span,
                "RegExp values cannot be exported across modules",
                "Export strings or numbers instead",
                "mx-js-syntax",
            );
        }
        fn check_export_declaration(&mut self, declaration: &Declaration<'_>, span: u32) {
            match declaration {
                Declaration::VariableDeclaration(vars) => {
                    for declarator in &vars.declarations {
                        let annotated = declarator
                            .type_annotation
                            .as_deref()
                            .is_some_and(|ann| mentions_regexp(annotation_text(self.content, ann)));
                        let value = declarator.init.as_ref().is_some_and(|init| {
                            self.is_regex_or_exec(init)
                                || matches!(strip(init), Expression::RegExpLiteral(_))
                        });
                        if annotated || value {
                            self.gate_export(span);
                            return;
                        }
                    }
                }
                Declaration::FunctionDeclaration(function) => {
                    if function
                        .return_type
                        .as_deref()
                        .is_some_and(|ann| mentions_regexp(annotation_text(self.content, ann)))
                    {
                        self.gate_export(span);
                    }
                }
                _ => {}
            }
        }
    }

    impl<'a> Visit<'a> for Visitor<'_> {
        fn visit_export_declaration(&mut self, e: &ExportDeclaration<'a>) {
            self.check_export_declaration(&e.declaration, e.span.start);
            oxc_ast_visit::walk::walk_export_declaration(self, e);
        }

        fn visit_export_default_declaration(&mut self, e: &ExportDefaultDeclaration<'a>) {
            match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    if function
                        .return_type
                        .as_deref()
                        .is_some_and(|ann| mentions_regexp(annotation_text(self.content, ann)))
                    {
                        self.gate_export(e.span.start);
                    }
                }
                other => {
                    if let Some(expr) = other.as_expression() {
                        if self.is_regex_or_exec(expr)
                            || matches!(strip(expr), Expression::RegExpLiteral(_))
                        {
                            self.gate_export(e.span.start);
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_export_default_declaration(self, e);
        }

        fn visit_export_named_declaration(&mut self, e: &ExportNamedDeclaration<'a>) {
            for specifier in &e.specifiers {
                let ModuleExportName::IdentifierReference(id) = &specifier.local else {
                    continue;
                };
                if symbol_of(self.scoping, id)
                    .is_some_and(|symbol| self.facts.kinds.contains_key(&symbol))
                {
                    self.gate_export(specifier.span.start);
                }
            }
            oxc_ast_visit::walk::walk_export_named_declaration(self, e);
        }

        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            self.gate_annotation(d.type_annotation.as_deref(), d.span.start);
            if let BindingPattern::BindingIdentifier(_) = &d.id {
                if let Some(init) = &d.init {
                    if let Expression::RegExpLiteral(literal) = strip(init) {
                        self.allowed_literals.insert(literal.span.start);
                        self.validate_literal(literal);
                    }
                }
            } else if let Some(init) = &d.init {
                if self.is_regex_or_exec(init) {
                    self.gate(
                        d.span.start,
                        "Destructuring a RegExp value is not supported",
                        "Bind the whole value to a local first",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }

        fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
            self.gate_annotation(p.type_annotation.as_deref(), p.span.start);
            if let Some(init) = &p.initializer {
                self.gate_value(init, "as parameter defaults");
            }
            oxc_ast_visit::walk::walk_formal_parameter(self, p);
        }

        fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
            self.gate_annotation(f.return_type.as_deref(), f.span.start);
            oxc_ast_visit::walk::walk_function(self, f, flags);
        }

        fn visit_arrow_function_expression(&mut self, a: &ArrowFunctionExpression<'a>) {
            self.gate_annotation(a.return_type.as_deref(), a.span.start);
            if let Some(body) = a.body.as_expression() {
                self.gate_value(body, "as return values");
            }
            oxc_ast_visit::walk::walk_arrow_function_expression(self, a);
        }

        fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
            if let Some(argument) = &r.argument {
                self.gate_value(argument, "as return values");
            }
            oxc_ast_visit::walk::walk_return_statement(self, r);
        }

        fn visit_expression_statement(&mut self, s: &ExpressionStatement<'a>) {
            self.gate_value(&s.expression, "as statements");
            oxc_ast_visit::walk::walk_expression_statement(self, s);
        }

        fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
            let mut regexp_call = false;
            if let Expression::StaticMemberExpression(member) = &e.callee {
                let prop = member.property.name.as_str();
                if matches!(prop, "test" | "exec") && self.is_regex(&member.object) {
                    regexp_call = true;
                    self.allowed_callees.insert(member.span.start);
                    if let Expression::RegExpLiteral(literal) = strip(&member.object) {
                        self.allowed_literals.insert(literal.span.start);
                        self.validate_literal(literal);
                    }
                    if e.optional || member.optional {
                        self.gate(
                            e.span.start,
                            "Optional calls on RegExp values are not supported",
                            "Call `.test(...)` or `.exec(...)` directly",
                            "mx-js-syntax",
                        );
                    }
                    let mut count = 0usize;
                    let mut spread = false;
                    for argument in &e.arguments {
                        match argument {
                            Argument::SpreadElement(_) => spread = true,
                            _ => count += 1,
                        }
                    }
                    if spread || count != 1 {
                        self.gate(
                            e.span.start,
                            format!("`RegExp.{prop}()` takes exactly one argument"),
                            "Pass a single string or JS value",
                            "mx-js-syntax",
                        );
                    }
                    for argument in &e.arguments {
                        if let Some(expr) = argument.as_expression() {
                            if self.is_regex_or_exec(expr) {
                                self.gate(
                                    expr.span().start,
                                    "RegExp values cannot be passed to `.test`/`.exec`",
                                    "Pass a string or JS value instead",
                                    "mx-js-syntax",
                                );
                            }
                        }
                    }
                }
            } else if self.is_regex_or_exec(&e.callee) {
                self.gate(
                    e.callee.span().start,
                    "RegExp values are not callable",
                    "Call `.test(...)` or `.exec(...)` on the value",
                    "mx-js-syntax",
                );
            }
            if !regexp_call {
                for argument in &e.arguments {
                    if let Some(expr) = argument.as_expression() {
                        self.gate_value(expr, "as call arguments");
                    }
                }
            }
            oxc_ast_visit::walk::walk_call_expression(self, e);
        }

        fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
            for argument in &n.arguments {
                if let Some(expr) = argument.as_expression() {
                    self.gate_value(expr, "as constructor arguments");
                }
            }
            oxc_ast_visit::walk::walk_new_expression(self, n);
        }

        fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
            let prop = e.property.name.as_str();
            if self.is_regex(&e.object) {
                if !self.allowed_callees.contains(&e.span.start) {
                    if matches!(prop, "test" | "exec") {
                        self.gate(
                            e.span.start,
                            format!("RegExp method `{prop}` used as a value"),
                            "Call the method directly",
                            "mx-js-member",
                        );
                    } else {
                        self.gate(
                            e.span.start,
                            format!("Unsupported RegExp member `{prop}`"),
                            "Use `.test(...)` or `.exec(...)`",
                            "mx-js-member",
                        );
                    }
                }
            } else if self.is_exec_result(&e.object)
                && !matches!(prop, "length" | "index" | "input" | "groups" | "indices")
            {
                self.gate(
                    e.span.start,
                    format!("Unsupported RegExp exec result member `{prop}`"),
                    "Read `[0]`, `.index`, `.input`, `.groups`, `.indices`, or `.length`",
                    "mx-js-member",
                );
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, e);
        }

        fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
            if self.is_regex(&e.object) {
                self.gate(
                    e.span.start,
                    "Computed member access on RegExp values is not supported",
                    "Call `.test(...)` or `.exec(...)` directly",
                    "mx-js-member",
                );
            } else if self.is_exec_result(&e.object) && self.is_regex_or_exec(&e.expression) {
                self.gate(
                    e.expression.span().start,
                    "RegExp values cannot be used as property keys",
                    "Use a number or string index",
                    "mx-js-syntax",
                );
            } else if self.is_regex_or_exec(&e.expression) {
                self.gate(
                    e.expression.span().start,
                    "RegExp values cannot be used as property keys",
                    "Use a number or string index",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_computed_member_expression(self, e);
        }

        fn visit_private_field_expression(&mut self, e: &PrivateFieldExpression<'a>) {
            if self.is_regex_or_exec(&e.object) {
                self.gate(
                    e.span.start,
                    "RegExp values have no supported private fields",
                    "Use `.test(...)`, `.exec(...)`, or the exec result properties",
                    "mx-js-member",
                );
            }
            oxc_ast_visit::walk::walk_private_field_expression(self, e);
        }

        fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
            if e.operator != BinaryOperator::Instanceof {
                let left_exec = self.is_exec_result(&e.left);
                let right_exec = self.is_exec_result(&e.right);
                if left_exec || right_exec {
                    let null_check = e.operator.is_equality()
                        && ((left_exec && null_literal(&e.right))
                            || (right_exec && null_literal(&e.left)));
                    if !null_check {
                        self.gate(
                            e.span.start,
                            format!(
                                "Operator `{}` cannot be applied to RegExp exec results",
                                e.operator.as_str()
                            ),
                            "Read `[0]`, `.index`, or `.input`, or compare against `null`",
                            "mx-js-op",
                        );
                    }
                }
                if self.is_regex(&e.left) || self.is_regex(&e.right) {
                    self.gate(
                        e.span.start,
                        format!(
                            "Operator `{}` cannot be applied to RegExp values",
                            e.operator.as_str()
                        ),
                        "Call `.test(...)` or `.exec(...)` instead",
                        "mx-js-op",
                    );
                }
            }
            oxc_ast_visit::walk::walk_binary_expression(self, e);
        }

        fn visit_logical_expression(&mut self, e: &LogicalExpression<'a>) {
            let left_exec = self.is_exec_result(&e.left);
            let right_exec = self.is_exec_result(&e.right);
            if self.is_regex(&e.left) || self.is_regex(&e.right) {
                self.gate(
                    e.span.start,
                    format!(
                        "Operator `{}` cannot be applied to RegExp values",
                        e.operator.as_str()
                    ),
                    "Call `.test(...)` or `.exec(...)` instead",
                    "mx-js-op",
                );
            } else if e.operator == LogicalOperator::Or && (left_exec || right_exec) {
                self.gate(
                    e.span.start,
                    "RegExp exec results cannot be returned through `||`",
                    "Use the result in a condition instead",
                    "mx-js-op",
                );
            } else if right_exec {
                self.gate(
                    e.span.start,
                    "RegExp exec results cannot be returned through `&&`",
                    "Use the result in a condition instead",
                    "mx-js-op",
                );
            }
            oxc_ast_visit::walk::walk_logical_expression(self, e);
        }

        fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
            if e.operator == UnaryOperator::Typeof {
                oxc_ast_visit::walk::walk_unary_expression(self, e);
                return;
            }
            let exec = self.is_exec_result(&e.argument);
            let regex = self.is_regex(&e.argument);
            if regex {
                self.gate(
                    e.span.start,
                    format!(
                        "Operator `{}` cannot be applied to RegExp values",
                        e.operator.as_str()
                    ),
                    "Call `.test(...)` or `.exec(...)` instead",
                    "mx-js-op",
                );
            } else if exec && e.operator != UnaryOperator::LogicalNot {
                self.gate(
                    e.span.start,
                    format!(
                        "Operator `{}` cannot be applied to RegExp exec results",
                        e.operator.as_str()
                    ),
                    "Only truthiness (`!`) and null checks are supported",
                    "mx-js-op",
                );
            }
            oxc_ast_visit::walk::walk_unary_expression(self, e);
        }

        fn visit_conditional_expression(&mut self, e: &ConditionalExpression<'a>) {
            self.gate_condition(&e.test);
            if self.is_regex_or_exec(&e.consequent) || self.is_regex_or_exec(&e.alternate) {
                self.gate(
                    e.span.start,
                    "RegExp values cannot be used as conditional branches",
                    "Convert both branches to strings or booleans first",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_conditional_expression(self, e);
        }

        fn visit_if_statement(&mut self, s: &IfStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_if_statement(self, s);
        }
        fn visit_while_statement(&mut self, s: &WhileStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_while_statement(self, s);
        }
        fn visit_do_while_statement(&mut self, s: &DoWhileStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_do_while_statement(self, s);
        }
        fn visit_for_statement(&mut self, s: &ForStatement<'a>) {
            if let Some(test) = &s.test {
                self.gate_condition(test);
            }
            if let Some(expr) = s.init.as_ref().and_then(ForStatementInit::as_expression) {
                self.gate_value(expr, "in a for-loop initializer");
            }
            if let Some(update) = &s.update {
                self.gate_value(update, "in a for-loop update");
            }
            oxc_ast_visit::walk::walk_for_statement(self, s);
        }
        fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
            self.gate_value(&s.discriminant, "as switch discriminants");
            oxc_ast_visit::walk::walk_switch_statement(self, s);
        }
        fn visit_switch_case(&mut self, c: &SwitchCase<'a>) {
            if let Some(test) = &c.test {
                self.gate_value(test, "as switch cases");
            }
            oxc_ast_visit::walk::walk_switch_case(self, c);
        }
        fn visit_template_literal(&mut self, e: &TemplateLiteral<'a>) {
            for expr in &e.expressions {
                self.gate_value(expr, "in template literals");
            }
            oxc_ast_visit::walk::walk_template_literal(self, e);
        }
        fn visit_array_expression(&mut self, e: &ArrayExpression<'a>) {
            for element in &e.elements {
                if let Some(expr) = element.as_expression() {
                    self.gate_value(expr, "in array literals");
                }
            }
            oxc_ast_visit::walk::walk_array_expression(self, e);
        }
        fn visit_object_expression(&mut self, e: &ObjectExpression<'a>) {
            for property in &e.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = property {
                    if p.computed {
                        if let Some(key) = p.key.as_expression() {
                            self.gate_value(key, "as property keys");
                        }
                    }
                    self.gate_value(&p.value, "in object literals");
                }
            }
            oxc_ast_visit::walk::walk_object_expression(self, e);
        }
        fn visit_spread_element(&mut self, e: &SpreadElement<'a>) {
            self.gate_value(&e.argument, "in spread positions");
            oxc_ast_visit::walk::walk_spread_element(self, e);
        }
        fn visit_sequence_expression(&mut self, e: &SequenceExpression<'a>) {
            for expr in &e.expressions {
                self.gate_value(expr, "in sequence expressions");
            }
            oxc_ast_visit::walk::walk_sequence_expression(self, e);
        }
        fn visit_tagged_template_expression(&mut self, e: &TaggedTemplateExpression<'a>) {
            self.gate_value(&e.tag, "as template tags");
            oxc_ast_visit::walk::walk_tagged_template_expression(self, e);
        }
        fn visit_jsx_expression_container(&mut self, e: &JSXExpressionContainer<'a>) {
            if let Some(expr) = e.expression.as_expression() {
                self.gate_value(expr, "directly in JSX");
            }
            oxc_ast_visit::walk::walk_jsx_expression_container(self, e);
        }
        fn visit_jsx_spread_attribute(&mut self, a: &JSXSpreadAttribute<'a>) {
            self.gate_value(&a.argument, "in JSX spread attributes");
            oxc_ast_visit::walk::walk_jsx_spread_attribute(self, a);
        }
        fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
            self.gate_value(&s.right, "as iterables");
            oxc_ast_visit::walk::walk_for_of_statement(self, s);
        }
        fn visit_for_in_statement(&mut self, s: &ForInStatement<'a>) {
            self.gate_value(&s.right, "as enumerables");
            oxc_ast_visit::walk::walk_for_in_statement(self, s);
        }
        fn visit_throw_statement(&mut self, s: &ThrowStatement<'a>) {
            self.gate_value(&s.argument, "as thrown values");
            oxc_ast_visit::walk::walk_throw_statement(self, s);
        }
        fn visit_await_expression(&mut self, e: &AwaitExpression<'a>) {
            self.gate_value(&e.argument, "as awaited values");
            oxc_ast_visit::walk::walk_await_expression(self, e);
        }
        fn visit_yield_expression(&mut self, e: &YieldExpression<'a>) {
            if let Some(argument) = &e.argument {
                self.gate_value(argument, "as yielded values");
            }
            oxc_ast_visit::walk::walk_yield_expression(self, e);
        }
        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
            let right_regex = self.is_regex(&a.right);
            let right_exec = self.is_exec_result(&a.right);
            let target_kind = match &a.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => symbol_of(self.scoping, id)
                    .and_then(|symbol| self.facts.kinds.get(&symbol).copied()),
                _ => None,
            };
            if a.operator != AssignmentOperator::Assign {
                if right_regex || right_exec || target_kind.is_some() {
                    self.gate(
                        a.span.start,
                        format!(
                            "Operator `{}` cannot be applied to RegExp values",
                            a.operator.as_str()
                        ),
                        "RegExp values only support direct assignment to a local",
                        "mx-js-op",
                    );
                }
            } else if right_regex {
                self.gate(
                    a.span.start,
                    "RegExp values cannot be reassigned",
                    "Bind each literal to its own local",
                    "mx-js-syntax",
                );
            } else if right_exec && target_kind != Some(RegexKind::ExecResult) {
                self.gate(
                    a.span.start,
                    "RegExp exec results can only be assigned to another exec-result binding",
                    "Declare the target from `.exec(...)` first",
                    "mx-js-syntax",
                );
            } else if target_kind == Some(RegexKind::ExecResult) && !right_exec {
                self.gate(
                    a.span.start,
                    "An exec-result binding cannot be assigned a non-exec-result value",
                    "Assign another `.exec(...)` result",
                    "mx-js-syntax",
                );
            } else if target_kind == Some(RegexKind::Regex) {
                self.gate(
                    a.span.start,
                    "RegExp bindings cannot be reassigned",
                    "Bind each literal to its own local",
                    "mx-js-syntax",
                );
            }
            if let Some(object) = assignment_target_object(&a.left) {
                if self.is_regex_or_exec(object) {
                    self.gate(
                        a.left.span().start,
                        "RegExp values have no supported writable members",
                        "Assign to a local instead",
                        "mx-js-member",
                    );
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, a);
        }
        fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
            self.gate_annotation(p.type_annotation.as_deref(), p.span.start);
            if p.computed {
                if let Some(key) = p.key.as_expression() {
                    self.gate_value(key, "as property keys");
                }
            }
            if let Some(value) = &p.value {
                self.gate_value(value, "in class fields");
            }
            oxc_ast_visit::walk::walk_property_definition(self, p);
        }
        fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
            self.gate_annotation(m.value.return_type.as_deref(), m.span.start);
            if m.computed {
                if let Some(key) = m.key.as_expression() {
                    self.gate_value(key, "as property keys");
                }
            }
            oxc_ast_visit::walk::walk_method_definition(self, m);
        }
        fn visit_ts_as_expression(&mut self, e: &TSAsExpression<'a>) {
            let text = span_text(
                self.content,
                e.type_annotation.span().start,
                e.type_annotation.span().end,
            );
            self.gate_type_text(text, e.span.start);
            oxc_ast_visit::walk::walk_ts_as_expression(self, e);
        }
        fn visit_ts_satisfies_expression(&mut self, e: &TSSatisfiesExpression<'a>) {
            let text = span_text(
                self.content,
                e.type_annotation.span().start,
                e.type_annotation.span().end,
            );
            self.gate_type_text(text, e.span.start);
            oxc_ast_visit::walk::walk_ts_satisfies_expression(self, e);
        }
        fn visit_ts_type_assertion(&mut self, e: &TSTypeAssertion<'a>) {
            let text = span_text(
                self.content,
                e.type_annotation.span().start,
                e.type_annotation.span().end,
            );
            self.gate_type_text(text, e.span.start);
            oxc_ast_visit::walk::walk_ts_type_assertion(self, e);
        }
    }

    let mut visitor = Visitor {
        facts: &facts,
        scoping,
        content,
        allowed_literals: HashSet::new(),
        validated_literals: HashSet::new(),
        allowed_callees: HashSet::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);

    let mut literal_spans = Vec::new();
    RegexLiteralCollector { out: &mut literal_spans }.visit_program(program);
    for span in literal_spans {
        if !visitor.allowed_literals.contains(&span) {
            visitor.gate(
                span,
                "Regular expression literals are only supported as local variable initializers or direct `.test`/`.exec` receivers",
                "Bind the literal to a local first",
                "mx-js-syntax",
            );
        }
    }

    visitor.out.sort_by_key(|(start, ..)| *start);
    let mut out = Vec::new();
    for (start, message, hint, code) in visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        out.push(LintError {
            severity: "error".into(),
            code: code.into(),
            message,
            suggestion: Some(hint),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// `mx-js-syntax`: the native `Map`/`Set` subset. Collections may only be
/// created from array literals, aliased/reassigned to same-kind bindings,
/// used through the supported methods, read via `.size`, iterated with
/// `for...of`, or consumed by an inline `forEach` callback. Every generic
/// sink (calls, returns, templates, JSX, arrays/objects, operators,
/// exports, annotations, fields, params) is rejected rather than emitting
/// a value the runtime cannot represent.
fn check_collection_usage(
    program: &Program,
    content: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    // ---- shared helpers -------------------------------------------------
    fn span_text<'s>(content: &'s str, start: u32, end: u32) -> &'s str {
        content.get(start as usize..end as usize).unwrap_or("").trim()
    }
    fn mentions_collection(text: &str) -> bool {
        text.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
            .any(|part| part == "Map" || part == "Set")
    }
    fn strip<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
        match expr {
            Expression::ParenthesizedExpression(p) => strip(&p.expression),
            Expression::TSAsExpression(a) => strip(&a.expression),
            Expression::TSSatisfiesExpression(s) => strip(&s.expression),
            Expression::TSNonNullExpression(n) => strip(&n.expression),
            Expression::TSTypeAssertion(t) => strip(&t.expression),
            Expression::TSInstantiationExpression(i) => strip(&i.expression),
            _ => expr,
        }
    }
    fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    }
    fn binding_symbol(id: &BindingIdentifier<'_>) -> Option<SymbolId> {
        id.symbol_id.get()
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CollectionKind {
        Map,
        Set,
    }

    impl CollectionKind {
        fn label(self) -> &'static str {
            match self {
                CollectionKind::Map => "Map",
                CollectionKind::Set => "Set",
            }
        }
        fn allows(self, method: &str) -> bool {
            match self {
                CollectionKind::Map => matches!(
                    method,
                    "get"
                        | "set"
                        | "has"
                        | "delete"
                        | "clear"
                        | "keys"
                        | "values"
                        | "entries"
                        | "forEach"
                ),
                CollectionKind::Set => matches!(
                    method,
                    "add" | "has" | "delete" | "clear" | "keys" | "values" | "entries" | "forEach"
                ),
            }
        }
        fn arity(self, method: &str) -> usize {
            match (self, method) {
                (_, "set") => 2,
                (_, "add") | (_, "get") | (_, "has") | (_, "delete") => 1,
                (_, "clear") | (_, "keys") | (_, "values") | (_, "entries") => 0,
                (_, "forEach") => 1,
                _ => 0,
            }
        }
        fn returns_void(self, method: &str) -> bool {
            matches!(method, "set" | "add" | "clear" | "forEach")
        }
    }

    fn builtin_new<'a>(scoping: &Scoping, n: &NewExpression<'a>) -> Option<CollectionKind> {
        let Expression::Identifier(id) = strip(&n.callee) else {
            return None;
        };
        if symbol_of(scoping, id).is_some() {
            return None;
        }
        match id.name.as_str() {
            "Map" => Some(CollectionKind::Map),
            "Set" => Some(CollectionKind::Set),
            _ => None,
        }
    }

    // ---- facts ----------------------------------------------------------
    #[derive(Default)]
    struct Facts {
        kinds: HashMap<SymbolId, CollectionKind>,
        /// Declaration aliases (`const alias = m`) point at the root
        /// symbol, so mutating through an alias during iteration is
        /// caught even though the runtime shares storage.
        aliases: HashMap<SymbolId, SymbolId>,
    }

    impl Facts {
        fn root(&self, symbol: SymbolId) -> SymbolId {
            let mut current = symbol;
            for _ in 0..32 {
                match self.aliases.get(&current) {
                    Some(&next) if next != current => current = next,
                    _ => break,
                }
            }
            current
        }
        fn kind_of(&self, scoping: &Scoping, expr: &Expression<'_>) -> Option<CollectionKind> {
            match strip(expr) {
                Expression::NewExpression(n) => builtin_new(scoping, n),
                Expression::Identifier(id) => {
                    symbol_of(scoping, id).and_then(|symbol| self.kinds.get(&symbol).copied())
                }
                _ => None,
            }
        }
        fn kind_of_symbol(&self, symbol: Option<SymbolId>) -> Option<CollectionKind> {
            symbol.and_then(|symbol| self.kinds.get(&symbol).copied())
        }
    }

    struct FactCollector<'s> {
        scoping: &'s Scoping,
        facts: &'s mut Facts,
        changed: bool,
    }

    impl<'a> Visit<'a> for FactCollector<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                if let Some(symbol) = binding_symbol(id) {
                    if !self.facts.kinds.contains_key(&symbol) {
                        if let Some(init) = &d.init {
                            if let Some(kind) = self.facts.kind_of(self.scoping, init) {
                                self.facts.kinds.insert(symbol, kind);
                                self.changed = true;
                            }
                            if let Expression::Identifier(source) = strip(init) {
                                if let Some(source_symbol) = symbol_of(self.scoping, source) {
                                    let root = self.facts.root(source_symbol);
                                    self.facts.aliases.insert(symbol, root);
                                }
                            }
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
    }

    // ---- allowed call positions ----------------------------------------
    struct CallPositions {
        /// Static member spans used as call callees (`m.get` in `m.get(k)`).
        method_callees: HashSet<u32>,
        /// Expressions that are the whole expression of an expression
        /// statement. Void-returning collection methods are only allowed
        /// here (`m.set(k, v);`).
        statement_exprs: HashSet<u32>,
    }

    struct CallPositionCollector {
        out: CallPositions,
    }

    impl<'a> Visit<'a> for CallPositionCollector {
        fn visit_expression_statement(&mut self, s: &ExpressionStatement<'a>) {
            let mut expr = &s.expression;
            while let Expression::ParenthesizedExpression(p) = expr {
                expr = &p.expression;
            }
            self.out.statement_exprs.insert(expr.span().start);
            oxc_ast_visit::walk::walk_expression_statement(self, s);
        }
        fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
            let mut callee = &call.callee;
            while let Expression::ParenthesizedExpression(p) = callee {
                callee = &p.expression;
            }
            if let Expression::StaticMemberExpression(member) = callee {
                self.out.method_callees.insert(member.span.start);
            }
            oxc_ast_visit::walk::walk_call_expression(self, call);
        }
    }

    // ---- value-position visitor ----------------------------------------
    struct Visitor<'s> {
        facts: &'s mut Facts,
        scoping: &'s Scoping,
        content: &'s str,
        positions: &'s CallPositions,
        /// Root collection symbols whose storage is currently being
        /// iterated (`for...of` bodies and `forEach` callbacks). Mutating
        /// one of these would invalidate the native iterator.
        iterating: Vec<SymbolId>,
        out: Vec<(u32, String, String, &'static str)>,
    }

    impl<'s> Visitor<'s> {
        fn gate(
            &mut self,
            start: u32,
            message: impl Into<String>,
            hint: impl Into<String>,
            code: &'static str,
        ) {
            self.out.push((start, message.into(), hint.into(), code));
        }
        fn kind_of(&self, expr: &Expression<'_>) -> Option<CollectionKind> {
            self.facts.kind_of(self.scoping, expr)
        }
        /// Root symbol for a collection binding or declaration alias.
        fn collection_root(&self, expr: &Expression<'_>) -> Option<SymbolId> {
            let Expression::Identifier(id) = strip(expr) else {
                return None;
            };
            let symbol = symbol_of(self.scoping, id)?;
            self.facts.kinds.contains_key(&symbol).then(|| self.facts.root(symbol))
        }
        fn gate_value(&mut self, expr: &Expression<'_>, context: &str) {
            let Some(kind) = self.kind_of(expr) else { return };
            let label = kind.label();
            self.gate(
                expr.span().start,
                format!("{label} values cannot be used {context}"),
                "Keep collections in locals; use `.get`, `.has`, `.set`, `.add`, `.size`, `for...of`, or `forEach`",
                "mx-js-syntax",
            );
        }
        fn gate_type_text(&mut self, text: &str, span: u32) {
            if mentions_collection(text) {
                self.gate(
                    span,
                    "`Map`/`Set` type annotations are not supported",
                    "Bind `new Map(...)`/`new Set(...)` to a local and let Morph infer its type",
                    "mx-js-syntax",
                );
            }
        }
        fn gate_condition(&mut self, expr: &Expression<'_>) {
            if self.kind_of(expr).is_some() {
                self.gate(
                    expr.span().start,
                    "Map/Set values cannot be used as conditions",
                    "Use `.size > 0` or `.has(...)` explicitly",
                    "mx-js-syntax",
                );
            }
        }
        fn gate_export(&mut self, span: u32) {
            self.gate(
                span,
                "Map/Set values cannot be exported across modules",
                "Export plain data instead",
                "mx-js-syntax",
            );
        }
        fn validate_new(&mut self, n: &NewExpression<'_>, kind: CollectionKind) {
            let label = kind.label();
            if n.arguments.len() > 1 {
                self.gate(
                    n.span.start,
                    format!("`new {label}(...)` accepts at most one array literal"),
                    format!("Use `new {label}()` or `new {label}([[key, value]])`"),
                    "mx-js-syntax",
                );
                return;
            }
            let Some(arg) = n.arguments.first() else { return };
            let Some(expr) = arg.as_expression() else {
                self.gate(
                    n.span.start,
                    format!("`new {label}(...)` does not accept spread arguments"),
                    format!("Pass an array literal to `new {label}(...)`"),
                    "mx-js-syntax",
                );
                return;
            };
            if self.kind_of(expr).is_some() {
                self.gate(
                    expr.span().start,
                    format!("Copying an existing {label} into `new {label}(...)` is not supported"),
                    "Create the collection from an array literal instead",
                    "mx-js-syntax",
                );
                return;
            }
            let Expression::ArrayExpression(array) = strip(expr) else {
                self.gate(
                    expr.span().start,
                    format!("`new {label}(...)` only accepts an array literal"),
                    format!("Use `new {label}()` or an array literal"),
                    "mx-js-syntax",
                );
                return;
            };
            match kind {
                CollectionKind::Map => {
                    for element in &array.elements {
                        match element {
                            ArrayExpressionElement::SpreadElement(_)
                            | ArrayExpressionElement::Elision(_) => {
                                self.gate(
                                    array.span.start,
                                    "Map entries must be `[key, value]` pairs",
                                    "Remove spread elements and holes from the constructor array",
                                    "mx-js-syntax",
                                );
                                return;
                            }
                            _ => {
                                let Some(entry) = element.as_expression() else { continue };
                                let Expression::ArrayExpression(pair) = strip(entry) else {
                                    self.gate(
                                        entry.span().start,
                                        "Map entries must be `[key, value]` pairs",
                                        "Write every entry as a two-element array literal",
                                        "mx-js-syntax",
                                    );
                                    continue;
                                };
                                if pair.elements.len() != 2
                                    || pair
                                        .elements
                                        .iter()
                                        .any(|item| item.as_expression().is_none())
                                {
                                    self.gate(
                                        pair.span.start,
                                        "Map entries must be `[key, value]` pairs",
                                        "Write every entry as a two-element array literal",
                                        "mx-js-syntax",
                                    );
                                }
                            }
                        }
                    }
                }
                CollectionKind::Set => {
                    if array
                        .elements
                        .iter()
                        .any(|element| matches!(element, ArrayExpressionElement::Elision(_)))
                    {
                        self.gate(
                            array.span.start,
                            "Set constructor arrays cannot contain holes",
                            "Remove empty slots from the array literal",
                            "mx-js-syntax",
                        );
                    }
                }
            }
        }
        fn validate_callback(&mut self, call: &CallExpression<'_>) {
            let Some(arg) = call.arguments.first().and_then(|arg| arg.as_expression()) else {
                return;
            };
            let (params, is_async) = match strip(arg) {
                Expression::ArrowFunctionExpression(arrow) => (&arrow.params, arrow.r#async),
                Expression::FunctionExpression(function) => (&function.params, function.r#async),
                _ => {
                    self.gate(
                        arg.span().start,
                        "`forEach` requires an inline callback",
                        "Pass an arrow function or function expression",
                        "mx-js-syntax",
                    );
                    return;
                }
            };
            if is_async {
                self.gate(
                    arg.span().start,
                    "Async `forEach` callbacks are not supported",
                    "Use a synchronous callback",
                    "mx-js-syntax",
                );
            }
            if params.rest.is_some() {
                self.gate(
                    arg.span().start,
                    "Rest parameters are not supported in `forEach` callbacks",
                    "Use at most two named parameters",
                    "mx-js-syntax",
                );
            }
            if params.items.len() > 2 {
                self.gate(
                    arg.span().start,
                    "`forEach` callbacks accept at most two parameters",
                    "Use `(value)`, `(value, key)`, or a zero-parameter callback",
                    "mx-js-syntax",
                );
            }
            for param in &params.items {
                if !matches!(param.pattern, BindingPattern::BindingIdentifier(_)) {
                    self.gate(
                        param.span.start,
                        "`forEach` callback parameters must be plain identifiers",
                        "Destructure inside the callback body instead",
                        "mx-js-syntax",
                    );
                }
            }
        }
    }

    impl<'a> Visit<'a> for Visitor<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let Some(init) = &d.init {
                if self.kind_of(init).is_some() {
                    if !matches!(d.id, BindingPattern::BindingIdentifier(_)) {
                        self.gate(
                            d.id.span().start,
                            "Map/Set values cannot be destructured",
                            "Bind the collection to a plain identifier",
                            "mx-js-syntax",
                        );
                    }
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }

        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
            let left_kind = match &a.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => {
                    self.facts.kind_of_symbol(symbol_of(self.scoping, id))
                }
                _ => None,
            };
            let right_kind = self.kind_of(&a.right);
            if let Some(object) = assignment_target_object(&a.left) {
                if self.kind_of(object).is_some() {
                    self.gate(
                        a.span.start,
                        "Map/Set members cannot be assigned directly",
                        "Use `.set(key, value)` or `.add(value)`",
                        "mx-js-syntax",
                    );
                }
            }
            if a.operator != AssignmentOperator::Assign {
                if left_kind.is_some() || right_kind.is_some() {
                    self.gate(
                        a.span.start,
                        format!(
                            "Operator `{}` cannot be applied to Map/Set values",
                            a.operator.as_str()
                        ),
                        "Map/Set values only support direct assignment to a same-kind local",
                        "mx-js-op",
                    );
                }
            } else if let Some(kind) = right_kind {
                if left_kind != Some(kind) {
                    self.gate(
                        a.span.start,
                        format!(
                            "{} values can only be assigned to a same-kind collection variable",
                            kind.label()
                        ),
                        "Declare the target with `new Map(...)` or `new Set(...)` first",
                        "mx-js-syntax",
                    );
                }
            } else if left_kind.is_some() {
                self.gate(
                    a.span.start,
                    "A Map/Set variable can only be reassigned another same-kind Map/Set",
                    "Create a new collection and assign it, or mutate this one with its methods",
                    "mx-js-syntax",
                );
            }
            // Reassignment changes which storage an alias points at, so the
            // iteration-mutation gate must follow the new identity.
            if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
                if let Some(left_symbol) = symbol_of(self.scoping, id) {
                    let new_root = match strip(&a.right) {
                        Expression::Identifier(source) => symbol_of(self.scoping, source)
                            .map(|source_symbol| self.facts.root(source_symbol)),
                        _ => None,
                    };
                    if let Some(root) = new_root {
                        self.facts.aliases.insert(left_symbol, root);
                    } else {
                        self.facts.aliases.remove(&left_symbol);
                    }
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, a);
        }

        fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
            if let Some(kind) = builtin_new(self.scoping, n) {
                self.validate_new(n, kind);
            }
            oxc_ast_visit::walk::walk_new_expression(self, n);
        }

        fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
            if let Expression::Identifier(id) = &call.callee {
                if self.facts.kind_of_symbol(symbol_of(self.scoping, id)).is_some() {
                    self.gate(
                        call.span.start,
                        "Map/Set values are not callable",
                        "Use collection methods instead",
                        "mx-js-syntax",
                    );
                }
            }
            let mut for_each_root = None;
            if let Expression::StaticMemberExpression(member) = &call.callee {
                if let Some(kind) = self.kind_of(&member.object) {
                    let method = member.property.name.as_str();
                    if !kind.allows(method) {
                        self.gate(
                            member.span.start,
                            format!(
                                "Method `.{method}()` is not supported on {}",
                                kind.label()
                            ),
                            "Use `.get`, `.set`/`.add`, `.has`, `.delete`, `.clear`, `.size`, iteration, or `forEach`",
                            "mx-js-syntax",
                        );
                    } else {
                        let expected = kind.arity(method);
                        if call.arguments.len() != expected
                            || call
                                .arguments
                                .iter()
                                .any(|arg| matches!(arg, Argument::SpreadElement(_)))
                        {
                            self.gate(
                                member.span.start,
                                format!(
                                    "`{}` expects {expected} argument(s) in this subset",
                                    method
                                ),
                                "Pass the exact argument count; spread arguments are not supported",
                                "mx-js-syntax",
                            );
                        }
                        if matches!(method, "set" | "add" | "delete" | "clear")
                            && self
                                .collection_root(&member.object)
                                .is_some_and(|root| self.iterating.contains(&root))
                        {
                            self.gate(
                                member.span.start,
                                format!("Cannot mutate a {} while iterating it", kind.label()),
                                "Collect the changes and apply them after the loop or callback",
                                "mx-js-syntax",
                            );
                        }
                        if method == "forEach" {
                            self.validate_callback(call);
                            for_each_root = self.collection_root(&member.object);
                        }
                        if kind.returns_void(method)
                            && !self.positions.statement_exprs.contains(&call.span.start)
                        {
                            self.gate(
                                call.span.start,
                                format!(
                                    "The result of `{}.{method}()` cannot be used as a value",
                                    kind.label()
                                ),
                                "Call mutating methods as standalone statements",
                                "mx-js-syntax",
                            );
                        }
                    }
                }
            }
            // `Object.fromEntries(map)` and `Array.from(map)` consume a
            // collection as their input; the Object/Array static pass
            // validates that shape.
            let collection_input = match strip(&call.callee) {
                Expression::StaticMemberExpression(member) => {
                    let root = match strip(&member.object) {
                        Expression::Identifier(id) if symbol_of(self.scoping, id).is_none() => {
                            Some(id.name.as_str())
                        }
                        _ => None,
                    };
                    matches!(
                        (root, member.property.name.as_str()),
                        (Some("Object"), "fromEntries") | (Some("Array"), "from")
                    )
                }
                _ => false,
            };
            for (index, arg) in call.arguments.iter().enumerate() {
                if let Some(expr) = arg.as_expression() {
                    if collection_input && index == 0 && self.kind_of(expr).is_some() {
                        continue;
                    }
                    self.gate_value(expr, "as call arguments");
                }
            }
            if let Some(root) = for_each_root {
                self.iterating.push(root);
                oxc_ast_visit::walk::walk_call_expression(self, call);
                self.iterating.pop();
            } else {
                oxc_ast_visit::walk::walk_call_expression(self, call);
            }
        }

        fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
            if let Some(kind) = self.kind_of(&m.object) {
                let prop = m.property.name.as_str();
                if prop != "size" && !self.positions.method_callees.contains(&m.span.start) {
                    self.gate(
                        m.span.start,
                        format!(
                            "{} members must be called directly; only `.size` can be read",
                            kind.label()
                        ),
                        "Call the method (`m.get(k)`) instead of reading it",
                        "mx-js-syntax",
                    );
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, m);
        }

        fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
            if self.kind_of(&m.object).is_some() {
                self.gate(
                    m.span.start,
                    "Map/Set values do not support computed member access",
                    "Use `.size` or the supported methods",
                    "mx-js-syntax",
                );
            }
            self.gate_value(&m.expression, "as computed keys");
            oxc_ast_visit::walk::walk_computed_member_expression(self, m);
        }

        fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
            let root = self.collection_root(&s.right);
            if let Some(root) = root {
                self.iterating.push(root);
                oxc_ast_visit::walk::walk_for_of_statement(self, s);
                self.iterating.pop();
            } else {
                oxc_ast_visit::walk::walk_for_of_statement(self, s);
            }
        }

        fn visit_for_in_statement(&mut self, f: &ForInStatement<'a>) {
            if self.kind_of(&f.right).is_some() {
                self.gate(
                    f.right.span().start,
                    "Map/Set values cannot be iterated with `for...in`",
                    "Use `for...of` instead",
                    "mx-js-syntax",
                );
            }
            oxc_ast_visit::walk::walk_for_in_statement(self, f);
        }

        fn visit_return_statement(&mut self, s: &ReturnStatement<'a>) {
            if let Some(arg) = &s.argument {
                self.gate_value(arg, "as return values");
            }
            oxc_ast_visit::walk::walk_return_statement(self, s);
        }

        fn visit_throw_statement(&mut self, s: &ThrowStatement<'a>) {
            self.gate_value(&s.argument, "as thrown values");
            oxc_ast_visit::walk::walk_throw_statement(self, s);
        }

        fn visit_yield_expression(&mut self, e: &YieldExpression<'a>) {
            if let Some(arg) = &e.argument {
                self.gate_value(arg, "as yielded values");
            }
            oxc_ast_visit::walk::walk_yield_expression(self, e);
        }

        fn visit_await_expression(&mut self, e: &AwaitExpression<'a>) {
            self.gate_value(&e.argument, "as awaited values");
            oxc_ast_visit::walk::walk_await_expression(self, e);
        }

        fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
            if e.operator != UnaryOperator::Typeof {
                self.gate_value(&e.argument, "in unary expressions");
            }
            oxc_ast_visit::walk::walk_unary_expression(self, e);
        }

        fn visit_update_expression(&mut self, e: &UpdateExpression<'a>) {
            match &e.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    if self.facts.kind_of_symbol(symbol_of(self.scoping, id)).is_some() {
                        self.gate(
                            e.span.start,
                            "Map/Set variables cannot be updated",
                            "Create a new collection or mutate it with its methods",
                            "mx-js-syntax",
                        );
                    }
                }
                SimpleAssignmentTarget::StaticMemberExpression(member) => {
                    if self.kind_of(&member.object).is_some() {
                        self.gate(
                            e.span.start,
                            "Map/Set members cannot be updated",
                            "Use `.set(...)`/`.add(...)`",
                            "mx-js-syntax",
                        );
                    }
                }
                _ => {}
            }
            oxc_ast_visit::walk::walk_update_expression(self, e);
        }

        fn visit_binary_expression(&mut self, e: &BinaryExpression<'a>) {
            if e.operator != BinaryOperator::Instanceof {
                self.gate_value(&e.left, "in operators");
                self.gate_value(&e.right, "in operators");
            }
            oxc_ast_visit::walk::walk_binary_expression(self, e);
        }

        fn visit_logical_expression(&mut self, e: &LogicalExpression<'a>) {
            self.gate_value(&e.left, "in logical expressions");
            self.gate_value(&e.right, "in logical expressions");
            oxc_ast_visit::walk::walk_logical_expression(self, e);
        }

        fn visit_conditional_expression(&mut self, e: &ConditionalExpression<'a>) {
            self.gate_condition(&e.test);
            self.gate_value(&e.consequent, "as conditional results");
            self.gate_value(&e.alternate, "as conditional results");
            oxc_ast_visit::walk::walk_conditional_expression(self, e);
        }

        fn visit_if_statement(&mut self, s: &IfStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_if_statement(self, s);
        }

        fn visit_while_statement(&mut self, s: &WhileStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_while_statement(self, s);
        }

        fn visit_do_while_statement(&mut self, s: &DoWhileStatement<'a>) {
            self.gate_condition(&s.test);
            oxc_ast_visit::walk::walk_do_while_statement(self, s);
        }

        fn visit_for_statement(&mut self, s: &ForStatement<'a>) {
            if let Some(test) = &s.test {
                self.gate_condition(test);
            }
            if let Some(expr) = s.init.as_ref().and_then(|init| init.as_expression()) {
                self.gate_value(expr, "in loop initializers");
            }
            if let Some(update) = &s.update {
                self.gate_value(update, "in loop updates");
            }
            oxc_ast_visit::walk::walk_for_statement(self, s);
        }

        fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
            self.gate_value(&s.discriminant, "in switch discriminants");
            for case in &s.cases {
                if let Some(test) = &case.test {
                    self.gate_value(test, "in switch cases");
                }
            }
            oxc_ast_visit::walk::walk_switch_statement(self, s);
        }

        fn visit_template_literal(&mut self, t: &TemplateLiteral<'a>) {
            for expr in &t.expressions {
                self.gate_value(expr, "in template literals");
            }
            oxc_ast_visit::walk::walk_template_literal(self, t);
        }

        fn visit_tagged_template_expression(&mut self, e: &TaggedTemplateExpression<'a>) {
            self.gate_value(&e.tag, "as template tags");
            oxc_ast_visit::walk::walk_tagged_template_expression(self, e);
        }

        fn visit_array_expression(&mut self, a: &ArrayExpression<'a>) {
            for element in &a.elements {
                if let Some(expr) = element.as_expression() {
                    self.gate_value(expr, "in array literals");
                }
            }
            oxc_ast_visit::walk::walk_array_expression(self, a);
        }

        fn visit_object_expression(&mut self, o: &ObjectExpression<'a>) {
            for prop in &o.properties {
                match prop {
                    ObjectPropertyKind::ObjectProperty(p) => {
                        if p.computed {
                            if let Some(key) = p.key.as_expression() {
                                self.gate_value(key, "as computed keys");
                            }
                        }
                        self.gate_value(&p.value, "in object literals");
                    }
                    ObjectPropertyKind::SpreadProperty(_) => {}
                }
            }
            oxc_ast_visit::walk::walk_object_expression(self, o);
        }

        fn visit_spread_element(&mut self, e: &SpreadElement<'a>) {
            self.gate_value(&e.argument, "in spread positions");
            oxc_ast_visit::walk::walk_spread_element(self, e);
        }

        fn visit_sequence_expression(&mut self, e: &SequenceExpression<'a>) {
            for expr in &e.expressions {
                self.gate_value(expr, "in sequence expressions");
            }
            oxc_ast_visit::walk::walk_sequence_expression(self, e);
        }

        fn visit_jsx_expression_container(&mut self, e: &JSXExpressionContainer<'a>) {
            if let Some(expr) = e.expression.as_expression() {
                self.gate_value(expr, "directly in JSX");
            }
            oxc_ast_visit::walk::walk_jsx_expression_container(self, e);
        }

        fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
            if let Some(value) = &p.value {
                self.gate_value(value, "as class field values");
            }
            oxc_ast_visit::walk::walk_property_definition(self, p);
        }

        fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
            if let Some(init) = &p.initializer {
                self.gate_value(init, "as parameter defaults");
            }
            oxc_ast_visit::walk::walk_formal_parameter(self, p);
        }

        fn visit_class(&mut self, c: &Class<'a>) {
            if let Some(heritage) = &c.heritage {
                self.gate_value(&heritage.expression, "as class bases");
            }
            oxc_ast_visit::walk::walk_class(self, c);
        }

        fn visit_ts_type_annotation(&mut self, a: &TSTypeAnnotation<'a>) {
            let text = span_text(self.content, a.span().start, a.span().end);
            self.gate_type_text(text, a.span.start);
            oxc_ast_visit::walk::walk_ts_type_annotation(self, a);
        }

        fn visit_ts_as_expression(&mut self, e: &TSAsExpression<'a>) {
            let text = span_text(
                self.content,
                e.type_annotation.span().start,
                e.type_annotation.span().end,
            );
            self.gate_type_text(text, e.span.start);
            oxc_ast_visit::walk::walk_ts_as_expression(self, e);
        }

        fn visit_ts_satisfies_expression(&mut self, e: &TSSatisfiesExpression<'a>) {
            let text = span_text(
                self.content,
                e.type_annotation.span().start,
                e.type_annotation.span().end,
            );
            self.gate_type_text(text, e.span.start);
            oxc_ast_visit::walk::walk_ts_satisfies_expression(self, e);
        }

        fn visit_ts_type_assertion(&mut self, e: &TSTypeAssertion<'a>) {
            let text = span_text(
                self.content,
                e.type_annotation.span().start,
                e.type_annotation.span().end,
            );
            self.gate_type_text(text, e.span.start);
            oxc_ast_visit::walk::walk_ts_type_assertion(self, e);
        }

        fn visit_export_named_declaration(&mut self, e: &ExportNamedDeclaration<'a>) {
            for specifier in &e.specifiers {
                let ModuleExportName::IdentifierReference(id) = &specifier.local else {
                    continue;
                };
                if self.facts.kind_of_symbol(symbol_of(self.scoping, id)).is_some() {
                    self.gate_export(e.span.start);
                }
            }
            oxc_ast_visit::walk::walk_export_named_declaration(self, e);
        }

        fn visit_export_declaration(&mut self, e: &ExportDeclaration<'a>) {
            if let Declaration::VariableDeclaration(vars) = &e.declaration {
                for declarator in &vars.declarations {
                    if declarator.init.as_ref().is_some_and(|init| self.kind_of(init).is_some()) {
                        self.gate_export(e.span.start);
                        break;
                    }
                }
            }
            oxc_ast_visit::walk::walk_export_declaration(self, e);
        }

        fn visit_export_default_declaration(&mut self, e: &ExportDefaultDeclaration<'a>) {
            if let Some(expr) = e.declaration.as_expression() {
                if self.kind_of(expr).is_some() {
                    self.gate_export(e.span.start);
                }
            }
            oxc_ast_visit::walk::walk_export_default_declaration(self, e);
        }
    }

    fn assignment_target_object<'a, 'b>(
        target: &'b AssignmentTarget<'a>,
    ) -> Option<&'b Expression<'a>> {
        match target {
            AssignmentTarget::StaticMemberExpression(member) => Some(&member.object),
            AssignmentTarget::ComputedMemberExpression(member) => Some(&member.object),
            AssignmentTarget::PrivateFieldExpression(private) => Some(&private.object),
            _ => None,
        }
    }

    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();

    let mut facts = Facts::default();
    loop {
        let mut collector = FactCollector { scoping, facts: &mut facts, changed: false };
        collector.visit_program(program);
        if !collector.changed {
            break;
        }
    }

    let mut collector = CallPositionCollector {
        out: CallPositions { method_callees: HashSet::new(), statement_exprs: HashSet::new() },
    };
    collector.visit_program(program);
    let positions = collector.out;

    let mut visitor = Visitor {
        facts: &mut facts,
        scoping,
        content,
        positions: &positions,
        iterating: Vec::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor.out.sort_by_key(|(start, ..)| *start);
    let mut out = Vec::new();
    for (start, message, hint, code) in visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        out.push(LintError {
            severity: "error".into(),
            code: code.into(),
            message,
            suggestion: Some(hint),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// `mx-js-syntax`: argument shapes for the `Object`/`Array` statics
/// (Part 4D). The runtime helpers are total over objects, arrays, strings,
/// and `JsValue`s; anything that would land in a different C++ type is
/// rejected here instead of failing the build.
fn check_object_array_statics(
    program: &Program,
    content: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    fn span_text<'s>(content: &'s str, start: u32, end: u32) -> &'s str {
        content.get(start as usize..end as usize).unwrap_or("").trim()
    }
    fn strip<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
        match expr {
            Expression::ParenthesizedExpression(p) => strip(&p.expression),
            Expression::TSAsExpression(a) => strip(&a.expression),
            Expression::TSSatisfiesExpression(s) => strip(&s.expression),
            Expression::TSNonNullExpression(n) => strip(&n.expression),
            Expression::TSTypeAssertion(t) => strip(&t.expression),
            Expression::TSInstantiationExpression(i) => strip(&i.expression),
            _ => expr,
        }
    }
    fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        id.reference_id.get().and_then(|reference| scoping.get_reference(reference).symbol_id())
    }
    fn binding_symbol(id: &BindingIdentifier<'_>) -> Option<SymbolId> {
        id.symbol_id.get()
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Object,
        Array,
        String,
        Value,
        Map,
        Set,
        Primitive,
    }

    fn describe(kind: Option<Kind>) -> &'static str {
        match kind {
            Some(Kind::Object) => "an object",
            Some(Kind::Array) => "an array",
            Some(Kind::String) => "a string",
            Some(Kind::Value) => "a JS value",
            Some(Kind::Map) => "a Map",
            Some(Kind::Set) => "a Set",
            Some(Kind::Primitive) => "a primitive",
            None => "an unsupported value",
        }
    }

    fn annotation_kind(text: &str) -> Option<Kind> {
        let text = text.trim().trim_start_matches(':').trim();
        if text.is_empty() {
            return None;
        }
        if text == "object" || text.starts_with("Record<") || text.starts_with('{') {
            Some(Kind::Object)
        } else if matches!(text, "any" | "unknown" | "JsValue") {
            Some(Kind::Value)
        } else if matches!(text, "string" | "String") {
            Some(Kind::String)
        } else if text.ends_with("[]") || text.starts_with("Array<") {
            Some(Kind::Array)
        } else if text.starts_with("Map<") {
            Some(Kind::Map)
        } else if text.starts_with("Set<") {
            Some(Kind::Set)
        } else if matches!(
            text,
            "number"
                | "Number"
                | "boolean"
                | "Boolean"
                | "bigint"
                | "int"
                | "int32"
                | "int64"
                | "uint"
                | "uint32"
                | "uint64"
                | "float"
                | "double"
                | "null"
                | "undefined"
                | "void"
        ) {
            Some(Kind::Primitive)
        } else {
            None
        }
    }

    fn static_member(root: &str, prop: &str) -> bool {
        matches!(
            (root, prop),
            ("Object", "keys" | "values" | "entries" | "assign" | "fromEntries" | "hasOwn")
                | ("Array", "isArray" | "from" | "of")
        )
    }

    fn builtin_root<'a>(expr: &'a Expression<'a>, scoping: &Scoping) -> Option<&'a str> {
        let Expression::Identifier(id) = strip(expr) else {
            return None;
        };
        if symbol_of(scoping, id).is_some() {
            return None;
        }
        match id.name.as_str() {
            "Object" => Some("Object"),
            "Array" => Some("Array"),
            _ => None,
        }
    }

    fn call_kind(
        call: &CallExpression<'_>,
        kinds: &HashMap<SymbolId, Kind>,
        scoping: &Scoping,
    ) -> Option<Kind> {
        let callee = strip(&call.callee);
        if let Expression::StaticMemberExpression(m) = callee {
            let method = m.property.name.as_str();
            if let Some(root) = builtin_root(&m.object, scoping) {
                return match (root, method) {
                    ("Object", "assign" | "fromEntries") => Some(Kind::Object),
                    ("Object", "keys" | "values" | "entries") => Some(Kind::Array),
                    ("Object", "hasOwn") => Some(Kind::Primitive),
                    ("Array", "from" | "of") => Some(Kind::Array),
                    ("Array", "isArray") => Some(Kind::Primitive),
                    _ => None,
                };
            }
            if let Expression::Identifier(id) = strip(&m.object) {
                if symbol_of(scoping, id).is_none() {
                    if id.name.as_str() == "JSON" {
                        match method {
                            "parse" => return Some(Kind::Value),
                            // Stringify returns text, not a dynamic value.
                            "stringify" => return Some(Kind::String),
                            _ => {}
                        }
                    }
                    if id.name.as_str() == "Date" && matches!(method, "now" | "parse") {
                        return Some(Kind::Primitive);
                    }
                }
            }
            if matches!(method, "entries" | "values" | "keys")
                && matches!(expr_kind(&m.object, kinds, scoping), Some(Kind::Map | Kind::Set))
            {
                return Some(Kind::Array);
            }
            if method == "split" {
                return Some(Kind::Array);
            }
            return None;
        }
        let Expression::Identifier(id) = callee else {
            return None;
        };
        if symbol_of(scoping, id).is_some() {
            return None;
        }
        match id.name.as_str() {
            "Number" | "Boolean" | "parseInt" | "parseFloat" => Some(Kind::Primitive),
            "String" => Some(Kind::String),
            _ => None,
        }
    }

    fn expr_kind(
        expr: &Expression<'_>,
        kinds: &HashMap<SymbolId, Kind>,
        scoping: &Scoping,
    ) -> Option<Kind> {
        match strip(expr) {
            Expression::ObjectExpression(_) => Some(Kind::Object),
            Expression::ArrayExpression(_) => Some(Kind::Array),
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Some(Kind::String),
            Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_) => Some(Kind::Primitive),
            Expression::Identifier(id) => match id.name.as_str() {
                "undefined" | "NaN" | "Infinity" => Some(Kind::Primitive),
                _ => symbol_of(scoping, id).and_then(|symbol| kinds.get(&symbol).copied()),
            },
            Expression::NewExpression(n) => {
                let Expression::Identifier(id) = strip(&n.callee) else {
                    return None;
                };
                if symbol_of(scoping, id).is_some() {
                    return None;
                }
                match id.name.as_str() {
                    "Map" => Some(Kind::Map),
                    "Set" => Some(Kind::Set),
                    _ => None,
                }
            }
            Expression::CallExpression(call) => call_kind(call, kinds, scoping),
            Expression::AwaitExpression(a) => expr_kind(&a.argument, kinds, scoping),
            Expression::ConditionalExpression(c) => {
                let consequent = expr_kind(&c.consequent, kinds, scoping)?;
                let alternate = expr_kind(&c.alternate, kinds, scoping)?;
                (consequent == alternate).then_some(consequent)
            }
            Expression::LogicalExpression(l) => {
                let left = expr_kind(&l.left, kinds, scoping)?;
                let right = expr_kind(&l.right, kinds, scoping)?;
                (left == right).then_some(left)
            }
            Expression::UnaryExpression(u) => match u.operator.as_str() {
                "!" | "typeof" | "void" | "-" | "+" | "~" => Some(Kind::Primitive),
                _ => None,
            },
            Expression::BinaryExpression(_) => Some(Kind::Primitive),
            _ => None,
        }
    }

    #[derive(Default)]
    struct Facts {
        kinds: HashMap<SymbolId, Kind>,
    }

    struct Collector<'s> {
        content: &'s str,
        scoping: &'s Scoping,
        facts: &'s mut Facts,
        changed: bool,
        aliases: Vec<(SymbolId, SymbolId)>,
    }

    impl Collector<'_> {
        fn record_parameter(&mut self, p: &FormalParameter<'_>) {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else {
                return;
            };
            let Some(ann) = &p.type_annotation else {
                return;
            };
            let Some(kind) =
                annotation_kind(span_text(self.content, ann.span().start, ann.span().end))
            else {
                return;
            };
            let Some(symbol) = binding_symbol(id) else {
                return;
            };
            if self.facts.kinds.insert(symbol, kind) != Some(kind) {
                self.changed = true;
            }
        }
        fn record_declarator(&mut self, d: &VariableDeclarator<'_>) {
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                return;
            };
            let Some(symbol) = binding_symbol(id) else {
                return;
            };
            let annotated = d.type_annotation.as_ref().and_then(|ann| {
                annotation_kind(span_text(self.content, ann.span().start, ann.span().end))
            });
            let inferred =
                d.init.as_ref().and_then(|init| expr_kind(init, &self.facts.kinds, self.scoping));
            if let Some(kind) = annotated.or(inferred) {
                if self.facts.kinds.insert(symbol, kind) != Some(kind) {
                    self.changed = true;
                }
            }
            if annotated.is_none() {
                if let Some(Expression::Identifier(source)) = &d.init {
                    if let Some(source_symbol) = symbol_of(self.scoping, source) {
                        self.aliases.push((symbol, source_symbol));
                    }
                }
            }
        }
    }

    impl<'a> Visit<'a> for Collector<'_> {
        fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
            self.record_parameter(p);
            oxc_ast_visit::walk::walk_formal_parameter(self, p);
        }
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            self.record_declarator(d);
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
    }

    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut unresolved = HashSet::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        if atom != "Object" && atom != "Array" {
            continue;
        }
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            unresolved.insert(semantic.nodes().get_node(node_id).span().start);
        }
    }
    if unresolved.is_empty() {
        return Vec::new();
    }

    let mut facts = Facts::default();
    loop {
        let mut collector =
            Collector { content, scoping, facts: &mut facts, changed: false, aliases: Vec::new() };
        collector.visit_program(program);
        let mut changed = collector.changed;
        let aliases = std::mem::take(&mut collector.aliases);
        drop(collector);
        for (target, source) in aliases {
            if let Some(kind) = facts.kinds.get(&source).copied() {
                if facts.kinds.insert(target, kind) != Some(kind) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    struct Visitor<'s> {
        facts: &'s Facts,
        scoping: &'s Scoping,
        skip: &'s SkipSpans,
        callee_members: HashSet<u32>,
        out: Vec<(u32, String, String, &'static str)>,
    }

    impl<'s> Visitor<'s> {
        fn gate(&mut self, start: u32, message: impl Into<String>, hint: impl Into<String>) {
            self.out.push((start, message.into(), hint.into(), "mx-js-syntax"));
        }
        fn kind_of(&self, expr: &Expression<'_>) -> Option<Kind> {
            expr_kind(expr, &self.facts.kinds, self.scoping)
        }
        fn validate_call(&mut self, root: &str, prop: &str, start: u32, call: &CallExpression<'_>) {
            let has_spread =
                call.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_)));
            let args: Vec<&Expression<'_>> =
                call.arguments.iter().filter_map(|arg| arg.as_expression()).collect();
            match (root, prop) {
                ("Object", "assign") => {
                    if has_spread {
                        self.gate(
                            start,
                            "`Object.assign` does not support spread arguments in this subset",
                            "Pass each source explicitly",
                        );
                        return;
                    }
                    let Some(target) = args.first() else {
                        self.gate(
                            start,
                            "`Object.assign` expects at least one argument",
                            "Pass the target object first",
                        );
                        return;
                    };
                    let target_kind = self.kind_of(target);
                    if target_kind != Some(Kind::Object) {
                        self.gate(
                            start,
                            format!(
                                "`Object.assign` target must be an object in this subset (got {})",
                                describe(target_kind)
                            ),
                            "Bind the target to an object literal or an object-typed local",
                        );
                        return;
                    }
                    for source in &args[1..] {
                        let kind = self.kind_of(source);
                        if !matches!(kind, Some(Kind::Object | Kind::Array | Kind::Value)) {
                            self.gate(
                                start,
                                format!(
                                    "`Object.assign` sources must be objects, arrays, or JS values in this subset (got {})",
                                    describe(kind)
                                ),
                                "Pass an object, an array, or a parsed JS value",
                            );
                        }
                    }
                }
                ("Object", "fromEntries") => {
                    if has_spread {
                        self.gate(
                            start,
                            "`Object.fromEntries` does not support spread arguments in this subset",
                            "Pass one entries value",
                        );
                        return;
                    }
                    if args.len() != 1 {
                        self.gate(
                            start,
                            "`Object.fromEntries` expects exactly one argument",
                            "Pass an array of pairs, a Map, or a Set",
                        );
                        return;
                    }
                    let kind = self.kind_of(args[0]);
                    if !matches!(kind, Some(Kind::Array | Kind::Value | Kind::Map | Kind::Set)) {
                        self.gate(
                            start,
                            format!(
                                "`Object.fromEntries` expects an array, Map, Set, or JS value in this subset (got {})",
                                describe(kind)
                            ),
                            "Build the entries with `new Map([...])` or an array of `[key, value]` pairs",
                        );
                    }
                }
                ("Object", "hasOwn") => {
                    if has_spread {
                        self.gate(
                            start,
                            "`Object.hasOwn` does not support spread arguments in this subset",
                            "Pass the object and key explicitly",
                        );
                        return;
                    }
                    if args.len() != 2 {
                        self.gate(
                            start,
                            "`Object.hasOwn` expects exactly two arguments",
                            "Pass the object and the property key",
                        );
                        return;
                    }
                    let object_kind = self.kind_of(args[0]);
                    if !matches!(object_kind, Some(Kind::Object | Kind::Array | Kind::Value)) {
                        self.gate(
                            start,
                            format!(
                                "`Object.hasOwn` expects an object, array, or JS value receiver (got {})",
                                describe(object_kind)
                            ),
                            "Pass an object or array",
                        );
                    }
                    let key_kind = self.kind_of(args[1]);
                    if !matches!(key_kind, Some(Kind::String | Kind::Primitive | Kind::Value)) {
                        self.gate(
                            start,
                            format!(
                                "`Object.hasOwn` keys must be strings, numbers, booleans, or JS values in this subset (got {})",
                                describe(key_kind)
                            ),
                            "Pass a string or a primitive key",
                        );
                    }
                }
                ("Array", "from") => {
                    if has_spread {
                        self.gate(
                            start,
                            "`Array.from` does not support spread arguments in this subset",
                            "Pass one source value",
                        );
                        return;
                    }
                    if args.len() != 1 {
                        self.gate(
                            start,
                            "`Array.from` does not support a mapping callback in this subset",
                            "Call `.map(...)` on the result instead",
                        );
                        return;
                    }
                    let kind = self.kind_of(args[0]);
                    if !matches!(
                        kind,
                        Some(
                            Kind::Array
                                | Kind::String
                                | Kind::Object
                                | Kind::Value
                                | Kind::Map
                                | Kind::Set
                        )
                    ) {
                        self.gate(
                            start,
                            format!(
                                "`Array.from` expects an array, string, object, Map, Set, or JS value in this subset (got {})",
                                describe(kind)
                            ),
                            "Pass an array, string, Map, or Set",
                        );
                    }
                }
                ("Array", "of") => {
                    for arg in &call.arguments {
                        let Argument::SpreadElement(spread) = arg else {
                            continue;
                        };
                        let kind = self.kind_of(&spread.argument);
                        if !matches!(kind, Some(Kind::Array | Kind::Value)) {
                            self.gate(
                                start,
                                format!(
                                    "`Array.of` spread arguments must be arrays or JS values in this subset (got {})",
                                    describe(kind)
                                ),
                                "Spread an array or a JS array value",
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    impl<'a> Visit<'a> for Visitor<'_> {
        fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
            if let Expression::StaticMemberExpression(m) = strip(&call.callee) {
                if let Some(root) = builtin_root(&m.object, self.scoping) {
                    let prop = m.property.name.as_str();
                    if static_member(root, prop) {
                        self.callee_members.insert(m.span.start);
                        self.validate_call(root, prop, m.span.start, call);
                    }
                }
            }
            oxc_ast_visit::walk::walk_call_expression(self, call);
        }
        fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
            if let Some(root) = builtin_root(&e.object, self.scoping) {
                let prop = e.property.name.as_str();
                if static_member(root, prop)
                    && !self.callee_members.contains(&e.span.start)
                    && !self
                        .skip
                        .type_ranges
                        .iter()
                        .any(|(start, end)| e.span.start >= *start && e.span.end <= *end)
                {
                    self.gate(
                        e.span.start,
                        format!("`{root}.{prop}` must be called; it cannot be used as a value"),
                        "Call the static with its supported arguments",
                    );
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, e);
        }
        fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
            if let Some(root) = builtin_root(&e.object, self.scoping) {
                if let Expression::StringLiteral(prop) = strip(&e.expression) {
                    if static_member(root, prop.value.as_str()) {
                        self.gate(
                            e.span.start,
                            format!(
                                "`{root}[...]` is not supported for statics; use dot notation and call the static"
                            ),
                            "Write `Object.assign(...)` or `Array.from(...)`",
                        );
                    }
                }
            }
            oxc_ast_visit::walk::walk_computed_member_expression(self, e);
        }
    }

    let skip = collect_skip_spans(program);
    let mut visitor = Visitor {
        facts: &facts,
        scoping,
        skip: &skip,
        callee_members: HashSet::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor.out.sort_by_key(|(start, ..)| *start);
    visitor
        .out
        .into_iter()
        .map(|(start, message, hint, code)| {
            let (line, col) = offset_to_line_col_fast(offsets, start);
            LintError {
                severity: "error".into(),
                code: code.into(),
                message,
                suggestion: Some(hint),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

/// `mx-js-syntax` / `mx-js-member`: URL constructor shapes and the
/// read-only URL property subset. The runtime exposes URL fields as
/// accessors; setters and unknown members would fail the C++ compile.
fn check_url_usage(
    program: &Program,
    content: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    const URL_PROPERTIES: &[&str] = &[
        "href",
        "protocol",
        "username",
        "password",
        "hostname",
        "host",
        "port",
        "pathname",
        "search",
        "hash",
        "origin",
        "searchParams",
    ];
    const URL_PARAMS_PROPERTIES: &[&str] = &["size"];

    fn recv_kind<'a>(
        expr: &'a Expression<'a>,
        states: &HashMap<String, RecvKind>,
    ) -> Option<RecvKind> {
        match expr {
            Expression::NewExpression(n) if matches!(&n.callee, Expression::Identifier(id) if id.name.as_str() == "URL") => {
                Some(RecvKind::Url)
            }
            Expression::NewExpression(n)
                if matches!(
                    &n.callee,
                    Expression::Identifier(id) if id.name.as_str() == "URLSearchParams"
                ) =>
            {
                Some(RecvKind::UrlParams)
            }
            Expression::StaticMemberExpression(m)
                if m.property.name.as_str() == "searchParams"
                    && matches!(recv_kind(&m.object, states), Some(RecvKind::Url)) =>
            {
                Some(RecvKind::UrlParams)
            }
            Expression::Identifier(id) => states.get(id.name.as_str()).copied(),
            Expression::TSAsExpression(a) => recv_kind(&a.expression, states),
            Expression::TSNonNullExpression(n) => recv_kind(&n.expression, states),
            Expression::ParenthesizedExpression(p) => recv_kind(&p.expression, states),
            _ => None,
        }
    }

    struct Visitor<'a> {
        states: &'a HashMap<String, RecvKind>,
        allowed_statics: HashSet<u32>,
        out: Vec<(u32, &'static str, String, String)>,
    }

    impl Visitor<'_> {
        fn gate(&mut self, start: u32, code: &'static str, message: String, hint: &str) {
            self.out.push((start, code, message, hint.to_string()));
        }

        fn check_static_member(&mut self, e: &StaticMemberExpression<'_>) {
            let Expression::Identifier(root) = &e.object else { return };
            let prop = e.property.name.as_str();
            let gated = matches!((root.name.as_str(), prop), ("String", "raw" | "fromCharCode"))
                || matches!(
                    (root.name.as_str(), prop),
                    ("Number", "isSafeInteger" | "parseInt" | "parseFloat")
                );
            if gated && !self.allowed_statics.contains(&e.span.start) {
                let (message, hint) = if prop == "raw" {
                    (
                        "`String.raw` is only supported as a tagged template".to_string(),
                        "Use String.raw`...` instead of calling the function directly",
                    )
                } else {
                    (
                        format!("`{}.{prop}` must be called directly", root.name),
                        "Assigning the builtin function itself is not supported",
                    )
                };
                self.gate(e.property.span.start, "mx-js-syntax", message, hint);
            }
        }

        fn check_member(&mut self, object: &Expression<'_>, prop: &str, start: u32) {
            let Some(kind) = recv_kind(object, self.states) else { return };
            match kind {
                RecvKind::Url => {
                    if !URL_PROPERTIES.contains(&prop)
                        && !supported_methods(RecvKind::Url).contains(&prop)
                    {
                        self.gate(
                            start,
                            "mx-js-member",
                            format!("URL member `.{prop}` is not implemented"),
                            "Use href/protocol/host/pathname/search/hash/searchParams or `.toString()`",
                        );
                    }
                }
                RecvKind::UrlParams => {
                    if !URL_PARAMS_PROPERTIES.contains(&prop)
                        && !supported_methods(RecvKind::UrlParams).contains(&prop)
                    {
                        self.gate(
                            start,
                            "mx-js-member",
                            format!("URLSearchParams member `.{prop}` is not implemented"),
                            "Use append/delete/get/getAll/has/set/sort/keys/values/entries/forEach/size/toString",
                        );
                    }
                }
                _ => {}
            }
        }
    }

    impl<'a> Visit<'a> for Visitor<'a> {
        fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
            if let Expression::Identifier(id) = &e.callee {
                match id.name.as_str() {
                    "URL" => {
                        let spread =
                            e.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_)));
                        if spread || e.arguments.is_empty() || e.arguments.len() > 2 {
                            self.gate(
                                e.span.start,
                                "mx-js-syntax",
                                "`new URL(...)` accepts one or two arguments".to_string(),
                                "Pass the input string and, optionally, a base URL",
                            );
                        }
                    }
                    "URLSearchParams" => {
                        let spread =
                            e.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_)));
                        if spread || e.arguments.len() > 1 {
                            self.gate(
                                e.span.start,
                                "mx-js-syntax",
                                "`new URLSearchParams(...)` accepts zero or one argument"
                                    .to_string(),
                                "Pass a query string, array of pairs, or object",
                            );
                        }
                    }
                    _ => {}
                }
            }
            oxc_ast_visit::walk::walk_new_expression(self, e);
        }

        fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
            if let Expression::StaticMemberExpression(m) = &e.callee {
                if let Expression::Identifier(root) = &m.object {
                    let prop = m.property.name.as_str();
                    let supported = matches!(
                        (root.name.as_str(), prop),
                        ("String", "fromCharCode")
                            | ("Number", "isSafeInteger" | "parseInt" | "parseFloat")
                    );
                    if supported {
                        self.allowed_statics.insert(m.span.start);
                    }
                }
            }
            oxc_ast_visit::walk::walk_call_expression(self, e);
        }

        fn visit_tagged_template_expression(&mut self, e: &TaggedTemplateExpression<'a>) {
            if let Expression::StaticMemberExpression(m) = &e.tag {
                if matches!(&m.object, Expression::Identifier(root) if root.name.as_str() == "String")
                    && m.property.name.as_str() == "raw"
                {
                    self.allowed_statics.insert(m.span.start);
                }
            }
            oxc_ast_visit::walk::walk_tagged_template_expression(self, e);
        }

        fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
            self.check_static_member(e);
            self.check_member(&e.object, e.property.name.as_str(), e.property.span.start);
            oxc_ast_visit::walk::walk_static_member_expression(self, e);
        }

        fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
            if let Expression::StringLiteral(prop) = &e.expression {
                self.check_member(&e.object, prop.value.as_str(), e.span.start);
            }
            oxc_ast_visit::walk::walk_computed_member_expression(self, e);
        }

        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
            let target = match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => {
                    Some((&m.object, m.property.name.as_str(), m.property.span.start))
                }
                AssignmentTarget::ComputedMemberExpression(m) => match &m.expression {
                    Expression::StringLiteral(prop) => {
                        Some((&m.object, prop.value.as_str(), m.span.start))
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some((object, prop, start)) = target {
                let kind = recv_kind(object, self.states);
                if matches!(kind, Some(RecvKind::Url | RecvKind::UrlParams))
                    && (URL_PROPERTIES.contains(&prop)
                        || URL_PARAMS_PROPERTIES.contains(&prop)
                        || supported_methods(RecvKind::Url).contains(&prop)
                        || supported_methods(RecvKind::UrlParams).contains(&prop))
                {
                    self.gate(
                        start,
                        "mx-js-syntax",
                        format!("URL member `.{prop}` is read-only in the native subset"),
                        "Build a new URL/URLSearchParams value instead of assigning to its fields",
                    );
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, a);
        }
    }

    let states = collect_state_kinds(program, content);
    let mut visitor = Visitor { states: &states, allowed_statics: HashSet::new(), out: Vec::new() };
    visitor.visit_program(program);
    let mut out = Vec::new();
    for (start, code, message, hint) in visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        out.push(LintError {
            severity: "error".into(),
            code: code.into(),
            message,
            suggestion: Some(hint),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// `mx-js-method`: method calls on provably-typed receivers where the
/// runtime type has no such method. Anything unprovable stays quiet;
/// anything supported stays quiet; the rest names the exact method.
fn check_js_method_calls(
    program: &Program,
    content: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    /// Function-valued fields of one object-literal binding. `unknown`
    /// marks computed keys or spreads that could add any callable name, so
    /// the checker cannot prove a call is impossible.
    #[derive(Default)]
    struct ObjectFields {
        functions: HashSet<String>,
        unknown: bool,
    }

    fn property_name(key: &PropertyKey<'_>) -> Option<String> {
        match key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
            PropertyKey::StringLiteral(s) => Some(s.value.to_string()),
            PropertyKey::NumericLiteral(n) => n.raw.as_ref().map(|raw| raw.as_str().to_string()),
            _ => None,
        }
    }

    /// Object-literal bindings whose stored functions `obj.f()` may call.
    /// Nested objects are separate receivers, resolved by their own names.
    struct FieldCollector<'s> {
        scoping: &'s oxc_semantic::Scoping,
        function_symbols: &'s HashSet<SymbolId>,
        out: HashMap<String, ObjectFields>,
    }

    impl FieldCollector<'_> {
        fn field_is_function(&self, property: &ObjectProperty<'_>) -> bool {
            if property.method {
                return true;
            }
            match unwrap_ts_expr(&property.value) {
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
                Expression::Identifier(id) => id
                    .reference_id
                    .get()
                    .and_then(|reference| self.scoping.get_reference(reference).symbol_id())
                    .is_some_and(|symbol| self.function_symbols.contains(&symbol)),
                _ => false,
            }
        }

        fn collect(&mut self, object: &ObjectExpression<'_>, depth: usize) -> ObjectFields {
            let mut fields = ObjectFields::default();
            if depth > 8 {
                fields.unknown = true;
                return fields;
            }
            for property in &object.properties {
                match property {
                    ObjectPropertyKind::SpreadProperty(spread) => {
                        let Expression::Identifier(source) = unwrap_ts_expr(&spread.argument)
                        else {
                            fields.unknown = true;
                            continue;
                        };
                        match self.out.get(source.name.as_str()) {
                            Some(known) => {
                                fields.functions.extend(known.functions.iter().cloned());
                                fields.unknown |= known.unknown;
                            }
                            None => fields.unknown = true,
                        }
                    }
                    ObjectPropertyKind::ObjectProperty(p) => {
                        let Some(name) = property_name(&p.key) else {
                            if self.field_is_function(p) {
                                fields.unknown = true;
                            }
                            continue;
                        };
                        if self.field_is_function(p) {
                            fields.functions.insert(name);
                        }
                    }
                }
            }
            fields
        }
    }

    impl<'a> Visit<'a> for FieldCollector<'_> {
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
                if let Expression::ObjectExpression(object) = unwrap_ts_expr(init) {
                    let fields = self.collect(object, 0);
                    self.out.insert(id.name.to_string(), fields);
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
    }

    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut functions = FunctionSymbolCollector { out: HashSet::new(), shapes: HashMap::new() };
    functions.visit_program(program);
    let mut field_collector =
        FieldCollector { scoping, function_symbols: &functions.out, out: HashMap::new() };
    field_collector.visit_program(program);
    let object_fields = field_collector.out;

    fn recv_of<'a>(
        expr: &'a Expression<'a>,
        states: &HashMap<String, RecvKind>,
    ) -> Option<RecvKind> {
        match expr {
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Some(RecvKind::Str),
            Expression::ArrayExpression(_) => Some(RecvKind::Arr),
            Expression::ObjectExpression(_) => Some(RecvKind::Obj),
            Expression::NumericLiteral(_) | Expression::BigIntLiteral(_) => Some(RecvKind::Num),
            Expression::BooleanLiteral(_) => Some(RecvKind::Bool),
            Expression::NewExpression(n) if matches!(&n.callee, Expression::Identifier(id) if id.name.as_str() == "Date") => {
                Some(RecvKind::Date)
            }
            Expression::NewExpression(n) if matches!(&n.callee, Expression::Identifier(id) if id.name.as_str() == "URL") => {
                Some(RecvKind::Url)
            }
            Expression::NewExpression(n) if matches!(&n.callee, Expression::Identifier(id) if id.name.as_str() == "URLSearchParams") => {
                Some(RecvKind::UrlParams)
            }
            Expression::StaticMemberExpression(m)
                if m.property.name.as_str() == "searchParams"
                    && matches!(recv_of(&m.object, states), Some(RecvKind::Url)) =>
            {
                Some(RecvKind::UrlParams)
            }
            Expression::Identifier(id) => states.get(id.name.as_str()).copied(),
            Expression::TSAsExpression(a) => recv_of(&a.expression, states),
            Expression::TSNonNullExpression(n) => recv_of(&n.expression, states),
            Expression::ParenthesizedExpression(p) => recv_of(&p.expression, states),
            _ => None,
        }
    }
    /// Method-call shapes the native runtime cannot express. Extra
    /// arguments JS ignores are left alone when the lowering drops them;
    /// missing arguments change the call into a compile error, so they are
    /// rejected here with an actionable message.
    fn arity_issue(kind: RecvKind, method: &str, argc: usize) -> Option<(String, String)> {
        let (message, hint) = match (kind, method) {
            (RecvKind::Arr, "findLast" | "findLastIndex" | "reduceRight") if argc == 0 => (
                format!("`.{method}()` requires a callback"),
                "Pass a callback as the first argument",
            ),
            (RecvKind::Arr, "with") if argc != 2 => (
                "`.with()` requires an index and a value".to_string(),
                "Call `arr.with(index, value)`",
            ),
            (RecvKind::UrlParams, "append" | "set") if argc != 2 => (
                format!("`.{method}()` requires a name and a value"),
                "Pass both the parameter name and value",
            ),
            (RecvKind::UrlParams, "delete" | "has") if argc == 0 || argc > 2 => (
                format!("`.{method}()` accepts a name and an optional value"),
                "Pass the parameter name and, optionally, its value",
            ),
            (RecvKind::UrlParams, "get" | "getAll") if argc != 1 => (
                format!("`.{method}()` requires a parameter name"),
                "Pass exactly one parameter name",
            ),
            (RecvKind::UrlParams, "sort" | "keys" | "values" | "entries" | "toString")
                if argc != 0 =>
            {
                (format!("`.{method}()` takes no arguments"), "Remove the extra arguments")
            }
            (RecvKind::UrlParams, "forEach") if argc != 1 => {
                ("`.forEach()` requires a callback".to_string(), "Pass exactly one callback")
            }
            (RecvKind::Url, "toString") if argc != 0 => {
                ("`.toString()` takes no arguments".to_string(), "Remove the extra arguments")
            }
            _ => return None,
        };
        Some((message.to_string(), hint.to_string()))
    }
    struct Visitor<'a> {
        states: &'a HashMap<String, RecvKind>,
        /// Function-valued fields per object binding, so stored callables
        /// are not mistaken for unimplemented runtime methods.
        object_fields: &'a HashMap<String, ObjectFields>,
        /// Spans of `.map` calls that are direct JSX children (list
        /// position): the only place list rendering lowers them.
        list_maps: HashSet<u32>,
        out: Vec<(u32, u32, String, String, &'static str)>,
    }
    /// Root binding of a receiver expression (`obj` in `obj.a.b()`), for
    /// looking up object-literal function fields.
    fn root_identifier<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
        match unwrap_ts_expr(expr) {
            Expression::Identifier(id) => Some(id.name.as_str()),
            Expression::StaticMemberExpression(m) => root_identifier(&m.object),
            Expression::ComputedMemberExpression(m) => root_identifier(&m.object),
            _ => None,
        }
    }
    /// `arr.map(item => <jsx/>)` directly inside JSX children lowers
    /// through the list machinery (see the walker's `try_list_from_map`),
    /// so it is exempt — but only there. The same call anywhere else
    /// (attributes, logic, conditions) breaks and still errors.
    fn is_list_map_call(call: &CallExpression) -> bool {
        let Some(me) = call.callee.as_member_expression() else { return false };
        let MemberExpression::StaticMemberExpression(s) = me else { return false };
        if s.property.name.as_str() != "map" {
            return false;
        }
        let Some(arg) = call.arguments.first().and_then(|a| a.as_expression()) else {
            return false;
        };
        let Expression::ArrowFunctionExpression(arrow) = arg else { return false };
        let Some(body) = arrow.body.as_expression() else { return false };
        // Mirror try_jsx_from_expr: JSX, fragments, parenthesized.
        let mut cur = body;
        loop {
            match cur {
                Expression::JSXElement(_) | Expression::JSXFragment(_) => return true,
                Expression::ParenthesizedExpression(p) => cur = &p.expression,
                _ => return false,
            }
        }
    }
    impl<'a> Visitor<'a> {
        /// Record direct-child list calls before descending: the walker
        /// only list-lowers `.map` in exactly this position.
        fn note_list_children(&mut self, children: &[JSXChild<'a>]) {
            for child in children {
                if let JSXChild::ExpressionContainer(c) = child {
                    if let Some(Expression::CallExpression(call)) = c.expression.as_expression() {
                        if is_list_map_call(call) {
                            self.list_maps.insert(call.span.start);
                        }
                    }
                }
            }
        }
    }
    impl<'a> Visit<'a> for Visitor<'a> {
        fn visit_jsx_element(&mut self, e: &JSXElement<'a>) {
            self.note_list_children(&e.children);
            oxc_ast_visit::walk::walk_jsx_element(self, e);
        }
        fn visit_jsx_fragment(&mut self, e: &JSXFragment<'a>) {
            self.note_list_children(&e.children);
            oxc_ast_visit::walk::walk_jsx_fragment(self, e);
        }
        fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
            if self.list_maps.contains(&e.span.start) {
                // List rendering: walk the template for nested violations
                // but never flag the `.map` itself.
                if let Some(me) = e.callee.as_member_expression() {
                    match me {
                        MemberExpression::StaticMemberExpression(s) => {
                            self.visit_expression(&s.object);
                        }
                        MemberExpression::ComputedMemberExpression(c) => {
                            self.visit_expression(&c.object);
                        }
                        MemberExpression::PrivateFieldExpression(_) => {}
                    }
                }
                for arg in &e.arguments {
                    self.visit_argument(arg);
                }
                return;
            }
            if let Some(me) = e.callee.as_member_expression() {
                let (root, prop) = match me {
                    MemberExpression::StaticMemberExpression(s) => (
                        recv_of(&s.object, self.states),
                        Some(s.property.name.as_str().to_string()),
                    ),
                    MemberExpression::ComputedMemberExpression(c) => (
                        recv_of(&c.object, self.states),
                        match &c.expression {
                            Expression::StringLiteral(s) => Some(s.value.to_string()),
                            _ => None,
                        },
                    ),
                    MemberExpression::PrivateFieldExpression(_) => (None, None),
                };
                if let (Some(kind), Some(method)) = (root, prop) {
                    let jsx_map_outside_list = method == "map"
                        && is_list_map_call(e)
                        && !self.list_maps.contains(&e.span.start);
                    let object_field_call = kind == RecvKind::Obj
                        && match me {
                            MemberExpression::StaticMemberExpression(s) => {
                                root_identifier(&s.object)
                            }
                            MemberExpression::ComputedMemberExpression(c) => {
                                root_identifier(&c.object)
                            }
                            MemberExpression::PrivateFieldExpression(_) => None,
                        }
                        .and_then(|name| self.object_fields.get(name))
                        .is_some_and(|fields| fields.unknown || fields.functions.contains(&method));
                    let supported = supported_methods(kind).contains(&method.as_str());
                    if jsx_map_outside_list || (!supported && !object_field_call) {
                        self.out.push((
                            me.span().start,
                            me.span().end,
                            format!(
                                "Method `.{method}()` is not implemented for {}",
                                recv_kind_name(kind)
                            ),
                            "Check the runtime type docs for supported methods, or use a `.cpp` helper"
                                .to_string(),
                            "mx-js-method",
                        ));
                    } else if let Some((message, hint)) =
                        arity_issue(kind, &method, e.arguments.len())
                    {
                        self.out.push((
                            me.span().start,
                            me.span().end,
                            message,
                            hint,
                            "mx-js-syntax",
                        ));
                    }
                }
            }
            oxc_ast_visit::walk::walk_call_expression(self, e);
        }
        fn visit_chain_expression(&mut self, e: &ChainExpression<'a>) {
            if let ChainElement::CallExpression(call) = &e.expression {
                if let Some(me) = call.callee.as_member_expression() {
                    let root = match me {
                        MemberExpression::StaticMemberExpression(s) => {
                            recv_of(&s.object, self.states)
                        }
                        MemberExpression::ComputedMemberExpression(c) => {
                            recv_of(&c.object, self.states)
                        }
                        MemberExpression::PrivateFieldExpression(_) => None,
                    };
                    if let (Some(kind), Some(method)) = (root, member_prop_label(me)) {
                        if !supported_methods(kind).contains(&method.as_str()) {
                            self.out.push((
                                me.span().start,
                                me.span().end,
                                format!(
                                    "Method `.{method}()` is not implemented for {}",
                                    recv_kind_name(kind)
                                ),
                                "Check the runtime type docs for supported methods, or use a `.cpp` helper"
                                    .to_string(),
                                "mx-js-method",
                            ));
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_chain_expression(self, e);
        }
    }
    let states = collect_state_kinds(program, content);
    let mut visitor = Visitor {
        states: &states,
        object_fields: &object_fields,
        list_maps: HashSet::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    let mut out = Vec::new();
    for (start, _end, message, suggestion, code) in &visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, *start);
        let suggestion = if message.contains("`.length()`") {
            "Did you mean the `length` property (no call)?".to_string()
        } else {
            suggestion.clone()
        };
        out.push(LintError {
            severity: "error".into(),
            code: code.to_string(),
            message: message.clone(),
            suggestion: Some(suggestion),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// Members a `Window` handle lowers natively (mirrors
/// `window_handle_expr` / `emit_window_method` in the translator):
/// methods plus the `title` / `closed` properties.
const WINDOW_MEMBERS: &[&str] = &[
    "navigate",
    "close",
    "show",
    "hide",
    "maximize",
    "unmaximize",
    "minimize",
    "restore",
    "focus",
    "setFullScreen",
    "isMaximized",
    "isMinimized",
    "isFocused",
    "isFullScreen",
    "isVisible",
    "on",
    "title",
    "closed",
];

/// `Window` annotations mark helper params and typed locals as handles.
fn is_window_type(ty: &TSType<'_>) -> bool {
    matches!(
        ty,
        TSType::TSTypeReference(r)
            if matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name.as_str() == "Window")
    )
}

/// Initializers that produce a window handle: `useWindow(...)` and
/// `new Window(...)`.
fn is_window_init(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::CallExpression(call) => {
            matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "useWindow")
        }
        Expression::NewExpression(new) => {
            !new.arguments.is_empty()
                && matches!(&new.callee, Expression::Identifier(id) if id.name.as_str() == "Window")
        }
        Expression::TSAsExpression(a) => is_window_init(&a.expression),
        Expression::TSSatisfiesExpression(s) => is_window_init(&s.expression),
        Expression::TSNonNullExpression(n) => is_window_init(&n.expression),
        Expression::ParenthesizedExpression(p) => is_window_init(&p.expression),
        _ => false,
    }
}

/// `mx-window-member`: Window handles are `WID` ints with a closed set of
/// natively lowered members. Anything else used to emit raw C++ on the
/// integer (`win.focus()` → `w.focus()`), failing only at the C++ compile
/// with a type error far from the source. Flag the member here instead.
struct WindowHandleCollector<'s> {
    scoping: &'s Scoping,
    handles: HashSet<SymbolId>,
}

impl WindowHandleCollector<'_> {
    /// Resolve an assignment target through the semantic graph so a late
    /// handle marks the declared binding, not every same-named variable.
    fn mark_reference(&mut self, id: &IdentifierReference<'_>) {
        let Some(reference_id) = id.reference_id.get() else { return };
        if let Some(symbol) = self.scoping.get_reference(reference_id).symbol_id() {
            self.handles.insert(symbol);
        }
    }
}

impl<'a> Visit<'a> for WindowHandleCollector<'_> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &d.id {
            let typed =
                d.type_annotation.as_ref().is_some_and(|a| is_window_type(&a.type_annotation));
            let initialized = d.init.as_ref().is_some_and(is_window_init);
            if typed || initialized {
                // Symbol IDs let the member visitor ignore shadowed
                // non-handles with the same name.
                if let Some(symbol) = id.symbol_id.get() {
                    self.handles.insert(symbol);
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &p.pattern {
            let typed =
                p.type_annotation.as_ref().is_some_and(|a| is_window_type(&a.type_annotation));
            if typed {
                if let Some(symbol) = id.symbol_id.get() {
                    self.handles.insert(symbol);
                }
            }
        }
        oxc_ast_visit::walk::walk_formal_parameter(self, p);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        // `let win; ... win = new Window(...)` carries a handle from the
        // assignment onward. Marking the declared symbol keeps the member
        // check correct under shadowing and across nested handlers.
        if a.operator == AssignmentOperator::Assign && is_window_init(&a.right) {
            if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
                self.mark_reference(id);
            }
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, a);
    }
}

struct WindowMemberVisitor<'s> {
    scoping: &'s Scoping,
    handles: &'s HashSet<SymbolId>,
    out: Vec<(u32, Option<String>)>,
}

impl WindowMemberVisitor<'_> {
    fn is_handle(&self, expr: &Expression<'_>) -> bool {
        match expr {
            Expression::Identifier(id) => {
                let Some(reference_id) = id.reference_id.get() else { return false };
                self.scoping
                    .get_reference(reference_id)
                    .symbol_id()
                    .is_some_and(|symbol| self.handles.contains(&symbol))
            }
            Expression::CallExpression(call) => matches!(
                &call.callee,
                Expression::Identifier(id) if id.name.as_str() == "useWindow"
            ),
            Expression::NewExpression(new) => matches!(
                &new.callee,
                Expression::Identifier(id) if id.name.as_str() == "Window"
            ),
            Expression::TSAsExpression(a) => self.is_handle(&a.expression),
            Expression::TSSatisfiesExpression(s) => self.is_handle(&s.expression),
            Expression::TSNonNullExpression(n) => self.is_handle(&n.expression),
            Expression::ParenthesizedExpression(p) => self.is_handle(&p.expression),
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for WindowMemberVisitor<'_> {
    fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
        if self.is_handle(&e.object) {
            let prop = e.property.name.as_str();
            if !WINDOW_MEMBERS.contains(&prop) {
                self.out.push((e.property.span.start, Some(prop.to_string())));
            }
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, e);
    }

    fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
        if self.is_handle(&e.object) {
            self.out.push((e.span.start, None));
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, e);
    }
}

fn check_window_members(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut collector = WindowHandleCollector { scoping, handles: HashSet::new() };
    collector.visit_program(program);

    let mut visitor = WindowMemberVisitor { scoping, handles: &collector.handles, out: Vec::new() };
    visitor.visit_program(program);
    let mut out = Vec::new();
    for (start, prop) in visitor.out {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        let (message, suggestion) = prop.map_or_else(
            || (
                "Computed member access on a Window handle has no native lowering".to_string(),
                "Use a static member (`.title`, `.closed`) instead".to_string(),
            ),
            |prop| {
                (
                    format!("Unsupported Window member `.{prop}` — no native lowering"),
                    "Window handles support navigate(), close(), show(), hide(), on('close'), title, and closed"
                        .to_string(),
                )
            },
        );
        out.push(LintError {
            severity: "error".into(),
            code: "mx-window-member".into(),
            message,
            suggestion: Some(suggestion),
            file_path: file_path.into(),
            line,
            col,
        });
    }
    out
}

/// State bindings pinned to receiver kinds, collected check-locally:
/// `const [v, setV] = morphState("ada")`, single-element patterns and
/// nested positions all count. The IR walker's `state_vars` only covers
/// top-level pairs (codegen relies on that shape), so the checker reads
/// call sites itself instead of widening walker output.
fn collect_state_kinds(program: &Program, content: &str) -> HashMap<String, RecvKind> {
    fn span_text<'s>(content: &'s str, start: u32, end: u32) -> &'s str {
        content.get(start as usize..end as usize).unwrap_or("")
    }
    fn first_binding_ident(pat: &BindingPattern) -> Option<String> {
        match pat {
            BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
            BindingPattern::ArrayPattern(a) => {
                for e in a.elements.iter().flatten() {
                    if let Some(name) = first_binding_ident(e) {
                        return Some(name);
                    }
                }
                None
            }
            _ => None,
        }
    }
    struct Collector<'s> {
        content: &'s str,
        out: HashMap<String, RecvKind>,
        /// `const alias = dateBinding` pairs, resolved after the walk so
        /// declaration order does not matter.
        aliases: Vec<(String, String)>,
    }
    impl<'a> Visit<'a> for Collector<'_> {
        fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
            if let (BindingPattern::BindingIdentifier(id), Some(ann)) =
                (&p.pattern, &p.type_annotation)
            {
                if span_text(self.content, ann.span().start, ann.span().end)
                    .trim()
                    .trim_start_matches(':')
                    .trim()
                    == "Date"
                {
                    self.out.insert(id.name.to_string(), RecvKind::Date);
                }
            }
            oxc_ast_visit::walk::walk_formal_parameter(self, p);
        }
        fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
            if let Some(Expression::CallExpression(call)) = &d.init {
                if let Expression::Identifier(id) = &call.callee {
                    let name = id.name.as_str();
                    if name == "morphState" || name == "morphShared" {
                        let type_arg = call
                            .type_arguments
                            .as_ref()
                            .and_then(|t| t.params.first())
                            .map(|p| span_text(self.content, p.span().start, p.span().end));
                        let init = call
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .map(|e| span_text(self.content, e.span().start, e.span().end))
                            .unwrap_or("");
                        if let (Some(getter), Some(kind)) =
                            (first_binding_ident(&d.id), sniff_state_kind(type_arg, init))
                        {
                            self.out.insert(getter, kind);
                        }
                    }
                }
            }
            // Plain literals used as locals: `const xs = [1, 2, 3]`
            // makes `xs.sort()` provably an array method. Keep the
            // morphState-derived kind when both apply.
            if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
                let text = span_text(self.content, init.span().start, init.span().end);
                let annotation = d.type_annotation.as_ref().map(|a| {
                    span_text(self.content, a.span().start, a.span().end)
                        .trim()
                        .trim_start_matches(':')
                        .trim()
                });
                let annotated = match annotation {
                    Some("Date") => Some(RecvKind::Date),
                    Some("URL") => Some(RecvKind::Url),
                    Some("URLSearchParams") => Some(RecvKind::UrlParams),
                    _ => None,
                };
                let initialized = match init {
                    Expression::NewExpression(n) => match &n.callee {
                        Expression::Identifier(callee) if callee.name.as_str() == "URL" => {
                            Some(RecvKind::Url)
                        }
                        Expression::Identifier(callee)
                            if callee.name.as_str() == "URLSearchParams" =>
                        {
                            Some(RecvKind::UrlParams)
                        }
                        _ => None,
                    },
                    Expression::StaticMemberExpression(m)
                        if m.property.name.as_str() == "searchParams" =>
                    {
                        Some(RecvKind::UrlParams)
                    }
                    _ => None,
                };
                let kind = annotated.or(initialized).or_else(|| sniff_state_kind(None, text));
                if let Some(kind) = kind {
                    self.out.entry(id.name.to_string()).or_insert(kind);
                }
                if let Expression::Identifier(src) = init {
                    self.aliases.push((id.name.to_string(), src.name.to_string()));
                }
            }
            oxc_ast_visit::walk::walk_variable_declarator(self, d);
        }
    }
    let mut collector = Collector { content, out: HashMap::new(), aliases: Vec::new() };
    collector.visit_program(program);
    // `const copy = stamp` where `stamp` is provably a Date keeps the
    // native receiver kind, so unsupported methods still report
    // `mx-js-method` instead of slipping through to the C++ compiler.
    loop {
        let mut changed = false;
        for (dst, src) in &collector.aliases {
            if let Some(kind) = collector.out.get(src).copied() {
                if collector.out.get(dst) != Some(&kind) {
                    collector.out.insert(dst.clone(), kind);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    collector.out
}

/// `mx-js-global`: browser-only globals with no native counterpart.
/// Resolved from real scope references (not substring matching), so string
/// contents, comments, JSX text and user properties (`x.document`) stay
/// quiet while every syntactic use (`(document).title`, newlines between
/// object and member) is caught at its exact span.
fn check_js_globals(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let skip = collect_skip_spans(program);
    let mut out = Vec::new();
    let mut names: Vec<(&str, Vec<Span>)> = Vec::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        if !UNSUPPORTED_GLOBALS.contains(&atom.as_str()) {
            continue;
        }
        let mut spans = Vec::new();
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            spans.push(semantic.nodes().get_node(node_id).span());
        }
        names.push((atom, spans));
    }
    names.sort_by(|a, b| a.0.cmp(b.0));
    for (name, spans) in names {
        for span in spans {
            if skip.intrinsics.contains(&span.start) || skip.tags.contains(&span.start) {
                continue;
            }
            if skip.type_ranges.iter().any(|(s, e)| span.start >= *s && span.end <= *e) {
                continue;
            }
            let (line, col) = offset_to_line_col_fast(offsets, span.start);
            out.push(LintError {
                severity: "error".into(),
                code: "mx-js-global".into(),
                message: format!("`{name}` is not available in native runtime"),
                suggestion: Some(format!("Use Morph state / C++ instead of browser `{name}`")),
                file_path: file_path.into(),
                line,
                col,
            });
        }
    }
    out
}

/// A native namespace global with a fixed, method-only surface.
struct NamespaceSpec {
    name: &'static str,
    methods: &'static [(&'static str, usize)],
    method_list: &'static str,
    /// Methods whose single argument must be an object literal with exactly
    /// these option keys, mapped to the accepted key list.
    option_keys: &'static [(&'static str, &'static [&'static str])],
}

impl NamespaceSpec {
    fn arity(&self, method: &str) -> Option<usize> {
        self.methods.iter().find(|(name, _)| *name == method).map(|(_, arity)| *arity)
    }

    fn options(&self, method: &str) -> Option<&'static [&'static str]> {
        self.option_keys.iter().find(|(name, _)| *name == method).map(|(_, keys)| *keys)
    }
}

const STORAGE_METHODS: &[(&str, usize)] =
    &[("getItem", 1), ("setItem", 2), ("removeItem", 1), ("clear", 0), ("key", 1), ("length", 0)];

const STORAGE_NAMESPACE: NamespaceSpec = NamespaceSpec {
    name: "morphStorage",
    methods: STORAGE_METHODS,
    method_list: "getItem, setItem, removeItem, clear, key, or length()",
    option_keys: &[],
};

const CLIPBOARD_METHODS: &[(&str, usize)] =
    &[("readText", 0), ("writeText", 1), ("readHtml", 0), ("writeHtml", 1), ("hasHtml", 0)];

const CLIPBOARD_NAMESPACE: NamespaceSpec = NamespaceSpec {
    name: "morphClipboard",
    methods: CLIPBOARD_METHODS,
    method_list: "readText, writeText, readHtml, writeHtml, or hasHtml",
    option_keys: &[],
};

const DIALOG_METHODS: &[(&str, usize)] = &[
    ("isAvailable", 0),
    ("showOpen", 1),
    ("showSave", 1),
    ("showMessage", 1),
    ("showConfirm", 1),
    ("showPrompt", 1),
];

const DIALOG_OPEN_KEYS: &[&str] = &["title", "filter"];
const DIALOG_SAVE_KEYS: &[&str] = &["title", "defaultName"];
const DIALOG_MESSAGE_KEYS: &[&str] = &["title", "message"];
const DIALOG_PROMPT_KEYS: &[&str] = &["title", "message", "defaultValue"];

const DIALOG_NAMESPACE: NamespaceSpec = NamespaceSpec {
    name: "morphDialog",
    methods: DIALOG_METHODS,
    method_list: "isAvailable(), showOpen(), showSave(), showMessage(), showConfirm(), or \
                  showPrompt()",
    option_keys: &[
        ("showOpen", DIALOG_OPEN_KEYS),
        ("showSave", DIALOG_SAVE_KEYS),
        ("showMessage", DIALOG_MESSAGE_KEYS),
        ("showConfirm", DIALOG_MESSAGE_KEYS),
        ("showPrompt", DIALOG_PROMPT_KEYS),
    ],
};

const CRYPTO_METHODS: &[(&str, usize)] = &[("randomUUID", 0)];

const CRYPTO_NAMESPACE: NamespaceSpec = NamespaceSpec {
    name: "crypto",
    methods: CRYPTO_METHODS,
    method_list: "randomUUID()",
    option_keys: &[],
};

fn namespace_object_literal<'a, 'b>(
    argument: &'b Argument<'a>,
) -> Option<&'b ObjectExpression<'a>> {
    fn strip<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b ObjectExpression<'a>> {
        match expr {
            Expression::ObjectExpression(object) => Some(object),
            Expression::ParenthesizedExpression(p) => strip(&p.expression),
            Expression::TSAsExpression(a) => strip(&a.expression),
            Expression::TSSatisfiesExpression(s) => strip(&s.expression),
            Expression::TSNonNullExpression(n) => strip(&n.expression),
            Expression::TSTypeAssertion(t) => strip(&t.expression),
            Expression::TSInstantiationExpression(i) => strip(&i.expression),
            _ => None,
        }
    }
    match argument {
        Argument::ObjectExpression(object) => Some(object),
        Argument::ParenthesizedExpression(p) => strip(&p.expression),
        Argument::TSAsExpression(a) => strip(&a.expression),
        Argument::TSSatisfiesExpression(s) => strip(&s.expression),
        Argument::TSNonNullExpression(n) => strip(&n.expression),
        Argument::TSTypeAssertion(t) => strip(&t.expression),
        Argument::TSInstantiationExpression(i) => strip(&i.expression),
        _ => None,
    }
}

fn namespace_property_key(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::Identifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(string) => Some(string.value.to_string()),
        _ => None,
    }
}

fn option_key_list(keys: &[&str]) -> String {
    keys.iter().map(|key| format!("`{key}`")).collect::<Vec<_>>().join(", ")
}

struct NamespaceUsageVisitor<'s> {
    spec: &'s NamespaceSpec,
    roots: &'s HashSet<u32>,
    consumed: HashSet<u32>,
    out: Vec<(u32, String, String, &'static str)>,
}

impl NamespaceUsageVisitor<'_> {
    fn namespace_root(&self, expr: &Expression<'_>) -> Option<u32> {
        if let Expression::Identifier(id) = expr {
            if id.name.as_str() == self.spec.name && self.roots.contains(&id.span.start) {
                return Some(id.span.start);
            }
        }
        None
    }

    fn reject(
        &mut self,
        span: Span,
        message: impl Into<String>,
        hint: impl Into<String>,
        code: &'static str,
    ) {
        self.out.push((span.start, message.into(), hint.into(), code));
    }

    fn validate_call(&mut self, member: &StaticMemberExpression<'_>, call: &CallExpression<'_>) {
        let Some(root) = self.namespace_root(&member.object) else {
            return;
        };
        self.consumed.insert(root);
        let method = member.property.name.as_str();
        let Some(expected) = self.spec.arity(method) else {
            self.reject(
                member.span,
                format!("`{}.{method}` is not supported", self.spec.name),
                format!("Use {}", self.spec.method_list),
                "mx-js-member",
            );
            return;
        };
        if call.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_))) {
            self.reject(
                call.span,
                format!("`{}.{method}(...)` does not accept spread arguments", self.spec.name),
                "Pass the arguments explicitly",
                "mx-js-syntax",
            );
            return;
        }
        if call.arguments.len() != expected {
            let plural = if expected == 1 { "argument" } else { "arguments" };
            self.reject(
                call.span,
                format!("`{}.{method}()` takes exactly {expected} {plural}", self.spec.name),
                format!("Pass exactly {expected} {plural}"),
                "mx-js-syntax",
            );
            return;
        }
        if let Some(keys) = self.spec.options(method) {
            if let Some(argument) = call.arguments.first() {
                let Some(options) = namespace_object_literal(argument) else {
                    self.reject(
                        argument.span(),
                        format!(
                            "`{}.{method}()` expects an options object literal",
                            self.spec.name
                        ),
                        format!("Pass an object with {}", option_key_list(keys)),
                        "mx-js-syntax",
                    );
                    return;
                };
                self.validate_options(method, options, keys);
            }
        }
    }

    fn validate_options(
        &mut self,
        method: &str,
        options: &ObjectExpression<'_>,
        keys: &'static [&'static str],
    ) {
        let mut seen = HashSet::new();
        for property in &options.properties {
            match property {
                ObjectPropertyKind::SpreadProperty(_) => {
                    self.reject(
                        options.span,
                        format!("`{}.{method}()` does not accept spread options", self.spec.name),
                        "Pass each option explicitly",
                        "mx-js-syntax",
                    );
                    return;
                }
                ObjectPropertyKind::ObjectProperty(p) => {
                    if p.method || p.kind != PropertyKind::Init {
                        self.reject(
                            p.span,
                            format!("`{}.{method}()` options are data properties", self.spec.name),
                            "Pass `key: value` options",
                            "mx-js-syntax",
                        );
                        return;
                    }
                    if p.computed {
                        self.reject(
                            p.key.span(),
                            format!(
                                "`{}.{method}()` does not accept computed option keys",
                                self.spec.name
                            ),
                            "Use a static option name",
                            "mx-js-member",
                        );
                        continue;
                    }
                    let Some(key) = namespace_property_key(&p.key) else {
                        self.reject(
                            p.key.span(),
                            format!(
                                "`{}.{method}()` does not accept computed option keys",
                                self.spec.name
                            ),
                            "Use a static option name",
                            "mx-js-member",
                        );
                        continue;
                    };
                    if !keys.contains(&key.as_str()) {
                        self.reject(
                            p.key.span(),
                            format!("`{key}` is not an option of `{}.{method}()`", self.spec.name),
                            format!("Use {}", option_key_list(keys)),
                            "mx-js-member",
                        );
                        continue;
                    }
                    if !seen.insert(key.clone()) {
                        self.reject(
                            p.key.span(),
                            format!("`{key}` is specified more than once"),
                            "Remove the duplicate option",
                            "mx-js-member",
                        );
                    }
                }
            }
        }
    }
}

impl<'a> Visit<'a> for NamespaceUsageVisitor<'_> {
    fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
        if e.operator == UnaryOperator::Typeof && self.spec.name == "crypto" {
            if let Expression::Identifier(id) = unwrap_ts_expr(&e.argument) {
                if id.name.as_str() == self.spec.name && self.roots.contains(&id.span.start) {
                    self.consumed.insert(id.span.start);
                    return;
                }
            }
        }
        oxc_ast_visit::walk::walk_unary_expression(self, e);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(m) = &e.callee {
            if self.namespace_root(&m.object).is_some() {
                self.validate_call(m, e);
                for arg in &e.arguments {
                    self.visit_argument(arg);
                }
                return;
            }
        }
        if let Expression::ComputedMemberExpression(m) = &e.callee {
            if let Some(root) = self.namespace_root(&m.object) {
                self.consumed.insert(root);
                self.reject(
                    m.span,
                    format!("`{}` does not support bracket access", self.spec.name),
                    format!("Call `{}` methods directly", self.spec.name),
                    "mx-js-member",
                );
                self.visit_expression(&m.expression);
                for arg in &e.arguments {
                    self.visit_argument(arg);
                }
                return;
            }
        }
        // Calling the result of a namespace method is not representable:
        // the results are plain values, not functions.
        if let Expression::CallExpression(inner) = &e.callee {
            if let Expression::StaticMemberExpression(m) = &inner.callee {
                if self.namespace_root(&m.object).is_some() {
                    self.reject(
                        e.span,
                        format!("the result of `{}` is not callable", self.spec.name),
                        "Read or pass the result instead",
                        "mx-js-syntax",
                    );
                }
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, e);
    }

    fn visit_static_member_expression(&mut self, e: &StaticMemberExpression<'a>) {
        if let Some(root) = self.namespace_root(&e.object) {
            self.consumed.insert(root);
            let prop = e.property.name.as_str();
            let message = if self.spec.arity(prop) == Some(0) {
                format!("`{}.{prop}` is a method, not a property", self.spec.name)
            } else if self.spec.arity(prop).is_some() {
                format!("`{}.{prop}` cannot be used as a value", self.spec.name)
            } else {
                format!("`{}.{prop}` is not supported", self.spec.name)
            };
            let hint = if self.spec.arity(prop) == Some(0) {
                format!("Call it: `{}.{prop}()`", self.spec.name)
            } else if self.spec.arity(prop).is_some() {
                "Call the method directly".to_string()
            } else {
                format!("Use {}", self.spec.method_list)
            };
            self.reject(e.span, message, hint, "mx-js-member");
            return;
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, e);
    }

    fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
        if let Some(root) = self.namespace_root(&e.object) {
            self.consumed.insert(root);
            self.reject(
                e.span,
                format!("`{}` does not support bracket access", self.spec.name),
                format!("Call `{}` methods directly", self.spec.name),
                "mx-js-member",
            );
            self.visit_expression(&e.expression);
            return;
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, e);
    }

    fn visit_new_expression(&mut self, e: &NewExpression<'a>) {
        if let Some(root) = self.namespace_root(&e.callee) {
            self.consumed.insert(root);
            self.reject(
                e.span,
                format!("`{}` is not a constructor", self.spec.name),
                "Call one of its methods instead",
                "mx-js-member",
            );
            for arg in &e.arguments {
                self.visit_argument(arg);
            }
            return;
        }
        if let Expression::CallExpression(inner) = &e.callee {
            if let Expression::StaticMemberExpression(m) = &inner.callee {
                if self.namespace_root(&m.object).is_some() {
                    self.reject(
                        e.span,
                        format!("the result of `{}` is not a constructor", self.spec.name),
                        "Call one of its methods directly",
                        "mx-js-syntax",
                    );
                }
            }
        }
        oxc_ast_visit::walk::walk_new_expression(self, e);
    }
}

/// Spans of local bindings imported as `spec.name` from the `'morph'`
/// runtime. Imported names are resolved references, so the namespace gate
/// cannot rely on `root_unresolved_references` alone.
struct MorphImportBindings<'a> {
    name: &'a str,
    spans: HashSet<u32>,
}

impl<'a> Visit<'a> for MorphImportBindings<'_> {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        if matches!(decl.import_kind, ImportOrExportKind::Type)
            || decl.source.value.as_str() != "morph"
        {
            return;
        }
        let Some(specifiers) = decl.specifiers.as_ref() else {
            return;
        };
        for specifier in specifiers {
            if let ImportDeclarationSpecifier::ImportSpecifier(spec) = specifier {
                if !matches!(spec.import_kind, ImportOrExportKind::Type)
                    && spec.imported.name().as_str() == self.name
                {
                    self.spans.insert(spec.local.span.start);
                }
            }
        }
    }
}

/// Native namespace gates: a namespace, not a value. Only direct calls to
/// the declared methods lower; property syntax, bracket access, unknown
/// members, wrong arity, and spreads are rejected here so the C++ compiler
/// never sees them.
fn check_namespace_usage(
    program: &Program,
    file_path: &str,
    offsets: &[usize],
    spec: &NamespaceSpec,
) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut roots = HashSet::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        if atom != spec.name {
            continue;
        }
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            roots.insert(semantic.nodes().get_node(node_id).span().start);
        }
    }
    let mut imported = MorphImportBindings { name: spec.name, spans: HashSet::new() };
    imported.visit_program(program);
    if !imported.spans.is_empty() {
        for symbol_id in scoping.symbol_ids() {
            if !imported.spans.contains(&scoping.symbol_span(symbol_id).start) {
                continue;
            }
            for &reference_id in scoping.get_resolved_reference_ids(symbol_id) {
                let node_id = scoping.get_reference(reference_id).node_id();
                roots.insert(semantic.nodes().get_node(node_id).span().start);
            }
        }
    }
    if roots.is_empty() {
        return Vec::new();
    }
    let skip = collect_skip_spans(program);
    let mut visitor =
        NamespaceUsageVisitor { spec, roots: &roots, consumed: HashSet::new(), out: Vec::new() };
    visitor.visit_program(program);
    for start in roots.difference(&visitor.consumed) {
        if skip.intrinsics.contains(start) || skip.tags.contains(start) {
            continue;
        }
        if skip.type_ranges.iter().any(|(s, e)| *start >= *s && *start < *e) {
            continue;
        }
        visitor.out.push((
            *start,
            format!("`{}` is not a value", spec.name),
            format!("Call one of its methods: {}", spec.method_list),
            "mx-js-member",
        ));
    }
    visitor.out.sort_by_key(|(start, ..)| *start);
    visitor
        .out
        .into_iter()
        .map(|(start, message, hint, code)| {
            let (line, col) = offset_to_line_col_fast(offsets, start);
            LintError {
                severity: "error".into(),
                code: code.into(),
                message,
                suggestion: Some(hint),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

fn check_storage_usage(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    check_namespace_usage(program, file_path, offsets, &STORAGE_NAMESPACE)
}

fn check_clipboard_usage(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    check_namespace_usage(program, file_path, offsets, &CLIPBOARD_NAMESPACE)
}

fn check_dialog_usage(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    check_namespace_usage(program, file_path, offsets, &DIALOG_NAMESPACE)
}

fn check_crypto_usage(program: &Program, file_path: &str, offsets: &[usize]) -> Vec<LintError> {
    check_namespace_usage(program, file_path, offsets, &CRYPTO_NAMESPACE)
}

/// A frame callback takes the millisecond timestamp as its only argument.
/// Morph accepts inline functions/arrows and named callables whose parameters
/// fit that shape; the timestamp annotation must be numeric when written.
fn frame_param_fits(param: &FormalParameter<'_>, require_annotation: bool) -> bool {
    if !matches!(param.pattern, BindingPattern::BindingIdentifier(_)) || param.initializer.is_some()
    {
        return false;
    }
    match &param.type_annotation {
        None => !require_annotation,
        Some(annotation) => frame_numeric_annotation(&annotation.type_annotation),
    }
}

fn frame_numeric_annotation(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSNumberKeyword(_) => true,
        TSType::TSTypeReference(reference) => match &reference.type_name {
            TSTypeName::IdentifierReference(id) => matches!(
                id.name.as_str(),
                "number" | "int" | "int32" | "int64" | "float" | "double"
            ),
            _ => false,
        },
        TSType::TSParenthesizedType(paren) => frame_numeric_annotation(&paren.type_annotation),
        _ => false,
    }
}

fn frame_params_fit(params: &FormalParameters<'_>, require_annotation: bool) -> bool {
    params.rest.is_none()
        && params.items.len() <= 1
        && params.items.iter().all(|param| frame_param_fits(param, require_annotation))
}

/// Symbols whose declarations can be handed to `requestAnimationFrame`
/// directly. Keyed by symbol so local shadowing resolves correctly.
struct FrameCallbackScan<'s> {
    scoping: &'s Scoping,
    callables: HashMap<SymbolId, bool>,
    handles: HashSet<SymbolId>,
    written_handles: HashSet<SymbolId>,
    written_callables: HashSet<SymbolId>,
}

impl<'a> Visit<'a> for FrameCallbackScan<'_> {
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &f.id {
            if let Some(symbol) = id.symbol_id.get() {
                // Function declarations nested in a function capture stack
                // locals by reference; a frame callback outlives them. Only
                // module-scope declarations are safe as named callbacks.
                let top_level =
                    self.scoping.scope_flags(self.scoping.symbol_scope_id(symbol)).is_top();
                self.callables
                    .insert(symbol, top_level && !f.r#async && frame_params_fit(&f.params, true));
            }
        }
        oxc_ast_visit::walk::walk_function(self, f, flags);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &d.id {
            if let Some(symbol) = id.symbol_id.get() {
                let fits = match &d.init {
                    Some(Expression::ArrowFunctionExpression(a)) => {
                        !a.r#async && frame_params_fit(&a.params, true)
                    }
                    Some(Expression::FunctionExpression(f)) => {
                        !f.r#async && frame_params_fit(&f.params, true)
                    }
                    _ => false,
                };
                if d.init.is_some() {
                    self.callables.insert(symbol, fits);
                }
                let requests_handle = d.init.as_ref().is_some_and(frame_init_is_request);
                if requests_handle {
                    self.handles.insert(symbol);
                } else if d.init.is_some() && self.handles.contains(&symbol) {
                    // A second `var` declaration with a non-handle initializer
                    // overwrites the handle value.
                    self.written_handles.insert(symbol);
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
            if let Some(symbol) = self.reference_symbol(id) {
                self.written_handles.insert(symbol);
                self.written_callables.insert(symbol);
            }
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, a);
    }

    fn visit_update_expression(&mut self, u: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument {
            if let Some(symbol) = self.reference_symbol(id) {
                self.written_handles.insert(symbol);
                self.written_callables.insert(symbol);
            }
        }
        oxc_ast_visit::walk::walk_update_expression(self, u);
    }
}

impl FrameCallbackScan<'_> {
    fn reference_symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference_id = id.reference_id.get()?;
        self.scoping.get_reference(reference_id).symbol_id()
    }
}

fn frame_init_is_request(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::CallExpression(call) => {
            matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "requestAnimationFrame")
        }
        Expression::ParenthesizedExpression(p) => frame_init_is_request(&p.expression),
        Expression::TSAsExpression(e) => frame_init_is_request(&e.expression),
        Expression::TSSatisfiesExpression(e) => frame_init_is_request(&e.expression),
        Expression::TSNonNullExpression(e) => frame_init_is_request(&e.expression),
        _ => false,
    }
}

/// Literal handles must be integers representable by the runtime's `int`
/// handle type; `cancelAnimationFrame(1.5)` must not truncate to handle 1.
fn frame_handle_literal(value: f64) -> bool {
    value.is_finite()
        && value.fract() == 0.0
        && value >= f64::from(i32::MIN)
        && value <= f64::from(i32::MAX)
}

fn frame_handle_is_valid(
    expr: &Expression<'_>,
    scoping: &Scoping,
    handles: &HashSet<SymbolId>,
) -> bool {
    match expr {
        Expression::NumericLiteral(literal) => frame_handle_literal(literal.value),
        Expression::UnaryExpression(u)
            if matches!(u.operator, UnaryOperator::UnaryPlus | UnaryOperator::UnaryNegation) =>
        {
            matches!(&u.argument, Expression::NumericLiteral(literal) if frame_handle_literal(literal.value))
        }
        Expression::Identifier(id) => {
            let Some(reference_id) = id.reference_id.get() else {
                return false;
            };
            scoping
                .get_reference(reference_id)
                .symbol_id()
                .is_some_and(|symbol| handles.contains(&symbol))
        }
        Expression::ParenthesizedExpression(p) => {
            frame_handle_is_valid(&p.expression, scoping, handles)
        }
        Expression::TSAsExpression(e) => frame_handle_is_valid(&e.expression, scoping, handles),
        Expression::TSSatisfiesExpression(e) => {
            frame_handle_is_valid(&e.expression, scoping, handles)
        }
        Expression::TSNonNullExpression(e) => {
            frame_handle_is_valid(&e.expression, scoping, handles)
        }
        _ => false,
    }
}

fn frame_callback_is_callable(
    expr: &Expression<'_>,
    scoping: &Scoping,
    callables: &HashMap<SymbolId, bool>,
) -> bool {
    match expr {
        Expression::ArrowFunctionExpression(a) => !a.r#async && frame_params_fit(&a.params, false),
        Expression::FunctionExpression(f) => !f.r#async && frame_params_fit(&f.params, false),
        Expression::Identifier(id) => {
            let Some(reference_id) = id.reference_id.get() else {
                return false;
            };
            scoping
                .get_reference(reference_id)
                .symbol_id()
                .and_then(|symbol| callables.get(&symbol))
                .copied()
                .unwrap_or(false)
        }
        Expression::ParenthesizedExpression(p) => {
            frame_callback_is_callable(&p.expression, scoping, callables)
        }
        Expression::TSAsExpression(e) => {
            frame_callback_is_callable(&e.expression, scoping, callables)
        }
        Expression::TSSatisfiesExpression(e) => {
            frame_callback_is_callable(&e.expression, scoping, callables)
        }
        Expression::TSNonNullExpression(e) => {
            frame_callback_is_callable(&e.expression, scoping, callables)
        }
        _ => false,
    }
}

struct FrameUsageVisitor<'s> {
    roots: &'s HashMap<String, HashSet<u32>>,
    scoping: &'s Scoping,
    callables: &'s HashMap<SymbolId, bool>,
    handles: &'s HashSet<SymbolId>,
    consumed: HashSet<u32>,
    out: Vec<(u32, String, String, &'static str)>,
}

impl FrameUsageVisitor<'_> {
    fn is_root(&self, id: &IdentifierReference<'_>) -> bool {
        self.roots.get(id.name.as_str()).is_some_and(|spans| spans.contains(&id.span.start))
    }

    fn reject(
        &mut self,
        span: Span,
        message: impl Into<String>,
        hint: impl Into<String>,
        code: &'static str,
    ) {
        self.out.push((span.start, message.into(), hint.into(), code));
    }

    fn validate_call(&mut self, name: &str, call: &CallExpression<'_>) {
        if call.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_))) {
            self.reject(
                call.span,
                format!("`{name}(...)` does not accept spread arguments"),
                "Pass the callback and handle explicitly",
                "mx-js-syntax",
            );
            return;
        }
        if call.arguments.len() != 1 {
            let expected = if name == "requestAnimationFrame" { "a callback" } else { "a handle" };
            self.reject(
                call.span,
                format!("`{name}()` takes exactly one argument ({expected})"),
                format!("Pass {expected}"),
                "mx-js-syntax",
            );
            return;
        }
        if name == "requestAnimationFrame" {
            let callback = call.arguments[0].as_expression();
            if !callback
                .is_some_and(|expr| frame_callback_is_callable(expr, self.scoping, self.callables))
            {
                self.reject(
                    call.arguments[0].span(),
                    "`requestAnimationFrame` expects a synchronous function callback with at most one parameter",
                    "Pass `() => ...` or `(timestamp: number) => ...`; async callbacks and extra parameters are not supported",
                    "mx-js-syntax",
                );
            }
        } else {
            let handle = call.arguments[0].as_expression();
            if !handle.is_some_and(|expr| frame_handle_is_valid(expr, self.scoping, self.handles)) {
                self.reject(
                    call.arguments[0].span(),
                    "`cancelAnimationFrame` expects a handle returned by `requestAnimationFrame`",
                    "Store the handle from `requestAnimationFrame` and pass it directly",
                    "mx-js-syntax",
                );
            }
        }
    }
}

impl<'a> Visit<'a> for FrameUsageVisitor<'_> {
    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee {
            if self.is_root(id) {
                self.consumed.insert(id.span.start);
                self.validate_call(id.name.as_str(), e);
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, e);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.is_root(id) && !self.consumed.contains(&id.span.start) {
            self.consumed.insert(id.span.start);
            self.reject(
                id.span,
                format!("`{}` is not a value", id.name.as_str()),
                "Call it directly instead of storing the function",
                "mx-js-member",
            );
        }
    }
}

fn check_animation_frame_usage(
    program: &Program,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut roots: HashMap<String, HashSet<u32>> = HashMap::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        if !matches!(atom.as_str(), "requestAnimationFrame" | "cancelAnimationFrame") {
            continue;
        }
        let spans = roots.entry(atom.to_string()).or_default();
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            spans.insert(semantic.nodes().get_node(node_id).span().start);
        }
    }
    if roots.is_empty() {
        return Vec::new();
    }
    let skip = collect_skip_spans(program);
    let mut scan = FrameCallbackScan {
        scoping,
        callables: HashMap::new(),
        handles: HashSet::new(),
        written_handles: HashSet::new(),
        written_callables: HashSet::new(),
    };
    scan.visit_program(program);
    scan.handles.retain(|symbol| !scan.written_handles.contains(symbol));
    scan.callables.retain(|symbol, _| !scan.written_callables.contains(symbol));
    let mut visitor = FrameUsageVisitor {
        roots: &roots,
        scoping,
        callables: &scan.callables,
        handles: &scan.handles,
        consumed: HashSet::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor.out.retain(|(start, ..)| {
        !skip.intrinsics.contains(start)
            && !skip.tags.contains(start)
            && !skip.type_ranges.iter().any(|(s, e)| *start >= *s && *start < *e)
    });
    visitor.out.sort_by_key(|(start, ..)| *start);
    visitor
        .out
        .into_iter()
        .map(|(start, message, hint, code)| {
            let (line, col) = offset_to_line_col_fast(offsets, start);
            LintError {
                severity: "error".into(),
                code: code.into(),
                message,
                suggestion: Some(hint),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

/// Native global helper functions accepted only in direct-call form.
/// Storing them as values would require callable wrappers that the
/// translator does not emit.
const GLOBAL_HELPERS: &[&str] = &[
    "isNaN",
    "isFinite",
    "encodeURI",
    "encodeURIComponent",
    "decodeURI",
    "decodeURIComponent",
    "atob",
    "btoa",
    "structuredClone",
    "queueMicrotask",
];

fn microtask_params_fit(params: &FormalParameters<'_>) -> bool {
    params.rest.is_none() && params.items.is_empty()
}

/// Symbols whose zero-parameter declarations can be handed to
/// `queueMicrotask` directly. Captures follow the same rules as timers and
/// frame callbacks; only module-scope declarations are guaranteed to stay
/// alive across the callback boundary.
struct MicrotaskCallbackScan<'s> {
    scoping: &'s Scoping,
    callables: HashMap<SymbolId, bool>,
    written: HashSet<SymbolId>,
}

impl<'a> Visit<'a> for MicrotaskCallbackScan<'_> {
    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &f.id {
            if let Some(symbol) = id.symbol_id.get() {
                let top_level =
                    self.scoping.scope_flags(self.scoping.symbol_scope_id(symbol)).is_top();
                self.callables
                    .insert(symbol, top_level && !f.r#async && microtask_params_fit(&f.params));
            }
        }
        oxc_ast_visit::walk::walk_function(self, f, flags);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &d.id {
            if let Some(symbol) = id.symbol_id.get() {
                // A local callable captures the surrounding stack frame by
                // reference and the microtask runs after that frame returns.
                // Only module-scope declarations are guaranteed to survive.
                let top_level =
                    self.scoping.scope_flags(self.scoping.symbol_scope_id(symbol)).is_top();
                let fits = top_level
                    && match d.init.as_ref().map(unwrap_ts_expr) {
                        Some(Expression::ArrowFunctionExpression(a)) => {
                            !a.r#async && microtask_params_fit(&a.params)
                        }
                        Some(Expression::FunctionExpression(f)) => {
                            !f.r#async && microtask_params_fit(&f.params)
                        }
                        _ => false,
                    };
                if d.init.is_some() {
                    self.callables.insert(symbol, fits);
                }
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
            if let Some(symbol) = reference_symbol(self.scoping, id) {
                self.written.insert(symbol);
            }
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, a);
    }

    fn visit_update_expression(&mut self, u: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument {
            if let Some(symbol) = reference_symbol(self.scoping, id) {
                self.written.insert(symbol);
            }
        }
        oxc_ast_visit::walk::walk_update_expression(self, u);
    }
}

fn microtask_callback_is_callable(
    expr: &Expression<'_>,
    scoping: &Scoping,
    callables: &HashMap<SymbolId, bool>,
) -> bool {
    match unwrap_ts_expr(expr) {
        Expression::ArrowFunctionExpression(a) => !a.r#async && microtask_params_fit(&a.params),
        Expression::FunctionExpression(f) => !f.r#async && microtask_params_fit(&f.params),
        Expression::Identifier(id) => reference_symbol(scoping, id)
            .and_then(|symbol| callables.get(&symbol))
            .copied()
            .unwrap_or(false),
        _ => false,
    }
}

struct GlobalHelperUsageVisitor<'s> {
    roots: &'s HashMap<String, HashSet<u32>>,
    scoping: &'s Scoping,
    callables: &'s HashMap<SymbolId, bool>,
    consumed: HashSet<u32>,
    out: Vec<(u32, String, String, &'static str)>,
}

impl GlobalHelperUsageVisitor<'_> {
    fn is_root(&self, id: &IdentifierReference<'_>) -> bool {
        self.roots.get(id.name.as_str()).is_some_and(|spans| spans.contains(&id.span.start))
    }

    fn reject(
        &mut self,
        span: Span,
        message: impl Into<String>,
        hint: impl Into<String>,
        code: &'static str,
    ) {
        self.out.push((span.start, message.into(), hint.into(), code));
    }

    fn validate_call(&mut self, name: &str, call: &CallExpression<'_>) {
        if call.arguments.iter().any(|arg| matches!(arg, Argument::SpreadElement(_))) {
            self.reject(
                call.span,
                format!("`{name}(...)` does not accept spread arguments"),
                "Pass the argument explicitly",
                "mx-js-syntax",
            );
            return;
        }
        match name {
            "structuredClone" => {
                if call.arguments.len() != 1 {
                    self.reject(
                        call.span,
                        "`structuredClone()` takes exactly one argument",
                        "Pass the value to clone; transfer options are not supported",
                        "mx-js-syntax",
                    );
                    return;
                }
                if let Some(expression) = call.arguments[0].as_expression() {
                    if let Expression::NewExpression(new) = unwrap_ts_expr(expression) {
                        let supported = matches!(
                            unwrap_ts_expr(&new.callee),
                            Expression::Identifier(id)
                                if matches!(id.name.as_str(), "Error" | "Object")
                        );
                        if !supported {
                            self.reject(
                                expression.span(),
                                "`structuredClone()` cannot clone native or class instances",
                                "Clone plain objects, arrays, and primitives; copy native values explicitly",
                                "mx-js-syntax",
                            );
                        }
                    }
                }
            }
            "queueMicrotask" => {
                if call.arguments.len() != 1 {
                    self.reject(
                        call.span,
                        "`queueMicrotask()` takes exactly one argument",
                        "Pass a zero-parameter synchronous callback",
                        "mx-js-syntax",
                    );
                    return;
                }
                let callback = call.arguments[0].as_expression();
                if !callback.is_some_and(|expr| {
                    microtask_callback_is_callable(expr, self.scoping, self.callables)
                }) {
                    self.reject(
                        call.arguments[0].span(),
                        "`queueMicrotask` expects a synchronous zero-parameter function",
                        "Pass `() => ...` or a module-scope zero-parameter function",
                        "mx-js-syntax",
                    );
                }
            }
            _ => {
                if call.arguments.len() > 1 {
                    self.reject(
                        call.span,
                        format!("`{name}()` takes at most one argument"),
                        "JavaScript ignores extra arguments; remove them or use a helper",
                        "mx-js-syntax",
                    );
                }
            }
        }
    }
}

impl<'a> Visit<'a> for GlobalHelperUsageVisitor<'_> {
    fn visit_unary_expression(&mut self, e: &UnaryExpression<'a>) {
        if e.operator == UnaryOperator::Typeof {
            if let Expression::Identifier(id) = unwrap_ts_expr(&e.argument) {
                if self.is_root(id) {
                    self.consumed.insert(id.span.start);
                    return;
                }
            }
        }
        oxc_ast_visit::walk::walk_unary_expression(self, e);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &e.callee {
            if self.is_root(id) {
                self.consumed.insert(id.span.start);
                self.validate_call(id.name.as_str(), e);
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, e);
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.is_root(id) && !self.consumed.contains(&id.span.start) {
            self.consumed.insert(id.span.start);
            self.reject(
                id.span,
                format!("`{}` is not a value", id.name.as_str()),
                "Call it directly instead of storing the function",
                "mx-js-member",
            );
        }
    }
}

fn check_global_helpers_usage(
    program: &Program,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut roots: HashMap<String, HashSet<u32>> = HashMap::new();
    for (atom, refs) in scoping.root_unresolved_references() {
        if !GLOBAL_HELPERS.contains(&atom.as_str()) {
            continue;
        }
        let spans = roots.entry(atom.to_string()).or_default();
        for ref_id in refs {
            let node_id = scoping.get_reference(*ref_id).node_id();
            spans.insert(semantic.nodes().get_node(node_id).span().start);
        }
    }
    if roots.is_empty() {
        return Vec::new();
    }
    let skip = collect_skip_spans(program);
    let mut scan =
        MicrotaskCallbackScan { scoping, callables: HashMap::new(), written: HashSet::new() };
    scan.visit_program(program);
    scan.callables.retain(|symbol, _| !scan.written.contains(symbol));
    let mut visitor = GlobalHelperUsageVisitor {
        roots: &roots,
        scoping,
        callables: &scan.callables,
        consumed: HashSet::new(),
        out: Vec::new(),
    };
    visitor.visit_program(program);
    visitor.out.retain(|(start, ..)| {
        !skip.intrinsics.contains(start)
            && !skip.tags.contains(start)
            && !skip.type_ranges.iter().any(|(s, e)| *start >= *s && *start < *e)
    });
    visitor.out.sort_by_key(|(start, ..)| *start);
    visitor
        .out
        .into_iter()
        .map(|(start, message, hint, code)| {
            let (line, col) = offset_to_line_col_fast(offsets, start);
            LintError {
                severity: "error".into(),
                code: code.into(),
                message,
                suggestion: Some(hint),
                file_path: file_path.into(),
                line,
                col,
            }
        })
        .collect()
}

fn build_line_offsets(source: &str) -> Vec<usize> {
    let mut offsets = vec![0];
    for (i, ch) in source.char_indices() {
        if ch == '\n' {
            offsets.push(i + 1);
        }
    }
    offsets
}

fn offset_to_line_col_fast(offsets: &[usize], offset: u32) -> (usize, usize) {
    let off = offset as usize;
    // binary search for line
    let line = match offsets.binary_search(&off) {
        Ok(idx) => idx + 1,
        Err(idx) => idx,
    };
    let line_start = offsets[line.saturating_sub(1)];
    let col = off.saturating_sub(line_start) + 1;
    (line, col)
}

/// Check a .mx file for parse + semantic errors (with caching support via caller)
pub fn check(source: &str, file_path: &str) -> Vec<LintError> {
    check_with_imports(source, file_path, &ImportedRestSignatures::default())
}

/// [`check`] with rest signatures resolved from other modules. Callers
/// holding a module graph pass them so spread calls into imported rest
/// functions/constructors are validated instead of rejected as unknown.
pub fn check_with_imports(
    source: &str,
    file_path: &str,
    imported_rest: &ImportedRestSignatures,
) -> Vec<LintError> {
    check_with_imports_and_enums(
        source,
        file_path,
        imported_rest,
        &HashMap::new(),
        &ImportedClassExports::default(),
    )
}

/// The closing delimiter that finishes `open`, when it is a JS delimiter.
fn matching_close(open: &str) -> Option<&'static str> {
    match open.chars().last()? {
        '(' => Some(")"),
        '[' => Some("]"),
        '{' => Some("}"),
        '<' => Some(">"),
        _ => None,
    }
}

/// Extra guidance for lexer errors whose message alone leaves the fix
/// implicit ("Unterminated string" -> add the closing quote).
fn known_parse_hint(message: &str) -> Option<&'static str> {
    match message {
        "Unterminated string" => Some("Add the closing quote"),
        "Unterminated multiline comment" => Some("Close the comment with `*/`"),
        "Unterminated regular expression" => Some("Add the closing `/` and flags"),
        "Unexpected end of file" => {
            Some("Check for an unclosed `(`, `[`, or `{`, or a truncated line")
        }
        _ => None,
    }
}

/// Convert OXC parser diagnostics into actionable lint errors.
///
/// Parser recovery reports the token where it gave up — usually the line
/// *after* the mistake — and attaches an `Opened here` label to the
/// unmatched delimiter. Language checkers point at the opening delimiter
/// instead, so prefer that span and rewrite the message as `Unclosed `(`.
/// Recovery can also emit the same diagnostic several times; keep the first
/// copy so the terminal shows distinct problems only.
pub fn parse_lint_errors(
    diagnostics: &[oxc_diagnostics::OxcDiagnostic],
    source: &str,
    file_path: &str,
    offsets: &[usize],
) -> Vec<LintError> {
    let mut out: Vec<LintError> = Vec::new();
    for diag in diagnostics {
        let primary =
            diag.labels.iter().find(|label| label.primary()).or_else(|| diag.labels.first());
        let opening = diag.labels.iter().find(|label| {
            label.label().is_some_and(|text| text.eq_ignore_ascii_case("Opened here"))
        });
        let span = opening.or(primary).map_or(Span::new(0, 0), LabeledSpan::span);
        let (line, col) = offset_to_line_col_fast(offsets, span.start);

        let (message, suggestion) = if let Some(opening) = opening {
            let open_text = source
                .get(opening.span().start as usize..opening.span().end as usize)
                .unwrap_or("")
                .trim();
            let open = if open_text.is_empty() { "delimiter" } else { open_text };
            let found = diag
                .message
                .split_once(" but found ")
                .map_or("end of file".to_string(), |(_, found)| {
                    found.trim_matches('`').to_string()
                });
            let recovery = primary
                .map_or((0, 0), |label| offset_to_line_col_fast(offsets, label.span().start));
            let location = if recovery.0 > 0 {
                format!(" before `{found}` (line {}, column {})", recovery.0, recovery.1)
            } else {
                String::new()
            };
            let expected = primary
                .and_then(LabeledSpan::label)
                .map_or("a closing token".to_string(), |text| {
                    text.trim_end_matches(" expected").to_string()
                });
            let close = matching_close(open);
            let hint = if let Some(close) = close {
                format!("add the missing `{close}`{location}; expected {expected}")
            } else {
                format!("add the missing closing token{location}; expected {expected}")
            };
            (format!("Unclosed `{open}`"), Some(hint))
        } else {
            // Surface help and secondary labels as hints, dropping text the
            // message already contains (e.g. "`;` expected").
            let mut hints = Vec::new();
            if let Some(help) = &diag.help {
                hints.push(help.to_string());
            }
            if let Some(extra) = known_parse_hint(&diag.message) {
                if !hints.iter().any(|hint| hint == extra) {
                    hints.push(extra.to_string());
                }
            }
            for label in &diag.labels {
                let Some(text) = label.label() else { continue };
                if primary.is_some_and(|p| p.span() == label.span()) {
                    continue;
                }
                if diag.message.contains(text) {
                    continue;
                }
                let (label_line, label_col) = offset_to_line_col_fast(offsets, label.span().start);
                hints.push(format!("{text} (line {label_line}, column {label_col})"));
            }
            let suggestion = if hints.is_empty() { None } else { Some(hints.join("; ")) };
            (diag.message.to_string(), suggestion)
        };

        let error = LintError {
            severity: "error".into(),
            code: "parse-error".into(),
            message,
            suggestion,
            file_path: file_path.into(),
            line,
            col,
        };
        if !out.iter().any(|existing| {
            existing.message == error.message
                && existing.line == error.line
                && existing.col == error.col
        }) {
            out.push(error);
        }
    }
    out
}

/// One error for a parser panic that produced no diagnostics: point at the
/// end of the file (where parsing stopped) instead of line 1.
pub fn parser_panic_error(source: &str, file_path: &str, offsets: &[usize]) -> LintError {
    let (line, col) = offset_to_line_col_fast(offsets, source.len() as u32);
    LintError {
        severity: "error".into(),
        code: "parse-panic".into(),
        message: "Unexpected end of file — the source is incomplete".into(),
        suggestion: Some(
            "Check for an unclosed `(`, `[`, or `{`, an unterminated string, or a truncated line"
                .into(),
        ),
        file_path: file_path.into(),
        line,
        col,
    }
}

/// [`check_with_imports`] plus enum and class exports visible through the
/// module graph. Imported enum values are needed to validate member access
/// and to inline enum constants at build time; imported classes decide
/// whether an `instanceof` right-hand side is representable.
pub fn check_with_imports_and_enums(
    source: &str,
    file_path: &str,
    imported_rest: &ImportedRestSignatures,
    imported_enums: &HashMap<String, MxEnum>,
    imported_classes: &ImportedClassExports,
) -> Vec<LintError> {
    let offsets = build_line_offsets(source);
    let allocator = Allocator::default();
    let source_type = SourceType::from_path("file.tsx").unwrap();
    let ret = Parser::new(&allocator, source, source_type).parse();
    let mut errors = parse_lint_errors(&ret.diagnostics, source, file_path, &offsets);

    if ret.panicked {
        if errors.is_empty() {
            errors.push(parser_panic_error(source, file_path, &offsets));
        }
        return errors;
    }
    // Syntax errors make the recovered AST unreliable: report the parse
    // diagnostics first and let the user fix them before semantic lints.
    if !errors.is_empty() {
        return errors;
    }

    // Unresolved identifiers: real scope analysis (imports, params,
    // shadowing all count as declared). Morph APIs without their
    // 'morph' import get their own code; lowercase JSX intrinsics
    // (`<div>`) are excluded by span.
    errors.extend(check_unresolved(&ret.program, file_path, &offsets));
    if ret.diagnostics.is_empty() {
        // Unsupported JS builtins (member spans + bare roots): their own
        // code, so check_unresolved stays quiet about them (see above).
        errors.extend(check_js_members(&ret.program, file_path, &offsets));
        // Browser-only globals, detected from scope references.
        errors.extend(check_js_globals(&ret.program, file_path, &offsets));
        // `morphStorage` surface: method-only calls with exact arity.
        errors.extend(check_storage_usage(&ret.program, file_path, &offsets));
        // `morphClipboard` surface: method-only calls with exact arity.
        errors.extend(check_clipboard_usage(&ret.program, file_path, &offsets));
        // `morphDialog` surface: method-only calls with validated options.
        errors.extend(check_dialog_usage(&ret.program, file_path, &offsets));
        // `crypto` surface: randomUUID only; typed arrays are out of scope.
        errors.extend(check_crypto_usage(&ret.program, file_path, &offsets));
        // Global helpers (isNaN, URI, base64, clone, microtasks): direct
        // calls only, with JS-compatible argument shapes.
        errors.extend(check_global_helpers_usage(&ret.program, file_path, &offsets));
        // `requestAnimationFrame` / `cancelAnimationFrame`: direct calls only.
        errors.extend(check_animation_frame_usage(&ret.program, file_path, &offsets));
        // Unemittable operators (`delete`, `>>>`, unsupported `typeof`/
        // `instanceof` shapes).
        errors.extend(check_js_operators(
            &ret.program,
            file_path,
            &offsets,
            &imported_classes.classes,
            imported_enums,
        ));
        // Unhandleable syntax (generators, `with`, call spread, ...).
        errors.extend(check_js_syntax(&ret.program, file_path, &offsets, imported_rest));
        // Shapes the C++ translator would otherwise leave as a placeholder:
        // static blocks, auto-accessors, private-in, object-literal `super`,
        // string destructuring, class-instance rest, and computed class writes.
        errors.extend(check_codegen_gaps(&ret.program, source, file_path, &offsets));
        // TypeScript enums: supported declarations inline to member values.
        errors.extend(check_enums(&ret.program, file_path, &offsets, imported_enums));
        // `Date` construction/static subset gates.
        errors.extend(check_date_usage(&ret.program, file_path, &offsets));
        // Date values in generic JS value positions (conversions,
        // operators, conditions, template literals, members).
        errors.extend(check_date_values(&ret.program, source, file_path, &offsets));
        // Regex literal positions, flags, and `.test`/`.exec` results.
        errors.extend(check_regexp_usage(&ret.program, source, file_path, &offsets));
        // Native Map/Set construction, methods, and value positions.
        errors.extend(check_collection_usage(&ret.program, source, file_path, &offsets));
        // Object/Array static argument shapes and value positions.
        errors.extend(check_object_array_statics(&ret.program, source, file_path, &offsets));
        // URL/URLSearchParams constructor shapes, members, and read-only fields.
        errors.extend(check_url_usage(&ret.program, source, file_path, &offsets));
        // Hoisting and temporal-dead-zone rules for `var`/`let`/`const`.
        errors.extend(check_js_declarations(&ret.program, file_path, &offsets));
        // Unimplemented methods on provably-typed receivers.
        errors.extend(check_js_method_calls(&ret.program, source, file_path, &offsets));
        // Unsupported members on provable `Window` handles.
        errors.extend(check_window_members(&ret.program, file_path, &offsets));
    }

    // Walk program to build MxSource for semantic lints (even with parse errors, program is partial)
    let mut walker = crate::js_walker::MxWalker::new(source);
    {
        walker.visit_program(&ret.program);
    }
    let mx_source = MxSource {
        filename: file_path.into(),
        imports: walker.imports,
        window_config: walker.window_config,
        components: walker.components,
        jsx_spread_issues: walker.jsx_spread_issues.into_inner(),
        shared_bindings: walker.shared_bindings,
        event_bindings: walker.event_bindings,
        state_vars: walker.state_vars,
        effects: walker.effects,
        inner_functions: walker.inner_functions,
        function_declarations: walker.function_declarations,
        class_declarations: walker.class_declarations,
        enum_declarations: walker.enum_declarations,
        exported_vars: walker.exported_vars,
        named_exports: walker.named_exports,
        default_export: walker.default_export,
        re_exports: walker.re_exports,
        global_vars: walker.global_vars,
        global_var_names: walker.global_var_names,
        module_statements: walker.module_statements,
        global_var_types: walker.global_var_types,
        console_logs: walker.console_logs,
        extra_headers: walker.extra_headers,
        cpp_imports: walker.cpp_imports,
    };

    let lints = lint(&mx_source, source, file_path);
    errors.extend(lints);
    errors
}

// ── Registry mirrors Python's checker/registry.py ──────────────────────────

static SUPPORTED_TAGS: &[&str] = &[
    "div", "span", "p", "h1", "h2", "h3", "h4", "h5", "h6", "button", "input", "textarea",
    "select", "option", "img", "br", "hr", "a", "ul", "ol", "li", "table", "thead", "tbody", "tr",
    "td", "th", "form", "label", "section", "header", "footer", "nav", "main", "article", "aside",
    "body", "view", "text", "fragment", "viewport",
];

/// SVG elements accepted by the inline `<svg>` frontend. Phase-0 feature
/// support and unsupported-attribute diagnostics are enforced by the
/// `morph-svg` scene builder (so every rejection names element + line);
/// the linter only needs to stop calling them unknown tags.
static SVG_TAGS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "symbol",
    "use",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "title",
    "desc",
    "image",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "pattern",
];

static STUB_TAGS: &[&str] = &[];

static GLOBAL_PROPS: &[&str] = &["className", "class", "id", "style", "key"];

static EVENT_PROPS: &[&str] = &[
    "onClick",
    "onDoubleClick",
    "onMouseDown",
    "onMouseUp",
    "onMouseEnter",
    "onMouseLeave",
    "onKeyUp",
    "onKeyDown",
    "onChange",
    "onInput",
    "onFocus",
    "onBlur",
];

static TAG_PROPS: &[(&str, &[&str])] = &[
    ("img", &["src", "alt", "width", "height", "reloadKey"]),
    ("a", &["href", "target"]),
    ("input", &["value", "maxLength", "minLength", "placeholder", "disabled", "type"]),
    ("textarea", &["value", "maxLength", "minLength", "placeholder", "disabled", "rows", "cols"]),
    ("select", &["value", "disabled"]),
    ("option", &["value", "selected", "disabled"]),
    ("label", &["for", "htmlFor"]),
    ("li", &["value"]),
    ("ol", &["start"]),
    // <viewport>: exactly one of driver/texture (builder-enforced); every
    // other prop is an open params set read by the driver (see
    // is_allowed_prop) — listed here only for typo suggestions.
    ("viewport", &["driver", "texture", "width", "height", "fit"]),
];

#[inline]
fn is_supported_tag(tag: &str) -> bool {
    SUPPORTED_TAGS.contains(&tag) || SVG_TAGS.contains(&tag)
}

#[inline]
fn is_component_tag(tag: &str) -> bool {
    tag.chars().next().is_some_and(char::is_uppercase)
}

#[inline]
fn is_allowed_prop(tag: &str, prop: &str) -> bool {
    // <viewport> driver params are an open, per-driver prop set (any
    // extra prop becomes a read-only param for the C++ driver class) —
    // the closed-set discipline applies to the binding props, which the
    // IR builder validates (exactly one of driver/texture).
    if tag == "viewport" {
        return true;
    }
    if GLOBAL_PROPS.contains(&prop) {
        return true;
    }
    if EVENT_PROPS.contains(&prop) {
        return true;
    }
    if prop.starts_with("data-") || prop.starts_with("aria-") {
        return true;
    }
    for (t, props) in TAG_PROPS {
        if *t == tag && props.contains(&prop) {
            return true;
        }
    }
    false
}

static UNSUPPORTED_GLOBALS: &[&str] = &[
    "document",
    "window",
    "localStorage",
    "sessionStorage",
    "navigator",
    "location",
    "history",
    "screen",
    "alert",
    "prompt",
    "confirm",
];

/// JS builtins with no native counterpart: the translator passes them
/// through verbatim, so they fail the C++ compile. Reported as
/// `mx-js-member` (not the misleading `mx-undefined`) with the member
/// when one is accessed (`JSON.parse`) or the bare root otherwise.
static UNSUPPORTED_JS_ROOTS: &[&str] = &[
    "Math",
    "JSON",
    "RegExp",
    "Object",
    "Array",
    "Number",
    "String",
    "Boolean",
    "Symbol",
    "BigInt",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "WeakRef",
    "Proxy",
    "Reflect",
    "Intl",
    "Atomics",
    "DataView",
    "ArrayBuffer",
    "SharedArrayBuffer",
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
    "URL",
    "URLSearchParams",
];

/// `console` itself is supported, but only these methods exist natively.
static CONSOLE_METHODS: &[&str] = &["log", "warn", "error", "info", "debug", "assert"];

/// Import-surface rules: every `'morph'` binding must be a real runtime
/// export, and every module path must map to a kind the build graph can
/// resolve. Both would otherwise fail later with a less actionable message.
fn lint_imports(source: &MxSource, file_path: &str, out: &mut Vec<LintError>) {
    for imp in &source.imports {
        let MxImportKind::Component { path, default, specifiers, .. } = &imp.kind else {
            continue;
        };
        if path == "morph" {
            let available = MORPH_BUILTINS.join(", ");
            if let Some(name) = default {
                out.push(LintError {
                    severity: "error".into(),
                    code: "mx-import-morph".into(),
                    message: format!("`{name}` is not exported by 'morph'"),
                    suggestion: Some(format!("Available: {available}")),
                    file_path: file_path.into(),
                    line: imp.line,
                    col: imp.col,
                });
            }
            for (local, imported) in specifiers {
                if !MORPH_BUILTINS.contains(&imported.as_str()) {
                    out.push(LintError {
                        severity: "error".into(),
                        code: "mx-import-morph".into(),
                        message: format!("`{imported}` is not exported by 'morph'"),
                        suggestion: Some(format!("Available: {available}")),
                        file_path: file_path.into(),
                        line: imp.line,
                        col: imp.col,
                    });
                    continue;
                }
                if local != imported {
                    out.push(LintError {
                        severity: "error".into(),
                        code: "mx-import-morph".into(),
                        message: format!(
                            "runtime API `{imported}` cannot be imported under the alias `{local}`"
                        ),
                        suggestion: Some(format!(
                            "Use the original name: `import {{ {imported} }} from 'morph'`"
                        )),
                        file_path: file_path.into(),
                        line: imp.line,
                        col: imp.col,
                    });
                }
            }
        } else if !is_supported_component_import(path) {
            // A bare unsupported import is erasable (warning); binding names
            // means codegen must resolve them, so the build would fail.
            let bound = matches!(
                &imp.kind,
                MxImportKind::Component { default, namespace, specifiers, .. }
                    if default.is_some() || namespace.is_some() || !specifiers.is_empty()
            );
            out.push(LintError {
                severity: if bound { "error" } else { "warning" }.into(),
                code: "mx-import-type".into(),
                message: format!(
                    "Unsupported import `{path}` — only .css, .cpp, 'morph', source modules, and bare packages can be imported"
                ),
                suggestion: Some("Move the data into a .ts module or fetch it at runtime".into()),
                file_path: file_path.into(),
                line: imp.line,
                col: imp.col,
            });
        }
    }
    for re in &source.re_exports {
        if re.path == "morph" {
            let available = MORPH_BUILTINS.join(", ");
            for (original, _exported) in &re.names {
                if !MORPH_BUILTINS.contains(&original.as_str()) {
                    out.push(LintError {
                        severity: "error".into(),
                        code: "mx-import-morph".into(),
                        message: format!("`{original}` is not exported by 'morph'"),
                        suggestion: Some(format!("Available: {available}")),
                        file_path: file_path.into(),
                        line: re.line,
                        col: re.col,
                    });
                }
            }
            continue;
        }
        if !is_source_module(&re.path) && !is_bare_package_path(&re.path) {
            out.push(LintError {
                severity: "error".into(),
                code: "mx-import-type".into(),
                message: format!(
                    "Unsupported import `{}` — only .css, .cpp, 'morph', source modules, and bare packages can be imported",
                    re.path
                ),
                suggestion: Some("Move the data into a .ts module or fetch it at runtime".into()),
                file_path: file_path.into(),
                line: re.line,
                col: re.col,
            });
        }
    }
}

fn jsx_spread_lint(issue: &crate::ast_types::JsxSpreadIssue, file_path: &str) -> LintError {
    LintError {
        severity: "error".into(),
        code: "mx-js-syntax".into(),
        message: issue.message.clone(),
        suggestion: Some(issue.suggestion.clone()),
        file_path: file_path.into(),
        line: issue.line,
        col: issue.col,
    }
}

pub fn lint(source: &MxSource, content: &str, file_path: &str) -> Vec<LintError> {
    let mut out = Vec::new();

    // ── Unlowered JSX spreads ──
    // The walker expands every spread it can prove; anything left over
    // would silently disappear from the UI, so it fails the contract here.
    for issue in &source.jsx_spread_issues {
        out.push(jsx_spread_lint(issue, file_path));
    }

    // ── mx-export: exactly one export default function ──
    // Skip for logic-only modules (.ts files, or modules that have shared/event
    // bindings or helper functions but no components — these are stores/helpers
    // imported by other modules).
    let has_bindings = !source.shared_bindings.is_empty()
        || !source.event_bindings.is_empty()
        || !source.function_declarations.is_empty()
        || !source.global_vars.is_empty();
    let is_logic_module = source.filename.ends_with(".ts") && !source.filename.ends_with(".tsx");
    // Barrel modules (package entries, `export { X } from …` indexes) carry
    // no components of their own; the re-exported files are checked directly.
    let is_barrel_module = source.components.is_empty() && !source.re_exports.is_empty();
    let skip_component_check = is_logic_module || has_bindings || is_barrel_module;
    if !skip_component_check {
        if source.components.is_empty() {
            out.push(LintError {
                severity: "error".into(),
                code: "mx-export".into(),
                message: "No component found — expected `export default function App()`".into(),
                suggestion: Some(
                    "Add `export default function App() { return (<div>...</div>) }`".into(),
                ),
                file_path: file_path.into(),
                line: 1,
                col: 1,
            });
        } else if source.components.iter().filter(|c| c.is_default).count() > 1 {
            out.push(LintError {
                severity: "error".into(),
                code: "mx-export".into(),
                message: "Multiple default exports — only one allowed".into(),
                suggestion: Some("Keep a single `export default function App()`".into()),
                file_path: file_path.into(),
                line: 1,
                col: 1,
            });
        }
    }

    // ── Import surface: runtime exports and resolvable module kinds ──
    lint_imports(source, file_path, &mut out);

    // ── Walk JSX for tag/prop/list/JS global checks ──
    for comp in &source.components {
        lint_jsx(&comp.jsx, content, file_path, false, false, &mut out);
    }

    // ── Component usage checks (single-file) ──
    lint_component_usages(source, file_path, &mut out);

    // ── Inline style objects: same registry as stylesheets, but an error
    // (a layout that silently differs is worse than a dropped declaration).
    lint_inline_styles(source, file_path, &mut out);

    // ── Scope + API checks (morphState/morphShared/morphEvent placement,
    //    morphOn/morphEmit removal) ──
    out.extend(lint_state_event_scope(source, content, file_path));

    // ── CSS.load deprecation ──
    for imp in &source.imports {
        if imp.style == "css_load" {
            let path = imp.kind.path().unwrap_or("stylesheet");
            out.push(LintError {
                severity: "warning".into(),
                code: "mx-css-load-deprecated".into(),
                message: format!("`CSS.load(\"{path}\")` is deprecated"),
                suggestion: Some(format!("Use `import \"{path}\"` instead")),
                file_path: file_path.into(),
                line: imp.line,
                col: imp.col,
            });
        }
    }

    // ── Deduplicate by code+line+col
    let mut seen = HashSet::new();
    out.retain(|e| seen.insert((e.code.clone(), e.line, e.col, e.message.clone())));

    out
}

/// A `src` is present but empty (`src=""`, `src={""}`) — both produce an
/// image node with no decodable source.
fn jsx_src_missing(props: &HashMap<String, JsxPropValue>) -> bool {
    match props.get("src") {
        None => true,
        Some(JsxPropValue::String(s)) => s.trim().is_empty(),
        Some(JsxPropValue::Ref(name)) => name == "undefined",
        Some(JsxPropValue::Expr(src)) => {
            let src = src.trim();
            if src.is_empty() || src == "\"\"" || src == "''" || src == "``" {
                return true;
            }
            let allocator = Allocator::default();
            match Parser::new(&allocator, src, SourceType::tsx()).parse_expression() {
                Ok(expr) => !img_expr_could_be_source(&expr),
                Err(_) => {
                    matches!(src, "null" | "undefined" | "true" | "false")
                        || src.starts_with('{')
                        || src.starts_with('[')
                }
            }
        }
        Some(JsxPropValue::Template(s)) => {
            let t = s.trim();
            t.is_empty() || t == "``"
        }
        // A function is never a source string, and a style object cannot
        // be decoded as an image path.
        Some(JsxPropValue::Fn(_) | JsxPropValue::Bool | JsxPropValue::Style(_)) => true,
    }
}

fn img_expr_could_be_source(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => true,
        Expression::Identifier(id) => !matches!(id.name.as_str(), "undefined" | "NaN" | "Infinity"),
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_)
        | Expression::CallExpression(_) => true,
        Expression::BinaryExpression(_) | Expression::LogicalExpression(_) => true,
        Expression::ParenthesizedExpression(paren) => img_expr_could_be_source(&paren.expression),
        Expression::TSAsExpression(ts) => img_expr_could_be_source(&ts.expression),
        Expression::TSSatisfiesExpression(ts) => img_expr_could_be_source(&ts.expression),
        Expression::TSNonNullExpression(ts) => img_expr_could_be_source(&ts.expression),
        Expression::ConditionalExpression(cond) => {
            img_expr_could_be_source(&cond.consequent) && img_expr_could_be_source(&cond.alternate)
        }
        _ => false,
    }
}

/// A value that certainly cannot be used as an event callback. Parsing the
/// expression (instead of matching source text) catches parenthesized calls
/// and rejects literals/objects/arithmetic that visual inspection misses.
fn event_handler_is_not_callable(value: &JsxPropValue) -> bool {
    match value {
        JsxPropValue::String(_)
        | JsxPropValue::Template(_)
        | JsxPropValue::Bool
        | JsxPropValue::Style(_) => true,
        JsxPropValue::Ref(name) => matches!(name.as_str(), "undefined" | "NaN" | "Infinity"),
        JsxPropValue::Fn(_) => false,
        JsxPropValue::Expr(src) => {
            let src = src.trim();
            if src.is_empty() {
                return true;
            }
            let allocator = Allocator::default();
            match Parser::new(&allocator, src, SourceType::tsx()).parse_expression() {
                Ok(expr) => !handler_expr_could_be_callable(&expr),
                // Unparseable snippets are diagnosed by the parser pass, but
                // obvious non-expression shapes still cannot be callbacks.
                Err(_) => {
                    matches!(src, "null" | "undefined" | "true" | "false")
                        || src.starts_with('{')
                        || src.starts_with('[')
                        || src.starts_with("new ")
                }
            }
        }
    }
}

/// Whether an expression can evaluate to a callable. Identifiers, member
/// reads, and ternaries of callables are accepted; calls, literals, objects,
/// and arithmetic are not.
fn handler_expr_could_be_callable(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        Expression::Identifier(id) => !matches!(id.name.as_str(), "undefined" | "NaN" | "Infinity"),
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => true,
        Expression::ParenthesizedExpression(paren) => {
            handler_expr_could_be_callable(&paren.expression)
        }
        Expression::TSAsExpression(ts) => handler_expr_could_be_callable(&ts.expression),
        Expression::TSSatisfiesExpression(ts) => handler_expr_could_be_callable(&ts.expression),
        Expression::TSNonNullExpression(ts) => handler_expr_could_be_callable(&ts.expression),
        Expression::ConditionalExpression(cond) => {
            handler_expr_could_be_callable(&cond.consequent)
                && handler_expr_could_be_callable(&cond.alternate)
        }
        Expression::SequenceExpression(seq) => {
            seq.expressions.last().is_some_and(|last| handler_expr_could_be_callable(last))
        }
        _ => false,
    }
}

fn lint_jsx(
    node: &JsxNode,
    _content: &str,
    file_path: &str,
    allow_key: bool,
    in_svg: bool,
    out: &mut Vec<LintError>,
) {
    match node {
        JsxNode::Element { tag, props, children, line, col, .. } => {
            let child_in_svg = in_svg || tag == "svg";
            // ── mx-tag ──
            // `import * as ns` values only support member reads, calls,
            // construction, and enum members — never JSX tags.
            let namespaced_tag = tag.contains('.')
                && tag
                    .rsplit('.')
                    .next()
                    .is_some_and(|last| last.chars().next().is_some_and(char::is_uppercase));
            if namespaced_tag {
                out.push(LintError {
                    severity: "error".into(),
                    code: "mx-tag".into(),
                    message: format!("Namespaced JSX tag <{tag}> is not supported"),
                    suggestion: Some(format!(
                        "Import the component by name: `import {{ {} }} from './…'`",
                        tag.rsplit('.').next().unwrap_or(tag)
                    )),
                    file_path: file_path.into(),
                    line: *line,
                    col: *col,
                });
            } else if !child_in_svg
                && !is_supported_tag(tag)
                && !is_component_tag(tag)
                && !tag.starts_with("__")
            {
                if STUB_TAGS.contains(&tag.as_str()) {
                    out.push(LintError {
                        severity: "warning".into(),
                        code: "mx-tag-stub".into(),
                        message: format!("Tag <{tag}> is registered but not fully implemented"),
                        suggestion: Some(format!(
                            "Use <div> with custom handling instead of <{tag}>"
                        )),
                        file_path: file_path.into(),
                        line: *line,
                        col: *col,
                    });
                } else {
                    let suggestion = suggest_tag(tag);
                    out.push(LintError {
                        severity: "error".into(),
                        code: "mx-tag".into(),
                        message: format!("Unknown tag <{tag}>"),
                        suggestion: suggestion.map(|s| format!("Did you mean <{s}>?")),
                        file_path: file_path.into(),
                        line: *line,
                        col: *col,
                    });
                }
            }

            // ── mx-img-src ──
            if tag == "img" && jsx_src_missing(props) {
                out.push(LintError {
                    severity: "error".into(),
                    code: "mx-img-src".into(),
                    message: "<img> requires a `src` attribute".into(),
                    suggestion: Some("Add `src=\"./photo.png\"` (local path)".into()),
                    file_path: file_path.into(),
                    line: *line,
                    col: *col,
                });
            }

            // ── mx-event-value ──
            if !is_component_tag(tag) {
                for (prop, value) in props {
                    if EVENT_PROPS.contains(&prop.as_str()) && event_handler_is_not_callable(value)
                    {
                        out.push(LintError {
                            severity: "error".into(),
                            code: "mx-event-value".into(),
                            message: format!(
                                "Event handler `{prop}` on <{tag}> must be a function"
                            ),
                            suggestion: Some(
                                "Pass `onClick={() => ...}` or a named function reference".into(),
                            ),
                            file_path: file_path.into(),
                            line: *line,
                            col: *col,
                        });
                    }
                }
            }

            // ── mx-key-misuse ──
            // `key` is meaningful only on the root of a `.map()` template;
            // the list arm below sets `allow_key` for that one node.
            if !allow_key && props.contains_key("key") {
                out.push(LintError {
                    severity: "warning".into(),
                    code: "mx-key-misuse".into(),
                    message: "`key` is only meaningful inside `.map()` lists".into(),
                    suggestion: Some("Remove `key` here, or move it to the list item root".into()),
                    file_path: file_path.into(),
                    line: *line,
                    col: *col,
                });
            }

            // ── mx-prop ──
            for prop in props.keys() {
                if prop == "class" {
                    if props.contains_key("className") {
                        out.push(LintError {
                            severity: "warning".into(),
                            code: "mx-dup-class".into(),
                            message: format!(
                                "`class` and `className` must not be used together on <{tag}>"
                            ),
                            suggestion: Some(
                                "Keep `className` and merge both values into it".into(),
                            ),
                            file_path: file_path.into(),
                            line: *line,
                            col: *col,
                        });
                    } else {
                        out.push(LintError {
                            severity: "warning".into(),
                            code: "mx-prop".into(),
                            message: format!("Use `className` instead of `class` on <{tag}>"),
                            suggestion: Some("Replace `class` with `className`".into()),
                            file_path: file_path.into(),
                            line: *line,
                            col: *col,
                        });
                    }
                    continue;
                }
                if !is_allowed_prop(tag, prop) {
                    // SVG subtrees are validated by the scene builder, which
                    // knows their presentation attributes (and reports
                    // unsupported ones with file + element + line). The
                    // generic HTML prop table must not flag e.g. `stroke`
                    // on SVG `<text>`.
                    if child_in_svg {
                        continue;
                    }
                    // Component tags declare their own props (checked by
                    // `lint_component_usages` / `lint_graph`); the generic
                    // event-name hint only applies to native elements.
                    if prop.starts_with("on") && !is_component_tag(tag) {
                        out.push(LintError {
                            severity: "warning".into(),
                            code: "mx-prop".into(),
                            message: format!("Unknown prop `{prop}` on <{tag}>"),
                            suggestion: Some("Check event name (onClick, onInput, etc.)".into()),
                            file_path: file_path.into(),
                            line: *line,
                            col: *col,
                        });
                    } else if SUPPORTED_TAGS.contains(&tag.as_str())
                        && !is_component_tag(tag)
                        && prop.len() < 20
                    {
                        if let Some(s) = suggest_prop_for_tag(prop, tag) {
                            out.push(LintError {
                                severity: "warning".into(),
                                code: "mx-prop".into(),
                                message: format!("Unknown prop `{prop}` on <{tag}>"),
                                suggestion: Some(format!("Did you mean `{s}`?")),
                                file_path: file_path.into(),
                                line: *line,
                                col: *col,
                            });
                        }
                    }
                }
            }

            for child in children {
                lint_jsx(child, _content, file_path, false, child_in_svg, out);
            }
        }
        JsxNode::Fragment { props, children, line, col } => {
            if !allow_key && props.contains_key("key") {
                out.push(LintError {
                    severity: "warning".into(),
                    code: "mx-key-misuse".into(),
                    message: "`key` is only meaningful inside `.map()` lists".into(),
                    suggestion: Some("Remove `key` here, or move it to the list item root".into()),
                    file_path: file_path.into(),
                    line: *line,
                    col: *col,
                });
            }
            for child in children {
                lint_jsx(child, _content, file_path, false, in_svg, out);
            }
        }
        JsxNode::Conditional { then_branch, else_branch, .. } => {
            for c in then_branch {
                lint_jsx(c, _content, file_path, false, in_svg, out);
            }
            for c in else_branch {
                lint_jsx(c, _content, file_path, false, in_svg, out);
            }
        }
        JsxNode::List { key_expr, item_template, line, col, .. } => {
            if key_expr.is_empty() {
                out.push(LintError {
                    severity: "warning".into(),
                    code: "mx-list-key".into(),
                    message: "List rendering without `key` prop — may cause state mismatches"
                        .into(),
                    suggestion: Some(
                        "Add `key={item.id}` to the root element inside `.map()`".into(),
                    ),
                    file_path: file_path.into(),
                    line: *line,
                    col: *col,
                });
            }
            lint_jsx(item_template, _content, file_path, true, in_svg, out);
        }
        _ => {}
    }
}

fn suggest_prop_for_tag(input: &str, tag: &str) -> Option<String> {
    let mut best: Option<(String, f64)> = None;
    let candidates = GLOBAL_PROPS.iter().copied().chain(EVENT_PROPS.iter().copied()).chain(
        TAG_PROPS.iter().filter(|(t, _)| *t == tag).flat_map(|(_, props)| props.iter().copied()),
    );
    for prop in candidates {
        // Jaro-Winkler like the unresolved-name hints: transposed typos
        // (`widht` → `width`) score high, unrelated names stay quiet.
        let sim = strsim::jaro_winkler(input, prop);
        if sim > 0.7 {
            if let Some((_, best_sim)) = &best {
                if sim > *best_sim {
                    best = Some((prop.to_string(), sim));
                }
            } else {
                best = Some((prop.to_string(), sim));
            }
        }
    }
    best.map(|(s, _)| s)
}

/// One component instantiation site found while walking JSX.
struct ComponentUse {
    tag: String,
    props: Vec<String>,
    children: usize,
    line: usize,
    col: usize,
}

fn collect_component_uses(node: &JsxNode, out: &mut Vec<ComponentUse>) {
    match node {
        JsxNode::Element { tag, props, children, line, col, .. } => {
            if is_component_tag(tag) && !tag.starts_with("__") && !tag.contains('.') {
                out.push(ComponentUse {
                    tag: tag.clone(),
                    props: props.keys().cloned().collect(),
                    children: children.len(),
                    line: *line,
                    col: *col,
                });
            }
            for child in children {
                collect_component_uses(child, out);
            }
        }
        JsxNode::Fragment { children, .. } => {
            for child in children {
                collect_component_uses(child, out);
            }
        }
        JsxNode::Conditional { then_branch, else_branch, .. } => {
            for c in then_branch {
                collect_component_uses(c, out);
            }
            for c in else_branch {
                collect_component_uses(c, out);
            }
        }
        JsxNode::List { item_template, .. } => collect_component_uses(item_template, out),
        _ => {}
    }
}

/// Inline `style={{...}}` validation: keys are already kebab-case (the
/// walker normalizes them), so the stylesheet registry decides directly.
/// Unlike stylesheets this is an error — see `mx-style-prop`.
fn lint_inline_styles(source: &MxSource, file_path: &str, out: &mut Vec<LintError>) {
    fn walk(node: &JsxNode, file_path: &str, out: &mut Vec<LintError>) {
        match node {
            JsxNode::Element { tag, props, children, line, col, .. } => {
                if let Some(JsxPropValue::Style(map)) = props.get("style") {
                    let mut keys: Vec<&String> = map.keys().collect();
                    keys.sort();
                    for key in keys {
                        if !crate::css_registry::is_known_property(key) {
                            out.push(LintError {
                                severity: "error".into(),
                                code: "mx-style-prop".into(),
                                message: format!(
                                    "Unsupported style property `{key}` on <{tag}>"
                                ),
                                suggestion: Some(
                                    "See the supported CSS list — use Flexbox (`display: flex`) for layout"
                                        .into(),
                                ),
                                file_path: file_path.into(),
                                line: *line,
                                col: *col,
                            });
                        }
                    }
                }
                for child in children {
                    walk(child, file_path, out);
                }
            }
            JsxNode::Fragment { children, .. } => {
                for child in children {
                    walk(child, file_path, out);
                }
            }
            JsxNode::Conditional { then_branch, else_branch, .. } => {
                for c in then_branch.iter().chain(else_branch.iter()) {
                    walk(c, file_path, out);
                }
            }
            JsxNode::List { item_template, .. } => {
                walk(item_template, file_path, out);
            }
            _ => {}
        }
    }
    for comp in &source.components {
        walk(&comp.jsx, file_path, out);
    }
}

/// Single-file component validation: unknown tags, plus prop checks
/// against locally-declared components. Cross-file imports are resolved
/// by `lint_graph`; here an imported name is accepted without prop checks
/// (the IR builder enforces those at build time).
fn lint_component_usages(source: &MxSource, file_path: &str, out: &mut Vec<LintError>) {
    let local: HashMap<&str, &crate::ast_types::MxComponent> =
        source.components.iter().map(|c| (c.name.as_str(), c)).collect();
    let mut imported: HashSet<&str> = HashSet::new();
    for imp in &source.imports {
        if let MxImportKind::Component { default, specifiers, .. } = &imp.kind {
            if let Some(d) = default {
                imported.insert(d.as_str());
            }
            for (local, _) in specifiers {
                imported.insert(local.as_str());
            }
        }
    }
    for comp in &source.components {
        lint_children_value_uses(comp, file_path, out);
        let mut uses = Vec::new();
        collect_component_uses(&comp.jsx, &mut uses);
        for u in uses {
            let Some(decl) = local.get(u.tag.as_str()) else {
                if imported.contains(u.tag.as_str()) {
                    continue;
                }
                out.push(LintError {
                    severity: "error".into(),
                    code: "mx-component-unknown".into(),
                    message: format!("Unknown component `<{}>`", u.tag),
                    suggestion: Some(format!(
                        "`{}` is not defined here and not imported — add `import {} from './...mx'`",
                        u.tag, u.tag
                    )),
                    file_path: file_path.into(),
                    line: u.line,
                    col: u.col,
                });
                continue;
            };
            check_component_children(&u, Some(decl), file_path, out);
            check_call_props(decl, &u, file_path, out);
        }
    }
}

/// Nested content is legal only when the target component declares
/// a children slot (`children: MorphChildren` and a rendered
/// `{children}`, or the untyped destructured form). Unknown targets
/// (single-file lint of an import) skip the check here — the graph
/// pass resolves the declaration and decides. The IR builder rejects
/// the same shapes; reporting here makes `morph check` fail first.
fn check_component_children(
    use_: &ComponentUse,
    decl: Option<&crate::ast_types::MxComponent>,
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    if use_.children == 0 {
        return;
    }
    let Some(decl) = decl else { return };
    if decl.accepts_children() {
        return;
    }
    out.push(LintError {
        severity: "error".into(),
        code: "mx-component-children".into(),
        message: format!("component `<{}>` does not accept children", use_.tag),
        suggestion: Some(format!(
            "Declare `children: MorphChildren` on `{0}` and render `{{children}}` inside it, or pass content through a typed prop instead",
            decl.name
        )),
        file_path: file_path.into(),
        line: use_.line,
        col: use_.col,
    });
}

/// Word-boundary search for a children accessor in code (string and
/// template literal contents are blanked first, so a class literally
/// named `children-wrap` never trips the scan).
fn children_accessor_in(src: &str, accessors: &[String]) -> Option<String> {
    let chars: Vec<char> = src.chars().collect();
    let mut code = String::with_capacity(src.len());
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' || c == '`' {
            i += 1;
            while i < chars.len() {
                let done = chars[i] == c;
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
                if done {
                    break;
                }
            }
            code.push(' ');
            continue;
        }
        code.push(c);
        i += 1;
    }
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    for acc in accessors {
        for (idx, _) in code.match_indices(acc.as_str()) {
            let before_ok =
                code[..idx].chars().next_back().is_none_or(|c| !is_ident(c) && c != '.');
            let after_ok = code[idx + acc.len()..].chars().next().is_none_or(|c| !is_ident(c));
            if before_ok && after_ok {
                return Some(acc.clone());
            }
        }
    }
    None
}

/// The children slot is substituted at compile time; reading it as a
/// JS value (condition, list source, prop value, `{children.length}`)
/// has no runtime meaning and is rejected here and in the IR builder.
fn lint_children_value_uses(
    comp: &crate::ast_types::MxComponent,
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let accessors = comp.children_accessors();
    if accessors.is_empty() {
        return;
    }
    fn report(
        src: &str,
        accessors: &[String],
        file_path: &str,
        line: usize,
        col: usize,
        out: &mut Vec<LintError>,
    ) {
        if let Some(acc) = children_accessor_in(src, accessors) {
            out.push(LintError {
                severity: "error".into(),
                code: "mx-component-children".into(),
                message: format!("`{acc}` is a compile-time children slot, not a runtime value"),
                suggestion: Some(format!(
                    "Render it directly as JSX (`{{{acc}}}`) or gate it (`{{condition && {acc}}}`)"
                )),
                file_path: file_path.into(),
                line,
                col,
            });
        }
    }
    fn walk(node: &JsxNode, accessors: &[String], file_path: &str, out: &mut Vec<LintError>) {
        match node {
            JsxNode::Element { props, children, line, col, .. } => {
                for value in props.values() {
                    let src = match value {
                        JsxPropValue::Expr(s)
                        | JsxPropValue::Template(s)
                        | JsxPropValue::Ref(s)
                        | JsxPropValue::Fn(s) => Some(s.as_str()),
                        _ => None,
                    };
                    if let Some(src) = src {
                        report(src, accessors, file_path, *line, *col, out);
                    }
                }
                for child in children {
                    walk(child, accessors, file_path, out);
                }
            }
            JsxNode::Fragment { children, .. } => {
                for child in children {
                    walk(child, accessors, file_path, out);
                }
            }
            JsxNode::Conditional { condition, then_branch, else_branch, line, col } => {
                report(condition, accessors, file_path, *line, *col, out);
                for c in then_branch.iter().chain(else_branch) {
                    walk(c, accessors, file_path, out);
                }
            }
            JsxNode::List { array_expr, key_expr, item_template, line, col, .. } => {
                report(array_expr, accessors, file_path, *line, *col, out);
                report(key_expr, accessors, file_path, *line, *col, out);
                walk(item_template, accessors, file_path, out);
            }
            JsxNode::Expression(expr) => {
                report(expr, accessors, file_path, 1, 1, out);
            }
            JsxNode::Text(_) | JsxNode::Children | JsxNode::LayoutSlot => {}
        }
    }
    walk(&comp.jsx, &accessors, file_path, out);
}

/// Shared prop validation shared by single-file and graph lints.
fn check_call_props(
    decl: &crate::ast_types::MxComponent,
    u: &ComponentUse,
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let call: Vec<&str> =
        u.props.iter().map(String::as_str).filter(|p| *p != "key" && *p != "mid").collect();
    if decl.props.is_empty() && decl.props_param.is_empty() {
        if let Some(name) = call.first() {
            out.push(LintError {
                severity: "error".into(),
                code: "mx-component-prop".into(),
                message: format!("`<{0}>` takes no props but got `{name}`", u.tag),
                suggestion: Some(format!("Declare props on `{}` to accept `{name}`", decl.name)),
                file_path: file_path.into(),
                line: u.line,
                col: u.col,
            });
        }
        return;
    }
    if decl.props.is_empty() {
        return;
    }
    for prop in &decl.props {
        // `children` is supplied as nested JSX, never as an attribute,
        // so it can never be "missing" at a call site.
        if prop.name == "children" {
            continue;
        }
        if !prop.optional && !call.contains(&prop.name.as_str()) {
            let known = decl.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
            out.push(LintError {
                severity: "error".into(),
                code: "mx-component-required".into(),
                message: format!("`<{0}>` is missing required prop `{1}`", u.tag, prop.name),
                suggestion: Some(format!("`{}` declares: {known}", decl.name)),
                file_path: file_path.into(),
                line: u.line,
                col: u.col,
            });
        }
    }
    for name in call {
        if decl.prop(name).is_none() {
            let known = decl.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
            out.push(LintError {
                severity: "error".into(),
                code: "mx-component-prop".into(),
                message: format!("Unknown prop `{name}` on `<{0}>`", u.tag),
                suggestion: Some(format!("`{}` declares: {known}", decl.name)),
                file_path: file_path.into(),
                line: u.line,
                col: u.col,
            });
        }
    }
}

/// Walk the Oxc AST to enforce scope rules for morph framework calls.
///
/// - `morphState` may only appear inside a component body.
/// - `morphShared` / `morphEvent` may only appear at module scope, exported.
/// - `morphOn` / `morphEmit` (old string-key API) are always errors, as is the
///   old `morphShared("key", init)` / `morphEvent("key")` string-key form.
fn lint_state_event_scope(source: &MxSource, content: &str, file_path: &str) -> Vec<LintError> {
    let mut components: HashSet<&str> = source.components.iter().map(|c| c.name.as_str()).collect();
    // A named default export (`export default function App`) is also a
    // component; scope checking keys anonymous default exports as "default".
    if source.components.iter().any(|c| c.is_default) {
        components.insert("default");
    }
    let offsets = build_line_offsets(content);
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, content, SourceType::from_path("file.tsx").unwrap()).parse();
    if ret.panicked {
        return Vec::new();
    }
    // `export { theme, setTheme }` exports the same bindings as an inline
    // `export const [theme, setTheme] = …`; pass that through so the scope
    // check accepts both spellings.
    let exported_locals: HashSet<&str> =
        source.named_exports.iter().map(|(local, _)| local.as_str()).collect();
    let mut out = Vec::new();
    // AST-level rules that need source positions: windowConfig shape and
    // morphEffect callback shape. Both are compile-time contracts, not
    // runtime conventions.
    lint_window_config(&ret.program, &offsets, file_path, &mut out);
    lint_effect_callbacks(&ret.program, &offsets, file_path, &mut out);
    for (start, what, hint) in local_class_conflicts(&ret.program) {
        scope_error(
            "mx-js-syntax",
            format!("{what} cannot be translated to C++"),
            hint.into(),
            file_path,
            &offsets,
            start,
            &mut out,
        );
    }
    for stmt in &ret.program.body {
        let listed = match stmt {
            Statement::VariableDeclaration(vd) => vd.declarations.iter().any(|d| {
                binding_ident_name(&d.id).is_some_and(|n| exported_locals.contains(n.as_str()))
                    || binding_array_elements(&d.id)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .any(|n| exported_locals.contains(n.as_str()))
            }),
            _ => false,
        };
        scope_stmt(stmt, &components, false, listed, 0, false, &offsets, file_path, &mut out);
    }
    lint_ref_usage(&ret.program, &components, source, &offsets, file_path, &mut out);
    out
}

/// `morphRef()` surface checks. The handle is deliberately small: only the
/// scroll metrics/methods are part of the language, scroll calls accept
/// browser-style options (`behavior`, plus `left`/`top` on `scrollTo`/
/// `scrollBy`; `block` on `scrollIntoView`), direction arguments are
/// rejected, and a handle must be declared at component-body top level so
/// codegen can emit one stable storage location per declaration.
const REF_READ_MEMBERS: &[&str] =
    &["scrollTop", "scrollLeft", "scrollWidth", "scrollHeight", "clientWidth", "clientHeight"];
const REF_METHODS: &[&str] = &["scrollTo", "scrollBy", "scrollIntoView"];

struct RefUsage<'a> {
    components: &'a HashSet<&'a str>,
    offsets: &'a [usize],
    file_path: &'a str,
    out: &'a mut Vec<LintError>,
    /// Span starts of component function/arrow expressions, so the visitor
    /// can tell component bodies from ordinary helpers.
    component_fn_starts: HashSet<u32>,
    /// `morphRef()` call spans already diagnosed (avoids duplicate reports
    /// from the declaration and the generic call walk).
    seen_calls: HashSet<u32>,
    /// Member spans that were validated as method calls.
    allowed_member_calls: HashSet<u32>,
    /// Ref names declared anywhere (member checks are name-based; component
    /// scoping is already enforced for the declarations themselves).
    handles: HashSet<String>,
    component_depth: usize,
}

impl<'a> RefUsage<'a> {
    fn collect_component_expr(&mut self, expr: &Expression<'a>) {
        match expr {
            Expression::ArrowFunctionExpression(a) => {
                self.component_fn_starts.insert(a.span.start);
            }
            Expression::FunctionExpression(f) => {
                self.component_fn_starts.insert(f.span.start);
            }
            Expression::ParenthesizedExpression(p) => self.collect_component_expr(&p.expression),
            _ => {}
        }
    }

    fn collect_component_declarations(&mut self, vd: &VariableDeclaration<'a>) {
        for d in &vd.declarations {
            let Some(name) = binding_ident_name(&d.id) else { continue };
            if !self.components.contains(name.as_str()) {
                continue;
            }
            if let Some(init) = &d.init {
                self.collect_component_expr(init);
            }
        }
    }

    fn collect_component_fns(&mut self, program: &Program<'a>) {
        for stmt in &program.body {
            match stmt {
                Statement::FunctionDeclaration(f) => {
                    if f.id.as_ref().is_some_and(|id| self.components.contains(id.name.as_str())) {
                        self.component_fn_starts.insert(f.span.start);
                    }
                }
                Statement::VariableDeclaration(vd) => self.collect_component_declarations(vd),
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::FunctionDeclaration(f) => {
                        if f.id
                            .as_ref()
                            .is_some_and(|id| self.components.contains(id.name.as_str()))
                        {
                            self.component_fn_starts.insert(f.span.start);
                        }
                    }
                    Declaration::VariableDeclaration(vd) => {
                        self.collect_component_declarations(vd);
                    }
                    _ => {}
                },
                Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        self.component_fn_starts.insert(f.span.start);
                    }
                    other => {
                        // Default-exported arrows/functions arrive as the
                        // inherited expression variants.
                        if let Some(expr) = other.as_expression() {
                            self.collect_component_expr(expr);
                        }
                    }
                },
                _ => {}
            }
        }
    }

    fn report(&mut self, code: &str, message: String, suggestion: String, start: u32) {
        scope_error(code, message, suggestion, self.file_path, self.offsets, start, self.out);
    }

    /// Validate declarations that sit directly in a component body. Only
    /// this shape feeds the ref collector in the JS walker.
    fn scan_component_body(&mut self, component: &str, statements: &[Statement<'a>]) {
        let mut seen: HashSet<String> = HashSet::new();
        for stmt in statements {
            let Statement::VariableDeclaration(vd) = stmt else { continue };
            for decl in &vd.declarations {
                let Some(Expression::CallExpression(call)) = &decl.init else { continue };
                if !is_morph_ref_call(call) {
                    continue;
                }
                self.seen_calls.insert(call.span.start);
                if !call.arguments.is_empty() {
                    self.report(
                        "mx-ref-args",
                        "`morphRef()` takes no arguments".into(),
                        "Use `const handle = morphRef()` and attach it with `ref={handle}`".into(),
                        call.span.start,
                    );
                }
                let Some(name) = binding_ident_name(&decl.id) else {
                    self.report(
                        "mx-ref-binding",
                        "`morphRef()` must be assigned to a plain identifier".into(),
                        "Destructuring and member targets are not supported".into(),
                        decl.span.start,
                    );
                    continue;
                };
                if !seen.insert(name.clone()) {
                    self.report(
                        "mx-ref-duplicate",
                        format!("Duplicate ref handle `{name}` in component `{component}`"),
                        "Declare each `morphRef()` handle only once".into(),
                        decl.span.start,
                    );
                }
                self.handles.insert(name);
            }
        }
    }

    fn check_member(&mut self, member: &StaticMemberExpression<'a>) {
        let Expression::Identifier(id) = &member.object else { return };
        if !self.handles.contains(id.name.as_str()) {
            return;
        }
        let prop = member.property.name.as_str();
        if REF_READ_MEMBERS.contains(&prop) {
            return;
        }
        if REF_METHODS.contains(&prop) {
            if !self.allowed_member_calls.contains(&member.span.start) {
                self.report(
                    "mx-ref-call",
                    format!("`{}.{prop}` is a method, not a value", id.name),
                    format!("Call it as `{}.{prop}(...)`", id.name),
                    member.span.start,
                );
            }
            return;
        }
        self.report(
            "mx-ref-member",
            format!("`{}` has no member `{prop}`", id.name),
            format!(
                "Supported reads: {}; methods: {}",
                REF_READ_MEMBERS.join(", "),
                REF_METHODS.join(", ")
            ),
            member.span.start,
        );
    }

    fn check_method_call(&mut self, call: &CallExpression<'a>) -> bool {
        let Some(member) = call.callee.as_member_expression() else { return false };
        let MemberExpression::StaticMemberExpression(member) = member else { return false };
        let Expression::Identifier(id) = &member.object else { return false };
        if !self.handles.contains(id.name.as_str()) {
            return false;
        }
        let prop = member.property.name.as_str();
        if !REF_METHODS.contains(&prop) && !REF_READ_MEMBERS.contains(&prop) {
            return false;
        }
        if REF_READ_MEMBERS.contains(&prop) {
            self.allowed_member_calls.insert(member.span.start);
            self.report(
                "mx-ref-member",
                format!("`{}.{prop}` is a property, not a method", id.name),
                format!("Read it as `{}.{prop}`", id.name),
                call.span.start,
            );
            self.visit_expression(&member.object);
            for arg in &call.arguments {
                self.visit_argument(arg);
            }
            return true;
        }
        self.allowed_member_calls.insert(member.span.start);
        match prop {
            "scrollTo" | "scrollBy" => self.check_scroll_call(call, id.name.as_str(), prop),
            "scrollIntoView" => self.check_scroll_into_view(call, id.name.as_str()),
            _ => {}
        }
        // Walk the object (and arguments through the default walker) once.
        self.visit_expression(&member.object);
        for arg in &call.arguments {
            self.visit_argument(arg);
        }
        true
    }

    fn check_behavior_value(&mut self, value: &Expression<'a>, method: &str) {
        match value {
            Expression::StringLiteral(s)
                if matches!(s.value.as_str(), "auto" | "smooth" | "instant") => {}
            _ => self.report(
                "mx-ref-option",
                format!("`{method}` `behavior` must be \"auto\", \"smooth\", or \"instant\""),
                "Use `{ behavior: \"smooth\" }` or `{ behavior: \"instant\" }`".into(),
                value.span().start,
            ),
        }
    }

    /// Validate a `scrollTo`/`scrollBy` options object. Positional keys are
    /// accepted only in the single-argument browser-style overload.
    fn check_scroll_options(
        &mut self,
        obj: &ObjectExpression<'a>,
        method: &str,
        allow_position: bool,
    ) {
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                self.report(
                    "mx-ref-args",
                    format!("`{method}` does not accept spread options"),
                    "Pass explicit options properties".into(),
                    prop.span().start,
                );
                continue;
            };
            let Some((key, key_start)) = property_key_text(&p.key) else { continue };
            match key.as_str() {
                "behavior" => self.check_behavior_value(&p.value, method),
                "left" | "top" if allow_position => {}
                _ => {
                    let supported =
                        if allow_position { "`left`, `top`, and `behavior`" } else { "`behavior`" };
                    self.report(
                        "mx-ref-option",
                        format!("Unsupported `{method}` option `{key}`"),
                        format!("Supported options: {supported}"),
                        key_start,
                    );
                }
            }
        }
    }

    fn check_scroll_call(&mut self, call: &CallExpression<'a>, receiver: &str, method: &str) {
        let args = &call.arguments;
        if args.iter().any(|arg| matches!(arg, Argument::SpreadElement(_))) {
            self.report(
                "mx-ref-args",
                format!("`{method}` does not accept spread arguments"),
                "Pass coordinates or an options object explicitly".into(),
                call.span.start,
            );
            return;
        }
        match args.len() {
            0 => self.report(
                "mx-ref-args",
                format!("`{method}` expects coordinates or an options object"),
                format!("Use `{receiver}.{method}(x, y)` or `{receiver}.{method}({{ top: 0 }})`"),
                call.span.start,
            ),
            1 => match args[0].as_expression() {
                Some(Expression::ObjectExpression(obj)) => {
                    self.check_scroll_options(obj, method, true);
                }
                _ => self.report(
                    "mx-ref-args",
                    format!("`{method}` with one argument must pass an options object"),
                    format!("Use `{receiver}.{method}({{ top: 0, behavior: \"smooth\" }})`"),
                    call.span.start,
                ),
            },
            2 | 3 => {
                if args.iter().take(2).any(|arg| {
                    matches!(arg.as_expression(), Some(Expression::ObjectExpression(_)))
                }) {
                    self.report(
                        "mx-ref-args",
                        format!(
                            "`{method}` with two arguments expects numeric coordinates"
                        ),
                        format!(
                            "Use `{receiver}.{method}(x, y)` or `{receiver}.{method}({{ top: 0, behavior: \"smooth\" }})`"
                        ),
                        args[0].span().start,
                    );
                    return;
                }
                if args.len() == 3 {
                    match args[2].as_expression() {
                        Some(Expression::ObjectExpression(obj)) => {
                            self.check_scroll_options(obj, method, false);
                        }
                        _ => self.report(
                            "mx-ref-args",
                            "scroll options must be an object literal".into(),
                            format!(
                                "Use `{receiver}.{method}(x, y, {{ behavior: \"smooth\" }})`"
                            ),
                            args[2].span().start,
                        ),
                    }
                }
            }
            _ => self.report(
                "mx-ref-args",
                format!("`{method}` takes at most 3 arguments"),
                format!(
                    "Use `{receiver}.{method}(x, y, options)`, `{receiver}.{method}(x, y)`, or `{receiver}.{method}(options)`"
                ),
                call.span.start,
            ),
        }
    }

    fn check_scroll_into_view(&mut self, call: &CallExpression<'a>, receiver: &str) {
        if call.arguments.len() > 1 {
            self.report(
                "mx-ref-args",
                "`scrollIntoView` takes at most one options object".into(),
                "Use `{ block: \"start\" | \"center\" | \"end\" | \"nearest\", behavior: \"auto\" | \"smooth\" | \"instant\" }`"
                    .into(),
                call.span.start,
            );
            return;
        }
        let Some(arg) = call.arguments.first() else { return };
        let Some(Expression::ObjectExpression(obj)) = arg.as_expression() else {
            self.report(
                "mx-ref-args",
                "`scrollIntoView` options must be an object literal".into(),
                "Use `scrollIntoView()` or `scrollIntoView({ block: \"center\" })`".into(),
                call.span.start,
            );
            return;
        };
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                self.report(
                    "mx-ref-args",
                    "`scrollIntoView` does not accept spread options".into(),
                    "Pass explicit `block` and `behavior` properties".into(),
                    prop.span().start,
                );
                continue;
            };
            let Some((key, key_start)) = property_key_text(&p.key) else { continue };
            match key.as_str() {
                "block" => match &p.value {
                    Expression::StringLiteral(s)
                        if matches!(
                            s.value.as_str(),
                            "start" | "center" | "end" | "nearest"
                        ) => {}
                    _ => self.report(
                        "mx-ref-option",
                        "`scrollIntoView` `block` must be \"start\", \"center\", \"end\", or \"nearest\""
                            .into(),
                        format!("Use `{receiver}.scrollIntoView({{ block: \"nearest\" }})`"),
                        p.value.span().start,
                    ),
                },
                "behavior" => self.check_behavior_value(&p.value, "scrollIntoView"),
                _ => {
                    let hint = match key.as_str() {
                        "inline" => {
                            "Horizontal alignment is not configurable; use `block` and `behavior`"
                        }
                        _ => "Supported options: `block` and `behavior`",
                    };
                    self.report(
                        "mx-ref-option",
                        format!("Unsupported `scrollIntoView` option `{key}`"),
                        hint.into(),
                        key_start,
                    );
                }
            }
        }
    }

    fn check_jsx(&mut self, node: &JsxNode, in_list: bool) {
        match node {
            JsxNode::Element { tag, props, children, line, col, .. } => {
                if let Some(value) = props.get("ref") {
                    let is_component = tag.chars().next().is_some_and(char::is_uppercase);
                    if is_component {
                        self.jsx_error(
                            "mx-ref-component",
                            format!("`ref` on component <{tag}> is not supported"),
                            "Attach the handle to a native element inside the component".into(),
                            *line,
                            *col,
                        );
                    } else if in_list {
                        self.jsx_error(
                            "mx-ref-list",
                            format!("`ref` on <{tag}> inside a keyed list item is not supported"),
                            "One handle cannot track many rows; move the ref outside the list"
                                .into(),
                            *line,
                            *col,
                        );
                    } else {
                        match value {
                            JsxPropValue::Ref(name) if self.handles.contains(name) => {}
                            JsxPropValue::Ref(name) => self.jsx_error(
                                "mx-ref-prop",
                                format!(
                                    "`ref={{ {name} }}` on <{tag}> does not name a `const {name} = morphRef()` in this component"
                                ),
                                "Declare the handle in the same component body".into(),
                                *line,
                                *col,
                            ),
                            _ => self.jsx_error(
                                "mx-ref-prop",
                                format!("`ref` on <{tag}> must be a bare ref handle"),
                                "Use `ref={handle}` with a `morphRef()` handle".into(),
                                *line,
                                *col,
                            ),
                        }
                    }
                }
                for child in children {
                    self.check_jsx(child, in_list);
                }
            }
            JsxNode::Fragment { children, .. } => {
                for child in children {
                    self.check_jsx(child, in_list);
                }
            }
            JsxNode::Conditional { then_branch, else_branch, .. } => {
                for child in then_branch.iter().chain(else_branch) {
                    self.check_jsx(child, in_list);
                }
            }
            JsxNode::List { item_template, .. } => self.check_jsx(item_template, true),
            _ => {}
        }
    }

    fn jsx_error(
        &mut self,
        code: &str,
        message: String,
        suggestion: String,
        line: usize,
        col: usize,
    ) {
        self.out.push(LintError {
            severity: "error".into(),
            code: code.into(),
            message,
            suggestion: Some(suggestion),
            file_path: self.file_path.into(),
            line,
            col,
        });
    }
}

fn is_morph_ref_call(call: &CallExpression<'_>) -> bool {
    matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphRef")
}

impl<'a> Visit<'a> for RefUsage<'a> {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        let is_component = self.component_fn_starts.contains(&function.span.start);
        if is_component {
            if let (Some(id), Some(body)) = (&function.id, &function.body) {
                let component = id.name.to_string();
                self.scan_component_body(&component, &body.statements);
            }
        }
        self.component_depth += usize::from(is_component);
        oxc_ast_visit::walk::walk_function(self, function, flags);
        self.component_depth -= usize::from(is_component);
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        let is_component = self.component_fn_starts.contains(&function.span.start);
        if is_component {
            if let Some(body) = function.body.as_function_body() {
                self.scan_component_body("default", &body.statements);
            }
        }
        self.component_depth += usize::from(is_component);
        oxc_ast_visit::walk::walk_arrow_function_expression(self, function);
        self.component_depth -= usize::from(is_component);
    }

    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        for d in &decl.declarations {
            let Some(Expression::CallExpression(call)) = &d.init else { continue };
            if !is_morph_ref_call(call) || self.seen_calls.contains(&call.span.start) {
                continue;
            }
            self.seen_calls.insert(call.span.start);
            self.report(
                "mx-ref-scope",
                "`morphRef()` must be declared as `const name = morphRef()` at the top level of a component"
                    .into(),
                "Move the declaration into the component body (not inside a callback, branch, or loop)"
                    .into(),
                call.span.start,
            );
        }
        oxc_ast_visit::walk::walk_variable_declaration(self, decl);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if is_morph_ref_call(call) && !self.seen_calls.contains(&call.span.start) {
            self.seen_calls.insert(call.span.start);
            self.report(
                "mx-ref-scope",
                "`morphRef()` must be assigned to a `const` at the top level of a component".into(),
                "Use `const handle = morphRef()`".into(),
                call.span.start,
            );
        }
        if self.check_method_call(call) {
            return;
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        self.check_member(member);
        oxc_ast_visit::walk::walk_static_member_expression(self, member);
    }
}

fn lint_ref_usage<'a>(
    program: &Program<'a>,
    components: &HashSet<&'a str>,
    source: &MxSource,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let mut usage = RefUsage {
        components,
        offsets,
        file_path,
        out,
        component_fn_starts: HashSet::new(),
        seen_calls: HashSet::new(),
        allowed_member_calls: HashSet::new(),
        handles: HashSet::new(),
        component_depth: 0,
    };
    usage.collect_component_fns(program);
    usage.visit_program(program);
    // JSX props need the walker's normalized prop values; visit each
    // component's tree with the declared handle names.
    let trees: Vec<&JsxNode> = source.components.iter().map(|c| &c.jsx).collect();
    for tree in trees {
        usage.check_jsx(tree, false);
    }
}

fn property_key_text(key: &PropertyKey<'_>) -> Option<(String, u32)> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some((id.name.to_string(), id.span.start)),
        PropertyKey::Identifier(id) => Some((id.name.to_string(), id.span.start)),
        PropertyKey::StringLiteral(s) => Some((s.value.to_string(), s.span.start)),
        _ => None,
    }
}

fn window_config_expected(key: &str) -> Option<&'static str> {
    match key {
        "title" | "parent" | "role" => Some("string"),
        "width" | "height" | "minWidth" | "minHeight" | "maxWidth" | "maxHeight" => Some("number"),
        "visible" | "modal" => Some("boolean"),
        _ => None,
    }
}

fn expression_type_name(expr: &Expression<'_>) -> &'static str {
    match expr {
        Expression::StringLiteral(_) => "string",
        Expression::NumericLiteral(_) => "number",
        Expression::BooleanLiteral(_) => "boolean",
        Expression::ObjectExpression(_) => "object",
        Expression::ArrayExpression(_) => "array",
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => "function",
        Expression::TemplateLiteral(_) => "template string",
        Expression::Identifier(_) => "identifier",
        Expression::CallExpression(_) => "call expression",
        _ => "expression",
    }
}

fn window_config_value_matches(key: &str, expr: &Expression<'_>) -> bool {
    // `parent: null` is the explicit spelling of "independent window"; the
    // parser leaves the default empty parent for it.
    if key == "parent" && matches!(expr, Expression::NullLiteral(_)) {
        return true;
    }
    match window_config_expected(key) {
        Some("string") => matches!(expr, Expression::StringLiteral(_)),
        Some("number") => matches!(expr, Expression::NumericLiteral(_)),
        Some("boolean") => matches!(expr, Expression::BooleanLiteral(_)),
        _ => true,
    }
}

/// `windowConfig` lowers straight into native window parameters, so keys
/// and literal value types are part of the language surface. Unknown keys
/// and coercible-looking values are rejected instead of being silently
/// ignored by the two copies of the lowering switch.
fn lint_window_config(
    program: &Program<'_>,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    for stmt in &program.body {
        let Statement::ExportDeclaration(export) = stmt else { continue };
        let Declaration::VariableDeclaration(vd) = &export.declaration else { continue };
        for decl in &vd.declarations {
            if binding_ident_name(&decl.id).as_deref() != Some("windowConfig") {
                continue;
            }
            let Some(obj) = decl.init.as_ref().and_then(window_config_object) else { continue };
            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                let Some((key, start)) = property_key_text(&p.key) else { continue };
                let (line, col) = offset_to_line_col_fast(offsets, start);
                if !WINDOW_CONFIG_KEYS.contains(&key.as_str()) {
                    let mut best: Option<(String, f64)> = None;
                    for candidate in WINDOW_CONFIG_KEYS {
                        let sim = strsim::jaro_winkler(&key, candidate);
                        if sim > 0.7 && best.as_ref().is_none_or(|(_, b)| sim > *b) {
                            best = Some(((*candidate).to_string(), sim));
                        }
                    }
                    let suggestion = match best {
                        Some((name, _)) => format!(
                            "Did you mean `{name}`? Valid keys: {}",
                            WINDOW_CONFIG_KEYS.join(", ")
                        ),
                        None => format!("Valid keys: {}", WINDOW_CONFIG_KEYS.join(", ")),
                    };
                    out.push(LintError {
                        severity: "error".into(),
                        code: "mx-windowconfig-key".into(),
                        message: format!("Unknown windowConfig key `{key}`"),
                        suggestion: Some(suggestion),
                        file_path: file_path.into(),
                        line,
                        col,
                    });
                    continue;
                }
                if !window_config_value_matches(&key, &p.value) {
                    let expected = window_config_expected(&key).unwrap_or("value");
                    out.push(LintError {
                        severity: "error".into(),
                        code: "mx-windowconfig-type".into(),
                        message: format!(
                            "windowConfig `{key}` must be a {expected}, got {}",
                            expression_type_name(&p.value)
                        ),
                        suggestion: Some(format!("Use a literal {expected} value for `{key}`")),
                        file_path: file_path.into(),
                        line,
                        col,
                    });
                } else if key == "role" {
                    if let Expression::StringLiteral(s) = &p.value {
                        let role = s.value.as_str();
                        if !role.is_empty() && !matches!(role, "default" | "dialog" | "popup") {
                            out.push(LintError {
                                severity: "error".into(),
                                code: "mx-windowconfig-type".into(),
                                message: format!(
                                    "windowConfig `role` must be \"default\", \"dialog\", or \"popup\", got \"{role}\""
                                ),
                                suggestion: Some(
                                    "Use `role: \"dialog\"` (or \"popup\"/\"default\")".into(),
                                ),
                                file_path: file_path.into(),
                                line,
                                col,
                            });
                        }
                    }
                }
            }
        }
    }
}

/// First argument shapes the effect lifter can turn into a native closure.
fn effect_callback_is_callable(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        // The effect lifter emits the callback as a standalone callable.
        // A receiver-qualified method (`cleaner.cleanup`) would need a bound
        // object, which it cannot express, so keep those out of check-clean
        // programs until codegen supports them.
        Expression::Identifier(id) => !matches!(id.name.as_str(), "undefined" | "NaN" | "Infinity"),
        // Both branches must be callable: the effect lifter stores the
        // selected value in a native closure and calls it immediately.
        Expression::ConditionalExpression(cond) => {
            effect_callback_is_callable(&cond.consequent)
                && effect_callback_is_callable(&cond.alternate)
        }
        Expression::ParenthesizedExpression(p) => effect_callback_is_callable(&p.expression),
        Expression::TSAsExpression(e) => effect_callback_is_callable(&e.expression),
        Expression::TSSatisfiesExpression(e) => effect_callback_is_callable(&e.expression),
        Expression::TSNonNullExpression(e) => effect_callback_is_callable(&e.expression),
        _ => false,
    }
}

/// Whether a callable effect callback declares parameters. The effect lifter
/// invokes the callback with no arguments, so a parameterised arrow cannot be
/// called and would fail later in C++.
fn effect_callback_has_params(expr: &Expression<'_>) -> bool {
    fn callable_has_params(params: &FormalParameters<'_>) -> bool {
        !params.items.is_empty() || params.rest.is_some()
    }
    match expr {
        Expression::ArrowFunctionExpression(a) => callable_has_params(&a.params),
        Expression::FunctionExpression(f) => callable_has_params(&f.params),
        Expression::ConditionalExpression(cond) => {
            effect_callback_has_params(&cond.consequent)
                || effect_callback_has_params(&cond.alternate)
        }
        Expression::ParenthesizedExpression(p) => effect_callback_has_params(&p.expression),
        Expression::TSAsExpression(e) => effect_callback_has_params(&e.expression),
        Expression::TSSatisfiesExpression(e) => effect_callback_has_params(&e.expression),
        Expression::TSNonNullExpression(e) => effect_callback_has_params(&e.expression),
        _ => false,
    }
}

struct EffectCallbacks {
    /// `(span, has_arg, bad_params)`
    invalid: Vec<(u32, bool, bool)>,
}

impl<'a> Visit<'a> for EffectCallbacks {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphEffect") {
            match call.arguments.first().and_then(Argument::as_expression) {
                Some(arg) => {
                    if !effect_callback_is_callable(arg) {
                        self.invalid.push((arg.span().start, true, false));
                    } else if effect_callback_has_params(arg) {
                        self.invalid.push((arg.span().start, true, true));
                    }
                }
                None => self.invalid.push((call.span.start, false, false)),
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }
}

fn lint_effect_callbacks(
    program: &Program<'_>,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let mut v = EffectCallbacks { invalid: Vec::new() };
    v.visit_program(program);
    for (start, has_arg, bad_params) in v.invalid {
        let (line, col) = offset_to_line_col_fast(offsets, start);
        let (message, suggestion) = if bad_params {
            (
                "`morphEffect` callback must take no parameters".to_string(),
                "Remove the callback parameter; effects run after render with no arguments"
                    .to_string(),
            )
        } else {
            (
                "`morphEffect` first argument must be a function".to_string(),
                if has_arg {
                    "Pass `morphEffect(() => { ... }, [deps])` instead of calling the function"
                        .to_string()
                } else {
                    "Pass `morphEffect(() => { ... }, [deps])`".to_string()
                },
            )
        };
        out.push(LintError {
            severity: "error".into(),
            code: "mx-effect-cb".into(),
            message,
            suggestion: Some(suggestion),
            file_path: file_path.into(),
            line,
            col,
        });
    }
}

/// State initializer shapes the signal emitter implements: plain data
/// literals only. Anything else becomes `Signal<auto>` (or references
/// names invisible in component scope) and fails C++ compile.
fn is_plain_state_init(expr: &Expression) -> bool {
    match expr {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_) => true,
        Expression::ArrayExpression(arr) => arr.elements.iter().all(|e| match e.as_expression() {
            Some(inner) => is_plain_state_init(inner),
            // Holes and spreads have no literal initializer form.
            None => false,
        }),
        // Negative integer literals (`-5`); anything else unary breaks.
        Expression::UnaryExpression(u) => {
            matches!(u.operator, UnaryOperator::UnaryNegation)
                && matches!(&u.argument, Expression::NumericLiteral(_))
        }
        _ => false,
    }
}

/// Shared shape check for `morphState`/`morphShared` initializers.
/// Returns silently when there is nothing to check (arity errors are
/// reported by the caller's own rule).
fn check_state_init(
    call: &CallExpression,
    file_path: &str,
    offsets: &[usize],
    out: &mut Vec<LintError>,
) {
    let Some(arg) = call.arguments.first().and_then(|a| a.as_expression()) else {
        return;
    };
    if is_plain_state_init(arg) {
        return;
    }
    let (hint, what) = match arg {
        Expression::ObjectExpression(_) => {
            ("use one morphState per field instead of an object", "object state initializers")
        }
        Expression::Identifier(_) => {
            ("initialize with a literal value instead of a variable", "variable state initializers")
        }
        _ => (
            "initialize with a plain literal (string, number, boolean, or array of literals)",
            "non-literal state initializers",
        ),
    };
    scope_error(
        "mx-state-init",
        format!("{what} cannot be translated to C++"),
        hint.into(),
        file_path,
        offsets,
        arg.span().start,
        out,
    );
}

/// `const [value, setValue] = morphState(...)`: array pattern, at least
/// two plain identifier elements. Anything else on a state call breaks
/// the syntactic wiring codegen depends on.
fn is_state_pair(pat: &BindingPattern) -> bool {
    if let BindingPattern::ArrayPattern(a) = pat {
        a.elements.len() >= 2
            && a.elements.iter().all(|e| matches!(e, Some(BindingPattern::BindingIdentifier(_))))
    } else {
        false
    }
}

/// Name of a simple identifier binding, if the pattern is a plain identifier.
fn binding_ident_name(bp: &BindingPattern) -> Option<String> {
    if let BindingPattern::BindingIdentifier(id) = bp {
        Some(id.name.to_string())
    } else {
        None
    }
}

/// Identifier names bound by an array pattern (`[a, b]`), holes included as
/// `None`.
fn binding_array_elements(bp: &BindingPattern) -> Option<Vec<Option<String>>> {
    if let BindingPattern::ArrayPattern(arr) = bp {
        Some(arr.elements.iter().map(|e| e.as_ref().and_then(binding_ident_name)).collect())
    } else {
        None
    }
}

fn scope_error(
    code: &str,
    message: String,
    suggestion: String,
    file_path: &str,
    offsets: &[usize],
    span_start: u32,
    out: &mut Vec<LintError>,
) {
    let (line, col) = offset_to_line_col_fast(offsets, span_start);
    out.push(LintError {
        severity: "error".into(),
        code: code.into(),
        message,
        suggestion: Some(suggestion),
        file_path: file_path.into(),
        line,
        col,
    });
}

/// `morphEffect(...)` calls nested anywhere inside one top-level statement.
/// Effects lift to one native closure per component at a fixed build-time
/// point; inside a branch/loop there is no lift point and the call reaches
/// codegen as an unknown function (mx-effect-nested).
#[derive(Default)]
struct NestedEffectCalls {
    spans: Vec<u32>,
}

impl<'a> Visit<'a> for NestedEffectCalls {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &call.callee {
            if id.name.as_str() == "morphEffect" {
                self.spans.push(call.span.start);
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }
}

fn is_morph_effect_call(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::CallExpression(call)
            if matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphEffect")
    )
}

/// Report every `morphEffect` call in a component-body statement that is
/// not itself the supported top-level form. A top-level `morphEffect(...)`
/// statement still gets scanned *inside* its arguments, so a nested effect
/// in its callback is caught too.
fn check_nested_effects(
    stmt: &Statement,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let mut finder = NestedEffectCalls::default();
    match stmt {
        Statement::ExpressionStatement(es) if is_morph_effect_call(&es.expression) => {
            if let Expression::CallExpression(call) = &es.expression {
                for arg in &call.arguments {
                    finder.visit_argument(arg);
                }
            }
        }
        _ => finder.visit_statement(stmt),
    }
    report_nested_effects(finder.spans, offsets, file_path, out);
}

fn report_nested_effects(
    spans: Vec<u32>,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    for start in spans {
        scope_error(
            "mx-effect-nested",
            "`morphEffect` must be a top-level statement of the component body".into(),
            "Move the effect out of the branch/loop and guard its work with `if` on state".into(),
            file_path,
            offsets,
            start,
            out,
        );
    }
}

/// `morphState(...)` calls nested anywhere inside one top-level component
/// statement. State is collected only from top-level `const [value, setter]`
/// declarations; nested calls have no instance slot and would otherwise leak
/// into C++ as an unknown function (mx-state-scope).
#[derive(Default)]
struct NestedStateCalls {
    spans: Vec<u32>,
}

impl<'a> Visit<'a> for NestedStateCalls {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphState") {
            self.spans.push(call.span.start);
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }
}

fn is_morph_state_call(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::CallExpression(call)
            if matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphState")
    )
}

/// A top-level declarator whose initializer *is* the state call is the one
/// supported shape; deeper calls (including in the same statement) are
/// rejected. Pattern/init shape is handled by `mx-state-pattern` and
/// `mx-state-init`, so skip the statement here to avoid duplicate errors.
fn is_top_level_state_declaration(stmt: &Statement) -> bool {
    let Statement::VariableDeclaration(vd) = stmt else {
        return false;
    };
    vd.declarations.iter().any(|decl| decl.init.as_ref().is_some_and(is_morph_state_call))
}

fn check_nested_states(
    stmt: &Statement,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    if is_top_level_state_declaration(stmt) {
        return;
    }
    let mut finder = NestedStateCalls::default();
    finder.visit_statement(stmt);
    for start in finder.spans {
        scope_error(
            "mx-state-scope",
            "`morphState` must be a top-level declaration in the component body".into(),
            "Move `const [value, setValue] = morphState(...)` to the top level of the component; use `morphShared` for module-level state".into(),
            file_path,
            offsets,
            start,
            out,
        );
    }
}

fn scope_stmt(
    stmt: &Statement,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    body_top: bool,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match stmt {
        Statement::ExportDefaultDeclaration(d) => {
            let decl_in_comp = components.contains("default") || in_component;
            match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    scope_function(
                        f,
                        components,
                        decl_in_comp,
                        func_depth,
                        decl_in_comp,
                        offsets,
                        file_path,
                        out,
                    );
                }
                ExportDefaultDeclarationKind::ArrowFunctionExpression(a) => {
                    scope_arrow(
                        a,
                        components,
                        decl_in_comp,
                        func_depth,
                        decl_in_comp,
                        offsets,
                        file_path,
                        out,
                    );
                }
                ExportDefaultDeclarationKind::FunctionExpression(f) => {
                    scope_function(
                        f,
                        components,
                        decl_in_comp,
                        func_depth,
                        decl_in_comp,
                        offsets,
                        file_path,
                        out,
                    );
                }
                ExportDefaultDeclarationKind::ParenthesizedExpression(p) => match &p.expression {
                    Expression::ArrowFunctionExpression(a) => {
                        scope_arrow(
                            a,
                            components,
                            decl_in_comp,
                            func_depth,
                            decl_in_comp,
                            offsets,
                            file_path,
                            out,
                        );
                    }
                    Expression::FunctionExpression(f) => {
                        scope_function(
                            f,
                            components,
                            decl_in_comp,
                            func_depth,
                            decl_in_comp,
                            offsets,
                            file_path,
                            out,
                        );
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        Statement::ExportDeclaration(d) => walk_declaration(
            &d.declaration,
            components,
            in_component,
            true,
            func_depth,
            false,
            offsets,
            file_path,
            out,
        ),
        Statement::FunctionDeclaration(f) => {
            let is_comp = f.id.as_ref().is_some_and(|id| components.contains(id.name.as_str()));
            scope_function(
                f,
                components,
                in_component || is_comp,
                func_depth,
                is_comp,
                offsets,
                file_path,
                out,
            );
        }
        Statement::VariableDeclaration(vd) => {
            for decl in &vd.declarations {
                scope_declarator(
                    decl,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    body_top,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Statement::ExpressionStatement(es) => scope_expr(
            &es.expression,
            components,
            in_component,
            in_export,
            func_depth,
            offsets,
            file_path,
            out,
        ),
        Statement::ReturnStatement(ret) => {
            if let Some(arg) = &ret.argument {
                scope_expr(
                    arg,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Statement::BlockStatement(blk) => {
            for s in &blk.body {
                scope_stmt(
                    s,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    false,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Statement::IfStatement(cond) => {
            scope_expr(
                &cond.test,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_stmt(
                &cond.consequent,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
            if let Some(alt) = &cond.alternate {
                scope_stmt(
                    alt,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    false,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Statement::ForStatement(f) => {
            if let Some(init) = &f.init {
                scope_for_init(
                    init,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            if let Some(test) = &f.test {
                scope_expr(
                    test,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            if let Some(upd) = &f.update {
                scope_expr(
                    upd,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            scope_stmt(
                &f.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        Statement::ForInStatement(f) => {
            scope_for_left(
                &f.left,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &f.right,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_stmt(
                &f.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        Statement::ForOfStatement(f) => {
            scope_for_left(
                &f.left,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &f.right,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_stmt(
                &f.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        Statement::WhileStatement(w) => {
            scope_expr(
                &w.test,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_stmt(
                &w.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        Statement::DoWhileStatement(dw) => {
            scope_stmt(
                &dw.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &dw.test,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Statement::SwitchStatement(s) => {
            scope_expr(
                &s.discriminant,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            for c in &s.cases {
                if let Some(t) = &c.test {
                    scope_expr(
                        t,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        offsets,
                        file_path,
                        out,
                    );
                }
                for st in &c.consequent {
                    scope_stmt(
                        st,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        false,
                        offsets,
                        file_path,
                        out,
                    );
                }
            }
        }
        Statement::LabeledStatement(l) => {
            scope_stmt(
                &l.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        Statement::ThrowStatement(t) => {
            scope_expr(
                &t.argument,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Statement::WithStatement(w) => {
            scope_expr(
                &w.object,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_stmt(
                &w.body,
                components,
                in_component,
                in_export,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        Statement::ClassDeclaration(c) => {
            let before = out.len();
            scope_class(
                c,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            // A class declared directly in a component body is dropped by
            // the component body-flow splitter; its C++ type cannot be
            // carried into the component's reactive consts. Report it
            // unless a more specific class error already fired.
            if in_component && func_depth == 1 && out.len() == before {
                scope_error(
                    "mx-js-syntax",
                    "class declarations inside a component body are not supported".into(),
                    "Declare the class at module scope, or move it into a helper function called by the component".into(),
                    file_path,
                    offsets,
                    c.span.start,
                    out,
                );
            }
        }
        Statement::TryStatement(t) => {
            for s in &t.block.body {
                scope_stmt(
                    s,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    false,
                    offsets,
                    file_path,
                    out,
                );
            }
            if let Some(h) = &t.handler {
                for s in &h.body.body {
                    scope_stmt(
                        s,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        false,
                        offsets,
                        file_path,
                        out,
                    );
                }
            }
            if let Some(fin) = &t.finalizer {
                for s in &fin.body {
                    scope_stmt(
                        s,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        false,
                        offsets,
                        file_path,
                        out,
                    );
                }
            }
        }
        _ => {}
    }
}

fn walk_declaration(
    decl: &Declaration,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    body_top: bool,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    scope_declaration(
        decl,
        components,
        in_component,
        in_export,
        func_depth,
        body_top,
        offsets,
        file_path,
        out,
    );
}

fn scope_declaration(
    decl: &Declaration,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    body_top: bool,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match decl {
        Declaration::FunctionDeclaration(f) => {
            let is_comp = f.id.as_ref().is_some_and(|id| components.contains(id.name.as_str()));
            scope_function(
                f,
                components,
                in_component || is_comp,
                func_depth,
                is_comp,
                offsets,
                file_path,
                out,
            );
        }
        Declaration::VariableDeclaration(vd) => {
            for d in &vd.declarations {
                scope_declarator(
                    d,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    body_top,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        _ => {}
    }
}

fn scope_declarator(
    decl: &VariableDeclarator,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    body_top: bool,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let Some(init) = &decl.init else { return };
    let owned_name = binding_ident_name(&decl.id).unwrap_or_default();
    // Destructuring at the top of a component body never reaches codegen:
    // only plain-identifier consts become reactive lambdas (and the
    // two-name morphState pair becomes a signal). Anything else drops its
    // bindings — flag it where it stands. Loop heads and nested blocks
    // translate wholesale and stay quiet.
    if body_top && in_component {
        // State calls have their own pair-shape rule; everything else
        // with a pattern never reaches codegen.
        let mut is_state_call = false;
        if let Expression::CallExpression(call) = init {
            if let Expression::Identifier(id) = &call.callee {
                let n = id.name.as_str();
                is_state_call = n == "morphState" || n == "morphShared" || n == "morphEvent";
            }
        }
        if is_state_call {
            // State calls must be `[value, setValue]` pairs: whole-tuple,
            // single, spread and object shapes all break the wiring.
            if !is_state_pair(&decl.id) {
                scope_error(
                    "mx-state-pattern",
                    "`morphState` must be destructured as `const [value, setValue] = morphState(...)`".into(),
                    "Use array destructuring with exactly two bindings".into(),
                    file_path,
                    offsets,
                    decl.span.start,
                    out,
                );
            }
        }
    }
    // Destructuring defaults can hide calls (`const { a = morphState(0) } = x`)
    // so the pattern is walked for value positions as well as bindings.
    scope_binding_pattern(
        &decl.id,
        components,
        in_component,
        in_export,
        func_depth,
        offsets,
        file_path,
        out,
    );
    // A component-arrow declarator gets `in_component=true` for its body
    // (morphState is legal there). Other initializers are plain expressions.
    if let Expression::ArrowFunctionExpression(a) = init {
        let is_arrow_comp = !owned_name.is_empty() && components.contains(owned_name.as_str());
        scope_arrow(
            a,
            components,
            in_component || is_arrow_comp,
            func_depth,
            is_arrow_comp,
            offsets,
            file_path,
            out,
        );
    } else if let Expression::FunctionExpression(f) = init {
        // `const App = function () { … }` is the same component as the
        // arrow spelling, so its body allows framework state calls.
        let is_fn_comp = !owned_name.is_empty() && components.contains(owned_name.as_str());
        scope_function(
            f,
            components,
            in_component || is_fn_comp,
            func_depth,
            is_fn_comp,
            offsets,
            file_path,
            out,
        );
    } else {
        scope_expr(init, components, in_component, in_export, func_depth, offsets, file_path, out);
    }
}

fn scope_function(
    f: &Function,
    components: &HashSet<&str>,
    in_component: bool,
    func_depth: usize,
    body_top: bool,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    if let Some(body) = &f.body {
        for s in &body.statements {
            if in_component && body_top {
                check_nested_effects(s, offsets, file_path, out);
                check_nested_states(s, offsets, file_path, out);
            }
            scope_stmt(
                s,
                components,
                in_component,
                false,
                func_depth + 1,
                body_top,
                offsets,
                file_path,
                out,
            );
        }
    }
}

fn scope_arrow(
    a: &ArrowFunctionExpression,
    components: &HashSet<&str>,
    in_component: bool,
    func_depth: usize,
    body_top: bool,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    if let Some(body) = a.body.as_function_body() {
        for s in &body.statements {
            if in_component && body_top {
                check_nested_effects(s, offsets, file_path, out);
                check_nested_states(s, offsets, file_path, out);
            }
            scope_stmt(
                s,
                components,
                in_component,
                false,
                func_depth + 1,
                body_top,
                offsets,
                file_path,
                out,
            );
        }
    } else if let Some(expr) = a.body.as_expression() {
        if in_component && body_top {
            let mut finder = NestedEffectCalls::default();
            finder.visit_expression(expr);
            report_nested_effects(finder.spans, offsets, file_path, out);

            let mut state_finder = NestedStateCalls::default();
            state_finder.visit_expression(expr);
            for start in state_finder.spans {
                scope_error(
                    "mx-state-scope",
                    "`morphState` must be a top-level declaration in the component body".into(),
                    "Move `const [value, setValue] = morphState(...)` to the top level of the component; use `morphShared` for module-level state".into(),
                    file_path,
                    offsets,
                    start,
                    out,
                );
            }
        }
        scope_expr(expr, components, in_component, false, func_depth + 1, offsets, file_path, out);
    }
}

fn scope_for_init(
    init: &ForStatementInit,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match init {
        ForStatementInit::VariableDeclaration(vd) => {
            for d in &vd.declarations {
                scope_declarator(
                    d,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    false,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        _ => {
            if let Some(e) = init.as_expression() {
                scope_expr(
                    e,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
}

fn scope_for_left(
    left: &ForStatementLeft,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match left {
        ForStatementLeft::VariableDeclaration(vd) => {
            for d in &vd.declarations {
                scope_declarator(
                    d,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    false,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        _ => {
            if let Some(at) = left.as_assignment_target() {
                scope_assignment_target(
                    at,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
}

fn scope_assignment_target(
    at: &AssignmentTarget,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    // Simple targets: identifiers, member expressions, or TS casts.
    match at {
        AssignmentTarget::AssignmentTargetIdentifier(id) => {
            let _ = id;
        }
        AssignmentTarget::TSAsExpression(e) => {
            scope_expr(
                &e.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        AssignmentTarget::TSNonNullExpression(e) => {
            scope_expr(
                &e.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        _ => {
            if let Some(me) = at.as_member_expression() {
                scope_member(
                    me,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
}

fn scope_simple_assignment_target(
    at: &SimpleAssignmentTarget,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match at {
        SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
            let _ = id;
        }
        SimpleAssignmentTarget::TSAsExpression(e) => {
            scope_expr(
                &e.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        SimpleAssignmentTarget::TSNonNullExpression(e) => {
            scope_expr(
                &e.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        _ => {
            if let Some(me) = at.as_member_expression() {
                scope_member(
                    me,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
}

fn scope_member(
    me: &MemberExpression,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match me {
        MemberExpression::StaticMemberExpression(s) => {
            scope_expr(
                &s.object,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        MemberExpression::ComputedMemberExpression(c) => {
            scope_expr(
                &c.object,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &c.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        MemberExpression::PrivateFieldExpression(p) => {
            scope_expr(
                &p.object,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
    }
}

fn scope_chain_element(
    el: &ChainElement,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match el {
        ChainElement::CallExpression(call) => {
            check_scope_call(call, in_component, in_export, func_depth, offsets, file_path, out);
            for arg in &call.arguments {
                scope_call_arg(
                    arg,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            scope_expr(
                &call.callee,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        ChainElement::TSNonNullExpression(e) => {
            // Recurse generally: `(morphState(0))!` is a call, not a member.
            scope_expr(
                &e.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        _ => {
            if let Some(me) = el.as_member_expression() {
                scope_member(
                    me,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
}

/// Walk a binding pattern's *value* positions: destructuring defaults
/// (`const { a = morphState(0) } = x`) and computed keys (`const { [k]: v } = x`)
/// can hide framework calls. Plain identifiers bind, they are not visited.
fn scope_binding_pattern(
    pat: &BindingPattern,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match pat {
        BindingPattern::BindingIdentifier(_) => {}
        BindingPattern::ObjectPattern(o) => {
            for p in &o.properties {
                if let Some(e) = p.key.as_expression() {
                    scope_expr(
                        e,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        offsets,
                        file_path,
                        out,
                    );
                }
                scope_binding_pattern(
                    &p.value,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            if let Some(r) = &o.rest {
                scope_binding_pattern(
                    &r.argument,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for p in a.elements.iter().flatten() {
                scope_binding_pattern(
                    p,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            if let Some(r) = &a.rest {
                scope_binding_pattern(
                    &r.argument,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        BindingPattern::AssignmentPattern(a) => {
            scope_binding_pattern(
                &a.left,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &a.right,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
    }
}

/// Walk one call argument, including spread (`f(...morphShared(0))`).
/// `as_expression` skips spread elements, so they need their own arm.
fn scope_call_arg(
    arg: &Argument,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match arg {
        Argument::SpreadElement(s) => {
            scope_expr(
                &s.argument,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        _ => {
            if let Some(e) = arg.as_expression() {
                scope_expr(
                    e,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
}

/// Walk a class (declaration or expression): heritage, computed keys,
/// decorators, method bodies, property initializers and static blocks.
/// Methods count as function boundaries, like plain nested functions.
fn scope_decorator(
    d: &Decorator,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    scope_expr(
        &d.expression,
        components,
        in_component,
        in_export,
        func_depth,
        offsets,
        file_path,
        out,
    );
}

/// Walk a class (declaration or expression): heritage, computed keys,
/// decorators, method bodies, property initializers and static blocks.
/// Methods count as function boundaries, like plain nested functions.
fn scope_class(
    c: &Class,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    for d in &c.decorators {
        scope_decorator(
            d,
            components,
            in_component,
            in_export,
            func_depth,
            offsets,
            file_path,
            out,
        );
    }
    if let Some(h) = &c.heritage {
        scope_expr(
            &h.expression,
            components,
            in_component,
            in_export,
            func_depth,
            offsets,
            file_path,
            out,
        );
    }
    for el in &c.body.body {
        scope_class_element(
            el,
            components,
            in_component,
            in_export,
            func_depth,
            offsets,
            file_path,
            out,
        );
    }
}

/// One class-body element: method bodies count as function boundaries,
/// property initializers and static blocks are value positions.
fn scope_class_element(
    el: &ClassElement,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match el {
        ClassElement::MethodDefinition(m) => {
            for d in &m.decorators {
                scope_decorator(
                    d,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            if let Some(e) = m.key.as_expression() {
                scope_expr(
                    e,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            scope_function(
                &m.value,
                components,
                in_component,
                func_depth,
                false,
                offsets,
                file_path,
                out,
            );
        }
        ClassElement::PropertyDefinition(p) => {
            scope_class_field(
                &p.decorators,
                &p.key,
                p.value.as_ref(),
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        ClassElement::StaticBlock(b) => {
            for s in &b.body {
                scope_stmt(
                    s,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    false,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        // Index signatures are type-only (`[k: string]: T`) — no value positions.
        ClassElement::TSIndexSignature(_) => {}
        ClassElement::AccessorProperty(a) => {
            scope_class_field(
                &a.decorators,
                &a.key,
                a.value.as_ref(),
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
    }
}

/// Shared field shape behind property and accessor definitions:
/// decorators, a possibly-computed key and an optional initializer.
fn scope_class_field(
    decorators: &[Decorator],
    key: &PropertyKey,
    value: Option<&Expression>,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    for d in decorators {
        scope_decorator(
            d,
            components,
            in_component,
            in_export,
            func_depth,
            offsets,
            file_path,
            out,
        );
    }
    if let Some(e) = key.as_expression() {
        scope_expr(e, components, in_component, in_export, func_depth, offsets, file_path, out);
    }
    if let Some(v) = value {
        scope_expr(v, components, in_component, in_export, func_depth, offsets, file_path, out);
    }
}

/// Walk JSX for framework calls in attribute values and expression
/// containers (`onClick={() => morphState(0)}`). Tag/prop *validation*
/// lives in `lint_jsx`; this only tracks call placement scope.
fn scope_jsx_expression(
    expr: &JSXExpression,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    if let Some(e) = expr.as_expression() {
        scope_expr(e, components, in_component, in_export, func_depth, offsets, file_path, out);
    }
}

fn scope_jsx_child(
    child: &JSXChild,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match child {
        JSXChild::Element(el) => {
            scope_jsx_element(
                el,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        JSXChild::Fragment(f) => {
            for c in &f.children {
                scope_jsx_child(
                    c,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        JSXChild::ExpressionContainer(c) => {
            scope_jsx_expression(
                &c.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        JSXChild::Spread(s) => {
            scope_expr(
                &s.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        JSXChild::Text(_) => {}
    }
}

fn scope_jsx_element(
    el: &JSXElement,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    for attr in &el.opening_element.attributes {
        match attr {
            JSXAttributeItem::Attribute(a) => {
                if let Some(v) = &a.value {
                    match v {
                        JSXAttributeValue::ExpressionContainer(c) => {
                            scope_jsx_expression(
                                &c.expression,
                                components,
                                in_component,
                                in_export,
                                func_depth,
                                offsets,
                                file_path,
                                out,
                            );
                        }
                        JSXAttributeValue::Element(e) => {
                            scope_jsx_element(
                                e,
                                components,
                                in_component,
                                in_export,
                                func_depth,
                                offsets,
                                file_path,
                                out,
                            );
                        }
                        JSXAttributeValue::Fragment(f) => {
                            for c in &f.children {
                                scope_jsx_child(
                                    c,
                                    components,
                                    in_component,
                                    in_export,
                                    func_depth,
                                    offsets,
                                    file_path,
                                    out,
                                );
                            }
                        }
                        JSXAttributeValue::StringLiteral(_) => {}
                    }
                }
            }
            JSXAttributeItem::SpreadAttribute(s) => {
                scope_expr(
                    &s.argument,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
    }
    for child in &el.children {
        scope_jsx_child(
            child,
            components,
            in_component,
            in_export,
            func_depth,
            offsets,
            file_path,
            out,
        );
    }
}

fn scope_expr(
    expr: &Expression,
    components: &HashSet<&str>,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    match expr {
        Expression::CallExpression(call) => {
            check_scope_call(call, in_component, in_export, func_depth, offsets, file_path, out);
            for arg in &call.arguments {
                scope_call_arg(
                    arg,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
            scope_expr(
                &call.callee,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::ArrowFunctionExpression(a) => {
            scope_arrow(a, components, in_component, func_depth, false, offsets, file_path, out);
        }
        Expression::FunctionExpression(f) => {
            scope_function(f, components, in_component, func_depth, false, offsets, file_path, out);
        }
        Expression::ParenthesizedExpression(pe) => {
            scope_expr(
                &pe.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::ConditionalExpression(c) => {
            scope_expr(
                &c.test,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &c.consequent,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &c.alternate,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::LogicalExpression(l) => {
            scope_expr(
                &l.left,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &l.right,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::BinaryExpression(b) => {
            scope_expr(
                &b.left,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &b.right,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::AssignmentExpression(ae) => {
            scope_assignment_target(
                &ae.left,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            scope_expr(
                &ae.right,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::UnaryExpression(u) => {
            scope_expr(
                &u.argument,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::UpdateExpression(up) => {
            scope_simple_assignment_target(
                &up.argument,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::TemplateLiteral(t) => {
            for e in &t.expressions {
                scope_expr(
                    e,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::TaggedTemplateExpression(tt) => {
            scope_expr(
                &tt.tag,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            for e in &tt.quasi.expressions {
                scope_expr(
                    e,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::ArrayExpression(arr) => {
            for e in &arr.elements {
                if let Some(e) = e.as_expression() {
                    scope_expr(
                        e,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        offsets,
                        file_path,
                        out,
                    );
                }
            }
        }
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = prop {
                    scope_expr(
                        &p.value,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        offsets,
                        file_path,
                        out,
                    );
                } else if let ObjectPropertyKind::SpreadProperty(sp) = prop {
                    scope_expr(
                        &sp.argument,
                        components,
                        in_component,
                        in_export,
                        func_depth,
                        offsets,
                        file_path,
                        out,
                    );
                }
            }
        }
        Expression::NewExpression(ne) => {
            // The callee is a call position too (`new (morphState(0))()`).
            scope_expr(
                &ne.callee,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            for arg in &ne.arguments {
                scope_call_arg(
                    arg,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::SequenceExpression(seq) => {
            for e in &seq.expressions {
                scope_expr(
                    e,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::ChainExpression(ch) => {
            scope_chain_element(
                &ch.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::AwaitExpression(a) => {
            scope_expr(
                &a.argument,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::YieldExpression(y) => {
            if let Some(a) = &y.argument {
                scope_expr(
                    a,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::ImportExpression(ie) => {
            scope_expr(
                &ie.source,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
            if let Some(o) = &ie.options {
                scope_expr(
                    o,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::JSXElement(el) => {
            scope_jsx_element(
                el,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::JSXFragment(f) => {
            for c in &f.children {
                scope_jsx_child(
                    c,
                    components,
                    in_component,
                    in_export,
                    func_depth,
                    offsets,
                    file_path,
                    out,
                );
            }
        }
        Expression::ClassExpression(c) => {
            scope_class(
                c,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::TSAsExpression(a) => {
            scope_expr(
                &a.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        Expression::TSNonNullExpression(nn) => {
            scope_expr(
                &nn.expression,
                components,
                in_component,
                in_export,
                func_depth,
                offsets,
                file_path,
                out,
            );
        }
        _ => {
            if let Some(me) = expr.as_member_expression() {
                match me {
                    MemberExpression::StaticMemberExpression(s) => {
                        scope_expr(
                            &s.object,
                            components,
                            in_component,
                            in_export,
                            func_depth,
                            offsets,
                            file_path,
                            out,
                        );
                    }
                    MemberExpression::ComputedMemberExpression(c) => {
                        scope_expr(
                            &c.object,
                            components,
                            in_component,
                            in_export,
                            func_depth,
                            offsets,
                            file_path,
                            out,
                        );
                        scope_expr(
                            &c.expression,
                            components,
                            in_component,
                            in_export,
                            func_depth,
                            offsets,
                            file_path,
                            out,
                        );
                    }
                    MemberExpression::PrivateFieldExpression(p) => {
                        scope_expr(
                            &p.object,
                            components,
                            in_component,
                            in_export,
                            func_depth,
                            offsets,
                            file_path,
                            out,
                        );
                    }
                }
            }
        }
    }
}

fn check_scope_call(
    call: &CallExpression,
    in_component: bool,
    in_export: bool,
    func_depth: usize,
    offsets: &[usize],
    file_path: &str,
    out: &mut Vec<LintError>,
) {
    let Expression::Identifier(id) = &call.callee else { return };
    let name = id.name.as_str();
    let start = call.span.start;
    match name {
        "morphState" => {
            if !in_component {
                scope_error(
                    "mx-state-scope",
                    "`morphState` may only be called inside a component body"
                        .into(),
                    "Move the `const [value, setValue] = morphState(...)` declaration into a component".into(),
                    file_path, offsets, start, out,
                );
            }
            check_state_init(call, file_path, offsets, out);
        }
        "morphShared" => {
            if call.arguments.len() != 1 {
                scope_error(
                    "mx-api-removed",
                    "`morphShared` now takes a single initial value (string keys removed)".into(),
                    "Use `export const [value, setValue] = morphShared<T>(initialValue)` at module scope".into(),
                    file_path, offsets, start, out,
                );
            } else if in_component || func_depth > 0 {
                scope_error(
                    "mx-shared-scope",
                    "`morphShared` may only appear at module scope".into(),
                    "Move `export const [value, setValue] = morphShared(...)` to the top of the file".into(),
                    file_path, offsets, start, out,
                );
            } else if !in_export {
                scope_error(
                    "mx-shared-scope",
                    "`morphShared` must be exported to be shared across modules".into(),
                    "Add `export` to the `const [value, setValue] = morphShared(...)` binding"
                        .into(),
                    file_path,
                    offsets,
                    start,
                    out,
                );
            } else {
                check_state_init(call, file_path, offsets, out);
            }
        }
        "morphEvent" => {
            if !call.arguments.is_empty() {
                scope_error(
                    "mx-api-removed",
                    "`morphEvent` no longer takes arguments (string keys removed)".into(),
                    "Use `export const ev = morphEvent<T>()` at module scope".into(),
                    file_path,
                    offsets,
                    start,
                    out,
                );
            } else if in_component || func_depth > 0 {
                scope_error(
                    "mx-event-scope",
                    "`morphEvent` may only appear at module scope".into(),
                    "Move `export const ev = morphEvent(...)` to the top of the file".into(),
                    file_path,
                    offsets,
                    start,
                    out,
                );
            } else if !in_export {
                scope_error(
                    "mx-event-scope",
                    "`morphEvent` must be exported to be shared across modules".into(),
                    "Add `export` to the `const ev = morphEvent<T>()` binding".into(),
                    file_path,
                    offsets,
                    start,
                    out,
                );
            }
        }
        "morphOn" => {
            scope_error(
                "mx-api-removed",
                "`morphOn` was removed — use `eventName.on(handler)` on an exported event".into(),
                "Substitute `morphOn(key, fn)` with `ev.on(fn)` on a `morphEvent` binding".into(),
                file_path,
                offsets,
                start,
                out,
            );
        }
        "morphEmit" => {
            scope_error(
                "mx-api-removed",
                "`morphEmit` was removed — use `eventName.emit(payload)` on an exported event".into(),
                "Substitute `morphEmit(key, payload)` with `ev.emit(payload)` on a `morphEvent` binding".into(),
                file_path, offsets, start, out,
            );
        }
        _ => {}
    }
}

/// Cross-file component validation over a resolved module graph.
///
/// Mirrors the IR builder's `resolve_component` + `bind_props` so `morph
/// check` surfaces unknown components and prop mismatches with file/line
/// before an expensive native compile.
pub fn lint_graph(graph: &crate::resolve::ModuleGraph) -> Vec<LintError> {
    let mut out = Vec::new();
    // mx-naming: lowercase `[a-z0-9_]` segments + no normalized collisions.
    // Namespaces resolve against the graph's source root so route graphs
    // (rebased to `src/`) accept shared `src/components/…` imports.
    {
        let mut seen: HashMap<String, String> = HashMap::new();
        for mod_path in graph.all_paths() {
            let file = mod_path.display().to_string();
            match graph.ns_path(mod_path) {
                Err(msg) => out.push(LintError {
                    severity: "error".into(),
                    code: "mx-naming".into(),
                    message: msg,
                    suggestion: None,
                    file_path: file,
                    line: 1,
                    col: 1,
                }),
                Ok(ns) => {
                    if let Some(first) = seen.get(&ns) {
                        out.push(LintError {
                            severity: "error".into(),
                            code: "mx-naming".into(),
                            message: format!(
                                "mx-naming: `{file}` and `{first}` both normalize to `{ns}` — rename one. Learn more: https://morph.levizr.com/docs/errors/mx-naming"
                            ),
                            suggestion: None,
                            file_path: file,
                            line: 1,
                            col: 1,
                        });
                    } else {
                        seen.insert(ns, file);
                    }
                }
            }
        }
    }
    for mod_path in graph.all_paths() {
        let Some(resolved) = graph.get(mod_path) else {
            continue;
        };
        let file = mod_path.display().to_string();
        for issue in &resolved.source.jsx_spread_issues {
            out.push(jsx_spread_lint(issue, &file));
        }
        for comp in &resolved.source.components {
            lint_children_value_uses(comp, &file, &mut out);
            let mut uses = Vec::new();
            collect_component_uses(&comp.jsx, &mut uses);
            for u in uses {
                match resolve_in_graph(graph, mod_path, &u.tag) {
                    Some(decl) => {
                        check_component_children(&u, Some(&decl), &file, &mut out);
                        check_call_props(&decl, &u, &file, &mut out);
                    }
                    None => out.push(LintError {
                        severity: "error".into(),
                        code: "mx-component-unknown".into(),
                        message: format!("Unknown component `<{}>`", u.tag),
                        suggestion: Some(
                            "Check the import path and that the target exports this component"
                                .into(),
                        ),
                        file_path: file.clone(),
                        line: u.line,
                        col: u.col,
                    }),
                }
            }
        }
    }
    // Deduplicate by code+file+line+col+message.
    let mut seen = HashSet::new();
    out.retain(|e| {
        seen.insert((e.code.clone(), e.file_path.clone(), e.line, e.col, e.message.clone()))
    });
    out
}

/// Resolve a component name the way the IR builder does: local first,
/// then default/named `.mx` imports. Returns the declared component.
fn resolve_in_graph(
    graph: &crate::resolve::ModuleGraph,
    module: &std::path::Path,
    local: &str,
) -> Option<crate::ast_types::MxComponent> {
    let src = graph.modules.get(module)?;
    if let Some(c) = src.source.components.iter().find(|c| c.name == local) {
        return Some(c.clone());
    }
    for imp in &src.source.imports {
        if !imp.kind.is_module_source() {
            continue;
        }
        let MxImportKind::Component { path: raw, default, specifiers, .. } = &imp.kind else {
            continue;
        };
        let is_default = default.as_deref() == Some(local);
        let is_named = specifiers.iter().any(|(l, _)| l == local);
        if !is_default && !is_named {
            continue;
        }
        let target = src.module_imports.iter().find(|(p, _)| p == raw).map(|(_, t)| t)?;
        if is_default {
            if let Some((_, c)) = crate::resolve_component_export(graph, target, "default") {
                return Some(c);
            }
            return None;
        }
        let imported = specifiers.iter().find(|(l, _)| l == local).map(|(_, i)| i.as_str());
        if let Some(c) = imported.and_then(|i| crate::resolve_component_export(graph, target, i)) {
            return Some(c.1);
        }
        return None;
    }
    None
}

// Deep link to the per-code error doc.
// Every `mx-*` diagnostic printed by `morph check` / `morph build` points
// here so users get the full explanation and fix, not just one line.
pub fn docs_url(code: &str) -> String {
    format!("https://morph.levizr.com/docs/errors/{code}")
}

// Helper for tag suggestion (exposed to crate)
pub fn suggest_tag(input: &str) -> Option<String> {
    let mut best: Option<(String, f64)> = None;
    for tag in SUPPORTED_TAGS {
        // Jaro-Winkler like every other hint: transpositions score high.
        let sim = strsim::jaro_winkler(input, tag);
        if sim > 0.7 {
            if let Some((_, bs)) = &best {
                if sim > *bs {
                    best = Some((tag.to_string(), sim));
                }
            } else {
                best = Some((tag.to_string(), sim));
            }
        }
    }
    best.map(|(s, _)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(errors: &[LintError]) -> Vec<&str> {
        errors.iter().map(|e| e.code.as_str()).collect()
    }

    #[test]
    fn jsx_spread_native_is_a_check_error() {
        let errs = check(
            "const box = { width: 10 }\nexport default function App() { return (<div {...box} />) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn jsx_spread_satisfies_required_component_props() {
        let content = "function Card(props: { title: string, count: number }) { return (<div>{props.title}</div>) }\nexport default function App() { return (<div><Card {...{ title: \"x\", count: 1 }} /></div>) }";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-component-required"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn ref_scroll_options_accept_supported_forms() {
        let content = r#"import { morphRef } from 'morph'
export default function App() {
  const list = morphRef()
  list.scrollTo(0, 100)
  list.scrollTo({ top: 100, left: 0, behavior: "smooth" })
  list.scrollTo(0, 100, { behavior: "instant" })
  list.scrollBy(0, 40)
  list.scrollBy({ top: 40, behavior: "auto" })
  list.scrollBy(0, 40, { behavior: "smooth" })
  list.scrollIntoView()
  list.scrollIntoView({ block: "center", behavior: "smooth" })
  return (<div ref={list}>x</div>)
}
"#;
        let errs = check(content, "App.mx");
        assert!(!errs.iter().any(|e| e.code.starts_with("mx-ref")), "{errs:?}");
    }

    #[test]
    fn ref_scroll_options_reject_invalid_forms() {
        let cases = [
            ("list.scrollTo(0, 100, { left: 10 })", "mx-ref-option"),
            ("list.scrollTo({ top: 0, behavior: \"fast\" })", "mx-ref-option"),
            ("list.scrollTo({ top: 0, zoom: 2 })", "mx-ref-option"),
            ("list.scrollBy({ behavior: 1 })", "mx-ref-option"),
            ("list.scrollIntoView({ block: \"top\" })", "mx-ref-option"),
            ("list.scrollIntoView({ behavior: \"fast\" })", "mx-ref-option"),
            ("list.scrollIntoView({ inline: \"center\" })", "mx-ref-option"),
            ("list.scrollTo()", "mx-ref-args"),
            ("list.scrollTo(10)", "mx-ref-args"),
            ("list.scrollTo({ top: 0 }, 10)", "mx-ref-args"),
            ("list.scrollTo(0, 10, 5)", "mx-ref-args"),
            ("list.scrollTo(0, 10, { behavior: \"smooth\" }, 1)", "mx-ref-args"),
            ("list.scrollTo(...opts)", "mx-ref-args"),
            ("list.scrollTo({ ...opts })", "mx-ref-args"),
            ("list.scrollBy(0)", "mx-ref-args"),
            ("list.scrollIntoView(\"center\")", "mx-ref-args"),
            ("list.scrollIntoView({ block: \"center\" }, 1)", "mx-ref-args"),
            ("list.scrollIntoView({ ...opts })", "mx-ref-args"),
        ];
        for (call, expected) in cases {
            let content = format!(
                "import {{ morphRef }} from 'morph'\nexport default function App() {{\n  const list = morphRef()\n  const opts = {{ behavior: \"smooth\" }}\n  {call}\n  return (<div ref={{list}}>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(
                codes(&errs).contains(&expected),
                "{call} should report {expected}, got {errs:?}"
            );
        }
    }

    #[test]
    fn bare_morph_builtin_needs_its_import() {
        let content = "export default function App() {\n  const [count, setCount] = morphState(0)\n  return (<div>{count}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-no-morph-import"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-no-morph-import").unwrap();
        assert!(
            err.suggestion.as_deref().unwrap().contains("import { morphState } from 'morph'"),
            "{err:?}"
        );
    }

    #[test]
    fn imported_morph_builtin_is_clean() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [count, setCount] = morphState(0)\n  return (<div>{count}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-no-morph-import"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn platform_apis_require_their_morph_import() {
        let cases = [
            ("morphStorage", "morphStorage.getItem(\"key\")"),
            ("morphClipboard", "morphClipboard.readText()"),
            ("morphDialog", "morphDialog.isAvailable()"),
        ];
        for (name, call) in cases {
            let bare =
                format!("export default function App() {{ return (<div>{{{call}}}</div>) }}\n");
            let errs = check(&bare, "App.mx");
            assert!(codes(&errs).contains(&"mx-no-morph-import"), "bare {name}: {errs:?}");
            let err = errs.iter().find(|e| e.code == "mx-no-morph-import").unwrap();
            assert!(
                err.suggestion
                    .as_deref()
                    .unwrap()
                    .contains(&format!("import {{ {name} }} from 'morph'")),
                "{err:?}"
            );
        }
        for (name, call) in cases {
            let imported = format!(
                "import {{ {name} }} from 'morph'\nexport default function App() {{ return (<div>{{{call}}}</div>) }}\n"
            );
            let errs = check(&imported, "App.mx");
            assert!(!codes(&errs).contains(&"mx-no-morph-import"), "imported {name}: {errs:?}");
            assert!(!codes(&errs).contains(&"mx-undefined"), "imported {name}: {errs:?}");
        }
        let bad_shapes = [
            ("morphStorage", "morphStorage.getItemX(\"key\")", "mx-js-member"),
            ("morphClipboard", "morphClipboard.readTextX()", "mx-js-member"),
            ("morphDialog", "morphDialog.open({})", "mx-js-member"),
        ];
        for (name, call, code) in bad_shapes {
            let imported = format!(
                "import {{ {name} }} from 'morph'\nexport default function App() {{ return (<div>{{{call}}}</div>) }}\n"
            );
            let errs = check(&imported, "App.mx");
            assert!(codes(&errs).contains(&code), "imported {name}: {errs:?}");
        }
    }

    #[test]
    fn clipboard_html_methods_are_accepted() {
        let accepted = "import { morphClipboard } from 'morph'\nexport default function App() {\n  const wrote = morphClipboard.writeHtml(\"<b>x</b>\")\n  const html = morphClipboard.readHtml()\n  const has = morphClipboard.hasHtml()\n  return (<div>{String(wrote) + html + String(has)}</div>)\n}\n";
        let errs = check(accepted, "App.mx");
        assert!(
            !codes(&errs).contains(&"mx-js-member") && !codes(&errs).contains(&"mx-js-syntax"),
            "{errs:?}"
        );

        let bad = [
            ("morphClipboard.writeHtml()", "mx-js-syntax"),
            ("morphClipboard.readHtml(\"x\")", "mx-js-syntax"),
            ("morphClipboard.hasHtml(\"x\")", "mx-js-syntax"),
            ("morphClipboard.readHtml", "mx-js-member"),
        ];
        for (call, code) in bad {
            let content = format!(
                "import {{ morphClipboard }} from 'morph'\nexport default function App() {{ return (<div>{{{call}}}</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&code), "{call}: {errs:?}");
        }
    }

    #[test]
    fn undefined_name_errors_with_suggestion() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [count, setCount] = morphState(0)\n  return (<div>{cont}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-undefined"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-undefined").unwrap();
        assert!(err.suggestion.as_deref().unwrap().contains("count"), "{err:?}");
    }

    #[test]
    fn natives_and_intrinsics_are_clean() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [count, setCount] = morphState(0)\n  morphEffect(() => { console.log(count) })\n  return (<div><span>{count}</span></div>)\n}\n";
        // morphEffect bare → exactly one mx-no-morph-import; console/<div>/<span> clean.
        let errs = check(content, "App.mx");
        assert_eq!(errs.iter().filter(|e| e.code == "mx-no-morph-import").count(), 1, "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn img_requires_a_source() {
        let errs = check(
            "export default function App() { return (<div><img alt=\"photo\" /></div>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-img-src"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-img-src").unwrap();
        assert_eq!(err.severity, "error");
        assert!(err.suggestion.as_deref().unwrap().contains("src"));

        let errs = check(
            "export default function App() { return (<div><img src=\"./a.png\" alt=\"photo\" /></div>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-img-src"), "{errs:?}");

        let errs = check(
            "export default function App() { return (<div><img src=\"\" alt=\"photo\" /></div>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-img-src"), "{errs:?}");

        for bad in ["null", "undefined", "() => \"./a.png\"", "{}"] {
            let content = format!(
                "export default function App() {{ return (<div><img src={{{bad}}} alt=\"photo\" /></div>) }}"
            );
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&"mx-img-src"), "{bad}: {errs:?}");
        }

        let errs = check(
            "export default function App() { const getSrc = () => \"./a.png\"; return (<div><img src={getSrc()} alt=\"photo\" /></div>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-img-src"), "{errs:?}");
    }

    #[test]
    fn img_reload_key_is_allowed() {
        let errs = check(
            "export default function App() { const version = 1; return (<div><img src=\"./a.png\" reloadKey={version} /></div>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-prop"), "{errs:?}");
    }

    #[test]
    fn event_handlers_must_be_functions() {
        let base = "export default function App() { const save = () => console.log(\"s\"); const cancel = () => console.log(\"c\"); const cond = true; return (<div><button onClick={%VALUE%}>Save</button></div>) }";
        for bad in [
            "save()",
            "(save())",
            "\"save\"",
            "true",
            "{}",
            "[]",
            "1 + 2",
            "cond ? save : undefined",
        ] {
            let content = base.replace("%VALUE%", bad);
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&"mx-event-value"), "{bad} should be rejected: {errs:?}");
        }
        for good in ["save", "() => save()", "(save)", "cond ? save : cancel"] {
            let content = base.replace("%VALUE%", good);
            let errs = check(&content, "App.mx");
            assert!(
                !codes(&errs).contains(&"mx-event-value"),
                "{good} should be accepted: {errs:?}"
            );
        }
    }

    #[test]
    fn key_is_only_allowed_on_list_roots() {
        let errs = check(
            "export default function App() { return (<div><span key=\"x\">x</span></div>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-key-misuse"), "{errs:?}");

        let errs = check(
            "export default function App() { const items = [\"a\", \"b\"]; return (<div>{items.map((item) => (<div key={item}>{item}</div>))}</div>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-key-misuse"), "{errs:?}");
    }

    #[test]
    fn svg_presentation_attributes_are_not_html_prop_warnings() {
        let errs = check(
            "export default function App() { return (<body><svg viewBox=\"0 0 10 10\"><text x=\"1\" y=\"5\" font-family=\"DejaVu Sans\" font-size=\"4\" fill=\"none\" stroke=\"#c42\" stroke-width=\"0.5\">Hi</text><image href=\"data:image/png;base64,AA\" width=\"4\" height=\"4\" preserveAspectRatio=\"xMidYMid meet\" /></svg></body>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-prop"), "{errs:?}");
    }

    #[test]
    fn class_and_classname_together_are_flagged() {
        let errs = check(
            "export default function App() { return (<div class=\"card\" className=\"active\">x</div>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-dup-class"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-prop"), "{errs:?}");

        let errs = check(
            "export default function App() { return (<div class=\"card\">x</div>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-prop"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-dup-class"), "{errs:?}");
    }

    #[test]
    fn morph_imports_and_import_kinds_are_validated() {
        let errs = check(
            "import { morphStore } from 'morph'\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-import-morph"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-import-morph").unwrap();
        assert!(err.message.contains("morphStore"), "{err:?}");
        assert!(err.suggestion.as_deref().unwrap().contains("morphState"), "{err:?}");

        let errs = check(
            "import { morphEffect as effect } from 'morph'\nexport default function App() { effect(() => {}, []); return (<div/>) }",
            "App.mx",
        );
        let err = errs.iter().find(|e| e.code == "mx-import-morph").unwrap();
        assert!(err.message.contains("alias"), "{err:?}");
        assert!(err.suggestion.as_deref().unwrap().contains("morphEffect"), "{err:?}");

        let errs = check(
            "import config from './config.json'\nexport default function App() { console.log(config); return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-import-type"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-import-type").unwrap();
        assert_eq!(err.severity, "error");
        assert!(err.message.contains("config.json"), "{err:?}");

        let errs = check(
            "import './data.json'\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        let err = errs.iter().find(|e| e.code == "mx-import-type").unwrap();
        assert_eq!(err.severity, "warning", "{err:?}");

        let errs = check(
            "import { load } from 'https://cdn.example.com/lib.js'\nexport default function App() { console.log(load); return (<div/>) }",
            "App.mx",
        );
        let err = errs.iter().find(|e| e.code == "mx-import-type").unwrap();
        assert_eq!(err.severity, "error", "{err:?}");

        // A URL is still a URL when its path happens to end in a source extension.
        let errs = check(
            "import { load } from 'https://cdn.example.com/lib.ts'\nexport default function App() { console.log(load); return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-import-type"), "{errs:?}");

        let errs = check(
            "export { x } from './style.css'\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-import-type"), "{errs:?}");

        let errs = check(
            "export { morphStore } from 'morph'\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-import-morph"), "{errs:?}");

        let errs = check(
            "import 'https://cdn.example.com/app.css'\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-import-type"), "{errs:?}");
    }

    #[test]
    fn bare_package_imports_and_barrel_reexports_are_supported() {
        let errs = check(
            "import { SearchIcon } from 'morph-icons'\nexport default function App() { return (<body><SearchIcon /></body>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-import-type"), "{errs:?}");

        let errs = check(
            "import { SearchIcon } from 'morph-icons/icons/search'\nexport default function App() { return (<body><SearchIcon /></body>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-import-type"), "{errs:?}");

        let errs = check(
            "export { SearchIcon } from './icons/search.mx'\nexport { CloseIcon } from './icons/close.mx'\n",
            "index.mx",
        );
        assert!(!codes(&errs).contains(&"mx-export"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-import-type"), "{errs:?}");
    }

    #[test]
    fn window_config_keys_and_types_are_validated() {
        let errs = check(
            "export const windowConfig = { titel: \"App\", width: 800, height: 600 }\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-windowconfig-key"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-windowconfig-key").unwrap();
        assert_eq!(err.severity, "error");
        assert!(err.suggestion.as_deref().unwrap().contains("title"), "{err:?}");

        let errs = check(
            "export const windowConfig = { title: \"App\", width: \"800\", visible: \"yes\" }\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert_eq!(errs.iter().filter(|e| e.code == "mx-windowconfig-type").count(), 2, "{errs:?}");
        assert!(errs.iter().any(|e| e.message.contains("`width` must be a number")));

        let errs = check(
            "export const windowConfig = { title: \"App\", role: \"modal\" }\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-windowconfig-type"), "{errs:?}");

        // Conventional TS wrappers and quoted keys keep the same object
        // semantics; check must validate through them, not skip them.
        let errs = check(
            "export const windowConfig = ({ titel: \"App\" } as const)\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-windowconfig-key"), "{errs:?}");

        let errs = check(
            "export const windowConfig = { \"title\": \"App\", \"width\": \"800\" } satisfies Record<string, unknown>\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-windowconfig-type"), "{errs:?}");

        let errs = check(
            "export const windowConfig = { title: \"App\", parent: null }\nexport default function App() { return (<div/>) }",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-windowconfig-type"), "{errs:?}");
    }

    #[test]
    fn window_config_is_optional() {
        // Window defaults live in morph.config.json; omitting the export is
        // valid and must not produce a diagnostic.
        let errs = check("export default function App() { return (<div/>) }", "App.mx");
        assert!(!codes(&errs).contains(&"mx-window-missing"), "{errs:?}");
    }

    #[test]
    fn morph_window_element_is_not_supported() {
        let errs = check(
            "export default function App() { return (<morph-window title=\"App\" />) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-tag"), "{errs:?}");
    }

    #[test]
    fn effect_callback_must_not_be_called_during_render() {
        let errs = check(
            "import { morphEffect } from 'morph'\nexport default function App() { const load = () => 1; morphEffect(load(), []); return (<div/>) }",
            "App.mx",
        );
        assert!(codes(&errs).contains(&"mx-effect-cb"), "{errs:?}");
        let err = errs.iter().find(|e| e.code == "mx-effect-cb").unwrap();
        assert_eq!(err.severity, "error");

        for bad in [
            "cond && load",
            "cond ? load : 1",
            "cond ? load : undefined",
            "console.log",
            "(console.log)",
        ] {
            let content = format!(
                "import {{ morphEffect }} from 'morph'\nexport default function App() {{ const load = () => 1; const cond = true; morphEffect({bad}, []); return (<div/>) }}"
            );
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&"mx-effect-cb"), "{bad}: {errs:?}");
        }

        for good in ["() => { console.log(\"ok\") }", "load", "(load)", "cond ? load : (() => 2)"] {
            let content = format!(
                "import {{ morphEffect }} from 'morph'\nexport default function App() {{ const load = () => 1; const cond = true; morphEffect({good}, []); return (<div/>) }}"
            );
            let errs = check(&content, "App.mx");
            assert!(!codes(&errs).contains(&"mx-effect-cb"), "{good}: {errs:?}");
        }
    }

    #[test]
    fn effect_callback_must_take_no_parameters() {
        for bad in [
            "morphEffect((x) => { console.log(x) }, [])",
            "morphEffect(({ a }) => { console.log(a) }, [])",
            "morphEffect(function (x) { console.log(x) }, [])",
        ] {
            let content = format!(
                "import {{ morphEffect }} from 'morph'\nexport default function App() {{ {bad}; return (<div/>) }}"
            );
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&"mx-effect-cb"), "{bad}: {errs:?}");
            let err = errs.iter().find(|e| e.code == "mx-effect-cb").unwrap();
            assert!(err.message.contains("no parameters"), "{bad}: {err:?}");
        }

        let content = "import { morphEffect } from 'morph'\nexport default function App() { morphEffect(() => {}, []); return (<div/>) }";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-effect-cb"), "{errs:?}");
    }

    #[test]
    fn nested_state_calls_are_flagged() {
        for body in [
            "const [n, setN] = morphState(0); if (n > 0) { const [x, setX] = morphState(1); }",
            "function setup() { const [x, setX] = morphState(1); }",
            "const [n, setN] = morphState(0); return (<button onClick={() => { const [x, setX] = morphState(1); }}>{n}</button>)",
            "const [n, setN] = morphState(0); const make = () => morphState(1);",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{ {body} }}"
            );
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&"mx-state-scope"), "{body}: {errs:?}");
        }
    }

    #[test]
    fn top_level_state_declarations_are_not_flagged_as_nested() {
        let content = "import { morphState } from 'morph'\nexport default function App() { const [count, setCount] = morphState(0); return (<div>{count}</div>) }";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-state-scope"), "{errs:?}");
    }

    #[test]
    fn top_level_effect_is_clean() {
        let content = "import { morphState, morphEffect } from 'morph'\nexport default function App() {\n  const [count, setCount] = morphState(0)\n  morphEffect(() => { console.log(count) })\n  return (<div><span>{count}</span></div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-effect-nested"), "{errs:?}");
    }

    #[test]
    fn effect_inside_branch_is_flagged() {
        let content = "import { morphState, morphEffect } from 'morph'\nexport default function App() {\n  const [count, setCount] = morphState(0)\n  if (count > 0) {\n    morphEffect(() => { console.log(count) })\n  }\n  return (<div><span>{count}</span></div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-effect-nested"), "{errs:?}");
        assert_eq!(errs.iter().filter(|e| e.code == "mx-effect-nested").count(), 1, "{errs:?}");
    }

    #[test]
    fn effect_inside_loop_and_nested_callback_are_flagged() {
        let content = "import { morphState, morphEffect } from 'morph'\nexport default function App() {\n  const [n, setN] = morphState(3)\n  for (const it of [1, 2]) {\n    morphEffect(() => { console.log(it) })\n  }\n  morphEffect(() => {\n    morphEffect(() => { console.log(n) })\n  })\n  return (<div><span>{n}</span></div>)\n}\n";
        let errs = check(content, "App.mx");
        assert_eq!(errs.iter().filter(|e| e.code == "mx-effect-nested").count(), 2, "{errs:?}");
    }

    #[test]
    fn effect_inside_inner_function_is_flagged() {
        let content = "import { morphState, morphEffect } from 'morph'\nexport default function App() {\n  const [n, setN] = morphState(3)\n  function attach() {\n    morphEffect(() => { console.log(n) })\n  }\n  return (<div><span>{n}</span></div>)\n}\n";
        let errs = check(content, "App.mx");
        assert_eq!(errs.iter().filter(|e| e.code == "mx-effect-nested").count(), 1, "{errs:?}");
    }

    #[test]
    fn named_default_component_state_is_accepted() {
        let content = "export default function App() {\n  const [count, setCount] = morphState(0)\n  return (<div>{count}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-state-scope"), "{errs:?}");
    }

    #[test]
    fn top_level_state_is_rejected() {
        let content = "const [count, setCount] = morphState(0)\nexport default function App() { return (<div/>) }\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-state-scope"), "{errs:?}");
    }

    #[test]
    fn function_expression_component_allows_state() {
        let content = "const App = function() {\n  const [count, setCount] = morphState(0)\n  return (<div>{count}</div>)\n}\nexport default App\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-state-scope"), "{errs:?}");

        let content = "export default (function() {\n  const [count, setCount] = morphState(0)\n  return (<div>{count}</div>)\n})\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-state-scope"), "{errs:?}");
    }

    #[test]
    fn export_list_counts_as_exported_shared_and_event() {
        let content = "import { morphShared, morphEvent } from 'morph'\nconst [theme, setTheme] = morphShared(\"light\")\nconst click = morphEvent()\nexport { theme, setTheme, click }\nexport default function App() { return (<div/>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-shared-scope"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-event-scope"), "{errs:?}");

        // Unexported bindings still need their inline export.
        let content = "import { morphShared } from 'morph'\nconst [theme, setTheme] = morphShared(\"light\")\nexport default function App() { return (<div/>) }\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-shared-scope"), "{errs:?}");
    }

    #[test]
    fn unknown_component_is_an_error() {
        let src = crate::parse_mx_str(
            "export default function App() { return (<body><Nope /></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(codes(&errs).contains(&"mx-component-unknown"));
    }

    #[test]
    fn imported_component_is_accepted() {
        let src = crate::parse_mx_str(
            "import Hero from './Hero.mx'\nexport default function App() { return (<body><Hero /></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(!codes(&errs).contains(&"mx-component-unknown"));
    }

    #[test]
    fn local_prop_mismatch_is_an_error() {
        let src = crate::parse_mx_str(
            "export function Badge(props: { label: string }) { return (<span>{props.label}</span>) }\nexport default function App() { return (<body><Badge other=\"x\" /></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(codes(&errs).contains(&"mx-component-prop"));
        assert!(codes(&errs).contains(&"mx-component-required"));
    }

    #[test]
    fn component_children_are_an_explicit_check_error() {
        let src = crate::parse_mx_str(
            "function Card() { return (<div/>) }\nexport default function App() { return (<body><Card><text>hi</text></Card></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(codes(&errs).contains(&"mx-component-children"), "{errs:?}");

        // Empty and comment-only children render nothing and stay allowed.
        let src = crate::parse_mx_str(
            "function Card() { return (<div/>) }\nexport default function App() { return (<body><Card></Card><Card>{/* empty */}</Card></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(!codes(&errs).contains(&"mx-component-children"), "{errs:?}");
    }

    #[test]
    fn graph_rejects_children_on_imported_component() {
        let root = std::env::temp_dir().join(format!("morph_lint_children_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(
            root.join("src/App.mx"),
            "import Card from './Card.mx'\nexport default function App() { return (<body><Card><text>hi</text></Card></body>) }",
        )
        .expect("write");
        std::fs::write(
            root.join("src/Card.mx"),
            "export default function Card() { return (<div/>) }",
        )
        .expect("write");
        let graph = crate::resolve_graph(&root.join("src/App.mx"), &root).expect("graph");
        let errs = lint_graph(&graph);
        assert!(codes(&errs).contains(&"mx-component-children"), "{errs:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn children_slot_is_accepted_when_declared() {
        // Local declaration with a rendered slot: nesting is legal and
        // the slot is never reported as a missing required prop.
        let src = crate::parse_mx_str(
            "function Wrap({ children }: { children: MorphChildren }) { return (<div>{children}</div>) }\nexport default function App() { return (<body><Wrap><text>hi</text></Wrap></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(!codes(&errs).contains(&"mx-component-children"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-component-required"), "{errs:?}");

        // The identifier form slots the same way.
        let src = crate::parse_mx_str(
            "function Wrap(props: { children: MorphChildren }) { return (<div>{props.children}</div>) }\nexport default function App() { return (<body><Wrap><text>hi</text></Wrap></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(!codes(&errs).contains(&"mx-component-children"), "{errs:?}");

        // Reading the slot as a value is an error.
        let src = crate::parse_mx_str(
            "function Wrap({ children }: { children: MorphChildren }) { return (<div>{children.length}</div>) }\nexport default function App() { return (<body><Wrap><text>hi</text></Wrap></body>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(codes(&errs).contains(&"mx-component-children"), "{errs:?}");
    }

    #[test]
    fn graph_accepts_children_on_imported_slot_component() {
        let root = std::env::temp_dir().join(format!("morph_lint_slot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(
            root.join("src/App.mx"),
            "import Wrap from './Wrap.mx'\nexport default function App() { return (<body><Wrap><text>hi</text></Wrap></body>) }",
        )
        .expect("write");
        std::fs::write(
            root.join("src/Wrap.mx"),
            "export default function Wrap({ children }: { children: MorphChildren }) { return (<div>{children}</div>) }",
        )
        .expect("write");
        let graph = crate::resolve_graph(&root.join("src/App.mx"), &root).expect("graph");
        let errs = lint_graph(&graph);
        assert!(!codes(&errs).contains(&"mx-component-children"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-component-required"), "{errs:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn css_load_is_deprecated_warning() {
        let src = crate::parse_mx_str(
            "import { CSS } from 'morph'\nCSS.load('./a.css')\nexport default function App() { return (<div/>) }",
            "App.mx",
        )
        .expect("parse");
        let errs = lint(&src, "", "App.mx");
        assert!(codes(&errs).contains(&"mx-css-load-deprecated"));
    }

    #[test]
    fn graph_resolves_cross_file_props() {
        let root = std::env::temp_dir().join(format!("morph_lint_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(
            root.join("src/App.mx"),
            "import Hero from './Hero.mx'\nexport default function App() { return (<body><Hero wrong=\"1\" /></body>) }",
        )
        .expect("write");
        std::fs::write(
            root.join("src/Hero.mx"),
            "export default function Hero(props: { title: string }) { return (<div>{props.title}</div>) }",
        )
        .expect("write");
        let graph = crate::resolve_graph(&root.join("src/App.mx"), &root).expect("graph");
        let errs = lint_graph(&graph);
        assert!(codes(&errs).contains(&"mx-component-prop"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn graph_resolves_aliased_component_imports() {
        let root = std::env::temp_dir().join(format!("morph_lint_alias_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        // `import { Card as C }` … and `export { Card2 as C2 }` on the other
        // side — both spellings resolve without mx-component-unknown.
        std::fs::write(
            root.join("src/App.mx"),
            "import { Card as C } from './ui.mx'\nimport { C2 } from './ui2.mx'\nexport default function App() { return (<body><C /><C2 /></body>) }",
        )
        .expect("write");
        std::fs::write(
            root.join("src/ui.mx"),
            "export const Card = () => { return (<text>card</text>) }",
        )
        .expect("write");
        std::fs::write(
            root.join("src/ui2.mx"),
            "const Card2 = () => { return (<text>card2</text>) }\nexport { Card2 as C2 }",
        )
        .expect("write");
        let graph = crate::resolve_graph(&root.join("src/App.mx"), &root).expect("graph");
        let errs = lint_graph(&graph);
        assert!(!codes(&errs).contains(&"mx-component-unknown"), "{errs:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn graph_resolves_typescript_component_props() {
        let root = std::env::temp_dir().join(format!("morph_lint_ts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(
            root.join("src/App.mx"),
            "import Hero from './Hero.tsx'\nexport default function App() { return (<body><Hero wrong=\"1\" /></body>) }",
        )
        .expect("write");
        std::fs::write(
            root.join("src/Hero.tsx"),
            "export default function Hero(props: { title: string }) { return (<div>{props.title}</div>) }",
        )
        .expect("write");
        let graph = crate::resolve_graph(&root.join("src/App.mx"), &root).expect("graph");
        let errs = lint_graph(&graph);
        assert!(codes(&errs).contains(&"mx-component-prop"));
        let _ = std::fs::remove_dir_all(&root);
    }

    const SCOPE_HDR: &str = "import { morphState } from 'morph'\nexport const windowConfig = { title: \"P\", width: 800, height: 600 }\n";

    fn scope_codes(body: &str) -> Vec<String> {
        let content = format!(
            "{SCOPE_HDR}{body}\nexport default function App() {{ return (<div>x</div>) }}\n"
        );
        check(&content, "App.mx").iter().map(|e| e.code.clone()).collect()
    }

    #[test]
    fn state_scope_reaches_switch_class_throw_await() {
        for body in [
            "switch (1) { case 1: { const [v] = morphState(0); break; } }",
            "class H { m() { return morphState(0); } }",
            "if (true) throw morphState(0);",
            "async function boot() { const v = await morphState(0); return v; }",
            "const { a = morphState(0) } = {};",
            "const v = new (morphState(0))();",
            "const v = [morphState(0)].length;",
            "class H { static x = morphState(0); }",
            "class H extends morphState(0) {}",
            "top: { const [v] = morphState(0); break top; }",
        ] {
            let found = scope_codes(body);
            assert!(found.contains(&"mx-state-scope".to_string()), "{body:?} got {found:?}");
        }
    }

    #[test]
    fn unsupported_builtin_members_report_js_member() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const v = Math.imul(2, 3);\n  const j = JSON.parse2({});\n  return (<div>{v}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert_eq!(codes(&errs).iter().filter(|c| **c == "mx-js-member").count(), 2, "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
        let math = errs.iter().find(|e| e.message.contains("Math.imul")).unwrap();
        assert!(math.message.contains("no native counterpart"), "{math:?}");
    }

    #[test]
    fn date_subset_is_supported_and_gated() {
        let ok = "import { morphState } from 'morph'\nexport default function App() {\n  const d = new Date(2020, 1, 2, 3, 4, 5, 6)\n  const typed: Date = new Date(0)\n  const t = Date.now()\n  const p = Date.parse(\"2020-01-02\")\n  console.log(d.toISOString(), d.getUTCFullYear(), typed.getTime(), t, p)\n  return (<div>{d.getFullYear()}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-method"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");

        for (body, code) in [
            ("const v = Date(0)", "mx-js-syntax"),
            ("const v = new Date(...parts)", "mx-js-syntax"),
            ("const v = new Date(1, 2, 3, 4, 5, 6, 7, 8)", "mx-js-syntax"),
            ("const v = Date.now(1)", "mx-js-syntax"),
            ("const v = Date.parse(\"x\", \"y\")", "mx-js-syntax"),
            ("const v = Date.UTC(2020, 0)", "mx-js-member"),
            ("const v = Date.prototype", "mx-js-member"),
            ("const v = Date.now", "mx-js-member"),
            ("const v = Date", "mx-js-member"),
            ("const v = new Date().toLocaleString()", "mx-js-method"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }
    }

    #[test]
    fn date_values_in_generic_positions_are_gated() {
        let ok = "import { morphState } from 'morph'\nexport default function App() {\n  const d = new Date(0)\n  const e: Date = d\n  function stamp(when: Date) { return when.getTime() }\n  const copy = new Date(d)\n  const parts = new Date(2020, d)\n  const iso = d.toISOString()\n  const ts = d.getTime()\n  const cmp = d.getTime() < e.getTime()\n  console.log(d, iso, ts, cmp, stamp(d), copy, parts)\n  return (<div>{iso}{ts}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(!errs.iter().any(|e| e.severity == "error"), "{errs:?}");

        for (body, code) in [
            ("const v = String(d)", "mx-js-syntax"),
            ("const v = Number(d)", "mx-js-syntax"),
            ("const v = Boolean(d)", "mx-js-syntax"),
            ("const v = parseInt(d)", "mx-js-syntax"),
            ("const v = Math.max(d, 1)", "mx-js-syntax"),
            ("const v = Number.isNaN(d)", "mx-js-syntax"),
            ("const v = Array.isArray(d)", "mx-js-syntax"),
            ("const v = Object.keys(d)", "mx-js-syntax"),
            ("const v = JSON.stringify(d)", "mx-js-syntax"),
            ("const v = Date.parse(d)", "mx-js-syntax"),
            ("const v = `${d}`", "mx-js-syntax"),
            ("const v = d + \"\"", "mx-js-op"),
            ("const v = d < e", "mx-js-op"),
            ("const v = d === e", "mx-js-op"),
            ("const v = !d", "mx-js-op"),
            ("const v = d && 1", "mx-js-op"),
            ("if (d) { console.log(1) }", "mx-js-syntax"),
            ("const v = d ? 1 : 2", "mx-js-syntax"),
            ("switch (d) { case e: break }", "mx-js-syntax"),
            ("const v = d.foo", "mx-js-member"),
            ("const v = d.getTime", "mx-js-member"),
            ("const v = d[\"foo\"]", "mx-js-member"),
            ("const v = d[\"getTime\"]()", "mx-js-member"),
            ("const v = [d]", "mx-js-syntax"),
            ("const v = { d }", "mx-js-syntax"),
            ("const v = <span>{d}</span>", "mx-js-syntax"),
            ("throw d", "mx-js-syntax"),
            ("for (const x of d) { console.log(x) }", "mx-js-syntax"),
            ("for (const x in d) { console.log(x) }", "mx-js-syntax"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  const d = new Date(0)\n  const e = new Date(1)\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }

        // Scope resolution: an inner string binding named `d` is not the
        // Date value from the outer scope.
        let shadowed = "import { morphState } from 'morph'\nexport default function App() {\n  const d = new Date(0)\n  function inner() { const d = \"x\"; console.log(String(d)) }\n  console.log(d.getTime())\n  return (<div onClick={inner}>x</div>)\n}\n";
        let errs = check(shadowed, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");

        // Type annotations mark Date values even without a Date initializer,
        // for locals and function parameters alike.
        for content in [
            "import { morphState } from 'morph'\nexport default function App() {\n  function make(): Date { return new Date(0) }\n  const typed: Date = make()\n  const v = String(typed)\n  return (<div>{v}</div>)\n}\n",
            "import { morphState } from 'morph'\nexport default function App() {\n  function show(when: Date) { const v = String(when); console.log(v) }\n  return (<div onClick={() => show(new Date(0))}>x</div>)\n}\n",
        ] {
            let found = check(content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == "mx-js-syntax"),
                "{content}: {found:?}"
            );
        }
    }

    #[test]
    fn date_boundaries_require_explicit_types() {
        // Date values may only cross typed boundaries: exact `: Date`
        // annotations on parameters, returns, fields, and variables.
        for (body, code) in [
            ("const { getTime } = d\n  console.log(getTime())", "mx-js-syntax"),
            ("const { ...rest } = d\n  console.log(rest)", "mx-js-syntax"),
            ("const [x] = d\n  console.log(x)", "mx-js-syntax"),
            ("function show(x) { console.log(String(x)) }\n  show(d)", "mx-js-syntax"),
            ("function show(x: number) { console.log(x) }\n  show(d)", "mx-js-syntax"),
            ("const v = [1].includes(d)", "mx-js-syntax"),
            ("function make() { return d }\n  const x = make()", "mx-js-syntax"),
            ("const make = () => d\n  const x = make()", "mx-js-syntax"),
            ("class H { when = d }\n  console.log(new H().when)", "mx-js-syntax"),
            ("class H { make() { return d } }\n  console.log(new H().make())", "mx-js-syntax"),
            ("let e\n  e = d\n  console.log(e)", "mx-js-syntax"),
            ("class H { static when = d }\n  console.log(H.when)", "mx-js-syntax"),
            ("class H { static when: Date = d }\n  console.log(H.when)", "mx-js-syntax"),
            ("let e: Date\n  e = d\n  console.log(e)", "mx-js-syntax"),
            ("class H { when: Date }\n  console.log(new H().when)", "mx-js-syntax"),
            ("function f(when: Date) { console.log(when.getTime()) }\n  f(1)", "mx-js-syntax"),
            ("function f(): Date { return 1 }\n  console.log(f())", "mx-js-syntax"),
            ("const e: Date = 1\n  console.log(e)", "mx-js-syntax"),
            ("const e: Date = d\n  e = 1\n  console.log(e)", "mx-js-syntax"),
            ("class H { when: Date = d }\n  const h = new H()\n  h.when = 1", "mx-js-syntax"),
            ("class H {}\n  console.log(new H(d))", "mx-js-syntax"),
            ("const a = [1].map(() => d)\n  console.log(a)", "mx-js-syntax"),
            ("const a = [1].map((): Date => d)\n  console.log(a)", "mx-js-syntax"),
            ("function f(): void { return d }\n  f()", "mx-js-syntax"),
            ("const c = true\n  const x = c ? d : 1\n  console.log(x)", "mx-js-syntax"),
            ("console.log(d.getTime(1))", "mx-js-syntax"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  const d = new Date(0)\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }

        // The same boundaries stay quiet once they are explicitly typed.
        let ok = "import { morphState } from 'morph'\nclass H {\n  when: Date = new Date(0)\n  constructor(public other: Date) {}\n  make(): Date { return this.when }\n  get later(): Date { return this.other }\n}\nexport default function App() {\n  function f(when: Date = new Date(0)) { return when.getTime() }\n  const make = (): Date => new Date(1)\n  const c = true\n  const d = c ? new Date(0) : make()\n  const alias = d\n  const shifted = new Date(2020, alias)\n  const h = new H(new Date(2))\n  console.log(d.getTime(), alias.toISOString(), shifted.getTime(), f(), h.when.getTime(), h.make().getTime(), h.later.getTime())\n  return (<div>{d.getTime()}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(!errs.iter().any(|e| e.severity == "error"), "{errs:?}");
    }

    #[test]
    fn regexp_subset_is_supported_and_gated() {
        let ok = "import { morphState } from 'morph'\nconst shared = /x/\nexport default function App() {\n  const re = /ab+c/i\n  const alias = re\n  const ok = alias.test(\"ABBC\") && shared.test(\"x\")\n  const m = re.exec(\"xABBC\")\n  const first = m ? m[0] : \"\"\n  const idx = m ? m.index : -1\n  const len = m ? m.length : 0\n  const input = m ? m.input : \"\"\n  const groups = m ? m.groups : undefined\n  const indices = m ? m.indices : undefined\n  const missing = m === null\n  const present = m !== null\n  const notM = !m\n  let slot = re.exec(\"one\")\n  slot = /n/.exec(\"one\")\n  if (m) {\n    console.log(first, idx, len, input, groups, indices, missing, present, notM, ok, slot ? slot[0] : \"\")\n  }\n  return (<div>{first}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        for code in ["mx-js-syntax", "mx-js-member", "mx-js-op", "mx-undefined"] {
            assert!(!codes(&errs).contains(&code), "{code}: {errs:?}");
        }

        for (body, code) in [
            ("const v = /a/g\n  console.log(v.test(\"a\"))", "mx-js-syntax"),
            ("const v = /(?<=a)b/\n  console.log(v.test(\"ab\"))", "mx-js-syntax"),
            ("const v = /(?<name>a)/\n  console.log(v.test(\"a\"))", "mx-js-syntax"),
            ("const v = /(a)\\1/\n  console.log(v.test(\"aa\"))", "mx-js-syntax"),
            ("const v = /[\\S]/\n  console.log(v.test(\"a\"))", "mx-js-syntax"),
            ("const v = /[\\d-a]/\n  console.log(v.test(\"a\"))", "mx-js-syntax"),
            ("const v = /a{/\n  console.log(v.test(\"a\"))", "mx-js-syntax"),
            ("const v = /[z-a]/\n  console.log(v.test(\"a\"))", "mx-js-syntax"),
            ("const v = new RegExp(\"a\")\n  console.log(v.test(\"a\"))", "mx-js-member"),
            ("const v = RegExp(\"a\")\n  console.log(v)", "mx-js-member"),
            ("const v = re.source", "mx-js-member"),
            ("const v = re[\"source\"]", "mx-js-member"),
            ("const v = re.test", "mx-js-member"),
            ("const v = re.test(\"a\", \"b\")", "mx-js-syntax"),
            ("const v = re.test()", "mx-js-syntax"),
            ("const v = re.test(...[\"a\"])", "mx-js-syntax"),
            ("const v = re.exec(\"a\", \"b\")", "mx-js-syntax"),
            ("const v = re + \"\"", "mx-js-op"),
            ("const v = re === re", "mx-js-op"),
            ("const v = !re", "mx-js-op"),
            ("const v = re && 1", "mx-js-op"),
            ("if (re) { console.log(1) }", "mx-js-syntax"),
            ("const v = re ? 1 : 2", "mx-js-syntax"),
            ("const v = String(re)", "mx-js-syntax"),
            ("const v = [re]", "mx-js-syntax"),
            ("const v = { re }", "mx-js-syntax"),
            ("const v = `${re}`", "mx-js-syntax"),
            ("const v = <span>{re}</span>", "mx-js-syntax"),
            ("return re", "mx-js-syntax"),
            ("throw re", "mx-js-syntax"),
            ("const v = re()", "mx-js-syntax"),
            ("const [v] = re.exec(\"a\")", "mx-js-syntax"),
            ("re = /b/", "mx-js-syntax"),
            ("re += \"x\"", "mx-js-op"),
            ("class C { pattern = re }\n  console.log(new C().pattern)", "mx-js-syntax"),
            ("function f(pattern = re) { console.log(pattern) }\n  f()", "mx-js-syntax"),
            ("const v: RegExp = re", "mx-js-syntax"),
            ("function f(pattern: RegExp) { console.log(pattern) }\n  f(re)", "mx-js-syntax"),
            ("const v = re as RegExp", "mx-js-syntax"),
            ("const m = re.exec(\"a\")\n  console.log(m.foo)", "mx-js-member"),
            ("const m = re.exec(\"a\")\n  console.log(m + 1)", "mx-js-op"),
            ("const m = re.exec(\"a\")\n  console.log(m)", "mx-js-syntax"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  const re = /a/\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }

        // Aliases of exec results may be reassigned from another exec call.
        let alias_ok = "import { morphState } from 'morph'\nexport default function App() {\n  const re = /a/\n  const m = re.exec(\"a\")\n  let alias = m\n  alias = re.exec(\"b\")\n  console.log(alias ? alias[0] : \"\")\n  return (<div>x</div>)\n}\n";
        let errs = check(alias_ok, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn regexp_values_cannot_cross_module_boundaries() {
        for content in [
            "export const re = /a/\nexport default function App() { return (<div>x</div>) }\n",
            "const re = /a/\nexport { re }\nexport default function App() { return (<div>x</div>) }\n",
            "export default /a/\n",
            "export function make(): RegExp { return /a/ }\nexport default function App() { return (<div>x</div>) }\n",
        ] {
            let found = check(content, "pattern.ts");
            assert!(
                found.iter().any(|e| {
                    e.code == "mx-js-syntax" && e.message.contains("exported across modules")
                }),
                "{content}: {found:?}"
            );
        }

        let ok = "export const answer = 42\nexport function matches(text: string): boolean { return /a/.test(text) }\nexport default function App() { return (<div>{answer}</div>) }\n";
        let errs = check(ok, "pattern.ts");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn date_values_cannot_cross_module_boundaries() {
        // Importers have no Date type facts, so exporting a Date (or a
        // Date-producing function/class) would let `morph check` pass and
        // the native build fail later. Reject the export instead.
        for content in [
            "export const stamp = new Date(0)\nexport default function App() { return (<div>x</div>) }\n",
            "export function make(): Date { return new Date(0) }\nexport default function App() { return (<div>x</div>) }\n",
            "export class Holder { when: Date = new Date(0) }\nexport default function App() { return (<div>x</div>) }\n",
            "const stamp = new Date(0)\nexport { stamp }\nexport default function App() { return (<div>x</div>) }\n",
            "const make = (): Date => new Date(0)\nexport { make }\nexport default function App() { return (<div>x</div>) }\n",
            "export default new Date(0)\n",
            "export default class { when: Date = new Date(0) }\n",
            "export const Holder = class { when: Date = new Date(0) }\nexport default function App() { return (<div>x</div>) }\n",
        ] {
            let found = check(content, "stamp.ts");
            assert!(
                found.iter().any(|e| {
                    e.code == "mx-js-syntax" && e.message.contains("exported across modules")
                }),
                "{content}: {found:?}"
            );
        }

        // Plain exports and functions that only use Date internally stay
        // importable.
        let ok = "export const answer = 42\nexport function stamp(): number { return Date.now() }\nexport class Plain { value = 1 }\nexport default function App() { return (<div>{answer}</div>) }\n";
        let errs = check(ok, "stamp.ts");
        assert!(!errs.iter().any(|e| e.severity == "error"), "{errs:?}");
    }

    #[test]
    fn collections_subset_is_supported_and_gated() {
        let ok = "import { morphState } from 'morph'\nconst moduleMap = new Map()\nmoduleMap.set(\"a\", 1)\nconst moduleSet = new Set([1, 2])\nexport default function App() {\n  const m = new Map([[\"a\", 1], [\"b\", 2]])\n  const s = new Set([1, 2, 2])\n  m.set(\"c\", 3)\n  s.add(3)\n  const has = m.has(\"a\") && s.has(2)\n  const v = m.get(\"a\")\n  const removed = m.delete(\"b\")\n  const setRemoved = s.delete(1)\n  const keys = m.keys()\n  const values = m.values()\n  const entries = m.entries()\n  const size = m.size + s.size + keys.length\n  for (const [k, val] of m) { console.log(k, val) }\n  for (const item of s) { console.log(item) }\n  for (const k of moduleMap.keys()) { console.log(k) }\n  m.forEach((value, key) => console.log(key, value))\n  m.forEach((value) => console.log(value))\n  m.forEach(() => console.log(\"x\"))\n  const alias = m\n  alias.set(\"z\", 1)\n  let current = new Map()\n  current = new Map([[\"k\", 2]])\n  m.clear()\n  s.clear()\n  console.log(has, v, removed, setRemoved, values, entries, size, alias.size, current.size, moduleSet.size)\n  return (<div>{size}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        for code in ["mx-js-syntax", "mx-js-member", "mx-js-op", "mx-undefined"] {
            assert!(!codes(&errs).contains(&code), "{code}: {errs:?}");
        }

        for (body, code) in [
            ("const r = m.set(\"a\", 1)\n  console.log(r)", "mx-js-syntax"),
            ("m.foo()", "mx-js-syntax"),
            ("m += 1", "mx-js-op"),
            ("if (m) { console.log(1) }", "mx-js-syntax"),
            ("console.log(m[\"size\"])", "mx-js-syntax"),
            ("const { size } = m\n  console.log(size)", "mx-js-syntax"),
            ("console.log(`${m}`)", "mx-js-syntax"),
            ("console.log([...m])", "mx-js-syntax"),
            ("for (const k in m) { console.log(k) }", "mx-js-syntax"),
            ("m.forEach((v, k, extra) => console.log(v, k, extra))", "mx-js-syntax"),
            ("m = 3", "mx-js-syntax"),
            ("console.log(m.size())", "mx-js-syntax"),
            ("function f() { return m }\n  console.log(f)", "mx-js-syntax"),
            ("async function f() { await m }\n  console.log(f)", "mx-js-syntax"),
            ("function f() { throw m }\n  console.log(f)", "mx-js-syntax"),
            ("console.log(m === m)", "mx-js-syntax"),
            ("m[\"x\"] = 1", "mx-js-syntax"),
            ("const x = m as Map<string, number>\n  console.log(x)", "mx-js-syntax"),
            ("console.log(m)", "mx-js-syntax"),
            ("const b = new Map(m)\n  console.log(b.size)", "mx-js-syntax"),
            ("const b = new Map([1, 2])\n  console.log(b.size)", "mx-js-syntax"),
            ("const cb = (v) => console.log(v)\n  m.forEach(cb)", "mx-js-syntax"),
            ("for (const [k] of m) { m.delete(k) }", "mx-js-syntax"),
            ("for (const [k] of m) { m.clear() }", "mx-js-syntax"),
            ("m.forEach((v, k) => { m.set(k, v) })", "mx-js-syntax"),
            (
                "const alias = m\n  for (const [k] of m) { alias.delete(k) }",
                "mx-js-syntax",
            ),
            (
                "const alias = m\n  for (const [k] of alias) { m.delete(k) }",
                "mx-js-syntax",
            ),
            (
                "const other = new Map()\n  let alias = m\n  alias = other\n  for (const [k] of other) { alias.delete(k) }",
                "mx-js-syntax",
            ),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  const m = new Map()\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }

        // Mutating a different collection during iteration stays allowed.
        let distinct = "import { morphState } from 'morph'\nexport default function App() {\n  const source = new Map()\n  const target = new Map()\n  const alias = target\n  for (const [k, v] of source) { target.set(k, v) }\n  source.forEach((v, k) => { alias.set(k, v) })\n  for (const item of new Set([1])) { target.set(item, item) }\n  return (<div>{target.size}</div>)\n}\n";
        let errs = check(distinct, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");

        for (body, code) in [
            ("const f = Map\n  console.log(f)", "mx-js-member"),
            ("console.log(Map.foo)", "mx-js-member"),
            ("const m: Map<string, number> = new Map()\n  console.log(m.size)", "mx-js-syntax"),
            (
                "function f(x: Map<string, number>) { return x.size }\n  console.log(f)",
                "mx-js-syntax",
            ),
            ("class C { m = new Map() }\n  console.log(new C().m.size)", "mx-js-syntax"),
            ("function f(m = new Map()) { return m.size }\n  console.log(f)", "mx-js-syntax"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }
    }

    #[test]
    fn object_array_statics_subset_is_supported_and_gated() {
        let ok = "import { morphState } from 'morph'\n\
                  const moduleBase = { a: 1 }\n\
                  const moduleMerged = Object.assign({}, moduleBase, { b: 2 })\n\
                  const moduleEntries = Object.fromEntries([[\"m\", 3]])\n\
                  const moduleFrom = Array.from([1, 2])\n\
                  const moduleOf = Array.of(\"x\", \"y\")\n\
                  export default function App() {\n\
                    const defaults = { a: 1, b: 2 }\n\
                    const merged = Object.assign({}, defaults, { b: 3 })\n\
                    const target = { x: 1 }\n\
                    const same = Object.assign(target, { y: 2 })\n\
                    const fromArray = Object.assign({}, [\"p\", \"q\"])\n\
                    const parsed = JSON.parse('{\"q\":9}')\n\
                    const fromValue = Object.assign({}, parsed)\n\
                    const pairs = [[\"k\", 1], [\"j\", 2]]\n\
                    const fromPairs = Object.fromEntries(pairs)\n\
                    const fromMap = Object.fromEntries(new Map([[\"m\", 3]]))\n\
                    const fromSet = Object.fromEntries(new Set([\"s\"]))\n\
                    const has = Object.hasOwn(merged, \"a\") && Object.hasOwn(pairs, 0) && Object.hasOwn(parsed, \"q\")\n\
                    const arr = Array.from([1, 2])\n\
                    const chars = Array.from(\"ab\")\n\
                    const arrayLike = { length: 2, 0: \"a\", 1: \"b\" }\n\
                    const fromObject = Array.from(arrayLike)\n\
                    const fromSetArr = Array.from(new Set([4, 5]))\n\
                    const fromMapArr = Array.from(new Map([[\"m\", 3]]))\n\
                    const fromValueArr = Array.from(JSON.parse('[\"x\",\"y\"]'))\n\
                    const of = Array.of(1, \"two\", true)\n\
                    const nested = Array.of([1, 2])\n\
                    console.log(moduleMerged.b, moduleEntries.m, moduleFrom.length, moduleOf[1], merged.b, same.y, fromArray[0], fromValue.q, fromPairs.k, fromMap.m, fromSet.s, has, arr.length, chars.length, fromObject.length, fromSetArr.length, fromMapArr.length, fromValueArr.length, of.length, nested[0].length)\n\
                    return (<div>{merged.b}</div>)\n\
                  }\n";
        let errs = check(ok, "App.mx");
        for code in ["mx-js-syntax", "mx-js-member", "mx-js-op", "mx-undefined"] {
            assert!(!codes(&errs).contains(&code), "{code}: {errs:?}");
        }

        for (body, code) in [
            ("const merged = Object.assign(1, { a: 1 })\n  console.log(merged)", "mx-js-syntax"),
            ("const merged = Object.assign({}, 1)\n  console.log(merged)", "mx-js-syntax"),
            (
                "const sources = [{ a: 1 }]\n  const merged = Object.assign({}, ...sources)\n  console.log(merged)",
                "mx-js-syntax",
            ),
            ("const obj = Object.fromEntries(\"nope\")\n  console.log(obj)", "mx-js-syntax"),
            ("const obj = Object.fromEntries([], [])\n  console.log(obj)", "mx-js-syntax"),
            ("const has = Object.hasOwn(\"nope\", \"a\")\n  console.log(has)", "mx-js-syntax"),
            ("const has = Object.hasOwn({ a: 1 }, { a: 1 })\n  console.log(has)", "mx-js-syntax"),
            ("const has = Object.hasOwn({ a: 1 })\n  console.log(has)", "mx-js-syntax"),
            (
                "const doubled = Array.from([1, 2], (n) => n * 2)\n  console.log(doubled)",
                "mx-js-syntax",
            ),
            ("const items = Array.from(1)\n  console.log(items)", "mx-js-syntax"),
            (
                "const items = [1, 2]\n  const out = Array.of(...items)\n  console.log(out)",
                "mx-js-syntax",
            ),
            ("const assign = Object.assign\n  console.log(assign)", "mx-js-syntax"),
            (
                "const merged = Object[\"assign\"]({}, { a: 1 })\n  console.log(merged)",
                "mx-js-syntax",
            ),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let found = check(&content, "App.mx");
            assert!(
                found.iter().any(|e| e.code == code),
                "{body:?} should report {code}, got {found:?}"
            );
        }
    }

    #[test]
    fn extended_math_members_stay_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const v = Math.trunc(1.7) + Math.sign(-2) + Math.cbrt(8) + Math.log2(8) + Math.sin(0) + Math.hypot(3, 4) + Math.atan2(1, 1) + Math.random() + Math.PI + Math.E + Math.SQRT1_2;\n  const t = Math.PI.toFixed(2);\n  return (<div>{v}{t}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn promise_resolve_stays_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const p = Promise.resolve(1);\n  async function load() { const v = await Promise.resolve(2); console.log(v); }\n  return (<div onClick={load}>{p}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn promise_static_positions() {
        let ok = "import { morphState } from 'morph'\nexport default function App() {\n  async function load() {\n    const xs = await Promise.all([1, Promise.resolve(2)]);\n    const settled = await Promise.allSettled([fetch(\"http://127.0.0.1/\"), 1]);\n    const raced = await Promise.race([Promise.resolve(\"a\"), \"b\"]);\n    const anyed = await Promise.any([1, 2]);\n    await Promise.all([]);\n    console.log(xs.length, settled.length, raced, anyed);\n  }\n  return (<div onClick={load}>x</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");

        for body in [
            "const p = Promise.all([1, 2]);",
            "const xs = await Promise.all(1);",
            "await Promise.race([fetch(\"http://127.0.0.1/\")]);",
            "Promise.resolve(fetch(\"http://127.0.0.1/\"));",
            "const p = fetch(\"http://127.0.0.1/\"); Promise.resolve(p);",
            "async function inner() { return 1; } const p = inner(); Promise.resolve(p);",
            "async function inner() { return 1; } const p = inner(); await Promise.all([p]);",
            "const make = (): Promise<number> => Promise.resolve(1); const p: Promise<number> = make(); Promise.resolve(p);",
            "return Promise.resolve();",
            "return await Promise.all([1, 2]);",
            "console.log(await Promise.all([1, 2]));",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  async function load() {{\n    {body}\n  }}\n  return (<div onClick={{load}}>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(errs.iter().any(|e| e.code == "mx-js-syntax"), "{body}: {errs:?}");
        }
    }

    #[test]
    fn promise_resolve_return_positions() {
        let ok = "import { morphState } from 'morph'\n\
                  async function load(): Promise<number> { return Promise.resolve(1); }\n\
                  const arrow = async (): Promise<number> => Promise.resolve(2);\n\
                  function sync(): Promise<number> { return Promise.resolve(3); }\n\
                  const syncArrow = (): Promise<number> => Promise.resolve(4);\n\
                  export default function App() { return (<div>x</div>) }\n";
        let errs = check(ok, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");

        for body in [
            "const f = async () => Promise.resolve(1);",
            "const f = async () => { return Promise.resolve(1); };",
            "const f = async (): Promise<number> => Promise.resolve();",
            "function f(): void { return Promise.resolve(1); }",
            "function f(): Promise<void> { return Promise.resolve(1); }",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(errs.iter().any(|e| e.code == "mx-js-syntax"), "{body}: {errs:?}");
        }
    }

    #[test]
    fn unsupported_promise_static_reports_js_member() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  Promise.reject(1);\n  return (<div>x</div>)\n}\n";
        let errs = check(content, "App.mx");
        let err = errs
            .iter()
            .find(|e| e.code == "mx-js-member")
            .unwrap_or_else(|| panic!("Promise.reject fires mx-js-member, got {errs:?}"));
        assert!(err.message.contains("Promise.reject"), "{err:?}");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn supported_builtins_stay_quiet() {
        // Lowered builtins (Math.min, JSON.parse, Object.keys, conversions)
        // must not trip mx-js-member, including nested in member chains.
        let content = "import { morphState } from 'morph'\nexport const windowConfig = { title: \"D\", width: 800, height: 600 }\nexport default function App() {\n  const o = JSON.parse('{\"a\":1}')\n  const t = Object.keys(o).join()\n  const m = Math.max(1, 9, 3)\n  const n = Number(\"42\")\n  const s = String(m)\n  const p = parseInt(\"42px\")\n  const f = Number.isFinite(m)\n  const b = Array.isArray(o)\n  return (<div>{t}{m}{n}{s}{p}{f}{b}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn shadowed_builtin_stays_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const Math = { min: (a, b) => a };\n  const v = Math.min(1, 2);\n  return (<div>{v}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn console_table_flags_but_log_is_clean() {
        let bad = "import { morphState } from 'morph'\nexport default function App() {\n  console.table([1]);\n  return (<div>x</div>)\n}\n";
        let errs = check(bad, "App.mx");
        assert!(codes(&errs).contains(&"mx-js-member"), "{errs:?}");
        let good = "import { morphState } from 'morph'\nexport default function App() {\n  console.log(1);\n  return (<div>x</div>)\n}\n";
        let errs = check(good, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
    }

    #[test]
    fn browser_global_in_string_and_comment_stays_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const s = \"see document.body for details\"; // window.title hack\n  return (<div>{s}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-global"), "{errs:?}");
    }

    #[test]
    fn real_browser_global_still_errors_once() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const t = document.title;\n  return (<div>{t}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-js-global"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn supported_js_operators_stay_quiet() {
        let content = "import { morphState } from 'morph'\n\
             const a = 1; let n = 1; n >>>= 1;\n\
             const shift = a >>> 1;\n\
             const ignored = void a;\n\
             const obj = { x: 1 };\n\
             const key = 'x';\n\
             delete obj.x;\n\
             delete obj[key];\n\
             const version = import.meta.env.APP_VERSION;\n\
             const env = import.meta.env;\n\
             export default function App() { return (<div>{shift}{ignored}{version}{env}</div>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-op"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn delete_on_non_plain_receivers_errors() {
        let cases = [
            ("const xs = [1, 2]; const v = delete xs[0];", "array element", "splice"),
            (
                "function strip(target: any) { return delete target.x } const v = strip({ x: 1 });",
                "plain object binding",
                "object literal",
            ),
            (
                "const obj = { inner: { x: 1 } }; const v = delete obj.inner.x;",
                "read directly from an object binding",
                "separate statement",
            ),
            (
                "let obj = { x: 1 }; obj = { x: 2 }; const v = delete obj.x;",
                "never reassigned",
                "const",
            ),
        ];
        for (stmts, message, hint) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\n{stmts}\nexport default function App() {{ return (<div>{{v}}</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-op")
                .unwrap_or_else(|| panic!("{stmts} fires mx-js-op, got {errs:?}"));
            assert!(err.message.contains(message), "{err:?}");
            assert!(err.suggestion.as_deref().unwrap().contains(hint), "{err:?}");
        }
    }

    #[test]
    fn import_meta_non_env_forms_error() {
        let url = "import { morphState } from 'morph'\nconst u = import.meta.url;\nexport default function App() { return (<div>{u}</div>) }\n";
        let errs = check(url, "App.mx");
        assert!(
            errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("import.meta")),
            "{errs:?}"
        );
        let write = "import { morphState } from 'morph'\nimport.meta.env.APP_VERSION = 'x';\nexport default function App() { return (<div>x</div>) }\n";
        let errs = check(write, "App.mx");
        assert!(
            errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("read-only")),
            "{errs:?}"
        );
    }

    #[test]
    fn unsupported_instanceof_operands_error() {
        // `B` is a value binding; `C` is a class and must be accepted, so
        // both live in one source to prove the distinction.
        let content = "import { morphState } from 'morph'\nclass C {}\nconst a = 1; const B = 1; const v = a instanceof B; const ok = a instanceof C;\nexport default function App() { return (<div>{v}{ok}</div>) }\n";
        let errs = check(content, "App.mx");
        let ops: Vec<_> = errs.iter().filter(|e| e.code == "mx-js-op").collect();
        assert_eq!(ops.len(), 1, "{errs:?}");
        assert!(ops[0].message.contains("`instanceof B`"), "{ops:?}");
        assert!(ops[0].message.contains("value binding"), "{ops:?}");
        assert!(!ops[0].message.contains("`instanceof C`"), "{ops:?}");
    }

    #[test]
    fn typeof_value_operands_stay_quiet() {
        let content = "import { morphState } from 'morph'\nconst a = 1; const s = typeof a; const t = typeof Array;\nexport default function App() { return (<div>{s}{t}</div>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-op"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
    }

    #[test]
    fn emittable_operators_stay_quiet() {
        let content = "import { morphState } from 'morph'\nconst a = {}; let n = 1; n += 1; n >>= 1; n |= 1; n **= 2; n &&= 3; n ||= 4; n ??= 5;\nconst p = 2 ** 8;\nconst k = \"x\" in a;\nexport default function App() { return (<div>{k}{p}{n}</div>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-op"), "{errs:?}");
    }

    #[test]
    fn untranslatable_syntax_errors_with_fixes() {
        let cases = [
            ("function* gen() { yield 1; }", "generator function", "state machine"),
            ("with (x) { y = 1; }", "`with` statement", "explicitly"),
            ("top: { break top; }", "labeled `break`", "early return"),
            ("const m = import.meta.url;", "`import.meta`", "imports or constants"),
            ("const m = import(\"./x.ts\");", "dynamic `import()`", "statically"),
            ("console.log(...[1, 2]);", "spread call arguments", "push"),
            ("const m = new Error(...[1]);", "spread constructor arguments", "explicitly"),
            ("namespace N { export const x = 1; }", "`namespace` block", "plain functions"),
        ];
        for (stmt, what, hint) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\nconst x = {{}};\n{stmt}\nexport default function App() {{ return (<div>x</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax")
                .unwrap_or_else(|| panic!("{stmt} fires mx-js-syntax, got {errs:?}"));
            assert_eq!(err.severity, "error");
            assert!(err.message.contains(what), "{err:?}");
            assert!(err.suggestion.as_deref().unwrap().contains(hint), "{err:?}");
        }
    }

    #[test]
    fn translatable_syntax_stays_quiet() {
        let content = "import { morphState } from 'morph'\nclass A { greet(): any { return 1; } }\nclass B extends A { m(): any { return super.greet(); } }\nexport default function App() {\n  const arr = [...[1]];\n  for (let i = 0; i < 2; i++) { if (i) { break; } }\n  return (<div>{arr.length}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn supported_spread_calls_stay_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [items, setItems] = morphState([1, 2]);\n  const xs = [3, 4];\n  items.push(...xs);\n  items.unshift(...xs);\n  items.splice(0, 1, ...xs);\n  const joined = items.concat(...xs);\n  const biggest = Math.max(...items);\n  return (<div>{joined.length}{biggest}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!errs.iter().any(|e| e.code == "mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn runtime_only_syntax_rejections_error() {
        let cases = [("const f = (...xs: number[]) => xs", "rest parameter")];
        for (stmt, what) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\nconst x = {{}};\n{stmt}\nexport default function App() {{ return (<div>x</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax")
                .unwrap_or_else(|| panic!("{stmt} fires mx-js-syntax, got {errs:?}"));
            assert!(err.message.contains(what), "{err:?}");
        }
    }

    #[test]
    fn tagged_templates_accept_local_tags_and_string_raw() {
        let content = "import { morphState } from 'morph'\n\
            const arrow = (strings: string[], value: number) => strings[0] + value\n\
            function rest(strings: string[], ...values: string[]) { return strings.join('') + values.join('') }\n\
            function fixed(strings: string[], a: string, b: string = 'b') { return a + b }\n\
            export default function App() {\n\
              const a = rest`a${'x'}b`;\n\
              const b = fixed`p${'A'}q`;\n\
              const c = arrow`n=${1}`;\n\
              const d = String.raw`a\\n${1}`;\n\
              return (<div>{a}{b}{c}{d}</div>)\n\
            }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn unsupported_template_tags_are_rejected() {
        let cases = [
            (
                "const tags = { f: (s: string[]) => s[0] }\nconst v = tags.f`x`",
                "template tag other than a local function or inline arrow",
            ),
            (
                "const tags = [(s: string[]) => s[0]]\nconst v = tags[0]`x`",
                "template tag other than a local function or inline arrow",
            ),
            (
                "function render(t: (s: string[]) => string) { return t`x` }",
                "template tag that is not a local function declaration",
            ),
            (
                "const g = function(s: string[]) { return s[0] }\nconst v = g`x`",
                "function-expression template tag",
            ),
            ("async function g(s: string[]) { return s[0] }\nconst v = g`x`", "async template tag"),
            ("function g<T>(s: string[]) { return s[0] }\nconst v = g`x`", "generic template tag"),
            (
                "function g(s: string[]) { return <div>{s[0]}</div> }\nconst v = g`x`",
                "component used as a template tag",
            ),
            (
                "function g(s: string[], a: string) { return a }\nconst v = g`x${'a'}${'b'}`",
                "tagged template with too many substitutions",
            ),
        ];
        for (stmt, what) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\n{stmt}\nexport default function App() {{ return (<div>x</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax" && e.message.contains(what))
                .unwrap_or_else(|| panic!("{stmt} fires mx-js-syntax, got {errs:?}"));
            assert_eq!(err.severity, "error");
        }
    }

    #[test]
    fn arguments_accept_rest_functions_constructors_and_arrows() {
        let content = "import { morphState } from 'morph'\n\
            function summary(prefix: string, ...values: number[]) {\n\
              const read = () => arguments[0];\n\
              return prefix + arguments.length + read();\n\
            }\n\
            class Box {\n\
              label = '';\n\
              constructor(label: string, ...items: number[]) {\n\
                this.label = label + arguments[1];\n\
              }\n\
            }\n\
            function run() {\n\
              const box = new Box('a', 1);\n\
              console.log(summary('p', 1), box.label);\n\
            }\n\
            run()\n\
            export default function App() { return (<div>x</div>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn arguments_misuse_is_rejected() {
        let cases = [
            ("const first = arguments[0];", "`arguments` outside a function"),
            (
                "function f(a: number) { return arguments[0] }",
                "`arguments` in a function without a rest parameter",
            ),
            (
                "function outer(...xs: number[]) { function inner() { return arguments.length } return inner() }",
                "`arguments` in a function without a rest parameter",
            ),
            (
                "function f(a = arguments[0], ...rest: number[]) { return a }",
                "`arguments` in a parameter list",
            ),
            (
                "function f(...xs: number[]) { const arguments = 1; return arguments }",
                "binding named `arguments`",
            ),
            (
                "function f(...xs: number[]) { arguments = xs; return 1 }",
                "assignment to `arguments`",
            ),
            (
                "class Base { constructor(v: string) {} } class Child extends Base { constructor(...xs: number[]) { super(String(arguments[0])) } }",
                "`arguments` in `super(...)` arguments",
            ),
            (
                "function f(xs: string[], ...rest: number[]) { return arguments.length }",
                "`arguments` with unboxable fixed parameters",
            ),
        ];
        for (stmt, what) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\n{stmt}\nexport default function App() {{ return (<div>x</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax" && e.message.contains(what))
                .unwrap_or_else(|| panic!("{stmt} fires mx-js-syntax, got {errs:?}"));
            assert_eq!(err.severity, "error");
        }
    }

    #[test]
    fn enums_inline_to_member_values() {
        let content = "import { morphState } from 'morph'\nenum Color { Red, Green = Red + 2 }\nenum Tone { Warm = \"warm\" }\nexport default function App() {\n  const c: Color = Color.Green;\n  return (<div>{c}{Tone.Warm}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn unsupported_enum_uses_are_rejected() {
        let cases = [
            ("enum Color { Red }\nconst c = Color.Blue;", "is not a member"),
            ("enum Color { Red }\nconst c = Color[0];", "computed access on enum"),
            ("enum Color { Red }\nconst c = Color;", "enum object"),
            ("enum Color { Red }\nColor.Red = 2;", "assignment to enum member"),
            ("enum Color { Red = 1, Blue = \"b\" }", "mixes number and string"),
            ("enum Color { Red = f() }", "computed initializer"),
        ];
        for (stmt, what) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\n{stmt}\nexport default function App() {{ return (<div>x</div>) }}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax" && e.message.contains(what))
                .unwrap_or_else(|| panic!("{stmt} fires mx-js-syntax, got {errs:?}"));
            assert_eq!(err.severity, "error");
        }
    }

    #[test]
    fn await_inside_async_stays_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  async function load() { await fetch(\"http://127.0.0.1\"); }\n  return (<div onClick={load}>x</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn then_chain_positions() {
        // Supported: statement-level fetch chains inside async functions.
        let ok = "import { morphState } from 'morph'\nexport default function App() {\n  async function load() {\n    fetch(\"http://127.0.0.1/\");\n    fetch(\"http://127.0.0.1/\").then((r) => console.log(r.text()));\n    fetch(\"http://127.0.0.1/\").catch((e) => console.log(e));\n    fetch(\"http://127.0.0.1/\").then((r) => console.log(r.text())).catch((e) => console.log(e));\n    fetch(\"http://127.0.0.1/\").then(() => console.log(\"ok\"));\n  }\n  return (<div onClick={load}>x</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(
            !errs
                .iter()
                .any(|e| e.code == "mx-js-syntax" && e.message.contains("`.then`/`.catch`")),
            "{errs:?}"
        );

        // Everything outside a statement-level fetch chain in an async
        // function keeps the Part 0 rejection.
        for body in [
            "const p = fetch(\"http://127.0.0.1/\").then((r) => console.log(r.text()));",
            "return fetch(\"http://127.0.0.1/\").then((r) => console.log(r.text()));",
            "await fetch(\"http://127.0.0.1/\").then((r) => console.log(r.text()));",
            "getData().then((r) => console.log(r));",
            "Promise.resolve().then((r) => console.log(r));",
            "fetch(\"http://127.0.0.1/\").then((r) => console.log(r)).then((r) => console.log(r));",
            "fetch(\"http://127.0.0.1/\").catch((e) => console.log(e)).then((r) => console.log(r));",
            "fetch(\"http://127.0.0.1/\").then((r) => console.log(r), (e) => console.log(e));",
            "fetch(\"http://127.0.0.1/\").then(async (r) => console.log(r));",
            "fetch(\"http://127.0.0.1/\").then(function (r) { console.log(r); });",
            "fetch(\"http://127.0.0.1/\").then((a, b) => console.log(a, b));",
            "fetch(\"http://127.0.0.1/\").then(({ status }) => console.log(status));",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  async function load() {{\n    {body}\n  }}\n  return (<div onClick={{load}}>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(
                errs.iter()
                    .any(|e| e.code == "mx-js-syntax" && e.message.contains("`.then`/`.catch`")),
                "{body}: {errs:?}"
            );
        }

        // A nested non-async arrow is not an async context, even inside an
        // async function.
        let nested = "import { morphState } from 'morph'\nexport default function App() {\n  async function load() {\n    const run = () => { fetch(\"http://127.0.0.1/\").then((r) => console.log(r)); };\n    run();\n  }\n  return (<div onClick={load}>x</div>)\n}\n";
        let errs = check(nested, "App.mx");
        assert!(
            errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("`.then`/`.catch`")),
            "{errs:?}"
        );
    }

    #[test]
    fn namespace_imports_from_source_modules_are_supported() {
        let content = "import { morphState } from 'morph'\nimport * as lib from './lib.ts';\nconst x = lib.token;\nconst y = lib.greet();\nconst z = typeof lib.token;\nexport default function App() { return (<div>{x}{y}{z}</div>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-op"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn namespace_imports_from_runtime_modules_error() {
        let content = "import * as lib from 'morph';\nexport default function App() { return (<div>{lib.morphState}</div>) }\n";
        let errs = check(content, "App.mx");
        let err = errs
            .iter()
            .find(|e| e.code == "mx-js-syntax")
            .unwrap_or_else(|| panic!("namespace runtime import fires mx-js-syntax, got {errs:?}"));
        assert!(err.message.contains("only supported for source modules"), "{err:?}");
    }

    #[test]
    fn namespace_members_are_read_only_values() {
        let content = "import { morphState } from 'morph'\nimport * as lib from './lib.ts';\nlib.token = \"x\";\nexport default function App() { const bare = lib; return (<div><lib.Card /></div>) }\n";
        let errs = check(content, "App.mx");
        assert!(
            errs.iter().any(|e| e.message.contains("namespace member and cannot be assigned")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.message.contains("only member access is supported")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.message.contains("Namespaced JSX tag <lib.Card>")),
            "{errs:?}"
        );
    }

    #[test]
    fn namespace_enum_typeof_and_non_class_instanceof_error() {
        let mut enums = HashMap::new();
        enums.insert(
            "lib.Kind".to_string(),
            MxEnum {
                name: "Kind".to_string(),
                members: Vec::new(),
                exported: true,
                is_const: false,
            },
        );
        let mut classes = ImportedClassExports::default();
        classes.classes.insert("lib.Dog".to_string());
        let content = "import { morphState } from 'morph'\nimport * as lib from './lib.ts';\nconst a = typeof lib.Kind;\nconst b = 1 instanceof lib.Dog;\nconst c = 1 instanceof lib.Cat;\nexport default function App() { return (<div>{a}{b}{c}</div>) }\n";
        let errs = check_with_imports_and_enums(
            content,
            "App.mx",
            &ImportedRestSignatures::default(),
            &enums,
            &classes,
        );
        let ops: Vec<_> = errs.iter().filter(|e| e.code == "mx-js-op").collect();
        assert!(ops.iter().any(|e| e.message.contains("`typeof lib.Kind`")), "{ops:?}");
        assert!(ops.iter().any(|e| e.message.contains("`instanceof lib.Cat`")), "{ops:?}");
        assert!(!ops.iter().any(|e| e.message.contains("`instanceof lib.Dog`")), "{ops:?}");
    }

    #[test]
    fn cpp_keyword_bindings_error() {
        for name in ["int", "goto", "double", "template", "co_await"] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  const {name} = 1;\n  return (<div>{name}</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax")
                .unwrap_or_else(|| panic!("{name} fires mx-js-syntax, got {errs:?}"));
            assert!(err.message.contains("C++ keyword as a binding name"), "{err:?}");
        }
    }

    #[test]
    fn cpp_keyword_class_members_error() {
        let content = "import { morphState } from 'morph'\nclass C {\n  int = 1;\n  delete() { return 1 }\n}\nexport default function App() { return (<div>x</div>) }\n";
        let errs = check(content, "App.mx");
        let members: Vec<_> = errs
            .iter()
            .filter(|e| e.code == "mx-js-syntax" && e.message.contains("class member"))
            .collect();
        assert_eq!(members.len(), 2, "{errs:?}");
    }

    #[test]
    fn type_only_positions_stay_quiet() {
        // Type aliases and annotations are erased; rest params and keyword
        // names inside them must not resolve to runtime C++ bindings.
        let content = "import { morphState } from 'morph'\nimport type { double } from './types.ts';\nimport { type float } from './types.ts';\ntype F = (...args: string[]) => void;\ntype long = number;\nconst unused: F | undefined = undefined;\nexport default function App() {\n  const x: long = 1;\n  return (<div>{x}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn unknown_component_has_no_duplicate_undefined() {
        let content = "import { morphState } from 'morph'\nexport default function App() { return (<Frob>x</Frob>) }\n";
        let errs = check(content, "App.mx");
        assert!(codes(&errs).contains(&"mx-component-unknown"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn nested_builtin_calls_stay_quiet() {
        // Nested lowered calls (Object.keys(o).join()) must see the inner
        // root: previously the inner call was never visited and the bare
        // root fell through to mx-js-member.
        let content = "import { morphState } from 'morph'\nexport const windowConfig = { title: \"D\", width: 800, height: 600 }\nexport default function App() {\n  const [a, setA] = morphState([1, 2, 3])\n  const o = JSON.parse('{\"a\":1}')\n  const u = Object.keys(o)\n  const t = Object.keys(o).join()\n  const m = Math.sqrt(2).toFixed(3)\n  console.log(\"arr\", a.join(\"-\"), a.slice(1).join(), a.concat([4]).join(), a.includes(2), a.indexOf(3), a.at(-1))\n  console.log(\"obj\", JSON.stringify(o), Object.keys(o).join())\n  console.log(t, u, m)\n  return (<div>{t}{u}{m}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
    }

    #[test]
    fn nested_unsupported_member_still_errors_once() {
        // The deeper traversal must not double-report: one member error.
        let content = "import { morphState } from 'morph'\nexport const windowConfig = { title: \"D\", width: 800, height: 600 }\nexport default function App() {\n  const t = Math.imul(2, 3).toFixed(2)\n  return (<div>{t}</div>)\n}\n";
        let errs = check(content, "App.mx");
        let member_errs = errs.iter().filter(|e| e.code == "mx-js-member").count();
        assert_eq!(member_errs, 1, "{errs:?}");
    }
    #[test]
    fn transposed_prop_typo_suggests() {
        let content = "import { morphState } from 'morph'\nexport default function App() { return (<div sytle=\"x\">x</div>) }\n";
        let errs = check(content, "App.mx");
        let err = errs.iter().find(|e| e.code == "mx-prop").expect("mx-prop fires");
        assert!(err.suggestion.as_deref().unwrap().contains("style"), "{err:?}");
    }

    #[test]
    fn inline_style_unknown_prop_is_an_error() {
        let content = "import { morphState } from 'morph'\nexport default function App() { return (<div style={{ float: \"left\", color: \"red\" }}>x</div>) }\n";
        let errs = check(content, "App.mx");
        let err = errs.iter().find(|e| e.code == "mx-style-prop").expect("mx-style-prop fires");
        assert_eq!(err.severity, "error");
        assert!(err.message.contains("float"), "{err:?}");
        assert!(err.message.contains("<div>"), "{err:?}");
    }

    #[test]
    fn inline_style_known_props_are_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() { return (<div style={{ backgroundColor: \"red\", width: \"10px\" }}>x</div>) }\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-style-prop"), "{errs:?}");
    }

    #[test]
    fn unimplemented_methods_error_with_receiver() {
        let cases = [
            (
                "const [name] = morphState(\"ada\");\n  const v = name.toFancyCase();",
                "toFancyCase",
                "strings",
            ),
            (
                "const [items, setItems] = morphState([1, 2]);\n  const v = items.toFancySort();",
                "toFancySort",
                "arrays",
            ),
            ("const v = \"abc\".length();", "length", "strings"),
        ];
        for (body, method, kind) in cases {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>{{v}}</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-method")
                .unwrap_or_else(|| panic!(".{method} fires mx-js-method, got {errs:?}"));
            assert_eq!(err.severity, "error");
            assert!(err.message.contains(&format!(".{method}()")), "{err:?}");
            assert!(err.message.contains(kind), "{err:?}");
        }
    }

    #[test]
    fn part_4e_methods_are_supported() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [items] = morphState([1, 2, 3]);\n  const a = items.findLast((x) => x < 3);\n  const b = items.toSorted((a, b) => a - b);\n  const c = items.with(0, 9);\n  items.copyWithin();\n  const z = items.toSpliced();\n  const d = \"abc\".at(-1);\n  const e = \"abc\".codePointAt(0);\n  const f = \"a\".concat(\"b\");\n  const u = new URL(\"https://example.com/a?x=1\");\n  const g = u.href;\n  const p = new URLSearchParams(\"a=1\");\n  p.append(\"b\", \"2\");\n  const h = p.get(\"a\");\n  return (<div>{a}{b}{c}{d}{e}{f}{g}{h}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-method"), "{errs:?}");
        assert!(!codes(&errs).contains(&"mx-js-member"), "{errs:?}");
    }

    #[test]
    fn part_4e_rejects_bad_shapes() {
        let cases = [
            ("const u = new URL();", "mx-js-syntax"),
            ("const u = new URL(\"https://a.test\", \"https://b.test\", \"c\");", "mx-js-syntax"),
            ("const u = new URL(\"https://a.test\"); u.href = \"x\";", "mx-js-syntax"),
            ("const u = new URL(\"https://a.test\"); const v = u.portNumber;", "mx-js-member"),
            ("const p = new URLSearchParams(\"a=1\", \"b=2\");", "mx-js-syntax"),
            ("const p = new URLSearchParams(\"a=1\"); p.size = 2;", "mx-js-syntax"),
            ("const p = new URLSearchParams(\"a=1\"); p.clear();", "mx-js-member"),
            ("const p = new URLSearchParams(\"a=1\"); p.append(\"b\");", "mx-js-syntax"),
            ("const r = String.raw(\"a\");", "mx-js-syntax"),
            ("const f = String.fromCharCode;", "mx-js-syntax"),
            ("const f = Number.parseInt;", "mx-js-syntax"),
            ("const has = (1).hasOwnProperty(\"a\");", "mx-js-method"),
            ("const s = \"abc\".toSorted();", "mx-js-method"),
            ("const next = [1, 2].with(0);", "mx-js-syntax"),
        ];
        for (body, code) in cases {
            let content = format!(
                "export default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(errs.iter().any(|e| e.code == code), "expected {code} for {body}: {errs:?}");
        }
    }

    #[test]
    fn implemented_methods_and_unknown_receivers_stay_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [name] = morphState(\"ada\");\n  const [items] = morphState([1, 2]);\n  items.push(3);\n  const v = name.toUpperCase();\n  return (<div>{v}{items.length}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-method"), "{errs:?}");
        let unknown = "import { morphState } from 'morph'\nexport default function App({ data }: any) {\n  const v = data.anything.deeper();\n  return (<div>{v}</div>)\n}\n";
        let errs = check(unknown, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-method"), "{errs:?}");
    }

    #[test]
    fn unsupported_window_members_report_window_member() {
        let content = "import { useWindow } from 'morph'\nexport default function App() {\n  const win = useWindow()\n  const bad = win.ready()\n  const size = win.size\n  const indexed = win[0]\n  return (<div>{bad}{size}{indexed}</div>)\n}\n";
        let errs = check(content, "App.mx");
        let window_errs: Vec<_> = errs.iter().filter(|e| e.code == "mx-window-member").collect();
        assert_eq!(window_errs.len(), 3, "{errs:?}");
        assert!(window_errs.iter().all(|e| e.severity == "error"), "{window_errs:?}");
        assert!(window_errs.iter().any(|e| e.message.contains(".ready")), "{window_errs:?}");
        assert!(window_errs.iter().any(|e| e.message.contains(".size")), "{window_errs:?}");
        assert!(
            window_errs.iter().any(|e| e.message.contains("Computed member")),
            "{window_errs:?}"
        );
        assert!(!codes(&errs).contains(&"mx-undefined"), "{errs:?}");
    }

    #[test]
    fn direct_window_calls_are_checked_without_a_local() {
        let content = "import { useWindow } from 'morph'\nexport default function App() {\n  return (<div>{useWindow().title}{useWindow().ready()}</div>)\n}\n";
        let errs = check(content, "App.mx");
        let window_errs: Vec<_> = errs.iter().filter(|e| e.code == "mx-window-member").collect();
        assert_eq!(window_errs.len(), 1, "{errs:?}");
        assert!(window_errs[0].message.contains(".ready"), "{window_errs:?}");
    }

    #[test]
    fn late_window_assignments_mark_the_declared_binding() {
        let content = "import { useWindow } from 'morph'\nexport default function App() {\n  let win;\n  win = useWindow();\n  const bad = win.ready()\n  return (<div>{bad}</div>)\n}\n";
        let errs = check(content, "App.mx");
        let window_errs: Vec<_> = errs.iter().filter(|e| e.code == "mx-window-member").collect();
        assert_eq!(window_errs.len(), 1, "{errs:?}");
        assert!(window_errs[0].message.contains(".ready"), "{window_errs:?}");

        let ok = "import { useWindow } from 'morph'\nexport default function App() {\n  let win = null;\n  win = useWindow();\n  win.title = \"ready\"\n  return (<div>{win.title}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(!codes(&errs).contains(&"mx-window-member"), "{errs:?}");
    }

    #[test]
    fn late_window_assignment_does_not_leak_across_shadowing() {
        let content = "import { useWindow } from 'morph'\nexport default function App() {\n  let win;\n  win = useWindow();\n  function label(win: string) { return win.toUpperCase() }\n  win.title = label(\"hi\")\n  return (<div>{win.title}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-window-member"), "{errs:?}");
    }

    #[test]
    fn supported_window_members_stay_quiet() {
        let content = "import { Window, useWindow } from 'morph'\nfunction retitle(w: Window, title: string) {\n  w.title = title\n  w.navigate(\"/settings\")\n  w.close()\n  w.show()\n  w.hide()\n  w.maximize()\n  w.unmaximize()\n  w.minimize()\n  w.restore()\n  w.focus()\n  w.setFullScreen(true)\n  w.on('close', () => {})\n  return w.closed || w.isMaximized() || w.isMinimized() || w.isFocused() || w.isFullScreen() || w.isVisible()\n}\nexport default function App() {\n  const win = useWindow()\n  const typed: Window = useWindow(\"main\")\n  const open = retitle(win, \"hi\") && retitle(typed, \"bye\")\n  return (<div>{win.title}{open}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-window-member"), "{errs:?}");
    }

    #[test]
    fn shadowed_non_window_binding_keeps_its_members() {
        let content = "import { useWindow } from 'morph'\nexport default function App() {\n  const win = useWindow()\n  function label(win: string) { return win.toUpperCase() }\n  win.title = label(\"hi\")\n  return (<div>{win.title}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-window-member"), "{errs:?}");
    }

    #[test]
    fn component_destructuring_and_nested_loops_stay_quiet() {
        let array = "import { morphState } from 'morph'\nexport default function App() {\n  const [a, b] = [1, 2];\n  return (<div>{a}</div>)\n}\n";
        let errs = check(array, "App.mx");
        assert!(
            !errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("destructuring")),
            "{errs:?}"
        );
        let obj = "import { morphState } from 'morph'\nexport default function App() {\n  const { x } = { x: 1 };\n  return (<div>{x}</div>)\n}\n";
        let errs = check(obj, "App.mx");
        assert!(
            !errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("destructuring")),
            "{errs:?}"
        );
        // Nested blocks and loop heads translate wholesale.
        let ok = "import { morphState } from 'morph'\nexport default function App() {\n  const [c, setC] = morphState(0);\n  let out = 0;\n  if (c > 0) {\n    const [a] = [1];\n    out = a;\n  }\n  for (const [k, v] of [[1, 2]]) {\n    out = k;\n  }\n  return (<div>{out}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(
            !errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("destructuring")),
            "{errs:?}"
        );
    }

    #[test]
    fn state_pair_pattern_stays_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [v, setV] = morphState(0);\n  return (<div>{v}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(
            !errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("destructuring")),
            "{errs:?}"
        );
        assert!(!codes(&errs).contains(&"mx-state-init"), "{errs:?}");
    }

    #[test]
    fn non_literal_state_init_errors() {
        for (init, hint) in [
            ("{ name: \"Ada\" }", "per field"),
            ("base", "literal value"),
            ("base + 1", "plain literal"),
            ("`tpl${1}`", "plain literal"),
            ("null", "plain literal"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nconst base = 5;\nexport default function App() {{\n  const [v, setV] = morphState({init});\n  return (<div>{{v}}</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-state-init")
                .unwrap_or_else(|| panic!("{init} fires mx-state-init, got {errs:?}"));
            assert_eq!(err.severity, "error");
            assert!(err.suggestion.as_deref().unwrap().contains(hint), "{err:?}");
        }
    }

    #[test]
    fn state_non_pair_patterns_error() {
        for decl in [
            "const count = morphState(0);",
            "const [v] = morphState(0);",
            "const { v } = morphState(0);",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {decl}\n  return (<div>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(codes(&errs).contains(&"mx-state-pattern"), "{decl}: {errs:?}");
        }
    }

    #[test]
    fn function_and_object_const_inits_stay_quiet() {
        // Arrow/function consts lower like inner functions; object
        // literals lower to JsObject. Neither is a syntax error.
        for init in ["() => 1", "function() { return 1; }", "{ tag: \"x\" }"] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  const h = {init};\n  return (<div>{{h}}</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(!errs.iter().any(|e| e.code == "mx-js-syntax"), "{init}: {errs:?}");
        }
    }

    #[test]
    fn function_valued_object_props_supported_and_rejected() {
        // Inline arrows, function expressions, method shorthand, shorthand
        // identifiers, and nested objects all lower to callable carriers.
        for body in [
            "const handlers = { cleanup: () => 1 };",
            "const handlers = { cleanup: (x: number) => x + 1 };",
            "const handlers = { cleanup: function() { return 1 } };",
            "const cleanup = () => 1; const handlers = { cleanup };",
            "const handlers = { cleanup() { return 1 } };",
            "const handlers = { nested: { cleanup: () => 1 } };",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div/>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(!codes(&errs).contains(&"mx-js-syntax"), "{body}: {errs:?}");
        }

        // Shapes whose JS semantics need async/rest/generic handling that
        // the callable carrier cannot preserve stay rejected.
        for (body, message) in [
            ("const handlers = { cleanup: async () => 1 };", "async"),
            ("const handlers = { cleanup: (...args: number[]) => 1 };", "rest"),
            ("const handlers = { cleanup<T>(x: T) { return x } };", "generic"),
            ("const cleanup = (x) => x; const handlers = { cleanup };", "untyped"),
            (
                "const a = () => 1; const b = () => 2; const handlers = { cleanup: a ? a : b };",
                "computed",
            ),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div/>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax")
                .unwrap_or_else(|| panic!("{body} should be rejected: {errs:?}"));
            assert!(err.message.contains(message), "{body}: {err:?}");
        }

        // Module-scope globals initialize before function definitions, so a
        // stored reference needs the prototype's declared return type.
        let unannotated = "import { morphState } from 'morph'\nfunction greet(name: string) { return \"hi \" + name }\nconst handlers = { label: greet };\nexport default function App() {\n  return (<div>{handlers.label(\"x\")}</div>)\n}\n";
        let errs = check(unannotated, "App.mx");
        assert!(
            errs.iter().any(|e| e.code == "mx-js-syntax"
                && e.message.contains("module-scope function-valued object property")),
            "{errs:?}"
        );
        let annotated = "import { morphState } from 'morph'\nfunction greet(name: string): string { return \"hi \" + name }\nconst handlers = { label: greet };\nexport default function App() {\n  return (<div>{handlers.label(\"x\")}</div>)\n}\n";
        let errs = check(annotated, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");

        let errs = check(
            "import { morphState } from 'morph'\nexport default function App() {\n  const handlers = { name: \"a\", nested: { count: 1 } };\n  return (<div>{handlers.name}</div>)\n}\n",
            "App.mx",
        );
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn class_expression_positions() {
        // Module scope gets a module-visible named class.
        let ok = "const C = class { m() { return 1; } };\nexport default function App() {\n  return (<div>{C.name}</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(
            !errs
                .iter()
                .any(|e| e.code == "mx-js-syntax" && e.message.contains("class expression")),
            "{errs:?}"
        );

        // Only a direct module-scope const/let initializer lowers to a
        // named class.
        for body in [
            "const make = () => class { m() { return 1; } };",
            "const arr = [class { m() { return 1; } }];",
            "var C = class { m() { return 1; } };",
            "let C; C = class { m() { return 1; } };",
            "function make() { const C = class { m() { return 1; } }; return new C(); }",
            "const make = () => { const C = class { m() { return 1; } }; return new C(); };",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(
                errs.iter()
                    .any(|e| e.code == "mx-js-syntax" && e.message.contains("class expression")),
                "{body}: {errs:?}"
            );
        }

        // A module-level function body also gets only a local C++ class;
        // metadata cannot follow the value to callers, so it stays rejected.
        let module_fn = "function make() { const C = class { m() { return 1; } }; return new C(); }\nexport default function App() {\n  return (<div>x</div>)\n}\n";
        let errs = check(module_fn, "App.mx");
        assert!(
            errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("class expression")),
            "{errs:?}"
        );

        // Component consts translate as expressions, so even a direct
        // initializer has no class-declaration path.
        let component = "export default function App() {\n  const C = class { m() { return 1; } };\n  return (<div>{C.name}</div>)\n}\n";
        let errs = check(component, "App.mx");
        assert!(
            errs.iter().any(|e| e.code == "mx-js-syntax" && e.message.contains("class expression")),
            "{errs:?}"
        );
    }

    #[test]
    fn timer_extra_args_positions() {
        // Supported: inline arrow callbacks that can receive the trailing
        // arguments. Extra arguments beyond the parameter list are ignored,
        // matching JS.
        let ok = "import { morphState } from 'morph'\nexport default function App() {\n  setTimeout((a, b) => console.log(a + b), 0, 1, 2);\n  setTimeout(() => console.log(\"ignored\"), 0, 1);\n  setTimeout((a, b = 2) => console.log(a + b), 0, 1, 5);\n  setInterval((n) => console.log(n), 10, 7);\n  setTimeout((a, b) => console.log(a + b), 0, 1, 2, 3);\n  return (<div>x</div>)\n}\n";
        let errs = check(ok, "App.mx");
        assert!(
            !errs.iter().any(|e| e.code == "mx-js-syntax"
                && e.message.contains("timer callback arguments")),
            "{errs:?}"
        );

        // Anything the forwarding lowering cannot satisfy stays rejected.
        for body in [
            "const handler = () => {}; setTimeout(handler, 0, 1);",
            "setTimeout((...args) => console.log(args), 0, 1);",
            "setTimeout((a, b) => console.log(a + b), 0, 1);",
            "setTimeout((a, b = 2) => console.log(a + b), 0, 1);",
            "setInterval((a, b) => console.log(a + b), 0, 1);",
            "setTimeout(function (a) { console.log(a); }, 0, 1);",
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            assert!(
                errs.iter()
                    .any(|e| e.code == "mx-js-syntax"
                        && e.message.contains("timer callback arguments")),
                "{body}: {errs:?}"
            );
        }
    }

    #[test]
    fn part0_contract_violations_error() {
        for (body, expected) in [
            ("fetch(\"http://example.com\").then((r) => r);", "Promise `.then`/`.catch` chains"),
            ("JSON.parse(\"{}\", (k, v) => v);", "`JSON.parse` reviver arguments"),
            ("JSON.stringify({}, null, 2);", "`JSON.stringify` replacer/space arguments"),
            ("const handler = () => {}; setTimeout(handler, 0, 1);", "timer callback arguments"),
        ] {
            let content = format!(
                "import {{ morphState }} from 'morph'\nexport default function App() {{\n  {body}\n  return (<div>x</div>)\n}}\n"
            );
            let errs = check(&content, "App.mx");
            let err = errs
                .iter()
                .find(|e| e.code == "mx-js-syntax")
                .unwrap_or_else(|| panic!("{body} fires mx-js-syntax, got {errs:?}"));
            assert!(err.message.contains(expected), "{body}: {err:?}");
        }
    }

    #[test]
    fn switch_and_for_in_stay_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const level = 2;\n  switch (level) { case 2: break; default: break; }\n  const status = \"ready\";\n  switch (status) { case \"ready\": break; default: break; }\n  const obj = { a: 1 };\n  for (const k in obj) { console.log(k); }\n  const xs = [10, 20];\n  for (const i in xs) { console.log(i); }\n  return (<div>x</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-js-syntax"), "{errs:?}");
    }

    #[test]
    fn plain_consts_and_declarations_stay_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [c, setC] = morphState(0);\n  const t = 1;\n  function h() { return t; }\n  class K { m() { return 1; } }\n  return (<div>{h()}{t}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(
            !errs.iter().any(|e| e.code == "mx-js-syntax"
                && (e.message.contains("component bodies")
                    || e.message.contains("component consts"))),
            "{errs:?}"
        );
    }

    #[test]
    fn literal_state_inits_stay_quiet() {
        let content = "import { morphState } from 'morph'\nexport default function App() {\n  const [a, sa] = morphState(\"x\");\n  const [b, sb] = morphState(5);\n  const [c, sc] = morphState(true);\n  const [d, sd] = morphState([1, \"a\"]);\n  const [e, se] = morphState(-5);\n  return (<div>{a}</div>)\n}\n";
        let errs = check(content, "App.mx");
        assert!(!codes(&errs).contains(&"mx-state-init"), "{errs:?}");
    }

    #[test]
    fn unclosed_paren_points_at_opening_delimiter() {
        let content = "export default function App() {\n  const total = (1 + 2\n  console.log(\"total\", total)\n  return (<body><text>{total}</text></body>)\n}\n";
        let errs = check(content, "App.mx");
        assert_eq!(errs.len(), 1, "one root syntax error, no panic noise: {errs:?}");
        let err = &errs[0];
        assert_eq!(err.code, "parse-error");
        assert_eq!((err.line, err.col), (2, 17), "{err:?}");
        assert_eq!(err.message, "Unclosed `(`", "{err:?}");
        let hint = err.suggestion.as_deref().unwrap_or("");
        assert!(hint.contains("add the missing `)`"), "{err:?}");
        assert!(hint.contains("line 3, column 3"), "{err:?}");
    }

    #[test]
    fn unclosed_brace_points_at_opening_delimiter() {
        let content = "export default function App() {\n  const x = 1\n  return (<body><text>{x}</text></body>)\n";
        let errs = check(content, "App.mx");
        let err = errs.iter().find(|e| e.code == "parse-error").expect("parse error");
        assert_eq!((err.line, err.col), (1, 31), "{err:?}");
        assert_eq!(err.message, "Unclosed `{`", "{err:?}");
        assert!(
            err.suggestion.as_deref().is_some_and(|hint| hint.contains("add the missing `}`")),
            "{err:?}"
        );
        assert!(!errs.iter().any(|e| e.code == "parse-panic"), "{errs:?}");
    }

    #[test]
    fn unterminated_string_points_at_the_quote_with_a_hint() {
        let content = "export default function App() {\n  const s = \"oops\n  return (<body><text>{s}</text></body>)\n}\n";
        let errs = check(content, "App.mx");
        let err = errs.iter().find(|e| e.code == "parse-error").expect("parse error");
        assert_eq!((err.line, err.col), (2, 13), "{err:?}");
        assert_eq!(err.message, "Unterminated string", "{err:?}");
        assert_eq!(err.suggestion.as_deref(), Some("Add the closing quote"), "{err:?}");
    }

    #[test]
    fn parse_mx_str_reports_the_underlying_syntax_error() {
        let error = crate::parse_mx_str(
            "export default function App() {\n  const total = (1 + 2\n}\n",
            "App.mx",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("Parse errors in App.mx"), "{error}");
        assert!(error.contains("Expected"), "{error}");
        assert!(!error.contains("Parser panicked"), "{error}");
    }
}
