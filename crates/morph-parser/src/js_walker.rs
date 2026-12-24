use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;

use super::ast_types::*;
use super::enums::{evaluate_enum, MxEnum};

// ── Helpers ────────────────────────────────────────────────────────────────

fn camel_to_kebab(s: &str) -> String {
    let mut result = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            result.push('-');
        }
        result.push(c.to_ascii_lowercase());
    }
    result
}

fn escape_js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn normalize_jsx_text(raw: &str) -> Option<String> {
    if !raw.contains('\n') {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(trimmed.to_string());
    }
    let lines: Vec<&str> = raw.lines().map(str::trim).collect();
    let mut first = -1i32;
    let mut last = -1i32;
    for (i, ln) in lines.iter().enumerate() {
        if !ln.is_empty() {
            if first < 0 {
                first = i32::try_from(i).unwrap_or(i32::MAX);
            }
            last = i32::try_from(i).unwrap_or(i32::MAX);
        }
    }
    if first < 0 {
        return Some(" ".to_string());
    }
    let parts: Vec<&str> = lines[(first as usize)..=(last as usize)]
        .iter()
        .filter(|ln| !ln.is_empty())
        .copied()
        .collect();
    Some(parts.join(" "))
}

#[allow(dead_code)]
fn member_expr_to_string(expr: &MemberExpression) -> String {
    match expr {
        MemberExpression::ComputedMemberExpression(c) => {
            format!("{}[...]", member_expr_obj_str(&c.object))
        }
        MemberExpression::StaticMemberExpression(s) => {
            format!("{}.{}", member_expr_obj_str(&s.object), s.property.name)
        }
        MemberExpression::PrivateFieldExpression(p) => {
            format!("{}#{}", member_expr_obj_str(&p.object), p.field.name)
        }
    }
}

#[allow(dead_code)]
fn member_expr_obj_str(expr: &Expression) -> String {
    match expr {
        Expression::Identifier(id) => id.name.to_string(),
        _ => expr.span().source_text("").to_string(),
    }
}

fn is_member_expr_callee(expr: &Expression, obj: &str, prop: &str) -> bool {
    // Check for `obj.prop` via StaticMemberExpression / Chain etc.
    if let Some(MemberExpression::StaticMemberExpression(s)) = expr.as_member_expression() {
        if let Expression::Identifier(id) = &s.object {
            return id.name.as_str() == obj && s.property.name.as_str() == prop;
        }
    }
    false
}

fn extract_string_lit(expr: &Expression) -> Option<String> {
    if let Expression::StringLiteral(sl) = expr {
        Some(sl.value.to_string())
    } else {
        None
    }
}

/// Unwrap the TypeScript spellings that do not change a runtime value
/// (`as const`, `satisfies`, `!`, and parentheses).
fn unwrap_paren_expr<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(paren) => unwrap_paren_expr(&paren.expression),
        Expression::TSAsExpression(ts) => unwrap_paren_expr(&ts.expression),
        Expression::TSSatisfiesExpression(ts) => unwrap_paren_expr(&ts.expression),
        Expression::TSNonNullExpression(ts) => unwrap_paren_expr(&ts.expression),
        _ => expr,
    }
}

/// The object literal behind `windowConfig`.
pub(crate) fn window_config_object<'a, 'b>(
    expr: &'b Expression<'a>,
) -> Option<&'b ObjectExpression<'a>> {
    match unwrap_paren_expr(expr) {
        Expression::ObjectExpression(obj) => Some(obj),
        _ => None,
    }
}

fn binding_ident_name(bp: &BindingPattern) -> Option<String> {
    if let BindingPattern::BindingIdentifier(id) = bp {
        Some(id.name.to_string())
    } else {
        None
    }
}

/// Every identifier bound by a pattern, in source order. Nested object and
/// array patterns, defaults, and rest elements all contribute.
fn collect_binding_names(bp: &BindingPattern, out: &mut Vec<String>) {
    match bp {
        BindingPattern::BindingIdentifier(id) => {
            let name = id.name.to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                collect_binding_names(&property.value, out);
            }
            if let Some(rest) = &object.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array.elements.iter().flatten() {
                collect_binding_names(element, out);
            }
            if let Some(rest) = &array.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => collect_binding_names(&assign.left, out),
    }
}

/// Stable hidden name for the value a component-body destructuring
/// declaration is unwrapped from. Span starts are unique per declarator, so
/// the extraction and body-flow passes agree without shared state.
fn destructure_source_name(decl: &VariableDeclarator) -> String {
    format!("__morph_destructure_{}", decl.span.start)
}

impl<'src> MxWalker<'src> {
    /// Name behind a `ModuleExportName` (`foo`, `foo` in `as foo`, or a
    /// string-literal export name).
    fn export_name(name: &ModuleExportName) -> String {
        match name {
            ModuleExportName::IdentifierName(id) => id.name.to_string(),
            ModuleExportName::IdentifierReference(r) => r.name.to_string(),
            ModuleExportName::StringLiteral(lit) => lit.value.to_string(),
        }
    }
}

fn binding_array_elements(bp: &BindingPattern) -> Option<Vec<Option<String>>> {
    if let BindingPattern::ArrayPattern(arr) = bp {
        Some(
            arr.elements.iter().map(|e| e.as_ref().and_then(|bp| binding_ident_name(bp))).collect(),
        )
    } else {
        None
    }
}

fn build_line_offsets(source: &str) -> Vec<usize> {
    let mut offs = vec![0];
    for (i, ch) in source.char_indices() {
        if ch == '\n' {
            offs.push(i + 1);
        }
    }
    offs
}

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
    let col = offset.saturating_sub(last) + 1;
    (line, col)
}

#[inline]
fn offset_to_line_col_fast(offsets: &[usize], offset: u32) -> (usize, usize) {
    let off = offset as usize;
    let line = match offsets.binary_search(&off) {
        Ok(idx) => idx + 1,
        Err(idx) => idx,
    };
    let line_start = offsets[line.saturating_sub(1)];
    (line, off.saturating_sub(line_start) + 1)
}

/// Parse a TS object-type annotation into declared props.
/// Purely textual; nested regions are respected, unparseable input is
/// skipped.
fn parse_props_annotation(ann: &str) -> Vec<ComponentProp> {
    let mut s = ann.trim();
    if let Some(rest) = s.strip_prefix(':') {
        s = rest.trim();
    }
    if s.starts_with('{') {
        let bytes = s.as_bytes();
        let mut depth = 0i32;
        let mut i = 0usize;
        let mut in_str: Option<u8> = None;
        let mut end = None;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = in_str {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    in_str = None;
                }
                i += 1;
                continue;
            }
            match b {
                b'"' | b'\'' | b'`' => in_str = Some(b),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        if let Some(e) = end {
            s = s[1..e].trim();
        } else {
            return Vec::new();
        }
    }
    let mut props = Vec::new();
    for member in split_top_level_props(s) {
        let m = member.trim();
        if m.is_empty() {
            continue;
        }
        let m = m.strip_prefix("readonly ").map_or(m, str::trim);
        if m.starts_with('[') || m.starts_with("...") {
            continue;
        }
        let name_end = m
            .char_indices()
            // Identifier chars: `_`, `$` or alphanumeric at any position.
            // (The old `*i == 0 && ...` prefix was dead code: the trailing
            // alternatives already accepted `_`/`$` everywhere, so the
            // condition was equivalent to this for every index.)
            .take_while(|(_i, c)| *c == '_' || *c == '$' || c.is_alphanumeric())
            .map(|(i, c)| i + c.len_utf8())
            .last()
            .unwrap_or(0);
        if name_end == 0 {
            continue;
        }
        let name = m[..name_end].to_string();
        let rest = m[name_end..].trim_start();
        let (optional, rest) =
            rest.strip_prefix('?').map_or((false, rest), |r| (true, r.trim_start()));
        let Some(ty) = rest.strip_prefix(':') else { continue };
        props.push(ComponentProp {
            name: name.clone(),
            local: name,
            prop_type: ty.trim().to_string(),
            optional,
        });
    }
    props
}

fn split_top_level_props(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut in_str: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' | b'`' => in_str = Some(b),
            b'=' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                i += 1;
            }
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'>' | b')' | b']' | b'}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            b',' | b';' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

// ── Walker ─────────────────────────────────────────────────────────────────

/// Statically known JSX spread sources while parsing one component.
///
/// `objects` maps a `const` binding to the prop map its object literal
/// would produce at a spread site (values are member expressions on the
/// binding, so later object mutation stays visible). `shadowed` records
/// every other top-level `const`/`let` name in the component body so a
/// local binding never falls back to a same-named module object.
#[derive(Default, Clone)]
struct SpreadScope {
    component: String,
    props_param: String,
    props: Vec<String>,
    objects: HashMap<String, HashMap<String, JsxPropValue>>,
    shadowed: HashSet<String>,
    /// Source accessors naming this component's children slot
    /// (`children`, `props.children`, a renamed destructure local).
    /// JSX expressions in exactly these shapes parse to
    /// [`JsxNode::Children`]; every other use stays a runtime
    /// expression for the linter/IR builder to reject.
    children_accessors: Vec<String>,
}

pub struct MxWalker<'src> {
    source: &'src str,
    line_offsets: Vec<usize>,
    pub imports: Vec<MxImport>,
    pub window_config: Option<WindowConfig>,
    pub components: Vec<MxComponent>,
    pub shared_bindings: Vec<SharedBinding>,
    pub event_bindings: Vec<EventBinding>,
    pub state_vars: Vec<StateVar>,
    pub effects: Vec<MxEffect>,
    pub inner_functions: Vec<InnerFunction>,
    pub function_declarations: Vec<InnerFunction>,
    pub class_declarations: Vec<ClassDecl>,
    /// Top-level enums with evaluated values. Unsupported enums are left
    /// for the linter, which reports them with source positions.
    pub enum_declarations: Vec<MxEnum>,
    pub exported_vars: Vec<ExportedVar>,
    pub named_exports: Vec<(String, String)>,
    pub default_export: Option<String>,
    pub re_exports: Vec<ReExport>,
    pub global_vars: Vec<String>,
    pub global_var_names: Vec<String>,
    pub module_statements: Vec<String>,
    /// See [`crate::MxSource::global_var_types`].
    pub global_var_types: HashMap<String, String>,
    /// Source positions paired with pending module statements so bare
    /// statements and late `var` declarations can be emitted in source
    /// order (the declaration pass runs before the bare-statement pass).
    module_statement_spans: Vec<(usize, String)>,
    pub console_logs: Vec<String>,
    pub extra_headers: Vec<String>,
    pub cpp_imports: Vec<CppImport>,
    /// Module-scope `const name = { ... }` shapes available to spreads.
    module_spread_objects: HashMap<String, HashMap<String, JsxPropValue>>,
    /// Component whose JSX is currently being parsed.
    spread_scope: RefCell<SpreadScope>,
    /// Spread attributes that could not be expanded (see
    /// [`crate::MxSource::jsx_spread_issues`]).
    pub jsx_spread_issues: RefCell<Vec<JsxSpreadIssue>>,
}

impl<'src> MxWalker<'src> {
    pub(crate) fn new(source: &'src str) -> Self {
        Self {
            source,
            line_offsets: build_line_offsets(source),
            imports: Vec::new(),
            window_config: None,
            components: Vec::new(),
            shared_bindings: Vec::new(),
            event_bindings: Vec::new(),
            state_vars: Vec::new(),
            effects: Vec::new(),
            inner_functions: Vec::new(),
            function_declarations: Vec::new(),
            class_declarations: Vec::new(),
            enum_declarations: Vec::new(),
            exported_vars: Vec::new(),
            named_exports: Vec::new(),
            default_export: None,
            re_exports: Vec::new(),
            global_vars: Vec::new(),
            global_var_names: Vec::new(),
            module_statements: Vec::new(),
            global_var_types: HashMap::new(),
            module_statement_spans: Vec::new(),
            console_logs: Vec::new(),
            extra_headers: Vec::new(),
            cpp_imports: Vec::new(),
            module_spread_objects: HashMap::new(),
            spread_scope: RefCell::new(SpreadScope::default()),
            jsx_spread_issues: RefCell::new(Vec::new()),
        }
    }

    fn span_text(&self, span: Span) -> &'src str {
        span.source_text(self.source)
    }

    /// Inventory one top-level enum. Evaluation failures are reported by
    /// the linter (`mx-js-syntax`), so the walker only keeps valid ones.
    fn push_enum<'a>(&mut self, decl: &TSEnumDeclaration<'a>, exported: bool) {
        if let Ok(mut info) = evaluate_enum(decl) {
            info.exported = exported;
            self.enum_declarations.push(info);
        }
    }

    #[inline]
    fn line_col(&self, offset: u32) -> (usize, usize) {
        offset_to_line_col_fast(&self.line_offsets, offset)
    }

    // ── JSX helpers ────────────────────────────────────────────────────────

    fn jsx_tag_name(name: &JSXElementName) -> String {
        match name {
            JSXElementName::Identifier(id) => id.name.to_string(),
            JSXElementName::IdentifierReference(id) => id.name.to_string(),
            JSXElementName::NamespacedName(n) => format!("{}:{}", n.namespace.name, n.name.name),
            JSXElementName::MemberExpression(m) => {
                let mut parts = Vec::new();
                Self::collect_jsx_member_parts(&m.object, &mut parts);
                parts.push(m.property.name.to_string());
                parts.join(".")
            }
            JSXElementName::ThisExpression(_) => "this".to_string(),
        }
    }

    fn collect_jsx_member_parts(obj: &JSXMemberExpressionObject, parts: &mut Vec<String>) {
        match obj {
            JSXMemberExpressionObject::IdentifierReference(id) => parts.push(id.name.to_string()),
            JSXMemberExpressionObject::MemberExpression(m) => {
                Self::collect_jsx_member_parts(&m.object, parts);
                parts.push(m.property.name.to_string());
            }
            JSXMemberExpressionObject::ThisExpression(_) => parts.push("this".to_string()),
        }
    }

    /// Static key of a plain object-literal property. Computed keys,
    /// methods, and accessors are not part of the spread subset.
    fn spread_object_key(prop: &ObjectProperty) -> Option<String> {
        if prop.computed || prop.method || prop.kind != PropertyKind::Init {
            return None;
        }
        match &prop.key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
            PropertyKey::Identifier(id) => Some(id.name.to_string()),
            PropertyKey::StringLiteral(sl) => Some(sl.value.to_string()),
            _ => None,
        }
    }

    /// Expand an object literal written directly inside a spread attribute.
    /// Values keep the same representation as explicit attributes.
    fn object_literal_props(
        &self,
        obj: &ObjectExpression,
    ) -> Option<HashMap<String, JsxPropValue>> {
        let mut out = HashMap::new();
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { return None };
            let key = Self::spread_object_key(p)?;
            // `{ __proto__: value }` sets the prototype and creates no own
            // property, so spreading it must not forward the key. Shorthand
            // `{ __proto__ }` is an ordinary own property.
            if key == "__proto__" && !p.shorthand {
                continue;
            }
            // A nested object is a runtime value, not a style map: the
            // same rule explicit non-`style` attributes follow.
            let value = match &p.value {
                Expression::ObjectExpression(nested) => {
                    JsxPropValue::Expr(self.span_text(nested.span).to_string())
                }
                _ => self.expr_to_prop(&p.value),
            };
            out.insert(key, value);
        }
        Some(out)
    }

    /// Expand a `const name = { ... }` shape into member expressions on
    /// `owner`. Reads stay member accesses so later mutation of the object
    /// observes JavaScript's live-property behavior.
    fn const_object_props(
        &self,
        init: &Expression,
        owner: &str,
    ) -> Option<HashMap<String, JsxPropValue>> {
        let Expression::ObjectExpression(obj) = unwrap_paren_expr(init) else {
            return None;
        };
        let mut out = HashMap::new();
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { return None };
            let key = Self::spread_object_key(p)?;
            // Prototype setter, not an own key (see `object_literal_props`).
            if key == "__proto__" && !p.shorthand {
                continue;
            }
            // Stored functions would have to survive inside a JsObject;
            // that value shape is outside the spread subset.
            if matches!(
                p.value,
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            ) {
                return None;
            }
            let escaped = escape_js_string(&key);
            out.insert(key, JsxPropValue::Expr(format!("{owner}[\"{escaped}\"]")));
        }
        Some(out)
    }

    /// Module-scope `const name = { ... }` bindings visible to spreads.
    fn collect_module_spread_objects(
        &self,
        program: &Program<'_>,
    ) -> HashMap<String, HashMap<String, JsxPropValue>> {
        let mut out = HashMap::new();
        for stmt in &program.body {
            let vd = match stmt {
                Statement::VariableDeclaration(vd) => vd,
                Statement::ExportDeclaration(d) => match &d.declaration {
                    Declaration::VariableDeclaration(vd) => vd,
                    _ => continue,
                },
                _ => continue,
            };
            if vd.kind != VariableDeclarationKind::Const {
                continue;
            }
            for decl in &vd.declarations {
                let Some(name) = binding_ident_name(&decl.id) else { continue };
                let Some(init) = &decl.init else { continue };
                if let Some(shape) = self.const_object_props(init, &name) {
                    out.insert(name, shape);
                }
            }
        }
        out
    }

    /// Children-slot accessors for one component signature: the bare
    /// `children` and `<param>.children` forms when a `children` prop
    /// is declared, `<param>.children` for an untyped props parameter,
    /// and the local name of a destructured `children` binding
    /// (including the renamed `({ children: kids })` form).
    fn children_accessors_for(
        params: &FormalParameters,
        props_param: &str,
        props: &[ComponentProp],
    ) -> Vec<String> {
        let mut accessors: Vec<String> = Vec::new();
        let mut push = |a: String| {
            if !accessors.contains(&a) {
                accessors.push(a);
            }
        };
        if props.iter().any(|p| p.name == "children") {
            if !props_param.is_empty() {
                push(format!("{props_param}.children"));
            }
            push("children".to_string());
        } else if !props_param.is_empty() && props.is_empty() {
            push(format!("{props_param}.children"));
        }
        let Some(first) = params.items.first() else { return accessors };
        let BindingPattern::ObjectPattern(obj) = &first.pattern else { return accessors };
        for prop in &obj.properties {
            let key_name = match &prop.key {
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                PropertyKey::Identifier(id) => Some(id.name.as_str()),
                PropertyKey::StringLiteral(sl) => Some(sl.value.as_str()),
                _ => None,
            };
            if key_name == Some("children") {
                if let BindingPattern::BindingIdentifier(id) = &prop.value {
                    push(id.name.to_string());
                }
            }
        }
        accessors
    }

    /// Spread context for one component: its props parameter plus any
    /// top-level `const` object literals in the body.
    fn spread_scope_for(
        &self,
        component: &str,
        body: Option<&FunctionBody>,
        params: &FormalParameters,
        props_param: &str,
        props: &[ComponentProp],
    ) -> SpreadScope {
        let mut scope = SpreadScope {
            component: component.to_string(),
            props_param: props_param.to_string(),
            props: props.iter().map(|p| p.name.clone()).collect(),
            ..SpreadScope::default()
        };
        scope.children_accessors = Self::children_accessors_for(params, props_param, props);
        // Every parameter other than the props object shadows module
        // bindings. Destructured props bind their own local names, so a
        // spread of one of those names must not fall back to a module
        // object with the same name.
        for param in &params.items {
            let mut names = Vec::new();
            collect_binding_names(&param.pattern, &mut names);
            scope.shadowed.extend(names);
        }
        scope.shadowed.remove(props_param);
        let Some(body) = body else { return scope };
        for stmt in &body.statements {
            match stmt {
                Statement::VariableDeclaration(vd) => {
                    for decl in &vd.declarations {
                        if vd.kind == VariableDeclarationKind::Const {
                            if let Some(name) = binding_ident_name(&decl.id) {
                                if let Some(shape) = decl
                                    .init
                                    .as_ref()
                                    .and_then(|e| self.const_object_props(e, &name))
                                {
                                    scope.objects.insert(name, shape);
                                    continue;
                                }
                            }
                        }
                        // `let`/`var`, destructuring, and unsupported const
                        // initializers all introduce a local name.
                        let mut names = Vec::new();
                        collect_binding_names(&decl.id, &mut names);
                        scope.shadowed.extend(names);
                    }
                }
                Statement::FunctionDeclaration(func) => {
                    if let Some(id) = &func.id {
                        scope.shadowed.insert(id.name.to_string());
                    }
                }
                Statement::ClassDeclaration(class) => {
                    if let Some(id) = &class.id {
                        scope.shadowed.insert(id.name.to_string());
                    }
                }
                _ => {}
            }
        }
        scope
    }

    fn record_spread_issue(
        &self,
        spread: &JSXSpreadAttribute<'_>,
        tag: &str,
        message: String,
        suggestion: &str,
    ) {
        let (line, col) = self.line_col(spread.span.start);
        self.jsx_spread_issues.borrow_mut().push(JsxSpreadIssue {
            tag: tag.to_string(),
            message,
            suggestion: suggestion.to_string(),
            line,
            col,
        });
    }

    /// Resolve one spread argument into a prop map. `Err` carries the
    /// user-facing reason the shape is outside the supported subset.
    fn spread_props(
        &self,
        expr: &Expression<'_>,
        tag: &str,
    ) -> Result<HashMap<String, JsxPropValue>, String> {
        let expr = unwrap_paren_expr(expr);
        if let Expression::ObjectExpression(obj) = expr {
            return self.object_literal_props(obj).ok_or_else(|| {
                format!(
                    "cannot expand an object literal spread on `<{tag}>`: computed keys, methods, accessors, and nested spreads are not supported"
                )
            });
        }
        let Expression::Identifier(id) = expr else {
            return Err(format!(
                "cannot expand spread on `<{tag}>`: `{0}` is not statically known",
                self.span_text(expr.span())
            ));
        };
        let name = id.name.as_str();
        let (locally_shadowed, props_param, props, component) = {
            let scope = self.spread_scope.borrow();
            (
                scope.shadowed.contains(name),
                scope.props_param.clone(),
                scope.props.clone(),
                scope.component.clone(),
            )
        };
        // A local binding wins over the props parameter and every known
        // object shape. Nested callback parameters are added to `shadowed`
        // only while their JSX is parsed, so they never leak outward.
        if locally_shadowed {
            return Err(format!(
                "cannot expand spread on `<{tag}>`: local binding `{name}` is not a `const` object literal"
            ));
        }
        if !props_param.is_empty() && name == props_param {
            if props.is_empty() {
                return Err(format!(
                    "cannot expand `{props_param}` on `<{tag}>`: component `<{component}>` declares no props type"
                ));
            }
            return Ok(props
                .into_iter()
                .map(|prop| {
                    let value = JsxPropValue::Expr(format!("{props_param}.{prop}"));
                    (prop, value)
                })
                .collect());
        }
        let local_shape = self.spread_scope.borrow().objects.get(name).cloned();
        if let Some(shape) = local_shape {
            return Ok(shape);
        }
        self.module_spread_objects.get(name).cloned().ok_or_else(|| {
            format!(
                "cannot expand spread on `<{tag}>`: `{name}` is not a module or component `const` object literal"
            )
        })
    }

    fn jsx_prop_value(&self, val: &JSXAttributeValue) -> JsxPropValue {
        match val {
            JSXAttributeValue::StringLiteral(sl) => JsxPropValue::String(sl.value.to_string()),
            JSXAttributeValue::ExpressionContainer(ec) => self.jsx_expr_to_prop(&ec.expression),
            JSXAttributeValue::Element(e) => {
                JsxPropValue::Expr(format!("<{}>", Self::jsx_tag_name(&e.opening_element.name)))
            }
            JSXAttributeValue::Fragment(_) => JsxPropValue::Expr("<></>".to_string()),
        }
    }

    fn jsx_expr_to_prop(&self, expr: &JSXExpression) -> JsxPropValue {
        // JSXExpression inherits Expression variants + EmptyExpression
        if let Some(e) = expr.as_expression() {
            return self.expr_to_prop(e);
        }
        JsxPropValue::Expr(String::new())
    }

    fn expr_to_prop(&self, expr: &Expression) -> JsxPropValue {
        match expr {
            Expression::StringLiteral(sl) => JsxPropValue::String(sl.value.to_string()),
            Expression::NumericLiteral(n) => JsxPropValue::String(n.value.to_string()),
            Expression::BooleanLiteral(b) => JsxPropValue::String(b.value.to_string()),
            Expression::Identifier(id) => JsxPropValue::Ref(id.name.to_string()),
            Expression::ArrowFunctionExpression(a) => {
                JsxPropValue::Fn(self.span_text(a.span).to_string())
            }
            Expression::FunctionExpression(f) => {
                // `onClick={function () { … }}` is the same handler as the
                // arrow spelling; hand codegen the arrow form it translates.
                let params = self.span_text(f.params.span);
                match f.body.as_deref() {
                    Some(body) => JsxPropValue::Fn(format!(
                        "{}{} => {}",
                        if f.r#async { "async " } else { "" },
                        params,
                        self.span_text(body.span)
                    )),
                    None => JsxPropValue::Fn(self.span_text(f.span).to_string()),
                }
            }
            Expression::ObjectExpression(obj) => {
                let mut style = HashMap::new();
                for prop in &obj.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                    let key = match &p.key {
                        PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                        PropertyKey::StringLiteral(sl) => sl.value.to_string(),
                        _ => continue,
                    };
                    let kebab = camel_to_kebab(&key);
                    let val = match &p.value {
                        Expression::StringLiteral(sl) => StyleValue::Static(sl.value.to_string()),
                        Expression::NumericLiteral(n) => {
                            StyleValue::Static(format!("{}px", n.value))
                        }
                        Expression::BooleanLiteral(b) => StyleValue::Static(b.value.to_string()),
                        Expression::UnaryExpression(ue) => {
                            if let Expression::NumericLiteral(n) = &ue.argument {
                                StyleValue::Static(format!("{}{}", ue.operator.as_str(), n.value))
                            } else {
                                StyleValue::Expr(self.span_text(ue.span).to_string())
                            }
                        }
                        other => StyleValue::Expr(self.span_text(other.span()).to_string()),
                    };
                    style.insert(kebab, val);
                }
                JsxPropValue::Style(style)
            }
            Expression::TemplateLiteral(tl) => {
                JsxPropValue::Template(self.span_text(tl.span).to_string())
            }
            other => JsxPropValue::Expr(self.span_text(other.span()).to_string()),
        }
    }

    fn jsx_props(
        &self,
        opening: &JSXOpeningElement,
        tag: &str,
        component: bool,
    ) -> HashMap<String, JsxPropValue> {
        let mut props = HashMap::new();
        for item in &opening.attributes {
            if let Some(attr) = item.as_attribute() {
                let name = attr.name.get_identifier().name.to_string();
                // Only the `style` attribute parses objects into style
                // maps (with CSS value semantics like `42` → `"42px"`).
                // Any other object literal (`data={{…}}`, custom props) is
                // a runtime expression — mapping it through style values
                // would corrupt it irreversibly.
                let value = match &attr.value {
                    Some(JSXAttributeValue::ExpressionContainer(ec)) if name != "style" => {
                        match ec.expression.as_expression() {
                            Some(Expression::ObjectExpression(obj)) => {
                                JsxPropValue::Expr(self.span_text(obj.span).to_string())
                            }
                            _ => self.jsx_prop_value(attr.value.as_ref().unwrap()),
                        }
                    }
                    _ => attr.value.as_ref().map_or(JsxPropValue::Bool, |v| self.jsx_prop_value(v)),
                };
                props.insert(name, value);
                continue;
            }
            let Some(spread) = item.as_spread() else { continue };
            if !component {
                self.record_spread_issue(
                    spread,
                    tag,
                    format!("JSX spread attributes are not supported on native element `<{tag}>`"),
                    "Pass each attribute explicitly (for example `width={box[\"width\"]}`)",
                );
                continue;
            }
            match self.spread_props(&spread.argument, tag) {
                Ok(expanded) => {
                    for (name, value) in expanded {
                        props.insert(name, value);
                    }
                }
                Err(message) => self.record_spread_issue(
                    spread,
                    tag,
                    message,
                    "Spread an object literal, this component's `props`, or a `const` initialized with an object literal; otherwise pass each prop explicitly",
                ),
            }
        }
        props
    }

    fn parse_jsx_element(&self, elem: &JSXElement) -> JsxNode {
        let tag = Self::jsx_tag_name(&elem.opening_element.name);
        let component = tag.chars().next().is_some_and(char::is_uppercase);
        let props = self.jsx_props(&elem.opening_element, &tag, component);
        let children = self.parse_jsx_children(&elem.children);
        let self_closing = elem.closing_element.is_none();
        let (line, col) = self.line_col(elem.span.start);
        JsxNode::Element { tag, props, children, self_closing, line, col }
    }

    fn parse_jsx_children(&self, children: &[JSXChild]) -> Vec<JsxNode> {
        let mut result = Vec::new();
        for child in children {
            match child {
                JSXChild::Text(txt) => {
                    if let Some(text) = normalize_jsx_text(txt.value.as_str()) {
                        result.push(JsxNode::Text(text));
                    }
                }
                JSXChild::Element(e) => result.push(self.parse_jsx_element(e)),
                JSXChild::Fragment(f) => {
                    let children = self.parse_jsx_children(&f.children);
                    let (line, col) = self.line_col(f.span.start);
                    result.push(JsxNode::Fragment { props: HashMap::new(), children, line, col });
                }
                JSXChild::ExpressionContainer(ec) => {
                    // Check JSXExpression variants
                    // (An `EmptyExpression` yields nothing, so there is no
                    // else branch — falling through continues the loop.)
                    if let Some(expr) = ec.expression.as_expression() {
                        match expr {
                            Expression::LogicalExpression(logical) => {
                                if let Some(jsx) = self.try_jsx_from_expr(&logical.right) {
                                    let cond = self.span_text(logical.left.span()).to_string();
                                    if logical.operator == LogicalOperator::And {
                                        let (line, col) = self.line_col(ec.span.start);
                                        result.push(JsxNode::Conditional {
                                            condition: cond,
                                            then_branch: vec![jsx],
                                            else_branch: vec![],
                                            line,
                                            col,
                                        });
                                        continue;
                                    }
                                }
                                result.push(JsxNode::Expression(
                                    self.span_text(ec.span)
                                        .trim_matches(|c| c == '{' || c == '}')
                                        .trim()
                                        .to_string(),
                                ));
                            }
                            Expression::ConditionalExpression(cond) => {
                                let condition = self.span_text(cond.test.span()).to_string();
                                let then_branch = self
                                    .try_jsx_from_expr(&cond.consequent)
                                    .map(|n| vec![n])
                                    .unwrap_or_default();
                                let else_branch = self
                                    .try_jsx_from_expr(&cond.alternate)
                                    .map(|n| vec![n])
                                    .unwrap_or_default();
                                if !then_branch.is_empty() || !else_branch.is_empty() {
                                    let (line, col) = self.line_col(ec.span.start);
                                    result.push(JsxNode::Conditional {
                                        condition,
                                        then_branch,
                                        else_branch,
                                        line,
                                        col,
                                    });
                                } else {
                                    result.push(JsxNode::Expression(
                                        self.span_text(ec.span)
                                            .trim_matches(|c| c == '{' || c == '}')
                                            .trim()
                                            .to_string(),
                                    ));
                                }
                            }
                            Expression::CallExpression(call) => {
                                if let Some(list) = self.try_list_from_map(call) {
                                    result.push(list);
                                } else {
                                    result.push(JsxNode::Expression(
                                        self.span_text(ec.span)
                                            .trim_matches(|c| c == '{' || c == '}')
                                            .trim()
                                            .to_string(),
                                    ));
                                }
                            }
                            _ => {
                                if let Some(jsx) = self.try_jsx_from_expr(expr) {
                                    result.push(jsx);
                                } else {
                                    let raw = self
                                        .span_text(ec.span)
                                        .trim_matches(|c| c == '{' || c == '}')
                                        .trim()
                                        .to_string();
                                    // Skip JSX comments like {/* ... */}
                                    if raw.starts_with("/*") {
                                        continue;
                                    }
                                    result.push(JsxNode::Expression(raw));
                                }
                            }
                        }
                    }
                }
                JSXChild::Spread(sc) => {
                    result.push(JsxNode::Expression(format!("...{}", self.span_text(sc.span))));
                }
            }
        }
        result
    }

    /// True when `expr` is exactly this component's children-slot
    /// accessor (`children`, `props.children`, or a renamed local).
    fn is_children_ref(&self, expr: &Expression) -> bool {
        let accessors = &self.spread_scope.borrow().children_accessors;
        if accessors.is_empty() {
            return false;
        }
        match expr {
            Expression::Identifier(id) => accessors.iter().any(|a| a == id.name.as_str()),
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(obj) = &m.object else { return false };
                let accessor = format!("{}.{}", obj.name, m.property.name);
                accessors.iter().any(|a| a == &accessor)
            }
            Expression::ParenthesizedExpression(pe) => self.is_children_ref(&pe.expression),
            _ => false,
        }
    }

    fn try_jsx_from_expr(&self, expr: &Expression) -> Option<JsxNode> {
        if self.is_children_ref(expr) {
            return Some(JsxNode::Children);
        }
        match expr {
            Expression::JSXElement(e) => Some(self.parse_jsx_element(e)),
            Expression::JSXFragment(f) => {
                let children = self.parse_jsx_children(&f.children);
                let (line, col) = self.line_col(f.span.start);
                Some(JsxNode::Fragment { props: HashMap::new(), children, line, col })
            }
            Expression::ParenthesizedExpression(pe) => self.try_jsx_from_expr(&pe.expression),
            _ => None,
        }
    }

    fn try_list_from_map(&self, call: &CallExpression) -> Option<JsxNode> {
        // Must be `arr.map(...)`
        let me = call.callee.as_member_expression()?;
        let MemberExpression::StaticMemberExpression(s) = me else { return None };
        if s.property.name.as_str() != "map" {
            return None;
        }
        let array_src = self.span_text(s.object.span()).to_string();

        // First arg must be arrow function
        let arg = call.arguments.first()?;
        let expr = arg.as_expression()?;
        let Expression::ArrowFunctionExpression(arrow) = expr else { return None };

        // Params
        let params: Vec<String> = arrow
            .params
            .items
            .iter()
            .filter_map(|p| {
                if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                    Some(id.name.to_string())
                } else {
                    None
                }
            })
            .collect();

        // Body -> JSX
        let body_expr = arrow.body.as_expression()?;

        // Callback parameters shadow component props and module objects
        // while the item template is parsed. Remove them again so a
        // same-named binding elsewhere in the component still resolves.
        let mut callback_names = Vec::new();
        for param in &arrow.params.items {
            collect_binding_names(&param.pattern, &mut callback_names);
        }
        let added: Vec<String> = {
            let mut scope = self.spread_scope.borrow_mut();
            callback_names.into_iter().filter(|name| scope.shadowed.insert(name.clone())).collect()
        };
        let template = self.try_jsx_from_expr(body_expr);
        {
            let mut scope = self.spread_scope.borrow_mut();
            for name in added {
                scope.shadowed.remove(&name);
            }
        }
        let template = template?;

        // Extract key
        let mut key_expr = String::new();
        if let JsxNode::Element { props, .. } = &template {
            if let Some(v) = props.get("key") {
                key_expr = match v {
                    JsxPropValue::Expr(s) | JsxPropValue::Ref(s) | JsxPropValue::String(s) => {
                        s.clone()
                    }
                    JsxPropValue::Fn(s) | JsxPropValue::Template(s) => s.clone(),
                    _ => String::new(),
                };
            }
        }

        let (line, col) = self.line_col(call.span.start);
        Some(JsxNode::List {
            array_expr: array_src,
            item_param: params.first().cloned().unwrap_or_else(|| "item".to_string()),
            index_param: params.get(1).cloned().unwrap_or_default(),
            key_expr,
            item_template: Box::new(template),
            line,
            col,
        })
    }

    // ── Import / windowConfig / component extraction ────────────────────────

    fn extract_import(&mut self, decl: &ImportDeclaration) {
        // `import type { T }` is erased: T is a compile-time name, never a
        // runtime binding. Inline `{ type T }` specifiers are filtered below.
        if matches!(decl.import_kind, ImportOrExportKind::Type) {
            return;
        }
        let (line, col) = self.line_col(decl.span.start);
        let source = decl.source.value.to_string();
        let mut default: Option<String> = None;
        let mut namespace: Option<String> = None;
        let mut specifiers: Vec<(String, String)> = Vec::new();
        if let Some(specs) = decl.specifiers.as_ref() {
            for s in specs {
                match s {
                    ImportDeclarationSpecifier::ImportSpecifier(spec) => {
                        if matches!(spec.import_kind, ImportOrExportKind::Type) {
                            continue;
                        }
                        specifiers
                            .push((spec.local.name.to_string(), Self::export_name(&spec.imported)));
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                        default = Some(spec.local.name.to_string());
                    }
                    // `import * as lib` reads module exports as
                    // `lib.member`; IR rewrites those to the module's C++
                    // namespace.
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                        namespace = Some(spec.local.name.to_string());
                    }
                }
            }
        }

        // Case-insensitive extension check (import specifiers may use any
        // case, e.g. `./style.CSS`); `Path::extension` also keeps the
        // `.ts`-vs-`.tsx`-style distinctions exact here.
        let ext_is = |ext: &str| {
            std::path::Path::new(&source)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        };
        let is_url = source.starts_with("http://") || source.starts_with("https://");
        if is_url && default.is_none() && namespace.is_none() && specifiers.is_empty() {
            // Side-effect URL imports are stylesheets fetched at build time.
            self.imports.push(MxImport {
                kind: MxImportKind::CssUrl { url: source },
                style: "import".to_string(),
                line,
                col,
            });
        } else if is_url {
            // A URL with bindings is not a stylesheet; keep it a component
            // import so mx-import-type reports it instead of silently
            // dropping the imported names.
            self.imports.push(MxImport {
                kind: MxImportKind::Component { path: source, default, namespace, specifiers },
                style: "import".to_string(),
                line,
                col,
            });
        } else if ext_is("css") {
            self.imports.push(MxImport {
                kind: MxImportKind::CssLocal { path: source },
                style: "import".to_string(),
                line,
                col,
            });
        } else if ext_is("cpp") || ext_is("cc") || ext_is("cxx") || ext_is("h") || ext_is("hpp") {
            // Native imports keep local names only (no cross-file rewrite).
            let local: Vec<String> = specifiers.iter().map(|(l, _)| l.clone()).collect();
            self.cpp_imports.push(CppImport { path: source.clone(), specifiers: local.clone() });
            self.imports.push(MxImport {
                kind: MxImportKind::CppLocal { path: source, specifiers: local },
                style: "import".to_string(),
                line,
                col,
            });
        } else {
            self.imports.push(MxImport {
                kind: MxImportKind::Component { path: source, default, namespace, specifiers },
                style: "import".to_string(),
                line,
                col,
            });
        }
    }

    fn extract_window_config_from_decl(&mut self, var_decl: &VariableDeclaration) {
        for decl in &var_decl.declarations {
            let Some(name) = binding_ident_name(&decl.id) else { continue };
            if name != "windowConfig" {
                continue;
            }
            let Some(obj) = decl.init.as_ref().and_then(window_config_object) else { continue };
            let mut config = WindowConfig {
                title: String::new(),
                width: 800,
                height: 600,
                max_width: None,
                max_height: None,
                min_width: None,
                min_height: None,
                visible: true,
                modal: false,
                parent: String::new(),
                role: String::new(),
            };
            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                let key = match &p.key {
                    PropertyKey::StaticIdentifier(id) => id.name.to_string(),
                    PropertyKey::Identifier(id) => id.name.to_string(),
                    PropertyKey::StringLiteral(s) => s.value.to_string(),
                    _ => continue,
                };
                match key.as_str() {
                    "title" => {
                        if let Some(v) = extract_string_lit(&p.value) {
                            config.title = v;
                        }
                    }
                    "width" => {
                        if let Expression::NumericLiteral(n) = &p.value {
                            config.width = n.value as u32;
                        }
                    }
                    "height" => {
                        if let Expression::NumericLiteral(n) = &p.value {
                            config.height = n.value as u32;
                        }
                    }
                    "maxWidth" => {
                        if let Expression::NumericLiteral(n) = &p.value {
                            config.max_width = Some(n.value as u32);
                        }
                    }
                    "maxHeight" => {
                        if let Expression::NumericLiteral(n) = &p.value {
                            config.max_height = Some(n.value as u32);
                        }
                    }
                    "minWidth" => {
                        if let Expression::NumericLiteral(n) = &p.value {
                            config.min_width = Some(n.value as u32);
                        }
                    }
                    "minHeight" => {
                        if let Expression::NumericLiteral(n) = &p.value {
                            config.min_height = Some(n.value as u32);
                        }
                    }
                    "visible" => {
                        if let Expression::BooleanLiteral(b) = &p.value {
                            config.visible = b.value;
                        }
                    }
                    "modal" => {
                        if let Expression::BooleanLiteral(b) = &p.value {
                            config.modal = b.value;
                        }
                    }
                    "parent" => {
                        if let Some(v) = extract_string_lit(&p.value) {
                            config.parent = v;
                        }
                    }
                    "role" => {
                        if let Some(v) = extract_string_lit(&p.value) {
                            config.role = v;
                        }
                    }
                    _ => {}
                }
            }
            self.window_config = Some(config);
        }
    }

    fn extract_component(&mut self, func: &Function, exported: bool, is_default: bool) {
        let name = func.id.as_ref().map_or_else(
            || {
                if is_default {
                    "default".to_string()
                } else {
                    String::new()
                }
            },
            |id| id.name.to_string(),
        );
        self.extract_component_named(name, func, exported, is_default);
    }

    /// Extract a component from a function body under an explicit binding
    /// name (declarator names win for `const X = function () {…}`).
    fn extract_component_named(
        &mut self,
        name: String,
        func: &Function,
        exported: bool,
        is_default: bool,
    ) {
        if name.is_empty() {
            return;
        }
        let Some(body) = &func.body else { return };

        let has_jsx = body.statements.iter().any(|stmt| {
            if let Statement::ReturnStatement(ret) = stmt {
                if let Some(arg) = &ret.argument {
                    return self.expr_is_jsx(arg);
                }
            }
            false
        });
        if !has_jsx {
            return;
        }

        let (props_param, props, rest_prop) = self.component_props(&func.params);
        let params: Vec<String> = props.iter().map(|p| p.name.clone()).collect();

        let state_vars = self.state_vars_from_body(body);
        let refs = self.refs_from_body(body);
        let effects = self.effects_from_body(body);
        let inner_functions = self.inner_funcs_from_body(body);
        let mut consts = self.consts_from_body(body);
        let (body_stmts, mutable_locals) = self.split_body_flow(body, &mut consts);
        let console_logs = self.logs_from_body(body);
        let previous = self.spread_scope.replace(self.spread_scope_for(
            &name,
            Some(body),
            &func.params,
            &props_param,
            &props,
        ));
        let jsx = self.jsx_from_body(body);
        self.spread_scope.replace(previous);
        let jsx = jsx.unwrap_or_else(|| JsxNode::Fragment {
            props: HashMap::new(),
            children: vec![],
            line: 0,
            col: 0,
        });

        let event_subs = self.event_subs_from_body(body);

        self.components.push(MxComponent {
            name,
            exported,
            event_subs,
            is_default,
            props_param,
            props,
            rest_prop,
            params,
            jsx,
            state_vars,
            refs,
            effects,
            inner_functions,
            consts,
            console_logs,
            body_stmts,
            mutable_locals,
        });
    }

    /// Claim a top-level declarator as an exported shared/event binding when
    /// its initializer calls `morphShared` / `morphEvent`.
    fn extract_binding_declarator(&mut self, decl: &VariableDeclarator) {
        let Some(Expression::CallExpression(call)) = &decl.init else { return };
        let callee_is =
            |n: &str| matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == n);
        if callee_is("morphShared") {
            let Some(elements) = binding_array_elements(&decl.id) else { return };
            let names: Vec<String> = elements.into_iter().flatten().collect();
            if names.len() < 2 {
                return;
            }
            let init = call
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .map(|e| self.span_text(e.span()).to_string())
                .unwrap_or_default();
            let (line, col) = self.line_col(call.span.start);
            self.shared_bindings.push(SharedBinding {
                getter: names[0].clone(),
                setter: names[1].clone(),
                type_arg: self.call_type_arg(call),
                init,
                line,
                col,
            });
        } else if callee_is("morphEvent") {
            let Some(name) = binding_ident_name(&decl.id) else { return };
            let (line, col) = self.line_col(call.span.start);
            self.event_bindings.push(EventBinding {
                name,
                type_arg: self.call_type_arg(call),
                line,
                col,
            });
        }
    }

    /// Extract a component from an arrow function. Non-JSX arrows are left
    /// alone for the global-vars pass.
    fn extract_arrow_component(
        &mut self,
        name: String,
        arrow: &ArrowFunctionExpression,
        exported: bool,
        is_default: bool,
    ) {
        if name.is_empty() {
            return;
        }
        let (props_param, props, rest_prop) = self.component_props(&arrow.params);
        let body = arrow.body.as_function_body();
        let previous = self.spread_scope.replace(self.spread_scope_for(
            &name,
            body,
            &arrow.params,
            &props_param,
            &props,
        ));
        let jsx = if let Some(expr) = arrow.body.as_expression() {
            self.try_jsx_from_expr(expr)
        } else if let Some(body) = body {
            let has_jsx = body.statements.iter().any(|stmt| {
                if let Statement::ReturnStatement(ret) = stmt {
                    if let Some(arg) = &ret.argument {
                        return self.expr_is_jsx(arg);
                    }
                }
                false
            });
            if has_jsx {
                self.jsx_from_stmts(&body.statements)
            } else {
                None
            }
        } else {
            None
        };
        self.spread_scope.replace(previous);
        let Some(jsx) = jsx else { return };

        let params: Vec<String> = props.iter().map(|p| p.name.clone()).collect();

        let (
            state_vars,
            refs,
            event_subs,
            effects,
            inner_functions,
            consts,
            console_logs,
            body_stmts,
            mutable_locals,
        ) = arrow.body.as_function_body().map_or_else(
            || {
                (
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                )
            },
            |body| {
                let mut consts = self.consts_from_body(body);
                let (body_stmts, mutable_locals) = self.split_body_flow(body, &mut consts);
                (
                    self.state_vars_from_body(body),
                    self.refs_from_body(body),
                    self.event_subs_from_body(body),
                    self.effects_from_body(body),
                    self.inner_funcs_from_body(body),
                    consts,
                    self.logs_from_body(body),
                    body_stmts,
                    mutable_locals,
                )
            },
        );

        self.components.push(MxComponent {
            name,
            exported,
            event_subs,
            is_default,
            props_param,
            props,
            rest_prop,
            params,
            jsx,
            state_vars,
            refs,
            effects,
            inner_functions,
            consts,
            console_logs,
            body_stmts,
            mutable_locals,
        });
    }

    /// Claim a variable declarator as a component when it yields JSX.
    /// Function expressions are the same thing as arrow functions here.
    fn try_extract_declarator_component(
        &mut self,
        decl: &VariableDeclarator,
        exported: bool,
        is_default: bool,
    ) {
        let Some(name) = binding_ident_name(&decl.id) else { return };
        match &decl.init {
            Some(Expression::ArrowFunctionExpression(arrow)) => {
                self.extract_arrow_component(name, arrow, exported, is_default);
            }
            Some(Expression::FunctionExpression(func)) => {
                self.extract_component_named(name, func, exported, is_default);
            }
            _ => {}
        }
    }

    /// Declared props from a component's first parameter: the props
    /// parameter name (identifier form), the declared props, and the
    /// local name of a destructured `...rest` binding when present.
    /// A renamed destructure (`{ title: t }`) declares prop `title`
    /// bound to local `t`.
    fn component_props(
        &self,
        params: &FormalParameters,
    ) -> (String, Vec<ComponentProp>, Option<String>) {
        let Some(first) = params.items.first() else {
            return (String::new(), Vec::new(), None);
        };
        let ann_src = first.type_annotation.as_ref().map(|t| self.span_text(t.span).to_string());
        match &first.pattern {
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.to_string();
                let props = ann_src.map(|s| parse_props_annotation(&s)).unwrap_or_default();
                (name, props, None)
            }
            BindingPattern::ObjectPattern(obj) => {
                // (prop name, local binding name) per pattern property.
                let pattern_props: Vec<(String, String)> = obj
                    .properties
                    .iter()
                    .filter_map(|prop| {
                        let BindingPattern::BindingIdentifier(id) = &prop.value else {
                            return None;
                        };
                        let local = id.name.to_string();
                        let key_name = match &prop.key {
                            PropertyKey::StaticIdentifier(k) => Some(k.name.to_string()),
                            PropertyKey::Identifier(k) => Some(k.name.to_string()),
                            PropertyKey::StringLiteral(k) => Some(k.value.to_string()),
                            _ => None,
                        };
                        Some((key_name.unwrap_or_else(|| local.clone()), local))
                    })
                    .collect();
                let ann_props = ann_src.map(|s| parse_props_annotation(&s)).unwrap_or_default();
                let mut props: Vec<ComponentProp> = pattern_props
                    .iter()
                    .map(|(name, local)| {
                        ann_props
                            .iter()
                            .find(|a| &a.name == name)
                            .map(|a| ComponentProp { local: local.clone(), ..a.clone() })
                            .unwrap_or(ComponentProp {
                                name: name.clone(),
                                local: local.clone(),
                                prop_type: String::new(),
                                optional: false,
                            })
                    })
                    .collect();
                for a in ann_props {
                    if !props.iter().any(|p| p.name == a.name) {
                        props.push(a);
                    }
                }
                let rest_prop = obj.rest.as_ref().and_then(|rest| {
                    if let BindingPattern::BindingIdentifier(id) = &rest.argument {
                        Some(id.name.to_string())
                    } else {
                        None
                    }
                });
                (String::new(), props, rest_prop)
            }
            _ => (String::new(), Vec::new(), None),
        }
    }

    const fn expr_is_jsx(&self, expr: &Expression) -> bool {
        matches!(
            expr,
            Expression::JSXElement(_)
                | Expression::JSXFragment(_)
                | Expression::ParenthesizedExpression(_)
        )
    }

    fn jsx_from_body(&self, body: &FunctionBody) -> Option<JsxNode> {
        self.jsx_from_stmts(&body.statements)
    }

    fn jsx_from_stmts(&self, statements: &[Statement]) -> Option<JsxNode> {
        for stmt in statements {
            if let Statement::ReturnStatement(ret) = stmt {
                if let Some(arg) = &ret.argument {
                    if let Some(n) = self.try_jsx_from_expr(arg) {
                        return Some(n);
                    }
                    if let Expression::ParenthesizedExpression(pe) = arg {
                        if let Some(n) = self.try_jsx_from_expr(&pe.expression) {
                            return Some(n);
                        }
                    }
                }
            }
        }
        None
    }

    /// Raw text of the first type argument on a call like `morphState<number>`.
    fn call_type_arg(&self, call: &CallExpression) -> Option<String> {
        let ta = call.type_arguments.as_ref()?;
        let t = ta.params.first()?;
        Some(self.span_text(t.span()).to_string())
    }

    /// `const [value, setValue] = morphState<T>(init)` declarations inside a
    /// component body.
    fn state_vars_from_body(&self, body: &FunctionBody) -> Vec<StateVar> {
        let mut vars = Vec::new();
        for stmt in &body.statements {
            let Statement::VariableDeclaration(vd) = stmt else { continue };
            for decl in &vd.declarations {
                let Some(elements) = binding_array_elements(&decl.id) else { continue };
                let Some(Expression::CallExpression(call)) = &decl.init else { continue };
                if !is_member_expr_callee(&call.callee, "morphState", "")
                    && !matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphState")
                {
                    continue;
                }
                let names: Vec<String> = elements.into_iter().flatten().collect();
                if names.len() < 2 {
                    continue;
                }
                let init = call
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .map_or_else(|| "0".to_string(), |e| self.span_text(e.span()).to_string());
                vars.push(StateVar {
                    getter: names[0].clone(),
                    setter: names[1].clone(),
                    init,
                    type_arg: self.call_type_arg(call),
                });
            }
        }
        vars
    }

    /// `const name = morphRef()` declarations inside a component body.
    /// Only a bare identifier binding is supported; the linter reports
    /// destructured or argument-bearing forms.
    fn refs_from_body(&self, body: &FunctionBody) -> Vec<String> {
        let mut refs = Vec::new();
        for stmt in &body.statements {
            let Statement::VariableDeclaration(vd) = stmt else { continue };
            for decl in &vd.declarations {
                let Some(Expression::CallExpression(call)) = &decl.init else { continue };
                if !matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphRef")
                {
                    continue;
                }
                if let Some(name) = binding_ident_name(&decl.id) {
                    refs.push(name);
                }
            }
        }
        refs
    }

    fn effects_from_body(&self, body: &FunctionBody) -> Vec<MxEffect> {
        let mut effects = Vec::new();
        for stmt in &body.statements {
            self.find_effect_in_stmt(stmt, &mut effects);
        }
        effects
    }

    fn find_effect_in_stmt(&self, stmt: &Statement, out: &mut Vec<MxEffect>) {
        match stmt {
            Statement::ExpressionStatement(es) => {
                self.find_effect_in_expr(&es.expression, out, true);
            }
            Statement::VariableDeclaration(vd) => {
                for decl in &vd.declarations {
                    if let Some(init) = &decl.init {
                        self.find_effect_in_expr(init, out, true);
                    }
                }
            }
            Statement::ReturnStatement(ret) => {
                if let Some(arg) = &ret.argument {
                    self.find_effect_in_expr(arg, out, false);
                }
            }
            _ => {}
        }
    }

    fn find_effect_in_expr(&self, expr: &Expression, out: &mut Vec<MxEffect>, recurse: bool) {
        if let Expression::CallExpression(call) = expr {
            let is_target = matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphEffect");
            if is_target {
                let callback = call
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .map(|e| self.span_text(e.span()).to_string())
                    .unwrap_or_default();
                let deps = call
                    .arguments
                    .get(1)
                    .and_then(|a| a.as_expression())
                    .map(|e| self.span_text(e.span()).to_string())
                    .unwrap_or_default();
                out.push(MxEffect { callback, deps });
            }
        }
        if let Expression::ArrowFunctionExpression(arrow) = expr {
            if recurse {
                if let Some(b) = arrow.body.as_function_body() {
                    for stmt in &b.statements {
                        self.find_effect_in_stmt(stmt, out);
                    }
                } else if let Some(e) = arrow.body.as_expression() {
                    self.find_effect_in_expr(e, out, true);
                }
            }
        }
        if let Expression::ParenthesizedExpression(pe) = expr {
            self.find_effect_in_expr(&pe.expression, out, recurse);
        }
    }

    fn inner_funcs_from_body(&self, body: &FunctionBody) -> Vec<InnerFunction> {
        let mut funcs = Vec::new();
        for stmt in &body.statements {
            match stmt {
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        funcs.push(InnerFunction {
                            name: id.name.to_string(),
                            source: self.span_text(f.span).to_string(),
                            exported: false,
                        });
                    }
                }
                Statement::VariableDeclaration(vd) => {
                    for decl in &vd.declarations {
                        let Some(name) = binding_ident_name(&decl.id) else { continue };
                        // Lower `const f = () => …` / `= function () {…}` to
                        // the function-declaration form codegen emits, so a
                        // handler const is the same as `function f() {…}`.
                        let source = match decl.init.as_ref() {
                            Some(Expression::ArrowFunctionExpression(arrow)) => {
                                let type_params = arrow
                                    .type_parameters
                                    .as_ref()
                                    .map_or("", |tp| self.span_text(tp.span));
                                let params = self.span_text(arrow.params.span);
                                let body = match &arrow.body {
                                    ArrowFunctionBody::FunctionBody(b) => {
                                        self.span_text(b.span).to_string()
                                    }
                                    other => other.as_expression().map_or_else(String::new, |e| {
                                        format!("{{ return {}; }}", self.span_text(e.span()))
                                    }),
                                };
                                let is_async = if arrow.r#async { "async " } else { "" };
                                Some(format!(
                                    "{is_async}function {name}{type_params}{params} {body}"
                                ))
                            }
                            Some(Expression::FunctionExpression(func)) => {
                                let type_params = func
                                    .type_parameters
                                    .as_ref()
                                    .map_or("", |tp| self.span_text(tp.span));
                                func.body.as_ref().map(|b| {
                                    let is_async = if func.r#async { "async " } else { "" };
                                    let star = if func.generator { "*" } else { "" };
                                    format!(
                                        "{is_async}function{star} {name}{type_params}{} {}",
                                        self.span_text(func.params.span),
                                        self.span_text(b.span)
                                    )
                                })
                            }
                            _ => None,
                        };
                        if let Some(source) = source {
                            funcs.push(InnerFunction { name, source, exported: false });
                        }
                    }
                }
                _ => {}
            }
        }
        funcs
    }

    /// Statement-level `<event>.on(handler)` subscriptions inside a component
    /// body. The receiver must be a bare identifier (an event binding name).
    fn event_subs_from_body(&self, body: &FunctionBody) -> Vec<EventSub> {
        let mut subs = Vec::new();
        for stmt in &body.statements {
            let Statement::ExpressionStatement(es) = stmt else { continue };
            let Expression::CallExpression(call) = &es.expression else { continue };
            // Match `<event>.on(handler)` where object is a bare identifier.
            let (obj_name, prop_name) = match call.callee.as_member_expression() {
                Some(MemberExpression::StaticMemberExpression(s)) => {
                    let name = match &s.object {
                        Expression::Identifier(id) => id.name.to_string(),
                        _ => continue,
                    };
                    (name, s.property.name.to_string())
                }
                _ => continue,
            };
            if prop_name != "on" || obj_name.is_empty() {
                continue;
            }
            // `win.on('close', handler)` subscribes to a window lifecycle
            // event: the first argument is the event-name string, and the
            // morpher lowers the call to `WindowManager::onClose`. Morph
            // event channels always take a single inline handler argument
            // (`toastEvent.on((payload) => …)`).
            if Self::is_window_close_sub(call) {
                continue;
            }
            let handler = call
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .map(|e| self.span_text(e.span()).to_string());
            let Some(handler) = handler else { continue };
            let (line, col) = self.line_col(call.span.start);
            subs.push(EventSub { event: obj_name, handler, line, col });
        }
        subs
    }

    fn consts_from_body(&self, body: &FunctionBody) -> Vec<ComponentConst> {
        let mut consts = Vec::new();
        for stmt in &body.statements {
            let Statement::VariableDeclaration(vd) = stmt else { continue };
            for decl in &vd.declarations {
                let skip = match decl.init.as_ref() {
                    Some(Expression::CallExpression(call)) => {
                        matches!(&call.callee, Expression::Identifier(id) if {
                            let n = id.name.as_str();
                            n == "morphState"
                                || n == "morphShared"
                                || n == "morphEvent"
                                || n == "morphOn"
                                || n == "morphEmit"
                                || n == "morphRef"
                        })
                    }
                    Some(
                        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_),
                    ) => true,
                    _ => false,
                };
                if skip {
                    continue;
                }
                let Some(init) = &decl.init else { continue };
                if let Some(name) = binding_ident_name(&decl.id) {
                    if !name.is_empty() {
                        consts.push(ComponentConst {
                            name,
                            rhs: self.span_text(init.span()).to_string(),
                            local_bindings: Vec::new(),
                        });
                    }
                    continue;
                }
                let mut names = Vec::new();
                collect_binding_names(&decl.id, &mut names);
                if names.is_empty() {
                    continue;
                }
                // Destructuring needs a single source value. An IIFE runs
                // the original declaration once per read and returns the
                // bindings as an object; each binding then becomes its own
                // reactive const, exactly like `const {a} = obj` written as
                // two declarations.
                let source = destructure_source_name(decl);
                let returns = names
                    .iter()
                    .map(|name| format!("\"{name}\": {name}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                // Wrap the initializer in parentheses: a bare identifier
                // would take morpher's destructuring fast path, which copies
                // the source text verbatim and skips ambient rewrites.
                let declaration = self.span_text(decl.span());
                let initializer = self.span_text(init.span());
                let head = declaration.strip_suffix(initializer).map_or(declaration, |head| head);
                consts.push(ComponentConst {
                    name: source.clone(),
                    rhs: format!(
                        "(() => {{ const {head}({initializer}); return {{ {returns} }}; }})()"
                    ),
                    local_bindings: names.clone(),
                });
                for name in names {
                    consts.push(ComponentConst {
                        name: name.clone(),
                        rhs: format!("{source}[\"{name}\"]"),
                        local_bindings: Vec::new(),
                    });
                }
            }
        }
        consts
    }

    fn logs_from_body(&self, body: &FunctionBody) -> Vec<String> {
        let mut logs = Vec::new();
        for stmt in &body.statements {
            self.find_logs_in_stmt(stmt, &mut logs, true);
        }
        logs
    }

    fn find_logs_in_stmt(&self, stmt: &Statement, logs: &mut Vec<String>, top: bool) {
        match stmt {
            Statement::ExpressionStatement(es) => self.find_logs_in_expr(&es.expression, logs, top),
            Statement::ReturnStatement(ret) => {
                if let Some(arg) = &ret.argument {
                    self.find_logs_in_expr(arg, logs, false);
                }
            }
            Statement::VariableDeclaration(vd) => {
                for decl in &vd.declarations {
                    if let Some(init) = &decl.init {
                        self.find_logs_in_expr(init, logs, false);
                    }
                }
            }
            _ => {}
        }
    }

    fn find_logs_in_expr(&self, expr: &Expression, logs: &mut Vec<String>, top: bool) {
        if let Expression::CallExpression(call) = expr {
            if let Some(me) = call.callee.as_member_expression() {
                if let MemberExpression::StaticMemberExpression(s) = me {
                    if let Expression::Identifier(obj) = &s.object {
                        if obj.name.as_str() == "console" && s.property.name.as_str() == "log" {
                            if let Some(arg) =
                                call.arguments.first().and_then(|a| a.as_expression())
                            {
                                if let Some(s) = extract_string_lit(arg) {
                                    logs.push(s);
                                }
                            }
                        }
                    }
                }
            }
            if !top {
                return;
            }
        }
        if matches!(expr, Expression::ArrowFunctionExpression(_)) {
            return;
        }
        if let Expression::ParenthesizedExpression(pe) = expr {
            self.find_logs_in_expr(&pe.expression, logs, top);
        }
    }

    // ── CSS.load detection ─────────────────────────────────────────────────

    fn check_css_load(&self, call: &CallExpression, out: &mut Vec<MxImport>) {
        let is_css = is_member_expr_callee(&call.callee, "CSS", "load");
        if !is_css {
            return;
        }
        if let Some(arg) = call.arguments.first().and_then(|a| a.as_expression()) {
            if let Some(url) = extract_string_lit(arg) {
                let (line, col) = self.line_col(call.span.start);
                if url.starts_with("http://") || url.starts_with("https://") {
                    out.push(MxImport {
                        kind: MxImportKind::CssUrl { url },
                        style: "css_load".to_string(),
                        line,
                        col,
                    });
                } else {
                    out.push(MxImport {
                        kind: MxImportKind::CssLocal { path: url },
                        style: "css_load".to_string(),
                        line,
                        col,
                    });
                }
            }
        }
    }

    fn walk_css_load_stmts(&self, stmts: &[Statement], out: &mut Vec<MxImport>) {
        for stmt in stmts {
            if let Statement::ExpressionStatement(es) = stmt {
                if let Expression::CallExpression(call) = &es.expression {
                    self.check_css_load(call, out);
                }
            }
        }
    }

    /// `morphEffect(...)`, `<event>.on(...)` and `console.log(...)`
    /// statements are owned by other passes (effects / channel subs /
    /// static startup labels) and stay out of the body-flow block.
    fn expr_is_static_setup(expr: &Expression) -> bool {
        let Expression::CallExpression(call) = expr else {
            return false;
        };
        if matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "morphEffect") {
            return true;
        }
        match call.callee.as_member_expression() {
            Some(MemberExpression::StaticMemberExpression(s)) => {
                let Expression::Identifier(obj) = &s.object else {
                    return false;
                };
                if s.property.name.as_str() == "on" {
                    // `win.on('close', handler)` is a window lifecycle
                    // subscription lowered by the morpher; only the
                    // single-argument channel form is declarative setup.
                    return !Self::is_window_close_sub(call);
                }
                // Only literal console.log calls are startup logs. A
                // non-literal argument (`console.log(win)`) must stay in
                // body flow, or it would be dropped by `logs_from_body`.
                obj.name.as_str() == "console"
                    && s.property.name.as_str() == "log"
                    && call
                        .arguments
                        .first()
                        .and_then(|arg| arg.as_expression())
                        .and_then(extract_string_lit)
                        .is_some()
            }
            _ => false,
        }
    }

    /// `win.on('close', handler)` takes an event-name string plus a
    /// handler; channel subscriptions take a single inline handler.
    fn is_window_close_sub(call: &CallExpression<'_>) -> bool {
        call.arguments.len() > 1
            && matches!(
                call.arguments.first().and_then(|a| a.as_expression()),
                Some(Expression::StringLiteral(_))
            )
    }

    /// True when a declarator is owned by the declarative collectors:
    /// `morph*` calls (state pairs, shared/event bindings) stay with their
    /// passes; any other init with an identifier or destructured binding
    /// becomes a const (or an inner function). Everything else — `let x;`
    /// without an initializer — flows into the body block.
    fn declarator_is_declarative(decl: &VariableDeclarator) -> bool {
        let Some(init) = decl.init.as_ref() else {
            return false;
        };
        if let Expression::CallExpression(call) = init {
            let is_morph = matches!(&call.callee, Expression::Identifier(id) if matches!(
                id.name.as_str(),
                "morphState" | "morphShared" | "morphEvent" | "morphOn" | "morphEmit"
                    | "morphRef"
            )) || is_member_expr_callee(&call.callee, "morphState", "");
            if is_morph {
                return true;
            }
        }
        true
    }

    /// Top-level `var` declarators whose value can flow through a component
    /// signal. Function-valued declarators lower to inner functions, `morph*`
    /// calls are owned by the state/shared/event passes, and class instances
    /// or class expressions have no `JsValue` conversion.
    fn var_flows_through_body(decl: &VariableDeclarator) -> bool {
        match decl.init.as_ref() {
            None => true,
            Some(
                Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::ClassExpression(_)
                | Expression::NewExpression(_),
            ) => false,
            Some(Expression::CallExpression(call)) => {
                !(matches!(&call.callee, Expression::Identifier(id) if matches!(
                    id.name.as_str(),
                    "morphState" | "morphShared" | "morphEvent" | "morphOn" | "morphEmit"
                    | "morphRef"
                )) || is_member_expr_callee(&call.callee, "morphState", ""))
            }
            Some(_) => true,
        }
    }

    fn stmt_is_declarative(stmt: &Statement) -> bool {
        match stmt {
            Statement::FunctionDeclaration(_) | Statement::ReturnStatement(_) => true,
            Statement::VariableDeclaration(vd) => {
                vd.declarations.iter().all(Self::declarator_is_declarative)
            }
            Statement::ExpressionStatement(es) => Self::expr_is_static_setup(&es.expression),
            _ => false,
        }
    }

    /// Source text for a statement the body-flow pass copies verbatim.
    /// Statement spans exclude the terminating semicolon, and the copied
    /// statements are joined with newlines, so two adjacent expression
    /// statements would otherwise parse as one (`({...} = obj)` followed by
    /// `[a] = xs`). Appending `;` keeps every copied statement a statement.
    fn raw_statement_text(&self, stmt: &Statement) -> String {
        let text = self.span_text(stmt.span());
        if text.trim_end().ends_with(';') {
            text.to_string()
        } else {
            format!("{text};")
        }
    }

    /// Split a component body into the setup flow the declarative
    /// collectors do not own. `consts` is filtered in place: a local any
    /// body statement (or nested closure) reassigns moves out of the
    /// thunk list into signals, and its declaration becomes the seeding
    /// assignment `name = <init>;` at its original position — so the
    /// block re-seeds the local on every run, exactly like re-running the
    /// body would.
    fn split_body_flow(
        &self,
        body: &FunctionBody,
        consts: &mut Vec<ComponentConst>,
    ) -> (Vec<String>, Vec<MutableLocal>) {
        let mut assigned = AssignedNames::default();
        assigned.visit_function_body(body);
        let mut destructured = DestructuredAssignedNames::default();
        destructured.visit_function_body(body);
        let mut window_assigned = WindowAssignedNames::default();
        window_assigned.visit_function_body(body);
        // Top-level `var` declarations are function-scoped: JS reads them as
        // `undefined` before the declaration line. Promote a declaration to a
        // signal seeded with `undefined` only when it is read before its
        // declaration (or has no initializer); otherwise the existing
        // const/mutable-local lowering preserves its native type. Function,
        // class, `new`, and morph* declarators keep their dedicated lowering.
        let mut hoisted: HashSet<String> = HashSet::new();
        let mut preceding_refs: HashSet<String> = HashSet::new();
        for stmt in &body.statements {
            if let Statement::VariableDeclaration(vd) = stmt {
                if vd.kind == VariableDeclarationKind::Var {
                    for decl in &vd.declarations {
                        if let Some(name) = binding_ident_name(&decl.id) {
                            if !name.is_empty() && Self::var_flows_through_body(decl) {
                                let self_read = decl.init.as_ref().is_some_and(|init| {
                                    let mut scan = ReferenceNames::default();
                                    scan.visit_expression(init);
                                    scan.names.contains(&name)
                                });
                                if decl.init.is_none()
                                    || preceding_refs.contains(&name)
                                    || self_read
                                {
                                    hoisted.insert(name);
                                }
                            }
                        }
                        if let Some(init) = &decl.init {
                            let mut scan = ReferenceNames::default();
                            scan.visit_expression(init);
                            preceding_refs.extend(scan.names);
                        }
                    }
                    continue;
                }
            }
            let mut scan = ReferenceNames::default();
            scan.visit_statement(stmt);
            preceding_refs.extend(scan.names);
        }
        let mut locals: Vec<MutableLocal> = Vec::new();
        let mut kept: Vec<ComponentConst> = Vec::new();
        for cst in consts.drain(..) {
            if hoisted.contains(&cst.name) {
                let window = window_assigned.names.contains(&cst.name);
                let dynamic = destructured.names.contains(&cst.name);
                locals.push(MutableLocal {
                    name: cst.name,
                    init: "undefined".to_string(),
                    window,
                    dynamic,
                });
                continue;
            }
            if cst.name.is_empty() || !assigned.names.contains(&cst.name) {
                kept.push(cst);
            } else {
                let window = window_assigned.names.contains(&cst.name);
                let dynamic = destructured.names.contains(&cst.name);
                locals.push(MutableLocal { name: cst.name, init: cst.rhs, window, dynamic });
            }
        }
        *consts = kept;
        for name in &hoisted {
            if !locals.iter().any(|local| local.name == *name) {
                locals.push(MutableLocal {
                    name: name.clone(),
                    init: "undefined".to_string(),
                    window: window_assigned.names.contains(name),
                    dynamic: destructured.names.contains(name),
                });
            }
        }

        let mut stmts: Vec<String> = Vec::new();
        for stmt in &body.statements {
            if let Statement::VariableDeclaration(vd) = stmt {
                if vd.kind == VariableDeclarationKind::Var {
                    for decl in &vd.declarations {
                        let Some(name) = binding_ident_name(&decl.id) else { continue };
                        if !hoisted.contains(&name) {
                            continue;
                        }
                        if let Some(init) = &decl.init {
                            let init = self.span_text(init.span());
                            stmts.push(format!("{name} = {init};"));
                        }
                    }
                    continue;
                }
                let mut undecided = false;
                for decl in &vd.declarations {
                    let Some(name) = binding_ident_name(&decl.id) else {
                        if !Self::declarator_is_declarative(decl) {
                            undecided = true;
                            continue;
                        }
                        // Destructured bindings are extracted as consts; a
                        // binding reassigned by body flow becomes a signal,
                        // so seed it from the same hidden source value.
                        let mut names = Vec::new();
                        collect_binding_names(&decl.id, &mut names);
                        let source = destructure_source_name(decl);
                        for name in names {
                            if locals.iter().any(|l| l.name == name) && decl.init.is_some() {
                                stmts.push(format!("{name} = {source}[\"{name}\"];"));
                            }
                        }
                        continue;
                    };
                    if !locals.iter().any(|l| l.name == name) && decl.init.is_none() {
                        // `let x;` initialized the binding to undefined.
                        // Promote it to a signal and seed that value at the
                        // declaration position; later assignments write
                        // through the setter. Window handles keep the
                        // WID-aware lowering, every other value stays a
                        // JS-visible value until it is assigned.
                        locals.push(MutableLocal {
                            name: name.clone(),
                            init: "undefined".to_string(),
                            window: window_assigned.names.contains(&name),
                            dynamic: destructured.names.contains(&name),
                        });
                        stmts.push(format!("{name} = undefined;"));
                        continue;
                    }
                    if locals.iter().any(|l| l.name == name) {
                        if let Some(init) = &decl.init {
                            let init = self.span_text(init.span());
                            stmts.push(format!("{name} = {init};"));
                        }
                    } else if !Self::declarator_is_declarative(decl) {
                        undecided = true;
                    }
                }
                if undecided {
                    stmts.push(self.raw_statement_text(stmt));
                }
                continue;
            }
            if Self::stmt_is_declarative(stmt) {
                continue;
            }
            stmts.push(self.raw_statement_text(stmt));
        }
        (stmts, locals)
    }
}

/// Names bound by an assignment target, including array/object
/// destructuring targets and their defaults/rest elements.
fn collect_assignment_target_names(
    target: &AssignmentTarget,
    names: &mut std::collections::HashSet<String>,
) {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => {
            names.insert(id.name.to_string());
        }
        AssignmentTarget::ArrayAssignmentTarget(array) => {
            for element in array.elements.iter().flatten() {
                collect_assignment_maybe_default_names(element, names);
            }
            if let Some(rest) = &array.rest {
                collect_assignment_target_names(&rest.target, names);
            }
        }
        AssignmentTarget::ObjectAssignmentTarget(object) => {
            for property in &object.properties {
                match property {
                    AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                        names.insert(p.binding.name.to_string());
                    }
                    AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                        collect_assignment_maybe_default_names(&p.binding, names);
                    }
                }
            }
            if let Some(rest) = &object.rest {
                collect_assignment_target_names(&rest.target, names);
            }
        }
        AssignmentTarget::TSAsExpression(e) => {
            collect_expression_target_name(&e.expression, names);
        }
        AssignmentTarget::TSSatisfiesExpression(e) => {
            collect_expression_target_name(&e.expression, names);
        }
        AssignmentTarget::TSNonNullExpression(e) => {
            collect_expression_target_name(&e.expression, names);
        }
        AssignmentTarget::TSTypeAssertion(e) => {
            collect_expression_target_name(&e.expression, names);
        }
        _ => {}
    }
}

fn collect_assignment_maybe_default_names(
    target: &AssignmentTargetMaybeDefault,
    names: &mut std::collections::HashSet<String>,
) {
    match target {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(with_default) => {
            collect_assignment_target_names(&with_default.binding, names);
        }
        _ => {
            if let Some(target) = target.as_assignment_target() {
                collect_assignment_target_names(target, names);
            }
        }
    }
}

fn collect_expression_target_name(
    expr: &Expression,
    names: &mut std::collections::HashSet<String>,
) {
    match expr {
        Expression::Identifier(id) => {
            names.insert(id.name.to_string());
        }
        Expression::TSAsExpression(e) => collect_expression_target_name(&e.expression, names),
        Expression::TSSatisfiesExpression(e) => {
            collect_expression_target_name(&e.expression, names);
        }
        Expression::TSNonNullExpression(e) => {
            collect_expression_target_name(&e.expression, names);
        }
        Expression::TSTypeAssertion(e) => collect_expression_target_name(&e.expression, names),
        Expression::ParenthesizedExpression(p) => {
            collect_expression_target_name(&p.expression, names);
        }
        _ => {}
    }
}

/// Identifier names assigned anywhere inside a component body — plain
/// `x = ...`, compound `x += ...` and `x++` / `--x` targets, nested
/// blocks, loops and closures included. Drives the mutable-local
/// classification: a `let` among these lowers to a signal.
#[derive(Default)]
struct AssignedNames {
    names: std::collections::HashSet<String>,
}

impl<'a> Visit<'a> for AssignedNames {
    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
        collect_assignment_target_names(&expr.left, &mut self.names);
        oxc_ast_visit::walk::walk_assignment_expression(self, expr);
    }

    fn visit_update_expression(&mut self, expr: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &expr.argument {
            self.names.insert(id.name.to_string());
        }
        oxc_ast_visit::walk::walk_update_expression(self, expr);
    }

    fn visit_for_of_statement(&mut self, f: &ForOfStatement<'a>) {
        if let Some(target) = f.left.as_assignment_target() {
            collect_assignment_target_names(target, &mut self.names);
        }
        oxc_ast_visit::walk::walk_for_of_statement(self, f);
    }

    fn visit_for_in_statement(&mut self, f: &ForInStatement<'a>) {
        if let Some(target) = f.left.as_assignment_target() {
            collect_assignment_target_names(target, &mut self.names);
        }
        oxc_ast_visit::walk::walk_for_in_statement(self, f);
    }
}

/// Names written through an array/object assignment pattern, including
/// `for...of` assignment targets. A destructured write can store any JS
/// value, so those signals stay dynamic instead of narrowing to the
/// initializer's native type.
#[derive(Default)]
struct DestructuredAssignedNames {
    names: std::collections::HashSet<String>,
}

impl<'a> Visit<'a> for DestructuredAssignedNames {
    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
        if matches!(
            &expr.left,
            AssignmentTarget::ArrayAssignmentTarget(_)
                | AssignmentTarget::ObjectAssignmentTarget(_)
        ) {
            collect_assignment_target_names(&expr.left, &mut self.names);
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, expr);
    }

    fn visit_for_of_statement(&mut self, f: &ForOfStatement<'a>) {
        if let Some(target) = f.left.as_assignment_target() {
            if matches!(
                target,
                AssignmentTarget::ArrayAssignmentTarget(_)
                    | AssignmentTarget::ObjectAssignmentTarget(_)
            ) {
                collect_assignment_target_names(target, &mut self.names);
            }
        }
        oxc_ast_visit::walk::walk_for_of_statement(self, f);
    }

    fn visit_for_in_statement(&mut self, f: &ForInStatement<'a>) {
        if let Some(target) = f.left.as_assignment_target() {
            if matches!(
                target,
                AssignmentTarget::ArrayAssignmentTarget(_)
                    | AssignmentTarget::ObjectAssignmentTarget(_)
            ) {
                collect_assignment_target_names(target, &mut self.names);
            }
        }
        oxc_ast_visit::walk::walk_for_in_statement(self, f);
    }
}

/// True when an assignment right-hand side produces a Window handle.
/// Mirrors the morpher's `is_window_value_expr`; only plain `new
/// Window(route)` (with an argument) is a handle, so a zero-arg user class
/// named `Window` keeps its constructor semantics.
fn is_window_assignment_rhs(expr: &Expression) -> bool {
    match expr {
        Expression::CallExpression(call) => {
            matches!(&call.callee, Expression::Identifier(id) if id.name.as_str() == "useWindow")
        }
        Expression::NewExpression(new) => {
            !new.arguments.is_empty()
                && matches!(&new.callee, Expression::Identifier(id) if id.name.as_str() == "Window")
        }
        Expression::TSAsExpression(a) => is_window_assignment_rhs(&a.expression),
        Expression::TSSatisfiesExpression(s) => is_window_assignment_rhs(&s.expression),
        Expression::TSNonNullExpression(n) => is_window_assignment_rhs(&n.expression),
        Expression::ParenthesizedExpression(p) => is_window_assignment_rhs(&p.expression),
        Expression::ConditionalExpression(c) => {
            is_window_assignment_rhs(&c.consequent) && is_window_assignment_rhs(&c.alternate)
        }
        Expression::LogicalExpression(l) => {
            is_window_assignment_rhs(&l.left) && is_window_assignment_rhs(&l.right)
        }
        _ => false,
    }
}

/// Names assigned a Window handle anywhere in a component body, including
/// nested event handlers and closures. Those bindings must keep the
/// JS-visible handle value (`undefined` before assignment) instead of a
/// type inferred from a nullish initializer.
#[derive(Default)]
struct WindowAssignedNames {
    names: std::collections::HashSet<String>,
}

impl<'a> Visit<'a> for WindowAssignedNames {
    fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
        if expr.operator == AssignmentOperator::Assign && is_window_assignment_rhs(&expr.right) {
            collect_assignment_target_names(&expr.left, &mut self.names);
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, expr);
    }
}

/// Every identifier reference (reads and assignment targets) in source order.
/// Property names and binding identifiers are not references, so a component
/// `var` only hoists when its name is genuinely used earlier.
#[derive(Default)]
struct ReferenceNames {
    names: std::collections::HashSet<String>,
}

impl<'a> Visit<'a> for ReferenceNames {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.names.insert(id.name.to_string());
    }
}

/// Symbols bound by top-level `var` declarations that a top-level
/// statement reads before the declaration line. Those declarations move
/// into the module initializer so the early read sees `undefined` instead
/// of a static initializer's value.
fn late_module_var_symbols(program: &Program<'_>) -> HashSet<oxc_semantic::SymbolId> {
    let semantic =
        oxc_semantic::SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let mut late = HashSet::new();
    for stmt in &program.body {
        let vd = match stmt {
            Statement::VariableDeclaration(vd) => Some(vd),
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::VariableDeclaration(vd) => Some(vd),
                _ => None,
            },
            _ => None,
        };
        let Some(vd) = vd else { continue };
        if vd.kind != VariableDeclarationKind::Var {
            continue;
        }
        for decl in &vd.declarations {
            let BindingPattern::BindingIdentifier(id) = &decl.id else {
                continue;
            };
            let Some(symbol_id) = id.symbol_id.get() else {
                continue;
            };
            let decl_scope = scoping.symbol_scope_id(symbol_id);
            for &reference_id in scoping.get_resolved_reference_ids(symbol_id) {
                let reference = scoping.get_reference(reference_id);
                if !reference.is_read() {
                    continue;
                }
                let span = semantic.nodes().get_node(reference.node_id()).span();
                if span.start < id.span.start
                    && !reference_in_nested_var_scope(scoping, reference.scope_id(), decl_scope)
                {
                    late.insert(symbol_id);
                    break;
                }
            }
        }
    }
    late
}

/// True when `ref_scope` sits inside a function/arrow scope below
/// `decl_scope`: the reference runs later than the module body.
fn reference_in_nested_var_scope(
    scoping: &oxc_semantic::Scoping,
    ref_scope: oxc_semantic::ScopeId,
    decl_scope: oxc_semantic::ScopeId,
) -> bool {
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

fn declarator_is_late(
    decl: &VariableDeclarator<'_>,
    late: &HashSet<oxc_semantic::SymbolId>,
) -> bool {
    match &decl.id {
        BindingPattern::BindingIdentifier(id) => {
            id.symbol_id.get().is_some_and(|symbol| late.contains(&symbol))
        }
        _ => false,
    }
}

/// C++ type for an unannotated top-level initializer that is always a JS
/// dynamic value. Only unambiguous shapes are seeded: a wrong global type
/// would change member-access and operand lowering at every use site.
fn top_level_var_type(
    decl: &VariableDeclarator<'_>,
    known_classes: &[ClassDecl],
    shadowed: &HashSet<String>,
) -> Option<&'static str> {
    if decl.type_annotation.is_some() {
        return None;
    }
    top_level_dynamic_type(decl.init.as_ref()?, known_classes, shadowed)
}

/// Every name declared at module scope (imports, functions, classes,
/// variables, enums). A module binding shadows a native global of the same
/// name, so the dynamic result inference below must not fire for it.
fn module_binding_names(program: &Program<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(decl) => {
                if let Some(specs) = decl.specifiers.as_ref() {
                    for spec in specs {
                        match spec {
                            ImportDeclarationSpecifier::ImportSpecifier(s)
                                if !matches!(s.import_kind, ImportOrExportKind::Type) =>
                            {
                                names.insert(s.local.name.to_string());
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                names.insert(s.local.name.to_string());
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                names.insert(s.local.name.to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }
            Statement::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    names.insert(id.name.to_string());
                }
            }
            Statement::ClassDeclaration(c) => {
                if let Some(id) = &c.id {
                    names.insert(id.name.to_string());
                }
            }
            Statement::TSEnumDeclaration(e) => {
                names.insert(e.id.name.to_string());
            }
            Statement::VariableDeclaration(vd) => {
                for decl in &vd.declarations {
                    if let Some(name) = binding_ident_name(&decl.id) {
                        names.insert(name);
                    }
                }
            }
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        names.insert(id.name.to_string());
                    }
                }
                Declaration::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        names.insert(id.name.to_string());
                    }
                }
                Declaration::TSEnumDeclaration(e) => {
                    names.insert(e.id.name.to_string());
                }
                Declaration::VariableDeclaration(vd) => {
                    for decl in &vd.declarations {
                        if let Some(name) = binding_ident_name(&decl.id) {
                            names.insert(name);
                        }
                    }
                }
                _ => {}
            },
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        names.insert(id.name.to_string());
                    }
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        names.insert(id.name.to_string());
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    names
}

fn top_level_dynamic_type(
    expr: &Expression<'_>,
    known_classes: &[ClassDecl],
    shadowed: &HashSet<String>,
) -> Option<&'static str> {
    match expr {
        Expression::ObjectExpression(_) => Some("JsObject"),
        // Native collections keep their C++ type at every use site so
        // `.get`/`.set`/`.size` and `for...of` lower correctly. A class
        // declared earlier in the module shadows the builtin.
        Expression::NewExpression(n) => {
            let Expression::Identifier(id) = &n.callee else {
                return None;
            };
            let name = id.name.as_str();
            if known_classes.iter().any(|c| c.name == name) {
                return None;
            }
            match name {
                "Map" => Some("morph::Map"),
                "Set" => Some("morph::Set"),
                "URL" => Some("morph::URL"),
                "URLSearchParams" => Some("morph::URLSearchParams"),
                _ => None,
            }
        }
        Expression::CallExpression(call) => match &call.callee {
            Expression::StaticMemberExpression(member) => {
                let Expression::Identifier(root) = &member.object else {
                    return None;
                };
                let root = root.name.as_str();
                // A module binding named like the builtin shadows it (same
                // rule as `new Map`/`new Set` above).
                if shadowed.contains(root) {
                    return None;
                }
                match (root, member.property.name.as_str()) {
                    ("JSON", "parse" | "stringify") => Some("JsValue"),
                    // Part 4D statics: the result type decides bracket
                    // access and array methods at every module use site.
                    ("Object", "assign" | "fromEntries") => Some("JsObject"),
                    ("Object", "keys" | "values" | "entries") => Some("JsArray"),
                    ("Array", "from" | "of") => Some("JsArray"),
                    ("crypto", "randomUUID") => Some("JsString"),
                    _ => None,
                }
            }
            // Part 6E global helpers: the cloned value is a JS value, so
            // dot access at every module use site must bracket. String and
            // boolean results keep their native runtime types.
            Expression::Identifier(id) => {
                if shadowed.contains(id.name.as_str()) {
                    return None;
                }
                match id.name.as_str() {
                    "structuredClone" => Some("JsValue"),
                    "encodeURI" | "encodeURIComponent" | "decodeURI" | "decodeURIComponent"
                    | "atob" | "btoa" => Some("JsString"),
                    "isNaN" | "isFinite" => Some("bool"),
                    "queueMicrotask" => Some("JsUndefined"),
                    _ => None,
                }
            }
            _ => None,
        },
        // `const params = new URL(...).searchParams` keeps the params type
        // at every use site (append/set/delete/... lower to the runtime).
        Expression::StaticMemberExpression(m)
            if m.property.name.as_str() == "searchParams"
                && matches!(
                    top_level_dynamic_type(&m.object, known_classes, shadowed),
                    Some("morph::URL")
                ) =>
        {
            Some("morph::URLSearchParams")
        }
        Expression::ParenthesizedExpression(p) => {
            top_level_dynamic_type(&p.expression, known_classes, shadowed)
        }
        Expression::TSAsExpression(e) => {
            top_level_dynamic_type(&e.expression, known_classes, shadowed)
        }
        Expression::TSSatisfiesExpression(e) => {
            top_level_dynamic_type(&e.expression, known_classes, shadowed)
        }
        Expression::TSTypeAssertion(e) => {
            top_level_dynamic_type(&e.expression, known_classes, shadowed)
        }
        Expression::TSNonNullExpression(e) => {
            top_level_dynamic_type(&e.expression, known_classes, shadowed)
        }
        _ => None,
    }
}

/// Statement kinds that execute at module initialization. Declarations
/// and imports are inventoried by their own passes; `CSS.load` is a
/// parser-level import.
fn is_module_execution_statement(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::ExpressionStatement(es) => !matches!(
            &es.expression,
            Expression::CallExpression(call)
                if is_member_expr_callee(&call.callee, "CSS", "load")
        ),
        Statement::BlockStatement(_)
        | Statement::BreakStatement(_)
        | Statement::ContinueStatement(_)
        | Statement::DebuggerStatement(_)
        | Statement::DoWhileStatement(_)
        | Statement::ForInStatement(_)
        | Statement::ForOfStatement(_)
        | Statement::ForStatement(_)
        | Statement::IfStatement(_)
        | Statement::LabeledStatement(_)
        | Statement::ReturnStatement(_)
        | Statement::SwitchStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::TryStatement(_)
        | Statement::WhileStatement(_)
        | Statement::WithStatement(_) => true,
        _ => false,
    }
}

impl<'a> Visit<'a> for MxWalker<'_> {
    fn visit_program(&mut self, program: &Program<'a>) {
        let late_module_vars = late_module_var_symbols(program);
        // Native-global result inference must not fire when the module
        // declares a binding with the same name (imports, classes,
        // functions, variables, or enums all shadow the global).
        let shadowed = module_binding_names(program);
        // Shadowing bindings also disable native helper lowering in the
        // snippet translator: seed them as ambient names with an open C++
        // type so `builtin_name_unshadowed` sees them. Without this, a
        // module-level `const isNaN = …` would still lower calls to the
        // native helper and type its results from the native signature.
        for name in &shadowed {
            if matches!(
                name.as_str(),
                "isNaN"
                    | "isFinite"
                    | "encodeURI"
                    | "encodeURIComponent"
                    | "decodeURI"
                    | "decodeURIComponent"
                    | "atob"
                    | "btoa"
                    | "structuredClone"
                    | "queueMicrotask"
                    | "crypto"
            ) {
                self.global_var_types.insert(name.clone(), "auto".to_string());
            }
        }
        // Phase 1: imports and windowConfig
        for stmt in &program.body {
            match stmt {
                Statement::ImportDeclaration(d) => self.extract_import(d),
                Statement::ExportDeclaration(d) => {
                    if let Declaration::VariableDeclaration(vd) = &d.declaration {
                        self.extract_window_config_from_decl(vd);
                    }
                }
                _ => {}
            }
        }
        // CSS.load calls
        let mut css = Vec::new();
        self.walk_css_load_stmts(&program.body, &mut css);
        self.imports.extend(css);

        // Top-level `morphShared` / `morphEvent` bindings (exported or not —
        // the linter enforces the export requirement).
        for stmt in &program.body {
            match stmt {
                Statement::ExportDeclaration(d) => {
                    if let Declaration::VariableDeclaration(vd) = &d.declaration {
                        for decl in &vd.declarations {
                            self.extract_binding_declarator(decl);
                        }
                    }
                }
                Statement::VariableDeclaration(vd) => {
                    for decl in &vd.declarations {
                        self.extract_binding_declarator(decl);
                    }
                }
                _ => {}
            }
        }

        // Spread expansion needs the module's `const` object shapes before
        // any component JSX is parsed.
        let module_spread_objects = self.collect_module_spread_objects(program);
        self.module_spread_objects = module_spread_objects;

        // Phase 2: components
        for stmt in &program.body {
            match stmt {
                Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        let before = self.components.len();
                        self.extract_component(f, true, true);
                        if self.components.len() == before {
                            // Not JSX: a plain module helper with a default
                            // export (previously dropped entirely).
                            if let Some(id) = &f.id {
                                let name = id.name.to_string();
                                self.function_declarations.push(InnerFunction {
                                    name: name.clone(),
                                    source: self.span_text(f.span).to_string(),
                                    exported: true,
                                });
                                self.default_export = Some(name);
                            }
                        } else if let Some(last) = self.components.last() {
                            if !last.name.is_empty() {
                                self.default_export = Some(last.name.clone());
                            }
                        }
                    }
                    ExportDefaultDeclarationKind::ArrowFunctionExpression(arrow) => {
                        let before = self.components.len();
                        self.extract_arrow_component("default".to_string(), arrow, true, true);
                        if self.components.len() != before {
                            if let Some(last) = self.components.last() {
                                if !last.name.is_empty() {
                                    self.default_export = Some(last.name.clone());
                                }
                            }
                        }
                    }
                    // `export default (function () { return <jsx/> })` —
                    // same component, written as a function expression.
                    ExportDefaultDeclarationKind::FunctionExpression(func) => {
                        let before = self.components.len();
                        self.extract_component_named("default".to_string(), func, true, true);
                        if self.components.len() != before {
                            self.default_export = Some("default".to_string());
                        }
                    }
                    // Parentheses preserve nothing: `export default (() => …)`
                    // and `export default (App)` are the same exports.
                    ExportDefaultDeclarationKind::ParenthesizedExpression(paren) => {
                        match &paren.expression {
                            Expression::ArrowFunctionExpression(arrow) => {
                                let before = self.components.len();
                                self.extract_arrow_component(
                                    "default".to_string(),
                                    arrow,
                                    true,
                                    true,
                                );
                                if self.components.len() != before {
                                    self.default_export = Some("default".to_string());
                                }
                            }
                            Expression::FunctionExpression(func) => {
                                let before = self.components.len();
                                self.extract_component_named(
                                    "default".to_string(),
                                    func,
                                    true,
                                    true,
                                );
                                if self.components.len() != before {
                                    self.default_export = Some("default".to_string());
                                }
                            }
                            Expression::Identifier(id) => {
                                self.default_export = Some(id.name.to_string());
                            }
                            _ => {}
                        }
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        let name = c
                            .id
                            .as_ref()
                            .map_or_else(|| "default_export".to_string(), |id| id.name.to_string());
                        self.class_declarations.push(ClassDecl {
                            name: name.clone(),
                            source: self.span_text(c.span).to_string(),
                            exported: true,
                        });
                        self.default_export = Some(name);
                    }
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        self.default_export = Some(id.name.to_string());
                    }
                    _ => {}
                },
                Statement::ExportDeclaration(d) => match &d.declaration {
                    Declaration::FunctionDeclaration(f) => {
                        let before = self.components.len();
                        self.extract_component(f, true, false);
                        if self.components.len() == before {
                            // Exported non-component helper (previously
                            // dropped: only JSX registered as a component).
                            if let Some(id) = &f.id {
                                self.function_declarations.push(InnerFunction {
                                    name: id.name.to_string(),
                                    source: self.span_text(f.span).to_string(),
                                    exported: true,
                                });
                            }
                        }
                    }
                    Declaration::VariableDeclaration(vd) => {
                        // Framework bindings (morphShared/morphEvent/...) have
                        // dedicated handling; never inventory them as vars.
                        let is_framework_call = vd.declarations.iter().any(|d| {
                            if let Some(Expression::CallExpression(call)) = &d.init {
                                matches!(&call.callee, Expression::Identifier(id) if {
                                    let n = id.name.as_str();
                                    n == "morphState"
                                        || n == "morphShared"
                                        || n == "morphEvent"
                                        || n == "morphOn"
                                        || n == "morphEmit"
                                        || n == "morphRef"
                                })
                            } else {
                                false
                            }
                        });
                        if is_framework_call {
                            for decl in &vd.declarations {
                                self.try_extract_declarator_component(decl, true, false);
                            }
                            continue;
                        }
                        // Late `var` declarations move into the module
                        // initializer; the exported entry keeps an empty
                        // source so import resolution still finds the name.
                        let any_late = vd.kind == VariableDeclarationKind::Var
                            && vd
                                .declarations
                                .iter()
                                .any(|d| declarator_is_late(d, &late_module_vars));
                        if any_late {
                            for decl in &vd.declarations {
                                let before = self.components.len();
                                self.try_extract_declarator_component(decl, true, false);
                                if self.components.len() != before {
                                    continue;
                                }
                                let Some(name) = binding_ident_name(&decl.id) else {
                                    continue;
                                };
                                let src =
                                    format!("{} {};", vd.kind.as_str(), self.span_text(decl.span));
                                if declarator_is_late(decl, &late_module_vars) {
                                    self.module_statement_spans
                                        .push((decl.span.start as usize, src));
                                    self.exported_vars
                                        .push(ExportedVar { name, source: String::new() });
                                } else {
                                    if let Some(ty) = top_level_var_type(
                                        decl,
                                        &self.class_declarations,
                                        &shadowed,
                                    ) {
                                        self.global_var_types.insert(name.clone(), ty.to_string());
                                    }
                                    self.exported_vars.push(ExportedVar { name, source: src });
                                }
                            }
                            continue;
                        }
                        // Statement source (minus `export`) retranslates for
                        // emission; identical wrapped bodies dedupe in premain.
                        let stmt_src = self
                            .span_text(vd.span)
                            .trim_start_matches("export")
                            .trim_start()
                            .to_string();
                        for decl in &vd.declarations {
                            let before = self.components.len();
                            self.try_extract_declarator_component(decl, true, false);
                            if self.components.len() == before {
                                if let Some(name) = binding_ident_name(&decl.id) {
                                    if let Some(ty) = top_level_var_type(
                                        decl,
                                        &self.class_declarations,
                                        &shadowed,
                                    ) {
                                        self.global_var_types.insert(name.clone(), ty.to_string());
                                    }
                                    self.exported_vars
                                        .push(ExportedVar { name, source: stmt_src.clone() });
                                }
                            }
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        if let Some(id) = &c.id {
                            self.class_declarations.push(ClassDecl {
                                name: id.name.to_string(),
                                source: self.span_text(c.span).to_string(),
                                exported: true,
                            });
                        }
                    }
                    Declaration::TSEnumDeclaration(e) => self.push_enum(e, true),
                    _ => {}
                },
                Statement::ExportNamedDeclaration(d) => {
                    // `export type { T }` is erased, not a value export.
                    if matches!(d.export_kind, ImportOrExportKind::Type) {
                        continue;
                    }
                    // `export { a, b as c }`: mark locals exported.
                    for spec in &d.specifiers {
                        if matches!(spec.export_kind, ImportOrExportKind::Type) {
                            continue;
                        }
                        let local = Self::export_name(&spec.local);
                        let exported = Self::export_name(&spec.exported);
                        // `export { App as default }` is a default export.
                        if exported == "default" {
                            self.default_export = Some(local.clone());
                        }
                        self.named_exports.push((local, exported));
                    }
                }
                Statement::ExportFromDeclaration(d) => {
                    // `export type { T } from './t'` is erased too.
                    if matches!(d.export_kind, ImportOrExportKind::Type) {
                        continue;
                    }
                    // `export { a, b as c } from './path'` re-export.
                    let mut names = Vec::new();
                    for spec in &d.specifiers {
                        if matches!(spec.export_kind, ImportOrExportKind::Type) {
                            continue;
                        }
                        names.push((
                            Self::export_name(&spec.local),
                            Self::export_name(&spec.exported),
                        ));
                    }
                    if names.is_empty() {
                        continue;
                    }
                    let (line, col) = self.line_col(d.span.start);
                    self.re_exports.push(ReExport {
                        path: d.source.value.to_string(),
                        names,
                        star: false,
                        star_as: None,
                        line,
                        col,
                    });
                }
                Statement::ExportAllDeclaration(d) => {
                    // `export type * from './t'` has no runtime binding.
                    if matches!(d.export_kind, ImportOrExportKind::Type) {
                        continue;
                    }
                    // `export * [as ns] from './path'`.
                    let star_as = d.exported.as_ref().and_then(|e| match e {
                        ModuleExportName::IdentifierName(id) => Some(id.name.to_string()),
                        ModuleExportName::IdentifierReference(r) => Some(r.name.to_string()),
                        ModuleExportName::StringLiteral(_) => None,
                    });
                    let (line, col) = self.line_col(d.span.start);
                    self.re_exports.push(ReExport {
                        path: d.source.value.to_string(),
                        names: Vec::new(),
                        star: true,
                        star_as,
                        line,
                        col,
                    });
                }
                Statement::ClassDeclaration(c) => {
                    // Non-exported module class: inventoried for own-module
                    // rewriting (same as plain helper functions below).
                    if let Some(id) = &c.id {
                        self.class_declarations.push(ClassDecl {
                            name: id.name.to_string(),
                            source: self.span_text(c.span).to_string(),
                            exported: false,
                        });
                    }
                }
                Statement::TSEnumDeclaration(e) => self.push_enum(e, false),
                Statement::FunctionDeclaration(f) => {
                    // A function that returns JSX is a component; otherwise it's a
                    // module-level helper function (e.g. `compute`), transpiled into
                    // premain like Python's `function_declarations`.
                    if f.body.as_ref().is_some_and(|b| {
                        b.statements.iter().any(|s| {
                            if let Statement::ReturnStatement(ret) = s {
                                ret.argument.as_ref().is_some_and(|a| self.expr_is_jsx(a))
                            } else {
                                false
                            }
                        })
                    }) {
                        self.extract_component(f, false, false);
                    } else if let Some(id) = &f.id {
                        self.function_declarations.push(InnerFunction {
                            name: id.name.to_string(),
                            source: self.span_text(f.span).to_string(),
                            exported: false,
                        });
                    }
                }
                Statement::VariableDeclaration(vd) => {
                    for decl in &vd.declarations {
                        self.try_extract_declarator_component(decl, false, false);
                    }
                }
                _ => {}
            }
        }

        // `export { Card }` is as good as `export const Card = …` for a
        // locally declared component: mark every named-export local that
        // matches a component as exported.
        let named_locals: Vec<String> = self
            .named_exports
            .iter()
            .filter(|(_, exported)| exported != "default")
            .map(|(local, _)| local.clone())
            .collect();
        for c in &mut self.components {
            if named_locals.contains(&c.name) {
                c.exported = true;
            }
        }

        // A default export that names an already-declared binding
        // (`export default App`, `export { App as default }`) resolves to
        // the component it points at when that name yields JSX. Marking it
        // is what makes it the entry/route root and reachable through
        // default imports, exactly like `export default function App()`.
        if let Some(name) = self.default_export.clone() {
            let has_default = self.components.iter().any(|c| c.is_default);
            if !has_default {
                if let Some(c) = self.components.iter_mut().find(|c| c.name == name) {
                    c.exported = true;
                    c.is_default = true;
                }
            }
        }

        // Phase 3: global vars (non-component)
        let component_names: std::collections::HashSet<String> =
            self.components.iter().map(|c| c.name.clone()).collect();
        for stmt in &program.body {
            if matches!(
                stmt,
                Statement::ImportDeclaration(_)
                    | Statement::ExportDeclaration(_)
                    | Statement::ExportDefaultDeclaration(_)
                    | Statement::FunctionDeclaration(_)
            ) {
                continue;
            }
            if let Statement::VariableDeclaration(vd) = stmt {
                let has_component = vd.declarations.iter().any(|d| {
                    binding_ident_name(&d.id).is_some_and(|n| component_names.contains(&n))
                });
                if has_component {
                    continue;
                }
                let is_framework_call = vd.declarations.iter().any(|d| {
                    if let Some(Expression::CallExpression(call)) = &d.init {
                        matches!(&call.callee, Expression::Identifier(id) if {
                            let n = id.name.as_str();
                            n == "morphState"
                                || n == "morphShared"
                                || n == "morphEvent"
                                || n == "morphOn"
                                || n == "morphEmit"
                                || n == "morphRef"
                        })
                    } else {
                        false
                    }
                });
                if !is_framework_call {
                    let any_late = vd.kind == VariableDeclarationKind::Var
                        && vd.declarations.iter().any(|d| declarator_is_late(d, &late_module_vars));
                    if any_late {
                        for d in &vd.declarations {
                            if let Some(name) = binding_ident_name(&d.id) {
                                self.global_var_names.push(name);
                            }
                            let src = format!("{} {};", vd.kind.as_str(), self.span_text(d.span));
                            if declarator_is_late(d, &late_module_vars) {
                                self.module_statement_spans.push((d.span.start as usize, src));
                            } else {
                                if let Some(name) = binding_ident_name(&d.id) {
                                    if let Some(ty) =
                                        top_level_var_type(d, &self.class_declarations, &shadowed)
                                    {
                                        self.global_var_types.insert(name, ty.to_string());
                                    }
                                }
                                self.global_vars.push(src);
                            }
                        }
                    } else {
                        for d in &vd.declarations {
                            if let Some(name) = binding_ident_name(&d.id) {
                                if let Some(ty) =
                                    top_level_var_type(d, &self.class_declarations, &shadowed)
                                {
                                    self.global_var_types.insert(name.clone(), ty.to_string());
                                }
                                self.global_var_names.push(name);
                            }
                        }
                        self.global_vars.push(self.span_text(vd.span).to_string());
                    }
                }
            }
        }

        // Bare top-level statements run once at module initialization.
        for stmt in &program.body {
            if is_module_execution_statement(stmt) {
                self.module_statement_spans
                    .push((stmt.span().start as usize, self.span_text(stmt.span()).to_string()));
            }
        }
        self.module_statement_spans.sort_by_key(|(pos, _)| *pos);
        self.module_statements =
            self.module_statement_spans.drain(..).map(|(_, src)| src).collect();
    }
}

#[cfg(test)]
mod walker_tests {
    use std::collections::HashMap;

    use crate::ast_types::MxImportKind;
    use crate::{parse_mx_str, ComponentProp, JsxNode, JsxPropValue, MxSource};

    fn parse(src: &str) -> MxSource {
        parse_mx_str(src, "test.mx").expect("parse")
    }

    fn component(src: &str) -> crate::ast_types::MxComponent {
        parse(src).components.into_iter().next().expect("one component")
    }

    #[test]
    fn body_flow_moves_assigned_let_to_mutable_locals() {
        let c = component(
            "export default function App() {\n  let label = \"zero\"\n  if (label === \"zero\") {\n    label = \"one\"\n  }\n  return (<div>{label}</div>)\n}\n",
        );
        assert_eq!(c.mutable_locals.len(), 1, "{c:?}");
        assert_eq!(c.mutable_locals[0].name, "label");
        assert_eq!(c.mutable_locals[0].init, "\"zero\"");
        assert!(!c.consts.iter().any(|k| k.name == "label"), "{:?}", c.consts);
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("label = \"zero\";"), "{joined}");
        assert!(joined.contains("if ("), "{joined}");
        assert!(joined.contains("label = \"one\""), "{joined}");
    }

    #[test]
    fn body_flow_promotes_late_window_handles() {
        let c = component(
            "export default function App() {\n  let win;\n  console.log(win);\n  win = new Window(\"/settings\");\n  return (<div>{win.title}</div>)\n}\n",
        );
        let local = c.mutable_locals.iter().find(|l| l.name == "win").expect("late handle local");
        assert!(local.window, "{c:?}");
        assert_eq!(local.init, "undefined");
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("win = undefined;"), "{joined}");
        assert!(joined.contains("console.log(win)"), "{joined}");
        assert!(joined.contains("win = new Window"), "{joined}");
        assert!(!c.consts.iter().any(|k| k.name == "win"), "{:?}", c.consts);
    }

    #[test]
    fn body_flow_promotes_nullish_and_typed_late_handles() {
        for source in [
            "let win = null; win = useWindow();",
            "let win = undefined; win = new Window(\"/settings\");",
            "let win: Window; win = new Window(\"/settings\");",
        ] {
            let src = format!(
                "export default function App() {{\n  {source}\n  return (<div>{{win.title}}</div>)\n}}\n"
            );
            let c = component(&src);
            let local = c
                .mutable_locals
                .iter()
                .find(|l| l.name == "win")
                .unwrap_or_else(|| panic!("{c:?}"));
            assert!(local.window, "{source}: {c:?}");
        }
    }

    #[test]
    fn body_flow_keeps_direct_window_initializers_as_consts() {
        let c = component(
            "export default function App() {\n  const win = useWindow();\n  console.log(win);\n  return (<div>{win.title}</div>)\n}\n",
        );
        assert!(c.mutable_locals.is_empty(), "{c:?}");
        assert!(c.consts.iter().any(|k| k.name == "win"), "{:?}", c.consts);
        assert!(c.body_stmts.join("\n").contains("console.log(win)"), "{:?}", c.body_stmts);
    }

    #[test]
    fn body_flow_keeps_unassigned_let_as_const() {
        let c = component(
            "export default function App() {\n  let title = \"hello\"\n  if (title) { console.log(title) }\n  return (<div>{title}</div>)\n}\n",
        );
        assert!(c.mutable_locals.is_empty(), "{c:?}");
        assert!(c.consts.iter().any(|k| k.name == "title"), "{:?}", c.consts);
        assert!(!c.body_stmts.join("\n").contains("title = \"hello\";"), "{:?}", c.body_stmts);
    }

    #[test]
    fn body_flow_promotes_late_values() {
        let c = component(
            "export default function App() {\n  let count\n  count = 1\n  let label = null\n  label = \"hi\"\n  let data\n  data = { name: \"Ada\" }\n  return (<div>{count} {label} {data.name}</div>)\n}\n",
        );
        for (name, init, window) in
            [("count", "undefined", false), ("label", "null", false), ("data", "undefined", false)]
        {
            let local =
                c.mutable_locals.iter().find(|l| l.name == name).unwrap_or_else(|| panic!("{c:?}"));
            assert_eq!(local.init, init, "{name}: {c:?}");
            assert_eq!(local.window, window, "{name}: {c:?}");
        }
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("count = undefined;"), "{joined}");
        assert!(joined.contains("label = null;"), "{joined}");
        assert!(joined.contains("data = undefined;"), "{joined}");
        assert!(joined.contains("count = 1"), "{joined}");
        assert!(joined.contains("label = \"hi\""), "{joined}");
        assert!(!c.consts.iter().any(|k| matches!(k.name.as_str(), "count" | "label" | "data")));
    }

    #[test]
    fn body_flow_moves_let_written_from_inner_function() {
        let c = component(
            "export default function App() {\n  let total = 0\n  function bump() {\n    total += 1\n  }\n  return (<div>{total}</div>)\n}\n",
        );
        assert_eq!(c.mutable_locals.len(), 1, "{c:?}");
        assert_eq!(c.mutable_locals[0].name, "total");
        assert!(c.inner_functions.iter().any(|f| f.name == "bump"), "{c:?}");
    }

    #[test]
    fn body_flow_keeps_control_flow_and_excludes_declarations() {
        let c = component(
            "export default function App() {\n  const [count, setCount] = morphState(0)\n  const title = \"t\"\n  function bump() { setCount(count + 1) }\n  console.log(\"hello\")\n  for (const n of [1, 2]) { console.log(n) }\n  while (count < 0) { break }\n  morphEffect(() => { console.log(count) })\n  return (<div>{title}</div>)\n}\n",
        );
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("for ("), "{joined}");
        assert!(joined.contains("while ("), "{joined}");
        assert!(!joined.contains("morphState"), "{joined}");
        assert!(!joined.contains("console.log(\"hello\")"), "{joined}");
        assert!(!joined.contains("function bump"), "{joined}");
        assert!(!joined.contains("morphEffect"), "{joined}");
        assert!(!joined.contains("return ("), "{joined}");
        assert!(c.mutable_locals.is_empty(), "{c:?}");
        assert!(c.consts.iter().any(|k| k.name == "title"), "{:?}", c.consts);
    }

    #[test]
    fn body_destructuring_becomes_consts_with_hidden_source() {
        let c = component(
            "export default function App() {\n  const user = { name: \"Ada\", email: \"a@b.c\" }\n  const { name, email } = user\n  return (<div>{name} {email}</div>)\n}\n",
        );
        let source = c
            .consts
            .iter()
            .find(|k| !k.local_bindings.is_empty())
            .expect("hidden destructuring source");
        assert_eq!(source.local_bindings, vec!["name".to_string(), "email".to_string()]);
        assert!(
            source.rhs.contains("return { \"name\": name, \"email\": email }"),
            "{}",
            source.rhs
        );
        assert!(c.consts.iter().any(|k| k.name == "name"), "{:?}", c.consts);
        assert!(c.consts.iter().any(|k| k.name == "email"), "{:?}", c.consts);
        assert!(!c.body_stmts.join("\n").contains("const { name"), "{:?}", c.body_stmts);
    }

    #[test]
    fn body_destructuring_reassigned_binding_becomes_mutable_local() {
        let c = component(
            "export default function App() {\n  const user = { name: \"Ada\" }\n  let { name } = user\n  name = \"Grace\"\n  return (<div>{name}</div>)\n}\n",
        );
        assert!(c.mutable_locals.iter().any(|l| l.name == "name"), "{c:?}");
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("name = __morph_destructure_"), "{joined}");
        assert!(!c.consts.iter().any(|k| k.name == "name"), "{:?}", c.consts);
    }

    #[test]
    fn body_destructuring_assignment_marks_local_dynamic() {
        let c = component(
            "export default function App() {\n  let first = 0\n  let name = \"\"\n  ;[first] = [1]\n  ;({ name } = { name: \"Ada\" })\n  return (<div>{first} {name}</div>)\n}\n",
        );
        let first =
            c.mutable_locals.iter().find(|l| l.name == "first").unwrap_or_else(|| panic!("{c:?}"));
        assert!(first.dynamic, "{c:?}");
        let name =
            c.mutable_locals.iter().find(|l| l.name == "name").unwrap_or_else(|| panic!("{c:?}"));
        assert!(name.dynamic, "{c:?}");
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("[first] = [1]"), "{joined}");
        assert!(joined.contains("({ name } = { name: \"Ada\" })"), "{joined}");
    }

    #[test]
    fn body_flow_keeps_copied_statements_separate() {
        let c = component(
            "export default function App() {\n  let a = 0\n  let b = 0\n  ;({ a } = { a: 1 })\n  const box = { label: \"\" }\n  ;[b] = [2]\n  return (<div>{a} {b}</div>)\n}\n",
        );
        let joined = c.body_stmts.join("\n");
        assert!(joined.contains("({ a } = { a: 1 });"), "{joined}");
        assert!(joined.contains("[b] = [2];"), "{joined}");
    }

    #[test]
    fn default_import_binds_local_name() {
        let s =
            parse("import Hero from './Hero.mx'\nexport default function App() { return <div/> }");
        assert_eq!(s.imports.len(), 1);
        match &s.imports[0].kind {
            MxImportKind::Component { path, default, namespace, specifiers } => {
                assert_eq!(path, "./Hero.mx");
                assert_eq!(namespace, &None);
                assert_eq!(default.as_deref(), Some("Hero"));
                assert!(specifiers.is_empty());
                assert!(s.imports[0].kind.is_mx());
            }
            k => panic!("unexpected kind: {k:?}"),
        }
    }

    #[test]
    fn named_imports_collect_specifiers() {
        let s = parse(
            "import { Card, Btn } from './ui.mx'\nexport default function App() { return <div/> }",
        );
        match &s.imports[0].kind {
            MxImportKind::Component { default, specifiers, .. } => {
                assert_eq!(default, &None);
                assert_eq!(
                    specifiers,
                    &vec![
                        ("Card".to_string(), "Card".to_string()),
                        ("Btn".to_string(), "Btn".to_string())
                    ]
                );
            }
            k => panic!("unexpected kind: {k:?}"),
        }
    }

    #[test]
    fn exported_helpers_classes_vars_are_inventoried() {
        let s = parse(
            "export function loadData(): int { return 1 }\nexport const token = \"abc\"\nexport class User {}\nclass Helper {}\nexport { loadData as fetch }\nexport * from './other.ts'\n",
        );
        assert!(s.function_declarations.iter().any(|f| f.name == "loadData"), "{s:?}");
        assert!(s.exported_vars.iter().any(|v| v.name == "token"), "{s:?}");
        assert!(s.class_declarations.iter().any(|c| c.name == "User" && c.exported), "{s:?}");
        assert!(s.class_declarations.iter().any(|c| c.name == "Helper" && !c.exported), "{s:?}");
        assert!(s.named_exports.contains(&("loadData".to_string(), "fetch".to_string())), "{s:?}");
        assert_eq!(s.re_exports.len(), 1);
        assert_eq!(s.re_exports[0].path, "./other.ts");
        assert!(s.re_exports[0].star);
    }

    #[test]
    fn default_exports_map_to_declared_names() {
        let s = parse("export default function loadData(): int { return 1 }");
        assert!(s.function_declarations.iter().any(|f| f.name == "loadData"), "{s:?}");
        assert_eq!(s.default_export.as_deref(), Some("loadData"));
        let s = parse("export default class Store {}");
        assert!(s.class_declarations.iter().any(|c| c.name == "Store" && c.exported), "{s:?}");
        assert_eq!(s.default_export.as_deref(), Some("Store"));
        let s = parse("const helper = 1\nexport default helper");
        assert_eq!(s.default_export.as_deref(), Some("helper"));
    }

    #[test]
    fn named_reexports_record_paths_and_pairs() {
        let s = parse("export { loadData, token as auth } from './utility.ts'");
        assert_eq!(s.re_exports.len(), 1);
        assert_eq!(s.re_exports[0].path, "./utility.ts");
        assert!(!s.re_exports[0].star);
        assert!(s.re_exports[0].names.contains(&("loadData".to_string(), "loadData".to_string())));
        assert!(s.re_exports[0].names.contains(&("token".to_string(), "auth".to_string())));
    }

    #[test]
    fn aliased_imports_keep_local_and_imported_names() {
        let s = parse(
            "import { Card as C, Btn } from './ui.mx'\nimport loadData from './u.ts'\nexport default function App() { return <div/> }",
        );
        match &s.imports[0].kind {
            MxImportKind::Component { specifiers, .. } => {
                assert_eq!(
                    specifiers,
                    &vec![
                        ("C".to_string(), "Card".to_string()),
                        ("Btn".to_string(), "Btn".to_string())
                    ]
                );
            }
            k => panic!("unexpected kind: {k:?}"),
        }
        match &s.imports[1].kind {
            MxImportKind::Component { default, specifiers, .. } => {
                assert_eq!(default.as_deref(), Some("loadData"));
                assert!(specifiers.is_empty());
            }
            k => panic!("unexpected kind: {k:?}"),
        }
    }

    #[test]
    fn typed_identifier_props() {
        let s = parse(
            "export function C(props: { label: string, step?: number, onStep: (v: number) => void }) { return (<div/>) }",
        );
        assert_eq!(s.components.len(), 1);
        let c = &s.components[0];
        assert_eq!(c.name, "C");
        assert!(c.exported && !c.is_default);
        assert_eq!(c.props_param, "props");
        assert_eq!(c.params, vec!["label", "step", "onStep"]);
        assert_eq!(c.props[0].prop_type, "string");
        assert!(!c.props[0].optional);
        assert_eq!(c.props[1].prop_type, "number");
        assert!(c.props[1].optional);
        assert_eq!(c.props[2].prop_type, "(v: number) => void");
        assert!(c.props[2].is_function());
        assert!(!c.props[0].is_function());
    }

    #[test]
    fn destructured_props_merge_with_annotation() {
        let s = parse(
            "export function C({ title, count }: { title: string, count?: number }) { return (<div/>) }",
        );
        let c = &s.components[0];
        assert_eq!(c.props_param, "");
        assert_eq!(c.params, vec!["title", "count"]);
        assert_eq!(c.props[0].prop_type, "string");
        assert!(c.props[1].optional);
    }

    #[test]
    fn renamed_destructured_props_keep_prop_name_and_local() {
        // `{ title: t }` declares prop `title` bound to local `t`;
        // recording the local as the prop name broke call-site
        // matching (and layout `children` validation) outright.
        let s = parse(
            "export function C({ title: t, children: kids }: { title: string, children: MorphChildren }) { return (<div>{t}{kids}</div>) }",
        );
        let c = &s.components[0];
        assert_eq!(c.params, vec!["title", "children"], "{c:?}");
        assert_eq!(c.props[0].name, "title");
        assert_eq!(c.props[0].local_name(), "t");
        assert_eq!(c.props[0].prop_type, "string");
        assert_eq!(c.props[1].name, "children");
        assert_eq!(c.props[1].local_name(), "kids");
        assert!(c.children_accessors().iter().any(|a| a == "kids"), "{:?}", c.children_accessors());
        assert!(crate::ast_types::jsx_contains_children(&c.jsx), "{:?}", c.jsx);

        // Untyped renamed destructure declares the same prop/local pair.
        let s = parse("export function C({ children: kids }) { return (<div>{kids}</div>) }");
        let c = &s.components[0];
        assert_eq!(c.props.len(), 1, "{c:?}");
        assert_eq!(c.props[0].name, "children");
        assert_eq!(c.props[0].local_name(), "kids");

        // A rest binding is recorded instead of silently dropped.
        let s = parse(
            "export function C({ children, ...rest }: { children: MorphChildren }) { return (<div>{children}</div>) }",
        );
        let c = &s.components[0];
        assert_eq!(c.rest_prop.as_deref(), Some("rest"), "{c:?}");
    }

    #[test]
    fn untyped_and_empty_params() {
        let s = parse(
            "export function A(props) { return (<div/>) }\nexport function B() { return (<span/>) }",
        );
        assert_eq!(s.components.len(), 2);
        assert_eq!(s.components[0].props_param, "props");
        assert!(s.components[0].props.is_empty());
        assert_eq!(s.components[1].props_param, "");
    }

    #[test]
    fn export_kinds_are_tracked() {
        let s = parse(
            "export function Named() { return (<div/>) }\nexport default function Root() { return (<span/>) }\nfunction Local() { return (<p/>) }\nfunction helper() { return 1; }",
        );
        assert_eq!(s.components.len(), 3);
        let named = s.components.iter().find(|c| c.name == "Named").unwrap();
        assert!(named.exported && !named.is_default);
        let root = s.components.iter().find(|c| c.name == "Root").unwrap();
        assert!(root.exported && root.is_default);
        let local = s.components.iter().find(|c| c.name == "Local").unwrap();
        assert!(!local.exported && !local.is_default);
        assert_eq!(s.function_declarations.len(), 1);
        assert_eq!(s.function_declarations[0].name, "helper");
    }

    #[test]
    fn arrow_const_components() {
        let s = parse(
            "export const Card = (props: { t: string }) => (<div>{props.t}</div>)\nconst Plain = () => 42\nconst Hidden = () => { const [x, setX] = morphState(0); return (<b/>); }",
        );
        assert_eq!(s.components.len(), 2);
        let card = s.components.iter().find(|c| c.name == "Card").unwrap();
        assert!(card.exported && !card.is_default);
        assert_eq!(card.props_param, "props");
        assert_eq!(card.props.len(), 1);
        let hidden = s.components.iter().find(|c| c.name == "Hidden").unwrap();
        assert!(!hidden.exported);
        assert_eq!(hidden.state_vars.len(), 1);
        // Non-JSX arrows stay plain globals.
        assert!(s.global_vars.iter().any(|g| g.contains("Plain")));
        assert!(!s.global_vars.iter().any(|g| g.contains("Hidden")));
    }

    #[test]
    fn identifier_default_export_marks_the_component() {
        let s = parse("const App = () => { return (<div/>) }\nexport default App");
        assert_eq!(s.default_export.as_deref(), Some("App"));
        let c = &s.components[0];
        assert_eq!(c.name, "App");
        assert!(c.exported && c.is_default, "{c:?}");

        // Function-declaration components work the same way.
        let s = parse("function App() { return (<div/>) }\nexport default App");
        let c = &s.components[0];
        assert!(c.exported && c.is_default, "{c:?}");
    }

    #[test]
    fn named_default_export_spelling_marks_the_component() {
        let s = parse("const App = () => { return (<div/>) }\nexport { App as default }");
        assert_eq!(s.default_export.as_deref(), Some("App"));
        let c = &s.components[0];
        assert!(c.exported && c.is_default, "{c:?}");
    }

    #[test]
    fn function_expression_components_are_components() {
        // `const X = function () {…}` is the same component as the arrow.
        let s = parse("const App = function() { return (<div/>) }\nexport default App");
        assert_eq!(s.default_export.as_deref(), Some("App"));
        let c = &s.components[0];
        assert_eq!(c.name, "App");
        assert!(c.exported && c.is_default, "{c:?}");

        // The declarator name wins over the function expression's own name.
        let s = parse("const Card = function Inner() { return (<div/>) }\nexport { Card }");
        let c = &s.components[0];
        assert_eq!(c.name, "Card");
        assert!(c.exported && !c.is_default, "{c:?}");

        // Anonymous default function expression.
        let s = parse("export default (function() { return (<div/>) })");
        let c = &s.components[0];
        assert_eq!(c.name, "default");
        assert!(c.exported && c.is_default, "{c:?}");
        assert_eq!(s.default_export.as_deref(), Some("default"));
    }

    #[test]
    fn function_expression_handlers_normalize_to_arrows() {
        let c = component(
            "export default function App() { return (<div onClick={function() { save() }} />) }",
        );
        let JsxNode::Element { props, .. } = &c.jsx else {
            panic!("expected element, got {:?}", c.jsx);
        };
        let Some(JsxPropValue::Fn(src)) = props.get("onClick") else {
            panic!("expected fn prop, got {:?}", props.get("onClick"));
        };
        assert!(src.starts_with("() =>"), "{src}");
        assert!(src.contains("save()"), "{src}");
    }

    #[test]
    fn export_list_marks_components_exported() {
        let s = parse("const Card = () => { return (<div/>) }\nexport { Card }");
        let c = &s.components[0];
        assert!(c.exported && !c.is_default, "{c:?}");
        assert!(s.default_export.is_none());

        // Aliased lists mark the component exported under its own name;
        // the alias pair feeds cross-module resolution.
        let s = parse("const Card = () => { return (<div/>) }\nexport { Card as Button }");
        let c = &s.components[0];
        assert!(c.exported && !c.is_default, "{c:?}");
        assert!(
            s.named_exports.contains(&("Card".to_string(), "Button".to_string())),
            "{:?}",
            s.named_exports
        );
    }

    #[test]
    fn prop_fn_type_detection() {
        let f = |t: &str| {
            ComponentProp {
                name: "p".into(),
                local: String::new(),
                prop_type: t.into(),
                optional: false,
            }
            .is_function()
        };
        assert!(f("(v: number) => void"));
        assert!(f("() => void"));
        assert!(f("Function"));
        assert!(!f("string"));
        assert!(!f("string[]"));
        assert!(!f(""));
        assert!(!f("{ cb: () => void }"));
    }

    #[test]
    fn annotation_parser_handles_nesting() {
        let s = parse(
            "export function C(props: { user: { name: string, tags: string[] }, cb: (a: string, b: number) => void, mode?: \"a\" | \"b\" }) { return (<div/>) }",
        );
        let c = &s.components[0];
        assert_eq!(c.props.len(), 3);
        assert_eq!(c.props[0].prop_type, "{ name: string, tags: string[] }");
        assert!(c.props[1].is_function());
        assert!(c.props[2].optional);
    }

    fn element_props<'a>(
        node: &'a JsxNode,
        tag: &str,
    ) -> Option<&'a HashMap<String, JsxPropValue>> {
        match node {
            JsxNode::Element { tag: current, props, children, .. } => {
                if current == tag {
                    return Some(props);
                }
                children.iter().find_map(|child| element_props(child, tag))
            }
            JsxNode::Fragment { children, .. } => {
                children.iter().find_map(|child| element_props(child, tag))
            }
            JsxNode::Conditional { then_branch, else_branch, .. } => {
                then_branch.iter().chain(else_branch).find_map(|child| element_props(child, tag))
            }
            JsxNode::List { item_template, .. } => element_props(item_template, tag),
            _ => None,
        }
    }

    #[test]
    fn jsx_spread_inline_object_expands_props() {
        let s = parse(
            "export default function App() { return (<div><Card {...{ title: \"x\", count: 2 }} /></div>) }",
        );
        let props = element_props(&s.components[0].jsx, "Card").expect("Card");
        assert_eq!(props.len(), 2, "{props:?}");
        assert!(
            matches!(props.get("title"), Some(JsxPropValue::String(v)) if v == "x"),
            "{props:?}"
        );
        assert!(
            matches!(props.get("count"), Some(JsxPropValue::String(v)) if v == "2"),
            "{props:?}"
        );
        assert!(s.jsx_spread_issues.is_empty(), "{:?}", s.jsx_spread_issues);
    }

    #[test]
    fn jsx_spread_props_param_expands_declared_props() {
        let s = parse(
            "export function Wrapper(props: { title: string, count: number }) { return (<div><Card {...props} /></div>) }",
        );
        let props = element_props(&s.components[0].jsx, "Card").expect("Card");
        assert_eq!(props.len(), 2, "{props:?}");
        assert!(
            matches!(props.get("title"), Some(JsxPropValue::Expr(v)) if v == "props.title"),
            "{props:?}"
        );
        assert!(
            matches!(props.get("count"), Some(JsxPropValue::Expr(v)) if v == "props.count"),
            "{props:?}"
        );
        assert!(s.jsx_spread_issues.is_empty(), "{:?}", s.jsx_spread_issues);
    }

    #[test]
    fn jsx_spread_module_and_component_const_expand_members() {
        let s = parse(
            "const base = { title: \"hello\", count: 3 }\nexport default function App() { const local = { title: \"local\", count: 4 }; return (<div><Card {...base} /><Card {...local} /></div>) }",
        );
        let cards: Vec<_> = {
            let JsxNode::Element { children, .. } = &s.components[0].jsx else {
                panic!("expected body");
            };
            children.iter().filter_map(|child| element_props(child, "Card")).collect()
        };
        assert_eq!(cards.len(), 2, "{:?}", s.components[0].jsx);
        assert!(
            matches!(cards[0].get("title"), Some(JsxPropValue::Expr(v)) if v == "base[\"title\"]"),
            "{:?}",
            cards[0]
        );
        assert!(
            matches!(cards[1].get("count"), Some(JsxPropValue::Expr(v)) if v == "local[\"count\"]"),
            "{:?}",
            cards[1]
        );
        assert!(s.jsx_spread_issues.is_empty(), "{:?}", s.jsx_spread_issues);
    }

    #[test]
    fn jsx_spread_ignores_prototype_setter_key() {
        let s = parse(
            "const base = { __proto__: null, title: \"x\", count: 2 }\nexport default function App() { return (<div><Card {...base} {...{ __proto__: null, count: 5 }} /></div>) }",
        );
        let props = element_props(&s.components[0].jsx, "Card").expect("Card");
        assert!(!props.contains_key("__proto__"), "{props:?}");
        assert_eq!(props.len(), 2, "{props:?}");
        assert!(s.jsx_spread_issues.is_empty(), "{:?}", s.jsx_spread_issues);
    }

    #[test]
    fn jsx_spread_attribute_order_wins() {
        let s = parse(
            "const base = { title: \"base\" }\nexport default function App() { return (<div><Card title=\"first\" {...base} /><Card {...base} title=\"second\" /></div>) }",
        );
        let JsxNode::Element { children, .. } = &s.components[0].jsx else {
            panic!("expected body");
        };
        let cards: Vec<_> =
            children.iter().filter_map(|child| element_props(child, "Card")).collect();
        assert!(
            matches!(cards[0].get("title"), Some(JsxPropValue::Expr(v)) if v == "base[\"title\"]"),
            "{:?}",
            cards[0]
        );
        assert!(
            matches!(cards[1].get("title"), Some(JsxPropValue::String(v)) if v == "second"),
            "{:?}",
            cards[1]
        );
    }

    #[test]
    fn jsx_spread_native_records_issue() {
        let s = parse(
            "const box = { width: 10 }\nexport default function App() { return (<div {...box} />) }",
        );
        assert_eq!(s.jsx_spread_issues.len(), 1, "{:?}", s.jsx_spread_issues);
        assert!(
            s.jsx_spread_issues[0].message.contains("native element"),
            "{:?}",
            s.jsx_spread_issues
        );
        let props = element_props(&s.components[0].jsx, "div").expect("div");
        assert!(props.is_empty(), "{props:?}");
    }

    #[test]
    fn jsx_spread_nested_bindings_never_fall_back_to_module_shapes() {
        for src in [
            // List callback parameter overrides a module object.
            "const base = { title: \"module\", count: 1 }\nexport default function App() { return (<div>{[1].map((base) => <Card {...base} />)}</div>) }",
            // Callback parameter overrides the component's props parameter.
            "export function App(props: { title: string }) { return (<div>{[1].map((props) => <Card {...props} />)}</div>) }",
            // Destructuring and nested functions introduce local names too.
            "const base = { title: \"module\" }\nexport default function App() { const { base } = { base: 1 }; return (<div><Card {...base} /></div>) }",
            "const base = { title: \"module\" }\nexport default function App() { function base() {} return (<div><Card {...base} /></div>) }",
        ] {
            let s = parse(src);
            assert_eq!(s.jsx_spread_issues.len(), 1, "{src}: {:?}", s.jsx_spread_issues);
            assert!(
                s.jsx_spread_issues[0].message.contains("local binding"),
                "{src}: {:?}",
                s.jsx_spread_issues
            );
        }

        // A callback parameter with a different name must not hide a
        // component top-level const after the template is parsed.
        let s = parse(
            "export default function App() { const base = { title: \"x\", count: 1 }; return (<div>{[1].map((item) => <Card {...base} />)}</div>) }",
        );
        assert!(s.jsx_spread_issues.is_empty(), "{:?}", s.jsx_spread_issues);
    }

    #[test]
    fn jsx_spread_opaque_and_shadowed_records_issue() {
        for (src, needle) in [
            (
                "export default function App() { return (<div><Card {...makeProps()} /></div>) }",
                "not statically known",
            ),
            (
                "const base = { title: \"hello\" }\nexport default function App() { const base = makeProps(); return (<div><Card {...base} /></div>) }",
                "local binding",
            ),
            (
                "export default function App() { return (<div><Card {...{ ...base }} /></div>) }",
                "object literal spread",
            ),
        ] {
            let s = parse(src);
            assert_eq!(s.jsx_spread_issues.len(), 1, "{src}: {:?}", s.jsx_spread_issues);
            assert!(
                s.jsx_spread_issues[0].message.contains(needle),
                "{src}: {:?}",
                s.jsx_spread_issues
            );
        }
    }
}

#[cfg(test)]
mod shared_tests {
    use crate::{parse_mx_str, MxSource};

    fn parse(src: &str) -> MxSource {
        parse_mx_str(src, "test.mx").expect("parse")
    }

    #[test]
    fn exported_top_level_shared_binding() {
        let src = r#"
export const [theme, setTheme] = morphShared("light")
export default function App() {
  const [count, setCount] = morphState(0)
  return (<div/>)
}
"#;
        let s = parse_mx_str(src, "test.mx").unwrap();
        assert_eq!(s.shared_bindings.len(), 1);
        let b = &s.shared_bindings[0];
        assert_eq!(b.getter, "theme");
        assert_eq!(b.setter, "setTheme");
        assert_eq!(b.init, "\"light\"");
        assert_eq!(s.components[0].state_vars.len(), 1);
        assert!(s.components[0].event_subs.is_empty());
    }

    #[test]
    fn exported_top_level_event_binding() {
        let src = r"
export const toastEvent = morphEvent<{ message: string }>()
export default function App() {
  return (<div/>)
}
";
        let s = parse_mx_str(src, "test.mx").unwrap();
        assert_eq!(s.event_bindings.len(), 1);
        assert_eq!(s.event_bindings[0].name, "toastEvent");
        assert_eq!(s.event_bindings[0].type_arg.as_deref(), Some("{ message: string }"));
    }

    #[test]
    fn event_subs_from_dot_on() {
        let src = r"
export const toastEvent = morphEvent<{ message: string }>()
export default function App() {
  toastEvent.on((payload) => { console.log(payload) })
  return (<div/>)
}
";
        let s = parse_mx_str(src, "test.mx").unwrap();
        let c = &s.components[0];
        assert_eq!(c.event_subs.len(), 1);
        assert_eq!(c.event_subs[0].event, "toastEvent");
        assert!(c.event_subs[0].handler.contains("payload"));
    }

    #[test]
    fn window_close_sub_is_not_a_morph_event() {
        let src = r#"
export default function App() {
  const win = useWindow()
  win.on('close', () => { win.title = "closed" })
  return (<div/>)
}
"#;
        let s = parse_mx_str(src, "test.mx").unwrap();
        let c = &s.components[0];
        assert!(c.event_subs.is_empty());
        // It must still reach logic lowering instead of being dropped as
        // declarative setup.
        assert!(
            c.body_stmts.iter().any(|stmt| stmt.contains("win.on('close'")),
            "{:?}",
            c.body_stmts
        );
    }

    #[test]
    fn state_var_type_arg() {
        let src = r"
export default function App() {
  const [count, setCount] = morphState<number>(0)
  return (<div>{count}</div>)
}
";
        let s = parse_mx_str(src, "test.mx").unwrap();
        assert_eq!(s.components[0].state_vars[0].type_arg.as_deref(), Some("number"));
    }

    #[test]
    fn non_exported_shared_binding_extracted() {
        let src = r#"
const [a, setA] = morphShared("k", 0)
export default function App() { return (<div/>) }
"#;
        let s = parse_mx_str(src, "test.mx").unwrap();
        assert_eq!(s.shared_bindings.len(), 1);
        assert_eq!(s.shared_bindings[0].getter, "a");
    }

    #[test]
    fn morph_shared_not_in_global_vars() {
        let src = r#"
const [a, setA] = morphShared("k", 0)
export default function App() { return (<div/>) }
"#;
        let s = parse_mx_str(src, "test.mx").unwrap();
        assert!(!s.global_vars.iter().any(|g| g.contains("morphShared")));
    }

    #[test]
    fn module_statements_collect_bare_statements_in_order() {
        let s =
            parse("console.log(\"first\")\nvar x = 1\nconsole.log(x)\nfunction f() { return x }\n");
        assert_eq!(s.module_statements.len(), 2, "{:?}", s.module_statements);
        assert!(s.module_statements[0].contains("console.log(\"first\")"));
        assert!(s.module_statements[1].contains("console.log(x)"));
        assert!(s.global_vars.iter().any(|g| g.contains("var x = 1")));
    }

    #[test]
    fn module_statements_move_var_read_before_declaration() {
        let s = parse("console.log(x)\nvar x = 1\n");
        assert_eq!(s.module_statements.len(), 2, "{:?}", s.module_statements);
        assert!(s.module_statements[0].contains("console.log(x)"));
        assert!(s.module_statements[1].contains("var x = 1"), "{:?}", s.module_statements);
        assert!(s.global_vars.is_empty(), "{:?}", s.global_vars);
        assert!(s.global_var_names.iter().any(|n| n == "x"));
    }

    #[test]
    fn module_statements_skip_css_load_and_function_refs() {
        let s = parse(
            "CSS.load(\"./a.css\")\nvar x = 1\nfunction f() { return x }\nconsole.log(\"x\")\n",
        );
        assert_eq!(s.module_statements.len(), 1, "{:?}", s.module_statements);
        assert!(s.module_statements[0].contains("console.log(\"x\")"));
        assert!(s.global_vars.iter().any(|g| g.contains("var x = 1")));
    }

    #[test]
    fn global_var_types_mark_dynamic_top_level_values() {
        let s = parse(
            "const data = JSON.parse(\"{}\")\n\
             const obj = { a: 1 }\n\
             const n = 1\n\
             const text = \"hi\"\n\
             const typed: string = JSON.stringify({})\n",
        );
        assert_eq!(s.global_var_types.get("data").map(String::as_str), Some("JsValue"));
        assert_eq!(s.global_var_types.get("obj").map(String::as_str), Some("JsObject"));
        assert!(!s.global_var_types.contains_key("n"), "{:?}", s.global_var_types);
        assert!(!s.global_var_types.contains_key("text"), "{:?}", s.global_var_types);
        assert!(!s.global_var_types.contains_key("typed"), "{:?}", s.global_var_types);
    }
}
