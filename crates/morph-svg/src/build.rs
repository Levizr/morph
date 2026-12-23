//! Frontend-agnostic SVG scene builder.
//!
//! Takes an `SvgElement` tree (from the JSX walker today, the XML `.svg`
//! parser tomorrow) and lowers it to a flat `SvgScene`: style inheritance,
//! groups, transforms, `<defs>`/`<symbol>`/`<use>`, paint servers, clips, and
//! geometry primitives are all resolved here, so the runtime never sees
//! anything but painted shapes with normalized absolute paths.

use std::collections::HashMap;

use crate::paint::{parse_paint_value, parse_stop_color, PaintValue};
use crate::path::{
    ellipse_path, parse_path_data, parse_points, parse_transform, parse_transform_pct, path_bbox,
    rect_path, rounded_rect_path,
};
use crate::scene::{
    FillRule, LengthAdjust, LineCap, LineJoin, Matrix, ParsedSvg, PathCmd, PreserveAlign,
    PreserveAspectRatio, SvgChainEntry, SvgClipShape, SvgDiagnostic, SvgElement, SvgElementAnim,
    SvgGradient, SvgGradientKind, SvgGradientStop, SvgImage, SvgMask, SvgPaint, SvgPattern,
    SvgScene, SvgShape, SvgSpread, SvgStateStyle, SvgText, SvgTransformBox, TextAnchor,
};

/// Attributes understood as SVG presentation properties on any element.
const STYLE_ATTRS: &[&str] = &[
    "fill",
    "fill-rule",
    "fill-opacity",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "transform",
    "transform-box",
    "transform-origin",
    "color",
    "clip-path",
    "mask",
    "font-size",
    "font-family",
    "font-weight",
    "text-anchor",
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

/// Attributes accepted on gradient definitions.
const LINEAR_GRADIENT_ATTRS: &[&str] = &[
    "href",
    "xlink:href",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "x1",
    "y1",
    "x2",
    "y2",
];
const RADIAL_GRADIENT_ATTRS: &[&str] = &[
    "href",
    "xlink:href",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "cx",
    "cy",
    "r",
    "fx",
    "fy",
    "fr",
];
const STOP_ATTRS: &[&str] = &["offset", "stop-color", "stop-opacity"];
const CLIP_PATH_ATTRS: &[&str] = &["clipPathUnits", "transform"];
const TEXT_ATTRS: &[&str] = &["x", "y", "dx", "dy", "textLength", "lengthAdjust"];
const IMAGE_ATTRS: &[&str] =
    &["x", "y", "width", "height", "href", "xlink:href", "preserveAspectRatio"];
const PATTERN_ATTRS: &[&str] = &[
    "href",
    "xlink:href",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "x",
    "y",
    "width",
    "height",
    "viewBox",
    "preserveAspectRatio",
];

#[derive(Debug, Clone, PartialEq)]
enum PaintSpec {
    Paint(SvgPaint),
    Url { id: String, fallback: SvgPaint },
}

#[derive(Debug, Clone)]
enum ClipRef {
    Resolved(u32),
    Deferred { id: String, matrix: Matrix },
}

#[derive(Debug, Clone)]
struct MaskRef {
    id: String,
    matrix: Matrix,
}

struct Ctx {
    fill: PaintSpec,
    fill_opacity: f32,
    fill_rule: FillRule,
    stroke: PaintSpec,
    stroke_opacity: f32,
    stroke_width: f32,
    stroke_linecap: LineCap,
    stroke_linejoin: LineJoin,
    stroke_miterlimit: f32,
    stroke_dasharray: Vec<f32>,
    stroke_dashoffset: f32,
    matrix: Matrix,
    opacity: f32,
    clips: Vec<ClipRef>,
    masks: Vec<MaskRef>,
    viewport: [f32; 2],
    /// Nearest SVG viewport's view-box rect `[x, y, w, h]` in the current
    /// user space (the `transform-box: view-box` reference box).
    view_rect: [f32; 4],
    /// Element chain (root → current element) for animation recomposition.
    chain: Vec<SvgChainEntry>,
    font_size: f32,
    font_weight_bold: bool,
    font_family: String,
    text_anchor: TextAnchor,
}

impl Default for Ctx {
    fn default() -> Self {
        Self {
            fill: PaintSpec::Paint(SvgPaint::color([0.0, 0.0, 0.0, 1.0])),
            fill_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            stroke: PaintSpec::Paint(SvgPaint::None),
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            stroke_linecap: LineCap::Butt,
            stroke_linejoin: LineJoin::Miter,
            stroke_miterlimit: 4.0,
            stroke_dasharray: Vec::new(),
            stroke_dashoffset: 0.0,
            matrix: Matrix::IDENTITY,
            opacity: 1.0,
            clips: Vec::new(),
            masks: Vec::new(),
            viewport: [300.0, 150.0],
            view_rect: [0.0, 0.0, 300.0, 150.0],
            chain: Vec::new(),
            font_size: 16.0,
            font_weight_bold: false,
            font_family: String::new(),
            text_anchor: TextAnchor::Start,
        }
    }
}

struct State<'a> {
    ids: HashMap<String, &'a SvgElement>,
    /// Pre-order element index by identity (`*const SvgElement as usize`).
    index_map: HashMap<usize, u32>,
    elements: Vec<SvgElementAnim>,
    viewport: [f32; 2],
    gradients: Vec<SvgGradient>,
    clips: Vec<Vec<SvgClipShape>>,
    masks: Vec<SvgMask>,
    patterns: Vec<SvgPattern>,
    images: Vec<SvgImage>,
    shapes: Vec<SvgShape>,
    diags: Vec<SvgDiagnostic>,
    used_arc: bool,
    used_stroke: bool,
    used_use: bool,
    used_gradient: bool,
    used_clip: bool,
    used_mask: bool,
    used_pattern: bool,
    used_text: bool,
    used_image: bool,
    used_nested: bool,
    use_stack: Vec<String>,
    mask_stack: Vec<String>,
    pattern_stack: Vec<String>,
}

impl<'a> State<'a> {
    fn error(&mut self, el: &SvgElement, message: impl Into<String>) {
        self.diags.push(SvgDiagnostic {
            line: el.line,
            element: el.tag.clone(),
            message: message.into(),
        });
    }

    fn error_at_line(
        &mut self,
        line: usize,
        element: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.diags.push(SvgDiagnostic { line, element: element.into(), message: message.into() });
    }
}

/// Lower a root `<svg>` element tree to a canonical scene.
pub fn build_scene(root: &SvgElement) -> ParsedSvg {
    let mut ids = HashMap::new();
    collect_ids(root, &mut ids);
    // Pre-order element enumeration (root first) + Phase-2 animation table.
    let mut order: Vec<&SvgElement> = Vec::new();
    collect_order(root, &mut order);
    let mut index_map: HashMap<usize, u32> = HashMap::new();
    for (i, el) in order.iter().enumerate() {
        index_map.entry(*el as *const SvgElement as usize).or_insert(i as u32);
    }
    let mut state = State {
        ids,
        index_map,
        elements: Vec::new(),
        viewport: [300.0, 150.0],
        gradients: Vec::new(),
        clips: Vec::new(),
        masks: Vec::new(),
        patterns: Vec::new(),
        images: Vec::new(),
        shapes: Vec::new(),
        diags: Vec::new(),
        used_arc: false,
        used_stroke: false,
        used_use: false,
        used_gradient: false,
        used_clip: false,
        used_mask: false,
        used_pattern: false,
        used_text: false,
        used_image: false,
        used_nested: false,
        use_stack: Vec::new(),
        mask_stack: Vec::new(),
        pattern_stack: Vec::new(),
    };

    state.elements = order
        .iter()
        .map(|el| SvgElementAnim {
            tag: el.tag.clone(),
            line: el.line,
            animations: el.animations.clone(),
            transition_duration: el.transition_duration,
            transition_easing: el.transition_easing.clone(),
            hover: state_style_from_decls(&mut state, el, &el.hover_css),
            active: state_style_from_decls(&mut state, el, &el.active_css),
        })
        .collect();

    if root.tag != "svg" {
        state.error(root, "SVG root must be `<svg>`");
    } else {
        let attrs = norm_attrs(root);
        validate_attrs(&mut state, root, &attrs, &["viewBox", "preserveAspectRatio"], true);
        let mut ctx = Ctx::default();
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
        state.viewport = root_viewport(&attrs, view_box);
        ctx.viewport = state.viewport;
        ctx.view_rect = view_box.unwrap_or([0.0, 0.0, state.viewport[0], state.viewport[1]]);
        apply_style(&mut state, root, &attrs, &mut ctx, true);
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
        if state.used_gradient {
            features.push("gradient".into());
        }
        if state.used_clip {
            features.push("clip".into());
        }
        if state.used_mask {
            features.push("mask".into());
        }
        if state.used_pattern {
            features.push("pattern".into());
        }
        if state.used_text {
            features.push("text".into());
        }
        if state.used_image {
            features.push("image".into());
        }
        if state.used_nested {
            features.push("nested".into());
        }
        if scene_uses_css_animation(&order) {
            features.push("animate_css".into());
        }
        // Intrinsic root size: absolute `width`/`height` attributes only
        // (percentages resolve against an unknown host viewport, so they
        // stay unset and the viewBox/default sizing takes over).
        let root_size = |name: &str| -> Option<f32> {
            attr_map(&attrs)
                .get(name)
                .and_then(|v| parse_length(v).ok())
                .filter(|v| *v > 0.0)
        };
        let scene = SvgScene {
            view_box,
            width: root_size("width"),
            height: root_size("height"),
            image_context: false,
            preserve_aspect_ratio: preserve,
            shapes: std::mem::take(&mut state.shapes),
            gradients: std::mem::take(&mut state.gradients),
            clips: std::mem::take(&mut state.clips),
            masks: std::mem::take(&mut state.masks),
            patterns: std::mem::take(&mut state.patterns),
            images: std::mem::take(&mut state.images),
            elements: std::mem::take(&mut state.elements),
            features,
        };
        return ParsedSvg { scene, diagnostics: state.diags };
    }

    ParsedSvg {
        scene: SvgScene {
            view_box: None,
            width: None,
            height: None,
            image_context: false,
            preserve_aspect_ratio: PreserveAspectRatio::default(),
            shapes: Vec::new(),
            gradients: Vec::new(),
            clips: Vec::new(),
            masks: Vec::new(),
            patterns: Vec::new(),
            images: Vec::new(),
            elements: std::mem::take(&mut state.elements),
            features: vec!["path".into()],
        },
        diagnostics: state.diags,
    }
}

/// True when any element carries CSS animation/transition state or static
/// `transform-box`/`transform-origin` declarations (Phase 2 capability).
fn scene_uses_css_animation(order: &[&SvgElement]) -> bool {
    order.iter().any(|el| {
        !el.animations.is_empty()
            || el.transition_duration > 0.0
            || !el.hover_css.is_empty()
            || !el.active_css.is_empty()
            || el.css.iter().any(|(k, _)| k == "transform-box" || k == "transform-origin")
    })
}

fn collect_order<'a>(el: &'a SvgElement, out: &mut Vec<&'a SvgElement>) {
    out.push(el);
    for child in &el.children {
        collect_order(child, out);
    }
}

/// Resolve a `:hover`/`:active` declaration list into typed Phase-2 state
/// values. Paint-server (`url()`) targets are hard diagnostics: hover paint
/// animation cannot resolve per-shape gradient matrices in this subset.
fn state_style_from_decls(
    state: &mut State<'_>,
    el: &SvgElement,
    decls: &[(String, String)],
) -> SvgStateStyle {
    let mut map: HashMap<&str, &str> = HashMap::new();
    for (k, v) in decls {
        map.insert(k.as_str(), v.as_str());
    }
    let mut out = SvgStateStyle::default();
    let paint = |state: &mut State<'_>, prop: &str, raw: &str| -> Option<SvgPaint> {
        match parse_paint_value(raw) {
            Ok(PaintValue::Paint(p)) => Some(p),
            Ok(PaintValue::Url { .. }) => {
                state.error(
                    el,
                    format!("`{prop}` paint-server references in `:hover`/`:active` styles are not supported in the SVG Phase 2 subset"),
                );
                None
            }
            Err(e) => {
                state.error(el, format!("invalid `{prop}` in state style: {e}"));
                None
            }
        }
    };
    if let Some(v) = map.get("fill") {
        out.fill = paint(state, "fill", v);
    }
    if let Some(v) = map.get("stroke") {
        out.stroke = paint(state, "stroke", v);
    }
    if let Some(v) = map.get("fill-opacity") {
        match parse_opacity(v) {
            Ok(o) => out.fill_opacity = Some(o),
            Err(e) => state.error(el, format!("invalid `fill-opacity` in state style: {e}")),
        }
    }
    if let Some(v) = map.get("stroke-opacity") {
        match parse_opacity(v) {
            Ok(o) => out.stroke_opacity = Some(o),
            Err(e) => state.error(el, format!("invalid `stroke-opacity` in state style: {e}")),
        }
    }
    if let Some(v) = map.get("opacity") {
        match parse_opacity(v) {
            Ok(o) => out.opacity = Some(o),
            Err(e) => state.error(el, format!("invalid `opacity` in state style: {e}")),
        }
    }
    if let Some(v) = map.get("transform") {
        // Validate (percentages against a unit basis; resolution happens at
        // sample time against the reference box).
        match parse_transform_pct(v, [100.0, 100.0]) {
            Ok(_) => out.transform_css = Some((*v).to_string()),
            Err(e) => state.error(el, format!("invalid `transform` in state style: {e}")),
        }
    }
    out
}

fn root_viewport(attrs: &[(String, String)], view_box: Option<[f32; 4]>) -> [f32; 2] {
    if let Some(vb) = view_box {
        if vb[2] > 0.0 && vb[3] > 0.0 {
            return [vb[2], vb[3]];
        }
    }
    let map = attr_map(attrs);
    let w = map
        .get("width")
        .and_then(|v| parse_length_basis(v, 0.0).ok())
        .filter(|v| *v > 0.0)
        .unwrap_or(300.0);
    let h = map
        .get("height")
        .and_then(|v| parse_length_basis(v, 0.0).ok())
        .filter(|v| *v > 0.0)
        .unwrap_or(150.0);
    [w, h]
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

const SVG_CAMEL_ATTRS: &[&str] = &[
    "viewBox",
    "preserveAspectRatio",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "clipPathUnits",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "maskUnits",
    "maskContentUnits",
    "textLength",
    "lengthAdjust",
    "startOffset",
    "markerWidth",
    "markerHeight",
    "refX",
    "refY",
];

/// Canonicalize attribute keys: JSX camelCase → SVG kebab-case, with the
/// special SVG camelCase names (`viewBox`, `gradientUnits`, …) kept.
fn canonical_key(key: &str) -> String {
    match key {
        "viewBox" => "viewBox".into(),
        "class" | "className" => "class".into(),
        "xlinkHref" | "xlink:href" => "xlink:href".into(),
        "ariaHidden" => "aria-hidden".into(),
        "ariaLabel" => "aria-label".into(),
        "data" | "key" | "ref" => key.into(),
        _ if SVG_CAMEL_ATTRS.contains(&key) => key.to_string(),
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
            || k == "class"
            || k == "style"
            || STYLE_ATTRS.contains(&k)
            || allowed.contains(&k)
            || (is_root && ROOT_IGNORED.contains(&k))
        {
            continue;
        }
        state.error(el, format!("unsupported attribute `{k}` (not in the supported SVG subset)"));
    }
}

fn validate_exact(
    state: &mut State<'_>,
    el: &SvgElement,
    attrs: &[(String, String)],
    allowed: &[&str],
) {
    for (key, _) in attrs {
        let k = key.as_str();
        if k == "id" || k == "class" || k == "style" || allowed.contains(&k) {
            continue;
        }
        state.error(el, format!("unsupported attribute `{k}` on `<{}>`", el.tag));
    }
}

/// Merge an element's cascade layers into one ordered declaration list:
/// presentation attributes first, then builder-injected CSS declarations
/// (weakest → strongest), then the inline `style` attribute. For the root
/// `<svg>`, CSS-layer `transform`/`opacity` are dropped — the root node's
/// own MorphNode pipeline owns them.
fn merged_decls(
    el: &SvgElement,
    attrs: &[(String, String)],
    is_root: bool,
) -> Vec<(String, String)> {
    let root_skip = |k: &str| is_root && (k == "transform" || k == "opacity");
    let mut out: Vec<(String, String)> = attrs.to_vec();
    for (k, v) in &el.css {
        let ck = canonical_key(k);
        if !root_skip(&ck) {
            out.push((ck, v.clone()));
        }
    }
    if let Some(style) = attrs.iter().find(|(k, _)| k == "style").map(|(_, v)| v.clone()) {
        for (k, v) in parse_style_attr(&style) {
            let ck = canonical_key(&k);
            if !root_skip(&ck) {
                out.push((ck, v));
            }
        }
    }
    out
}

fn merged_map(
    el: &SvgElement,
    attrs: &[(String, String)],
    is_root: bool,
) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for (k, v) in merged_decls(el, attrs, is_root) {
        map.insert(k, v);
    }
    map
}

fn parse_style_attr(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for decl in raw.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            let k = k.trim().to_string();
            let v = v.trim().to_string();
            if !k.is_empty() {
                out.push((k, v));
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum OriginComp {
    Pct(f32),
    Len(f32),
}

impl OriginComp {
    fn resolve(self, basis: f32) -> f32 {
        match self {
            OriginComp::Pct(f) => f * basis,
            OriginComp::Len(v) => v,
        }
    }
}

fn parse_origin_token(tok: &str) -> Result<OriginComp, String> {
    let lower = tok.trim().to_ascii_lowercase();
    match lower.as_str() {
        "left" | "top" => return Ok(OriginComp::Pct(0.0)),
        "center" => return Ok(OriginComp::Pct(0.5)),
        "right" | "bottom" => return Ok(OriginComp::Pct(1.0)),
        _ => {}
    }
    if let Some(num) = lower.strip_suffix('%') {
        let v: f32 =
            num.trim().parse().map_err(|_| format!("invalid `transform-origin` `{tok}`"))?;
        return Ok(OriginComp::Pct(v / 100.0));
    }
    parse_length_basis(tok, 0.0)
        .map(OriginComp::Len)
        .map_err(|e| format!("invalid `transform-origin` `{tok}`: {e}"))
}

/// Resolve the SVG2 `transform-box` reference rect and `transform-origin`
/// point for an element, in the element's local (parent) user space.
/// Defaults: box = view-box; origin = `0 0` (reference-box corner), except
/// the root `<svg>` whose default origin is the reference-box center.
fn resolve_origin(
    state: &mut State<'_>,
    el: &SvgElement,
    map: &HashMap<String, String>,
    attrs: &[(String, String)],
    ctx: &Ctx,
    is_root: bool,
) -> ([f32; 2], [f32; 4]) {
    let box_kind = match map.get("transform-box") {
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "view-box" => SvgTransformBox::ViewBox,
            "fill-box" | "border-box" | "content-box" | "padding-box" => SvgTransformBox::FillBox,
            other => {
                state.error(
                    el,
                    format!("invalid `transform-box` `{other}` (expected view-box or fill-box)"),
                );
                SvgTransformBox::ViewBox
            }
        },
        None => SvgTransformBox::ViewBox,
    };
    let ref_rect = match box_kind {
        SvgTransformBox::ViewBox => ctx.view_rect,
        SvgTransformBox::FillBox => {
            element_bbox(state, el, attrs, ctx.viewport).unwrap_or(ctx.view_rect)
        }
    };
    let default_comp = if is_root { OriginComp::Pct(0.5) } else { OriginComp::Len(0.0) };
    let (cx, cy) = match map.get("transform-origin") {
        Some(v) => {
            let toks: Vec<&str> = v.split_whitespace().collect();
            let parsed = (|| -> Result<(OriginComp, OriginComp), String> {
                match toks.as_slice() {
                    [one] => Ok((parse_origin_token(one)?, OriginComp::Pct(0.5))),
                    [x, y] => Ok((parse_origin_token(x)?, parse_origin_token(y)?)),
                    _ => Err(format!("invalid `transform-origin` `{v}` (expected 1 or 2 values)")),
                }
            })();
            match parsed {
                Ok(pair) => pair,
                Err(e) => {
                    state.error(el, e);
                    (default_comp, default_comp)
                }
            }
        }
        None => (default_comp, default_comp),
    };
    ([ref_rect[0] + cx.resolve(ref_rect[2]), ref_rect[1] + cy.resolve(ref_rect[3])], ref_rect)
}

/// The element's own static `transform` (no origin wrap) from its merged
/// declarations; identity when absent/invalid/`none`.
fn plain_transform(el: &SvgElement, attrs: &[(String, String)], bases: [f32; 2]) -> Matrix {
    let map = merged_map(el, attrs, false);
    match map.get("transform") {
        Some(v) if !v.trim().eq_ignore_ascii_case("none") => {
            parse_transform_pct(v, bases).unwrap_or(Matrix::IDENTITY)
        }
        _ => Matrix::IDENTITY,
    }
}

fn transform_bbox(bbox: [f32; 4], m: &Matrix) -> [f32; 4] {
    let [x, y, w, h] = bbox;
    let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (cx, cy) in corners {
        let (tx, ty) = m.apply(cx, cy);
        min_x = min_x.min(tx);
        min_y = min_y.min(ty);
        max_x = max_x.max(tx);
        max_y = max_y.max(ty);
    }
    [min_x, min_y, max_x - min_x, max_y - min_y]
}

fn union_bbox(a: Option<[f32; 4]>, b: [f32; 4]) -> Option<[f32; 4]> {
    match a {
        None => Some(b),
        Some([ax, ay, aw, ah]) => {
            let min_x = ax.min(b[0]);
            let min_y = ay.min(b[1]);
            let max_x = (ax + aw).max(b[0] + b[2]);
            let max_y = (ay + ah).max(b[1] + b[3]);
            Some([min_x, min_y, max_x - min_x, max_y - min_y])
        }
    }
}

/// Geometry bounding box of an element's subtree in the element's local
/// (pre-own-transform) user space — the `fill-box` reference rect. Invalid
/// geometry yields `None` (the real walk reports the diagnostic).
fn element_bbox(
    state: &mut State<'_>,
    el: &SvgElement,
    attrs: &[(String, String)],
    viewport: [f32; 2],
) -> Option<[f32; 4]> {
    element_bbox_inner(state, el, attrs, viewport, 0)
}

fn element_bbox_inner(
    state: &mut State<'_>,
    el: &SvgElement,
    attrs: &[(String, String)],
    viewport: [f32; 2],
    depth: usize,
) -> Option<[f32; 4]> {
    if depth > 32 {
        return None; // cyclic `<use>` reference; the walk reports it
    }
    let map = merged_map(el, attrs, false);
    let map_ref: HashMap<&str, &str> = map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    match el.tag.as_str() {
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
            let (path, _) = build_shape_path(state, el, &el.tag, &map_ref, viewport).ok()?;
            path_bbox(&path)
        }
        "text" => {
            let len = |name: &str, basis: f32| -> f32 {
                map.get(name).and_then(|v| parse_length_basis(v, basis).ok()).unwrap_or(0.0)
            };
            let fs = map
                .get("font-size")
                .and_then(|v| parse_font_size(v, 16.0).ok())
                .filter(|v| *v > 0.0)
                .unwrap_or(16.0);
            let x = len("x", viewport[0]) + len("dx", viewport[0]);
            let y = len("y", viewport[1]) + len("dy", viewport[1]);
            let w = (normalize_svg_text(&el.text).chars().count() as f32) * fs * 0.55;
            Some([x, y - fs, w, fs])
        }
        "image" => {
            let len = |name: &str, basis: f32| -> f32 {
                map.get(name).and_then(|v| parse_length_basis(v, basis).ok()).unwrap_or(0.0)
            };
            Some([
                len("x", viewport[0]),
                len("y", viewport[1]),
                len("width", viewport[0]),
                len("height", viewport[1]),
            ])
        }
        "use" => {
            let href = map.get("href").or_else(|| map.get("xlink:href"))?;
            let id = href.trim().strip_prefix('#')?;
            let target = state.ids.get(id).copied()?;
            let tb = element_bbox_inner(state, target, &norm_attrs(target), viewport, depth + 1)?;
            let x =
                map.get("x").and_then(|v| parse_length_basis(v, viewport[0]).ok()).unwrap_or(0.0);
            let y =
                map.get("y").and_then(|v| parse_length_basis(v, viewport[1]).ok()).unwrap_or(0.0);
            Some(transform_bbox(tb, &Matrix::translate(x, y)))
        }
        "g" | "symbol" | "defs" | "svg" => {
            let mut acc: Option<[f32; 4]> = None;
            for child in &el.children {
                if child.tag == "title" || child.tag == "desc" {
                    continue;
                }
                let Some(cb) =
                    element_bbox_inner(state, child, &norm_attrs(child), viewport, depth + 1)
                else {
                    continue;
                };
                let cm = plain_transform(child, &norm_attrs(child), viewport);
                acc = union_bbox(acc, transform_bbox(cb, &cm));
            }
            if el.tag == "svg" {
                // Nested viewport: contents live behind translate(x,y)*fit.
                if let Some(inner) = acc {
                    let x = map
                        .get("x")
                        .and_then(|v| parse_length_basis(v, viewport[0]).ok())
                        .unwrap_or(0.0);
                    let y = map
                        .get("y")
                        .and_then(|v| parse_length_basis(v, viewport[1]).ok())
                        .unwrap_or(0.0);
                    let fit = match map.get("viewBox").and_then(|v| parse_view_box(v).ok()) {
                        Some(vb) => {
                            let w = map
                                .get("width")
                                .and_then(|v| parse_length_basis(v, viewport[0]).ok())
                                .unwrap_or(viewport[0]);
                            let h = map
                                .get("height")
                                .and_then(|v| parse_length_basis(v, viewport[1]).ok())
                                .unwrap_or(viewport[1]);
                            let par = map
                                .get("preserveAspectRatio")
                                .and_then(|v| parse_preserve_aspect_ratio(v).ok())
                                .unwrap_or_default();
                            view_box_matrix(vb, w, h, par)
                        }
                        None => Matrix::IDENTITY,
                    };
                    let m = Matrix::translate(x, y).mul(&fit);
                    return Some(transform_bbox(inner, &m));
                }
            }
            acc
        }
        _ => None,
    }
}

fn apply_style(
    state: &mut State<'_>,
    el: &SvgElement,
    attrs: &[(String, String)],
    ctx: &mut Ctx,
    is_root: bool,
) {
    let map = merged_map(el, attrs, is_root);
    // Transform first so clip-path/geometry-gradients see the element matrix.
    // SVG2 origin semantics: the parsed transform is wrapped by
    // T(origin) × M × T(−origin) with the origin resolved against the
    // transform-box reference rect in local user space.
    let (origin, ref_rect) = resolve_origin(state, el, &map, attrs, ctx, is_root);
    let transform_css = map.get("transform").cloned().unwrap_or_default();
    let plain = if transform_css.is_empty() || transform_css.trim().eq_ignore_ascii_case("none") {
        Matrix::IDENTITY
    } else {
        match parse_transform_pct(&transform_css, [ref_rect[2], ref_rect[3]]) {
            Ok(m) => m,
            Err(e) => {
                state.error(el, format!("invalid `transform`: {e}"));
                Matrix::IDENTITY
            }
        }
    };
    let own = Matrix::translate(origin[0], origin[1])
        .mul(&plain)
        .mul(&Matrix::translate(-origin[0], -origin[1]));
    ctx.matrix = ctx.matrix.mul(&own);
    let mut opacity_factor = 1.0f32;
    if let Some(v) = map.get("fill") {
        match parse_paint_value(v) {
            Ok(PaintValue::Paint(p)) => ctx.fill = PaintSpec::Paint(p),
            Ok(PaintValue::Url { id, fallback }) => {
                ctx.fill = PaintSpec::Url { id, fallback };
            }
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
        match parse_paint_value(v) {
            Ok(PaintValue::Paint(p)) => ctx.stroke = PaintSpec::Paint(p),
            Ok(PaintValue::Url { id, fallback }) => {
                ctx.stroke = PaintSpec::Url { id, fallback };
            }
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
        match parse_length_basis(v, norm_diagonal(ctx.viewport)) {
            Ok(w) if w >= 0.0 => ctx.stroke_width = w,
            Ok(_) => state.error(el, "`stroke-width` must not be negative"),
            Err(e) => state.error(el, format!("invalid `stroke-width`: {e}")),
        }
    }
    if let Some(v) = map.get("stroke-linecap") {
        match v.trim() {
            "butt" => ctx.stroke_linecap = LineCap::Butt,
            "round" => ctx.stroke_linecap = LineCap::Round,
            "square" => ctx.stroke_linecap = LineCap::Square,
            other => state.error(
                el,
                format!("invalid `stroke-linecap` `{other}` (expected butt/round/square)"),
            ),
        }
    }
    if let Some(v) = map.get("stroke-linejoin") {
        match v.trim() {
            "miter" => ctx.stroke_linejoin = LineJoin::Miter,
            "round" => ctx.stroke_linejoin = LineJoin::Round,
            "bevel" => ctx.stroke_linejoin = LineJoin::Bevel,
            other => state.error(
                el,
                format!("invalid `stroke-linejoin` `{other}` (expected miter/round/bevel)"),
            ),
        }
    }
    if let Some(v) = map.get("stroke-miterlimit") {
        match parse_length(v) {
            Ok(m) if m >= 1.0 => ctx.stroke_miterlimit = m,
            Ok(_) => state.error(el, "`stroke-miterlimit` must be >= 1"),
            Err(e) => state.error(el, format!("invalid `stroke-miterlimit`: {e}")),
        }
    }
    if let Some(v) = map.get("stroke-dasharray") {
        match parse_dash_array(v, norm_diagonal(ctx.viewport)) {
            Ok(d) => ctx.stroke_dasharray = d,
            Err(e) => state.error(el, format!("invalid `stroke-dasharray`: {e}")),
        }
    }
    if let Some(v) = map.get("stroke-dashoffset") {
        match parse_length_basis(v, norm_diagonal(ctx.viewport)) {
            Ok(d) => ctx.stroke_dashoffset = d,
            Err(e) => state.error(el, format!("invalid `stroke-dashoffset`: {e}")),
        }
    }
    if let Some(v) = map.get("font-size") {
        match parse_font_size(v, ctx.font_size) {
            Ok(sz) if sz > 0.0 => ctx.font_size = sz,
            Ok(_) => state.error(el, "`font-size` must be positive"),
            Err(e) => state.error(el, format!("invalid `font-size`: {e}")),
        }
    }
    if let Some(v) = map.get("font-family") {
        ctx.font_family = parse_font_family(v);
    }
    if let Some(v) = map.get("font-weight") {
        match parse_font_weight(v) {
            Ok(b) => ctx.font_weight_bold = b,
            Err(e) => state.error(el, format!("invalid `font-weight`: {e}")),
        }
    }
    if let Some(v) = map.get("text-anchor") {
        match v.trim() {
            "start" => ctx.text_anchor = TextAnchor::Start,
            "middle" => ctx.text_anchor = TextAnchor::Middle,
            "end" => ctx.text_anchor = TextAnchor::End,
            other => state
                .error(el, format!("invalid `text-anchor` `{other}` (expected start/middle/end)")),
        }
    }
    if let Some(v) = map.get("opacity") {
        match parse_opacity(v) {
            Ok(o) => {
                opacity_factor = o;
                ctx.opacity *= o;
            }
            Err(e) => state.error(el, format!("invalid `opacity`: {e}")),
        }
    }
    if let Some(v) = map.get("clip-path") {
        let s = v.trim();
        if s != "none" {
            match parse_url_id(s) {
                Ok(id) => {
                    ctx.clips.push(ClipRef::Deferred { id, matrix: ctx.matrix });
                }
                Err(e) => state.error(el, format!("invalid `clip-path`: {e}")),
            }
        }
    }
    if let Some(v) = map.get("mask") {
        let s = v.trim();
        if s != "none" {
            match parse_url_id(s) {
                Ok(id) => {
                    ctx.masks.push(MaskRef { id, matrix: ctx.matrix });
                    state.used_mask = true;
                }
                Err(e) => state.error(el, format!("invalid `mask`: {e}")),
            }
        }
    }
    // Record this element's chain instance for Phase-2 recomposition.
    let element_index =
        state.index_map.get(&(el as *const SvgElement as usize)).copied().unwrap_or(0);
    ctx.chain.push(SvgChainEntry {
        element: element_index,
        own_matrix: [own.a, own.b, own.c, own.d, own.e, own.f],
        plain_matrix: [plain.a, plain.b, plain.c, plain.d, plain.e, plain.f],
        transform_css: if plain == Matrix::IDENTITY { String::new() } else { transform_css },
        entry_matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        origin,
        ref_size: [ref_rect[2], ref_rect[3]],
        static_opacity: opacity_factor,
        has_fill: map.contains_key("fill"),
        has_stroke: map.contains_key("stroke"),
        has_fill_opacity: map.contains_key("fill-opacity"),
        has_stroke_opacity: map.contains_key("stroke-opacity"),
        is_root,
    });
}

fn parse_url_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let rest = s.strip_prefix("url(").ok_or_else(|| format!("expected `url(#id)`, got `{s}`"))?;
    let close = rest.find(')').ok_or_else(|| format!("unterminated `url(` in `{s}`"))?;
    let target = rest[..close].trim();
    let target = target
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .or_else(|| target.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(target);
    let Some(id) = target.strip_prefix('#') else {
        return Err(format!(
            "only same-document `url(#id)` references are supported (got `{target}`)"
        ));
    };
    if id.is_empty() {
        return Err("empty reference `url(#)`".into());
    }
    Ok(id.to_string())
}

fn parse_dash_array(raw: &str, basis: f32) -> Result<Vec<f32>, String> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for part in s.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
        if part.is_empty() {
            continue;
        }
        let v = parse_length_basis(part, basis)?;
        if v < 0.0 {
            return Err("dash lengths must not be negative".into());
        }
        out.push(v);
    }
    Ok(out)
}

fn walk(el: &SvgElement, parent: &Ctx, state: &mut State<'_>) {
    let tag = el.tag.as_str();
    match tag {
        "g" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, &[], false);
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx, false);
            for child in &el.children {
                walk(child, &ctx, state);
            }
        }
        "defs" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, &[], false);
            // Definitions are only rendered through paint servers, clips, and `<use>`.
        }
        "symbol" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, &["viewBox", "preserveAspectRatio"], false);
        }
        "linearGradient" | "radialGradient" => {
            let attrs = norm_attrs(el);
            let allowed =
                if tag == "linearGradient" { LINEAR_GRADIENT_ATTRS } else { RADIAL_GRADIENT_ATTRS };
            validate_exact(state, el, &attrs, allowed);
        }
        "stop" => {
            let attrs = norm_attrs(el);
            validate_exact(state, el, &attrs, STOP_ATTRS);
        }
        "clipPath" => {
            let attrs = norm_attrs(el);
            validate_exact(state, el, &attrs, CLIP_PATH_ATTRS);
        }
        "mask" => {
            let attrs = norm_attrs(el);
            validate_attrs(
                state,
                el,
                &attrs,
                &[
                    "maskUnits",
                    "maskContentUnits",
                    "x",
                    "y",
                    "width",
                    "height",
                    "mask-type",
                    "style",
                ],
                false,
            );
        }
        "pattern" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, PATTERN_ATTRS, false);
        }
        "title" | "desc" => {}
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
            let attrs = norm_attrs(el);
            let geometry: &[&str] = match tag {
                "path" => &["d"],
                "rect" => &["x", "y", "width", "height", "rx", "ry"],
                "circle" => &["cx", "cy", "r"],
                "ellipse" => &["cx", "cy", "rx", "ry"],
                "line" => &["x1", "y1", "x2", "y2"],
                "polyline" | "polygon" => &["points"],
                _ => &[],
            };
            validate_attrs(state, el, &attrs, geometry, false);
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx, false);
            let map = attr_map(&attrs);
            match build_shape_path(state, el, tag, &map, ctx.viewport) {
                Ok((path, used_arc)) => {
                    if used_arc {
                        state.used_arc = true;
                    }
                    if path.is_empty() {
                        return;
                    }
                    let bbox = path_bbox(&path);
                    let fill = resolve_paint(state, el, &ctx.fill, bbox, &ctx.matrix, ctx.viewport);
                    let stroke =
                        resolve_paint(state, el, &ctx.stroke, bbox, &ctx.matrix, ctx.viewport);
                    let clips =
                        resolve_clips(state, el, &ctx.clips, bbox, &ctx.matrix, ctx.viewport);
                    let masks = resolve_masks(state, el, &ctx.masks, bbox, ctx.viewport);
                    if (fill == SvgPaint::None && stroke == SvgPaint::None)
                        || (fill == SvgPaint::None && ctx.stroke_width <= 0.0)
                    {
                        return;
                    }
                    if stroke != SvgPaint::None && ctx.stroke_width > 0.0 {
                        state.used_stroke = true;
                    }
                    let path = path.iter().map(|c| c.transform(&ctx.matrix)).collect();
                    state.shapes.push(SvgShape {
                        path,
                        fill,
                        fill_opacity: ctx.fill_opacity,
                        fill_rule: ctx.fill_rule,
                        stroke,
                        stroke_opacity: ctx.stroke_opacity,
                        stroke_width: ctx.stroke_width,
                        opacity: ctx.opacity,
                        stroke_linecap: ctx.stroke_linecap,
                        stroke_linejoin: ctx.stroke_linejoin,
                        stroke_miterlimit: ctx.stroke_miterlimit,
                        stroke_dasharray: ctx.stroke_dasharray.clone(),
                        stroke_dashoffset: ctx.stroke_dashoffset,
                        clips,
                        masks,
                        text: None,
                        chain: ctx.chain.clone(),
                    });
                }
                Err(e) => state.error(el, e),
            }
        }
        "text" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, TEXT_ATTRS, false);
            for child in &el.children {
                if child.tag != "title" && child.tag != "desc" {
                    state.error(
                        child,
                        format!(
                            "unsupported element `<{}>` inside `<text>`; only plain text and `<title>`/`<desc>` are supported",
                            child.tag
                        ),
                    );
                }
            }
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx, false);
            let map = attr_map(&attrs);
            let x = parse_optional_len(state, el, &map, "x", ctx.viewport[0]);
            let y = parse_optional_len(state, el, &map, "y", ctx.viewport[1]);
            let dx = parse_optional_len(state, el, &map, "dx", ctx.viewport[0]);
            let dy = parse_optional_len(state, el, &map, "dy", ctx.viewport[1]);
            let text_length = match map.get("textLength") {
                Some(v) => match parse_length_basis(v, ctx.viewport[0]) {
                    Ok(n) if n >= 0.0 => Some(n),
                    Ok(_) => {
                        state.error(el, "`textLength` must not be negative");
                        None
                    }
                    Err(e) => {
                        state.error(el, format!("invalid `textLength`: {e}"));
                        None
                    }
                },
                None => None,
            };
            let length_adjust = match map.get("lengthAdjust").copied().unwrap_or("spacing") {
                "spacing" => LengthAdjust::Spacing,
                "spacingAndGlyphs" => LengthAdjust::SpacingAndGlyphs,
                other => {
                    state.error(
                        el,
                        format!(
                            "invalid `lengthAdjust` `{other}` (expected `spacing` or `spacingAndGlyphs`)"
                        ),
                    );
                    LengthAdjust::Spacing
                }
            };
            let content = normalize_svg_text(&el.text);
            if content.is_empty() {
                return;
            }
            let fill = resolve_paint(state, el, &ctx.fill, None, &ctx.matrix, ctx.viewport);
            let stroke = resolve_paint(state, el, &ctx.stroke, None, &ctx.matrix, ctx.viewport);
            let clips = resolve_clips(state, el, &ctx.clips, None, &ctx.matrix, ctx.viewport);
            let masks = resolve_masks(state, el, &ctx.masks, None, ctx.viewport);
            if (fill == SvgPaint::None && stroke == SvgPaint::None)
                || (fill == SvgPaint::None && ctx.stroke_width <= 0.0)
            {
                return;
            }
            if stroke != SvgPaint::None && ctx.stroke_width > 0.0 {
                state.used_stroke = true;
            }
            let m = ctx.matrix.mul(&Matrix::translate(x + dx, y + dy));
            state.used_text = true;
            state.shapes.push(SvgShape {
                path: Vec::new(),
                fill,
                fill_opacity: ctx.fill_opacity,
                fill_rule: ctx.fill_rule,
                stroke,
                stroke_opacity: ctx.stroke_opacity,
                stroke_width: ctx.stroke_width,
                opacity: ctx.opacity,
                stroke_linecap: ctx.stroke_linecap,
                stroke_linejoin: ctx.stroke_linejoin,
                stroke_miterlimit: ctx.stroke_miterlimit,
                stroke_dasharray: ctx.stroke_dasharray.clone(),
                stroke_dashoffset: ctx.stroke_dashoffset,
                clips,
                masks,
                text: Some(SvgText {
                    content,
                    matrix: [m.a, m.b, m.c, m.d, m.e, m.f],
                    font_size: ctx.font_size,
                    font_weight_bold: ctx.font_weight_bold,
                    font_family: ctx.font_family.clone(),
                    anchor: ctx.text_anchor,
                    text_length,
                    length_adjust,
                }),
                chain: ctx.chain.clone(),
            });
        }
        "image" => {
            let attrs = norm_attrs(el);
            validate_attrs(state, el, &attrs, IMAGE_ATTRS, false);
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx, false);
            let map = attr_map(&attrs);
            let Some(href) = map
                .get("href")
                .or_else(|| map.get("xlink:href"))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
            else {
                state.error(el, "`<image>` requires a non-empty `href`");
                return;
            };
            let x = parse_optional_len(state, el, &map, "x", ctx.viewport[0]);
            let y = parse_optional_len(state, el, &map, "y", ctx.viewport[1]);
            let width = match map.get("width") {
                Some(v) => match parse_length_basis(v, ctx.viewport[0]) {
                    Ok(w) if w >= 0.0 => w,
                    Ok(_) => {
                        state.error(el, "`<image>` width must not be negative");
                        return;
                    }
                    Err(e) => {
                        state.error(el, format!("invalid `<image>` width: {e}"));
                        return;
                    }
                },
                None => 0.0,
            };
            let height = match map.get("height") {
                Some(v) => match parse_length_basis(v, ctx.viewport[1]) {
                    Ok(h) if h >= 0.0 => h,
                    Ok(_) => {
                        state.error(el, "`<image>` height must not be negative");
                        return;
                    }
                    Err(e) => {
                        state.error(el, format!("invalid `<image>` height: {e}"));
                        return;
                    }
                },
                None => 0.0,
            };
            if let Err(e) = validate_image_href(&href) {
                state.error(el, e);
                return;
            }
            let par = match map.get("preserveAspectRatio") {
                Some(v) => match parse_preserve_aspect_ratio(v) {
                    Ok(p) => p,
                    Err(e) => {
                        state.error(el, format!("invalid `preserveAspectRatio`: {e}"));
                        PreserveAspectRatio::default()
                    }
                },
                None => PreserveAspectRatio::default(),
            };
            if width <= 0.0 || height <= 0.0 {
                return;
            }
            let bbox = Some([x, y, width, height]);
            let clips = resolve_clips(state, el, &ctx.clips, bbox, &ctx.matrix, ctx.viewport);
            let masks = resolve_masks(state, el, &ctx.masks, bbox, ctx.viewport);
            let vm = ctx.matrix.mul(&Matrix::translate(x, y)).mul(&Matrix::scale(width, height));
            let index = state.images.len() as u32;
            state.images.push(SvgImage {
                href,
                width,
                height,
                matrix: [vm.a, vm.b, vm.c, vm.d, vm.e, vm.f],
                preserve_aspect_ratio: par,
            });
            let path =
                rect_path(x, y, width, height).iter().map(|c| c.transform(&ctx.matrix)).collect();
            state.used_image = true;
            state.shapes.push(SvgShape {
                path,
                fill: SvgPaint::image(index),
                fill_opacity: 1.0,
                fill_rule: FillRule::NonZero,
                stroke: SvgPaint::None,
                stroke_opacity: 1.0,
                stroke_width: 0.0,
                opacity: ctx.opacity,
                stroke_linecap: ctx.stroke_linecap,
                stroke_linejoin: ctx.stroke_linejoin,
                stroke_miterlimit: ctx.stroke_miterlimit,
                stroke_dasharray: Vec::new(),
                stroke_dashoffset: 0.0,
                clips,
                masks,
                text: None,
                chain: ctx.chain.clone(),
            });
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
            apply_style(state, el, &attrs, &mut ctx, false);
            let map = attr_map(&attrs);
            let x = parse_optional_len(state, el, &map, "x", ctx.viewport[0]);
            let y = parse_optional_len(state, el, &map, "y", ctx.viewport[1]);
            ctx.matrix = ctx.matrix.mul(&Matrix::translate(x, y));
            if let Some(last) = ctx.chain.last_mut() {
                last.entry_matrix = {
                    let t = Matrix::translate(x, y);
                    [t.a, t.b, t.c, t.d, t.e, t.f]
                };
            }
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
            let attrs = norm_attrs(el);
            validate_attrs(
                state,
                el,
                &attrs,
                &["x", "y", "width", "height", "viewBox", "preserveAspectRatio", "overflow"],
                false,
            );
            let mut ctx = clone_ctx(parent);
            apply_style(state, el, &attrs, &mut ctx, false);
            let map = attr_map(&attrs);
            let x = parse_optional_len(state, el, &map, "x", ctx.viewport[0]);
            let y = parse_optional_len(state, el, &map, "y", ctx.viewport[1]);
            let width = match map.get("width") {
                Some(v) => match parse_length_basis(v, ctx.viewport[0]) {
                    Ok(w) => w,
                    Err(e) => {
                        state.error(el, format!("invalid `width`: {e}"));
                        0.0
                    }
                },
                None => ctx.viewport[0],
            };
            let height = match map.get("height") {
                Some(v) => match parse_length_basis(v, ctx.viewport[1]) {
                    Ok(h) => h,
                    Err(e) => {
                        state.error(el, format!("invalid `height`: {e}"));
                        0.0
                    }
                },
                None => ctx.viewport[1],
            };
            if width < 0.0 || height < 0.0 {
                state.error(el, "nested `<svg>` width/height must not be negative");
                return;
            }
            let view_box = match map.get("viewBox") {
                Some(v) => match parse_view_box(v) {
                    Ok(vb) => Some(vb),
                    Err(e) => {
                        state.error(el, format!("invalid `viewBox`: {e}"));
                        None
                    }
                },
                None => None,
            };
            let par = match map.get("preserveAspectRatio") {
                Some(v) => match parse_preserve_aspect_ratio(v) {
                    Ok(p) => p,
                    Err(e) => {
                        state.error(el, format!("invalid `preserveAspectRatio`: {e}"));
                        PreserveAspectRatio::default()
                    }
                },
                None => PreserveAspectRatio::default(),
            };
            let overflow_visible = map.get("overflow").is_some_and(|v| v.trim() == "visible");
            let base_matrix = ctx.matrix;
            if !overflow_visible && width > 0.0 && height > 0.0 {
                let rect = rect_path(x, y, width, height);
                let path = rect.iter().map(|c| c.transform(&base_matrix)).collect();
                state.used_clip = true;
                let idx = state.clips.len() as u32;
                state.clips.push(vec![SvgClipShape { path, even_odd: false }]);
                ctx.clips.push(ClipRef::Resolved(idx));
            }
            let fit = match view_box {
                Some(vb) => view_box_matrix(vb, width, height, par),
                None => Matrix::IDENTITY,
            };
            ctx.matrix = base_matrix.mul(&Matrix::translate(x, y)).mul(&fit);
            {
                let entry = Matrix::translate(x, y).mul(&fit);
                if let Some(last) = ctx.chain.last_mut() {
                    last.entry_matrix = [entry.a, entry.b, entry.c, entry.d, entry.e, entry.f];
                }
            }
            ctx.view_rect = view_box.unwrap_or([0.0, 0.0, width, height]);
            ctx.viewport = match view_box {
                Some(vb) if vb[2] > 0.0 && vb[3] > 0.0 => [vb[2], vb[3]],
                _ => [width, height],
            };
            state.used_nested = true;
            if width > 0.0 && height > 0.0 {
                for child in &el.children {
                    walk(child, &ctx, state);
                }
            }
        }
        other => {
            state.error(
                el,
                format!("unsupported SVG element `<{other}>` (not in the supported SVG subset)"),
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
        apply_style(state, target, &attrs, &mut ctx, false);
        let map = attr_map(&attrs);
        // Establish the symbol viewport from `<use>` width/height (or the
        // symbol's own size / viewBox dimensions).
        let vb = map.get("viewBox").and_then(|v| parse_view_box(v).ok());
        let width = use_attrs
            .get("width")
            .and_then(|v| parse_length_basis(v, use_ctx.viewport[0]).ok())
            .or_else(|| {
                map.get("width").and_then(|v| parse_length_basis(v, use_ctx.viewport[0]).ok())
            })
            .or_else(|| vb.map(|b| b[2]));
        let height = use_attrs
            .get("height")
            .and_then(|v| parse_length_basis(v, use_ctx.viewport[1]).ok())
            .or_else(|| {
                map.get("height").and_then(|v| parse_length_basis(v, use_ctx.viewport[1]).ok())
            })
            .or_else(|| vb.map(|b| b[3]));
        if let (Some(vb), Some(w), Some(h)) = (vb, width, height) {
            let par = match map.get("preserveAspectRatio") {
                Some(v) => parse_preserve_aspect_ratio(v).unwrap_or_default(),
                None => PreserveAspectRatio::default(),
            };
            let fit = view_box_matrix(vb, w, h, par);
            ctx.matrix = ctx.matrix.mul(&fit);
            if let Some(last) = ctx.chain.last_mut() {
                last.entry_matrix = [fit.a, fit.b, fit.c, fit.d, fit.e, fit.f];
            }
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
        fill: c.fill.clone(),
        fill_opacity: c.fill_opacity,
        fill_rule: c.fill_rule,
        stroke: c.stroke.clone(),
        stroke_opacity: c.stroke_opacity,
        stroke_width: c.stroke_width,
        stroke_linecap: c.stroke_linecap,
        stroke_linejoin: c.stroke_linejoin,
        stroke_miterlimit: c.stroke_miterlimit,
        stroke_dasharray: c.stroke_dasharray.clone(),
        stroke_dashoffset: c.stroke_dashoffset,
        matrix: c.matrix,
        opacity: c.opacity,
        clips: c.clips.clone(),
        masks: c.masks.clone(),
        viewport: c.viewport,
        view_rect: c.view_rect,
        chain: c.chain.clone(),
        font_size: c.font_size,
        font_weight_bold: c.font_weight_bold,
        font_family: c.font_family.clone(),
        text_anchor: c.text_anchor,
    }
}

fn resolve_paint(
    state: &mut State<'_>,
    el: &SvgElement,
    spec: &PaintSpec,
    bbox: Option<[f32; 4]>,
    matrix: &Matrix,
    viewport: [f32; 2],
) -> SvgPaint {
    match spec {
        PaintSpec::Paint(p) => *p,
        PaintSpec::Url { id, fallback } => match state.ids.get(id).copied() {
            Some(target) => {
                let resolved = match target.tag.as_str() {
                    "linearGradient" | "radialGradient" => {
                        resolve_gradient(state, el, target, bbox, matrix, viewport)
                    }
                    "pattern" => resolve_pattern(state, el, id, target, bbox, matrix, viewport),
                    other => Err(format!("`<{other}>` is not a paint server")),
                };
                match resolved {
                    Ok(p) => p,
                    Err(e) => {
                        state.error(el, format!("invalid paint reference `url(#{id})`: {e}"));
                        *fallback
                    }
                }
            }
            None => {
                state.error(el, format!("`url(#{id})` references unknown id"));
                *fallback
            }
        },
    }
}

fn gradient_href(el: &SvgElement) -> Option<String> {
    let attrs = norm_attrs(el);
    attrs.iter().find(|(k, _)| k == "href" || k == "xlink:href").map(|(_, v)| v.trim().to_string())
}

fn gradient_anchor(el: &SvgElement) -> String {
    el.attr("id").unwrap_or("<gradient>").to_string()
}

fn parse_pattern_coord(
    raw: Option<&str>,
    default: &str,
    basis: f32,
    object_bbox: bool,
) -> Result<f32, String> {
    let s = raw.unwrap_or(default).trim();
    if object_bbox {
        if let Some(p) = s.strip_suffix('%') {
            let v: f32 =
                p.trim().parse().map_err(|_| format!("invalid pattern coordinate `{s}`"))?;
            Ok(v / 100.0)
        } else {
            let v: f32 = s.parse().map_err(|_| format!("invalid pattern coordinate `{s}`"))?;
            if v.is_finite() {
                Ok(v)
            } else {
                Err(format!("invalid pattern coordinate `{s}`"))
            }
        }
    } else {
        parse_length_basis(s, basis)
    }
}

fn resolve_pattern(
    state: &mut State<'_>,
    ref_el: &SvgElement,
    id: &str,
    target: &SvgElement,
    bbox: Option<[f32; 4]>,
    matrix: &Matrix,
    viewport: [f32; 2],
) -> Result<SvgPaint, String> {
    if state.pattern_stack.iter().any(|s| s == id) {
        return Err(format!("cyclic pattern reference to `#{id}`"));
    }
    if target.tag != "pattern" {
        return Err(format!("`<{}>` is not a `<pattern>`", target.tag));
    }

    let mut chain: Vec<&SvgElement> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut cur: &SvgElement = target;
    loop {
        chain.push(cur);
        let Some(href) = gradient_href(cur) else { break };
        let Some(href_id) = href.strip_prefix('#') else {
            return Err(format!(
                "pattern `{}` uses external `href=\"{href}\"`; only same-document `#id` is supported",
                gradient_anchor(cur)
            ));
        };
        if seen.iter().any(|s| s == href_id) {
            return Err(format!("cyclic pattern `href` reference to `#{href_id}`"));
        }
        seen.push(href_id.to_string());
        let Some(next) = state.ids.get(href_id).copied() else {
            return Err(format!("pattern `href` references unknown id `#{href_id}`"));
        };
        if next.tag != "pattern" {
            return Err(format!(
                "pattern `href=\"#{href_id}\"` references `<{}>` instead of `<pattern>`",
                next.tag
            ));
        }
        cur = next;
    }

    for el in &chain {
        let attrs = norm_attrs(el);
        validate_attrs(state, el, &attrs, PATTERN_ATTRS, false);
    }

    let mut attrs: HashMap<String, String> = HashMap::new();
    for p in chain.iter().rev() {
        for (k, v) in norm_attrs(p) {
            attrs.insert(k, v);
        }
    }
    let get = |k: &str| attrs.get(k).map(|v| v.as_str());

    let units_bbox = match get("patternUnits").unwrap_or("objectBoundingBox") {
        "objectBoundingBox" => true,
        "userSpaceOnUse" => false,
        other => return Err(format!("invalid `patternUnits` `{other}`")),
    };
    let content_bbox = match get("patternContentUnits").unwrap_or("userSpaceOnUse") {
        "objectBoundingBox" => true,
        "userSpaceOnUse" => false,
        other => return Err(format!("invalid `patternContentUnits` `{other}`")),
    };
    let pattern_transform = match get("patternTransform") {
        Some(v) => parse_transform(v).map_err(|e| format!("invalid `patternTransform`: {e}"))?,
        None => Matrix::IDENTITY,
    };

    let bounds = match bbox {
        Some([bx, by, bw, bh]) if bw > 0.0 && bh > 0.0 => Some((bx, by, bw, bh)),
        _ => None,
    };
    let (tile_w, tile_h, origin) = if units_bbox {
        let Some((bx, by, bw, bh)) = bounds else {
            return Err("objectBoundingBox pattern applied to an empty or zero-area shape".into());
        };
        let x = parse_pattern_coord(get("x"), "0", 1.0, true)?;
        let y = parse_pattern_coord(get("y"), "0", 1.0, true)?;
        let w = parse_pattern_coord(get("width"), "0", 1.0, true)?;
        let h = parse_pattern_coord(get("height"), "0", 1.0, true)?;
        if w < 0.0 || h < 0.0 {
            return Err("pattern `width`/`height` must not be negative".into());
        }
        (w * bw, h * bh, (bx + x * bw, by + y * bh))
    } else {
        let x = parse_pattern_coord(get("x"), "0", viewport[0], false)?;
        let y = parse_pattern_coord(get("y"), "0", viewport[1], false)?;
        let w = parse_pattern_coord(get("width"), "0", viewport[0], false)?;
        let h = parse_pattern_coord(get("height"), "0", viewport[1], false)?;
        if w < 0.0 || h < 0.0 {
            return Err("pattern `width`/`height` must not be negative".into());
        }
        (w, h, (x, y))
    };
    state.used_pattern = true;
    if tile_w <= 0.0 || tile_h <= 0.0 {
        return Ok(SvgPaint::None);
    }

    let view_box = match get("viewBox") {
        Some(v) => Some(parse_view_box(v).map_err(|e| format!("invalid `viewBox`: {e}"))?),
        None => None,
    };
    let par = match get("preserveAspectRatio") {
        Some(v) => parse_preserve_aspect_ratio(v)
            .map_err(|e| format!("invalid `preserveAspectRatio`: {e}"))?,
        None => PreserveAspectRatio::default(),
    };
    let content_matrix = if let Some(vb) = view_box {
        view_box_matrix(vb, tile_w, tile_h, par)
    } else if content_bbox {
        let Some((_, _, bw, bh)) = bounds else {
            return Err(
                "objectBoundingBox pattern content applied to an empty or zero-area shape".into()
            );
        };
        Matrix::scale(bw, bh)
    } else {
        Matrix::IDENTITY
    };

    let content_el = chain
        .iter()
        .copied()
        .find(|p| p.children.iter().any(|c| c.tag != "title" && c.tag != "desc"));

    let tile_matrix = matrix.mul(&pattern_transform).mul(&Matrix::translate(origin.0, origin.1));

    let mut ctx = Ctx::default();
    ctx.viewport = view_box.map_or(viewport, |vb| [vb[2], vb[3]]);
    ctx.matrix = content_matrix;
    let merged: Vec<(String, String)> = attrs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    apply_style(state, target, &merged, &mut ctx, false);
    ctx.clips.clear();
    ctx.masks.clear();

    state.pattern_stack.push(id.to_string());
    let saved_shapes = std::mem::take(&mut state.shapes);
    if let Some(content_el) = content_el {
        for child in &content_el.children {
            if child.tag == "title" || child.tag == "desc" {
                continue;
            }
            walk(child, &ctx, state);
        }
    }
    let mut shapes = std::mem::replace(&mut state.shapes, saved_shapes);
    state.pattern_stack.pop();

    // Pattern content is built through `content_matrix` (viewBox fit or
    // objectBoundingBox scaling); fold its uniform scale into stroke metrics
    // the same way geometry coordinates were folded.
    let det = content_matrix.a * content_matrix.d - content_matrix.b * content_matrix.c;
    let stroke_scale = det.abs().sqrt();
    if (stroke_scale - 1.0).abs() > 1e-6 {
        for shape in &mut shapes {
            shape.stroke_width *= stroke_scale;
            shape.stroke_dashoffset *= stroke_scale;
            for d in &mut shape.stroke_dasharray {
                *d *= stroke_scale;
            }
        }
    }

    let index = state.patterns.len() as u32;
    state.patterns.push(SvgPattern {
        width: tile_w,
        height: tile_h,
        matrix: [
            tile_matrix.a,
            tile_matrix.b,
            tile_matrix.c,
            tile_matrix.d,
            tile_matrix.e,
            tile_matrix.f,
        ],
        shapes,
    });
    let _ = ref_el;
    Ok(SvgPaint::pattern(index))
}

fn resolve_gradient(
    state: &mut State<'_>,
    ref_el: &SvgElement,
    target: &SvgElement,
    bbox: Option<[f32; 4]>,
    matrix: &Matrix,
    viewport: [f32; 2],
) -> Result<SvgPaint, String> {
    let kind_tag = match target.tag.as_str() {
        "linearGradient" | "radialGradient" => target.tag.as_str(),
        other => return Err(format!("`<{other}>` is not a gradient paint server")),
    };

    // Walk the href chain (nearest attributes win, stops come from the first
    // gradient in the chain that defines any).
    let mut chain: Vec<&SvgElement> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut cur: &SvgElement = target;
    loop {
        chain.push(cur);
        let Some(href) = gradient_href(cur) else { break };
        let Some(id) = href.strip_prefix('#') else {
            return Err(format!(
                "gradient `{}` uses external `href=\"{href}\"`; only same-document `#id` is supported",
                gradient_anchor(cur)
            ));
        };
        if seen.iter().any(|s| s == id) {
            return Err(format!("cyclic gradient `href` reference to `#{id}`"));
        }
        seen.push(id.to_string());
        let Some(next) = state.ids.get(id).copied() else {
            return Err(format!("gradient `href` references unknown id `#{id}`"));
        };
        if next.tag != kind_tag {
            return Err(format!(
                "gradient `href=\"#{id}\"` references `<{}>` instead of `<{kind_tag}>`",
                next.tag
            ));
        }
        cur = next;
    }

    let mut attrs: HashMap<String, String> = HashMap::new();
    for g in chain.iter().rev() {
        for (k, v) in norm_attrs(g) {
            attrs.insert(k, v);
        }
    }
    let get = |k: &str| attrs.get(k).map(|v| v.as_str());

    let units = match get("gradientUnits").unwrap_or("objectBoundingBox") {
        "objectBoundingBox" => GradientUnits::ObjectBoundingBox,
        "userSpaceOnUse" => GradientUnits::UserSpaceOnUse,
        other => return Err(format!("invalid `gradientUnits` `{other}`")),
    };
    let spread = match get("spreadMethod").unwrap_or("pad") {
        "pad" => SvgSpread::Pad,
        "reflect" => SvgSpread::Reflect,
        "repeat" => SvgSpread::Repeat,
        other => return Err(format!("invalid `spreadMethod` `{other}`")),
    };
    let g_transform = match get("gradientTransform") {
        Some(v) => parse_transform(v).map_err(|e| format!("invalid `gradientTransform`: {e}"))?,
        None => Matrix::IDENTITY,
    };

    let norm = norm_diagonal(viewport);
    let linear = kind_tag == "linearGradient";
    let (gkind, forward) = if linear {
        let x1 = gradient_coord(get("x1"), "0", viewport[0], units)?;
        let y1 = gradient_coord(get("y1"), "0", viewport[1], units)?;
        let default_x2 = if units == GradientUnits::ObjectBoundingBox {
            "100%".to_string()
        } else {
            format!("{}", viewport[0])
        };
        let x2 = gradient_coord(get("x2"), &default_x2, viewport[0], units)?;
        let y2 = gradient_coord(get("y2"), "0", viewport[1], units)?;
        (
            SvgGradientKind::Linear { x1, y1, x2, y2 },
            gradient_matrix(units, bbox, matrix, &g_transform)?,
        )
    } else {
        let cx = gradient_coord(get("cx"), "50%", viewport[0], units)?;
        let cy = gradient_coord(get("cy"), "50%", viewport[1], units)?;
        let r = gradient_coord(get("r"), "50%", norm, units)?;
        let fx = match get("fx") {
            Some(v) => gradient_coord(Some(v), "50%", viewport[0], units)?,
            None => cx,
        };
        let fy = match get("fy") {
            Some(v) => gradient_coord(Some(v), "50%", viewport[1], units)?,
            None => cy,
        };
        let fr = gradient_coord(get("fr"), "0", norm, units)?;
        let r = r.max(0.0);
        (
            SvgGradientKind::Radial { cx, cy, r, fx, fy, fr: fr.max(0.0) },
            gradient_matrix(units, bbox, matrix, &g_transform)?,
        )
    };

    // Stops come from the first gradient in the chain with stop children.
    let stops_el = chain.iter().copied().find(|g| g.children.iter().any(|c| c.tag == "stop"));
    let mut stops = Vec::new();
    if let Some(stops_el) = stops_el {
        let mut prev = 0.0_f32;
        for child in &stops_el.children {
            if child.tag != "stop" {
                state.error_at_line(
                    child.line,
                    child.tag.clone(),
                    format!("unsupported element `<{}>` inside `<stop>` container", child.tag),
                );
                continue;
            }
            let stop_attrs = norm_attrs(child);
            validate_exact(state, child, &stop_attrs, STOP_ATTRS);
            let merged = merged_map(child, &stop_attrs, false);
            let map: HashMap<&str, &str> =
                merged.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let offset = match map.get("offset") {
                Some(v) => parse_stop_offset(v)?,
                None => 0.0,
            };
            let offset = offset.max(prev).clamp(0.0, 1.0);
            prev = offset;
            let color = match map.get("stop-color") {
                Some(v) => parse_stop_color(v).map_err(|e| format!("invalid `stop-color`: {e}"))?,
                None => SvgPaint::color([0.0, 0.0, 0.0, 1.0]),
            };
            let opacity = match map.get("stop-opacity") {
                Some(v) => parse_opacity(v).map_err(|e| format!("invalid `stop-opacity`: {e}"))?,
                None => 1.0,
            };
            stops.push(SvgGradientStop { offset, color, opacity });
        }
    }
    if stops.is_empty() {
        // A gradient without stops paints nothing.
        return Ok(SvgPaint::None);
    }
    state.used_gradient = true;
    let index = state.gradients.len() as u32;
    state.gradients.push(SvgGradient {
        kind: gkind,
        spread,
        matrix: [forward.a, forward.b, forward.c, forward.d, forward.e, forward.f],
        stops,
    });
    let _ = ref_el;
    Ok(SvgPaint::gradient(index))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GradientUnits {
    ObjectBoundingBox,
    UserSpaceOnUse,
}

fn gradient_coord(
    raw: Option<&str>,
    default: &str,
    basis: f32,
    units: GradientUnits,
) -> Result<f32, String> {
    let s = raw.unwrap_or(default).trim();
    match units {
        GradientUnits::ObjectBoundingBox => {
            if let Some(pct) = s.strip_suffix('%') {
                let v: f32 =
                    pct.trim().parse().map_err(|_| format!("invalid gradient coordinate `{s}`"))?;
                Ok(v / 100.0)
            } else {
                let v: f32 = s.parse().map_err(|_| format!("invalid gradient coordinate `{s}`"))?;
                if v.is_finite() {
                    Ok(v)
                } else {
                    Err(format!("invalid gradient coordinate `{s}`"))
                }
            }
        }
        GradientUnits::UserSpaceOnUse => parse_length_basis(s, basis),
    }
}

fn gradient_matrix(
    units: GradientUnits,
    bbox: Option<[f32; 4]>,
    ctx: &Matrix,
    g_transform: &Matrix,
) -> Result<Matrix, String> {
    let user = match units {
        GradientUnits::UserSpaceOnUse => ctx.mul(g_transform),
        GradientUnits::ObjectBoundingBox => {
            let Some([bx, by, bw, bh]) = bbox else {
                return Err("objectBoundingBox gradient applied to an empty shape".into());
            };
            if bw <= 0.0 || bh <= 0.0 {
                return Err("objectBoundingBox gradient applied to a zero-area shape".into());
            }
            // local = B * gradientTransform * gradient
            let b = Matrix::translate(bx, by).mul(&Matrix::scale(bw, bh));
            ctx.mul(&b).mul(g_transform)
        }
    };
    Ok(user)
}

fn parse_stop_offset(raw: &str) -> Result<f32, String> {
    let s = raw.trim();
    let v = if let Some(p) = s.strip_suffix('%') {
        p.trim().parse::<f32>().map_err(|_| format!("invalid stop offset `{raw}`"))? / 100.0
    } else {
        s.parse::<f32>().map_err(|_| format!("invalid stop offset `{raw}`"))?
    };
    if v.is_finite() {
        Ok(v.clamp(0.0, 1.0))
    } else {
        Err(format!("invalid stop offset `{raw}`"))
    }
}

fn resolve_clips(
    state: &mut State<'_>,
    el: &SvgElement,
    refs: &[ClipRef],
    bbox: Option<[f32; 4]>,
    matrix: &Matrix,
    viewport: [f32; 2],
) -> Vec<u32> {
    let mut out = Vec::new();
    for r in refs {
        match r {
            ClipRef::Resolved(i) => out.push(*i),
            ClipRef::Deferred { id, matrix: clip_matrix } => {
                match resolve_clip_path(state, el, id, bbox, clip_matrix, viewport) {
                    Ok(Some(i)) => out.push(i),
                    Ok(None) => {}
                    Err(e) => state.error(el, format!("invalid `clip-path=\"url(#{id})\"`: {e}")),
                }
            }
        }
    }
    let _ = matrix;
    out
}

fn resolve_masks(
    state: &mut State<'_>,
    el: &SvgElement,
    refs: &[MaskRef],
    bbox: Option<[f32; 4]>,
    viewport: [f32; 2],
) -> Vec<u32> {
    let mut out = Vec::new();
    for r in refs {
        match resolve_mask(state, el, &r.id, bbox, &r.matrix, viewport) {
            Ok(Some(i)) => out.push(i),
            Ok(None) => {}
            Err(e) => state.error(el, format!("invalid `mask=\"url(#{})\"`: {e}", r.id)),
        }
    }
    out
}

fn parse_mask_luminance(target: &SvgElement) -> Result<bool, String> {
    let attrs = norm_attrs(target);
    let map = attr_map(&attrs);
    let mut kind = map.get("mask-type").map(|v| v.trim().to_string());
    if let Some(style) = map.get("style") {
        for decl in style.split(';') {
            let decl = decl.trim();
            if decl.is_empty() {
                continue;
            }
            let Some((name, value)) = decl.split_once(':') else {
                return Err(format!("invalid inline `style` declaration `{decl}`"));
            };
            let name = name.trim();
            let value = value.trim().trim_end_matches("!important").trim();
            if name == "mask-type" {
                kind = Some(value.to_string());
            } else {
                return Err(format!(
                    "unsupported inline `style` property `{name}` on `<mask>` (only `mask-type` is supported)"
                ));
            }
        }
    }
    match kind.as_deref() {
        None | Some("luminance") => Ok(true),
        Some("alpha") => Ok(false),
        Some(other) => {
            Err(format!("invalid `mask-type` `{other}` (expected `luminance` or `alpha`)"))
        }
    }
}

fn parse_mask_coord(
    raw: Option<&str>,
    default: &str,
    basis: f32,
    object_bbox: bool,
) -> Result<f32, String> {
    let s = raw.unwrap_or(default).trim();
    if object_bbox {
        if let Some(p) = s.strip_suffix('%') {
            let v: f32 = p.trim().parse().map_err(|_| format!("invalid mask coordinate `{s}`"))?;
            Ok(v / 100.0)
        } else {
            let v: f32 = s.parse().map_err(|_| format!("invalid mask coordinate `{s}`"))?;
            if v.is_finite() {
                Ok(v)
            } else {
                Err(format!("invalid mask coordinate `{s}`"))
            }
        }
    } else {
        parse_length_basis(s, basis)
    }
}

fn resolve_mask(
    state: &mut State<'_>,
    ref_el: &SvgElement,
    id: &str,
    bbox: Option<[f32; 4]>,
    ref_matrix: &Matrix,
    viewport: [f32; 2],
) -> Result<Option<u32>, String> {
    if state.mask_stack.iter().any(|s| s == id) {
        return Err(format!("cyclic mask reference to `#{id}`"));
    }
    let Some(target) = state.ids.get(id).copied() else {
        return Err(format!("unknown id `#{id}`"));
    };
    if target.tag != "mask" {
        return Err(format!("`<{}>` is not a `<mask>`", target.tag));
    }
    let target_attrs = norm_attrs(target);
    validate_attrs(
        state,
        target,
        &target_attrs,
        &["maskUnits", "maskContentUnits", "x", "y", "width", "height", "mask-type", "style"],
        false,
    );
    let map = attr_map(&target_attrs);
    let units_bbox = match map.get("maskUnits").copied().unwrap_or("objectBoundingBox") {
        "objectBoundingBox" => true,
        "userSpaceOnUse" => false,
        other => return Err(format!("invalid `maskUnits` `{other}`")),
    };
    let content_bbox = match map.get("maskContentUnits").copied().unwrap_or("userSpaceOnUse") {
        "userSpaceOnUse" => false,
        "objectBoundingBox" => true,
        other => return Err(format!("invalid `maskContentUnits` `{other}`")),
    };
    let luminance = parse_mask_luminance(target)?;

    let bbox_matrix = |bounds: Option<[f32; 4]>| -> Result<Matrix, String> {
        let Some([bx, by, bw, bh]) = bounds else {
            return Err("objectBoundingBox mask applied to an empty shape".into());
        };
        if bw <= 0.0 || bh <= 0.0 {
            return Err("objectBoundingBox mask applied to a zero-area shape".into());
        }
        Ok(Matrix::translate(bx, by).mul(&Matrix::scale(bw, bh)))
    };

    let region_matrix = if units_bbox { ref_matrix.mul(&bbox_matrix(bbox)?) } else { *ref_matrix };
    let (rx, ry, rw, rh) = if units_bbox {
        (
            parse_mask_coord(map.get("x").copied(), "-0.1", 1.0, true)?,
            parse_mask_coord(map.get("y").copied(), "-0.1", 1.0, true)?,
            parse_mask_coord(map.get("width").copied(), "1.2", 1.0, true)?,
            parse_mask_coord(map.get("height").copied(), "1.2", 1.0, true)?,
        )
    } else {
        (
            parse_mask_coord(map.get("x").copied(), "-10%", viewport[0], false)?,
            parse_mask_coord(map.get("y").copied(), "-10%", viewport[1], false)?,
            parse_mask_coord(map.get("width").copied(), "120%", viewport[0], false)?,
            parse_mask_coord(map.get("height").copied(), "120%", viewport[1], false)?,
        )
    };
    let region = if rw <= 0.0 || rh <= 0.0 {
        Vec::new()
    } else {
        rect_path(rx, ry, rw, rh).iter().map(|c| c.transform(&region_matrix)).collect()
    };

    let content_matrix =
        if content_bbox { ref_matrix.mul(&bbox_matrix(bbox)?) } else { *ref_matrix };

    let mut ctx = Ctx::default();
    ctx.viewport = viewport;
    ctx.matrix = content_matrix;
    apply_style(state, target, &target_attrs, &mut ctx, false);
    ctx.clips.clear();
    ctx.masks.clear();

    state.mask_stack.push(id.to_string());
    let saved_shapes = std::mem::take(&mut state.shapes);
    for child in &target.children {
        walk(child, &ctx, state);
    }
    let shapes = std::mem::replace(&mut state.shapes, saved_shapes);
    state.mask_stack.pop();

    state.used_mask = true;
    let index = state.masks.len() as u32;
    state.masks.push(SvgMask { luminance, region, shapes });
    let _ = ref_el;
    Ok(Some(index))
}

fn resolve_clip_path(
    state: &mut State<'_>,
    ref_el: &SvgElement,
    id: &str,
    bbox: Option<[f32; 4]>,
    matrix: &Matrix,
    viewport: [f32; 2],
) -> Result<Option<u32>, String> {
    let Some(target) = state.ids.get(id).copied() else {
        return Err(format!("unknown id `#{id}`"));
    };
    if target.tag != "clipPath" {
        return Err(format!("`<{}>` is not a `<clipPath>`", target.tag));
    }
    let attrs = norm_attrs(target);
    validate_exact(state, target, &attrs, CLIP_PATH_ATTRS);
    let map = attr_map(&attrs);
    let units = match map.get("clipPathUnits").copied().unwrap_or("userSpaceOnUse") {
        "userSpaceOnUse" => ClipUnits::UserSpaceOnUse,
        "objectBoundingBox" => ClipUnits::ObjectBoundingBox,
        other => return Err(format!("invalid `clipPathUnits` `{other}`")),
    };
    let clip_transform = match map.get("transform") {
        Some(v) => parse_transform(v).map_err(|e| format!("invalid clipPath `transform`: {e}"))?,
        None => Matrix::IDENTITY,
    };
    let base = match units {
        ClipUnits::UserSpaceOnUse => matrix.mul(&clip_transform),
        ClipUnits::ObjectBoundingBox => {
            let Some([bx, by, bw, bh]) = bbox else {
                return Err("objectBoundingBox clipPath applied to an empty shape".into());
            };
            if bw <= 0.0 || bh <= 0.0 {
                return Ok(None);
            }
            let b = Matrix::translate(bx, by).mul(&Matrix::scale(bw, bh));
            matrix.mul(&b).mul(&clip_transform)
        }
    };
    let mut shapes = Vec::new();
    for child in &target.children {
        collect_clip_element(child, &base, false, &mut shapes, state, viewport);
    }
    if shapes.is_empty() {
        // Empty clip paths clip everything away; still record an entry so
        // the runtime masks the shape out.
    }
    state.used_clip = true;
    let index = state.clips.len() as u32;
    state.clips.push(shapes);
    let _ = ref_el;
    Ok(Some(index))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipUnits {
    ObjectBoundingBox,
    UserSpaceOnUse,
}

fn collect_clip_element(
    el: &SvgElement,
    parent_matrix: &Matrix,
    parent_even_odd: bool,
    out: &mut Vec<SvgClipShape>,
    state: &mut State<'_>,
    viewport: [f32; 2],
) {
    let tag = el.tag.as_str();
    let attrs = norm_attrs(el);
    match tag {
        "g" => {
            validate_attrs(state, el, &attrs, &["clip-rule"], false);
            let map = attr_map(&attrs);
            let m = match map.get("transform") {
                Some(v) => match parse_transform(v) {
                    Ok(t) => parent_matrix.mul(&t),
                    Err(e) => {
                        state.error(el, format!("invalid `transform`: {e}"));
                        *parent_matrix
                    }
                },
                None => *parent_matrix,
            };
            let even = match map.get("clip-rule") {
                Some(v) => parse_clip_rule(state, el, v, parent_even_odd),
                None => parent_even_odd,
            };
            for child in &el.children {
                collect_clip_element(child, &m, even, out, state, viewport);
            }
        }
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
            let geometry: &[&str] = match tag {
                "path" => &["d", "clip-rule"],
                "rect" => &["x", "y", "width", "height", "rx", "ry", "clip-rule"],
                "circle" => &["cx", "cy", "r", "clip-rule"],
                "ellipse" => &["cx", "cy", "rx", "ry", "clip-rule"],
                "line" => &["x1", "y1", "x2", "y2", "clip-rule"],
                "polyline" | "polygon" => &["points", "clip-rule"],
                _ => &[],
            };
            validate_attrs(state, el, &attrs, geometry, false);
            let map = attr_map(&attrs);
            let m = match map.get("transform") {
                Some(v) => match parse_transform(v) {
                    Ok(t) => parent_matrix.mul(&t),
                    Err(e) => {
                        state.error(el, format!("invalid `transform`: {e}"));
                        *parent_matrix
                    }
                },
                None => *parent_matrix,
            };
            let even = match map.get("clip-rule") {
                Some(v) => parse_clip_rule(state, el, v, parent_even_odd),
                None => parent_even_odd,
            };
            match build_shape_path(state, el, tag, &map, viewport) {
                Ok((path, _)) => {
                    if !path.is_empty() {
                        let path = path.iter().map(|c| c.transform(&m)).collect();
                        out.push(SvgClipShape { path, even_odd: even });
                    }
                }
                Err(e) => state.error(el, e),
            }
        }
        "use" => {
            validate_attrs(
                state,
                el,
                &attrs,
                &["x", "y", "width", "height", "href", "xlink:href"],
                false,
            );
            let map = attr_map(&attrs);
            let x = parse_optional_len(state, el, &map, "x", viewport[0]);
            let y = parse_optional_len(state, el, &map, "y", viewport[1]);
            let m = parent_matrix.mul(&Matrix::translate(x, y));
            let even = match map.get("clip-rule") {
                Some(v) => parse_clip_rule(state, el, v, parent_even_odd),
                None => parent_even_odd,
            };
            let Some(href) = map.get("href").or_else(|| map.get("xlink:href")) else {
                state.error(el, "`<use>` inside `<clipPath>` requires `href=\"#id\"`");
                return;
            };
            let Some(id) = href.trim().strip_prefix('#') else {
                state.error(el, "`<use>` inside `<clipPath>` supports only same-document `#id`");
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
            state.use_stack.push(id.to_string());
            if target.tag == "symbol" {
                let sattrs = norm_attrs(target);
                let smap = attr_map(&sattrs);
                let vb = smap.get("viewBox").and_then(|v| parse_view_box(v).ok());
                let width = map
                    .get("width")
                    .and_then(|v| parse_length_basis(v, viewport[0]).ok())
                    .or_else(|| vb.map(|b| b[2]));
                let height = map
                    .get("height")
                    .and_then(|v| parse_length_basis(v, viewport[1]).ok())
                    .or_else(|| vb.map(|b| b[3]));
                let mut sym_m = m;
                if let (Some(vb), Some(w), Some(h)) = (vb, width, height) {
                    let par = smap
                        .get("preserveAspectRatio")
                        .and_then(|v| parse_preserve_aspect_ratio(v).ok())
                        .unwrap_or_default();
                    sym_m = sym_m.mul(&view_box_matrix(vb, w, h, par));
                }
                for child in &target.children {
                    collect_clip_element(child, &sym_m, even, out, state, viewport);
                }
            } else if target.tag == "defs" {
                state.error(target, "`<use>` cannot reference `<defs>` directly");
            } else {
                collect_clip_element(target, &m, even, out, state, viewport);
            }
            state.use_stack.pop();
        }
        "title" | "desc" | "defs" => {}
        "clipPath" => {
            state.error(el, "nested `<clipPath>` is not supported");
        }
        other => {
            state.error(el, format!("unsupported element `<{other}>` inside `<clipPath>`"));
        }
    }
}

fn parse_clip_rule(state: &mut State<'_>, el: &SvgElement, raw: &str, default: bool) -> bool {
    match raw.trim() {
        "nonzero" => false,
        "evenodd" => true,
        other => {
            state.error(
                el,
                format!("invalid `clip-rule` `{other}` (expected `nonzero` or `evenodd`)"),
            );
            default
        }
    }
}

fn build_shape_path(
    _state: &mut State<'_>,
    _el: &SvgElement,
    tag: &str,
    map: &HashMap<&str, &str>,
    viewport: [f32; 2],
) -> Result<(Vec<PathCmd>, bool), String> {
    let vw = viewport[0];
    let vh = viewport[1];
    let diag = norm_diagonal(viewport);
    let len = |name: &str, default: f32, basis: f32| -> Result<f32, String> {
        match map.get(name) {
            Some(v) => parse_length_basis(v, basis),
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
            let x = len("x", 0.0, vw)?;
            let y = len("y", 0.0, vh)?;
            let w = len("width", 0.0, vw)?;
            let h = len("height", 0.0, vh)?;
            if w < 0.0 || h < 0.0 {
                return Err("`<rect>` width/height must not be negative".into());
            }
            if w == 0.0 || h == 0.0 {
                return Ok((Vec::new(), false));
            }
            let rx_attr = match map.get("rx") {
                Some(v) => Some(parse_length_basis(v, vw)?),
                None => None,
            };
            let ry_attr = match map.get("ry") {
                Some(v) => Some(parse_length_basis(v, vh)?),
                None => None,
            };
            if rx_attr.is_some_and(|v| v < 0.0) || ry_attr.is_some_and(|v| v < 0.0) {
                return Err("`<rect>` rx/ry must not be negative".into());
            }
            let (rx, ry) = match (rx_attr, ry_attr) {
                (None, None) => (0.0, 0.0),
                (Some(rx), None) => (rx, rx),
                (None, Some(ry)) => (ry, ry),
                (Some(rx), Some(ry)) => (rx, ry),
            };
            if rx > 0.0 && ry > 0.0 {
                Ok((rounded_rect_path(x, y, w, h, rx, ry), false))
            } else {
                Ok((rect_path(x, y, w, h), false))
            }
        }
        "circle" => {
            let cx = len("cx", 0.0, vw)?;
            let cy = len("cy", 0.0, vh)?;
            let r = len("r", 0.0, diag)?;
            if r < 0.0 {
                return Err("`<circle>` r must not be negative".into());
            }
            if r == 0.0 {
                return Ok((Vec::new(), false));
            }
            Ok((ellipse_path(cx, cy, r, r), false))
        }
        "ellipse" => {
            let cx = len("cx", 0.0, vw)?;
            let cy = len("cy", 0.0, vh)?;
            let rx = len("rx", 0.0, vw)?;
            let ry = len("ry", 0.0, vh)?;
            if rx < 0.0 || ry < 0.0 {
                return Err("`<ellipse>` rx/ry must not be negative".into());
            }
            if rx == 0.0 || ry == 0.0 {
                return Ok((Vec::new(), false));
            }
            Ok((ellipse_path(cx, cy, rx, ry), false))
        }
        "line" => {
            let x1 = len("x1", 0.0, vw)?;
            let y1 = len("y1", 0.0, vh)?;
            let x2 = len("x2", 0.0, vw)?;
            let y2 = len("y2", 0.0, vh)?;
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
    basis: f32,
) -> f32 {
    match map.get(name) {
        Some(v) => match parse_length_basis(v, basis) {
            Ok(n) => n,
            Err(e) => {
                state.error(el, format!("invalid `{name}`: {e}"));
                0.0
            }
        },
        None => 0.0,
    }
}

/// Parse an absolute SVG length (unitless, `px`, or an absolute physical unit).
/// Percentages are rejected; use [`parse_length_basis`] where a viewport or
/// bounding basis is known.
pub fn parse_length(raw: &str) -> Result<f32, String> {
    parse_length_impl(raw, None)
}

/// Parse an SVG length, resolving percentages against `basis`.
pub fn parse_length_basis(raw: &str, basis: f32) -> Result<f32, String> {
    parse_length_impl(raw, Some(basis))
}

fn parse_length_impl(raw: &str, basis: Option<f32>) -> Result<f32, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(format!("invalid length `{raw}`"));
    }
    if let Some(pct) = s.strip_suffix('%') {
        let Some(basis) = basis else {
            return Err(format!("percentage length `{raw}` is not valid in this attribute"));
        };
        let v: f32 = pct.trim().parse().map_err(|_| format!("invalid length `{raw}`"))?;
        let out = v / 100.0 * basis;
        return if out.is_finite() { Ok(out) } else { Err(format!("invalid length `{raw}`")) };
    }
    let units: &[(&str, f32)] = &[
        ("px", 1.0),
        ("pt", 96.0 / 72.0),
        ("pc", 16.0),
        ("in", 96.0),
        ("cm", 96.0 / 2.54),
        ("mm", 96.0 / 25.4),
        ("q", 96.0 / 101.6),
    ];
    let lower = s.to_ascii_lowercase();
    let mut number = s;
    let mut scale = 1.0_f32;
    for (unit, factor) in units {
        if lower.ends_with(unit) && lower.len() > unit.len() {
            // Only strip if the remainder parses as a number.
            let candidate = &s[..s.len() - unit.len()];
            if candidate.trim_end().parse::<f32>().is_ok() {
                number = candidate;
                scale = *factor;
                break;
            }
        }
    }
    let v: f32 = number.trim().parse().map_err(|_| format!("invalid length `{raw}`"))?;
    let out = v * scale;
    if out.is_finite() {
        Ok(out)
    } else {
        Err(format!("invalid length `{raw}`"))
    }
}

fn norm_diagonal(viewport: [f32; 2]) -> f32 {
    let (w, h) = (viewport[0], viewport[1]);
    ((w * w + h * h) / 2.0).sqrt()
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

fn parse_font_size(raw: &str, parent: f32) -> Result<f32, String> {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    if let Some(v) = lower.strip_suffix("em") {
        let n: f32 = v.trim().parse().map_err(|_| format!("invalid font size `{raw}`"))?;
        return Ok(n * parent);
    }
    if let Some(v) = s.strip_suffix('%') {
        let n: f32 = v.trim().parse().map_err(|_| format!("invalid font size `{raw}`"))?;
        return Ok(n / 100.0 * parent);
    }
    const KEYWORDS: &[(&str, f32)] = &[
        ("xx-small", 9.0),
        ("x-small", 10.0),
        ("small", 13.0),
        ("medium", 16.0),
        ("large", 18.0),
        ("x-large", 24.0),
        ("xx-large", 32.0),
    ];
    for (name, value) in KEYWORDS {
        if lower == *name {
            return Ok(*value);
        }
    }
    parse_length(s)
}

fn parse_font_family(raw: &str) -> String {
    raw.split(',').next().unwrap_or(raw).trim().trim_matches('"').trim_matches('\'').to_string()
}

fn parse_font_weight(raw: &str) -> Result<bool, String> {
    let s = raw.trim().to_ascii_lowercase();
    match s.as_str() {
        "normal" | "lighter" => Ok(false),
        "bold" | "bolder" => Ok(true),
        other => {
            if let Ok(n) = other.parse::<u32>() {
                Ok(n >= 600)
            } else {
                Err(format!("invalid `font-weight` `{raw}`"))
            }
        }
    }
}

fn validate_image_href(href: &str) -> Result<(), String> {
    let h = href.trim();
    let lower = h.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || h.starts_with("//") {
        return Err(
            "network image references are not supported (embed a data URI or use a local file)"
                .into(),
        );
    }
    if h.starts_with('#') {
        return Err("fragment image references are not supported on `<image>`".into());
    }
    // A local `.svg` source would need a second scene bake inside the
    // rasterizer's stb path; reference the file from `<img>` instead.
    let path_part = h.split(['?', '#']).next().unwrap_or(h).to_ascii_lowercase();
    if path_part.ends_with(".svg") {
        return Err(
            "SVG images inside `<image>` are not supported (raster formats only); use the `.svg` file as an `<img>` source instead"
                .into(),
        );
    }
    if lower.starts_with("data:") {
        let Some(rest) = h.get(5..) else {
            return Err("invalid data URI in `<image>`".into());
        };
        let Some(comma) = rest.find(',') else {
            return Err("invalid data URI in `<image>`: missing comma".into());
        };
        let meta = &rest[..comma];
        let payload = &rest[comma + 1..];
        let meta_lower = meta.to_ascii_lowercase();
        if meta_lower.contains("image/svg") {
            return Err(
                "SVG images inside `<image>` are not supported (raster formats only)".into()
            );
        }
        if !meta_lower.ends_with(";base64") {
            return Err("only base64-encoded data URIs are supported in `<image>`".into());
        }
        if payload.trim().is_empty() {
            return Err("empty data URI payload in `<image>`".into());
        }
        validate_base64_payload(payload)?;
    }
    Ok(())
}

fn validate_base64_payload(payload: &str) -> Result<(), String> {
    let mut count = 0usize;
    let mut padding = 0usize;
    for b in payload.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' => {
                if padding > 0 {
                    return Err("invalid base64 data URI payload in `<image>`".into());
                }
                count += 1;
            }
            b'=' => {
                padding += 1;
                if padding > 2 {
                    return Err("invalid base64 data URI payload in `<image>`".into());
                }
                count += 1;
            }
            _ => return Err("invalid base64 data URI payload in `<image>`".into()),
        }
    }
    if count == 0 || count % 4 != 0 {
        return Err(
            "invalid base64 data URI payload in `<image>` (length must be a multiple of 4)".into(),
        );
    }
    Ok(())
}

fn normalize_svg_text(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
        } else {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(ch);
        }
    }
    out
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
