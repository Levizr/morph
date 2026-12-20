//! Frontend-agnostic SVG scene builder.
//!
//! Takes an `SvgElement` tree (from the JSX walker today, the XML `.svg`
//! parser tomorrow) and lowers it to a flat `SvgScene`: style inheritance,
//! groups, transforms, `<defs>`/`<symbol>`/`<use>`, and geometry primitives
//! are all resolved here, so the runtime never sees anything but painted
//! shapes with normalized absolute paths.

use std::collections::HashMap;

use crate::paint::parse_paint;
use crate::path::{ellipse_path, parse_path_data, parse_points, parse_transform, rect_path};
use crate::scene::{
    FillRule, Matrix, ParsedSvg, PathCmd, PreserveAlign, PreserveAspectRatio, SvgDiagnostic,
    SvgElement, SvgPaint, SvgScene, SvgShape,
};

/// Attributes understood as SVG presentation properties on any element.
const STYLE_ATTRS: &[&str] = &[
    "fill",
    "fill-rule",
    "fill-opacity",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "opacity",
    "transform",
];

/// Root attributes that belong to layout/document setup rather than paint.
const ROOT_IGNORED: &[&str] = &[
    "width",
    "height",
    "class",
    "style",
    "xmlns",
    "xmlns:xlink",
    "version",
    "aria-hidden",
    "aria-label",
    "role",
    "focusable",
];

struct Ctx {
    fill: SvgPaint,
    fill_opacity: f32,
    fill_rule: FillRule,
    stroke: SvgPaint,
    stroke_opacity: f32,
    stroke_width: f32,
    matrix: Matrix,
    opacity: f32,
}

impl Default for Ctx {
    fn default() -> Self {
        Self {
            fill: SvgPaint::color([0.0, 0.0, 0.0, 1.0]),
            fill_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            stroke: SvgPaint::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            matrix: Matrix::IDENTITY,
            opacity: 1.0,
        }
    }
}

struct State<'a> {
    ids: HashMap<String, &'a SvgElement>,
    shapes: Vec<SvgShape>,
    diags: Vec<SvgDiagnostic>,
    used_arc: bool,
    used_stroke: bool,
    used_use: bool,
    use_stack: Vec<String>,
}

impl<'a> State<'a> {
    fn error(&mut self, el: &SvgElement, message: impl Into<String>) {
        self.diags.push(SvgDiagnostic {
            line: el.line,
            element: el.tag.clone(),
            message: message.into(),
        });
    }
}

/// Lower a root `<svg>` element tree to a canonical scene.
pub fn build_scene(root: &SvgElement) -> ParsedSvg {
    let mut ids = HashMap::new();
    collect_ids(root, &mut ids);
    let mut state = State {
        ids,
        shapes: Vec::new(),
        diags: Vec::new(),
        used_arc: false,
        used_stroke: false,
        used_use: false,
        use_stack: Vec::new(),
    };

    if root.tag != "svg" {
        state.error(root, "SVG root must be `<svg>`");
    } else {
        let attrs = norm_attrs(root);
        validate_attrs(&mut state, root, &attrs, &["viewBox", "preserveAspectRatio"], true);
        let mut ctx = Ctx::default();
        apply_style(&mut state, root, &attrs, &mut ctx);
        let view_box = match attr_map(&attrs).get("viewBox") {
            Some(v) => match parse_view_box(v) {
                Ok(vb) => Some(vb),
                Err(e) => {
                    state.error(root, format!("invalid `viewBox`: {e}"));
                    None
                }
            },
            None => None,
        };
        let preserve = match attr_map(&attrs).get("preserveAspectRatio") {
            Some(v) => match parse_preserve_aspect_ratio(v) {
                Ok(p) => p,
                Err(e) => {
                    state.error(root, format!("invalid `preserveAspectRatio`: {e}"));
                    PreserveAspectRatio::default()
                }
            },
            None => PreserveAspectRatio::default(),
        };
        for child in &root.children {
            walk(child, &ctx, &mut state);
        }
        let mut features = vec!["path".to_string()];
        if state.used_arc {
            features.push("arc".into());
        }
        if state.used_stroke {
            features.push("stroke".into());
        }
        if state.used_use {
            features.push("use".into());
        }
        let scene = SvgScene {
            view_box,
            preserve_aspect_ratio: preserve,
            shapes: std::mem::take(&mut state.shapes),
            features,
        };
        return ParsedSvg { scene, diagnostics: state.diags };
    }

    ParsedSvg {
        scene: SvgScene {
            view_box: None,
            preserve_aspect_ratio: PreserveAspectRatio::default(),
            shapes: Vec::new(),
            features: vec!["path".into()],
        },
        diagnostics: state.diags,
    }
}

fn collect_ids<'a>(el: &'a SvgElement, out: &mut HashMap<String, &'a SvgElement>) {
    if let Some(id) = el.attr("id") {
        out.entry(id.to_string()).or_insert(el);
    }
    for child in &el.children {
        collect_ids(child, out);
    }
}

fn camel_to_kebab(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Canonicalize attribute keys: JSX camelCase → SVG kebab-case, with the
/// special SVG names (`viewBox`, `preserveAspectRatio`, `xlink:href`) kept.
fn canonical_key(key: &str) -> String {
    match key {
        "viewBox" => "viewBox".into(),
        "preserveAspectRatio" => "preserveAspectRatio".into(),
        "className" => "class".into(),
        "xlinkHref" | "xlink:href" => "xlink:href".into(),
        "ariaHidden" => "aria-hidden".into(),
        "ariaLabel" => "aria-label".into(),
        "data" | "key" | "ref" => key.into(),
        _ => {
            if key.contains('-') || key.chars().all(|c| !c.is_ascii_uppercase()) {
                key.to_string()
            } else {
                camel_to_kebab(key)
            }
        }
    }
}

fn norm_attrs(el: &SvgElement) -> Vec<(String, String)> {
    el.attrs.iter().map(|(k, v)| (canonical_key(k), v.clone())).collect()
}

fn attr_map<'a>(attrs: &'a [(String, String)]) -> HashMap<&'a str, &'a str> {
    attrs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

fn validate_attrs(
    state: &mut State<'_>,
    el: &SvgElement,
    attrs: &[(String, String)],
    allowed: &[&str],
    is_root: bool,
) {
    for (key, _) in attrs {
        let k = key.as_str();
        if k == "id"
            || STYLE_ATTRS.contains(&k)
            || allowed.contains(&k)
            || (is_root && ROOT_IGNORED.contains(&k))
        {
            continue;
        }
        state.error(el, format!("unsupported attribute `{k}` (not in the Phase 0 SVG subset)"));
    }
}

fn apply_style(state: &mut State<'_>, el: &SvgElement, attrs: &[(String, String)], ctx: &mut Ctx) {
    let map = attr_map(attrs);
    if let Some(v) = map.get("fill") {
        match parse_paint(v) {
            Ok(p) => ctx.fill = p,
            Err(e) => state.error(el, format!("invalid `fill`: {e}")),
        }
    }
    if let Some(v) = map.get("fill-opacity") {
        match parse_opacity(v) {
            Ok(o) => ctx.fill_opacity = o,
            Err(e) => state.error(el, format!("invalid `fill-opacity`: {e}")),
        }
    }
    if let Some(v) = map.get("fill-rule") {
        match v.trim() {
            "nonzero" => ctx.fill_rule = FillRule::NonZero,
            "evenodd" => ctx.fill_rule = FillRule::EvenOdd,
            other => state.error(
                el,
                format!("invalid `fill-rule` `{other}` (expected `nonzero` or `evenodd`)"),
            ),
        }
    }
    if let Some(v) = map.get("stroke") {
        match parse_paint(v) {
            Ok(p) => ctx.stroke = p,
            Err(e) => state.error(el, format!("invalid `stroke`: {e}")),
        }
    }
    if let Some(v) = map.get("stroke-opacity") {
        match parse_opacity(v) {
            Ok(o) => ctx.stroke_opacity = o,
            Err(e) => state.error(el, format!("invalid `stroke-opacity`: {e}")),
        }
    }
    if let Some(v) = map.get("stroke-width") {
        match parse_length(v) {
            Ok(w) if w >= 0.0 => ctx.stroke_width = w,
            Ok(_) => state.error(el, "`stroke-width` must not be negative"),
            Err(e) => state.error(el, format!("invalid `stroke-width`: {e}")),
        }
    }
    if let Some(v) = map.get("opacity") {
        match parse_opacity(v) {
            Ok(o) => ctx.opacity *= o,
            Err(e) => state.error(el, format!("invalid `opacity`: {e}")),
        }
    }
    if let Some(v) = map.get("transform") {
        match parse_transform(v) {
            Ok(m) => ctx.matrix = ctx.matrix.mul(&m),
            Err(e) => state.error(el, format!("invalid `transform`: {e}")),
        }
    }
}

fn walk(el: &SvgElement, parent: &Ctx, state: &mut State<'_>) {
    let tag = el.tag.as_str();
    match tag {
        "g" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, &[], false);
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx);
            for child in &el.children {
                walk(child, &ctx, state);
            }
        }
        "defs" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, &[], false);
            // Definitions are only rendered through `<use>`.
        }
        "symbol" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, &["viewBox", "preserveAspectRatio"], false);
        }
        "title" | "desc" => {}
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
            let attrs = norm_attrs(el);
            let geometry: &[&str] = match tag {
                "path" => &["d"],
                "rect" => &["x", "y", "width", "height"],
                "circle" => &["cx", "cy", "r"],
                "ellipse" => &["cx", "cy", "rx", "ry"],
                "line" => &["x1", "y1", "x2", "y2"],
                "polyline" | "polygon" => &["points"],
                _ => &[],
            };
            validate_attrs(state, el, &attrs, geometry, false);
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx);
            let map = attr_map(&attrs);
            match build_shape_path(state, el, tag, &map) {
                Ok((path, used_arc)) => {
                    if used_arc {
                        state.used_arc = true;
                    }
                    if ctx.stroke != SvgPaint::None && ctx.stroke_width > 0.0 {
                        state.used_stroke = true;
                    }
                    if path.is_empty()
                        || (ctx.fill == SvgPaint::None && ctx.stroke == SvgPaint::None)
                    {
                        return;
                    }
                    let path = path.iter().map(|c| c.transform(&ctx.matrix)).collect();
                    state.shapes.push(SvgShape {
                        path,
                        fill: ctx.fill,
                        fill_opacity: ctx.fill_opacity,
                        fill_rule: ctx.fill_rule,
                        stroke: ctx.stroke,
                        stroke_opacity: ctx.stroke_opacity,
                        stroke_width: ctx.stroke_width,
                        opacity: ctx.opacity,
                    });
                }
                Err(e) => state.error(el, e),
            }
        }
        "use" => {
            let attrs = norm_attrs(el);
            validate_attrs(
                state,
                el,
                &attrs,
                &["x", "y", "width", "height", "href", "xlink:href"],
                false,
            );
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx);
            let map = attr_map(&attrs);
            let x = parse_optional_len(state, el, &map, "x");
            let y = parse_optional_len(state, el, &map, "y");
            ctx.matrix = ctx.matrix.mul(&Matrix::translate(x, y));
            let Some(href) = map.get("href").or_else(|| map.get("xlink:href")) else {
                state.error(el, "`<use>` requires an `href=\"#id\"` reference");
                return;
            };
            let Some(id) = href.trim().strip_prefix('#') else {
                state.error(
                    el,
                    format!("`<use href=\"{href}\">`: only same-document `#id` references are supported"),
                );
                return;
            };
            let Some(target) = state.ids.get(id).copied() else {
                state.error(el, format!("`<use>` references unknown id `#{id}`"));
                return;
            };
            if state.use_stack.iter().any(|s| s == id) {
                state.error(el, format!("cyclic `<use>` reference to `#{id}`"));
                return;
            }
            state.used_use = true;
            state.use_stack.push(id.to_string());
            render_reference(target, &ctx, state, &map);
            state.use_stack.pop();
        }
        "svg" => {
            state.error(el, "nested `<svg>` is not supported in the Phase 0 SVG subset");
        }
        other => {
            state.error(
                el,
                format!("unsupported SVG element `<{other}>` (not in the Phase 0 SVG subset)"),
            );
        }
    }
}

fn render_reference(
    target: &SvgElement,
    use_ctx: &Ctx,
    state: &mut State<'_>,
    use_attrs: &HashMap<&str, &str>,
) {
    if target.tag == "symbol" {
        let attrs = norm_attrs(target);
        let mut ctx = clone_ctx(use_ctx);
        // The symbol's own presentation attributes act as inherited defaults.
        apply_style(state, target, &attrs, &mut ctx);
        let map = attr_map(&attrs);
        // Establish the symbol viewport from `<use>` width/height (or the
        // symbol's own size / viewBox dimensions).
        let vb = map.get("viewBox").and_then(|v| parse_view_box(v).ok());
        let width = use_attrs
            .get("width")
            .and_then(|v| parse_length(v).ok())
            .or_else(|| map.get("width").and_then(|v| parse_length(v).ok()))
            .or_else(|| vb.map(|b| b[2]));
        let height = use_attrs
            .get("height")
            .and_then(|v| parse_length(v).ok())
            .or_else(|| map.get("height").and_then(|v| parse_length(v).ok()))
            .or_else(|| vb.map(|b| b[3]));
        if let (Some(vb), Some(w), Some(h)) = (vb, width, height) {
            let par = match map.get("preserveAspectRatio") {
                Some(v) => parse_preserve_aspect_ratio(v).unwrap_or_default(),
                None => PreserveAspectRatio::default(),
            };
            let fit = view_box_matrix(vb, w, h, par);
            ctx.matrix = ctx.matrix.mul(&fit);
        }
        for child in &target.children {
            walk(child, &ctx, state);
        }
    } else if target.tag == "defs" {
        state.error(target, "`<use>` cannot reference `<defs>` directly");
    } else {
        walk(target, use_ctx, state);
    }
}

fn clone_ctx(c: &Ctx) -> Ctx {
    Ctx {
        fill: c.fill,
        fill_opacity: c.fill_opacity,
        fill_rule: c.fill_rule,
        stroke: c.stroke,
        stroke_opacity: c.stroke_opacity,
        stroke_width: c.stroke_width,
        matrix: c.matrix,
        opacity: c.opacity,
    }
}

fn build_shape_path(
    state: &mut State<'_>,
    el: &SvgElement,
    tag: &str,
    map: &HashMap<&str, &str>,
) -> Result<(Vec<PathCmd>, bool), String> {
    let len = |name: &str, default: f32| -> Result<f32, String> {
        match map.get(name) {
            Some(v) => parse_length(v),
            None => Ok(default),
        }
    };
    match tag {
        "path" => {
            let d = map.get("d").copied().unwrap_or("");
            let (cmds, used_arc) = parse_path_data(d).map_err(|e| format!("invalid `d`: {e}"))?;
            Ok((cmds, used_arc))
        }
        "rect" => {
            if map.contains_key("rx") || map.contains_key("ry") {
                state.error(
                    el,
                    "rounded `<rect>` (rx/ry) is not supported in the Phase 0 SVG subset",
                );
                return Ok((Vec::new(), false));
            }
            let x = len("x", 0.0)?;
            let y = len("y", 0.0)?;
            let w = len("width", 0.0)?;
            let h = len("height", 0.0)?;
            if w < 0.0 || h < 0.0 {
                return Err("`<rect>` width/height must not be negative".into());
            }
            if w == 0.0 || h == 0.0 {
                return Ok((Vec::new(), false));
            }
            Ok((rect_path(x, y, w, h), false))
        }
        "circle" => {
            let cx = len("cx", 0.0)?;
            let cy = len("cy", 0.0)?;
            let r = len("r", 0.0)?;
            if r < 0.0 {
                return Err("`<circle>` r must not be negative".into());
            }
            if r == 0.0 {
                return Ok((Vec::new(), false));
            }
            Ok((ellipse_path(cx, cy, r, r), false))
        }
        "ellipse" => {
            let cx = len("cx", 0.0)?;
            let cy = len("cy", 0.0)?;
            let rx = len("rx", 0.0)?;
            let ry = len("ry", 0.0)?;
            if rx < 0.0 || ry < 0.0 {
                return Err("`<ellipse>` rx/ry must not be negative".into());
            }
            if rx == 0.0 || ry == 0.0 {
                return Ok((Vec::new(), false));
            }
            Ok((ellipse_path(cx, cy, rx, ry), false))
        }
        "line" => {
            let x1 = len("x1", 0.0)?;
            let y1 = len("y1", 0.0)?;
            let x2 = len("x2", 0.0)?;
            let y2 = len("y2", 0.0)?;
            Ok((vec![PathCmd::M(x1, y1), PathCmd::L(x2, y2)], false))
        }
        "polyline" | "polygon" => {
            let points = map.get("points").copied().unwrap_or("");
            let cmds = parse_points(points, tag == "polygon")?;
            Ok((cmds, false))
        }
        other => Err(format!("unsupported shape `<{other}>`")),
    }
}

fn parse_optional_len(
    state: &mut State<'_>,
    el: &SvgElement,
    map: &HashMap<&str, &str>,
    name: &str,
) -> f32 {
    match map.get(name) {
        Some(v) => match parse_length(v) {
            Ok(n) => n,
            Err(e) => {
                state.error(el, format!("invalid `{name}`: {e}"));
                0.0
            }
        },
        None => 0.0,
    }
}

/// Parse a unitless or `px` length. Percentages are rejected in Phase 0.
pub fn parse_length(raw: &str) -> Result<f32, String> {
    let s = raw.trim();
    if s.ends_with('%') {
        return Err("percentage lengths are not supported in the Phase 0 SVG subset".into());
    }
    let s = s.strip_suffix("px").unwrap_or(s).trim();
    let v: f32 = s.parse().map_err(|_| format!("invalid length `{raw}`"))?;
    if v.is_finite() {
        Ok(v)
    } else {
        Err(format!("invalid length `{raw}`"))
    }
}

fn parse_opacity(raw: &str) -> Result<f32, String> {
    let s = raw.trim();
    let v = if let Some(pct) = s.strip_suffix('%') {
        pct.trim().parse::<f32>().map_err(|_| format!("invalid opacity `{raw}`"))? / 100.0
    } else {
        s.parse::<f32>().map_err(|_| format!("invalid opacity `{raw}`"))?
    };
    if v.is_finite() {
        Ok(v.clamp(0.0, 1.0))
    } else {
        Err(format!("invalid opacity `{raw}`"))
    }
}

fn parse_view_box(raw: &str) -> Result<[f32; 4], String> {
    let parts: Vec<&str> = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 4 {
        return Err(format!("expected 4 numbers, got `{raw}`"));
    }
    let mut out = [0.0_f32; 4];
    for (i, p) in parts.iter().enumerate() {
        out[i] = parse_length(p)?;
    }
    if out[2] < 0.0 || out[3] < 0.0 {
        return Err("width/height must not be negative".into());
    }
    Ok(out)
}

fn parse_preserve_aspect_ratio(raw: &str) -> Result<PreserveAspectRatio, String> {
    let mut tokens = raw.split_ascii_whitespace();
    let mut align_tok = tokens.next().ok_or_else(|| "missing align token".to_string())?;
    if align_tok == "defer" {
        align_tok = tokens.next().ok_or_else(|| "missing align token after defer".to_string())?;
    }
    let align = match align_tok {
        "none" => PreserveAlign::None,
        "xMinYMin" => PreserveAlign::XMinYMin,
        "xMidYMin" => PreserveAlign::XMidYMin,
        "xMaxYMin" => PreserveAlign::XMaxYMin,
        "xMinYMid" => PreserveAlign::XMinYMid,
        "xMidYMid" => PreserveAlign::XMidYMid,
        "xMaxYMid" => PreserveAlign::XMaxYMid,
        "xMinYMax" => PreserveAlign::XMinYMax,
        "xMidYMax" => PreserveAlign::XMidYMax,
        "xMaxYMax" => PreserveAlign::XMaxYMax,
        other => return Err(format!("unknown align `{other}`")),
    };
    let slice = match tokens.next() {
        None => false,
        Some("meet") => false,
        Some("slice") => true,
        Some(other) => return Err(format!("expected `meet` or `slice`, got `{other}`")),
    };
    Ok(PreserveAspectRatio { align, slice })
}

/// Matrix mapping a viewBox `[x y w h]` into a viewport `w x h` with the
/// given preserveAspectRatio semantics.
fn view_box_matrix(vb: [f32; 4], w: f32, h: f32, par: PreserveAspectRatio) -> Matrix {
    let [vx, vy, vw, vh] = vb;
    if vw <= 0.0 || vh <= 0.0 {
        return Matrix::IDENTITY;
    }
    let (sx, sy) = if par.align == PreserveAlign::None {
        (w / vw, h / vh)
    } else {
        let s = if par.slice { (w / vw).max(h / vh) } else { (w / vw).min(h / vh) };
        (s, s)
    };
    let tx = -vx * sx + (w - vw * sx) * par.align.fx();
    let ty = -vy * sy + (h - vh * sy) * par.align.fy();
    Matrix { a: sx, b: 0.0, c: 0.0, d: sy, e: tx, f: ty }
}
