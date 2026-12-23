//! Canonical SVG scene IR shared by every frontend (inline JSX, `.svg` files).
//!
//! Frontends lower their input to `SvgElement` trees; `build` turns that into
//! `SvgScene`. Nothing downstream knows whether the source was JSX or XML.

use serde::{Deserialize, Serialize};

/// Straight RGBA color, components in 0..=1.
pub type Rgba = [f32; 4];

/// Normalized path command. Coordinates are absolute and expressed in the
/// element's final user space (all transforms already folded in). Arcs,
/// quadratics, smooth curves, and relative commands are lowered by the
/// parser so the runtime only ever sees these four commands.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathCmd {
    /// Absolute move-to.
    M(f32, f32),
    /// Absolute line-to.
    L(f32, f32),
    /// Absolute cubic Bézier (x1 y1 x2 y2 x y).
    C(f32, f32, f32, f32, f32, f32),
    /// Close current subpath.
    Z,
}

impl PathCmd {
    /// Apply an affine transform (a b c d e f) to the command's points.
    pub fn transform(&self, m: &Matrix) -> Self {
        match *self {
            Self::M(x, y) => {
                let (tx, ty) = m.apply(x, y);
                Self::M(tx, ty)
            }
            Self::L(x, y) => {
                let (tx, ty) = m.apply(x, y);
                Self::L(tx, ty)
            }
            Self::C(x1, y1, x2, y2, x, y) => {
                let (a1, b1) = m.apply(x1, y1);
                let (a2, b2) = m.apply(x2, y2);
                let (ax, by) = m.apply(x, y);
                Self::C(a1, b1, a2, b2, ax, by)
            }
            Self::Z => Self::Z,
        }
    }
}

/// 2D affine matrix: x' = a*x + c*y + e, y' = b*x + d*y + f.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Matrix {
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn translate(tx: f32, ty: f32) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: tx, f: ty }
    }

    pub fn scale(sx: f32, sy: f32) -> Self {
        Self { a: sx, b: 0.0, c: 0.0, d: sy, e: 0.0, f: 0.0 }
    }

    pub fn rotate(deg: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        Self { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }

    /// Matrix product `self * rhs` (rhs applies first to a point).
    pub fn mul(&self, rhs: &Self) -> Self {
        Self {
            a: self.a * rhs.a + self.c * rhs.b,
            b: self.b * rhs.a + self.d * rhs.b,
            c: self.a * rhs.c + self.c * rhs.d,
            d: self.b * rhs.c + self.d * rhs.d,
            e: self.a * rhs.e + self.c * rhs.f + self.e,
            f: self.b * rhs.e + self.d * rhs.f + self.f,
        }
    }

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }
}

/// Paint sources supported by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SvgPaint {
    None,
    Color {
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    },
    #[serde(rename = "currentcolor")]
    CurrentColor,
    /// Reference into [`SvgScene::gradients`].
    Gradient {
        index: u32,
    },
    /// Reference into [`SvgScene::patterns`].
    Pattern {
        index: u32,
    },
    /// Reference into [`SvgScene::images`].
    Image {
        index: u32,
    },
}

impl SvgPaint {
    pub fn color(c: Rgba) -> Self {
        Self::Color { r: c[0], g: c[1], b: c[2], a: c[3] }
    }

    pub fn gradient(index: u32) -> Self {
        Self::Gradient { index }
    }

    pub fn pattern(index: u32) -> Self {
        Self::Pattern { index }
    }

    pub fn image(index: u32) -> Self {
        Self::Image { index }
    }
}

/// How a gradient behaves outside its 0..1 stop range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SvgSpread {
    Pad,
    Reflect,
    Repeat,
}

/// One gradient color stop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgGradientStop {
    pub offset: f32,
    /// `Color` or `CurrentColor` (gradient paint servers are not valid here).
    pub color: SvgPaint,
    pub opacity: f32,
}

/// Gradient geometry in gradient coordinates. The `matrix` on
/// [`SvgGradient`] maps these coordinates into final scene space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SvgGradientKind {
    Linear { x1: f32, y1: f32, x2: f32, y2: f32 },
    Radial { cx: f32, cy: f32, r: f32, fx: f32, fy: f32, fr: f32 },
}

/// A resolved paint server. `matrix` is `[a b c d e f]` mapping gradient
/// coordinates to final scene coordinates (objectBoundingBox and all
/// ancestor transforms already folded in).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgGradient {
    pub kind: SvgGradientKind,
    pub spread: SvgSpread,
    pub matrix: [f32; 6],
    pub stops: Vec<SvgGradientStop>,
}

/// A resolved `<pattern>`: one tile's content in tile-local coordinates
/// (`[0,width] x [0,height]`). `matrix` maps tile-local coordinates to final
/// scene coordinates (patternUnits, patternTransform, and ancestors folded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgPattern {
    pub width: f32,
    pub height: f32,
    pub matrix: [f32; 6],
    pub shapes: Vec<SvgShape>,
}

/// Horizontal anchoring for `<text>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextAnchor {
    #[default]
    Start,
    Middle,
    End,
}

/// How `textLength` is achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LengthAdjust {
    #[default]
    Spacing,
    #[serde(rename = "spacingAndGlyphs")]
    SpacingAndGlyphs,
}

/// Shaped `<text>` payload carried by an otherwise ordinary [`SvgShape`].
/// `matrix` maps text-local coordinates (baseline at origin, one unit per
/// scene user unit at `font_size`) into final scene coordinates. The runtime
/// expands glyph outlines into the shape's `path` before rasterization using
/// the shipped FreeType/HarfBuzz stack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgText {
    pub content: String,
    pub matrix: [f32; 6],
    pub font_size: f32,
    #[serde(default)]
    pub font_weight_bold: bool,
    #[serde(default)]
    pub font_family: String,
    #[serde(default)]
    pub anchor: TextAnchor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_length: Option<f32>,
    #[serde(default)]
    pub length_adjust: LengthAdjust,
}

/// A resolved raster `<image>` asset. `matrix` maps the normalized viewport
/// `[0,1] x [0,1]` into final scene coordinates; `preserve_aspect_ratio`
/// positions the image content inside that viewport once its intrinsic size
/// is known at runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgImage {
    pub href: String,
    /// Viewport size in the element's user coordinate system, needed to fit
    /// the image content under `preserveAspectRatio`.
    pub width: f32,
    pub height: f32,
    /// Forward matrix `[a b c d e f]` mapping the normalized viewport
    /// `[0,1] x [0,1]` into final scene coordinates.
    pub matrix: [f32; 6],
    #[serde(default)]
    pub preserve_aspect_ratio: PreserveAspectRatio,
}

/// `stroke-linecap` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// `stroke-linejoin` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

fn default_miter_limit() -> f32 {
    4.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreserveAspectRatio {
    /// One of `none`, `xMinYMin`, `xMidYMin`, `xMaxYMin`, `xMinYMid`,
    /// `xMidYMid`, `xMaxYMid`, `xMinYMax`, `xMidYMax`, `xMaxYMax`.
    pub align: PreserveAlign,
    /// `true` for `slice`, `false` for `meet`.
    pub slice: bool,
}

impl Default for PreserveAspectRatio {
    fn default() -> Self {
        Self { align: PreserveAlign::XMidYMid, slice: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreserveAlign {
    None,
    XMinYMin,
    XMidYMin,
    XMaxYMin,
    XMinYMid,
    XMidYMid,
    XMaxYMid,
    XMinYMax,
    XMidYMax,
    XMaxYMax,
}

impl PreserveAlign {
    /// Horizontal alignment factor 0 (min), 0.5 (mid), 1 (max).
    pub fn fx(self) -> f32 {
        match self {
            Self::None | Self::XMinYMin | Self::XMinYMid | Self::XMinYMax => 0.0,
            Self::XMidYMin | Self::XMidYMid | Self::XMidYMax => 0.5,
            Self::XMaxYMin | Self::XMaxYMid | Self::XMaxYMax => 1.0,
        }
    }

    /// Vertical alignment factor 0 (min), 0.5 (mid), 1 (max).
    pub fn fy(self) -> f32 {
        match self {
            Self::None | Self::XMinYMin | Self::XMidYMin | Self::XMaxYMin => 0.0,
            Self::XMinYMid | Self::XMidYMid | Self::XMaxYMid => 0.5,
            Self::XMinYMax | Self::XMidYMax | Self::XMaxYMax => 1.0,
        }
    }

    /// Index used by the runtime (`SvgPreserveAlign` enum).
    pub fn index(self) -> u8 {
        match self {
            Self::None => 0,
            Self::XMinYMin => 1,
            Self::XMidYMin => 2,
            Self::XMaxYMin => 3,
            Self::XMinYMid => 4,
            Self::XMidYMid => 5,
            Self::XMaxYMid => 6,
            Self::XMinYMax => 7,
            Self::XMidYMax => 8,
            Self::XMaxYMax => 9,
        }
    }
}

/// `transform-box` reference box (SVG2). `border-box`/`content-box`/
/// `padding-box` on SVG elements without a CSS layout box fall back to
/// `fill-box`, so only these two values survive lowering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SvgTransformBox {
    #[default]
    ViewBox,
    FillBox,
}

/// One CSS `animation` configuration attached to an SVG element (Phase 2).
/// Timing fields mirror the shared animation engine (`CssAnimation` in the
/// runtime); the referenced `@keyframes` live in the window registry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgAnimConfig {
    pub name: String,
    pub duration: f32,
    pub delay: f32,
    /// `< 0` means infinite.
    pub iterations: f32,
    /// `linear` | `ease-in` | `ease-out` | `ease-in-out`.
    pub easing: String,
    /// `normal` | `reverse` | `alternate` | `alternate-reverse`.
    pub direction: String,
    /// `none` | `forwards` | `backwards` | `both`.
    pub fill_mode: String,
    pub running: bool,
}

impl Default for SvgAnimConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            duration: 0.0,
            delay: 0.0,
            iterations: 1.0,
            easing: "linear".into(),
            direction: "normal".into(),
            fill_mode: "none".into(),
            running: true,
        }
    }
}

/// Resolved `:hover`/`:active` presentation overrides for one SVG element.
/// Only the Phase-2 animatable properties are kept; transition blending at
/// runtime lerps from the element's static computed values to these targets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SvgStateStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<SvgPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<SvgPaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_opacity: Option<f32>,
    /// The element's own `opacity` factor (not cumulative).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// Raw CSS `transform` value; percentages resolve against the chain
    /// entry's reference-box size at sample time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_css: Option<String>,
}

impl SvgStateStyle {
    pub fn is_empty(&self) -> bool {
        self.fill.is_none()
            && self.stroke.is_none()
            && self.fill_opacity.is_none()
            && self.stroke_opacity.is_none()
            && self.opacity.is_none()
            && self.transform_css.is_none()
    }
}

/// Per-element CSS animation/transition metadata (Phase 2), indexed by the
/// pre-order element enumeration in [`SvgScene::elements`]. Static scenes
/// carry one entry per element with empty animation lists.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SvgElementAnim {
    pub tag: String,
    pub line: usize,
    #[serde(default)]
    pub animations: Vec<SvgAnimConfig>,
    #[serde(default)]
    pub transition_duration: f32,
    #[serde(default)]
    pub transition_easing: String,
    #[serde(default)]
    pub hover: SvgStateStyle,
    #[serde(default)]
    pub active: SvgStateStyle,
}

/// One ancestor instance on a shape's element chain (root → leaf). The
/// runtime recomposes the animated cumulative matrix from these entries:
/// `cum = cum × own_matrix × entry_matrix` per entry, with `own_matrix`
/// replaced by the sampled (origin-wrapped) transform while an animation or
/// transition applies. `entry_matrix` carries the extra establishing matrix
/// of `<use>` (x/y translate), nested `<svg>` (translate × viewBox fit), and
/// `<symbol>` instantiation (viewBox fit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgChainEntry {
    /// Index into [`SvgScene::elements`].
    pub element: u32,
    /// Static own `transform` with the `transform-origin` wrap folded in.
    pub own_matrix: [f32; 6],
    /// Static own `transform` without the origin wrap (transition start).
    #[serde(default)]
    pub plain_matrix: [f32; 6],
    /// The raw static `transform` CSS (empty = none); transition start value
    /// for op-list interpolation.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transform_css: String,
    #[serde(default)]
    pub entry_matrix: [f32; 6],
    /// Resolved `transform-origin` point in this element's local (parent)
    /// user space.
    pub origin: [f32; 2],
    /// Reference-box size for `%` lengths inside animated transforms.
    pub ref_size: [f32; 2],
    /// The element's own `opacity` presentation factor (default 1).
    pub static_opacity: f32,
    /// Whether this element carries its own `fill` declaration (attribute,
    /// CSS, or inline style) — blocks inherited paint animations below it.
    #[serde(default)]
    pub has_fill: bool,
    #[serde(default)]
    pub has_stroke: bool,
    #[serde(default)]
    pub has_fill_opacity: bool,
    #[serde(default)]
    pub has_stroke_opacity: bool,
    /// True for the root `<svg>` entry: its `transform`/`opacity` animations
    /// ride the normal `MorphNode` pipeline, never the scene sampler.
    #[serde(default)]
    pub is_root: bool,
}

impl SvgChainEntry {
    fn identity_matrix() -> [f32; 6] {
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    }
}

impl Default for SvgChainEntry {
    fn default() -> Self {
        Self {
            element: 0,
            own_matrix: Self::identity_matrix(),
            plain_matrix: Self::identity_matrix(),
            transform_css: String::new(),
            entry_matrix: Self::identity_matrix(),
            origin: [0.0, 0.0],
            ref_size: [0.0, 0.0],
            static_opacity: 1.0,
            has_fill: false,
            has_stroke: false,
            has_fill_opacity: false,
            has_stroke_opacity: false,
            is_root: false,
        }
    }
}

/// One painted leaf: a normalized path plus resolved presentation state.
/// Groups, `<use>`, transforms, and style inheritance are already expanded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgShape {
    pub path: Vec<PathCmd>,
    pub fill: SvgPaint,
    pub fill_opacity: f32,
    pub fill_rule: FillRule,
    pub stroke: SvgPaint,
    pub stroke_opacity: f32,
    pub stroke_width: f32,
    pub opacity: f32,
    #[serde(default)]
    pub stroke_linecap: LineCap,
    #[serde(default)]
    pub stroke_linejoin: LineJoin,
    #[serde(default = "default_miter_limit")]
    pub stroke_miterlimit: f32,
    #[serde(default)]
    pub stroke_dasharray: Vec<f32>,
    #[serde(default)]
    pub stroke_dashoffset: f32,
    /// Resolved clip-path indices from [`SvgScene::clips`] (intersected).
    #[serde(default)]
    pub clips: Vec<u32>,
    /// Resolved mask indices from [`SvgScene::masks`] (multiplied).
    #[serde(default)]
    pub masks: Vec<u32>,
    /// When set this shape is a `<text>` element whose glyph outlines are
    /// expanded into `path` at runtime before rasterization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<SvgText>,
    /// Element chain (root `<svg>` → leaf element) that produced this shape,
    /// used by the Phase-2 CSS animation sampler to recompose animated
    /// transforms/paints. Empty for unanimated pattern/mask/clip sub-shapes
    /// and scenes lowered without CSS context tracking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<SvgChainEntry>,
}

impl SvgShape {
    /// Baseline shape with Phase-0 stroke defaults; useful in tests/builders.
    pub fn new(path: Vec<PathCmd>, fill: SvgPaint) -> Self {
        Self {
            path,
            fill,
            fill_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            stroke: SvgPaint::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            opacity: 1.0,
            stroke_linecap: LineCap::Butt,
            stroke_linejoin: LineJoin::Miter,
            stroke_miterlimit: 4.0,
            stroke_dasharray: Vec::new(),
            stroke_dashoffset: 0.0,
            clips: Vec::new(),
            masks: Vec::new(),
            text: None,
            chain: Vec::new(),
        }
    }
}

/// A resolved `<mask>`: content shapes in final scene coordinates plus the
/// mask region rectangle (also final scene coordinates). Rendering uses the
/// luminance (default) or alpha channel of the content, multiplied by region
/// coverage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgMask {
    /// `true` for `mask-type: luminance` (default), `false` for `alpha`.
    pub luminance: bool,
    pub region: Vec<PathCmd>,
    pub shapes: Vec<SvgShape>,
}

/// One geometry leaf inside a resolved clip path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgClipShape {
    pub path: Vec<PathCmd>,
    #[serde(default)]
    pub even_odd: bool,
}

/// Canonical scene consumed by the runtime `SvgNode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgScene {
    /// `[x, y, width, height]`; `None` means user units map 1:1 to px.
    pub view_box: Option<[f32; 4]>,
    /// Root `width` attribute in user units, when it is an absolute length.
    /// `None` for percentage/auto roots (inline JSX sizing rides the node
    /// style instead).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    /// Root `height` attribute in user units (see [`SvgScene::width`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// True when this scene is an SVG-as-image document (`<img src="…svg">`):
    /// sealed from the host page — no inherited `currentColor`, no element
    /// CSS animation, no interaction. Set by the file frontend's image
    /// context entry point, never by inline `<svg>`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub image_context: bool,
    pub preserve_aspect_ratio: PreserveAspectRatio,
    pub shapes: Vec<SvgShape>,
    /// Gradient paint servers referenced by shapes.
    #[serde(default)]
    pub gradients: Vec<SvgGradient>,
    /// Clip paths resolved to final scene coordinates; each entry is the
    /// union of its child geometries, intersected with the shape's clips.
    #[serde(default)]
    pub clips: Vec<Vec<SvgClipShape>>,
    /// Resolved masks referenced by shapes.
    #[serde(default)]
    pub masks: Vec<SvgMask>,
    /// Resolved patterns referenced by shapes.
    #[serde(default)]
    pub patterns: Vec<SvgPattern>,
    /// Resolved raster image assets referenced by shapes.
    #[serde(default)]
    pub images: Vec<SvgImage>,
    /// Per-element CSS animation metadata in pre-order document order
    /// (root first). Empty when the scene was lowered without CSS context.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<SvgElementAnim>,
    /// Capability names used by this scene (`path`, `arc`, `stroke`, `use`,
    /// `gradient`, `clip`, `mask`, `pattern`, `text`, `image`, `nested`).
    /// Codegen maps each to a `MORPH_FEATURE_SVG_*` define.
    #[serde(default)]
    pub features: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SvgScene {
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }

    /// Intrinsic size `[width, height]` in user units for replaced-element
    /// sizing: root `width`/`height` attributes win, a single dimension
    /// derives from the viewBox ratio, and a bare viewBox supplies both
    /// dimensions. `None` when the document declares no size at all.
    pub fn intrinsic_size(&self) -> Option<[f32; 2]> {
        let w = self.width.filter(|v| *v > 0.0);
        let h = self.height.filter(|v| *v > 0.0);
        let vb = self.view_box.filter(|vb| vb[2] > 0.0 && vb[3] > 0.0);
        match (w, h) {
            (Some(w), Some(h)) => Some([w, h]),
            (Some(w), None) => Some([w, vb.map_or(150.0, |vb| w * vb[3] / vb[2])]),
            (None, Some(h)) => Some([vb.map_or(300.0, |vb| h * vb[2] / vb[3]), h]),
            (None, None) => vb.map(|vb| [vb[2], vb[3]]),
        }
    }
}

/// Input element tree produced by frontends (JSX walker, XML parser).
#[derive(Debug, Clone, Default)]
pub struct SvgElement {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Self>,
    pub line: usize,
    /// Raw character data directly inside this element (used by `<text>`).
    pub text: String,
    /// Cascade-resolved CSS declarations for this element (weakest first),
    /// injected by the JSX builder from matching stylesheet rules, Tailwind,
    /// and inline `style` (in that priority order). Merged over the
    /// presentation attributes by the scene builder.
    pub css: Vec<(String, String)>,
    /// Winning `:hover` declarations (relevant presentation props only).
    pub hover_css: Vec<(String, String)>,
    /// Winning `:active` declarations (relevant presentation props only).
    pub active_css: Vec<(String, String)>,
    /// Parsed `animation` configurations from the merged declarations.
    pub animations: Vec<SvgAnimConfig>,
    /// Parsed `transition` duration/easing (0 = none).
    pub transition_duration: f32,
    pub transition_easing: String,
}

impl SvgElement {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Hard build diagnostic: unsupported element/attribute or invalid value.
/// Carries the element name and source line for `morph check` / build errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgDiagnostic {
    pub line: usize,
    pub element: String,
    pub message: String,
}

impl std::fmt::Display for SvgDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.element.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "<{}>: {}", self.element, self.message)
        }
    }
}

/// Result of lowering an input tree to a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSvg {
    pub scene: SvgScene,
    pub diagnostics: Vec<SvgDiagnostic>,
}

impl ParsedSvg {
    pub fn into_result(self) -> Result<SvgScene, Vec<SvgDiagnostic>> {
        if self.diagnostics.is_empty() {
            Ok(self.scene)
        } else {
            Err(self.diagnostics)
        }
    }
}
