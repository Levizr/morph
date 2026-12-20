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

/// Paint servers supported in Phase 0.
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
}

impl SvgPaint {
    pub fn color(c: Rgba) -> Self {
        Self::Color { r: c[0], g: c[1], b: c[2], a: c[3] }
    }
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
}

/// Canonical scene consumed by the runtime `SvgNode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvgScene {
    /// `[x, y, width, height]`; `None` means user units map 1:1 to px.
    pub view_box: Option<[f32; 4]>,
    pub preserve_aspect_ratio: PreserveAspectRatio,
    pub shapes: Vec<SvgShape>,
    /// Capability names used by this scene (`path`, `arc`, `stroke`, `use`).
    /// Codegen maps each to a `MORPH_FEATURE_SVG_*` define.
    #[serde(default)]
    pub features: Vec<String>,
}

impl SvgScene {
    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }
}

/// Input element tree produced by frontends (JSX walker, XML parser).
#[derive(Debug, Clone, Default)]
pub struct SvgElement {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Self>,
    pub line: usize,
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
