use morph_ir::{IRNode, IRStyle, Length};
use std::cell::RefCell;
use std::fmt::Write as _;

thread_local! {
    /// Runtime `#include` lines discovered while translating JS snippets.
    ///
    /// JSX expressions and event handlers are translated at codegen time,
    /// after the IR builder has already gathered headers from module-level
    /// snippets. A runtime type that appears only in a JSX expression (for
    /// example `morph::Date` from `Date.now()`) therefore needs its header
    /// merged into the generated translation unit's include block.
    ///
    /// The collector is thread-local: one emitter runs per thread and each
    /// resets the set before emitting its unit.
    static SNIPPET_INCLUDES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Build-time `import.meta.env` constants for JSX/handler snippets.
    static SNIPPET_ENV: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    /// Per-app identity for `morphStorage` lowering in JSX/handler snippets.
    static SNIPPET_APP_ID: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Install the app's build-time env for subsequent snippet translations.
pub(crate) fn set_snippet_env(env: &std::collections::HashMap<String, String>) {
    SNIPPET_ENV.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.clear();
        let mut pairs: Vec<(String, String)> =
            env.iter().map(|(key, value)| (key.clone(), value.clone())).collect();
        pairs.sort();
        slot.extend(pairs);
    });
}

fn snippet_env() -> std::collections::HashMap<String, String> {
    SNIPPET_ENV.with(|slot| slot.borrow().iter().cloned().collect())
}

/// Install the app identity used by `morphStorage` in snippets.
pub(crate) fn set_snippet_app_id(app_id: &str) {
    SNIPPET_APP_ID.with(|slot| *slot.borrow_mut() = app_id.to_string());
}

fn snippet_app_id() -> String {
    SNIPPET_APP_ID.with(|slot| {
        let app_id = slot.borrow();
        if app_id.is_empty() {
            "app".to_string()
        } else {
            app_id.clone()
        }
    })
}

/// Start a fresh snippet-include collection for one emitted translation unit.
pub(crate) fn reset_snippet_includes() {
    SNIPPET_INCLUDES.with(|includes| includes.borrow_mut().clear());
}

/// Record the leading `#include` lines of a translated snippet.
fn record_snippet_includes(includes: &str) {
    if includes.trim().is_empty() {
        return;
    }
    SNIPPET_INCLUDES.with(|collected| {
        let mut collected = collected.borrow_mut();
        for line in includes.lines() {
            let Some(header) = line.trim().strip_prefix("#include") else {
                continue;
            };
            let header = header.trim();
            if header.is_empty() {
                continue;
            }
            if !collected.iter().any(|existing| existing == header) {
                collected.push(header.to_string());
            }
        }
    });
}

/// Take the snippet includes collected since the last reset.
pub(crate) fn take_snippet_includes() -> Vec<String> {
    SNIPPET_INCLUDES.with(|includes| std::mem::take(&mut *includes.borrow_mut()))
}

/// Translate a snippet, recording the runtime headers its C++ needs.
pub(crate) fn translate_snippet(
    source: &str,
    filename: &str,
    options: morpher::TranslateOptions,
) -> Option<morpher::SnippetOutput> {
    let out = morpher::translate_snippet(source, filename, options).ok()?;
    record_snippet_includes(&out.includes);
    Some(out)
}

/// Translate an event handler target to a C++ handler body.
///
/// The IR stores the JS target (an arrow, a block, or a handler
/// identifier). Morpher lowers arrows anywhere in the body — including
/// callback arguments like `setCount(c => c + 1)` — while the textual
/// path cannot. Window placeholders lower through the same pass because
/// their `__morph_current_window(…)` calls are valid ambient expressions.
/// Nonzero indent avoids `static` locals: handlers run per event.
fn translate_handler_target(
    body: &str,
    state_map: &std::collections::HashMap<String, String>,
    state_types: &std::collections::HashMap<String, String>,
    shadowed: &[String],
    rest_functions: &std::collections::HashMap<String, usize>,
    rest_constructors: &std::collections::HashMap<String, usize>,
    enums: &std::collections::HashMap<String, morph_parser::MxEnum>,
    classes: &std::collections::HashSet<String>,
    class_accessors: &std::collections::HashMap<
        String,
        std::collections::HashMap<String, morpher::AccessorFlags>,
    >,
    namespace_aliases: &std::collections::HashMap<String, String>,
) -> Option<String> {
    // Unwrap the arrow and braced block to bare statements first:
    // morpher translates `{ ... }` / `() => ...` into a never-invoked
    // lambda value instead of splicing statements into the handler body.
    let mut body = body.trim();
    if let Some(idx) = body.find("=>") {
        body = body[idx + 2..].trim();
    }
    let body = body.strip_prefix('{').and_then(|b| b.strip_suffix('}')).map_or(body, str::trim);
    if body.is_empty() {
        return None;
    }
    let options = morpher::TranslateOptions {
        indent: 1,
        state_vars: state_map
            .iter()
            .filter(|(k, _)| !shadowed.contains(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        state_types: state_types
            .iter()
            .filter(|(k, _)| !shadowed.contains(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        classes: rest_class_metadata(
            rest_functions,
            rest_constructors,
            enums,
            classes,
            class_accessors,
        ),
        namespace_aliases: namespace_aliases.clone(),
        env: snippet_env(),
        app_id: snippet_app_id(),
        ..Default::default()
    };
    translate_snippet(body, "snippet.ts", options)
        .map(|out| out.body.trim().to_string())
        .filter(|b| !b.is_empty())
}

/// Callable metadata for a handler snippet. Handler translation runs after
/// the IR builder, so rest shapes travel on the event itself.
fn rest_class_metadata(
    rest_functions: &std::collections::HashMap<String, usize>,
    rest_constructors: &std::collections::HashMap<String, usize>,
    enums: &std::collections::HashMap<String, morph_parser::MxEnum>,
    classes: &std::collections::HashSet<String>,
    class_accessors: &std::collections::HashMap<
        String,
        std::collections::HashMap<String, morpher::AccessorFlags>,
    >,
) -> morpher::ClassMetadata {
    let signature = |fixed: &usize| morpher::CallableSignature { fixed: *fixed, rest: true };
    morpher::ClassMetadata {
        functions: rest_functions
            .iter()
            .map(|(name, fixed)| (name.clone(), signature(fixed)))
            .collect(),
        constructors: rest_constructors
            .iter()
            .map(|(name, fixed)| (name.clone(), signature(fixed)))
            .collect(),
        enums: enums.clone(),
        names: classes.clone(),
        accessors: class_accessors.clone(),
        ..Default::default()
    }
}

/// JSX text/expr effects: morpher first so JS builtins (String/Number/
/// Boolean conversions, array/object methods, Math/JSON, number
/// formatting) lower exactly like component bodies; the textual
/// substitution stays the fallback for shapes the snippet parser cannot
/// represent (already-lowered C++, row aliases, etc.).
fn translate_text_expr<S: std::hash::BuildHasher, T: std::hash::BuildHasher>(
    js: &str,
    state_map: &std::collections::HashMap<String, String, S>,
    state_types: &std::collections::HashMap<String, String, T>,
    enums: &std::collections::HashMap<String, morph_parser::MxEnum>,
    classes_names: &std::collections::HashSet<String>,
    class_accessors: &std::collections::HashMap<
        String,
        std::collections::HashMap<String, morpher::AccessorFlags>,
    >,
    rest_functions: &std::collections::HashMap<String, usize>,
    rest_constructors: &std::collections::HashMap<String, usize>,
    namespace_aliases: &std::collections::HashMap<String, String>,
) -> String {
    let classes = rest_class_metadata(
        rest_functions,
        rest_constructors,
        enums,
        classes_names,
        class_accessors,
    );
    let options = morpher::TranslateOptions {
        indent: 1,
        state_vars: state_map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        state_types: state_types.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        classes,
        namespace_aliases: namespace_aliases.clone(),
        env: snippet_env(),
        app_id: snippet_app_id(),
        ..Default::default()
    };
    if let Some(out) = translate_snippet(js, "snippet.ts", options) {
        let body = out.body.trim().trim_end_matches(';').trim().to_string();
        if !body.is_empty() {
            // Same conventions the textual path applies: list-item aliases
            // (`__it.name` → `__it["name"]`) and event-object fields.
            let body = normalize_item_access(&body);
            return normalize_value_access(&body);
        }
    }
    translate_js(js, state_map)
}

/// Keyword → C++ enum literal for style/node-type emission. Mirrors the
/// `parse*` functions in `runtime/cpp/style/css_enums.h` exactly
/// (case-sensitive, unknown → default).
/// `None` = default/unknown → skip emission (the field default matches).
pub(crate) fn style_enum_literal(prop: &str, value: &str) -> Option<&'static str> {
    match (prop, value) {
        ("display", "block") => Some("CSS::Display::Block"),
        ("display", "flex") => Some("CSS::Display::Flex"),
        ("display", "grid") => Some("CSS::Display::Grid"),
        ("display", "inline-grid") => Some("CSS::Display::Grid"),
        ("display", "none") => Some("CSS::Display::None"),
        ("display", "inline") => Some("CSS::Display::Inline"),
        ("display", "inline-block") => Some("CSS::Display::InlineBlock"),
        ("position", "static") => Some("CSS::Position::Static"),
        ("position", "absolute") => Some("CSS::Position::Absolute"),
        ("position", "relative") => Some("CSS::Position::Relative"),
        ("position", "fixed") => Some("CSS::Position::Fixed"),
        ("position", "sticky") => Some("CSS::Position::Sticky"),
        ("textAlign", "left") => Some("CSS::TextAlign::Left"),
        ("textAlign", "center") => Some("CSS::TextAlign::Center"),
        ("textAlign", "right") => Some("CSS::TextAlign::Right"),
        ("textAlign", "justify") => Some("CSS::TextAlign::Justify"),
        ("listStyleType", "disc") => Some("CSS::ListStyleType::Disc"),
        ("listStyleType", "circle") => Some("CSS::ListStyleType::Circle"),
        ("listStyleType", "square") => Some("CSS::ListStyleType::Square"),
        ("listStyleType", "decimal") => Some("CSS::ListStyleType::Decimal"),
        ("listStyleType", "lower-alpha") => Some("CSS::ListStyleType::LowerAlpha"),
        ("listStyleType", "upper-alpha") => Some("CSS::ListStyleType::UpperAlpha"),
        ("listStyleType", "lower-roman") => Some("CSS::ListStyleType::LowerRoman"),
        ("listStyleType", "upper-roman") => Some("CSS::ListStyleType::UpperRoman"),
        ("listStyleType", "none") => Some("CSS::ListStyleType::None"),
        ("listStylePosition", "outside") => Some("CSS::ListStylePosition::Outside"),
        ("listStylePosition", "inside") => Some("CSS::ListStylePosition::Inside"),
        ("fontWeight", "normal") => Some("CSS::FontWeight::Normal"),
        ("fontWeight", "bold")
        | ("fontWeight", "600")
        | ("fontWeight", "700")
        | ("fontWeight", "800")
        | ("fontWeight", "900") => Some("CSS::FontWeight::Bold"),
        ("flexDirection", "row") => Some("CSS::FlexDirection::Row"),
        ("flexDirection", "column") => Some("CSS::FlexDirection::Column"),
        ("flexDirection", "row-reverse") => Some("CSS::FlexDirection::RowReverse"),
        ("flexDirection", "column-reverse") => Some("CSS::FlexDirection::ColumnReverse"),
        ("justifyContent", "center") => Some("CSS::JustifyContent::Center"),
        ("justifyContent", "flex-end") => Some("CSS::JustifyContent::FlexEnd"),
        ("justifyContent", "space-between") => Some("CSS::JustifyContent::SpaceBetween"),
        ("justifyContent", "space-around") => Some("CSS::JustifyContent::SpaceAround"),
        ("justifyContent", "flex-start") => Some("CSS::JustifyContent::FlexStart"),
        // Grid content/items/self tables (hyphenated props keep flex
        // mappings untouched; display:grid selects these at emit time).
        ("justify-content", "start") | ("justify-content", "left") => {
            Some("CSS::JustifyContent::Start")
        }
        ("justify-content", "end") | ("justify-content", "right") => {
            Some("CSS::JustifyContent::End")
        }
        ("justify-content", "center") => Some("CSS::JustifyContent::Center"),
        ("justify-content", "stretch") | ("justify-content", "normal") => {
            Some("CSS::JustifyContent::Stretch")
        }
        ("justify-content", "space-between") => Some("CSS::JustifyContent::SpaceBetween"),
        ("justify-content", "space-around") => Some("CSS::JustifyContent::SpaceAround"),
        ("justify-content", "space-evenly") => Some("CSS::JustifyContent::SpaceEvenly"),
        ("justify-content", "flex-start") => Some("CSS::JustifyContent::FlexStart"),
        ("justify-content", "flex-end") => Some("CSS::JustifyContent::FlexEnd"),
        ("align-content", "start") | ("align-content", "left") => Some("CSS::AlignContent::Start"),
        ("align-content", "end") | ("align-content", "right") => Some("CSS::AlignContent::End"),
        ("align-content", "center") => Some("CSS::AlignContent::Center"),
        ("align-content", "stretch") | ("align-content", "normal") => {
            Some("CSS::AlignContent::Stretch")
        }
        ("align-content", "space-between") => Some("CSS::AlignContent::SpaceBetween"),
        ("align-content", "space-around") => Some("CSS::AlignContent::SpaceAround"),
        ("align-content", "space-evenly") => Some("CSS::AlignContent::SpaceEvenly"),
        ("align-content", "flex-start") => Some("CSS::AlignContent::Start"),
        ("align-content", "flex-end") => Some("CSS::AlignContent::End"),
        ("justify-items", "start")
        | ("justify-items", "left")
        | ("justify-items", "self-start") => Some("CSS::JustifyContent::Start"),
        ("justify-items", "end") | ("justify-items", "right") | ("justify-items", "self-end") => {
            Some("CSS::JustifyContent::End")
        }
        ("justify-items", "center") => Some("CSS::JustifyContent::Center"),
        ("justify-items", "stretch")
        | ("justify-items", "normal")
        | ("justify-items", "baseline")
        | ("justify-items", "first baseline")
        | ("justify-items", "last baseline") => Some("CSS::JustifyContent::Stretch"),
        ("justify-items", "flex-start") => Some("CSS::JustifyContent::FlexStart"),
        ("justify-items", "flex-end") => Some("CSS::JustifyContent::FlexEnd"),
        ("align-items", "start")
        | ("align-items", "self-start")
        | ("align-items", "flex-start") => Some("CSS::AlignItems::FlexStart"),
        ("align-items", "end") | ("align-items", "self-end") | ("align-items", "flex-end") => {
            Some("CSS::AlignItems::FlexEnd")
        }
        ("align-items", "center") => Some("CSS::AlignItems::Center"),
        ("align-items", "stretch")
        | ("align-items", "normal")
        | ("align-items", "baseline")
        | ("align-items", "first baseline")
        | ("align-items", "last baseline") => Some("CSS::AlignItems::Stretch"),
        ("justify-self", "auto") => Some("CSS::JustifySelf::Auto"),
        ("justify-self", "start") | ("justify-self", "left") => Some("CSS::JustifySelf::Start"),
        ("justify-self", "end") | ("justify-self", "right") => Some("CSS::JustifySelf::End"),
        ("justify-self", "center") => Some("CSS::JustifySelf::Center"),
        ("justify-self", "stretch") | ("justify-self", "normal") => {
            Some("CSS::JustifySelf::Stretch")
        }
        ("align-self", "auto") => Some("CSS::AlignSelf::Auto"),
        ("align-self", "start") | ("align-self", "self-start") => Some("CSS::AlignSelf::FlexStart"),
        ("align-self", "end") | ("align-self", "self-end") => Some("CSS::AlignSelf::FlexEnd"),
        ("align-self", "center") => Some("CSS::AlignSelf::Center"),
        ("align-self", "stretch")
        | ("align-self", "normal")
        | ("align-self", "baseline")
        | ("align-self", "first baseline")
        | ("align-self", "last baseline") => Some("CSS::AlignSelf::Stretch"),
        ("align-self", "flex-start") => Some("CSS::AlignSelf::FlexStart"),
        ("align-self", "flex-end") => Some("CSS::AlignSelf::FlexEnd"),
        ("grid-auto-flow", "row") => Some("CSS::GridAutoFlow::Row"),
        ("grid-auto-flow", "column") => Some("CSS::GridAutoFlow::Column"),
        ("grid-auto-flow", "row dense") | ("grid-auto-flow", "dense") => {
            Some("CSS::GridAutoFlow::RowDense")
        }
        ("grid-auto-flow", "column dense") => Some("CSS::GridAutoFlow::ColumnDense"),
        ("alignItems", "center") => Some("CSS::AlignItems::Center"),
        ("alignItems", "flex-end") => Some("CSS::AlignItems::FlexEnd"),
        ("alignItems", "stretch") => Some("CSS::AlignItems::Stretch"),
        ("alignItems", "flex-start") => Some("CSS::AlignItems::FlexStart"),
        ("alignSelf", "auto") => Some("CSS::AlignSelf::Auto"),
        ("alignSelf", "flex-start") => Some("CSS::AlignSelf::FlexStart"),
        ("alignSelf", "flex-end") => Some("CSS::AlignSelf::FlexEnd"),
        ("alignSelf", "center") => Some("CSS::AlignSelf::Center"),
        ("alignSelf", "stretch") => Some("CSS::AlignSelf::Stretch"),
        ("alignSelf", "baseline")
        | ("alignSelf", "first baseline")
        | ("alignSelf", "last baseline") => Some("CSS::AlignSelf::Baseline"),
        ("alignSelf", "start") | ("alignSelf", "self-start") => Some("CSS::AlignSelf::FlexStart"),
        ("alignSelf", "end") | ("alignSelf", "self-end") => Some("CSS::AlignSelf::FlexEnd"),
        ("flexWrap", "nowrap") => Some("CSS::FlexWrap::Nowrap"),
        ("flexWrap", "wrap") => Some("CSS::FlexWrap::Wrap"),
        ("flexWrap", "wrap-reverse") => Some("CSS::FlexWrap::WrapReverse"),
        ("cursor", "default") => Some("CSS::Cursor::Default"),
        ("cursor", "default") => Some("CSS::Cursor::Default"),
        ("cursor", "pointer") => Some("CSS::Cursor::Pointer"),
        ("cursor", "text") => Some("CSS::Cursor::Text"),
        ("borderStyle", "none") => Some("CSS::BorderStyle::None"),
        ("borderStyle", "solid") => Some("CSS::BorderStyle::Solid"),
        ("borderStyle", "dotted") => Some("CSS::BorderStyle::Dotted"),
        ("borderStyle", "dashed") => Some("CSS::BorderStyle::Dashed"),
        ("borderStyle", "double") => Some("CSS::BorderStyle::Double"),
        ("borderStyle", "groove") => Some("CSS::BorderStyle::Groove"),
        ("borderStyle", "ridge") => Some("CSS::BorderStyle::Ridge"),
        ("borderStyle", "inset") => Some("CSS::BorderStyle::Inset"),
        ("borderStyle", "outset") => Some("CSS::BorderStyle::Outset"),
        ("overflow", "visible") => Some("CSS::Overflow::Visible"),
        ("overflow", "hidden") => Some("CSS::Overflow::Hidden"),
        ("overflow", "clip") => Some("CSS::Overflow::Clip"),
        ("overflow", "scroll") => Some("CSS::Overflow::Scroll"),
        ("overflow", "auto") => Some("CSS::Overflow::Auto"),
        ("boxSizing", "content-box") => Some("CSS::BoxSizing::ContentBox"),
        ("boxSizing", "border-box") => Some("CSS::BoxSizing::BorderBox"),
        _ => None,
    }
}

/// Keyword property → C++ enum literal for dynamic style effects.
/// Converted properties map here with their behavioral fallback
/// (unknown values behave as the fallback everywhere); the rest fall
/// through to raw strings until their batch lands.
fn keyword_literal(field: &str, value: &str) -> Option<&'static str> {
    let (prop, fallback) = match field {
        "display" => ("display", "CSS::Display::Block"),
        "position" => ("position", "CSS::Position::Static"),
        "textAlign" => ("textAlign", "CSS::TextAlign::Left"),
        "listStyleType" => ("listStyleType", "CSS::ListStyleType::Unset"),
        "listStylePosition" => ("listStylePosition", "CSS::ListStylePosition::Unset"),
        "fontWeight" => ("fontWeight", "CSS::FontWeight::Normal"),
        // Garbage flex-direction takes the column path (only "row" sets isRow).
        "flexDirection" => ("flexDirection", "CSS::FlexDirection::Column"),
        "justifyContent" => ("justifyContent", "CSS::JustifyContent::FlexStart"),
        "gridAutoFlow" => ("grid-auto-flow", "CSS::GridAutoFlow::Row"),
        "alignContent" => ("align-content", "CSS::AlignContent::Start"),
        "justifyItems" => ("justify-items", "CSS::JustifyContent::Stretch"),
        "justifySelf" => ("justify-self", "CSS::JustifySelf::Auto"),
        // Garbage align-items takes the else-branches, like flex-start.
        "alignItems" => ("alignItems", "CSS::AlignItems::FlexStart"),
        // Garbage align-self is dropped like a browser (computes to auto).
        "alignSelf" => ("alignSelf", "CSS::AlignSelf::Auto"),
        "flexWrap" => ("flexWrap", "CSS::FlexWrap::Nowrap"),
        "cursor" => ("cursor", "CSS::Cursor::Default"),
        "borderStyle" => ("borderStyle", "CSS::BorderStyle::None"),
        "borderTopStyle" => ("borderStyle", "CSS::BorderStyle::None"),
        "borderRightStyle" => ("borderStyle", "CSS::BorderStyle::None"),
        "borderBottomStyle" => ("borderStyle", "CSS::BorderStyle::None"),
        "borderLeftStyle" => ("borderStyle", "CSS::BorderStyle::None"),
        "overflow" | "overflow-x" | "overflow-y" => ("overflow", "CSS::Overflow::Visible"),
        "boxSizing" => ("boxSizing", "CSS::BoxSizing::ContentBox"),
        _ => return None,
    };
    Some(style_enum_literal(prop, value).unwrap_or(fallback))
}

/// Node type → C++ enum literal. Total (unknown tags → `Custom`),
/// mirroring `parseNodeType` in `runtime/cpp/style/css_enums.h`.
pub(crate) fn node_type_literal(node_type: &str) -> &'static str {
    match node_type {
        "button" => "NodeType::Button",
        "input" => "NodeType::Input",
        "textarea" => "NodeType::Input",
        "select" => "NodeType::Select",
        "li" => "NodeType::ListItem",
        "br" => "NodeType::LineBreak",
        "img" => "NodeType::Img",
        "svg" => "NodeType::Svg",
        "__text__" => "NodeType::Text",
        "__expr__" => "NodeType::Expr",
        "__conditional__" => "NodeType::Conditional",
        "__list__" => "NodeType::List",
        "__fragment__" => "NodeType::Fragment",
        "__layout_slot__" => "NodeType::Fragment",
        "div" => "NodeType::Div",
        _ => "NodeType::Custom",
    }
}

fn svg_paint_expr(paint: &morph_svg::SvgPaint) -> String {
    match paint {
        morph_svg::SvgPaint::None => "SvgPaint::none()".to_string(),
        morph_svg::SvgPaint::Color { r, g, b, a } => format!(
            "SvgPaint::color({}, {}, {}, {})",
            fmt_precise(*r),
            fmt_precise(*g),
            fmt_precise(*b),
            fmt_precise(*a)
        ),
        morph_svg::SvgPaint::CurrentColor => "SvgPaint::currentColor()".to_string(),
        morph_svg::SvgPaint::Gradient { index } => format!("SvgPaint::gradient({index})"),
        morph_svg::SvgPaint::Pattern { index } => format!("SvgPaint::pattern({index})"),
        morph_svg::SvgPaint::Image { index } => format!("SvgPaint::image({index})"),
    }
}

fn cpp_string_literal(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\{:03o}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn svg_cmds_expr(path: &[morph_svg::PathCmd]) -> String {
    let cmds: Vec<String> = path
        .iter()
        .map(|cmd| match cmd {
            morph_svg::PathCmd::M(x, y) => {
                format!("SvgCmd::move({}, {})", fmt_precise(*x), fmt_precise(*y))
            }
            morph_svg::PathCmd::L(x, y) => {
                format!("SvgCmd::line({}, {})", fmt_precise(*x), fmt_precise(*y))
            }
            morph_svg::PathCmd::C(x1, y1, x2, y2, x, y) => format!(
                "SvgCmd::cubic({}, {}, {}, {}, {}, {})",
                fmt_precise(*x1),
                fmt_precise(*y1),
                fmt_precise(*x2),
                fmt_precise(*y2),
                fmt_precise(*x),
                fmt_precise(*y)
            ),
            morph_svg::PathCmd::Z => "SvgCmd::close()".to_string(),
        })
        .collect();
    format!("{{{}}}", cmds.join(", "))
}

fn emit_svg_shape_fields(
    var: &str,
    shape: &morph_svg::SvgShape,
    indent: &str,
    lines: &mut Vec<String>,
    with_chain: bool,
) {
    lines.push(format!("{indent}{var}.path = {};", svg_cmds_expr(&shape.path)));
    lines.push(format!("{indent}{var}.fill = {};", svg_paint_expr(&shape.fill)));
    lines.push(format!("{indent}{var}.fillOpacity = {};", fmt_precise(shape.fill_opacity)));
    if shape.fill_rule == morph_svg::FillRule::EvenOdd {
        lines.push(format!("{indent}{var}.evenOdd = true;"));
    }
    lines.push(format!("{indent}{var}.stroke = {};", svg_paint_expr(&shape.stroke)));
    lines.push(format!("{indent}{var}.strokeOpacity = {};", fmt_precise(shape.stroke_opacity)));
    lines.push(format!("{indent}{var}.strokeWidth = {};", fmt_precise(shape.stroke_width)));
    lines.push(format!("{indent}{var}.opacity = {};", fmt_precise(shape.opacity)));
    lines.push(format!(
        "{indent}{var}.strokeLineCap = SvgLineCap::{};",
        match shape.stroke_linecap {
            morph_svg::LineCap::Butt => "Butt",
            morph_svg::LineCap::Round => "Round",
            morph_svg::LineCap::Square => "Square",
        }
    ));
    lines.push(format!(
        "{indent}{var}.strokeLineJoin = SvgLineJoin::{};",
        match shape.stroke_linejoin {
            morph_svg::LineJoin::Miter => "Miter",
            morph_svg::LineJoin::Round => "Round",
            morph_svg::LineJoin::Bevel => "Bevel",
        }
    ));
    lines.push(format!(
        "{indent}{var}.strokeMiterLimit = {};",
        fmt_precise(shape.stroke_miterlimit)
    ));
    if !shape.stroke_dasharray.is_empty() {
        let vals: Vec<String> = shape.stroke_dasharray.iter().map(|v| fmt_precise(*v)).collect();
        lines.push(format!("{indent}{var}.strokeDashArray = {{{}}};", vals.join(", ")));
    }
    if shape.stroke_dashoffset != 0.0 {
        lines.push(format!(
            "{indent}{var}.strokeDashOffset = {};",
            fmt_precise(shape.stroke_dashoffset)
        ));
    }
    if !shape.clips.is_empty() {
        let vals: Vec<String> = shape.clips.iter().map(|v| v.to_string()).collect();
        lines.push(format!("{indent}{var}.clips = {{{}}};", vals.join(", ")));
    }
    if !shape.masks.is_empty() {
        let vals: Vec<String> = shape.masks.iter().map(|v| v.to_string()).collect();
        lines.push(format!("{indent}{var}.masks = {{{}}};", vals.join(", ")));
    }
    if let Some(t) = &shape.text {
        lines.push(format!("{indent}{var}.hasText = true;"));
        lines.push(format!("{indent}{var}.text.content = {};", cpp_string_literal(&t.content)));
        for (i, v) in t.matrix.iter().enumerate() {
            lines.push(format!("{indent}{var}.text.matrix[{i}] = {};", fmt_precise(*v)));
        }
        lines.push(format!("{indent}{var}.text.fontSize = {};", fmt_precise(t.font_size)));
        if t.font_weight_bold {
            lines.push(format!("{indent}{var}.text.bold = true;"));
        }
        if !t.font_family.is_empty() {
            lines.push(format!(
                "{indent}{var}.text.fontFamily = {};",
                cpp_string_literal(&t.font_family)
            ));
        }
        lines.push(format!(
            "{indent}{var}.text.anchor = SvgText::{};",
            match t.anchor {
                morph_svg::TextAnchor::Start => "Start",
                morph_svg::TextAnchor::Middle => "Middle",
                morph_svg::TextAnchor::End => "End",
            }
        ));
        if let Some(tl) = t.text_length {
            lines.push(format!("{indent}{var}.text.hasTextLength = true;"));
            lines.push(format!("{indent}{var}.text.textLength = {};", fmt_precise(tl)));
        }
        if t.length_adjust == morph_svg::LengthAdjust::SpacingAndGlyphs {
            lines.push(format!("{indent}{var}.text.adjustGlyphs = true;"));
        }
    }
    if with_chain {
        for e in &shape.chain {
            lines.push(format!("{indent}{{"));
            lines.push(format!("{indent}    SvgChainEntry e;"));
            lines.push(format!("{indent}    e.element = {};", e.element));
            for (i, v) in e.own_matrix.iter().enumerate() {
                lines.push(format!("{indent}    e.ownMatrix[{i}] = {};", fmt_precise(*v)));
            }
            for (i, v) in e.plain_matrix.iter().enumerate() {
                lines.push(format!("{indent}    e.plainMatrix[{i}] = {};", fmt_precise(*v)));
            }
            if !e.transform_css.is_empty() {
                lines.push(format!(
                    "{indent}    e.transformCss = {};",
                    cpp_string_literal(&e.transform_css)
                ));
            }
            for (i, v) in e.entry_matrix.iter().enumerate() {
                lines.push(format!("{indent}    e.entryMatrix[{i}] = {};", fmt_precise(*v)));
            }
            lines.push(format!(
                "{indent}    e.origin[0] = {}; e.origin[1] = {};",
                fmt_precise(e.origin[0]),
                fmt_precise(e.origin[1])
            ));
            lines.push(format!(
                "{indent}    e.refSize[0] = {}; e.refSize[1] = {};",
                fmt_precise(e.ref_size[0]),
                fmt_precise(e.ref_size[1])
            ));
            lines.push(format!("{indent}    e.staticOpacity = {};", fmt_precise(e.static_opacity)));
            if e.has_fill {
                lines.push(format!("{indent}    e.hasFill = true;"));
            }
            if e.has_stroke {
                lines.push(format!("{indent}    e.hasStroke = true;"));
            }
            if e.has_fill_opacity {
                lines.push(format!("{indent}    e.hasFillOpacity = true;"));
            }
            if e.has_stroke_opacity {
                lines.push(format!("{indent}    e.hasStrokeOpacity = true;"));
            }
            if e.is_root {
                lines.push(format!("{indent}    e.isRoot = true;"));
            }
            lines.push(format!("{indent}    {var}.chain.push_back(e);"));
            lines.push(format!("{indent}}}"));
        }
    }
}

fn svg_easing_index(s: &str) -> u8 {
    match s {
        "linear" => 0,
        "ease-in" => 1,
        "ease-out" => 2,
        _ => 3,
    }
}

fn svg_direction_index(s: &str) -> u8 {
    match s {
        "reverse" => 1,
        "alternate" => 2,
        "alternate-reverse" => 3,
        _ => 0,
    }
}

fn svg_fill_mode_index(s: &str) -> u8 {
    match s {
        "forwards" => 1,
        "backwards" => 2,
        "both" => 3,
        _ => 0,
    }
}

fn emit_svg_state_style(target: &str, st: &morph_svg::SvgStateStyle, lines: &mut Vec<String>) {
    if let Some(p) = &st.fill {
        lines.push(format!("{target}.hasFill = true;"));
        lines.push(format!("{target}.fill = {};", svg_paint_expr(p)));
    }
    if let Some(p) = &st.stroke {
        lines.push(format!("{target}.hasStroke = true;"));
        lines.push(format!("{target}.stroke = {};", svg_paint_expr(p)));
    }
    if let Some(v) = st.fill_opacity {
        lines.push(format!("{target}.hasFillOpacity = true;"));
        lines.push(format!("{target}.fillOpacity = {};", fmt_precise(v)));
    }
    if let Some(v) = st.stroke_opacity {
        lines.push(format!("{target}.hasStrokeOpacity = true;"));
        lines.push(format!("{target}.strokeOpacity = {};", fmt_precise(v)));
    }
    if let Some(v) = st.opacity {
        lines.push(format!("{target}.hasOpacity = true;"));
        lines.push(format!("{target}.opacity = {};", fmt_precise(v)));
    }
    if let Some(css) = &st.transform_css {
        lines.push(format!("{target}.hasTransform = true;"));
        lines.push(format!("{target}.transformCss = {};", cpp_string_literal(css)));
    }
}

/// Emit the canonical SVG scene setup for a `SvgNode` right after its
/// construction. Shapes are normalized `M/L/C/Z` paths with folded transforms
/// and resolved paints; the runtime rasterizes and caches them per size/color.
fn emit_svg_scene(
    node_id: &str,
    scene: &morph_svg::SvgScene,
    indent: &str,
    lines: &mut Vec<String>,
) {
    if let Some([vx, vy, vw, vh]) = scene.view_box {
        lines.push(format!(
            "{indent}{node_id}->setViewBox({}, {}, {}, {});",
            fmt_precise(vx),
            fmt_precise(vy),
            fmt_precise(vw),
            fmt_precise(vh)
        ));
    }
    lines.push(format!(
        "{indent}{node_id}->setPreserveAspectRatio({}, {});",
        scene.preserve_aspect_ratio.align.index(),
        if scene.preserve_aspect_ratio.slice { "true" } else { "false" }
    ));
    if scene.image_context {
        // SVG-as-image context: sealed from host-page inheritance and
        // interaction (see SvgNode::imageContext). Intrinsic size drives
        // replaced-element aspect derivation at layout time.
        lines.push(format!("{indent}{node_id}->imageContext = true;"));
        if let Some([iw, ih]) = scene.intrinsic_size() {
            lines.push(format!("{indent}{node_id}->intrinsicW = {};", fmt_precise(iw)));
            lines.push(format!("{indent}{node_id}->intrinsicH = {};", fmt_precise(ih)));
        }
    }
    for g in &scene.gradients {
        lines.push(format!("{indent}{{"));
        lines.push(format!("{indent}    SvgGradient g;"));
        match &g.kind {
            morph_svg::SvgGradientKind::Linear { x1, y1, x2, y2 } => {
                lines.push(format!("{indent}    g.kind = SvgGradient::Linear;"));
                lines.push(format!("{indent}    g.x1 = {};", fmt_precise(*x1)));
                lines.push(format!("{indent}    g.y1 = {};", fmt_precise(*y1)));
                lines.push(format!("{indent}    g.x2 = {};", fmt_precise(*x2)));
                lines.push(format!("{indent}    g.y2 = {};", fmt_precise(*y2)));
            }
            morph_svg::SvgGradientKind::Radial { cx, cy, r, fx, fy, fr } => {
                lines.push(format!("{indent}    g.kind = SvgGradient::Radial;"));
                lines.push(format!("{indent}    g.cx = {};", fmt_precise(*cx)));
                lines.push(format!("{indent}    g.cy = {};", fmt_precise(*cy)));
                lines.push(format!("{indent}    g.r = {};", fmt_precise(*r)));
                lines.push(format!("{indent}    g.fx = {};", fmt_precise(*fx)));
                lines.push(format!("{indent}    g.fy = {};", fmt_precise(*fy)));
                lines.push(format!("{indent}    g.fr = {};", fmt_precise(*fr)));
            }
        }
        lines.push(format!(
            "{indent}    g.spread = SvgGradient::{};",
            match g.spread {
                morph_svg::SvgSpread::Pad => "Pad",
                morph_svg::SvgSpread::Reflect => "Reflect",
                morph_svg::SvgSpread::Repeat => "Repeat",
            }
        ));
        for (i, v) in g.matrix.iter().enumerate() {
            lines.push(format!("{indent}    g.matrix[{i}] = {};", fmt_precise(*v)));
        }
        for stop in &g.stops {
            lines.push(format!(
                "{indent}    g.stops.push_back(SvgGradientStop{{{}, {}, {}}});",
                fmt_precise(stop.offset),
                svg_paint_expr(&stop.color),
                fmt_precise(stop.opacity)
            ));
        }
        lines.push(format!("{indent}    {node_id}->gradients.push_back(std::move(g));"));
        lines.push(format!("{indent}}}"));
    }
    for clip in &scene.clips {
        lines.push(format!("{indent}{{"));
        lines.push(format!("{indent}    std::vector<SvgClipShape> clip;"));
        for cs in clip {
            lines.push(format!("{indent}    {{"));
            lines.push(format!("{indent}        SvgClipShape cs;"));
            lines.push(format!("{indent}        cs.path = {};", svg_cmds_expr(&cs.path)));
            if cs.even_odd {
                lines.push(format!("{indent}        cs.evenOdd = true;"));
            }
            lines.push(format!("{indent}        clip.push_back(std::move(cs));"));
            lines.push(format!("{indent}    }}"));
        }
        lines.push(format!("{indent}    {node_id}->clips.push_back(std::move(clip));"));
        lines.push(format!("{indent}}}"));
    }
    for mask in &scene.masks {
        lines.push(format!("{indent}{{"));
        lines.push(format!("{indent}    SvgMask mask;"));
        if !mask.luminance {
            lines.push(format!("{indent}    mask.luminance = false;"));
        }
        lines.push(format!("{indent}    mask.region = {};", svg_cmds_expr(&mask.region)));
        for shape in &mask.shapes {
            lines.push(format!("{indent}    {{"));
            lines.push(format!("{indent}        SvgShape shape;"));
            emit_svg_shape_fields("shape", shape, &format!("{indent}        "), lines, false);
            lines.push(format!("{indent}        mask.shapes.push_back(std::move(shape));"));
            lines.push(format!("{indent}    }}"));
        }
        lines.push(format!("{indent}    {node_id}->masks.push_back(std::move(mask));"));
        lines.push(format!("{indent}}}"));
    }
    for pattern in &scene.patterns {
        lines.push(format!("{indent}{{"));
        lines.push(format!("{indent}    SvgPattern pattern;"));
        lines.push(format!("{indent}    pattern.width = {};", fmt_precise(pattern.width)));
        lines.push(format!("{indent}    pattern.height = {};", fmt_precise(pattern.height)));
        for (i, v) in pattern.matrix.iter().enumerate() {
            lines.push(format!("{indent}    pattern.matrix[{i}] = {};", fmt_precise(*v)));
        }
        for shape in &pattern.shapes {
            lines.push(format!("{indent}    {{"));
            lines.push(format!("{indent}        SvgShape shape;"));
            emit_svg_shape_fields("shape", shape, &format!("{indent}        "), lines, false);
            lines.push(format!("{indent}        pattern.shapes.push_back(std::move(shape));"));
            lines.push(format!("{indent}    }}"));
        }
        lines.push(format!("{indent}    {node_id}->patterns.push_back(std::move(pattern));"));
        lines.push(format!("{indent}}}"));
    }
    for image in &scene.images {
        lines.push(format!("{indent}{{"));
        lines.push(format!("{indent}    SvgImage image;"));
        lines.push(format!("{indent}    image.href = {};", cpp_string_literal(&image.href)));
        lines.push(format!("{indent}    image.width = {};", fmt_precise(image.width)));
        lines.push(format!("{indent}    image.height = {};", fmt_precise(image.height)));
        for (i, v) in image.matrix.iter().enumerate() {
            lines.push(format!("{indent}    image.matrix[{i}] = {};", fmt_precise(*v)));
        }
        lines.push(format!(
            "{indent}    image.preserveAlign = {};",
            image.preserve_aspect_ratio.align.index()
        ));
        if image.preserve_aspect_ratio.slice {
            lines.push(format!("{indent}    image.preserveSlice = true;"));
        }
        lines.push(format!("{indent}    {node_id}->images.push_back(std::move(image));"));
        lines.push(format!("{indent}}}"));
    }
    // Phase-2 runtime metadata is emitted only when some element actually
    // animates/transitions, keeping static scenes byte-identical.
    let needs_runtime = scene.elements.iter().any(|e| {
        !e.animations.is_empty()
            || e.transition_duration > 0.0
            || !e.hover.is_empty()
            || !e.active.is_empty()
    });
    for shape in &scene.shapes {
        lines.push(format!("{indent}{{"));
        lines.push(format!("{indent}    SvgShape shape;"));
        emit_svg_shape_fields("shape", shape, &format!("{indent}    "), lines, needs_runtime);
        lines.push(format!("{indent}    {node_id}->shapes.push_back(shape);"));
        lines.push(format!("{indent}}}"));
    }
    if needs_runtime {
        for el in &scene.elements {
            lines.push(format!("{indent}{{"));
            lines.push(format!("{indent}    SvgElementAnim ea;"));
            if !el.tag.is_empty() {
                lines.push(format!("{indent}    ea.tag = {};", cpp_string_literal(&el.tag)));
            }
            for a in &el.animations {
                lines.push(format!("{indent}    {{"));
                lines.push(format!("{indent}        SvgAnimConfig ac;"));
                lines.push(format!("{indent}        ac.name = {};", cpp_string_literal(&a.name)));
                lines.push(format!("{indent}        ac.duration = {};", fmt_precise(a.duration)));
                lines.push(format!("{indent}        ac.delay = {};", fmt_precise(a.delay)));
                lines.push(format!(
                    "{indent}        ac.iterations = {};",
                    fmt_precise(a.iterations)
                ));
                lines.push(format!("{indent}        ac.easing = {};", svg_easing_index(&a.easing)));
                lines.push(format!(
                    "{indent}        ac.direction = {};",
                    svg_direction_index(&a.direction)
                ));
                lines.push(format!(
                    "{indent}        ac.fillMode = {};",
                    svg_fill_mode_index(&a.fill_mode)
                ));
                if !a.running {
                    lines.push(format!("{indent}        ac.running = false;"));
                }
                lines.push(format!("{indent}        ea.animations.push_back(ac);"));
                lines.push(format!("{indent}    }}"));
            }
            if el.transition_duration > 0.0 {
                lines.push(format!(
                    "{indent}    ea.transitionDuration = {};",
                    fmt_precise(el.transition_duration)
                ));
                lines.push(format!(
                    "{indent}    ea.transitionEasing = {};",
                    svg_easing_index(&el.transition_easing)
                ));
            }
            let mut hover_lines = Vec::new();
            emit_svg_state_style("ea.hover", &el.hover, &mut hover_lines);
            for l in hover_lines {
                lines.push(format!("{indent}{l}"));
            }
            let mut active_lines = Vec::new();
            emit_svg_state_style("ea.active", &el.active, &mut active_lines);
            for l in active_lines {
                lines.push(format!("{indent}{l}"));
            }
            lines.push(format!("{indent}    {node_id}->elements.push_back(std::move(ea));"));
            lines.push(format!("{indent}}}"));
        }
    }
}

/// Capture list for an effect lambda: the node plus the list-factory
/// bindings (`__it` / `__index`) when a translated body references them.
/// Factories declare each binding iff the template body mentions it, so
/// capture and declaration always agree.
fn effect_captures(id: &str, bodies: &[&str]) -> String {
    let mut caps = id.to_string();
    if bodies.iter().any(|b| b.contains("__it")) {
        caps.push_str(", &__it");
    }
    if bodies.iter().any(|b| b.contains("__index")) {
        caps.push_str(", &__index");
    }
    if bodies.iter().any(|b| b.contains("__state")) {
        caps.push_str(", __state");
    }
    caps
}

pub fn fmt(v: f32) -> String {
    if !v.is_finite() {
        return "0.0f".into();
    }
    let s = format!("{v:.1}");
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed.contains('.') {
            format!("{s}f")
        } else {
            format!("{trimmed}.0f")
        }
    } else {
        format!("{s}.0f")
    }
}

/// Transform matrices and origins carry trig/scale math, where `fmt`'s
/// one-decimal rounding collapses `scale(0.96)` to identity and visibly
/// distorts rotations. Emit them at full precision instead.
pub fn fmt_precise(v: f32) -> String {
    if !v.is_finite() {
        return "0.0f".into();
    }
    let mut s = format!("{v:.6}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.push('0');
    }
    format!("{s}f")
}

fn color4(c: &[f32; 4]) -> String {
    format!("{:.4}f, {:.4}f, {:.4}f, {:.4}f", c[0], c[1], c[2], c[3])
}

/// Emit gradient assignments on `access` — a complete accessor prefix such as
/// `node_1->style.bgGradient.` or `node_1->hoverStyle->bgGradient.`
/// (feature: gradient). Field names mirror `BgGradient` in
/// `runtime/cpp/style/features/gradient.h`.
/// Emit assignments for a `Length` into a runtime `CssLength`
/// (`<target>.value` / `<target>.unit`). The unit always rides along:
/// state/class swaps mutate units in place, so a px write over a `%`
/// base must reset it. Unset stays default.
fn emit_length(target: &str, v: Length) -> Vec<String> {
    vec![
        format!("{target}.value = {};", fmt(v.number())),
        format!("{target}.unit = LengthUnit::{};", length_unit_name(v)),
    ]
}

fn length_unit_name(v: Length) -> &'static str {
    match v {
        Length::Px(_) => "Px",
        Length::Pct(_) => "Pct",
        Length::Em(_) => "Em",
        Length::Rem(_) => "Rem",
        Length::Vw(_) => "Vw",
        Length::Vh(_) => "Vh",
        Length::Vmin(_) => "Vmin",
        Length::Vmax(_) => "Vmax",
        Length::Ch(_) => "Ch",
        Length::Ex(_) => "Ex",
    }
}

/// Parse a literal CSS length (static/class-swap path) into (value, unit).
/// Mirrors the IR builder's `parse_length` table, including physical-unit
/// folding to px. Returns None for keywords (`auto`) and garbage.
fn parse_css_length(css_val: &str) -> Option<(f32, &'static str)> {
    let t = css_val.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(num) = t.strip_suffix('%') {
        return num.trim().parse::<f32>().ok().map(|v| (v, "Pct"));
    }
    let low = t.to_ascii_lowercase();
    // Longest suffixes first.
    let table: &[(&str, f32, &'static str)] = &[
        ("vmin", 1.0, "Vmin"),
        ("vmax", 1.0, "Vmax"),
        ("svmin", 1.0, "Vmin"),
        ("svmax", 1.0, "Vmax"),
        ("lvmin", 1.0, "Vmin"),
        ("lvmax", 1.0, "Vmax"),
        ("dvmin", 1.0, "Vmin"),
        ("dvmax", 1.0, "Vmax"),
        ("svh", 1.0, "Vh"),
        ("lvh", 1.0, "Vh"),
        ("dvh", 1.0, "Vh"),
        ("svw", 1.0, "Vw"),
        ("lvw", 1.0, "Vw"),
        ("dvw", 1.0, "Vw"),
        ("rem", 1.0, "Rem"),
        ("vh", 1.0, "Vh"),
        ("vw", 1.0, "Vw"),
        ("em", 1.0, "Em"),
        ("ex", 1.0, "Ex"),
        ("ch", 1.0, "Ch"),
        ("px", 1.0, "Px"),
        ("in", 96.0, "Px"),
        ("cm", 96.0 / 2.54, "Px"),
        ("mm", 96.0 / 25.4, "Px"),
        ("pt", 96.0 / 72.0, "Px"),
        ("pc", 16.0, "Px"),
        ("q", 96.0 / 101.6, "Px"),
    ];
    for &(suffix, scale, unit) in table {
        if let Some(num) = low.strip_suffix(suffix) {
            let num = num.trim();
            if num.is_empty()
                || !(num.ends_with(|c: char| c.is_ascii_digit()) || num.ends_with('.'))
            {
                continue;
            }
            return num.parse::<f32>().ok().map(|v| (v * scale, unit));
        }
    }
    t.parse::<f32>().ok().map(|v| (v, "Px"))
}

/// Emit a literal length assignment pair (`<target>.value` + `.unit`).
fn emit_css_length(target: &str, indent: &str, css_val: &str) -> Vec<String> {
    match parse_css_length(css_val) {
        Some((v, unit)) => vec![
            format!("{indent}        {target}.value = {};", fmt(v)),
            format!("{indent}        {target}.unit = LengthUnit::{unit};"),
        ],
        None => vec![],
    }
}

fn emit_gradient(access: &str, g: &morph_ir::IRGradient) -> Vec<String> {
    use morph_ir::{CenterCoord, GradientAxis, GradientKind, GradientPosition, RadialShape};
    let mut o = Vec::new();
    o.push(format!("{access}enabled = true;"));
    o.push(format!("{access}repeating = {};", if g.repeating { "true" } else { "false" }));
    o.push(format!(
        "{access}kind = {};",
        match g.kind {
            GradientKind::Linear => 0,
            GradientKind::Radial => 1,
            GradientKind::Conic => 2,
        }
    ));
    match g.axis {
        GradientAxis::Bottom => {
            o.push(format!("{access}angleDeg = 180.0f;"));
            o.push(format!("{access}isCorner = false;"));
        }
        GradientAxis::Angle(d) => {
            o.push(format!("{access}angleDeg = {};", fmt(d)));
            o.push(format!("{access}isCorner = false;"));
        }
        GradientAxis::Corner(x, y) => {
            o.push(format!("{access}isCorner = true;"));
            o.push(format!("{access}cornerX = {};", fmt(x)));
            o.push(format!("{access}cornerY = {};", fmt(y)));
        }
    }
    // Center (radial/conic): raw value plus unit flag, resolved at draw.
    let (cx, cx_px) = match g.center.0 {
        CenterCoord::Center => (50.0, false),
        CenterCoord::Percent(p) => (p, false),
        CenterCoord::Px(v) => (v, true),
    };
    let (cy, cy_px) = match g.center.1 {
        CenterCoord::Center => (50.0, false),
        CenterCoord::Percent(p) => (p, false),
        CenterCoord::Px(v) => (v, true),
    };
    o.push(format!("{access}centerX = {};", fmt(cx)));
    o.push(format!("{access}centerY = {};", fmt(cy)));
    o.push(format!("{access}centerXPx = {};", if cx_px { "true" } else { "false" }));
    o.push(format!("{access}centerYPx = {};", if cy_px { "true" } else { "false" }));
    o.push(format!(
        "{access}radialShape = {};",
        match g.radial_shape {
            RadialShape::Circle => 0,
            RadialShape::Ellipse => 1,
        }
    ));
    match g.radial_size {
        morph_ir::RadialSize::ClosestSide => o.push(format!("{access}radialSize = 0;")),
        morph_ir::RadialSize::ClosestCorner => o.push(format!("{access}radialSize = 1;")),
        morph_ir::RadialSize::FarthestSide => o.push(format!("{access}radialSize = 2;")),
        morph_ir::RadialSize::FarthestCorner => o.push(format!("{access}radialSize = 3;")),
        morph_ir::RadialSize::Explicit { x, y } => {
            o.push(format!("{access}radialSize = 4;"));
            o.push(format!("{access}radialExplicit = true;"));
            let (rx, rx_pct) = match x {
                GradientPosition::Percent(p) => (p, true),
                GradientPosition::Px(v) => (v, false),
            };
            let (ry, ry_pct) = match y {
                Some(GradientPosition::Percent(p)) => (p, true),
                Some(GradientPosition::Px(v)) => (v, false),
                None => (rx, rx_pct),
            };
            o.push(format!("{access}radialRX = {};", fmt(rx)));
            o.push(format!("{access}radialRY = {};", fmt(ry)));
            o.push(format!("{access}radialRXPct = {};", if rx_pct { "true" } else { "false" }));
            o.push(format!("{access}radialRYPct = {};", if ry_pct { "true" } else { "false" }));
        }
    }
    if !matches!(g.radial_size, morph_ir::RadialSize::Explicit { .. }) {
        o.push(format!("{access}radialExplicit = false;"));
    }
    o.push(format!("{access}conicFrom = {};", fmt(g.conic_from)));
    o.push(format!("{access}stopCount = {};", g.stops.len()));
    for (i, s) in g.stops.iter().enumerate() {
        o.push(format!("{access}stops[{i}].color[0] = {:.4}f;", s.color[0]));
        o.push(format!("{access}stops[{i}].color[1] = {:.4}f;", s.color[1]));
        o.push(format!("{access}stops[{i}].color[2] = {:.4}f;", s.color[2]));
        o.push(format!("{access}stops[{i}].color[3] = {:.4}f;", s.color[3]));
        match s.position {
            None => {
                o.push(format!("{access}stops[{i}].posIsAuto = true;"));
            }
            Some(GradientPosition::Percent(v)) => {
                o.push(format!("{access}stops[{i}].posValue = {};", fmt(v)));
                o.push(format!("{access}stops[{i}].posIsPx = false;"));
                o.push(format!("{access}stops[{i}].posIsAuto = false;"));
            }
            Some(GradientPosition::Px(v)) => {
                o.push(format!("{access}stops[{i}].posValue = {};", fmt(v)));
                o.push(format!("{access}stops[{i}].posIsPx = true;"));
                o.push(format!("{access}stops[{i}].posIsAuto = false;"));
            }
        }
        o.push(format!("{access}stops[{i}].hint = {};", s.hint.map_or("-1.0f".to_string(), fmt)));
    }
    o
}

/// Emit `box-shadow` layers into a fixed-size struct array. `None` clears
/// (explicit `box-shadow: none`); the caller gates on the shadow feature.
fn emit_box_shadows(access: &str, shadows: &Option<Vec<morph_ir::IRBoxShadow>>) -> Vec<String> {
    use morph_ir::IRBoxShadow;
    let mut o = Vec::new();
    let list: &[IRBoxShadow] = shadows.as_ref().map_or(&[], Vec::as_slice);
    o.push(format!("{access}boxShadowSet = true;"));
    o.push(format!("{access}boxShadowCount = {};", list.len()));
    for (i, s) in list.iter().enumerate() {
        let base = format!("{access}boxShadows[{i}]");
        o.extend(emit_length(&format!("{base}.offsetX"), s.offset_x));
        o.extend(emit_length(&format!("{base}.offsetY"), s.offset_y));
        o.extend(emit_length(&format!("{base}.blur"), s.blur));
        o.extend(emit_length(&format!("{base}.spread"), s.spread));
        o.push(format!("{base}.color[0] = {:.4}f;", s.color[0]));
        o.push(format!("{base}.color[1] = {:.4}f;", s.color[1]));
        o.push(format!("{base}.color[2] = {:.4}f;", s.color[2]));
        o.push(format!("{base}.color[3] = {:.4}f;", s.color[3]));
        o.push(format!("{base}.inset = {};", if s.inset { "true" } else { "false" }));
    }
    o
}

pub(crate) fn translate_js<S: std::hash::BuildHasher>(
    js: &str,
    state_map: &std::collections::HashMap<String, String, S>,
) -> String {
    let mut s = js.trim().to_string();
    if let Some(idx) = s.find("=>") {
        let body = s[idx + 2..].trim();
        let inner = if body.starts_with('{') && body.ends_with('}') {
            body[1..body.len() - 1].trim().to_string()
        } else {
            body.to_string()
        };
        s = inner;
    }
    // Generic state var replacement: one left-to-right pass over whole
    // identifiers (never inside `"..."` / `'...'` literals, so inlined
    // prop text like "shared cart" survives substitution of the `cart`
    // store). Single-pass means substituted text is never re-scanned, so
    // overlapping keys (`loadData` imported + defined) cannot
    // double-qualify and entry order cannot change the result.
    {
        let mut res = String::with_capacity(s.len());
        let mut i = 0;
        let bytes = s.as_bytes();
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                let end = js_skip_string(&s, i);
                res.push_str(&s[i..end]);
                i = end;
                continue;
            }
            if (b as char).is_ascii_alphabetic() || b == b'_' || b == b'$' {
                let mut j = i + 1;
                while j < bytes.len() {
                    let c = bytes[j] as char;
                    if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                        j += 1;
                    } else {
                        break;
                    }
                }
                let word = &s[i..j];
                // `__st_`-prefixed words are already-lowered signals.
                if !word.starts_with("__st") {
                    // Member access (`ctx->tab`) never substitutes: the
                    // object already resolved. `->` cannot occur in valid
                    // JS snippets, so the two-char check is unambiguous
                    // (`a>total` still substitutes — only `->` skips).
                    // A word after `::` is already namespace-qualified
                    // (module prop bindings round-trip through component
                    // text), so substituting it would double-qualify to
                    // `::app::app::::app::app::base`. Require both colons:
                    // `a?b:c` must still substitute `b` and `c`.
                    let is_member = i >= 2 && bytes[i - 1] == b'>' && bytes[i - 2] == b'-';
                    let is_qualified = i >= 2 && bytes[i - 1] == b':' && bytes[i - 2] == b':';
                    if !is_member && !is_qualified {
                        if let Some(to) = state_map.get(word) {
                            res.push_str(to);
                            i = j;
                            continue;
                        }
                    }
                }
                res.push_str(word);
                i = j;
                continue;
            }
            let ch_len = s[i..].chars().next().map_or(1, char::len_utf8);
            res.push_str(&s[i..i + ch_len]);
            i += ch_len;
        }
        s = res;
    }
    s = normalize_value_access(&s);
    s = normalize_item_access(&s);
    s = s.replace("===", "==");
    s = s.replace("!==", "!=");
    let s = translate_dynamic_expr(&s);
    let s = s.trim();
    if s.is_empty() {
        return String::new();
    }
    if s.ends_with(';') || s.ends_with('}') {
        s.to_string()
    } else {
        format!("{s};")
    }
}

/// Normalize event-object member access to subscripting. The handler
/// lambda binds `e` to a JsObject, which exposes fields by subscript
/// only: `e.value`/`e.target`/`e.clientX` → `e["value"]`/`e["target"]`/
/// `e["clientX"]`. Non-`e` `.value` reads lower the same way (JsObject
/// payloads have no `.value` member). String literals pass through
/// untouched, longer members (`valueOf`) and calls (`e.foo(`) never
/// match.
pub(crate) fn normalize_value_access(s: &str) -> String {
    fn is_word(b: u8) -> bool {
        (b as char).is_ascii_alphanumeric() || b == b'_' || b == b'$'
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let end = js_skip_string(s, i);
            out.push_str(&s[i..end]);
            i = end;
            continue;
        }
        // `e.<field>` read (not a call): the lambda event parameter.
        if (i == 0 || !is_word(bytes[i - 1]))
            && s[i..].starts_with("e.")
            && i + 2 < bytes.len()
            && (bytes[i + 2] as char).is_ascii_alphabetic()
        {
            let mut j = i + 2;
            while j < bytes.len() && is_word(bytes[j]) {
                j += 1;
            }
            let is_call = j < bytes.len() && bytes[j] == b'(';
            if !is_call {
                out.push_str("e[\"");
                out.push_str(&s[i + 2..j]);
                out.push_str("\"]");
                i = j;
                continue;
            }
        }
        if s[i..].starts_with(".value") {
            let after = i + 6;
            if after >= bytes.len() || !is_word(bytes[after]) {
                out.push_str("[\"value\"]");
                i = after;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Normalize list-item member access to subscripting: `__it.name` →
/// `__it["name"]`, chained (`__it.user.name` → `__it["user"]["name"]`).
/// The factory binds `__it` to a JsValue, which has no dotted members
/// (the `__it` name is reserved for list factories). Bare `__it` and
/// existing `__it[...]` forms pass through untouched.
pub(crate) fn normalize_item_access(s: &str) -> String {
    fn is_word(b: u8) -> bool {
        (b as char).is_ascii_alphanumeric() || b == b'_' || b == b'$'
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        let prev_ok = i == 0 || !is_word(bytes[i - 1]);
        if prev_ok && s[i..].starts_with("__it.") {
            let mut j = i + 5;
            let mut seg_start = j;
            let mut emitted = false;
            out.push_str("__it");
            loop {
                while j < bytes.len() && is_word(bytes[j]) {
                    j += 1;
                }
                if j == seg_start {
                    break;
                }
                out.push_str("[\"");
                out.push_str(&s[seg_start..j]);
                out.push_str("\"]");
                emitted = true;
                if j < bytes.len()
                    && bytes[j] == b'.'
                    && j + 1 < bytes.len()
                    && is_word(bytes[j + 1])
                {
                    j += 1;
                    seg_start = j;
                    continue;
                }
                break;
            }
            if emitted {
                i = j;
                continue;
            }
            out.truncate(out.len() - "__it".len());
        }
        // ASCII fast path; multibyte chars fall through whole.
        if bytes[i] < 0x80 {
            out.push(bytes[i] as char);
            i += 1;
        } else {
            let len = s[i..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&s[i..i + len]);
            i += len;
        }
    }
    out
}

// ── Dynamic JS expression → C++ ──────────────────────────────────────
// Many event bodies / reactive texts carry literal JS values that have no
// counterpart in C++: object literals `{k: v}`, array literals `[a, b]`,
// array SPREAD `[...arr, x]` and `.slice()`. These are translated with the
// same runtime semantics as Python's TSToCppTranslator `_object_literal` /
// `_array_literal` / `.length` handling, but operating on the (already
// state-substituted) source string rather than an AST.

// Skip a `"..."` / `'...'` string literal starting at `start`; returns idx past
// the closing quote.
pub(crate) const fn js_skip_string(s: &str, start: usize) -> usize {
    let b = s.as_bytes();
    let q = b[start] as char;
    let mut i = start + 1;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] as char == q {
            return i + 1;
        }
        i += 1;
    }
    b.len()
}

// Index of the delimiter that closes the `[ { (` opened at `open`.
const fn js_matching_close(s: &str, open: usize) -> usize {
    let b = s.as_bytes();
    let (oc, cc) = match b[open] as char {
        '[' => ('[', ']'),
        '{' => ('{', '}'),
        '(' => ('(', ')'),
        _ => return open,
    };
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        let c = b[i] as char;
        if c == '"' || c == '\'' {
            i = js_skip_string(s, i);
            continue;
        }
        if c == oc {
            depth += 1;
        } else if c == cc {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
        i += 1;
    }
    b.len() - 1
}

// Split `s` on `sep` ignoring separators inside `()`, `[]`, `{}` and strings.
fn js_split_top(s: &str, sep: char) -> Vec<String> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i] as char;
        if c == '"' || c == '\'' {
            i = js_skip_string(s, i);
            continue;
        }
        if c == '(' || c == '[' || c == '{' {
            depth += 1;
        } else if c == ')' || c == ']' || c == '}' {
            depth -= 1;
        } else if c == sep && depth == 0 {
            out.push(s[start..i].trim().to_string());
            start = i + 1;
        }
        i += 1;
    }
    out.push(s[start..].trim().to_string());
    out
}

// Translate an object literal body `k: v, k2: v2` into C++ JsObject members.
fn js_object_members(inner: &str, indent: &str) -> String {
    let pairs = js_split_top(inner, ',');
    let mut members = Vec::new();
    for p in pairs {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        let (k, v) = p.find(':').map_or_else(
            || (p.to_string(), "JsUndefined{}".into()),
            |i| (p[..i].trim().to_string(), p[i + 1..].trim().to_string()),
        );
        members.push(format!("{indent}{{\"{}\", {}}}", k, translate_js_value(&v)));
    }
    members.join(",\n")
}

// Translate an array-literal body with optional spread `...x` elements.
fn js_array_elements(inner: &str, indent: &str) -> String {
    let inner = inner.trim();
    if inner.is_empty() {
        return "JsArray{}".to_string();
    }
    let elems = js_split_top(inner, ',');
    let has_spread = elems.iter().any(|e| e.trim_start().starts_with("..."));
    if !has_spread {
        let body: Vec<String> =
            elems.iter().filter(|e| !e.trim().is_empty()).map(|e| translate_js_value(e)).collect();
        return format!("JsArray{{{}}}", body.join(", "));
    }
    let mut lines = vec![format!("{indent}[&]() {{"), format!("{indent}    JsArray __a{{}};")];
    let mut idx = 0usize;
    for e in elems {
        let e = e.trim();
        if e.is_empty() {
            continue;
        }
        if let Some(arg) = e.strip_prefix("...") {
            let arg = translate_js_value(arg.trim());
            lines.push(format!("{indent}    JsArray __sp_{idx} = {arg};"));
            lines.push(format!(
                "{indent}    for (int64_t __i_{idx} = 0; __i_{idx} < (int64_t)__sp_{idx}.length(); ++__i_{idx})"));
            lines.push(format!("{indent}        __a.push(__sp_{idx}[__i_{idx}]);"));
        } else {
            lines.push(format!("{indent}    __a.push({});", translate_js_value(e)));
        }
        idx += 1;
    }
    lines.push(format!("{indent}    return __a;"));
    lines.push(format!("{indent}}}()"));
    lines.join("\n")
}

// Does `s` (whole expr) form a balanced `[ ... ]` / `{ ... }` literal?
fn js_is_whole_literal(s: &str, oc: char, cc: char) -> bool {
    if s.is_empty() || !s.starts_with(oc) {
        return false;
    }
    let close = js_matching_close(s, 0);
    close == s.len() - 1 && s.as_bytes()[close] as char == cc
}

// Wrap a leaf (non-literal) expression: `.length` → `(int)(X.length())` and
// wrapping string literals that participate in `+` concat into JsString(...).
fn js_transform_leaf(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    let mut seg = 0usize; // start of the not-yet-copied run of `s`
    while i < s.len() {
        if s[i..].starts_with(".length") {
            let left_start = js_left_operand_start(&s[..i]);
            out.push_str(&s[seg..left_start]);
            let _ = write!(out, "(int)({})", js_transform_leaf(&s[left_start..i]));
            out.push_str(".length()");
            i += ".length".len();
            seg = i;
            continue;
        }
        let c = s.as_bytes()[i] as char;
        if c == '"' || c == '\'' {
            let end = js_skip_string(s, i);
            let lit = &s[i..end];
            // wrap as JsString(...) when followed (outside any literal) by '+'
            let rest = &s[end..];
            let mut plus = false;
            let mut j = 0usize;
            while j < rest.len() {
                let rc = rest.as_bytes()[j] as char;
                if rc == '+' {
                    plus = true;
                    break;
                }
                if rc == '"' || rc == '\'' {
                    break;
                }
                j += 1;
            }
            out.push_str(&s[seg..i]);
            if plus {
                let _ = write!(out, "JsString({lit})");
            } else {
                out.push_str(lit);
            }
            i = end;
            seg = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&s[seg..]);
    out
}

// Start index of the sub-expression that `X` of `X.length` (`.` is at
// `dot_idx`). Backtracks over calls/member accesses. Assumes `dot_idx` points
// at the `.` in `.length`.
const fn js_left_operand_start(text: &str) -> usize {
    let bytes = text.as_bytes();
    let text_len = text.len(); // one past end; we only call with text = text before '.'
                               // text_len points past the object expression; back up one
    let mut pos = text_len;
    while pos > 0 {
        let ch = bytes[pos - 1] as char;
        if ch == ')' {
            // skip balanced (...) plus optional call name
            let mut depth = 1;
            let mut cursor = pos - 1;
            while cursor > 0 && depth > 0 {
                cursor -= 1;
                match bytes[cursor] as char {
                    '(' => depth -= 1,
                    ')' => depth += 1,
                    _ => {}
                }
            }
            pos = cursor;
            continue;
        }
        if ch == ']' || ch == '}' {
            let (open, close) = if ch == ']' { ('[', ']') } else { ('{', '}') };
            let mut depth = 1;
            let mut cursor = pos - 1;
            while cursor > 0 && depth > 0 {
                cursor -= 1;
                match bytes[cursor] as char {
                    prev if prev == close => depth += 1,
                    prev if prev == open => depth -= 1,
                    _ => {}
                }
            }
            pos = cursor;
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            pos -= 1;
            continue;
        }
        break;
    }
    pos
}

// Entry: translate any JS object/array literals and .length/string-concat
// that occur inside an arbitrary generated expression (`s` may be a bare
// literal, an operator expression, or a call with such literals in args).
fn translate_dynamic_expr(expr: &str) -> String {
    let expr = expr.trim();
    if expr.is_empty() {
        return expr.to_string();
    }
    if js_is_whole_literal(expr, '{', '}') || js_is_whole_literal(expr, '[', ']') {
        return translate_js_value(expr);
    }
    // General expression: walk and replace nested object/array literals.
    let bytes = expr.as_bytes();
    let mut out = String::new();
    let mut leaf_start = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        let ch = bytes[idx] as char;
        if ch == '"' || ch == '\'' {
            idx = js_skip_string(expr, idx);
            continue;
        }
        if ch == '{' || ch == '[' {
            // Is this a literal start (preceded by = : ( , [ { or start)?
            let prev_ok = idx == 0 || {
                let prev_ch = bytes[idx - 1] as char;
                !(prev_ch.is_ascii_alphanumeric()
                    || prev_ch == '_'
                    || prev_ch == ')'
                    || prev_ch == ']'
                    || prev_ch == '}')
            };
            // Also treat `[` after something like `set(...` — subscript `x[i]`
            // has prev identifier. Calls receive `[` after `(` -> prev_ok true.
            if prev_ok {
                let close = js_matching_close(expr, idx);
                out.push_str(&js_transform_leaf(&expr[leaf_start..idx]));
                let whole = &expr[idx..=close];
                out.push_str(&translate_js_value(whole));
                idx = close + 1;
                leaf_start = idx;
                continue;
            }
        }
        idx += 1;
    }
    out.push_str(&js_transform_leaf(&expr[leaf_start..]));
    out
}

// Full literal (object OR array) -> C++. `s` is the inner content.
fn translate_js_value(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return s.to_string();
    }
    if js_is_whole_literal(s, '{', '}') {
        return format!("JsObject{{\n{}\n}}", js_object_members(&s[1..s.len() - 1], "    "));
    }
    if js_is_whole_literal(s, '[', ']') {
        return js_array_elements(&s[1..s.len() - 1], "");
    }
    js_transform_leaf(s)
}

pub(crate) fn translate_condition<S: std::hash::BuildHasher>(
    cond: &str,
    state_map: &std::collections::HashMap<String, String, S>,
) -> String {
    let mut s = cond.trim().to_string();
    // Use state_map for getters only (those ending with .get())
    for (from, to) in state_map {
        if to.ends_with(".get()") && s.contains(from) {
            // Only replace whole words
            let mut res = String::new();
            let mut i = 0;
            while let Some(pos) = s[i..].find(from) {
                let start = i + pos;
                let end = start + from.len();
                let before_ok = start == 0 || {
                    let b = s.as_bytes()[start - 1];
                    !b.is_ascii_alphanumeric() && b != b'_'
                };
                let after_ok = end >= s.len() || {
                    let b = s.as_bytes()[end];
                    !b.is_ascii_alphanumeric() && b != b'_'
                };
                if before_ok && after_ok {
                    res.push_str(&s[i..start]);
                    res.push_str(to);
                } else {
                    res.push_str(&s[i..end]);
                }
                i = end;
            }
            res.push_str(&s[i..]);
            s = res;
        }
    }
    s = s.replace("===", "==");
    s = s.replace("!==", "!=");
    s
}

pub fn emit_node(
    node: &IRNode,
    parent_id: Option<&str>,
    features: &std::collections::HashSet<String>,
) -> String {
    emit_node_with_state(
        node,
        parent_id,
        features,
        &std::collections::HashMap::new(),
        &std::collections::HashMap::new(),
        None,
    )
}

pub fn emit_node_with_state(
    node: &IRNode,
    parent_id: Option<&str>,
    features: &std::collections::HashSet<String>,
    state_map: &std::collections::HashMap<String, String>,
    state_types: &std::collections::HashMap<String, String>,
    parent_style: Option<&IRStyle>,
) -> String {
    let mut lines = Vec::new();
    let indent = "    ";

    if node.node_type == "__list__" {
        return emit_list(
            node,
            parent_id,
            indent,
            state_map,
            state_types,
            &node.enums,
            &node.classes,
        );
    }
    if node.node_type == "__layout_slot__" {
        // Persistent layout mount point: a placeholder box at the
        // slot's position; the child segment registers its root
        // here via the mount function's `__slot_host` (attach copies
        // the child's flex/display role onto this placeholder).
        let mut lines =
            vec![format!("RectNode* {} = new RectNode(0.0f, 0.0f, 0.0f, 0.0f);", node.node_id)];
        lines.push(format!(
            "{}{}->type = {};",
            indent,
            node.node_id,
            node_type_literal("__layout_slot__")
        ));
        if let Some(pid) = parent_id {
            lines.push(format!("{pid}->addChild({});", node.node_id));
        }
        lines.push(format!("__slot_host->attach_host({});", node.node_id));
        return lines.join("\n");
    }
    if node.node_type == "__text__" || node.node_type == "__expr__" {
        let escaped = node
            .text_content
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\t', "\\t");
        if node.reactive_text.is_empty() {
            lines.push(format!("TextNode* {} = new TextNode(\"{}\");", node.node_id, escaped));
        } else {
            lines.push(format!("TextNode* {} = new TextNode(\"\");", node.node_id));
        }
        // Runtime type drives inline grouping, inline width, and paint
        // order (the dev deserializer sets it too — keep both paths equal).
        let type_lit = node_type_literal(&node.node_type);
        lines.push(format!("{}{}->type = {};", indent, node.node_id, type_lit));
        lines.push(format!("{}{}->x = {};", indent, node.node_id, fmt(node.x)));
        lines.push(format!("{}{}->y = {};", indent, node.node_id, fmt(node.y)));
        lines.push(format!("{}{}->w = {};", indent, node.node_id, fmt(node.w)));
        lines.push(format!("{}{}->h = {};", indent, node.node_id, fmt(node.h)));
        lines.push(set_style(node, indent, parent_style, features, true));
        lines.push(emit_media_styles(node, indent, parent_style, features, true));
        if let Some(pid) = parent_id {
            lines.push(format!("{pid}->addChild({});", node.node_id));
        }
        if !node.reactive_text.is_empty() {
            let cpp_expr = translate_text_expr(
                &node.reactive_text,
                state_map,
                state_types,
                &node.enums,
                &node.classes,
                &node.class_accessors,
                &node.rest_functions,
                &node.rest_constructors,
                &node.namespace_aliases,
            );
            let expr = cpp_expr.trim().trim_end_matches(';').to_string();
            let caps = effect_captures(&node.node_id, &[&expr]);
            lines.push(format!(
                "{}->m_associatedEffects.push_back(morph::create_effect([{}]() {{",
                node.node_id, caps
            ));
            lines.push(format!("{}{}->setText(morph::str({}));", indent, node.node_id, expr));
            lines.push("}));".into());
        }
        return lines.join("\n");
    }
    if node.node_type == "__conditional__" {
        return emit_conditional(
            node,
            parent_id,
            indent,
            features,
            state_map,
            state_types,
            parent_style,
        );
    }

    // Regular element
    match node.node_type.as_str() {
        "button" => {
            lines.push(format!("ButtonNode* {} = new ButtonNode();", node.node_id));
            lines.push(format!(
                "{}{}->type = {};",
                indent,
                node.node_id,
                node_type_literal("button")
            ));
        }
        "input" | "textarea" => {
            lines.push(format!("InputNode* {} = new InputNode();", node.node_id));
            if node.node_type == "textarea" {
                lines.push(format!("{}{}->multiline = true;", indent, node.node_id));
                if let Some(rows) =
                    node.attrs.get("rows").and_then(|v| v.trim().parse::<i32>().ok())
                {
                    lines.push(format!("{}{}->rows = {};", indent, node.node_id, rows));
                }
                if let Some(cols) =
                    node.attrs.get("cols").and_then(|v| v.trim().parse::<i32>().ok())
                {
                    lines.push(format!("{}{}->cols = {};", indent, node.node_id, cols));
                }
            }
            let is_range = node_type_is_range(node);
            if is_range {
                let num_attr = |key: &str, default: f64| -> f64 {
                    node.attrs
                        .get(key)
                        .and_then(|v| v.trim().parse::<f64>().ok())
                        .unwrap_or(default)
                };
                let fmt_num = |v: f64| -> String {
                    if v == v.trunc() && v.abs() < 1e15 {
                        format!("{}", v as i64)
                    } else {
                        format!("{v}")
                    }
                };
                lines.push(format!(
                    "{}{}->initRange({}, {}, {});",
                    indent,
                    node.node_id,
                    fmt_num(num_attr("min", 0.0)),
                    fmt_num(num_attr("max", 100.0)),
                    fmt_num(num_attr("step", 1.0))
                ));
                if let Some(v) =
                    node.attrs.get("value").and_then(|v| v.trim().parse::<f64>().ok())
                {
                    lines.push(format!(
                        "{}{}->setRangeValue({});",
                        indent,
                        node.node_id,
                        fmt_num(v)
                    ));
                }
            } else {
                if let Some(v) = node.attrs.get("value") {
                    let esc = v
                        .replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\n', "\\n")
                        .replace('\t', "\\t");
                    lines.push(format!("{}{}->setValue(\"{}\");", indent, node.node_id, esc));
                }
                if let Some(ph) = node.attrs.get("placeholder") {
                    let esc = ph.replace('\\', "\\\\").replace('"', "\\\"");
                    lines.push(format!("{}{}->placeholder = \"{}\";", indent, node.node_id, esc));
                }
            }
            if let Some(t) = node.attrs.get("type") {
                lines.push(format!(
                    "{}{}->inputType = \"{}\";",
                    indent,
                    node.node_id,
                    t.replace('"', "\\\"")
                ));
            }
            if node.attrs.get("disabled").is_some_and(|d| d == "true") {
                lines.push(format!("{}{}->disabled = true;", indent, node.node_id));
            }
            if let Some(m) = node.attrs.get("maxLength") {
                if let Ok(n) = m.trim().parse::<i32>() {
                    lines.push(format!("{}{}->setMaxLength({});", indent, node.node_id, n));
                }
            }
            if let Some(m) = node.attrs.get("minLength") {
                if let Ok(n) = m.trim().parse::<i32>() {
                    lines.push(format!("{}{}->minLength = {};", indent, node.node_id, n));
                }
            }
        }
        "select" => {
            lines.push(format!("SelectNode* {} = new SelectNode();", node.node_id));
            let wants = node.attrs.get("value").cloned().unwrap_or_default();
            let mut chosen = false;
            for child in &node.children {
                if child.node_type != "option" {
                    continue;
                }
                let value =
                    child.attrs.get("value").cloned().unwrap_or_else(|| child.text_content.clone());
                let label = if child.text_content.is_empty() {
                    value.clone()
                } else {
                    child.text_content.clone()
                };
                let selected = child.attrs.get("selected").is_some_and(|s| s == "true")
                    || (!wants.is_empty() && value == wants)
                    || (wants.is_empty()
                        && !chosen
                        && !child.attrs.get("disabled").is_some_and(|s| s == "true"));
                if selected {
                    chosen = true;
                }
                let disabled = child.attrs.get("disabled").is_some_and(|s| s == "true");
                let esc = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"");
                lines.push(format!(
                    "{}{}->addOption(\"{}\", \"{}\", {}, {});",
                    indent,
                    node.node_id,
                    esc(&value),
                    esc(&label),
                    if selected { "true" } else { "false" },
                    if disabled { "true" } else { "false" },
                ));
            }
            if node.attrs.get("disabled").is_some_and(|d| d == "true") {
                lines.push(format!("{}{}->disabled = true;", indent, node.node_id));
            }
        }
        "option" => {
            // Options are data for their parent <select>; never mounted as
            // standalone boxes.
            lines.push(format!(
                "RectNode* {} = new RectNode(0.0f, 0.0f, 0.0f, 0.0f);",
                node.node_id
            ));
        }
        "li" => {
            lines.push(format!("ListItemNode* {} = new ListItemNode();", node.node_id));
            if let Some(v) = node.attrs.get("value").and_then(|v| v.trim().parse::<i32>().ok()) {
                lines.push(format!("{}{}->explicitValue = {};", indent, node.node_id, v));
            }
        }
        "br" => {
            lines.push(format!("LineBreakNode* {} = new LineBreakNode();", node.node_id));
        }
        "label" => {
            lines.push(format!("LabelNode* {} = new LabelNode();", node.node_id));
            if let Some(v) = node.attrs.get("htmlFor") {
                let esc = v.replace('\\', "\\\\").replace('"', "\\\"");
                lines.push(format!("{}{}->htmlFor = \"{}\";", indent, node.node_id, esc));
            }
        }
        "img" => {
            let src = node.attrs.get("src").map_or("", String::as_str);
            let alt = node.attrs.get("alt").map_or("", String::as_str);
            lines.push(format!(
                "ImageNode* {} = new ImageNode(\"{}\", \"{}\");",
                node.node_id,
                src.replace('"', "\\\""),
                alt.replace('"', "\\\"")
            ));
        }
        "viewport" => {
            // Driver form: `new ViewportNode(new <DriverExpr>())` — the
            // class comes from a C++ import (included in the TU).
            // Texture form: default node + setTextureHandle in the
            // reactive-attrs arm below (handles are expressions).
            if let Some(driver) = node.attrs.get("__vp_driver") {
                lines.push(format!(
                    "ViewportNode* {} = new ViewportNode(new {}());",
                    node.node_id,
                    driver.replace('"', "\\\"")
                ));
            } else {
                lines.push(format!("ViewportNode* {} = new ViewportNode();", node.node_id));
            }
            // Literal driver params ride attrs as __vp_param_<name>.
            let mut vp_params: Vec<(&String, &String)> = node
                .attrs
                .iter()
                .filter(|(k, _)| k.starts_with("__vp_param_"))
                .collect();
            vp_params.sort_by_key(|(k, _)| k.as_str());
            for (k, v) in vp_params {
                let name = &k["__vp_param_".len()..];
                if name == "fit" {
                    continue; // node prop, handled below
                }
                let lit = if v == "true" || v == "false" {
                    v.clone()
                } else if v.parse::<f64>().is_ok() {
                    v.clone()
                } else {
                    format!("\"{}\"", v.replace('"', "\\\""))
                };
                lines.push(format!(
                    "{}{}->setParam(\"{}\", JsValue({}));",
                    indent, node.node_id, name, lit
                ));
            }
            if let Some(const_tex) = node.attrs.get("__vp_texture_const") {
                lines.push(format!(
                    "{}{}->setTextureHandle((::app::viewport::TextureHandle){});",
                    indent,
                    node.node_id,
                    const_tex.trim()
                ));
            }
            if let Some(fit) = node.attrs.get("__vp_param_fit") {
                // `fit` is a node prop (letterboxing), not a driver param.
                lines.push(format!(
                    "{}{}->setFit(\"{}\");",
                    indent,
                    node.node_id,
                    fit.replace('"', "\\\"")
                ));
            }
        }
        "svg" => {
            lines.push(format!("SvgNode* {} = new SvgNode();", node.node_id));
            if let Some(scene) = &node.svg_scene {
                emit_svg_scene(&node.node_id, scene, indent, &mut lines);
            }
        }
        _ => {
            lines.push(format!(
                "RectNode* {} = new RectNode({}, {}, {}, {});",
                node.node_id,
                fmt(node.x),
                fmt(node.y),
                fmt(node.w),
                fmt(node.h)
            ));
        }
    }
    if node.node_type != "button"
        && node.node_type != "input"
        && node.node_type != "textarea"
        && node.node_type != "img"
    {
        lines.push(format!("{}{}->x = {};", indent, node.node_id, fmt(node.x)));
        lines.push(format!("{}{}->y = {};", indent, node.node_id, fmt(node.y)));
        lines.push(format!("{}{}->w = {};", indent, node.node_id, fmt(node.w)));
        lines.push(format!("{}{}->h = {};", indent, node.node_id, fmt(node.h)));
    }
    if node.node_type == "ol" {
        if let Some(start) = node.attrs.get("start").and_then(|v| v.trim().parse::<i32>().ok()) {
            lines.push(format!("{}{}->listStart = {};", indent, node.node_id, start));
            lines.push(format!("{}{}->listStartSet = true;", indent, node.node_id));
        }
    }
    // Element id feeds e.target.id in handler event objects.
    if let Some(id) = node.attrs.get("id") {
        lines.push(format!(
            "{}{}->nodeId = \"{}\";",
            indent,
            node.node_id,
            id.replace('\\', "\\\\").replace('"', "\\\"")
        ));
    }
    lines.push(set_style(node, indent, parent_style, features, false));
    lines.push(emit_media_styles(node, indent, parent_style, features, false));
    lines.push(emit_hover_style(node, indent, features, false));
    lines.push(emit_active_style(node, indent, features));
    lines.push(emit_transition(node, indent));
    lines.push(emit_animations(node, indent, features));
    lines.push(emit_hover_animations(node, indent, features));
    for ev in &node.events {
        let member = match ev.trigger.as_str() {
            "click" => "onClick",
            "dblclick" => "onDoubleClick",
            "input" => "onInput",
            "change" => "onChange",
            "focus" => "onFocus",
            "blur" => "onBlur",
            "keyup" => "onKeyUp",
            "keydown" => "onKeyDown",
            "mouseenter" => "onMouseEnter",
            "mouseleave" => "onMouseLeave",
            "mousedown" => "onMouseDown",
            "mouseup" => "onMouseUp",
            "mousemove" => "onMouseMove",
            "scroll" => "onWheel",
            "contextmenu" => "onContextMenu",
            "pointerdown" => "onPointerDown",
            "pointermove" => "onPointerMove",
            "pointerup" => "onPointerUp",
            other => other,
        };
        let rhs = if ev.target.trim_start().starts_with("[&]")
            || ev.target.trim_start().starts_with("[]")
        {
            // Already a complete lambda (handler-ref form built in the IR builder).
            ev.target.clone()
        } else {
            // Window constructs and callback arguments both need morpher;
            // the textual path below cannot lower either.
            let cpp = translate_handler_target(
                &ev.target,
                state_map,
                state_types,
                &ev.shadowed,
                &ev.rest_functions,
                &ev.rest_constructors,
                &ev.enums,
                &ev.classes,
                &ev.class_accessors,
                &ev.namespace_aliases,
            )
            .map_or_else(
                || translate_js(&ev.target, state_map),
                // Same normalization as translate_text_expr: morpher emits
                // `__it.name` for list-item member reads, but the factory
                // binds `__it` to a JsValue, which only supports subscript.
                |body| normalize_value_access(&normalize_item_access(&body)),
            );
            // Inside a list-item factory `__it` / `__index` alias the
            // persistent per-row binding (`JsValue& __it = __b.item`), so a
            // handler that references them must capture them — same rule as
            // effect_captures() above, otherwise the lambda won't compile.
            let mut caps: Vec<&str> = Vec::new();
            if cpp.contains("__it") {
                caps.push("&__it");
            }
            if cpp.contains("__index") {
                caps.push("&__index");
            }
            if cpp.contains("__state") {
                caps.push("__state");
            }
            format!("[{}](JsObject e) {{ {cpp} }}", caps.join(", "))
        };
        lines.push(format!("{}{}->{} = {};", indent, node.node_id, member, rhs));
    }
    if let Some(handle) = &node.node_ref {
        lines.push(format!("{}{}.attach({});", indent, handle, node.node_id));
    }
    if let Some(pid) = parent_id {
        lines.push(format!("{pid}->addChild({});", node.node_id));
    }
    if node.node_type != "select" && node.node_type != "option" {
        for child in &node.children {
            lines.push(emit_node_with_state(
                child,
                Some(&node.node_id),
                features,
                state_map,
                state_types,
                Some(&node.style),
            ));
        }
    }
    lines.push(emit_reactive_effects(node, indent, features, state_map, state_types));
    lines.join("\n")
}

/// Flex role pass-through for a `__conditional__` mount-point wrapper.
///
/// The wrapper is a mount point, not a layout box: when the branch root plays
/// a flex role (e.g. a `flex: 1` screen swapped by tabs), the wrapper's plain
/// block box would sit between the flex parent and the flex child and silently
/// break grow propagation (the child shrink-wraps to intrinsic content).
/// Copying the flex role onto the wrapper makes the swap transparent. Only
/// flex-role props are copied here; the branch's display is handled by
/// [`conditional_wrapper_display`].
fn conditional_flex_passthrough(node_id: &str, style: &IRStyle) -> Vec<String> {
    let mut lines = Vec::new();
    let ind = format!("{node_id}->style");
    if style.display == "flex" {
        lines.push(format!("{ind}.display = CSS::Display::Flex;"));
        if style.flex_dir != "row" {
            if let Some(lit) = keyword_literal("flexDirection", &style.flex_dir) {
                lines.push(format!("{ind}.flexDirection = {lit};"));
            }
        }
        if !style.gap.is_zero() {
            lines.extend(emit_length(&format!("{ind}.gap"), style.gap));
        }
        if style.justify_content != "flex-start" {
            if let Some(lit) = keyword_literal("justifyContent", &style.justify_content) {
                lines.push(format!("{ind}.justifyContent = {lit};"));
            }
        }
        if style.align_items != "stretch" {
            if let Some(lit) = keyword_literal("alignItems", &style.align_items) {
                lines.push(format!("{ind}.alignItems = {lit};"));
            }
        }
        if style.flex_wrap != "nowrap" {
            if let Some(lit) = keyword_literal("flexWrap", &style.flex_wrap) {
                lines.push(format!("{ind}.flexWrap = {lit};"));
            }
        }
    }
    if style.flex_grow != 0.0 {
        lines.push(format!("{ind}.flexGrow = {};", fmt(style.flex_grow)));
    }
    if style.flex_shrink != 1.0 {
        lines.push(format!("{ind}.flexShrink = {};", fmt(style.flex_shrink)));
    }
    if style.flex_basis != "auto" {
        lines.push(format!("{ind}.flexBasis = \"{}\";", style.flex_basis));
    }
    if style.align_self != "auto" {
        if let Some(lit) = keyword_literal("alignSelf", &style.align_self) {
            lines.push(format!("{ind}.alignSelf = {lit};"));
        }
    }
    lines
}

/// Display the conditional mount point needs while a branch is mounted.
/// The wrapper stands in for the branch in the parent's formatting context,
/// so inline and inline-block branches must not be blockified by it. Flex
/// branches keep their flex-container role; `none` keeps a statically hidden
/// branch hidden.
fn conditional_wrapper_display(node: &IRNode) -> &'static str {
    if node.node_type == "__text__" || node.node_type == "__expr__" {
        return "CSS::Display::Inline";
    }
    match node.style.display.as_str() {
        "flex" => "CSS::Display::Flex",
        "inline" => "CSS::Display::Inline",
        "inline-block" => "CSS::Display::InlineBlock",
        "none" => "CSS::Display::None",
        _ => "CSS::Display::Block",
    }
}

fn emit_conditional(
    node: &IRNode,
    parent_id: Option<&str>,
    indent: &str,
    features: &std::collections::HashSet<String>,
    state_map: &std::collections::HashMap<String, String>,
    state_types: &std::collections::HashMap<String, String>,
    parent_style: Option<&IRStyle>,
) -> String {
    let mut lines =
        vec![format!("RectNode* {} = new RectNode(0.0f, 0.0f, 0.0f, 0.0f);", node.node_id)];
    if features.contains("flex") {
        let branch_style = node
            .then_nodes
            .first()
            .map(|n| &n.style)
            .or_else(|| node.else_nodes.first().map(|n| &n.style));
        if let Some(s) = branch_style {
            lines.extend(conditional_flex_passthrough(&node.node_id, s));
        }
    }
    let then_slot = format!("__cond_then_{}", node.node_id);
    let else_slot = format!("__cond_else_{}", node.node_id);
    lines.push(format!("auto {then_slot} = std::make_shared<MorphNode*>(nullptr);"));
    lines.push(format!("auto {else_slot} = std::make_shared<MorphNode*>(nullptr);"));
    if let Some(pid) = parent_id {
        lines.push(format!("{pid}->addChild({});", node.node_id));
    }
    let mut then_code = String::new();
    let mut then_var = String::new();
    for tn in &node.then_nodes {
        then_code = emit_node_with_state(tn, None, features, state_map, state_types, parent_style);
        then_var = tn.node_id.clone();
        break;
    }
    let mut else_code = String::new();
    let mut else_var = String::new();
    for en in &node.else_nodes {
        else_code = emit_node_with_state(en, None, features, state_map, state_types, parent_style);
        else_var = en.node_id.clone();
        break;
    }
    // The mount point is permanent, so flex/grid must not count it as an
    // item while no branch is mounted. While a branch is mounted it takes
    // that branch's display so inline branches keep the surrounding flow
    // instead of being blockified by the wrapper.
    let then_display =
        node.then_nodes.first().map_or("CSS::Display::None", conditional_wrapper_display);
    let else_display =
        node.else_nodes.first().map_or("CSS::Display::None", conditional_wrapper_display);
    let condition = translate_text_expr(
        &node.condition_expr,
        state_map,
        state_types,
        &node.enums,
        &node.classes,
        &node.class_accessors,
        &node.rest_functions,
        &node.rest_constructors,
        &node.namespace_aliases,
    )
    .trim()
    .to_string();
    let mut cond_caps = effect_captures(&node.node_id, &[&condition]);
    // A layout slot in either branch registers with the segment
    // mount's slot host — capture it (by value: the effect may
    // outlive the mount call) and detach the child root before a
    // branch subtree is deleted below.
    let slot_in_then = then_code.contains("__slot_host");
    let slot_in_else = else_code.contains("__slot_host");
    if slot_in_then || slot_in_else {
        cond_caps.push_str(", __slot_host");
    }
    lines.push(format!(
        "{}->m_associatedEffects.push_back(morph::create_effect([{cond_caps}, {then_slot}, {else_slot}]() {{",
        node.node_id
    ));
    let bi = format!("{indent}    ");
    lines.push(format!("{bi}if ({condition}) {{"));
    let else_cleanup = if slot_in_else {
        format!("__morph_slot_detach_all(*{else_slot}, __slot_host.get()); ")
    } else {
        String::new()
    };
    lines.push(format!("{bi}    if (*{else_slot}) {{ {else_cleanup}{0}->removeChild(*{else_slot}); delete *{else_slot}; *{else_slot}=nullptr; }}", node.node_id));
    if !then_code.is_empty() {
        lines.push(format!("{bi}    if (!*{then_slot}) {{"));
        for l in then_code.lines() {
            lines.push(format!("{bi}        {l}"));
        }
        lines.push(format!("{bi}        {}->addChild({});", node.node_id, then_var));
        lines.push(format!("{bi}        *{then_slot} = {then_var};"));
        lines.push(format!("{bi}    }}"));
    }
    lines.push(format!(
        "{bi}    {}->style.display = *{then_slot} ? {then_display} : CSS::Display::None;",
        node.node_id
    ));
    lines.push(format!("{bi}}} else {{"));
    let then_cleanup = if slot_in_then {
        format!("__morph_slot_detach_all(*{then_slot}, __slot_host.get()); ")
    } else {
        String::new()
    };
    lines.push(format!("{bi}    if (*{then_slot}) {{ {then_cleanup}{0}->removeChild(*{then_slot}); delete *{then_slot}; *{then_slot}=nullptr; }}", node.node_id));
    if !else_code.is_empty() {
        lines.push(format!("{bi}    if (!*{else_slot}) {{"));
        for l in else_code.lines() {
            lines.push(format!("{bi}        {l}"));
        }
        lines.push(format!("{bi}        {}->addChild({});", node.node_id, else_var));
        lines.push(format!("{bi}        *{else_slot} = {else_var};"));
        lines.push(format!("{bi}    }}"));
    }
    lines.push(format!(
        "{bi}    {}->style.display = *{else_slot} ? {else_display} : CSS::Display::None;",
        node.node_id
    ));
    lines.push(format!("{bi}}}"));
    lines.push(format!("{bi}{}->markDirty(LayoutDirty);", node.node_id));
    lines.push("}));".into());
    lines.join("\n")
}

fn emit_list(
    node: &IRNode,
    parent_id: Option<&str>,
    _indent: &str,
    state_map: &std::collections::HashMap<String, String>,
    state_types: &std::collections::HashMap<String, String>,
    enums: &std::collections::HashMap<String, morph_parser::MxEnum>,
    classes: &std::collections::HashSet<String>,
) -> String {
    let mut lines = vec![format!(
        "morph::ListContainer* {} = new morph::ListContainer({}, {}, {}, {});",
        node.node_id,
        fmt(node.x),
        fmt(node.y),
        fmt(node.w),
        fmt(node.h)
    )];
    if let Some(pid) = parent_id {
        lines.push(format!("{pid}->addChild({});", node.node_id));
    }
    // Morpher first so array producers like `Object.keys(obj)` lower to
    // the runtime (`JsArray(...sorted_keys())`) instead of passing through
    // as C++-invalid JS. The textual path stays for already-lowered shapes.
    let array_expr = translate_text_expr(
        &node.list_expr,
        state_map,
        state_types,
        enums,
        classes,
        &node.class_accessors,
        &node.rest_functions,
        &node.rest_constructors,
        &node.namespace_aliases,
    );
    let array_expr = array_expr.trim().trim_end_matches(';').to_string();
    let array_caps = effect_captures("", &[&array_expr]).trim_start_matches(", ").to_string();
    lines.push(format!(
        "{}->arrayFn = [{}]() {{ return {}; }};",
        node.node_id, array_caps, array_expr
    ));
    lines.push(format!("{}->itemFactory = __list_factory_{};", node.node_id, node.node_id));
    if !node.list_key_expr.is_empty() {
        let key_expr =
            translate_list_key(&node.list_key_expr, &node.list_item_param, &node.list_index_param);
        lines.push(format!("{}->keyFn = [](const JsValue& __it, int __index) -> std::string {{ return morph::list_key({}, __index); }};", node.node_id, key_expr));
    }
    let reconcile = format!("{}->reconcile({}->arrayFn())", node.node_id, node.node_id);
    let reconcile_caps = effect_captures(&node.node_id, &[&reconcile]);
    lines.push(format!(
        "{}->m_associatedEffects.push_back(morph::create_effect([{reconcile_caps}]() {{ {reconcile}; }}));",
        node.node_id
    ));
    lines.join("\n")
}

/// Translate a JSX `key={expr}` where the map callback's parameters
/// refer to the current list element, held in `__it` (a JsValue) and
/// `__index` (an int). JavaScript property access `item.id` ->
/// `__it["id"]`; bare `item` -> `__it` (index param likewise).
pub(crate) fn translate_list_key(expr: &str, item_param: &str, index_param: &str) -> String {
    let s = expr.trim();
    let item = if item_param.is_empty() { "item" } else { item_param };
    if let Some(rest) = s.strip_prefix(&format!("{item}.")) {
        let mut out = String::from("__it");
        for seg in rest.split('.') {
            out.push_str(&format!("[\"{seg}\"]"));
        }
        return out;
    }
    if s == item {
        return "__it".to_string();
    }
    if !index_param.is_empty() && s == index_param {
        return "__index".to_string();
    }
    s.to_string()
}

/// Emit full breakpoint style variants. Each variant is complete, so the
/// runtime only has to select its range on resize.
fn emit_media_styles(
    node: &IRNode,
    indent: &str,
    parent: Option<&IRStyle>,
    features: &std::collections::HashSet<String>,
    is_text: bool,
) -> String {
    if node.media_styles.is_empty() {
        return String::new();
    }
    let mut lines = Vec::new();
    for media in &node.media_styles {
        lines.push(format!("{}{}->mediaStyles.push_back(MediaStyle{{}});", indent, node.node_id));
        lines.push(format!(
            "{}{}->mediaStyles.back().minWidth = {};",
            indent, node.node_id, media.min_width
        ));
        lines.push(format!(
            "{}{}->mediaStyles.back().maxWidth = {};",
            indent,
            node.node_id,
            media.max_width.map_or_else(|| "-1".to_string(), |v| v.to_string())
        ));
        let (_, color_inherited) = resolved_style_color(&media.style, parent, is_text);
        let color_overridden = is_text && media.style.color != [0.0, 0.0, 0.0, 1.0];
        lines.push(format!(
            "{}{}->mediaStyles.back().colorInherited = {};",
            indent, node.node_id, color_inherited
        ));
        lines.push(format!(
            "{}{}->mediaStyles.back().colorOverridden = {};",
            indent, node.node_id, color_overridden
        ));
        let access = format!("{}->mediaStyles.back().style", node.node_id);
        lines.push(set_style_at(
            node,
            &media.style,
            indent,
            parent,
            features,
            is_text,
            &access,
            true,
        ));
    }
    lines.join("\n")
}

/// Port of Python `_set_style`: emits every style field whose feature is on.
/// `is_text` controls the color-override/m_colorOverridden behavior for TextNode.
fn set_style(
    node: &IRNode,
    indent: &str,
    parent: Option<&IRStyle>,
    features: &std::collections::HashSet<String>,
    is_text: bool,
) -> String {
    let access = format!("{}->style", node.node_id);
    set_style_at(node, &node.style, indent, parent, features, is_text, &access, false)
}

/// Resolve the emitted `color` for a node/variant and whether it came from
/// an ancestor. Inherited colors carry `m_colorInherited` on the node so
/// text/currentcolor resolution can walk past them to the live ancestor.
fn resolved_style_color(s: &IRStyle, parent: Option<&IRStyle>, is_text: bool) -> ([f32; 4], bool) {
    let c = if is_text {
        s.color
    } else if s.color != [0.0, 0.0, 0.0, 1.0] {
        s.color
    } else {
        parent
            .map(|p| p.color)
            .filter(|&pc| pc != [0.0, 0.0, 0.0, 1.0])
            .unwrap_or([0.0, 0.0, 0.0, 1.0])
    };
    // Any non-text node without its own color is an inheritance hop, even
    // when the parent's *base* color is the default: the parent may only
    // become colored in another @media variant, and text below this node
    // must keep walking to the live ancestor.
    let inherited = !is_text && s.color == [0.0, 0.0, 0.0, 1.0];
    (c, inherited)
}

/// Emit one style object at `access`. Base styles use `node->style`;
/// responsive breakpoint variants use `node->mediaStyles.back().style`.
fn set_style_at(
    node: &IRNode,
    s: &IRStyle,
    indent: &str,
    parent: Option<&IRStyle>,
    features: &std::collections::HashSet<String>,
    is_text: bool,
    access: &str,
    is_variant: bool,
) -> String {
    let mut lines = Vec::new();
    let ind = format!("{indent}{access}");

    // ── StyleBase (always available) ──
    if s.bg_color != [0.0, 0.0, 0.0, 0.0] {
        lines.push(format!("{ind}.bgColor[0] = {:.4}f;", s.bg_color[0]));
        lines.push(format!("{ind}.bgColor[1] = {:.4}f;", s.bg_color[1]));
        lines.push(format!("{ind}.bgColor[2] = {:.4}f;", s.bg_color[2]));
        lines.push(format!("{ind}.bgColor[3] = {:.4}f;", s.bg_color[3]));
    }
    if let Some(c) = s.accent_color {
        lines.push(format!("{ind}.accentColor[0] = {:.4}f;", c[0]));
        lines.push(format!("{ind}.accentColor[1] = {:.4}f;", c[1]));
        lines.push(format!("{ind}.accentColor[2] = {:.4}f;", c[2]));
        lines.push(format!("{ind}.accentColor[3] = {:.4}f;", c[3]));
        lines.push(format!("{ind}.accentColorSet = true;"));
    }
    if features.contains("gradient") {
        if let Some(g) = &s.bg_gradient {
            lines.push(format!("{ind}.bgGradientSet = true;"));
            lines.extend(emit_gradient(&format!("{ind}.bgGradient."), g));
        }
        if let Some(g) = &s.border_gradient {
            lines.push(format!("{ind}.borderGradientSet = true;"));
            lines.extend(emit_gradient(&format!("{ind}.borderGradient."), g));
        }
    }
    if features.contains("shadow") {
        if s.box_shadows.is_some() {
            lines.extend(emit_box_shadows(&format!("{ind}."), &s.box_shadows));
        }
    }
    if features.contains("outline") {
        if s.outline_style.is_some() || s.outline_width.is_some() {
            lines.push(format!("{ind}.outlineSet = true;"));
        }
        if let Some(v) = s.outline_width {
            lines.extend(emit_length(&format!("{ind}.outlineWidth"), v));
        }
        if s.outline_color_current {
            lines.push(format!("{ind}.outlineColorCurrent = true;"));
        } else if let Some(c) = s.outline_color {
            lines.push(format!("{ind}.outlineColorCurrent = false;"));
            lines.push(format!("{ind}.outlineColor[0] = {:.4}f;", c[0]));
            lines.push(format!("{ind}.outlineColor[1] = {:.4}f;", c[1]));
            lines.push(format!("{ind}.outlineColor[2] = {:.4}f;", c[2]));
            lines.push(format!("{ind}.outlineColor[3] = {:.4}f;", c[3]));
        }
        if let Some(ref style) = s.outline_style {
            let lit = keyword_literal("borderStyle", style).unwrap();
            lines.push(format!("{ind}.outlineStyle = {lit};"));
        }
        if let Some(v) = s.outline_offset {
            lines.extend(emit_length(&format!("{ind}.outlineOffset"), v));
        }
    }
    if features.contains("textshadow") && s.text_shadows.is_some() {
        lines.extend(emit_text_shadows(&format!("{ind}."), s.text_shadows.as_deref()));
    }
    if !s.border_radius.is_zero() {
        lines.extend(emit_length(&format!("{ind}.borderRadius"), s.border_radius));
    }
    if let Some(v) = s.border_top_left_radius {
        lines.extend(emit_length(&format!("{ind}.borderTopLeftRadius"), v));
    }
    if let Some(v) = s.border_top_right_radius {
        lines.extend(emit_length(&format!("{ind}.borderTopRightRadius"), v));
    }
    if let Some(v) = s.border_bottom_right_radius {
        lines.extend(emit_length(&format!("{ind}.borderBottomRightRadius"), v));
    }
    if let Some(v) = s.border_bottom_left_radius {
        lines.extend(emit_length(&format!("{ind}.borderBottomLeftRadius"), v));
    }
    // font-size is inherited. Leave an unset size at the 16px default and
    // resolve the effective ancestor size at layout/paint time: baking the
    // inherited value here would freeze it against responsive ancestor
    // changes (and breakpoint variants are built from the base parent).
    let fs = s.font_size;
    if fs != Length::Px(16.0) {
        lines.extend(emit_length(&format!("{ind}.fontSize"), fs));
    }
    // letter-spacing inherits at paint time (text runs walk ancestors), so
    // only an own declaration is emitted here.
    let ls = s.letter_spacing;
    if let Some(v) = ls {
        lines.push(format!("{ind}.letterSpacingSet = true;"));
        if !v.is_zero() {
            lines.extend(emit_length(&format!("{ind}.letterSpacing"), v));
        }
    }
    // font-weight is inherited similarly; the nearest non-normal ancestor is
    // resolved at paint time so responsive wrappers propagate.
    let fw = s.font_weight.clone();
    if fw != "normal" {
        let lit = keyword_literal("fontWeight", &fw).unwrap();
        lines.push(format!("{ind}.fontWeight = {lit};"));
    }
    // color: text nodes use their own color; others inherit unless explicitly set.
    let (c, color_inherited) = resolved_style_color(s, parent, is_text);
    if !is_text && color_inherited && !is_variant {
        lines.push(format!("{}->m_colorInherited = true;", node.node_id));
    }
    if c != [0.0, 0.0, 0.0, 1.0] {
        lines.push(format!("{ind}.color[0] = {:.4}f;", c[0]));
        lines.push(format!("{ind}.color[1] = {:.4}f;", c[1]));
        lines.push(format!("{ind}.color[2] = {:.4}f;", c[2]));
        if is_text {
            lines.push(format!("{ind}.color[3] = {:.4}f;", c[3]));
            if !is_variant {
                lines.push(format!("{}->m_colorOverridden = true;", node.node_id));
            }
        }
    }
    if s.padding.iter().any(|v| !v.is_zero()) {
        for i in 0..4 {
            if !s.padding[i].is_zero() {
                lines.extend(emit_length(&format!("{ind}.padding[{i}]"), s.padding[i]));
            }
        }
    }
    if s.margin.iter().any(|v| !v.is_zero()) || s.margin_auto != [false; 4] {
        for i in 0..4 {
            let v = s.margin[i];
            if !v.is_zero() || s.margin_auto[i] {
                lines.extend(emit_length(&format!("{ind}.margin[{i}]"), v));
                if s.margin_auto[i] {
                    lines.push(format!("{ind}.marginAuto[{i}] = true;"));
                }
            }
        }
    }
    if let Some(w) = s.width {
        lines.extend(emit_length(&format!("{ind}.explicitWidth"), w));
    }
    if let Some(h) = s.height {
        lines.extend(emit_length(&format!("{ind}.explicitHeight"), h));
    }
    if let Some(v) = s.min_width {
        lines.extend(emit_length(&format!("{ind}.minWidth"), v));
    }
    if let Some(v) = s.max_width {
        lines.extend(emit_length(&format!("{ind}.maxWidth"), v));
    }
    if let Some(v) = s.min_height {
        lines.extend(emit_length(&format!("{ind}.minHeight"), v));
    }
    if let Some(v) = s.max_height {
        lines.extend(emit_length(&format!("{ind}.maxHeight"), v));
    }
    if let Some(ratio) = &s.aspect_ratio {
        lines.push(format!(
            "{ind}.aspectRatio = \"{}\";",
            ratio.replace('\\', "\\\\").replace('"', "\\\"")
        ));
    }
    if !s.white_space.is_empty() && s.white_space != "normal" {
        lines.push(format!(
            "{ind}.whiteSpace = \"{}\";",
            s.white_space.replace('\\', "\\\\").replace('"', "\\\"")
        ));
    }
    if s.overflow_x != "visible" {
        let lit = keyword_literal("overflow-x", &s.overflow_x).unwrap();
        lines.push(format!("{ind}.overflowX = {lit};"));
    }
    if s.overflow_y != "visible" {
        let lit = keyword_literal("overflow-y", &s.overflow_y).unwrap();
        lines.push(format!("{ind}.overflowY = {lit};"));
    }
    if s.display != "block" {
        let lit = keyword_literal("display", &s.display).unwrap();
        lines.push(format!("{ind}.display = {lit};"));
    }
    if s.position != "static" {
        let lit = keyword_literal("position", &s.position).unwrap();
        lines.push(format!("{ind}.position = {lit};"));
    }
    if s.box_sizing != "content-box" {
        let lit = keyword_literal("boxSizing", &s.box_sizing).unwrap();
        lines.push(format!("{ind}.boxSizing = {lit};"));
    }
    if s.text_align != "left" {
        let lit = keyword_literal("textAlign", &s.text_align).unwrap();
        lines.push(format!("{ind}.textAlign = {lit};"));
    }
    if features.contains("listitem") && !s.list_style_type.is_empty() {
        let lit = keyword_literal("listStyleType", &s.list_style_type).unwrap();
        lines.push(format!("{ind}.listStyleType = {lit};"));
    }
    if features.contains("listitem") && !s.list_style_position.is_empty() {
        let lit = keyword_literal("listStylePosition", &s.list_style_position).unwrap();
        lines.push(format!("{ind}.listStylePosition = {lit};"));
    }

    // ── TRANSFORM ──
    if features.contains("transform") {
        if let Some(raw) = &s.transform_raw {
            // Percentages need the final border box. Parse at construction
            // (w/h are still 0) and let layout re-resolve against the real
            // size before painting/hit-testing.
            let esc = raw.replace('\\', "\\\\").replace('"', "\\\"");
            lines.push(format!("{indent}morph::setCssTransform({access}, \"{esc}\", 0.0f, 0.0f);"));
        } else if let Some(m) = s.transform_matrix {
            lines.push(format!("{ind}.transformSet = true;"));
            for (i, v) in m.iter().enumerate() {
                lines.push(format!("{ind}.matrix[{i}] = {};", fmt_precise(*v)));
            }
        }
        if let Some(o) = s.transform_origin_resolved {
            if o != (0.5, 0.5) {
                lines.push(format!("{ind}.originSet = true;"));
                lines.push(format!("{ind}.originX = {};", fmt_precise(o.0)));
                lines.push(format!("{ind}.originY = {};", fmt_precise(o.1)));
            }
        }
    }

    // ── FLEX ──
    if features.contains("flex") {
        let is_grid_display = s.display == "grid" || s.display == "inline-grid";
        if s.display == "flex" && s.flex_dir != "row" {
            let lit = keyword_literal("flexDirection", &s.flex_dir).unwrap();
            lines.push(format!("{ind}.flexDirection = {lit};"));
        }
        if !s.gap.is_zero() {
            lines.extend(emit_length(&format!("{ind}.gap"), s.gap));
        }
        if !is_grid_display && s.justify_content != "flex-start" {
            let lit = keyword_literal("justifyContent", &s.justify_content).unwrap();
            lines.push(format!("{ind}.justifyContent = {lit};"));
        }
        if !is_grid_display && s.align_items != "stretch" {
            let lit = keyword_literal("alignItems", &s.align_items).unwrap();
            lines.push(format!("{ind}.alignItems = {lit};"));
        }
        if !is_grid_display && s.align_self != "auto" {
            let lit = keyword_literal("alignSelf", &s.align_self).unwrap();
            lines.push(format!("{ind}.alignSelf = {lit};"));
        }
        if s.flex_wrap != "nowrap" {
            let lit = keyword_literal("flexWrap", &s.flex_wrap).unwrap();
            lines.push(format!("{ind}.flexWrap = {lit};"));
        }
        if s.flex_grow != 0.0 {
            lines.push(format!("{ind}.flexGrow = {};", fmt(s.flex_grow)));
        }
        if s.flex_shrink != 1.0 {
            lines.push(format!("{ind}.flexShrink = {};", fmt(s.flex_shrink)));
        }
        if s.flex_basis != "auto" {
            lines.push(format!("{ind}.flexBasis = \"{}\";", s.flex_basis));
        }
    }

    // ── GRID ──
    if features.contains("grid") {
        use morph_ir::{grid_areas_to_css, grid_line_to_css, track_list_to_css};
        let is_grid = s.display == "grid" || s.display == "inline-grid";
        if let Some(list) = &s.grid_template_columns {
            lines.push(format!(
                "{ind}.gridTemplateColumns = \"{}\";",
                track_list_to_css(list).replace('"', "\\\"")
            ));
        }
        if let Some(list) = &s.grid_template_rows {
            lines.push(format!(
                "{ind}.gridTemplateRows = \"{}\";",
                track_list_to_css(list).replace('"', "\\\"")
            ));
        }
        if let Some(list) = &s.grid_auto_columns {
            lines.push(format!(
                "{ind}.gridAutoColumns = \"{}\";",
                track_list_to_css(list).replace('"', "\\\"")
            ));
        }
        if let Some(list) = &s.grid_auto_rows {
            lines.push(format!(
                "{ind}.gridAutoRows = \"{}\";",
                track_list_to_css(list).replace('"', "\\\"")
            ));
        }
        if s.grid_auto_flow != morph_ir::GridAutoFlow::Row {
            let lit = match s.grid_auto_flow {
                morph_ir::GridAutoFlow::Column => "CSS::GridAutoFlow::Column",
                morph_ir::GridAutoFlow::RowDense => "CSS::GridAutoFlow::RowDense",
                morph_ir::GridAutoFlow::ColumnDense => "CSS::GridAutoFlow::ColumnDense",
                morph_ir::GridAutoFlow::Row => "CSS::GridAutoFlow::Row",
            };
            lines.push(format!("{ind}.gridAutoFlow = {lit};"));
        }
        if let Some(areas) = &s.grid_template_areas {
            lines.push(format!(
                "{ind}.gridTemplateAreas = \"{}\";",
                grid_areas_to_css(areas, s.grid_area_cols, s.grid_area_rows).replace('"', "\\\"")
            ));
        }
        if is_grid {
            if s.justify_content != "flex-start" {
                let lit = style_enum_literal("justify-content", &s.justify_content)
                    .unwrap_or("CSS::JustifyContent::FlexStart");
                lines.push(format!("{ind}.justifyContent = {lit};"));
            }
            if s.align_items != "stretch" {
                let lit = style_enum_literal("align-items", &s.align_items)
                    .unwrap_or("CSS::AlignItems::Stretch");
                lines.push(format!("{ind}.alignItems = {lit};"));
            }
            if s.align_content != "normal" {
                let lit = keyword_literal("alignContent", &s.align_content).unwrap();
                lines.push(format!("{ind}.alignContent = {lit};"));
            }
            if s.justify_items != "normal" {
                let lit = keyword_literal("justifyItems", &s.justify_items).unwrap();
                lines.push(format!("{ind}.justifyItems = {lit};"));
            }
        }
        if s.justify_self != "auto" {
            let lit = keyword_literal("justifySelf", &s.justify_self).unwrap();
            lines.push(format!("{ind}.justifySelf = {lit};"));
        }
        if s.align_self != "auto" {
            if is_grid {
                if let Some(lit) = style_enum_literal("align-self", &s.align_self) {
                    lines.push(format!("{ind}.alignSelf = {lit};"));
                }
            } else if let Some(lit) = keyword_literal("alignSelf", &s.align_self) {
                lines.push(format!("{ind}.alignSelf = {lit};"));
            }
        }
        if s.grid_col_start != morph_ir::GridLine::Auto
            || s.grid_col_end != morph_ir::GridLine::Auto
        {
            lines.push(format!(
                "{ind}.gridColumn = \"{} / {}\";",
                grid_line_to_css(&s.grid_col_start),
                grid_line_to_css(&s.grid_col_end)
            ));
        }
        if s.grid_row_start != morph_ir::GridLine::Auto
            || s.grid_row_end != morph_ir::GridLine::Auto
        {
            lines.push(format!(
                "{ind}.gridRow = \"{} / {}\";",
                grid_line_to_css(&s.grid_row_start),
                grid_line_to_css(&s.grid_row_end)
            ));
        }
        if let Some(area) = &s.grid_area {
            lines.push(format!("{ind}.gridArea = \"{}\";", area.replace('"', "\\\"")));
        }
        if let Some(g) = s.row_gap {
            lines.extend(emit_length(&format!("{ind}.rowGap"), g));
            lines.push(format!("{ind}.rowGapSet = true;"));
        }
        if let Some(g) = s.column_gap {
            lines.extend(emit_length(&format!("{ind}.columnGap"), g));
            lines.push(format!("{ind}.columnGapSet = true;"));
        }
    }

    // ── POSITION ──
    if features.contains("position") {
        if let Some(v) = s.left {
            lines.extend(emit_length(&format!("{ind}.left"), v));
        }
        if let Some(v) = s.right {
            lines.extend(emit_length(&format!("{ind}.right"), v));
        }
        if let Some(v) = s.top {
            lines.extend(emit_length(&format!("{ind}.top"), v));
        }
        if let Some(v) = s.bottom {
            lines.extend(emit_length(&format!("{ind}.bottom"), v));
        }
    }

    // ── ZINDEX ──
    if features.contains("zindex") {
        if let Some(z) = s.z_index {
            lines.push(format!("{ind}.zIndex = {z};"));
            lines.push(format!("{ind}.zIndexSet = true;"));
        }
    }

    // ── OPACITY ──
    if features.contains("opacity") && (s.opacity - 1.0).abs() > f32::EPSILON {
        lines.push(format!("{ind}.opacity = {};", fmt(s.opacity)));
    }

    // ── CURSOR ──
    if features.contains("cursor") && s.cursor != "default" && !s.cursor.is_empty() {
        let lit = keyword_literal("cursor", &s.cursor).unwrap();
        lines.push(format!("{ind}.cursor = {lit};"));
    }

    // ── BORDER ──
    if features.contains("border") {
        // Shorthand
        if !s.border_width.is_zero() {
            lines.extend(emit_length(&format!("{ind}.borderWidth"), s.border_width));
        }
        if s.border_color != [0.0, 0.0, 0.0, 1.0] {
            lines.push(format!("{ind}.borderColor[0] = {:.4}f;", s.border_color[0]));
            lines.push(format!("{ind}.borderColor[1] = {:.4}f;", s.border_color[1]));
            lines.push(format!("{ind}.borderColor[2] = {:.4}f;", s.border_color[2]));
            lines.push(format!("{ind}.borderColor[3] = {:.4}f;", s.border_color[3]));
        }
        if s.border_style != "none" && !s.border_style.is_empty() {
            let lit = keyword_literal("borderStyle", &s.border_style).unwrap();
            lines.push(format!("{ind}.borderStyle = {lit};"));
        }
        // Per-side widths
        if let Some(v) = s.border_top_width {
            lines.extend(emit_length(&format!("{ind}.borderTopWidth"), v));
        }
        if let Some(v) = s.border_right_width {
            lines.extend(emit_length(&format!("{ind}.borderRightWidth"), v));
        }
        if let Some(v) = s.border_bottom_width {
            lines.extend(emit_length(&format!("{ind}.borderBottomWidth"), v));
        }
        if let Some(v) = s.border_left_width {
            lines.extend(emit_length(&format!("{ind}.borderLeftWidth"), v));
        }
        // Per-side colors
        if let Some(c) = s.border_top_color {
            lines.push(format!("{ind}.borderTopColor[0] = {:.4}f;", c[0]));
            lines.push(format!("{ind}.borderTopColor[1] = {:.4}f;", c[1]));
            lines.push(format!("{ind}.borderTopColor[2] = {:.4}f;", c[2]));
            lines.push(format!("{ind}.borderTopColor[3] = {:.4}f;", c[3]));
        }
        if let Some(c) = s.border_right_color {
            lines.push(format!("{ind}.borderRightColor[0] = {:.4}f;", c[0]));
            lines.push(format!("{ind}.borderRightColor[1] = {:.4}f;", c[1]));
            lines.push(format!("{ind}.borderRightColor[2] = {:.4}f;", c[2]));
            lines.push(format!("{ind}.borderRightColor[3] = {:.4}f;", c[3]));
        }
        if let Some(c) = s.border_bottom_color {
            lines.push(format!("{ind}.borderBottomColor[0] = {:.4}f;", c[0]));
            lines.push(format!("{ind}.borderBottomColor[1] = {:.4}f;", c[1]));
            lines.push(format!("{ind}.borderBottomColor[2] = {:.4}f;", c[2]));
            lines.push(format!("{ind}.borderBottomColor[3] = {:.4}f;", c[3]));
        }
        if let Some(c) = s.border_left_color {
            lines.push(format!("{ind}.borderLeftColor[0] = {:.4}f;", c[0]));
            lines.push(format!("{ind}.borderLeftColor[1] = {:.4}f;", c[1]));
            lines.push(format!("{ind}.borderLeftColor[2] = {:.4}f;", c[2]));
            lines.push(format!("{ind}.borderLeftColor[3] = {:.4}f;", c[3]));
        }
        // Per-side styles
        if let Some(ref st) = s.border_top_style {
            if let Some(lit) = keyword_literal("borderTopStyle", st) {
                lines.push(format!("{ind}.borderTopStyle = {lit};"));
            }
        }
        if let Some(ref st) = s.border_right_style {
            if let Some(lit) = keyword_literal("borderRightStyle", st) {
                lines.push(format!("{ind}.borderRightStyle = {lit};"));
            }
        }
        if let Some(ref st) = s.border_bottom_style {
            if let Some(lit) = keyword_literal("borderBottomStyle", st) {
                lines.push(format!("{ind}.borderBottomStyle = {lit};"));
            }
        }
        if let Some(ref st) = s.border_left_style {
            if let Some(lit) = keyword_literal("borderLeftStyle", st) {
                lines.push(format!("{ind}.borderLeftStyle = {lit};"));
            }
        }
        // border-image
        if let Some(ref img) = s.border_image {
            if !img.is_empty() {
                lines.push(format!("{ind}.borderImageEnabled = true;"));
                // Check if it's a gradient
                if img.contains("linear-gradient")
                    || img.contains("radial-gradient")
                    || img.contains("conic-gradient")
                {
                    lines.push(format!("{ind}.borderImageIsGradient = true;"));
                    // Try to extract slice
                    if let Some(slice_pos) = img.rfind(' ') {
                        if let Ok(slice) = img[slice_pos + 1..].parse::<f32>() {
                            lines.push(format!("{ind}.borderImageSlice = {};", fmt(slice)));
                        } else {
                            lines.push(format!("{ind}.borderImageSlice = 1.0f;"));
                        }
                    }
                }
            }
        }
        if let Some(slice) = s.border_image_slice {
            lines.push(format!("{ind}.borderImageSlice = {};", fmt(slice)));
        }
    }

    // ── SCROLL ──
    if features.contains("scroll") {
        if s.scrollbar_width != 8.0 {
            lines.push(format!("{ind}.scrollbarWidth = {};", fmt(s.scrollbar_width)));
        }
        if s.scrollbar_track_color != [0.85, 0.85, 0.85, 0.0] {
            lines.push(format!(
                "{ind}.scrollbarTrackColor[0] = {:.4}f;",
                s.scrollbar_track_color[0]
            ));
            lines.push(format!(
                "{ind}.scrollbarTrackColor[1] = {:.4}f;",
                s.scrollbar_track_color[1]
            ));
            lines.push(format!(
                "{ind}.scrollbarTrackColor[2] = {:.4}f;",
                s.scrollbar_track_color[2]
            ));
            lines.push(format!(
                "{ind}.scrollbarTrackColor[3] = {:.4}f;",
                s.scrollbar_track_color[3]
            ));
        }
        if s.scrollbar_thumb_color != [0.5, 0.5, 0.5, 0.6] {
            lines.push(format!(
                "{ind}.scrollbarThumbColor[0] = {:.4}f;",
                s.scrollbar_thumb_color[0]
            ));
            lines.push(format!(
                "{ind}.scrollbarThumbColor[1] = {:.4}f;",
                s.scrollbar_thumb_color[1]
            ));
            lines.push(format!(
                "{ind}.scrollbarThumbColor[2] = {:.4}f;",
                s.scrollbar_thumb_color[2]
            ));
            lines.push(format!(
                "{ind}.scrollbarThumbColor[3] = {:.4}f;",
                s.scrollbar_thumb_color[3]
            ));
        }
        if s.scrollbar_border_radius != 4.0 {
            lines
                .push(format!("{ind}.scrollbarBorderRadius = {};", fmt(s.scrollbar_border_radius)));
        }
        if s.scroll_behavior_smooth {
            lines.push(format!("{ind}.scrollBehaviorSmooth = true;"));
        }
    }

    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n")
    }
}

/// Emit border-image delta lines for a hover/active style object.
/// Mirrors the base `set_style` border-image block, but only for fields
/// that differ from the base style so untouched state stays unset.
fn emit_border_image_delta(hv: &str, s: &IRStyle, base: &IRStyle, gradient: bool) -> Vec<String> {
    let mut o = Vec::new();
    if s.border_image != base.border_image {
        match &s.border_image {
            Some(img) if !img.is_empty() => {
                o.push(format!("{hv}->borderImageEnabled = true;"));
                if img.contains("linear-gradient")
                    || img.contains("radial-gradient")
                    || img.contains("conic-gradient")
                {
                    o.push(format!("{hv}->borderImageIsGradient = true;"));
                    if let Some(slice_pos) = img.rfind(' ') {
                        if let Ok(slice) = img[slice_pos + 1..].parse::<f32>() {
                            o.push(format!("{hv}->borderImageSlice = {};", fmt(slice)));
                        } else {
                            o.push(format!("{hv}->borderImageSlice = 1.0f;"));
                        }
                    }
                } else {
                    o.push(format!("{hv}->borderImageIsGradient = false;"));
                }
            }
            _ => {
                o.push(format!("{hv}->borderImageEnabled = false;"));
                o.push(format!("{hv}->borderImageIsGradient = false;"));
            }
        }
    }
    if s.border_image_slice != base.border_image_slice {
        match s.border_image_slice {
            Some(v) => o.push(format!("{hv}->borderImageSlice = {};", fmt(v))),
            None => o.push(format!("{hv}->borderImageSlice = 1.0f;")),
        }
    }
    if gradient && s.border_gradient != base.border_gradient {
        o.push(format!("{hv}->borderGradientSet = true;"));
        match &s.border_gradient {
            Some(g) => o.extend(emit_gradient(&format!("{hv}->borderGradient."), g)),
            None => o.push(format!("{hv}->borderGradient.enabled = false;")),
        }
    }
    o
}

/// Emit `text-shadow` layers into the fixed-size text paint payload.
fn emit_text_shadows(access: &str, shadows: Option<&[morph_ir::IRTextShadow]>) -> Vec<String> {
    let mut o = Vec::new();
    let list = shadows.unwrap_or(&[]);
    o.push(format!("{access}textShadowSet = true;"));
    o.push(format!("{access}textShadowCount = {};", list.len()));
    for (i, shadow) in list.iter().enumerate() {
        let base = format!("{access}textShadows[{i}]");
        o.extend(emit_length(&format!("{base}.offsetX"), shadow.offset_x));
        o.extend(emit_length(&format!("{base}.offsetY"), shadow.offset_y));
        o.extend(emit_length(&format!("{base}.blur"), shadow.blur));
        if let Some(c) = shadow.color {
            o.push(format!("{base}.hasColor = true;"));
            o.push(format!("{base}.color[0] = {:.4}f;", c[0]));
            o.push(format!("{base}.color[1] = {:.4}f;", c[1]));
            o.push(format!("{base}.color[2] = {:.4}f;", c[2]));
            o.push(format!("{base}.color[3] = {:.4}f;", c[3]));
        } else {
            o.push(format!("{base}.hasColor = false;"));
        }
    }
    o
}

/// Extra properties that participate in `:hover` / `:active` deltas.
fn emit_interactive_extra(
    hv: &str,
    s: &IRStyle,
    base: &IRStyle,
    features: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut o = Vec::new();
    if features.contains("outline")
        && (s.outline_style != base.outline_style
            || s.outline_width != base.outline_width
            || s.outline_color != base.outline_color
            || s.outline_color_current != base.outline_color_current
            || s.outline_offset != base.outline_offset)
    {
        // The runtime replaces the whole OutlineStyle, so merge every
        // unset hover field from the base style. A hover rule that only
        // changes color must not reset width/style/offset.
        let width = s.outline_width.or(base.outline_width);
        let outline_style = s.outline_style.as_ref().or(base.outline_style.as_ref());
        let color_current = if s.outline_color.is_some() {
            false
        } else if s.outline_color_current {
            true
        } else {
            // Unset in IR/runtime means the CSS initial currentcolor.
            base.outline_color.is_none()
        };
        let color = if s.outline_color.is_some() {
            s.outline_color
        } else if !color_current {
            base.outline_color
        } else {
            None
        };
        let offset = s.outline_offset.or(base.outline_offset);
        o.push(format!("{hv}->outlineSet = true;"));
        if let Some(v) = width {
            o.extend(emit_length(&format!("{hv}->outlineWidth"), v));
        }
        o.push(format!("{hv}->outlineColorCurrent = {color_current};"));
        if !color_current {
            if let Some(c) = color {
                o.push(format!("{hv}->outlineColor[0] = {:.4}f;", c[0]));
                o.push(format!("{hv}->outlineColor[1] = {:.4}f;", c[1]));
                o.push(format!("{hv}->outlineColor[2] = {:.4}f;", c[2]));
                o.push(format!("{hv}->outlineColor[3] = {:.4}f;", c[3]));
            }
        }
        if let Some(style) = outline_style {
            if let Some(lit) = keyword_literal("borderStyle", style) {
                o.push(format!("{hv}->outlineStyle = {lit};"));
            }
        }
        if let Some(v) = offset {
            o.extend(emit_length(&format!("{hv}->outlineOffset"), v));
        }
    }
    if s.letter_spacing != base.letter_spacing {
        if let Some(v) = s.letter_spacing {
            o.push(format!("{hv}->letterSpacingSet = true;"));
            if !v.is_zero() {
                o.extend(emit_length(&format!("{hv}->letterSpacing"), v));
            }
        }
    }
    // Only a hover rule that actually declares text-shadow overrides the
    // base list. A hover rule for another property leaves the base shadows
    // alone (None here means "not declared", not "none").
    if features.contains("textshadow") && s.text_shadows.is_some() {
        o.extend(emit_text_shadows(&format!("{hv}->"), s.text_shadows.as_deref()));
    }
    o
}

/// Emit `node->hoverStyle = new MorphStyle(); ...` delta overrides.
/// Returns "" when there is no hover_style.
/// Grid delta overrides for `:hover` / `:active` (snap semantics: grid
/// tracks re-resolve discretely like `display`/`position`).
fn emit_grid_delta(
    hv: &str,
    s: &IRStyle,
    base: &IRStyle,
    features: &std::collections::HashSet<String>,
) -> Vec<String> {
    use morph_ir::{grid_areas_to_css, grid_line_to_css, track_list_to_css};
    let mut o: Vec<String> = Vec::new();
    if !features.contains("grid") {
        return o;
    }
    let css = |list: &Option<morph_ir::GridTrackList>| -> String {
        list.as_ref().map_or(String::new(), |l| track_list_to_css(l).replace('"', "\\\""))
    };
    if css(&s.grid_template_columns) != css(&base.grid_template_columns)
        && s.grid_template_columns.is_some()
    {
        o.push(format!("{hv}->gridTemplateColumns = \"{}\";", css(&s.grid_template_columns)));
    }
    if css(&s.grid_template_rows) != css(&base.grid_template_rows) && s.grid_template_rows.is_some()
    {
        o.push(format!("{hv}->gridTemplateRows = \"{}\";", css(&s.grid_template_rows)));
    }
    if css(&s.grid_auto_columns) != css(&base.grid_auto_columns) && s.grid_auto_columns.is_some() {
        o.push(format!("{hv}->gridAutoColumns = \"{}\";", css(&s.grid_auto_columns)));
    }
    if css(&s.grid_auto_rows) != css(&base.grid_auto_rows) && s.grid_auto_rows.is_some() {
        o.push(format!("{hv}->gridAutoRows = \"{}\";", css(&s.grid_auto_rows)));
    }
    if s.grid_auto_flow != base.grid_auto_flow {
        let lit = match s.grid_auto_flow {
            morph_ir::GridAutoFlow::Row => "CSS::GridAutoFlow::Row",
            morph_ir::GridAutoFlow::Column => "CSS::GridAutoFlow::Column",
            morph_ir::GridAutoFlow::RowDense => "CSS::GridAutoFlow::RowDense",
            morph_ir::GridAutoFlow::ColumnDense => "CSS::GridAutoFlow::ColumnDense",
        };
        o.push(format!("{hv}->gridAutoFlow = {lit};"));
    }
    let areas_css = |a: &Option<Vec<morph_ir::GridArea>>, c: usize, r: usize| -> String {
        a.as_ref().map_or(String::new(), |list| grid_areas_to_css(list, c, r).replace('"', "\\\""))
    };
    if areas_css(&s.grid_template_areas, s.grid_area_cols, s.grid_area_rows)
        != areas_css(&base.grid_template_areas, base.grid_area_cols, base.grid_area_rows)
        && s.grid_template_areas.is_some()
    {
        o.push(format!(
            "{hv}->gridTemplateAreas = \"{}\";",
            areas_css(&s.grid_template_areas, s.grid_area_cols, s.grid_area_rows)
        ));
    }
    if (s.grid_col_start != base.grid_col_start || s.grid_col_end != base.grid_col_end)
        && (s.grid_col_start != morph_ir::GridLine::Auto
            || s.grid_col_end != morph_ir::GridLine::Auto)
    {
        o.push(format!(
            "{hv}->gridColumn = \"{} / {}\";",
            grid_line_to_css(&s.grid_col_start),
            grid_line_to_css(&s.grid_col_end)
        ));
    }
    if (s.grid_row_start != base.grid_row_start || s.grid_row_end != base.grid_row_end)
        && (s.grid_row_start != morph_ir::GridLine::Auto
            || s.grid_row_end != morph_ir::GridLine::Auto)
    {
        o.push(format!(
            "{hv}->gridRow = \"{} / {}\";",
            grid_line_to_css(&s.grid_row_start),
            grid_line_to_css(&s.grid_row_end)
        ));
    }
    if s.grid_area != base.grid_area {
        if let Some(area) = &s.grid_area {
            o.push(format!("{hv}->gridArea = \"{}\";", area.replace('"', "\\\"")));
        }
    }
    if s.row_gap != base.row_gap {
        if let Some(g) = s.row_gap {
            o.extend(emit_length(&format!("{hv}->rowGap"), g));
            o.push(format!("{hv}->rowGapSet = true;"));
        }
    }
    if s.column_gap != base.column_gap {
        if let Some(g) = s.column_gap {
            o.extend(emit_length(&format!("{hv}->columnGap"), g));
            o.push(format!("{hv}->columnGapSet = true;"));
        }
    }
    if s.align_content != base.align_content && s.align_content != "normal" {
        if let Some(lit) = style_enum_literal("align-content", &s.align_content) {
            o.push(format!("{hv}->alignContent = {lit};"));
        }
    }
    if s.justify_items != base.justify_items && s.justify_items != "normal" {
        if let Some(lit) = style_enum_literal("justify-items", &s.justify_items) {
            o.push(format!("{hv}->justifyItems = {lit};"));
        }
    }
    if s.justify_self != base.justify_self && s.justify_self != "auto" {
        if let Some(lit) = style_enum_literal("justify-self", &s.justify_self) {
            o.push(format!("{hv}->justifySelf = {lit};"));
        }
    }
    o
}

/// Shared delta emitter for the interactive state layers (`:hover` and
/// `:active`).
///
/// Both states are sparse overlays on top of the active base/media variant, so
/// they must support exactly the same property set. Keeping one emitter here
/// prevents hover-only or active-only gaps (for example the grid gap flags).
/// Base and media styles use `set_style_at` instead: those are complete style
/// snapshots, not deltas.
fn emit_state_delta(
    node: &IRNode,
    state: &str,
    s: &IRStyle,
    indent: &str,
    features: &std::collections::HashSet<String>,
) -> String {
    let base = &node.style;
    let hv = format!("{}->{}", node.node_id, state);
    let mut o: Vec<String> = Vec::new();
    o.extend(emit_grid_delta(&hv, s, base, features));
    if s.bg_color != [0.0, 0.0, 0.0, 0.0] && s.bg_color != base.bg_color {
        o.push(format!("{hv}->bgColor[0] = {:.4}f;", s.bg_color[0]));
        o.push(format!("{hv}->bgColor[1] = {:.4}f;", s.bg_color[1]));
        o.push(format!("{hv}->bgColor[2] = {:.4}f;", s.bg_color[2]));
        o.push(format!("{hv}->bgColor[3] = {:.4}f;", s.bg_color[3]));
    }
    if features.contains("gradient") && s.bg_gradient != base.bg_gradient {
        o.push(format!("{hv}->bgGradientSet = true;"));
        match &s.bg_gradient {
            Some(g) => o.extend(emit_gradient(&format!("{hv}->bgGradient."), g)),
            None => o.push(format!("{hv}->bgGradient.enabled = false;")),
        }
    }
    if features.contains("shadow") && s.box_shadows != base.box_shadows {
        o.extend(emit_box_shadows(&format!("{hv}->"), &s.box_shadows));
    }
    o.extend(emit_interactive_extra(&hv, s, base, features));
    if s.color != [0.0, 0.0, 0.0, 1.0] && s.color != base.color {
        o.push(format!("{hv}->color[0] = {:.4}f;", s.color[0]));
        o.push(format!("{hv}->color[1] = {:.4}f;", s.color[1]));
        o.push(format!("{hv}->color[2] = {:.4}f;", s.color[2]));
    }
    if s.border_color != [0.0, 0.0, 0.0, 1.0] && s.border_color != base.border_color {
        o.push(format!("{hv}->borderColor[0] = {:.4}f;", s.border_color[0]));
        o.push(format!("{hv}->borderColor[1] = {:.4}f;", s.border_color[1]));
        o.push(format!("{hv}->borderColor[2] = {:.4}f;", s.border_color[2]));
        o.push(format!("{hv}->borderColor[3] = {:.4}f;", s.border_color[3]));
    }
    if !s.border_radius.is_zero() && s.border_radius != base.border_radius {
        o.extend(emit_length(&format!("{hv}->borderRadius"), s.border_radius));
    }
    if s.border_top_left_radius != base.border_top_left_radius {
        if let Some(v) = s.border_top_left_radius {
            o.extend(emit_length(&format!("{hv}->borderTopLeftRadius"), v));
        } else {
            o.push(format!("{hv}->borderTopLeftRadius.value = -1e9f;"));
            o.push(format!("{hv}->borderTopLeftRadius.unit = LengthUnit::Px;"));
        }
    }
    if s.border_top_right_radius != base.border_top_right_radius {
        if let Some(v) = s.border_top_right_radius {
            o.extend(emit_length(&format!("{hv}->borderTopRightRadius"), v));
        } else {
            o.push(format!("{hv}->borderTopRightRadius.value = -1e9f;"));
            o.push(format!("{hv}->borderTopRightRadius.unit = LengthUnit::Px;"));
        }
    }
    if s.border_bottom_right_radius != base.border_bottom_right_radius {
        if let Some(v) = s.border_bottom_right_radius {
            o.extend(emit_length(&format!("{hv}->borderBottomRightRadius"), v));
        } else {
            o.push(format!("{hv}->borderBottomRightRadius.value = -1e9f;"));
            o.push(format!("{hv}->borderBottomRightRadius.unit = LengthUnit::Px;"));
        }
    }
    if s.border_bottom_left_radius != base.border_bottom_left_radius {
        if let Some(v) = s.border_bottom_left_radius {
            o.extend(emit_length(&format!("{hv}->borderBottomLeftRadius"), v));
        } else {
            o.push(format!("{hv}->borderBottomLeftRadius.value = -1e9f;"));
            o.push(format!("{hv}->borderBottomLeftRadius.unit = LengthUnit::Px;"));
        }
    }
    if !s.border_width.is_zero() && s.border_width != base.border_width {
        o.extend(emit_length(&format!("{hv}->borderWidth"), s.border_width));
    }
    // Per-side border widths
    if s.border_top_width != base.border_top_width {
        if let Some(v) = s.border_top_width {
            o.extend(emit_length(&format!("{hv}->borderTopWidth"), v));
        } else {
            o.push(format!("{hv}->borderTopWidth.value = -1e9f;"));
            o.push(format!("{hv}->borderTopWidth.unit = LengthUnit::Px;"));
        }
    }
    if s.border_right_width != base.border_right_width {
        if let Some(v) = s.border_right_width {
            o.extend(emit_length(&format!("{hv}->borderRightWidth"), v));
        } else {
            o.push(format!("{hv}->borderRightWidth.value = -1e9f;"));
            o.push(format!("{hv}->borderRightWidth.unit = LengthUnit::Px;"));
        }
    }
    if s.border_bottom_width != base.border_bottom_width {
        if let Some(v) = s.border_bottom_width {
            o.extend(emit_length(&format!("{hv}->borderBottomWidth"), v));
        } else {
            o.push(format!("{hv}->borderBottomWidth.value = -1e9f;"));
            o.push(format!("{hv}->borderBottomWidth.unit = LengthUnit::Px;"));
        }
    }
    if s.border_left_width != base.border_left_width {
        if let Some(v) = s.border_left_width {
            o.extend(emit_length(&format!("{hv}->borderLeftWidth"), v));
        } else {
            o.push(format!("{hv}->borderLeftWidth.value = -1e9f;"));
            o.push(format!("{hv}->borderLeftWidth.unit = LengthUnit::Px;"));
        }
    }
    // Per-side border colors
    if s.border_top_color != base.border_top_color {
        if let Some(c) = s.border_top_color {
            o.push(format!("{hv}->borderTopColor[0] = {:.4}f;", c[0]));
            o.push(format!("{hv}->borderTopColor[1] = {:.4}f;", c[1]));
            o.push(format!("{hv}->borderTopColor[2] = {:.4}f;", c[2]));
            o.push(format!("{hv}->borderTopColor[3] = {:.4}f;", c[3]));
        } else {
            o.push(format!("{hv}->borderTopColor[0] = -1.0f;"));
            o.push(format!("{hv}->borderTopColor[1] = -1.0f;"));
            o.push(format!("{hv}->borderTopColor[2] = -1.0f;"));
            o.push(format!("{hv}->borderTopColor[3] = -1.0f;"));
        }
    }
    if s.border_right_color != base.border_right_color {
        if let Some(c) = s.border_right_color {
            o.push(format!("{hv}->borderRightColor[0] = {:.4}f;", c[0]));
            o.push(format!("{hv}->borderRightColor[1] = {:.4}f;", c[1]));
            o.push(format!("{hv}->borderRightColor[2] = {:.4}f;", c[2]));
            o.push(format!("{hv}->borderRightColor[3] = {:.4}f;", c[3]));
        } else {
            o.push(format!("{hv}->borderRightColor[0] = -1.0f;"));
            o.push(format!("{hv}->borderRightColor[1] = -1.0f;"));
            o.push(format!("{hv}->borderRightColor[2] = -1.0f;"));
            o.push(format!("{hv}->borderRightColor[3] = -1.0f;"));
        }
    }
    if s.border_bottom_color != base.border_bottom_color {
        if let Some(c) = s.border_bottom_color {
            o.push(format!("{hv}->borderBottomColor[0] = {:.4}f;", c[0]));
            o.push(format!("{hv}->borderBottomColor[1] = {:.4}f;", c[1]));
            o.push(format!("{hv}->borderBottomColor[2] = {:.4}f;", c[2]));
            o.push(format!("{hv}->borderBottomColor[3] = {:.4}f;", c[3]));
        } else {
            o.push(format!("{hv}->borderBottomColor[0] = -1.0f;"));
            o.push(format!("{hv}->borderBottomColor[1] = -1.0f;"));
            o.push(format!("{hv}->borderBottomColor[2] = -1.0f;"));
            o.push(format!("{hv}->borderBottomColor[3] = -1.0f;"));
        }
    }
    if s.border_left_color != base.border_left_color {
        if let Some(c) = s.border_left_color {
            o.push(format!("{hv}->borderLeftColor[0] = {:.4}f;", c[0]));
            o.push(format!("{hv}->borderLeftColor[1] = {:.4}f;", c[1]));
            o.push(format!("{hv}->borderLeftColor[2] = {:.4}f;", c[2]));
            o.push(format!("{hv}->borderLeftColor[3] = {:.4}f;", c[3]));
        } else {
            o.push(format!("{hv}->borderLeftColor[0] = -1.0f;"));
            o.push(format!("{hv}->borderLeftColor[1] = -1.0f;"));
            o.push(format!("{hv}->borderLeftColor[2] = -1.0f;"));
            o.push(format!("{hv}->borderLeftColor[3] = -1.0f;"));
        }
    }
    // Per-side border styles
    if s.border_top_style != base.border_top_style {
        if let Some(ref st) = s.border_top_style {
            if let Some(lit) = keyword_literal("borderTopStyle", st) {
                o.push(format!("{hv}->borderTopStyle = {lit};"));
            }
        } else {
            o.push(format!("{hv}->borderTopStyle = CSS::BorderStyle::None;"));
        }
    }
    if s.border_right_style != base.border_right_style {
        if let Some(ref st) = s.border_right_style {
            if let Some(lit) = keyword_literal("borderRightStyle", st) {
                o.push(format!("{hv}->borderRightStyle = {lit};"));
            }
        } else {
            o.push(format!("{hv}->borderRightStyle = CSS::BorderStyle::None;"));
        }
    }
    if s.border_bottom_style != base.border_bottom_style {
        if let Some(ref st) = s.border_bottom_style {
            if let Some(lit) = keyword_literal("borderBottomStyle", st) {
                o.push(format!("{hv}->borderBottomStyle = {lit};"));
            }
        } else {
            o.push(format!("{hv}->borderBottomStyle = CSS::BorderStyle::None;"));
        }
    }
    if s.border_left_style != base.border_left_style {
        if let Some(ref st) = s.border_left_style {
            if let Some(lit) = keyword_literal("borderLeftStyle", st) {
                o.push(format!("{hv}->borderLeftStyle = {lit};"));
            }
        } else {
            o.push(format!("{hv}->borderLeftStyle = CSS::BorderStyle::None;"));
        }
    }
    if s.border_style != "none" && !s.border_style.is_empty() && s.border_style != base.border_style
    {
        let lit = keyword_literal("borderStyle", &s.border_style).unwrap();
        o.push(format!("{hv}->borderStyle = {lit};"));
    }
    o.extend(emit_border_image_delta(&hv, s, base, features.contains("gradient")));
    if s.padding.iter().any(|v| !v.is_zero()) && s.padding != base.padding {
        for i in 0..4 {
            o.extend(emit_length(&format!("{hv}->padding[{i}]"), s.padding[i]));
        }
    }
    if s.font_size != Length::Px(16.0) && s.font_size != base.font_size {
        o.extend(emit_length(&format!("{hv}->fontSize"), s.font_size));
    }
    if s.font_weight != "normal" && !s.font_weight.is_empty() && s.font_weight != base.font_weight {
        let lit = keyword_literal("fontWeight", &s.font_weight).unwrap();
        o.push(format!("{hv}->fontWeight = {lit};"));
    }
    if s.width.is_some() && s.width != base.width {
        if let Some(w) = s.width {
            o.extend(emit_length(&format!("{hv}->explicitWidth"), w));
        }
    }
    if s.height.is_some() && s.height != base.height {
        if let Some(h) = s.height {
            o.extend(emit_length(&format!("{hv}->explicitHeight"), h));
        }
    }
    if s.display != "block" && s.display != base.display {
        // Unknown values behave as the default everywhere; emit it
        // explicitly so diffs against non-default bases still reset.
        let lit = style_enum_literal("display", &s.display).unwrap_or("CSS::Display::Block");
        o.push(format!("{hv}->display = {lit};"));
    }
    if s.overflow_x != "visible" && s.overflow_x != base.overflow_x {
        let lit = keyword_literal("overflow-x", &s.overflow_x).unwrap();
        o.push(format!("{hv}->overflowX = {lit};"));
    }
    if s.overflow_y != "visible" && s.overflow_y != base.overflow_y {
        let lit = keyword_literal("overflow-y", &s.overflow_y).unwrap();
        o.push(format!("{hv}->overflowY = {lit};"));
    }
    if s.position != "static" && s.position != base.position {
        let lit = style_enum_literal("position", &s.position).unwrap_or("CSS::Position::Static");
        o.push(format!("{hv}->position = {lit};"));
    }
    if s.box_sizing != "content-box" && s.box_sizing != base.box_sizing {
        let lit = keyword_literal("boxSizing", &s.box_sizing).unwrap();
        o.push(format!("{hv}->boxSizing = {lit};"));
    }
    if features.contains("flex") {
        if s.flex_dir != "row" && s.flex_dir != base.flex_dir {
            let lit = keyword_literal("flexDirection", &s.flex_dir).unwrap();
            o.push(format!("{hv}->flexDirection = {lit};"));
        }
        if !s.gap.is_zero() && s.gap != base.gap {
            o.extend(emit_length(&format!("{hv}->gap"), s.gap));
        }
        if s.justify_content != "flex-start" && s.justify_content != base.justify_content {
            let lit = keyword_literal("justifyContent", &s.justify_content).unwrap();
            o.push(format!("{hv}->justifyContent = {lit};"));
        }
        if s.align_items != "stretch" && s.align_items != base.align_items {
            let lit = keyword_literal("alignItems", &s.align_items).unwrap();
            o.push(format!("{hv}->alignItems = {lit};"));
        }
        if s.align_self != "auto" && s.align_self != base.align_self {
            let lit = keyword_literal("alignSelf", &s.align_self).unwrap();
            o.push(format!("{hv}->alignSelf = {lit};"));
        }
        if s.flex_wrap != "nowrap" && s.flex_wrap != base.flex_wrap {
            let lit = keyword_literal("flexWrap", &s.flex_wrap).unwrap();
            o.push(format!("{hv}->flexWrap = {lit};"));
        }
    }
    if features.contains("position") {
        if s.left.is_some() && s.left != base.left {
            if let Some(v) = s.left {
                o.extend(emit_length(&format!("{hv}->left"), v));
            }
        }
        if s.right.is_some() && s.right != base.right {
            if let Some(v) = s.right {
                o.extend(emit_length(&format!("{hv}->right"), v));
            }
        }
        if s.top.is_some() && s.top != base.top {
            if let Some(v) = s.top {
                o.extend(emit_length(&format!("{hv}->top"), v));
            }
        }
        if s.bottom.is_some() && s.bottom != base.bottom {
            if let Some(v) = s.bottom {
                o.extend(emit_length(&format!("{hv}->bottom"), v));
            }
        }
    }
    if features.contains("zindex") && s.z_index.is_some() && s.z_index != base.z_index {
        o.push(format!("{hv}->zIndex = {};", s.z_index.unwrap()));
        o.push(format!("{hv}->zIndexSet = true;"));
    }
    if features.contains("opacity")
        && (s.opacity - 1.0).abs() > f32::EPSILON
        && s.opacity != base.opacity
    {
        o.push(format!("{hv}->opacity = {};", fmt(s.opacity)));
    }
    if features.contains("cursor")
        && s.cursor != "default"
        && !s.cursor.is_empty()
        && s.cursor != base.cursor
    {
        let lit = keyword_literal("cursor", &s.cursor).unwrap();
        o.push(format!("{hv}->cursor = {lit};"));
    }
    if features.contains("transform") {
        if let Some(raw) = &s.transform_raw {
            if Some(raw) != base.transform_raw.as_ref() {
                let esc = raw.replace('\\', "\\\\").replace('"', "\\\"");
                o.push(format!("morph::setCssTransform(*{hv}, \"{esc}\", 0.0f, 0.0f);"));
            }
        } else if let Some(m) = s.transform_matrix {
            if s.transform_matrix != base.transform_matrix {
                o.push(format!("{hv}->transformSet = true;"));
                for (i, v) in m.iter().enumerate() {
                    o.push(format!("{hv}->matrix[{i}] = {};", fmt_precise(*v)));
                }
            }
        }
        if let (Some(or), Some(bor)) = (s.transform_origin_resolved, base.transform_origin_resolved)
        {
            if or != bor {
                o.push(format!("{hv}->originSet = true;"));
                o.push(format!("{hv}->originX = {};", fmt_precise(or.0)));
                o.push(format!("{hv}->originY = {};", fmt_precise(or.1)));
            }
        }
    }
    if o.is_empty() {
        return String::new();
    }
    let mut lines = vec![format!("{} = new MorphStyle(); // delta only", hv)];
    for l in o {
        lines.push(format!("{indent}{l}"));
    }
    lines.join("\n")
}

fn emit_hover_style(
    node: &IRNode,
    indent: &str,
    features: &std::collections::HashSet<String>,
    _alloc: bool,
) -> String {
    let Some(s) = &node.hover_style else {
        return String::new();
    };
    emit_state_delta(node, "hoverStyle", s, indent, features)
}

fn emit_active_style(
    node: &IRNode,
    indent: &str,
    features: &std::collections::HashSet<String>,
) -> String {
    let Some(s) = &node.active_style else {
        return String::new();
    };
    emit_state_delta(node, "activeStyle", s, indent, features)
}

fn emit_transition(node: &IRNode, indent: &str) -> String {
    if node.transition_duration <= 0.0 {
        return String::new();
    }
    let easing = match node.transition_easing.as_str() {
        "linear" => "Easing::Linear",
        "ease-in" => "Easing::EaseIn",
        "ease-out" => "Easing::EaseOut",
        _ => "Easing::EaseInOut",
    };
    format!(
        "{}{}->m_transitionDuration = {};\n{}{}->m_transitionEasing = {};",
        indent,
        node.node_id,
        fmt(node.transition_duration),
        indent,
        node.node_id,
        easing
    )
}

fn anim_easing(a: &morph_ir::IRAnimation) -> &'static str {
    match a.easing.as_str() {
        "linear" => "Easing::Linear",
        "ease-in" => "Easing::EaseIn",
        "ease-out" => "Easing::EaseOut",
        _ => "Easing::EaseInOut",
    }
}
fn anim_direction(a: &morph_ir::IRAnimation) -> &'static str {
    match a.direction.as_str() {
        "reverse" => "AnimDirection::Reverse",
        "alternate" => "AnimDirection::Alternate",
        "alternate-reverse" => "AnimDirection::AlternateReverse",
        _ => "AnimDirection::Normal",
    }
}
fn anim_fill(a: &morph_ir::IRAnimation) -> &'static str {
    match a.fill_mode.as_str() {
        "forwards" => "AnimFillMode::Forwards",
        "backwards" => "AnimFillMode::Backwards",
        "both" => "AnimFillMode::Both",
        _ => "AnimFillMode::None",
    }
}
fn anim_iterations(n: f32) -> String {
    if n < 0.0 {
        "-1.0f".into()
    } else {
        fmt(n)
    }
}

fn emit_animations(
    node: &IRNode,
    indent: &str,
    features: &std::collections::HashSet<String>,
) -> String {
    if !features.contains("animation") || node.animations.is_empty() {
        return String::new();
    }
    let prefix = format!("{}->style.animations", node.node_id);
    let mut lines = Vec::new();
    for a in &node.animations {
        let running = if a.play_state == "running" { "true" } else { "false" };
        lines.push(format!(
            "{}{prefix}.push_back(CssAnimation{{\"{}\", {}, {}, {}, {}, {}, {}, {}}});",
            indent,
            a.name,
            fmt(a.duration),
            anim_easing(a),
            fmt(a.delay),
            anim_iterations(a.iterations),
            anim_direction(a),
            anim_fill(a),
            running
        ));
    }
    lines.join("\n")
}

fn emit_hover_animations(
    node: &IRNode,
    indent: &str,
    features: &std::collections::HashSet<String>,
) -> String {
    if !features.contains("animation") || node.hover_animations.is_empty() {
        return String::new();
    }
    let mut lines = vec![];
    let hv = format!("{}->hoverStyle", node.node_id);
    for (i, a) in node.hover_animations.iter().enumerate() {
        let running = if a.play_state == "running" { "true" } else { "false" };
        if i == 0 {
            lines.push(format!("{indent}if (!{hv}) {hv} = new MorphStyle(); // delta only"));
        }
        lines.push(format!("{indent}{hv}->animations.push_back(CssAnimation{{\"{}\", {}, {}, {}, {}, {}, {}, {}}});",
            a.name, fmt(a.duration), anim_easing(a), fmt(a.delay),
            anim_iterations(a.iterations), anim_direction(a), anim_fill(a), running));
    }
    lines.join("\n")
}

/// True for `<input type="range">` nodes (the runtime's range mode).
pub(crate) fn node_type_is_range(node: &IRNode) -> bool {
    node.node_type == "input"
        && node.attrs.get("type").is_some_and(|t| t.trim().eq_ignore_ascii_case("range"))
}

/// CSS property → (C++ style field name, value type). Matches Python's
/// `_CSS_TO_STYLE_FIELD` in logic_emitter.py so reactive styles and
/// conditional-class effects write to the same C++ style fields.
/// CSS properties whose changes cannot affect any box geometry
/// (paint/compositor only). Effects touching only these mark
/// PaintDirty alone — paint marks never propagate SubtreeDirty, so
/// ancestors are not relaid out for hover/slider-fill/color changes.
/// Everything else is conservatively layout-affecting. Mirrors the
/// paint side of runtime `hasLayoutDiff` field coverage.
pub(crate) fn css_prop_is_paint_only(prop: &str) -> bool {
    matches!(
        prop,
        "color"
            | "background"
            | "background-color"
            | "background-image"
            | "background-size"
            | "background-position"
            | "background-repeat"
            | "accent-color"
            | "border-color"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "border-style"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-radius"
            | "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-right-radius"
            | "border-bottom-left-radius"
            | "opacity"
            | "box-shadow"
            | "outline-color"
            | "outline-style"
            | "outline-width"
            | "outline-offset"
            | "scrollbar-track-color"
            | "scrollbar-thumb-color"
            | "scrollbar-border-radius"
            | "scrollbar-width"
            | "text-decoration-color"
            | "text-shadow"
            | "fill"
            | "stroke"
            | "stroke-width"
            | "visibility"
            | "cursor"
            | "transform"
            | "translate"
            | "rotate"
            | "scale"
            | "filter"
            | "scroll-behavior"
    )
}

pub(crate) fn css_props_all_paint_only<'a>(mut props: impl Iterator<Item = &'a str>) -> bool {
    props.all(css_prop_is_paint_only)
}

pub(crate) fn css_to_style_field(css_prop: &str) -> Option<(&'static str, &'static str)> {
    Some(match css_prop {
        "background-color" => ("bgColor", "color"),
        "accent-color" => ("accentColor", "color"),
        "color" => ("color", "color"),
        "border-color" => ("borderColor", "color"),
        "list-style-type" => ("listStyleType", "string"),
        "list-style-position" => ("listStylePosition", "string"),
        "scrollbar-track-color" => ("scrollbarTrackColor", "color"),
        "scrollbar-thumb-color" => ("scrollbarThumbColor", "color"),
        "width" => ("explicitWidth", "length"),
        "min-width" => ("minWidth", "length"),
        "max-width" => ("maxWidth", "length"),
        "height" => ("explicitHeight", "length"),
        "min-height" => ("minHeight", "length"),
        "max-height" => ("maxHeight", "length"),
        "border-radius" => ("borderRadius", "length"),
        "font-size" => ("fontSize", "length"),
        "gap" => ("gap", "length"),
        "left" => ("left", "length"),
        "right" => ("right", "length"),
        "top" => ("top", "length"),
        "bottom" => ("bottom", "length"),
        "flex-grow" => ("flexGrow", "float"),
        "flex-shrink" => ("flexShrink", "float"),
        "scrollbar-width" => ("scrollbarWidth", "float"),
        "scrollbar-border-radius" => ("scrollbarBorderRadius", "float"),
        "scroll-behavior" => ("scrollBehaviorSmooth", "bool"),
        "border-width" => ("borderWidth", "length"),
        "z-index" => ("zIndex", "int"),
        "opacity" => ("opacity", "float"),
        "font-weight" => ("fontWeight", "string"),
        "text-align" => ("textAlign", "string"),
        "display" => ("display", "string"),
        "flex-direction" => ("flexDirection", "string"),
        "flex-wrap" => ("flexWrap", "string"),
        "justify-content" => ("justifyContent", "string"),
        "align-items" => ("alignItems", "string"),
        "align-self" => ("alignSelf", "string"),
        "cursor" => ("cursor", "string"),
        "border-style" => ("borderStyle", "string"),
        "box-sizing" => ("boxSizing", "string"),
        "overflow-x" => ("overflowX", "string"),
        "overflow-y" => ("overflowY", "string"),
        "position" => ("position", "string"),
        "flex-basis" => ("flexBasis", "string"),
        "transform" => ("transform", "transform"),
        "background" | "background-image" => ("bgGradient", "gradient"),
        _ => return None,
    })
}

/// Default/clean value per style field (used when resetting class-based styles).
pub(crate) fn css_field_reset(node_var: &str, field_name: &str, indent: &str) -> Vec<String> {
    if field_name == "transform" {
        return vec![format!("{indent}        morph::resetCssTransform({node_var}->style);")];
    }
    if field_name == "bgGradient" {
        return vec![format!("{indent}        {node_var}->style.bgGradient = BgGradient();")];
    }
    let prefix = format!("{node_var}->style.{field_name}");
    let lines: Vec<String> = match field_name {
        "bgColor" => vec!["[0] = 0.0000f;", "[1] = 0.0000f;", "[2] = 0.0000f;", "[3] = 0.0000f;"]
            .into_iter()
            .map(|s| format!("{indent}        {prefix}{s}"))
            .collect(),
        "color" | "borderColor" => {
            vec!["[0] = 0.0000f;", "[1] = 0.0000f;", "[2] = 0.0000f;", "[3] = 1.0000f;"]
                .into_iter()
                .map(|s| format!("{indent}        {prefix}{s}"))
                .collect()
        }
        "accentColor" => {
            let mut v: Vec<String> =
                ["[0] = 0.0000f;", "[1] = 0.0000f;", "[2] = 0.0000f;", "[3] = 0.0000f;"]
                    .into_iter()
                    .map(|s| format!("{indent}        {prefix}{s}"))
                    .collect();
            v.push(format!("{indent}        {node_var}->style.accentColorSet = false;"));
            v
        }
        "scrollbarTrackColor" => {
            vec!["[0] = 0.8500f;", "[1] = 0.8500f;", "[2] = 0.8500f;", "[3] = 0.0000f;"]
                .into_iter()
                .map(|s| format!("{indent}        {prefix}{s}"))
                .collect()
        }
        "scrollbarThumbColor" => {
            vec!["[0] = 0.5000f;", "[1] = 0.5000f;", "[2] = 0.5000f;", "[3] = 0.6000f;"]
                .into_iter()
                .map(|s| format!("{indent}        {prefix}{s}"))
                .collect()
        }
        "explicitWidth" | "explicitHeight" | "left" | "right" | "top" | "bottom" | "minWidth"
        | "maxWidth" | "minHeight" | "maxHeight" => {
            vec![
                format!("{indent}        {prefix}.value = -1e9f;"),
                format!("{indent}        {prefix}.unit = LengthUnit::Px;"),
            ]
        }
        "borderRadius" | "borderWidth" => {
            vec![
                format!("{indent}        {prefix}.value = 0.0f;"),
                format!("{indent}        {prefix}.unit = LengthUnit::Px;"),
            ]
        }
        "flexGrow" | "scrollbarWidth" => {
            vec![format!("{indent}        {prefix} = 0.0f;")]
        }
        "fontSize" => {
            vec![
                format!("{indent}        {prefix}.value = 16.0f;"),
                format!("{indent}        {prefix}.unit = LengthUnit::Px;"),
            ]
        }
        "gap" => {
            vec![
                format!("{indent}        {prefix}.value = 0.0f;"),
                format!("{indent}        {prefix}.unit = LengthUnit::Px;"),
            ]
        }
        "flexShrink" => vec![format!("{indent}        {prefix} = 1.0f;")],
        "scrollbarBorderRadius" => vec![format!("{indent}        {prefix} = 4.0f;")],
        "scrollBehaviorSmooth" => vec![format!("{indent}        {prefix} = false;")],
        "opacity" => vec![format!("{indent}        {prefix} = 1.0f;")],
        "zIndex" => vec![
            format!("{indent}        {prefix} = 0;"),
            format!("{indent}        {node_var}->style.zIndexSet = false;"),
        ],
        "fontWeight" => vec![format!("{indent}        {prefix} = CSS::FontWeight::Normal;")],
        "textAlign" => vec![format!("{indent}        {prefix} = CSS::TextAlign::Left;")],
        "display" => vec![format!("{indent}        {prefix} = CSS::Display::Block;")],
        "flexDirection" => vec![format!("{indent}        {prefix} = CSS::FlexDirection::Row;")],
        "flexWrap" => vec![format!("{indent}        {prefix} = CSS::FlexWrap::Nowrap;")],
        "justifyContent" => {
            vec![format!("{indent}        {prefix} = CSS::JustifyContent::FlexStart;")]
        }
        "alignItems" => vec![format!("{indent}        {prefix} = CSS::AlignItems::Stretch;")],
        "alignSelf" => vec![format!("{indent}        {prefix} = CSS::AlignSelf::Auto;")],
        "cursor" => vec![format!("{indent}        {prefix} = CSS::Cursor::Default;")],
        "borderStyle" => vec![format!("{indent}        {prefix} = CSS::BorderStyle::None;")],
        "boxSizing" => vec![format!("{indent}        {prefix} = CSS::BoxSizing::ContentBox;")],
        "overflowX" => vec![format!("{indent}        {prefix} = CSS::Overflow::Visible;")],
        "overflowY" => vec![format!("{indent}        {prefix} = CSS::Overflow::Visible;")],
        "position" => vec![format!("{indent}        {prefix} = CSS::Position::Static;")],
        "flexBasis" => vec![format!("{indent}        {prefix} = \"auto\";")],
        _ => vec![],
    };
    lines
}

/// Expand the CSS `flex` shorthand into grow/shrink/basis assignments.
/// Mirrors `parse_flex_shorthand` in the IR builder (single number means
/// grow with `0%` basis; `none`/`auto`/`initial` are keywords).
fn flex_shorthand_to_cpp(node_var: &str, css_val: &str, indent: &str) -> Vec<String> {
    let prefix = format!("{node_var}->style");
    let out = |g: f32, s: f32, basis: &str| {
        vec![
            format!("{indent}        {prefix}.flexGrow = {};", fmt(g)),
            format!("{indent}        {prefix}.flexShrink = {};", fmt(s)),
            format!("{indent}        {prefix}.flexBasis = \"{basis}\";"),
        ]
    };
    let kw = css_val.trim();
    let num =
        |s: &str| -> Option<f32> { s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0) };
    let is_basis = |s: &str| !s.is_empty() && s.parse::<f32>().is_err();
    if kw.eq_ignore_ascii_case("none") {
        return out(0.0, 0.0, "auto");
    }
    if kw.eq_ignore_ascii_case("auto") {
        return out(1.0, 1.0, "auto");
    }
    if kw.eq_ignore_ascii_case("initial") {
        return out(0.0, 1.0, "auto");
    }
    let parts: Vec<&str> = kw.split_whitespace().collect();
    match parts.as_slice() {
        [one] => match (num(one), is_basis(one)) {
            (Some(g), _) => out(g, 1.0, "0%"),
            (_, true) => out(1.0, 1.0, one),
            _ => vec![],
        },
        [a, b] => match (num(a), num(b)) {
            (Some(g), Some(s)) => out(g, s, "0%"),
            (Some(g), None) if is_basis(b) => out(g, 1.0, b),
            (None, Some(g)) if is_basis(a) => out(g, 1.0, a),
            _ => vec![],
        },
        [a, b, c] if is_basis(c) => match (num(a), num(b)) {
            (Some(g), Some(s)) => out(g, s, c),
            _ => vec![],
        },
        _ => vec![],
    }
}

/// Expand `padding`/`margin` shorthand (1-4 lengths) into per-side assignments.
/// Side order is top/right/bottom/left, matching the runtime's arrays.
fn box_shorthand_to_cpp(
    node_var: &str,
    css_prop: &str,
    css_val: &str,
    indent: &str,
) -> Vec<String> {
    // Each side is a length or (margin only) `auto`. Anything else drops
    // the whole declaration like browsers do.
    let mut vals: Vec<Option<(f32, &str)>> = Vec::new();
    let mut autos: Vec<bool> = Vec::new();
    for part in css_val.split_whitespace() {
        if part.eq_ignore_ascii_case("auto") {
            if css_prop != "margin" {
                return vec![];
            }
            vals.push(None);
            autos.push(true);
        } else if let Some((v, unit)) = parse_css_length(part) {
            vals.push(Some((v, unit)));
            autos.push(false);
        } else {
            return vec![];
        }
    }
    let idx: [usize; 4] = match vals.len() {
        1 => [0, 0, 0, 0],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        4 => [0, 1, 2, 3],
        _ => return vec![],
    };
    let mut out = Vec::new();
    for i in 0..4 {
        // Target is side i; the VALUE comes from vals[idx[i]] (the CSS
        // shorthand source slot for that side). Using idx[i] for the
        // target too wrote 1-value shorthands to padding[0] four times.
        let target = format!("{node_var}->style.{css_prop}[{i}]");
        match vals[idx[i]] {
            Some((v, unit)) => {
                out.push(format!("{indent}        {target}.value = {};", fmt(v)));
                out.push(format!("{indent}        {target}.unit = LengthUnit::{unit};"));
            }
            None => {
                out.push(format!("{indent}        {target}.value = 0.0f;"));
                out.push(format!("{indent}        {target}.unit = LengthUnit::Px;"));
            }
        }
        if autos[idx[i]] {
            out.push(format!("{indent}        {node_var}->style.marginAuto[{i}] = true;"));
        }
    }
    out
}

/// Resolve a literal CSS value to C++ `<node_var>->style.<field>` assignments.
pub(crate) fn css_val_to_cpp(
    node_var: &str,
    css_prop: &str,
    css_val: &str,
    indent: &str,
) -> Vec<String> {
    // Shorthands never reach css_to_style_field: expand them here, mirroring
    // the IR builder's static-style parsing. A dropped `flex` silently
    // un-grows the node on class swap; a dropped `padding` un-insets it.
    if css_prop == "flex" {
        return flex_shorthand_to_cpp(node_var, css_val, indent);
    }
    if css_prop == "padding" || css_prop == "margin" {
        return box_shorthand_to_cpp(node_var, css_prop, css_val, indent);
    }
    if matches!(
        css_prop,
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
    ) {
        return border_shorthand_to_cpp(node_var, css_prop, css_val, indent);
    }
    if css_prop == "overflow" {
        // Shorthand sets both axes (one value) or x then y (two values),
        // mirroring the IR builder; unknown keywords drop the declaration.
        let parts: Vec<&str> = css_val.split_whitespace().collect();
        let axis = |v: &str| keyword_literal("overflow", v.trim());
        let mut out = vec![];
        if parts.len() == 1 {
            if let Some(lit) = axis(parts[0]) {
                out.push(format!("{indent}        {node_var}->style.overflowX = {lit};"));
                out.push(format!("{indent}        {node_var}->style.overflowY = {lit};"));
            }
        } else if parts.len() == 2 {
            if let (Some(x), Some(y)) = (axis(parts[0]), axis(parts[1])) {
                out.push(format!("{indent}        {node_var}->style.overflowX = {x};"));
                out.push(format!("{indent}        {node_var}->style.overflowY = {y};"));
            }
        }
        return out;
    }
    if css_prop == "aspect-ratio" {
        // Canonical ratio text rides the style verbatim (parsed at
        // layout time); `auto` clears it.
        let v = css_val.trim();
        let text = if v.eq_ignore_ascii_case("auto") { "" } else { v };
        let esc = text.replace('\\', "\\\\").replace('"', "\\\"");
        return vec![format!("{indent}        {node_var}->style.aspectRatio = \"{esc}\";")];
    }
    if css_prop == "overflow-x" || css_prop == "overflow-y" {
        let field = if css_prop == "overflow-x" { "overflowX" } else { "overflowY" };
        if let Some(lit) = keyword_literal(css_prop, css_val.trim()) {
            return vec![format!("{indent}        {node_var}->style.{field} = {lit};")];
        }
        return vec![];
    }
    let Some((field_name, val_type)) = css_to_style_field(css_prop) else { return vec![] };
    let prefix = format!("{node_var}->style.{field_name}");
    let out: Vec<String> = match val_type {
        "bool" => {
            // Keyword-gated flags: only the enabling keyword sets true.
            let on = css_val.trim().eq_ignore_ascii_case("smooth")
                || css_val.trim().eq_ignore_ascii_case("true");
            vec![format!("{indent}        {prefix} = {};", if on { "true" } else { "false" })]
        }
        "float" => {
            let v = css_val.trim();
            let num = v.trim_end_matches("px").trim();
            match num.parse::<f32>() {
                Ok(f) => vec![format!("{indent}        {prefix} = {};", fmt(f))],
                Err(_) => vec![],
            }
        }
        "length" => {
            // Border-width rejects % (invalid CSS drops the declaration).
            if field_name == "borderWidth" && css_val.trim().ends_with('%') {
                return vec![];
            }
            emit_css_length(&prefix, indent, css_val)
        }
        "int" => {
            let raw = css_val.trim();
            let v: f32 =
                if raw.eq_ignore_ascii_case("auto") { 0.0 } else { raw.parse().unwrap_or(0.0) };
            vec![
                format!("{indent}        {prefix} = {};", v as i64),
                format!("{indent}        {node_var}->style.zIndexSet = true;"),
            ]
        }
        "string" => {
            if let Some(lit) = keyword_literal(field_name, css_val) {
                vec![format!("{indent}        {prefix} = {lit};")]
            } else {
                let esc = css_val.replace('\\', "\\\\").replace('"', "\\\"");
                vec![format!("{indent}        {prefix} = \"{esc}\";")]
            }
        }
        "color" => match parse_color_val(css_val) {
            Some((r, g, b, a)) => vec![
                format!("{indent}        {prefix}[0] = {r:.4}f;"),
                format!("{indent}        {prefix}[1] = {g:.4}f;"),
                format!("{indent}        {prefix}[2] = {b:.4}f;"),
                format!("{indent}        {prefix}[3] = {a:.4}f;"),
            ],
            None => vec![],
        },
        "transform" => {
            let esc = css_val.replace('\\', "\\\\").replace('"', "\\\"");
            vec![format!("{indent}        morph::setCssTransform({node_var}->style, \"{esc}\", {node_var}->w, {node_var}->h);")]
        }
        "gradient" => {
            // `background` / `background-image`: a gradient layer fills
            // bgGradient; a solid color fills bgColor and clears it.
            if let Some(g) = morph_ir::gradient::parse_gradient(css_val) {
                let mut out =
                    vec![format!("{indent}        {node_var}->style.bgGradientSet = true;")];
                for line in emit_gradient(&format!("{node_var}->style.bgGradient."), &g) {
                    out.push(format!("{indent}        {line}"));
                }
                out
            } else if let Some((r, g, b, a)) = parse_color_val(css_val) {
                vec![
                    format!("{indent}        {node_var}->style.bgGradient = BgGradient();"),
                    format!("{indent}        {node_var}->style.bgGradientSet = false;"),
                    format!("{indent}        {node_var}->style.bgColor[0] = {r:.4}f;"),
                    format!("{indent}        {node_var}->style.bgColor[1] = {g:.4}f;"),
                    format!("{indent}        {node_var}->style.bgColor[2] = {b:.4}f;"),
                    format!("{indent}        {node_var}->style.bgColor[3] = {a:.4}f;"),
                ]
            } else {
                vec![]
            }
        }
        _ => vec![],
    };
    let mut out = out;
    if field_name == "accentColor" && !out.is_empty() {
        out.push(format!("{indent}        {node_var}->style.accentColorSet = true;"));
    }
    if field_name == "color" && !out.is_empty() {
        // A reactive color is explicit from now on. Without clearing the
        // build-time inheritance marker, text paint walks past it to the
        // immediate parent's stale color.
        out.push(format!("{indent}        {node_var}->m_colorInherited = false;"));
    }
    out
}

fn parse_color_val(input: &str) -> Option<(f32, f32, f32, f32)> {
    // Mirrors the IR builder's parse_color exactly: #rgb/#rgba/#rrggbb/
    // #rrggbbaa, rgb()/rgba() (int or % components, float or % alpha),
    // and the keyword set. The dynamic/conditional paths dropped
    // every rgba() color before this (e.g. `.media-card.active`
    // background never applied on class swap).
    let lower = input.trim().to_lowercase();
    if let Some(hex) = lower.strip_prefix('#') {
        let dup = |s: &str| u8::from_str_radix(&s.repeat(2), 16);
        let pair = |s: &str| u8::from_str_radix(s, 16);
        let (red, green, blue, alpha) = match hex.len() {
            3 => (dup(&hex[0..1]).ok()?, dup(&hex[1..2]).ok()?, dup(&hex[2..3]).ok()?, 255u8),
            4 => (
                dup(&hex[0..1]).ok()?,
                dup(&hex[1..2]).ok()?,
                dup(&hex[2..3]).ok()?,
                dup(&hex[3..4]).ok()?,
            ),
            6 => (pair(&hex[0..2]).ok()?, pair(&hex[2..4]).ok()?, pair(&hex[4..6]).ok()?, 255u8),
            8 => (
                pair(&hex[0..2]).ok()?,
                pair(&hex[2..4]).ok()?,
                pair(&hex[4..6]).ok()?,
                pair(&hex[6..8]).ok()?,
            ),
            _ => return None,
        };
        return Some((
            f32::from(red) / 255.0,
            f32::from(green) / 255.0,
            f32::from(blue) / 255.0,
            f32::from(alpha) / 255.0,
        ));
    }
    if lower.starts_with("rgb") {
        let inner = lower.find('(')?;
        let end = lower.rfind(')')?;
        let parts: Vec<&str> = lower[inner + 1..end]
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() < 3 {
            return None;
        }
        let comp = |p: &str| -> Option<f32> {
            let p = p.trim();
            if let Some(v) = p.strip_suffix('%') {
                Some(v.trim().parse::<f32>().ok()? / 100.0)
            } else {
                Some(p.parse::<f32>().ok()? / 255.0)
            }
        };
        let r = comp(parts[0])?;
        let g = comp(parts[1])?;
        let b = comp(parts[2])?;
        let a = if parts.len() > 3 {
            let p = parts[3].trim();
            if let Some(v) = p.strip_suffix('%') {
                v.trim().parse::<f32>().ok()? / 100.0
            } else {
                p.parse::<f32>().ok()?
            }
        } else {
            1.0
        };
        return Some((r, g, b, a));
    }
    Some(match lower.as_str() {
        "transparent" => (0.0, 0.0, 0.0, 0.0),
        "white" => (1.0, 1.0, 1.0, 1.0),
        "black" => (0.0, 0.0, 0.0, 1.0),
        "red" => (1.0, 0.0, 0.0, 1.0),
        "green" => (0.0, 0.5, 0.0, 1.0),
        "blue" => (0.0, 0.0, 1.0, 1.0),
        "gray" | "grey" => (0.5, 0.5, 0.5, 1.0),
        _ => return None,
    })
}

/// Split a CSS value into top-level tokens, keeping parenthesized
/// groups (rgba(...), var(...), gradients) intact even when they
/// contain spaces — `border: 1px solid rgba(255, 255, 255, 0.16)`
/// tokenizes as width/style/color, not fragments.
pub(crate) fn split_css_tokens(val: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in val.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth <= 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `border` / `border-<side>` shorthand for the dynamic paths,
/// mirroring the IR builder's parse_border_shorthand: tokens in any
/// order (width length, style keyword, color); a color on the
/// all-side shorthand also clears per-side color longhands (runtime
/// sentinel {-1,-1,-1,-1}). Unknown tokens drop like the builder.
fn border_shorthand_to_cpp(
    node_var: &str,
    css_prop: &str,
    css_val: &str,
    indent: &str,
) -> Vec<String> {
    let side: Option<&str> = match css_prop {
        "border" => None,
        "border-top" => Some("Top"),
        "border-right" => Some("Right"),
        "border-bottom" => Some("Bottom"),
        "border-left" => Some("Left"),
        _ => return vec![],
    };
    let pad = format!("{indent}        {node_var}->style");
    let mut out = Vec::new();
    for part in split_css_tokens(css_val) {
        let low = part.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "solid" | "dashed" | "dotted" | "double" | "none" | "hidden" | "groove" | "ridge"
                | "inset" | "outset"
        ) {
            let field: &'static str = match side {
                None => "borderStyle",
                Some("Top") => "borderTopStyle",
                Some("Right") => "borderRightStyle",
                Some("Bottom") => "borderBottomStyle",
                Some(_) => "borderLeftStyle",
            };
            if let Some(lit) = keyword_literal(field, &low) {
                out.push(format!("{pad}.{field} = {lit};"));
            }
        } else if !part.ends_with('%') {
            if let Some((v, unit)) = parse_css_length(&part) {
                let field = match side {
                    None => "borderWidth",
                    Some("Top") => "borderTopWidth",
                    Some("Right") => "borderRightWidth",
                    Some("Bottom") => "borderBottomWidth",
                    Some(_) => "borderLeftWidth",
                };
                out.push(format!("{pad}.{field}.value = {};", fmt(v)));
                out.push(format!("{pad}.{field}.unit = LengthUnit::{unit};"));
            } else if let Some((r, g, b, a)) = parse_color_val(&part) {
                match side {
                    None => {
                        for (i, c) in [r, g, b, a].iter().enumerate() {
                            out.push(format!("{pad}.borderColor[{i}] = {c:.4}f;"));
                        }
                        for s in ["Top", "Right", "Bottom", "Left"] {
                            for i in 0..4 {
                                out.push(format!("{pad}.border{s}Color[{i}] = -1.0f;"));
                            }
                        }
                    }
                    Some(s) => {
                        for (i, c) in [r, g, b, a].iter().enumerate() {
                            out.push(format!("{pad}.border{s}Color[{i}] = {c:.4}f;"));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Port of Python `_emit_node_effects` reactive portions (logic_emitter.py:652-772):
/// reactive style, font-size propagation, reactive attrs, reactive className,
/// and conditional-class style effects. Uses the Rust emitter's
/// `m_associatedEffects` / direct node-pointer mechanism (not Python's dev-mode
/// `__effects` array / `nodes` map), consistent with `emit_conditional`/reactive text.
fn emit_reactive_effects(
    node: &IRNode,
    indent: &str,
    _features: &std::collections::HashSet<String>,
    state_map: &std::collections::HashMap<String, String>,
    state_types: &std::collections::HashMap<String, String>,
) -> String {
    let mut lines = Vec::new();
    let id = &node.node_id;

    let open_effect = |id: &str, cpp: &str| {
        format!(
            "{indent}{id}->m_associatedEffects.push_back(morph::create_effect([{}]() {{",
            effect_captures(id, &[cpp])
        )
    };
    let close_effect = "}));";

    // ── Reactive style (inline style expressions) ──
    if !node.reactive_style.is_empty() {
        let mut props: Vec<(&String, &String)> = node.reactive_style.iter().collect();
        props.sort_by(|a, b| a.0.cmp(b.0));
        for (css_prop, raw_expr) in props {
            let Some((field_name, val_type)) = css_to_style_field(css_prop) else { continue };
            let cpp = translate_text_expr(
                raw_expr,
                state_map,
                state_types,
                &node.enums,
                &node.classes,
                &node.class_accessors,
                &node.rest_functions,
                &node.rest_constructors,
                &node.namespace_aliases,
            );
            let cpp = cpp.trim().trim_end_matches(';').to_string();
            match val_type {
                "float" => {
                    lines.push(open_effect(id, &cpp));
                    lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
                    lines.push(format!(
                        "{indent}    {id}->style.{field_name} = (float)morph::to_number({cpp});"
                    ));
                    if !css_prop_is_paint_only(css_prop) {
                        lines.push(format!("{indent}    {id}->markDirty(LayoutDirty);"));
                    }
                    lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
                    lines.push(close_effect.to_string());
                }
                "length" => {
                    lines.push(open_effect(id, &cpp));
                    lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
                    lines.push(format!(
                        "{indent}    {id}->style.{field_name}.value = (float)morph::to_number({cpp});"
                    ));
                    lines.push(format!(
                        "{indent}    {id}->style.{field_name}.unit = LengthUnit::Px;"
                    ));
                    if !css_prop_is_paint_only(css_prop) {
                        lines.push(format!("{indent}    {id}->markDirty(LayoutDirty);"));
                    }
                    lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
                    lines.push(close_effect.to_string());
                }
                "string" => {
                    lines.push(open_effect(id, &cpp));
                    lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
                    lines
                        .push(format!("{indent}    {id}->style.{field_name} = morph::str({cpp});"));
                    if !css_prop_is_paint_only(css_prop) {
                        lines.push(format!("{indent}    {id}->markDirty(LayoutDirty);"));
                    }
                    lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
                    lines.push(close_effect.to_string());
                }
                "color" => {
                    lines.push(open_effect(id, &cpp));
                    lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
                    if field_name == "color" {
                        lines.push(format!(
                            "{indent}    if (morph::set_color({id}->style.{field_name}, morph::str({cpp}))) {id}->m_colorInherited = false;"
                        ));
                    } else {
                        lines.push(format!(
                            "{indent}    morph::set_color({id}->style.{field_name}, morph::str({cpp}));"
                        ));
                    }
                    lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
                    lines.push(close_effect.to_string());
                }
                "transform" => {
                    lines.push(open_effect(id, &cpp));
                    lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
                    lines.push(format!("{indent}    morph::setCssTransform({id}->style, morph::str({cpp}), {id}->w, {id}->h);"));
                    lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
                    lines.push(close_effect.to_string());
                }
                "gradient" => {
                    lines.push(open_effect(id, &cpp));
                    lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
                    lines.push(format!("{indent}    std::string __bg = morph::str({cpp});"));
                    lines.push(format!("{indent}#ifdef MORPH_FEATURE_GRADIENT"));
                    lines.push(format!("{indent}    {id}->style.bgGradient = BgGradient();"));
                    lines.push(format!("{indent}    if (!morph::parseGradientCss(__bg, {id}->style.bgGradient)) {{"));
                    lines.push(format!("{indent}        {id}->style.bgGradient.enabled = false;"));
                    lines.push(format!(
                        "{indent}        morph::set_color({id}->style.bgColor, __bg);"
                    ));
                    lines.push(format!("{indent}    }}"));
                    lines.push(format!("{indent}#else"));
                    lines.push(format!("{indent}    morph::set_color({id}->style.bgColor, __bg);"));
                    lines.push(format!("{indent}#endif"));
                    lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
                    lines.push(close_effect.to_string());
                }
                _ => {}
            }
        }
    }

    // ── Propagate font-size to child TextNodes ──
    if node.reactive_style.contains_key("font-size") {
        let cpp = translate_text_expr(
            node.reactive_style["font-size"].as_str(),
            state_map,
            state_types,
            &node.enums,
            &node.classes,
            &node.class_accessors,
            &node.rest_functions,
            &node.rest_constructors,
            &node.namespace_aliases,
        );
        let cpp = cpp.trim().trim_end_matches(';').to_string();
        for child in &node.children {
            if child.node_type != "__text__" {
                continue;
            }
            let captures = format!("{}, {}", effect_captures(id, &[&cpp]), child.node_id);
            lines.push(format!(
                "{indent}{id}->m_associatedEffects.push_back(morph::create_effect([{captures}]() {{"
            ));
            lines.push(format!("{indent}    {}->interruptStateTransitions();", child.node_id));
            lines.push(format!(
                "{indent}    {}->style.fontSize.value = (float)morph::to_number({cpp});",
                child.node_id
            ));
            lines.push(format!(
                "{indent}    {}->style.fontSize.unit = LengthUnit::Px;",
                child.node_id
            ));
            lines.push(format!("{indent}    {}->markDirty(LayoutDirty);", child.node_id));
            lines.push(format!("{indent}    {}->markDirty(PaintDirty);", child.node_id));
            lines.push(close_effect.to_string());
        }
    }

    // ── Reactive attrs (src/alt on img, value on input) ──
    if !node.reactive_attrs.is_empty() {
        let mut attrs: Vec<(&String, &String)> = node.reactive_attrs.iter().collect();
        attrs.sort_by(|a, b| a.0.cmp(b.0));
        for (attr_key, raw_expr) in attrs {
            let cpp = translate_text_expr(
                raw_expr,
                state_map,
                state_types,
                &node.enums,
                &node.classes,
                &node.class_accessors,
                &node.rest_functions,
                &node.rest_constructors,
                &node.namespace_aliases,
            );
            let cpp = cpp.trim().trim_end_matches(';').to_string();
            lines.push(open_effect(id, &cpp));
            let mut paint_dirty = true;
            if attr_key == "src" && node.node_type == "img" {
                lines.push(format!("{indent}    auto* img = static_cast<ImageNode*>({id});"));
                lines.push(format!("{indent}    std::string _src = morph::str({cpp});"));
                lines.push(format!("{indent}    if (img->setSrc(_src)) {{"));
                lines.push(format!("{indent}        img->markDirty(LayoutDirty);"));
                lines.push(format!("{indent}        img->markDirty(PaintDirty);"));
                lines.push(format!("{indent}    }}"));
                // Dirtying is conditional: a state write that resolves to the
                // same path must behave like a no-op React render.
                paint_dirty = false;
            } else if attr_key == "reloadKey" && node.node_type == "img" {
                lines.push(format!("{indent}    auto* img = static_cast<ImageNode*>({id});"));
                // Evaluate the expression so the effect subscribes to the
                // state it reads; the value itself only signals "refresh".
                lines.push(format!("{indent}    (void)morph::str({cpp});"));
                lines.push(format!("{indent}    img->requestReload();"));
                lines.push(format!("{indent}    img->markDirty(LayoutDirty);"));
            } else if attr_key == "value"
                && (node.node_type == "input" || node.node_type == "textarea")
            {
                if node_type_is_range(node) {
                    lines.push(format!(
                        "{indent}    static_cast<InputNode*>({id})->setRangeValue((double)morph::to_number({cpp}));"
                    ));
                } else {
                    lines.push(format!(
                        "{indent}    static_cast<InputNode*>({id})->setValue(morph::str({cpp}));"
                    ));
                }
            } else if attr_key == "value" && node.node_type == "select" {
                lines.push(format!(
                    "{indent}    static_cast<SelectNode*>({id})->setSelectedValue(morph::str({cpp}));"
                ));
            } else if attr_key == "disabled"
                && (node.node_type == "input"
                    || node.node_type == "textarea"
                    || node.node_type == "select")
            {
                lines.push(format!(
                    "{indent}    static_cast<{node_type_class}*>({id})->disabled = (bool)({cpp});",
                    node_type_class =
                        if node.node_type == "select" { "SelectNode" } else { "InputNode" }
                ));
            } else if attr_key == "texture" && node.node_type == "viewport" {
                lines.push(format!(
                    "{indent}    static_cast<ViewportNode*>({id})->setTextureHandle((::app::viewport::TextureHandle)morph::to_number({cpp}));"
                ));
                paint_dirty = false; // setTextureHandle marks dirty itself
            } else if attr_key.starts_with("__vp_param_") && node.node_type == "viewport" {
                let name = &attr_key["__vp_param_".len()..];
                lines.push(format!(
                    "{indent}    static_cast<ViewportNode*>({id})->setParam(\"{name}\", JsValue({cpp}));"
                ));
                // setParam doesn't dirty; next PaintDirty below re-records.
            } else {
                lines.push(format!("{indent}    {id}->{attr_key} = morph::str({cpp});"));
            }
            if paint_dirty {
                lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
            }
            lines.push(close_effect.to_string());
        }
    }

    // ── Reactive className (a translated C++ string expression from the
    // builder; used verbatim like Python's `morph::str(<expr>)` contract,
    // except list-item member reads: the builder's morpher pass emits
    // `__it.name`, which must lower to `__it["name"]` for the JsValue
    // binding — same rule translate_text_expr applies to text effects) ──
    if !node.reactive_class.is_empty() {
        let cpp = normalize_item_access(node.reactive_class.trim().trim_end_matches(';').trim());
        lines.push(open_effect(id, &cpp));
        if node.dynamic_class_rules.is_empty() {
            lines.push(format!("{indent}    {id}->setClassName(morph::str({cpp}));"));
        } else {
            // Fully-dynamic className: restore the build-time base style,
            // then apply every precompiled stylesheet rule whose tokens
            // are present — the browser cascade, token by token. This
            // supersedes conditional-class effects for the node (the
            // same branches are covered by token presence).
            lines.push(format!("{indent}    std::string __morphCls = morph::str({cpp});"));
            lines.push(format!("{indent}    {id}->setClassName(__morphCls);"));
            lines.push(format!("{indent}    {id}->beginDynamicClassApply();"));
            for rule in &node.dynamic_class_rules {
                let cond = rule
                    .required_classes
                    .iter()
                    .map(|t| {
                        format!(
                            "morphHasClassToken(__morphCls, \"{}\")",
                            t.replace('\\', "\\\\").replace('"', "\\\"")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" && ");
                lines.push(format!("{indent}    if ({cond}) {{"));
                for (prop, val) in &rule.styles {
                    for a in css_val_to_cpp(id, prop, val, indent) {
                        lines.push(a);
                    }
                }
                lines.push(format!("{indent}    }}"));
            }
            // Paint-only candidate sets (hover colors, gradients…)
            // never relayout: PaintDirty does not propagate. The
            // union over ALL rules covers the snapshot-restore above,
            // which can also revert a previously applied layout rule.
            let all_paint = css_props_all_paint_only(
                node.dynamic_class_rules
                    .iter()
                    .flat_map(|r| r.styles.iter().map(|(p, _)| p.as_str())),
            );
            if !all_paint {
                lines.push(format!("{indent}    {id}->markDirty(LayoutDirty);"));
            }
            lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
        }
        lines.push(close_effect.to_string());
    }

    // ── Conditional class style effects (direct condition → style) ──
    // Skipped when the generic dynamic-class path above covers the node.
    if node.dynamic_class_rules.is_empty() && !node.class_conditional_effects.is_empty() {
        for eff in &node.class_conditional_effects {
            // Conditions arrive translated from the builder (ambient state
            // already mapped); use verbatim so C++ is never re-translated,
            // except list-item member reads (`__it.name` → `__it["name"]`),
            // which the JsValue factory binding requires.
            let cond_cpp =
                normalize_item_access(eff.condition.trim().trim_end_matches(';').trim());
            lines.push(open_effect(id, &cond_cpp));
            lines.push(format!("{indent}    {id}->interruptStateTransitions();"));
            lines.push(format!("{indent}    if ({cond_cpp}) {{"));
            let mut on_props: Vec<(&String, &String)> = eff.on_styles.iter().collect();
            on_props.sort_by(|a, b| a.0.cmp(b.0));
            for (prop, val) in &on_props {
                for a in css_val_to_cpp(id, prop, val, indent) {
                    lines.push(a);
                }
            }
            lines.push(format!("{indent}    }} else {{"));
            if eff.off_styles.is_empty() {
                let mut reset_fields: Vec<&str> = Vec::new();
                for prop in on_props.iter().map(|p| p.0.as_str()) {
                    if let Some((fname, _)) = css_to_style_field(prop) {
                        if !reset_fields.contains(&fname) {
                            reset_fields.push(fname);
                        }
                    }
                }
                reset_fields.sort_unstable();
                for fname in reset_fields {
                    for a in css_field_reset(id, fname, indent) {
                        lines.push(a);
                    }
                }
            } else {
                let mut off_props: Vec<(&String, &String)> = eff.off_styles.iter().collect();
                off_props.sort_by(|a, b| a.0.cmp(b.0));
                for (prop, val) in off_props {
                    for a in css_val_to_cpp(id, prop, val, indent) {
                        lines.push(a);
                    }
                }
            }
            lines.push(format!("{indent}    }}"));
            // Class swaps CAN change layout (display/flex/size): then
            // relayout too (LayoutDirty propagates SubtreeDirty up).
            // Paint-only class sets (colors/gradients) skip the
            // relayout entirely — no ancestor re-runs layout.
            let all_paint = css_props_all_paint_only(
                on_props
                    .iter()
                    .map(|(p, _)| p.as_str())
                    .chain(eff.off_styles.iter().map(|(p, _)| p.as_str())),
            );
            if !all_paint {
                lines.push(format!("{indent}    {id}->markDirty(LayoutDirty);"));
            }
            lines.push(format!("{indent}    {id}->markDirty(PaintDirty);"));
            lines.push(close_effect.to_string());
        }
    }

    lines.join("\n")
}

/// C++ registering the global @keyframes registry (feature: animation).
/// Port of Python `keyframe_registration_code`.
pub fn keyframe_registration_code(
    keyframes: &std::collections::HashMap<String, Vec<morph_ir::IRKeyframe>>,
    features: &std::collections::HashSet<String>,
) -> String {
    if !features.contains("animation") || keyframes.is_empty() {
        return String::new();
    }
    let mut lines = vec![
        "// ── @keyframes registry (feature: animation) ──".to_string(),
        "morphClearKeyframes();".to_string(),
    ];
    let mut names: Vec<&String> = keyframes.keys().collect();
    names.sort();
    for name in names {
        for kf in &keyframes[name] {
            lines.push(format!("morphAddKeyframe(\"{}\", {}, {{", name, fmt(kf.offset)));
            for f in &kf.declared {
                if let Some((enum_name, value)) = keyframe_style_value(f, &kf.style) {
                    lines.push(format!("    {{KeyframeProperty::{enum_name}, {{{value}}}}},"));
                }
            }
            for (prop, css) in &kf.raw {
                if let Some(enum_name) = raw_prop_to_enum(prop.as_str()) {
                    // Gradient keyframes need the gradient runtime compiled in;
                    // without it the property stays at its underlying value.
                    if (enum_name == "BgGradient" || enum_name == "BorderGradient")
                        && !features.contains("gradient")
                    {
                        continue;
                    }
                    // Same gate for shadows: no shadow runtime, no keyframes.
                    if enum_name == "BoxShadow" && !features.contains("shadow") {
                        continue;
                    }
                    // Same gate for SVG paint keyframes: only scenes that
                    // use CSS animation on SVG elements sample them.
                    if matches!(enum_name, "Fill" | "Stroke" | "FillOpacity" | "StrokeOpacity")
                        && !features.contains("svg_animate_css")
                    {
                        continue;
                    }
                    // Same gate for grid: no grid runtime, no keyframes.
                    if matches!(
                        enum_name,
                        "GridTemplateColumns"
                            | "GridTemplateRows"
                            | "GridAutoColumns"
                            | "GridAutoRows"
                            | "GridAutoFlow"
                            | "GridTemplateAreas"
                            | "GridArea"
                            | "GridColumn"
                            | "GridRow"
                            | "AlignContent"
                            | "JustifyItems"
                            | "JustifySelf"
                            | "RowGap"
                            | "ColumnGap"
                    ) && !features.contains("grid")
                    {
                        continue;
                    }
                    let escaped = css.replace('\\', "\\\\").replace('"', "\\\"");
                    lines.push(format!(
                        "    {{KeyframeProperty::{enum_name}, {{}}, \"{escaped}\"}},"
                    ));
                }
            }
            lines.push("});".into());
        }
    }
    lines.join("\n")
}

fn keyframe_style_value(field: &str, s: &IRStyle) -> Option<(&'static str, String)> {
    match field {
        "opacity" => Some(("Opacity", fmt(s.opacity))),
        "bg_color" => Some(("BgColor", color4(&s.bg_color))),
        "color" => Some(("Color", color4(&s.color))),
        "border_color" => Some(("BorderColor", color4(&s.border_color))),
        "border_width" => match s.border_width {
            Length::Px(v) => Some(("BorderWidth", fmt(v))),
            _ => None,
        },
        "border_radius" => match s.border_radius {
            Length::Px(v) => Some(("BorderRadius", fmt(v))),
            _ => None,
        },
        "font_size" => match s.font_size {
            Length::Px(v) => Some(("FontSize", fmt(v))),
            _ => None,
        },
        "width" => s.width.and_then(|w| match w {
            Length::Px(px) => Some(("Width", fmt(px))),
            _ => None,
        }),
        "height" => s.height.and_then(|h| match h {
            Length::Px(px) => Some(("Height", fmt(px))),
            _ => None,
        }),
        "left" => s.left.and_then(|v| match v {
            Length::Px(px) => Some(("Left", fmt(px))),
            _ => None,
        }),
        "top" => s.top.and_then(|v| match v {
            Length::Px(px) => Some(("Top", fmt(px))),
            _ => None,
        }),
        _ => None,
    }
}

fn raw_prop_to_enum(prop: &str) -> Option<&'static str> {
    match prop {
        "opacity" => Some("Opacity"),
        "background-color" => Some("BgColor"),
        "background-image" => Some("BgGradient"),
        "border-image" => Some("BorderGradient"),
        "box-shadow" => Some("BoxShadow"),
        "color" => Some("Color"),
        "border-radius" => Some("BorderRadius"),
        "font-size" => Some("FontSize"),
        "width" => Some("Width"),
        "height" => Some("Height"),
        "left" => Some("Left"),
        "top" => Some("Top"),
        "transform" => Some("Transform"),
        "fill" => Some("Fill"),
        "stroke" => Some("Stroke"),
        "fill-opacity" => Some("FillOpacity"),
        "stroke-opacity" => Some("StrokeOpacity"),
        // Grid keyframes ride raw CSS and flip discretely at the
        // midpoint (like browsers); gated on the grid runtime below.
        "grid-template-columns" => Some("GridTemplateColumns"),
        "grid-template-rows" => Some("GridTemplateRows"),
        "grid-auto-columns" => Some("GridAutoColumns"),
        "grid-auto-rows" => Some("GridAutoRows"),
        "grid-auto-flow" => Some("GridAutoFlow"),
        "grid-template-areas" => Some("GridTemplateAreas"),
        "grid-area" => Some("GridArea"),
        "grid-column" => Some("GridColumn"),
        "grid-column-start" => Some("GridColumn"),
        "grid-column-end" => Some("GridColumn"),
        "grid-row" => Some("GridRow"),
        "grid-row-start" => Some("GridRow"),
        "grid-row-end" => Some("GridRow"),
        "align-content" => Some("AlignContent"),
        "justify-items" => Some("JustifyItems"),
        "justify-self" => Some("JustifySelf"),
        "row-gap" => Some("RowGap"),
        "column-gap" => Some("ColumnGap"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use morph_ir::IRMediaStyle;
    use std::collections::HashMap;

    #[test]
    fn grid_gap_longhands_emit_set_flags() {
        let mut node = IRNode { node_id: "node_0000".to_string(), ..Default::default() };
        node.style.display = "grid".to_string();
        node.style.row_gap = Some(Length::Px(12.0));
        node.style.column_gap = Some(Length::Px(16.0));
        let mut features = std::collections::HashSet::new();
        features.insert("grid".to_string());

        let out = set_style(&node, "", None, &features, false);
        assert!(out.contains("rowGapSet = true"), "{out}");
        assert!(out.contains("columnGapSet = true"), "{out}");

        let mut hover = IRStyle::new();
        hover.row_gap = Some(Length::Px(4.0));
        hover.column_gap = Some(Length::Px(8.0));
        let out =
            emit_grid_delta("node_0000->hoverStyle", &hover, &node.style, &features).join("\n");
        assert!(out.contains("rowGapSet = true"), "{out}");
        assert!(out.contains("columnGapSet = true"), "{out}");
    }

    #[test]
    fn box_shorthand_targets_each_side_and_border_rgba_parses() {
        // 1-value padding must write all four sides (regression: it
        // wrote padding[0] four times, leaving UA padding on r/b/l).
        let out = css_val_to_cpp("n_1", "padding", "5px", "\n");
        for i in 0..4 {
            assert!(out.iter().any(|l| l.contains(&format!("padding[{i}].value = 5.0f;"))), "{out:?}");
        }
        // 2-value margin: vertical/horizontal sources map to t/b, r/l.
        let out = css_val_to_cpp("n_1", "margin", "1px 6px", "\n");
        assert!(out.iter().any(|l| l.contains("margin[0].value = 1.0f;")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("margin[1].value = 6.0f;")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("margin[2].value = 1.0f;")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("margin[3].value = 6.0f;")), "{out:?}");
        // Border shorthand with spaced rgba() must tokenize as one
        // color (regression: split_whitespace fragmented it, and the
        // dynamic path had no border arm at all).
        let out = css_val_to_cpp("n_1", "border", "1px solid rgba(255, 255, 255, 0.16)", "\n");
        assert!(out.iter().any(|l| l.contains("borderWidth.value = 1.0f;")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("borderColor[3] = 0.1600f;")), "{out:?}");
        assert!(out.iter().any(|l| l.contains("borderTopColor[0] = -1.0f;")), "{out:?}");
        // rgba() background (dynamic class path dropped it before).
        let out = css_val_to_cpp("n_1", "background", "rgba(56, 189, 248, 0.08)", "\n");
        assert!(out.iter().any(|l| l.contains("bgColor[3] = 0.0800f;")), "{out:?}");
    }

    #[test]
    fn transform_matrix_keeps_precision_and_dotted_access() {
        let matrix = morph_ir::transforms::compose_transform(
            &morph_ir::transforms::parse_transform("scale(0.96)").unwrap(),
            0.0,
            0.0,
        );
        let mut node = IRNode { node_id: "node_0000".to_string(), ..Default::default() };
        node.style.transform_matrix = Some(matrix);
        let mut features = std::collections::HashSet::new();
        features.insert("transform".to_string());

        let out = set_style(&node, "", None, &features, false);
        assert!(out.contains("node_0000->style.transformSet = true;"), "{out}");
        assert!(out.contains("node_0000->style.matrix[0] = 0.96f;"), "{out}");
        assert!(!out.contains("styletransformSet"), "{out}");

        let mut hover = IRStyle::new();
        hover.transform_matrix = Some(morph_ir::transforms::compose_transform(
            &morph_ir::transforms::parse_transform("scale(0.5)").unwrap(),
            0.0,
            0.0,
        ));
        node.hover_style = Some(hover);
        let out = emit_hover_style(&node, "", &features, false);
        assert!(out.contains("hoverStyle->matrix[0] = 0.5f;"), "{out}");
        assert!(!out.contains("hoverStyle->matrix[0] = 1.0f;"), "{out}");
    }

    #[test]
    fn active_state_uses_shared_delta_emitter() {
        let mut node = IRNode { node_id: "node_0000".to_string(), ..Default::default() };
        let mut active = IRStyle::new();
        active.padding = [Length::Px(8.0); 4];
        active.font_size = Length::Px(20.0);
        active.row_gap = Some(Length::Px(4.0));
        active.column_gap = Some(Length::Px(6.0));
        node.active_style = Some(active);
        node.hover_style = node.active_style.clone();
        let mut features = std::collections::HashSet::new();
        features.insert("grid".to_string());

        let out = emit_active_style(&node, "", &features);
        assert!(out.contains("activeStyle = new MorphStyle(); // delta only"), "{out}");
        assert!(out.contains("activeStyle->padding[0]"), "{out}");
        assert!(out.contains("activeStyle->fontSize"), "{out}");
        assert!(out.contains("activeStyle->rowGapSet = true"), "{out}");
        assert!(out.contains("activeStyle->columnGapSet = true"), "{out}");

        // Both interactive layers must produce the same property deltas.
        let hover =
            emit_hover_style(&node, "", &features, false).replace("hoverStyle", "activeStyle");
        assert_eq!(hover, out);
    }

    #[test]
    fn hover_text_shadow_only_overrides_when_declared() {
        let mut base = IRStyle::new();
        base.text_shadows = Some(vec![morph_ir::IRTextShadow {
            offset_x: Length::Px(1.0),
            offset_y: Length::Px(2.0),
            blur: Length::Px(3.0),
            color: None,
        }]);
        let mut hover = IRStyle::new();
        hover.color = [1.0, 0.0, 0.0, 1.0];
        let mut features = std::collections::HashSet::new();
        features.insert("textshadow".to_string());
        let out = emit_interactive_extra("hoverStyle", &hover, &base, &features).join("\n");
        assert!(!out.contains("textShadowSet"), "{out}");

        hover.text_shadows = Some(Vec::new());
        let out = emit_interactive_extra("hoverStyle", &hover, &base, &features).join("\n");
        assert!(out.contains("textShadowSet = true"), "{out}");
        assert!(out.contains("textShadowCount = 0"), "{out}");
    }

    #[test]
    fn media_variant_records_inherited_color() {
        let mut parent = IRStyle::new();
        parent.color = [1.0, 0.0, 0.0, 1.0];
        let mut node = IRNode { node_id: "node_0000".to_string(), ..Default::default() };
        node.media_styles.push(IRMediaStyle {
            min_width: 0,
            max_width: Some(599),
            style: IRStyle::new(),
        });
        let features = std::collections::HashSet::new();
        let out = emit_media_styles(&node, "", Some(&parent), &features, false);
        assert!(out.contains("colorInherited = true"), "{out}");

        node.media_styles[0].style.color = [0.0, 0.0, 1.0, 1.0];
        let out = emit_media_styles(&node, "", Some(&parent), &features, false);
        assert!(out.contains("colorInherited = false"), "{out}");

        // A default-colored node is still an inheritance hop: an ancestor
        // may only become colored in a different breakpoint.
        node.media_styles[0].style.color = [0.0, 0.0, 0.0, 1.0];
        let out = emit_media_styles(&node, "", Some(&parent), &features, false);
        assert!(out.contains("colorInherited = true"), "{out}");

        // Text nodes also need the own-color marker per variant, otherwise a
        // wide explicit color would leak past a narrow inherited one.
        node.media_styles[0].style.color = [1.0, 0.0, 0.0, 1.0];
        let out = emit_media_styles(&node, "", Some(&parent), &features, true);
        assert!(out.contains("colorOverridden = true"), "{out}");
        node.media_styles[0].style.color = [0.0, 0.0, 0.0, 1.0];
        let out = emit_media_styles(&node, "", Some(&parent), &features, true);
        assert!(out.contains("colorOverridden = false"), "{out}");
    }

    #[test]
    fn hover_outline_color_keeps_base_geometry() {
        let mut base = morph_ir::IRStyle::new();
        base.outline_width = Some(morph_ir::Length::Px(4.0));
        base.outline_style = Some("dashed".to_string());
        base.outline_offset = Some(morph_ir::Length::Px(3.0));
        base.outline_color_current = true;
        let mut hover = morph_ir::IRStyle::new();
        hover.outline_color = Some([1.0, 0.0, 0.0, 1.0]);
        let mut features = std::collections::HashSet::new();
        features.insert("outline".to_string());
        features.insert("border".to_string());
        let out = emit_interactive_extra("hoverStyle", &hover, &base, &features).join("\n");
        assert!(out.contains("outlineWidth"), "{out}");
        assert!(out.contains("CSS::BorderStyle::Dashed"), "{out}");
        assert!(out.contains("outlineOffset"), "{out}");
        assert!(out.contains("outlineColorCurrent = false"), "{out}");
        assert!(out.contains("outlineColor[0] = 1.0000f"), "{out}");
    }

    #[test]
    fn snippet_translation_collects_runtime_includes() {
        reset_snippet_includes();
        let empty = HashMap::new();
        let empty_enums = HashMap::new();
        let empty_classes = std::collections::HashSet::new();
        let empty_accessors = HashMap::new();
        let empty_aliases = HashMap::new();
        let empty_rest: std::collections::HashMap<String, usize> = HashMap::new();
        let out = translate_text_expr(
            "Date.now() > 0 ? \"yes\" : \"no\"",
            &empty,
            &empty,
            &empty_enums,
            &empty_classes,
            &empty_accessors,
            &empty_rest,
            &empty_rest,
            &empty_aliases,
        );
        assert!(out.contains("morph::Date::now()"), "{out}");
        let includes = take_snippet_includes();
        assert!(
            includes.iter().any(|header| header.contains("types/js_date.h")),
            "missing js_date.h in {includes:?}"
        );
    }

    #[test]
    fn window_handler_lowers_placeholder_handles() {
        let empty = HashMap::new();
        let empty_enums = HashMap::new();
        let empty_classes = std::collections::HashSet::new();
        let empty_accessors = HashMap::new();
        let empty_aliases = HashMap::new();
        let no_rest: HashMap<String, usize> = HashMap::new();
        let out = translate_handler_target(
            "() => __morph_current_window().navigate(\"/ledger\")",
            &empty,
            &empty,
            &[],
            &no_rest,
            &no_rest,
            &empty_enums,
            &empty_classes,
            &empty_accessors,
            &empty_aliases,
        )
        .expect("placeholder handler lowers");
        assert!(
            out.contains("__morph_win_navigate(__morph_current_window(), \"/ledger\", JsObject{})"),
            "{out}"
        );
        assert!(
            translate_handler_target(
                "() => setCount(count + 1)",
                &empty,
                &empty,
                &[],
                &no_rest,
                &no_rest,
                &empty_enums,
                &empty_classes,
                &empty_accessors,
                &empty_aliases,
            )
            .is_some(),
            "plain handlers also lower through morpher now"
        );
    }

    #[test]
    fn member_access_lowering() {
        assert_eq!(normalize_value_access("e.value"), "e[\"value\"]");
        assert_eq!(normalize_value_access("e.target.value"), "e[\"target\"][\"value\"]");
        assert_eq!(normalize_value_access("e.clientX"), "e[\"clientX\"]");
        assert_eq!(normalize_value_access("e.preventDefault()"), "e.preventDefault()");
        assert_eq!(normalize_value_access("\"my.value\""), "\"my.value\"");
        assert_eq!(normalize_value_access("x.valueOf"), "x.valueOf");
        assert_eq!(normalize_item_access("__it.name"), "__it[\"name\"]");
        assert_eq!(normalize_item_access("__it.user.name"), "__it[\"user\"][\"name\"]");
        assert_eq!(normalize_item_access("__it"), "__it");
        assert_eq!(translate_list_key("item.user.id", "", ""), "__it[\"user\"][\"id\"]");
        assert_eq!(translate_list_key("item", "", ""), "__it");
    }

    #[test]
    fn style_enum_literals_mirror_cpp_parse_tables() {
        assert_eq!(style_enum_literal("display", "flex"), Some("CSS::Display::Flex"));
        assert_eq!(style_enum_literal("display", "none"), Some("CSS::Display::None"));
        assert_eq!(style_enum_literal("display", "inline"), Some("CSS::Display::Inline"));
        assert_eq!(
            style_enum_literal("display", "inline-block"),
            Some("CSS::Display::InlineBlock")
        );
        assert_eq!(style_enum_literal("display", "block"), Some("CSS::Display::Block"));
        assert_eq!(style_enum_literal("display", "hidden"), None);
        assert_eq!(style_enum_literal("display", "garbage"), None);
        assert_eq!(style_enum_literal("display", "Flex"), None);
        assert_eq!(style_enum_literal("position", "absolute"), Some("CSS::Position::Absolute"));
        assert_eq!(style_enum_literal("position", "sticky"), Some("CSS::Position::Sticky"));
        assert_eq!(style_enum_literal("position", "static"), Some("CSS::Position::Static"));
        assert_eq!(style_enum_literal("textAlign", "center"), Some("CSS::TextAlign::Center"));
        assert_eq!(style_enum_literal("textAlign", "justify"), Some("CSS::TextAlign::Justify"));
        assert_eq!(style_enum_literal("textAlign", "left"), Some("CSS::TextAlign::Left"));
        assert_eq!(style_enum_literal("fontWeight", "bold"), Some("CSS::FontWeight::Bold"));
        assert_eq!(style_enum_literal("fontWeight", "900"), Some("CSS::FontWeight::Bold"));
        assert_eq!(style_enum_literal("fontWeight", "normal"), Some("CSS::FontWeight::Normal"));
        assert_eq!(style_enum_literal("fontWeight", "600"), Some("CSS::FontWeight::Bold"));
        assert_eq!(
            style_enum_literal("flexDirection", "column"),
            Some("CSS::FlexDirection::Column")
        );
        assert_eq!(style_enum_literal("flexDirection", "row"), Some("CSS::FlexDirection::Row"));
        assert_eq!(
            style_enum_literal("justifyContent", "space-between"),
            Some("CSS::JustifyContent::SpaceBetween")
        );
        assert_eq!(
            style_enum_literal("justifyContent", "flex-start"),
            Some("CSS::JustifyContent::FlexStart")
        );
        assert_eq!(style_enum_literal("alignItems", "stretch"), Some("CSS::AlignItems::Stretch"));
        assert_eq!(style_enum_literal("alignSelf", "auto"), Some("CSS::AlignSelf::Auto"));
        assert_eq!(style_enum_literal("alignSelf", "center"), Some("CSS::AlignSelf::Center"));
        assert_eq!(style_enum_literal("alignSelf", "self-end"), Some("CSS::AlignSelf::FlexEnd"));
        assert_eq!(
            style_enum_literal("alignSelf", "first baseline"),
            Some("CSS::AlignSelf::Baseline")
        );
        assert_eq!(style_enum_literal("alignSelf", "garbage"), None);
        assert_eq!(
            style_enum_literal("flexWrap", "wrap-reverse"),
            Some("CSS::FlexWrap::WrapReverse")
        );
        assert_eq!(style_enum_literal("cursor", "pointer"), Some("CSS::Cursor::Pointer"));
        assert_eq!(style_enum_literal("cursor", "default"), Some("CSS::Cursor::Default"));
        assert_eq!(style_enum_literal("borderStyle", "solid"), Some("CSS::BorderStyle::Solid"));
        assert_eq!(style_enum_literal("borderStyle", "none"), Some("CSS::BorderStyle::None"));
        assert_eq!(style_enum_literal("overflow", "auto"), Some("CSS::Overflow::Auto"));
        assert_eq!(style_enum_literal("overflow", "visible"), Some("CSS::Overflow::Visible"));
        assert_eq!(style_enum_literal("overflow", "clip"), Some("CSS::Overflow::Clip"));
        assert_eq!(
            style_enum_literal("boxSizing", "border-box"),
            Some("CSS::BoxSizing::BorderBox")
        );
        assert_eq!(style_enum_literal("flexBasis", "auto"), None);
    }

    #[test]
    fn node_type_literals_cover_all_ir_types() {
        assert_eq!(node_type_literal("div"), "NodeType::Div");
        assert_eq!(node_type_literal("button"), "NodeType::Button");
        assert_eq!(node_type_literal("input"), "NodeType::Input");
        assert_eq!(node_type_literal("img"), "NodeType::Img");
        assert_eq!(node_type_literal("svg"), "NodeType::Svg");
        assert_eq!(node_type_literal("__text__"), "NodeType::Text");
        assert_eq!(node_type_literal("__expr__"), "NodeType::Expr");
        assert_eq!(node_type_literal("__conditional__"), "NodeType::Conditional");
        assert_eq!(node_type_literal("__list__"), "NodeType::List");
        assert_eq!(node_type_literal("__fragment__"), "NodeType::Fragment");
        assert_eq!(node_type_literal("body"), "NodeType::Custom");
        assert_eq!(node_type_literal(""), "NodeType::Custom");
    }

    #[test]
    fn conditional_wrapper_mirrors_branch_display() {
        let mut node = IRNode::default();
        node.node_type = "button".into();

        node.style.display = "inline-block".into();
        assert_eq!(conditional_wrapper_display(&node), "CSS::Display::InlineBlock");
        node.style.display = "inline".into();
        assert_eq!(conditional_wrapper_display(&node), "CSS::Display::Inline");
        node.style.display = "flex".into();
        assert_eq!(conditional_wrapper_display(&node), "CSS::Display::Flex");
        node.style.display = "none".into();
        assert_eq!(conditional_wrapper_display(&node), "CSS::Display::None");
        node.style.display = "block".into();
        assert_eq!(conditional_wrapper_display(&node), "CSS::Display::Block");

        node.node_type = "__text__".into();
        node.style.display = "block".into();
        assert_eq!(conditional_wrapper_display(&node), "CSS::Display::Inline");
    }

    #[test]
    fn gradient_and_accent_values_emit_cpp() {
        // Conditional/dynamic class effects route `background` through
        // css_val_to_cpp: gradients must fill bgGradient (not drop),
        // solids must fill bgColor and clear any gradient.
        let grad = css_val_to_cpp(
            "node_0001",
            "background",
            "linear-gradient(180deg, rgba(14, 165, 233, 0.42), rgba(3, 105, 161, 0.55))",
            "",
        );
        assert!(grad.iter().any(|l| l.contains("bgGradientSet = true")), "{grad:?}");
        assert!(grad.iter().any(|l| l.contains("bgGradient.enabled = true")), "{grad:?}");

        let solid = css_val_to_cpp("node_0001", "background", "#112233", "");
        assert!(solid.iter().any(|l| l.contains("bgGradientSet = false")), "{solid:?}");
        assert!(solid.iter().any(|l| l.contains("bgColor[0]")), "{solid:?}");

        let accent = css_val_to_cpp("node_0001", "accent-color", "#38bdf8", "");
        assert!(accent.iter().any(|l| l.contains("accentColor[0]")), "{accent:?}");
        assert!(accent.iter().any(|l| l.contains("accentColorSet = true")), "{accent:?}");
    }

    #[test]
    fn paint_classification_separates_paint_only_props() {
        // Paint-only: hover colors, gradients, opacity, radius…
        for p in [
            "color",
            "background",
            "background-color",
            "border-color",
            "border-top-left-radius",
            "opacity",
            "box-shadow",
            "accent-color",
            "transform",
            "visibility",
            "cursor",
        ] {
            assert!(css_prop_is_paint_only(p), "{p} must be paint-only");
        }
        // Layout-affecting (anything not listed is conservative-layout).
        for p in [
            "width",
            "height",
            "margin",
            "padding",
            "display",
            "position",
            "font-size",
            "font-weight",
            "letter-spacing",
            "flex-grow",
            "flex-direction",
            "gap",
            "border-width",
            "z-index",
            "overflow-x",
            "some-unknown-prop",
        ] {
            assert!(!css_prop_is_paint_only(p), "{p} must be layout");
        }
        assert!(css_props_all_paint_only(
            ["color", "background"].into_iter()
        ));
        assert!(!css_props_all_paint_only(
            ["color", "width"].into_iter()
        ));
        assert!(css_props_all_paint_only(std::iter::empty()));
    }

    #[test]
    fn reactive_color_clears_inherited_marker() {
        let color = css_val_to_cpp("node_0001", "color", "#f5f5f5", "");
        assert!(color.iter().any(|line| line.contains("m_colorInherited = false")), "{color:?}");
        let bg = css_val_to_cpp("node_0001", "background-color", "#000000", "");
        assert!(!bg.iter().any(|line| line.contains("m_colorInherited = false")), "{bg:?}");
    }

    #[test]
    fn flex_shorthand_expands_canonical_lightningcss_forms() {
        // `flex: 0 1 100px` serializes to `0 100px`; a bare basis means
        // `1 1 <basis>`, not a dropped declaration.
        let two = css_val_to_cpp("node_0001", "flex", "0 100px", "");
        assert!(two.iter().any(|l| l.contains("flexGrow = 0")), "{two:?}");
        assert!(two.iter().any(|l| l.contains("flexShrink = 1")), "{two:?}");
        assert!(two.iter().any(|l| l.contains("flexBasis = \"100px\"")), "{two:?}");

        let basis = css_val_to_cpp("node_0001", "flex", "30px", "");
        assert!(basis.iter().any(|l| l.contains("flexGrow = 1")), "{basis:?}");
        assert!(basis.iter().any(|l| l.contains("flexBasis = \"30px\"")), "{basis:?}");

        let three = css_val_to_cpp("node_0001", "flex", "1 0 30px", "");
        assert!(three.iter().any(|l| l.contains("flexShrink = 0")), "{three:?}");
        assert!(three.iter().any(|l| l.contains("flexBasis = \"30px\"")), "{three:?}");

        assert!(css_val_to_cpp("node_0001", "flex", "-1", "").is_empty());
        assert!(css_val_to_cpp("node_0001", "flex", "1 2 3 4", "").is_empty());
    }

    #[test]
    fn keyword_literal_maps_every_converted_field() {
        assert!(keyword_literal("display", "flex").is_some());
        assert!(keyword_literal("position", "fixed").is_some());
        assert!(keyword_literal("overflow", "auto").is_some());
        assert!(keyword_literal("overflow-x", "hidden").is_some());
        assert!(keyword_literal("overflow-y", "clip").is_some());
        assert!(keyword_literal("cursor", "pointer").is_some());
        assert!(keyword_literal("flexDirection", "column").is_some());
        // Behavioral fallbacks for unknown values.
        assert_eq!(keyword_literal("flexDirection", "garbage"), Some("CSS::FlexDirection::Column"));
        assert_eq!(keyword_literal("alignItems", "garbage"), Some("CSS::AlignItems::FlexStart"));
        assert_eq!(keyword_literal("alignSelf", "center"), Some("CSS::AlignSelf::Center"));
        assert_eq!(keyword_literal("alignSelf", "garbage"), Some("CSS::AlignSelf::Auto"));
        assert_eq!(keyword_literal("display", "garbage"), Some("CSS::Display::Block"));
        assert_eq!(keyword_literal("flexBasis", "auto"), None);
    }

    fn cart_map() -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert("cart".to_string(), "app::cartstore::shared_cart().get()".to_string());
        m.insert("setCart".to_string(), "app::cartstore::shared_cart().set".to_string());
        m
    }

    #[test]
    fn state_substitution_skips_string_literals() {
        // Inlined prop text mentioning a store name must survive: only real
        // code identifiers are substituted.
        let out =
            translate_js("(\"Reusable components, shared cart, zero providers\")", &cart_map());
        assert!(out.contains("shared cart"), "{out}");
        assert!(!out.contains("shared_cart"), "{out}");
    }

    #[test]
    fn state_substitution_still_rewrites_code() {
        let out = translate_js("(setCart(cart + 1))", &cart_map());
        assert!(out.contains("app::cartstore::shared_cart().set"), "{out}");
        assert!(out.contains("app::cartstore::shared_cart().get()"), "{out}");
    }

    #[test]
    fn overlapping_keys_never_double_qualify() {
        // An imported name and a same-spelled definition in scope: one
        // pass, one substitution — substituted text is never re-scanned.
        let mut m = HashMap::new();
        m.insert("reloadData".to_string(), "app::utility::loadData".to_string());
        m.insert("loadData".to_string(), "app::utility::loadData".to_string());
        let out = translate_js("(reloadData())", &m);
        assert_eq!(out.matches("app").count(), 1, "{out}");
        assert!(out.contains("app::utility::loadData()"), "{out}");
    }

    #[test]
    fn state_substitution_skips_namespace_qualified_words() {
        // Component prop bindings round-trip through already-translated
        // text. A word after `::` is resolved and must not be qualified a
        // second time.
        let mut m = HashMap::new();
        m.insert("base".to_string(), "::app::app::base".to_string());
        let out = translate_js("(::app::app::base[\"title\"])", &m);
        assert_eq!(out.matches("::app::app::base").count(), 1, "{out}");
        // The two-colon check must not swallow a ternary's bare `:`.
        let out = translate_js("flag?base:base", &m);
        assert_eq!(out.matches("::app::app::base").count(), 2, "{out}");
    }

    #[test]
    fn list_key_uses_actual_callback_params() {
        assert_eq!(translate_list_key("item.id", "item", ""), "__it[\"id\"]");
        assert_eq!(translate_list_key("item", "item", ""), "__it");
        assert_eq!(translate_list_key("it.id", "it", ""), "__it[\"id\"]");
        assert_eq!(translate_list_key("i", "it", "i"), "__index");
        assert_eq!(translate_list_key("count", "item", ""), "count");
        // Empty param (hand-built IR) falls back to `item`.
        assert_eq!(translate_list_key("item.id", "", ""), "__it[\"id\"]");
    }

    #[test]
    fn svg_scene_emits_canonical_node_setup() {
        use morph_svg::{FillRule, PathCmd, PreserveAspectRatio, SvgPaint, SvgScene, SvgShape};
        let scene = SvgScene {
            view_box: Some([0.0, 0.0, 24.0, 24.0]),
            width: None,
            height: None,
            image_context: false,
            preserve_aspect_ratio: PreserveAspectRatio::default(),
            shapes: vec![SvShapeHelper::make(PathCmd::M(1.0, 2.5), SvgPaint::CurrentColor)],
            gradients: Vec::new(),
            clips: vec![vec![morph_svg::SvgClipShape {
                path: vec![
                    PathCmd::M(0.0, 0.0),
                    PathCmd::L(24.0, 0.0),
                    PathCmd::L(24.0, 24.0),
                    PathCmd::Z,
                ],
                even_odd: true,
            }]],
            masks: vec![morph_svg::SvgMask {
                luminance: false,
                region: vec![
                    PathCmd::M(0.0, 0.0),
                    PathCmd::L(24.0, 0.0),
                    PathCmd::L(24.0, 24.0),
                    PathCmd::Z,
                ],
                shapes: vec![SvShapeHelper::make(
                    PathCmd::M(2.0, 2.0),
                    SvgPaint::color([0.0, 0.0, 0.0, 1.0]),
                )],
            }],
            patterns: vec![morph_svg::SvgPattern {
                width: 8.0,
                height: 6.0,
                matrix: [1.0, 0.0, 0.0, 1.0, 3.0, 4.0],
                shapes: vec![SvShapeHelper::make(PathCmd::M(0.0, 0.0), SvgPaint::pattern(7))],
            }],
            images: vec![morph_svg::SvgImage {
                href: "data:image/png;base64,AAAA".into(),
                width: 4.0,
                height: 2.0,
                matrix: [4.0, 0.0, 0.0, 2.0, 1.0, 2.0],
                preserve_aspect_ratio: PreserveAspectRatio::default(),
            }],
            elements: vec![],
            features: vec!["path".into(), "clip".into(), "mask".into(), "pattern".into()],
        };
        struct SvShapeHelper;
        impl SvShapeHelper {
            fn make(cmd: PathCmd, fill: SvgPaint) -> SvgShape {
                let mut shape = SvgShape::new(
                    vec![
                        cmd,
                        PathCmd::L(4.0, 2.5),
                        PathCmd::C(5.0, 6.0, 7.0, 8.0, 9.0, 9.0),
                        PathCmd::Z,
                    ],
                    fill,
                );
                shape.fill_opacity = 0.5;
                shape.fill_rule = FillRule::EvenOdd;
                shape.stroke = SvgPaint::color([1.0, 0.0, 0.0, 1.0]);
                shape.stroke_width = 2.0;
                shape.opacity = 0.8;
                shape
            }
        }
        let mut lines = Vec::new();
        lines.push("SvgNode* node_0001 = new SvgNode();".to_string());
        emit_svg_scene("node_0001", &scene, "", &mut lines);
        let out = lines.join("\n");
        assert!(out.contains("node_0001->setViewBox(0.0f, 0.0f, 24.0f, 24.0f);"), "{out}");
        assert!(out.contains("node_0001->setPreserveAspectRatio(5, false);"), "{out}");
        assert!(out.contains("SvgCmd::move(1.0f, 2.5f)"), "{out}");
        assert!(out.contains("SvgCmd::line(4.0f, 2.5f)"), "{out}");
        assert!(out.contains("SvgCmd::cubic(5.0f, 6.0f, 7.0f, 8.0f, 9.0f, 9.0f)"), "{out}");
        assert!(out.contains("SvgCmd::close()"), "{out}");
        assert!(out.contains("node_0001->clips.push_back(std::move(clip));"), "{out}");
        assert!(out.contains("cs.evenOdd = true;"), "{out}");
        assert!(out.contains("shape.fill = SvgPaint::currentColor();"), "{out}");
        assert!(out.contains("shape.fillOpacity = 0.5f;"), "{out}");
        assert!(out.contains("shape.evenOdd = true;"), "{out}");
        assert!(out.contains("shape.stroke = SvgPaint::color(1.0f, 0.0f, 0.0f, 1.0f);"), "{out}");
        assert!(out.contains("shape.strokeWidth = 2.0f;"), "{out}");
        assert!(out.contains("shape.opacity = 0.8f;"), "{out}");
        assert!(out.contains("node_0001->masks.push_back(std::move(mask));"), "{out}");
        assert!(out.contains("mask.luminance = false;"), "{out}");
        assert!(out.contains("mask.region = {SvgCmd::move(0.0f, 0.0f)"), "{out}");
        assert!(out.contains("mask.shapes.push_back(std::move(shape));"), "{out}");
        assert!(out.contains("pattern.width = 8.0f;"), "{out}");
        assert!(out.contains("pattern.height = 6.0f;"), "{out}");
        assert!(out.contains("pattern.matrix[4] = 3.0f;"), "{out}");
        assert!(out.contains("pattern.shapes.push_back(std::move(shape));"), "{out}");
        assert!(out.contains("shape.fill = SvgPaint::pattern(7);"), "{out}");
        assert!(out.contains("node_0001->patterns.push_back(std::move(pattern));"), "{out}");
        assert!(out.contains("node_0001->images.push_back(std::move(image));"), "{out}");
        assert!(out.contains("image.href = \"data:image/png;base64,AAAA\";"), "{out}");
        assert!(out.contains("image.width = 4.0f;"), "{out}");
        assert!(out.contains("node_0001->shapes.push_back(shape);"), "{out}");
    }

    #[test]
    fn item_member_access_normalizes_to_subscript() {
        assert_eq!(normalize_item_access("__it.name"), "__it[\"name\"]");
        assert_eq!(normalize_item_access("__it"), "__it");
        assert_eq!(normalize_item_access("__it[\"name\"]"), "__it[\"name\"]");
        assert_eq!(normalize_item_access("morph::str(__it.name)"), "morph::str(__it[\"name\"])");
        // End-to-end through translate_js with the factory mapping.
        let mut m = HashMap::new();
        m.insert("item".to_string(), "__it".to_string());
        assert_eq!(translate_js("item.name", &m), "__it[\"name\"];");
    }
}
