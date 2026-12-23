//! SVG engine frontend and canonical scene IR for Morph.
//!
//! Two frontends share one brain:
//! - inline `<svg>` JSX lowers to `SvgElement` in `morph-ir`;
//! - `.svg` files parse to `SvgElement` through [`xml::parse_svg_str`].
//!
//! Both feed [`build::build_scene`], producing the canonical [`scene::SvgScene`]
//! that codegen emits and the runtime `SvgNode` consumes.

pub mod build;
pub mod paint;
pub mod path;
pub mod scene;
pub mod xml;

pub use build::{build_scene, parse_length, parse_length_basis};
pub use scene::{
    FillRule, LengthAdjust, LineCap, LineJoin, Matrix, ParsedSvg, PathCmd, PreserveAlign,
    PreserveAspectRatio, SvgAnimConfig, SvgChainEntry, SvgClipShape, SvgDiagnostic, SvgElement,
    SvgElementAnim, SvgGradient, SvgGradientKind, SvgGradientStop, SvgImage, SvgMask, SvgPaint,
    SvgPattern, SvgScene, SvgShape, SvgSpread, SvgStateStyle, SvgText, SvgTransformBox, TextAnchor,
};
pub use xml::{parse_svg_str, parse_svg_str_as_image};
