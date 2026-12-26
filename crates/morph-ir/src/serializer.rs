//! IR → JSON serializer for the dev socket.
//!
//! Mirrors `morph/ir/serializer.py` (`IRSerializer`): windows, keyframes,
//! recursive nodes and full style dicts, using the exact key names the C++
//! dev runtime (`runtime/cpp/dev/ir_deserializer.h`) parses. Optional node
//! fields are only emitted when set, matching Python's `to_dict`.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::gradient::{
    CenterCoord, GradientAxis, GradientKind, GradientPosition, IRGradient, RadialShape, RadialSize,
};
use crate::style::Length;
use crate::transforms::{LengthComp, LengthUnit, TransformOp};
use crate::{IRAnimation, IRKeyframe, IRNode, IRStyle, IRWindow};

/// Serializes IR trees to JSON for the dev socket.
pub struct IRSerializer;

impl IRSerializer {
    /// Build the root payload. `logic_so_path` is attached when the logic
    /// library has been compiled, so the dev runtime can dlopen it.
    pub fn to_dict(windows: &[IRWindow], logic_so_path: Option<&str>) -> Value {
        let mut root = Map::new();
        root.insert("type".to_string(), Value::String("app".to_string()));
        root.insert(
            "windows".to_string(),
            Value::Array(windows.iter().map(Self::window).collect()),
        );
        if let Some(path) = logic_so_path {
            root.insert("logic_so_path".to_string(), Value::String(path.to_string()));
        }
        Value::Object(root)
    }

    /// Serialize the root payload to a JSON string.
    pub fn to_json(
        windows: &[IRWindow],
        logic_so_path: Option<&str>,
    ) -> Result<String, serde_json::Error> {
        serde_json::to_string(&Self::to_dict(windows, logic_so_path))
    }

    fn window(w: &IRWindow) -> Value {
        let mut out = Map::new();
        out.insert("id".to_string(), Value::String(w.window_id.clone()));
        out.insert("title".to_string(), Value::String(w.title.clone()));
        out.insert("width".to_string(), Value::from(w.width));
        out.insert("height".to_string(), Value::from(w.height));
        out.insert("visible".to_string(), Value::from(w.visible));
        out.insert("renderer".to_string(), Value::String(w.renderer.clone()));
        out.insert("nodes".to_string(), Value::Array(w.nodes.iter().map(Self::node).collect()));
        out.insert("startup_logs".to_string(), strings(&w.startup_logs));
        out.insert("premain_functions".to_string(), strings(&w.premain_functions));
        out.insert("extra_headers".to_string(), strings(&w.extra_headers));
        out.insert(
            "state_vars".to_string(),
            Value::Array(w.state_vars.iter().map(string_map).collect()),
        );
        out.insert(
            "effect_decls".to_string(),
            Value::Array(w.effect_decls.iter().map(string_map).collect()),
        );
        out.insert(
            "shared_vars".to_string(),
            Value::Array(w.shared_vars.iter().map(string_map).collect()),
        );
        out.insert(
            "event_decls".to_string(),
            Value::Array(w.event_decls.iter().map(string_map).collect()),
        );
        out.insert(
            "channel_subs".to_string(),
            Value::Array(w.channel_subs.iter().map(string_map).collect()),
        );
        out.insert(
            "mid_assignments".to_string(),
            Value::Array(w.mid_assignments.iter().map(string_map).collect()),
        );
        out.insert(
            "module_bindings".to_string(),
            Value::Array(w.module_bindings.iter().map(string_map).collect()),
        );
        out.insert(
            "cpp_imports".to_string(),
            Value::Array(w.cpp_imports.iter().map(string_map).collect()),
        );
        out.insert("keyframes".to_string(), Self::keyframes_dict(&w.keyframes));
        if let Some(v) = w.min_width {
            out.insert("min_width".to_string(), Value::from(v));
        }
        if let Some(v) = w.max_width {
            out.insert("max_width".to_string(), Value::from(v));
        }
        if let Some(v) = w.min_height {
            out.insert("min_height".to_string(), Value::from(v));
        }
        if let Some(v) = w.max_height {
            out.insert("max_height".to_string(), Value::from(v));
        }
        Value::Object(out)
    }

    fn keyframes_dict(keyframes: &HashMap<String, Vec<IRKeyframe>>) -> Value {
        let mut names: Vec<&String> = keyframes.keys().collect();
        names.sort();
        let mut out = Map::new();
        for name in names {
            let frames = keyframes.get(name).map_or(&[] as &[IRKeyframe], Vec::as_slice);
            out.insert(name.clone(), Value::Array(frames.iter().map(Self::keyframe).collect()));
        }
        Value::Object(out)
    }

    fn keyframe(kf: &IRKeyframe) -> Value {
        let mut out = Map::new();
        out.insert("offset".to_string(), num(kf.offset));
        out.insert("style".to_string(), Self::keyframe_style(kf));
        out.insert("raw".to_string(), string_map(&kf.raw));
        Value::Object(out)
    }

    /// Partial style dict — only fields the keyframe explicitly declares.
    ///
    /// Mirrors `_keyframe_style_dict`: presence in the JSON always means
    /// "declared", so default-compare heuristics never drop a legitimate
    /// declaration like `opacity: 1`.
    fn keyframe_style(kf: &IRKeyframe) -> Value {
        let full = Self::style(&kf.style);
        let keep: HashSet<&str> = if kf.declared.is_empty() {
            fallback_declared(&kf.style)
        } else {
            kf.declared.iter().map(String::as_str).collect()
        };
        match full {
            Value::Object(map) => {
                Value::Object(map.into_iter().filter(|(k, _)| keep.contains(k.as_str())).collect())
            }
            other => other,
        }
    }

    fn animations(anims: &[IRAnimation]) -> Value {
        Value::Array(
            anims
                .iter()
                .map(|a| {
                    let mut out = Map::new();
                    out.insert("name".to_string(), Value::String(a.name.clone()));
                    out.insert("duration".to_string(), num(a.duration));
                    out.insert("easing".to_string(), Value::String(a.easing.clone()));
                    out.insert("delay".to_string(), num(a.delay));
                    out.insert("iterations".to_string(), num(a.iterations));
                    out.insert("direction".to_string(), Value::String(a.direction.clone()));
                    out.insert("fill_mode".to_string(), Value::String(a.fill_mode.clone()));
                    out.insert("play_state".to_string(), Value::String(a.play_state.clone()));
                    Value::Object(out)
                })
                .collect(),
        )
    }

    fn style(s: &IRStyle) -> Value {
        let mut out = Map::new();
        out.insert("bg_color".to_string(), floats(&s.bg_color));
        out.insert(
            "bg_gradient".to_string(),
            s.bg_gradient.as_ref().map_or(Value::Null, Self::gradient),
        );
        out.insert("bg_gradient_set".to_string(), Value::from(s.bg_gradient.is_some()));
        out.insert(
            "accent_color".to_string(),
            s.accent_color.map_or(Value::Null, |c| floats(&c)),
        );
        out.insert("color".to_string(), floats(&s.color));
        out.insert("width".to_string(), opt_length(s.width));
        out.insert("min_width".to_string(), opt_length(s.min_width));
        out.insert("max_width".to_string(), opt_length(s.max_width));
        out.insert("height".to_string(), opt_length(s.height));
        out.insert("min_height".to_string(), opt_length(s.min_height));
        out.insert("max_height".to_string(), opt_length(s.max_height));
        out.insert(
            "aspect_ratio".to_string(),
            s.aspect_ratio.as_ref().map_or(Value::Null, |v| Value::String(v.clone())),
        );
        out.insert("white_space".to_string(), Value::String(s.white_space.clone()));
        out.insert("margin".to_string(), lengths(&s.margin));
        out.insert(
            "margin_auto".to_string(),
            Value::Array(s.margin_auto.iter().map(|b| Value::from(*b)).collect()),
        );
        out.insert("padding".to_string(), lengths(&s.padding));
        out.insert("border_radius".to_string(), length(s.border_radius));
        out.insert("border_top_left_radius".to_string(), opt_length(s.border_top_left_radius));
        out.insert("border_top_right_radius".to_string(), opt_length(s.border_top_right_radius));
        out.insert(
            "border_bottom_right_radius".to_string(),
            opt_length(s.border_bottom_right_radius),
        );
        out.insert(
            "border_bottom_left_radius".to_string(),
            opt_length(s.border_bottom_left_radius),
        );
        out.insert("font_size".to_string(), length(s.font_size));
        out.insert("font_weight".to_string(), Value::String(s.font_weight.clone()));
        out.insert("text_align".to_string(), Value::String(s.text_align.clone()));
        out.insert("display".to_string(), Value::String(s.display.clone()));
        out.insert("flex_dir".to_string(), Value::String(s.flex_dir.clone()));
        out.insert("flex_grow".to_string(), num(s.flex_grow));
        out.insert("flex_shrink".to_string(), num(s.flex_shrink));
        out.insert("flex_basis".to_string(), Value::String(s.flex_basis.clone()));
        out.insert("gap".to_string(), length(s.gap));
        out.insert("overflow-x".to_string(), Value::String(s.overflow_x.clone()));
        out.insert("overflow-y".to_string(), Value::String(s.overflow_y.clone()));
        out.insert("position".to_string(), Value::String(s.position.clone()));
        out.insert("left".to_string(), opt_length(s.left));
        out.insert("right".to_string(), opt_length(s.right));
        out.insert("top".to_string(), opt_length(s.top));
        out.insert("bottom".to_string(), opt_length(s.bottom));
        out.insert("justify_content".to_string(), Value::String(s.justify_content.clone()));
        out.insert("align_items".to_string(), Value::String(s.align_items.clone()));
        out.insert("align_self".to_string(), Value::String(s.align_self.clone()));
        out.insert("flex_wrap".to_string(), Value::String(s.flex_wrap.clone()));
        out.insert("cursor".to_string(), Value::String(s.cursor.clone()));
        out.insert("scroll_behavior_smooth".to_string(), Value::from(s.scroll_behavior_smooth));
        out.insert("list_style_type".to_string(), Value::String(s.list_style_type.clone()));
        out.insert("list_style_position".to_string(), Value::String(s.list_style_position.clone()));
        out.insert("scrollbar_width".to_string(), num(s.scrollbar_width));
        out.insert("scrollbar_track_color".to_string(), floats(&s.scrollbar_track_color));
        out.insert("scrollbar_thumb_color".to_string(), floats(&s.scrollbar_thumb_color));
        out.insert("scrollbar_border_radius".to_string(), num(s.scrollbar_border_radius));
        out.insert("border_width".to_string(), length(s.border_width));
        out.insert("border_color".to_string(), floats(&s.border_color));
        out.insert("border_style".to_string(), Value::String(s.border_style.clone()));
        out.insert("border_top_width".to_string(), opt_length(s.border_top_width));
        out.insert("border_right_width".to_string(), opt_length(s.border_right_width));
        out.insert("border_bottom_width".to_string(), opt_length(s.border_bottom_width));
        out.insert("border_left_width".to_string(), opt_length(s.border_left_width));
        let opt_floats = |v: Option<[f32; 4]>| v.map_or(Value::Null, |c| floats(&c));
        out.insert("border_top_color".to_string(), opt_floats(s.border_top_color));
        out.insert("border_right_color".to_string(), opt_floats(s.border_right_color));
        out.insert("border_bottom_color".to_string(), opt_floats(s.border_bottom_color));
        out.insert("border_left_color".to_string(), opt_floats(s.border_left_color));
        let opt_string = |v: &Option<String>| v.clone().map_or(Value::Null, Value::String);
        out.insert("border_top_style".to_string(), opt_string(&s.border_top_style));
        out.insert("border_right_style".to_string(), opt_string(&s.border_right_style));
        out.insert("border_bottom_style".to_string(), opt_string(&s.border_bottom_style));
        out.insert("border_left_style".to_string(), opt_string(&s.border_left_style));
        out.insert("border_image".to_string(), opt_string(&s.border_image));
        out.insert("border_image_slice".to_string(), opt_num(s.border_image_slice));
        out.insert(
            "border_gradient".to_string(),
            s.border_gradient.as_ref().map_or(Value::Null, Self::gradient),
        );
        out.insert("border_gradient_set".to_string(), Value::from(s.border_gradient.is_some()));
        out.insert(
            "grid_template_columns".to_string(),
            s.grid_template_columns
                .as_ref()
                .map_or(Value::Null, |l| Value::String(crate::grid::track_list_to_css(l))),
        );
        out.insert(
            "grid_template_rows".to_string(),
            s.grid_template_rows
                .as_ref()
                .map_or(Value::Null, |l| Value::String(crate::grid::track_list_to_css(l))),
        );
        out.insert(
            "grid_auto_columns".to_string(),
            s.grid_auto_columns
                .as_ref()
                .map_or(Value::Null, |l| Value::String(crate::grid::track_list_to_css(l))),
        );
        out.insert(
            "grid_auto_rows".to_string(),
            s.grid_auto_rows
                .as_ref()
                .map_or(Value::Null, |l| Value::String(crate::grid::track_list_to_css(l))),
        );
        out.insert(
            "grid_auto_flow".to_string(),
            Value::String(
                match s.grid_auto_flow {
                    crate::grid::GridAutoFlow::Row => "row",
                    crate::grid::GridAutoFlow::Column => "column",
                    crate::grid::GridAutoFlow::RowDense => "row dense",
                    crate::grid::GridAutoFlow::ColumnDense => "column dense",
                }
                .to_string(),
            ),
        );
        out.insert(
            "grid_template_areas".to_string(),
            s.grid_template_areas.as_ref().map_or(Value::Null, |a| {
                Value::String(crate::grid::grid_areas_to_css(a, s.grid_area_cols, s.grid_area_rows))
            }),
        );
        out.insert(
            "grid_column".to_string(),
            Value::String(format!(
                "{} / {}",
                crate::grid::grid_line_to_css(&s.grid_col_start),
                crate::grid::grid_line_to_css(&s.grid_col_end)
            )),
        );
        out.insert(
            "grid_row".to_string(),
            Value::String(format!(
                "{} / {}",
                crate::grid::grid_line_to_css(&s.grid_row_start),
                crate::grid::grid_line_to_css(&s.grid_row_end)
            )),
        );
        out.insert(
            "grid_area".to_string(),
            s.grid_area.as_ref().map_or(Value::Null, |a| Value::String(a.clone())),
        );
        out.insert("align_content".to_string(), Value::String(s.align_content.clone()));
        out.insert("justify_items".to_string(), Value::String(s.justify_items.clone()));
        out.insert("justify_self".to_string(), Value::String(s.justify_self.clone()));
        out.insert("row_gap".to_string(), s.row_gap.map_or(Value::Null, length));
        out.insert("column_gap".to_string(), s.column_gap.map_or(Value::Null, length));
        out.insert(
            "box_shadows".to_string(),
            s.box_shadows.as_ref().map_or(Value::Null, |list| {
                Value::Array(
                    list.iter()
                        .map(|sh| {
                            let mut m = Map::new();
                            m.insert("offset_x".to_string(), length(sh.offset_x));
                            m.insert("offset_y".to_string(), length(sh.offset_y));
                            m.insert("blur".to_string(), length(sh.blur));
                            m.insert("spread".to_string(), length(sh.spread));
                            m.insert("color".to_string(), floats(&sh.color));
                            m.insert("inset".to_string(), Value::from(sh.inset));
                            Value::Object(m)
                        })
                        .collect(),
                )
            }),
        );
        out.insert("box_shadow_set".to_string(), Value::from(s.box_shadows.is_some()));
        out.insert("outline_width".to_string(), opt_length(s.outline_width));
        out.insert(
            "outline_color".to_string(),
            s.outline_color.map_or(Value::Null, |c| floats(&c)),
        );
        out.insert("outline_color_current".to_string(), Value::from(s.outline_color_current));
        out.insert("outline_style".to_string(), opt_string(&s.outline_style));
        out.insert("outline_offset".to_string(), opt_length(s.outline_offset));
        out.insert("letter_spacing".to_string(), opt_length(s.letter_spacing));
        out.insert(
            "text_shadows".to_string(),
            s.text_shadows.as_ref().map_or(Value::Null, |list| {
                Value::Array(
                    list.iter()
                        .map(|sh| {
                            let mut m = Map::new();
                            m.insert("offset_x".to_string(), length(sh.offset_x));
                            m.insert("offset_y".to_string(), length(sh.offset_y));
                            m.insert("blur".to_string(), length(sh.blur));
                            m.insert(
                                "color".to_string(),
                                sh.color.map_or(Value::Null, |c| floats(&c)),
                            );
                            Value::Object(m)
                        })
                        .collect(),
                )
            }),
        );
        out.insert("text_shadow_set".to_string(), Value::from(s.text_shadows.is_some()));
        out.insert("box_sizing".to_string(), Value::String(s.box_sizing.clone()));
        out.insert("z_index".to_string(), s.z_index.map_or(Value::Null, Value::from));
        out.insert("opacity".to_string(), num(s.opacity));
        out.insert(
            "transform_ops".to_string(),
            match s.transform_ops.as_deref().unwrap_or(&[]) {
                [] => Value::Null,
                ops => Value::Array(ops.iter().map(Self::transform_op).collect()),
            },
        );
        out.insert(
            "transform_matrix".to_string(),
            s.transform_matrix.map_or(Value::Null, |m| floats(&m)),
        );
        out.insert(
            "transform_raw".to_string(),
            s.transform_raw.clone().map_or(Value::Null, Value::String),
        );
        out.insert(
            "transform_origin".to_string(),
            s.transform_origin_resolved
                .map_or(Value::Null, |(x, y)| Value::Array(vec![num(x), num(y)])),
        );
        out.insert(
            "transform_origin_raw".to_string(),
            s.transform_origin.map_or(Value::Null, |((x, x_pct), (y, y_pct))| {
                Value::Array(vec![
                    Value::Array(vec![num(x), Value::from(x_pct)]),
                    Value::Array(vec![num(y), Value::from(y_pct)]),
                ])
            }),
        );
        Value::Object(out)
    }

    /// Serialize a background gradient for the dev socket.
    fn gradient(g: &IRGradient) -> Value {
        let mut out = Map::new();
        out.insert(
            "kind".to_string(),
            num(match g.kind {
                GradientKind::Linear => 0.0,
                GradientKind::Radial => 1.0,
                GradientKind::Conic => 2.0,
            }),
        );
        out.insert("repeating".to_string(), Value::from(g.repeating));
        match g.axis {
            GradientAxis::Bottom => {
                out.insert("angle".to_string(), num(180.0));
            }
            GradientAxis::Angle(d) => {
                out.insert("angle".to_string(), num(d));
            }
            GradientAxis::Corner(x, y) => {
                out.insert("angle".to_string(), Value::Null);
                out.insert("corner".to_string(), Value::Array(vec![num(x), num(y)]));
            }
        }
        // Center and radial geometry are only meaningful for radial/conic,
        // but always emitted so the dev runtime mirrors the production
        // codegen exactly (kind/center/shape/size/from).
        let coord = |c: CenterCoord| match c {
            CenterCoord::Center => {
                Value::Array(vec![num(50.0), Value::String("percent".to_string())])
            }
            CenterCoord::Percent(p) => {
                Value::Array(vec![num(p), Value::String("percent".to_string())])
            }
            CenterCoord::Px(v) => Value::Array(vec![num(v), Value::String("px".to_string())]),
        };
        out.insert("center".to_string(), Value::Array(vec![coord(g.center.0), coord(g.center.1)]));
        out.insert(
            "radial_shape".to_string(),
            num(match g.radial_shape {
                RadialShape::Circle => 0.0,
                RadialShape::Ellipse => 1.0,
            }),
        );
        let radial_pos = |p: GradientPosition| match p {
            GradientPosition::Percent(v) => {
                Value::Array(vec![num(v), Value::String("percent".to_string())])
            }
            GradientPosition::Px(v) => Value::Array(vec![num(v), Value::String("px".to_string())]),
        };
        match g.radial_size {
            RadialSize::ClosestSide => {
                out.insert("radial_size".to_string(), num(0.0));
            }
            RadialSize::ClosestCorner => {
                out.insert("radial_size".to_string(), num(1.0));
            }
            RadialSize::FarthestSide => {
                out.insert("radial_size".to_string(), num(2.0));
            }
            RadialSize::FarthestCorner => {
                out.insert("radial_size".to_string(), num(3.0));
            }
            RadialSize::Explicit { x, y } => {
                out.insert("radial_size".to_string(), num(4.0));
                out.insert("radial_x".to_string(), radial_pos(x));
                out.insert("radial_y".to_string(), y.map_or(Value::Null, radial_pos));
            }
        }
        out.insert("conic_from".to_string(), num(g.conic_from));
        out.insert(
            "stops".to_string(),
            Value::Array(
                g.stops
                    .iter()
                    .map(|s| {
                        let mut m = Map::new();
                        m.insert("color".to_string(), floats(&s.color));
                        m.insert(
                            "position".to_string(),
                            s.position.map_or(Value::Null, |p| match p {
                                GradientPosition::Percent(v) => {
                                    Value::Array(vec![Value::String("percent".to_string()), num(v)])
                                }
                                GradientPosition::Px(v) => {
                                    Value::Array(vec![Value::String("px".to_string()), num(v)])
                                }
                            }),
                        );
                        m.insert("hint".to_string(), s.hint.map_or(Value::Null, num));
                        Value::Object(m)
                    })
                    .collect(),
            ),
        );
        Value::Object(out)
    }

    /// Serialize a transform op in the same tuple shape Python emits
    /// (`("rotate", 45.0)` → `["rotate", 45.0]`).
    fn transform_op(op: &TransformOp) -> Value {
        match op {
            TransformOp::Matrix(m) => {
                Value::Array(vec![Value::String("matrix".to_string()), floats(m)])
            }
            TransformOp::Matrix3d(m) => {
                Value::Array(vec![Value::String("matrix3d".to_string()), floats(m)])
            }
            TransformOp::Perspective(v) => {
                Value::Array(vec![Value::String("perspective".to_string()), num(*v)])
            }
            TransformOp::Rotate(d) => {
                Value::Array(vec![Value::String("rotate".to_string()), num(*d)])
            }
            TransformOp::RotateX(d) => {
                Value::Array(vec![Value::String("rotatex".to_string()), num(*d)])
            }
            TransformOp::RotateY(d) => {
                Value::Array(vec![Value::String("rotatey".to_string()), num(*d)])
            }
            TransformOp::RotateZ(d) => {
                Value::Array(vec![Value::String("rotatez".to_string()), num(*d)])
            }
            TransformOp::Rotate3d(x, y, z, d) => {
                Value::Array(vec![Value::String("rotate3d".to_string()), floats(&[*x, *y, *z, *d])])
            }
            TransformOp::Translate(a, b) => Value::Array(vec![
                Value::String("translate".to_string()),
                Value::Array(vec![length_comp(*a), length_comp(*b)]),
            ]),
            TransformOp::Translate3d(a, b, c) => Value::Array(vec![
                Value::String("translate3d".to_string()),
                Value::Array(vec![length_comp(*a), length_comp(*b), length_comp(*c)]),
            ]),
            TransformOp::Scale(x, y) => Value::Array(vec![
                Value::String("scale".to_string()),
                Value::Array(vec![num(*x), num(*y)]),
            ]),
            TransformOp::Scale3d(x, y, z) => Value::Array(vec![
                Value::String("scale3d".to_string()),
                Value::Array(vec![num(*x), num(*y), num(*z)]),
            ]),
            TransformOp::Skew(x, y) => Value::Array(vec![
                Value::String("skew".to_string()),
                Value::Array(vec![num(*x), num(*y)]),
            ]),
        }
    }

    fn media_styles(n: &IRNode) -> Value {
        Value::Array(
            n.media_styles
                .iter()
                .map(|media| {
                    let mut m = Map::new();
                    m.insert("min_width".to_string(), Value::from(media.min_width));
                    m.insert(
                        "max_width".to_string(),
                        media.max_width.map_or(Value::Null, Value::from),
                    );
                    m.insert("style".to_string(), Self::style(&media.style));
                    Value::Object(m)
                })
                .collect(),
        )
    }

    fn node(n: &IRNode) -> Value {
        let mut out = Map::new();
        out.insert("id".to_string(), Value::String(n.node_id.clone()));
        out.insert("type".to_string(), Value::String(n.node_type.clone()));
        out.insert("x".to_string(), num(n.x));
        out.insert("y".to_string(), num(n.y));
        out.insert("w".to_string(), num(n.w));
        out.insert("h".to_string(), num(n.h));
        out.insert("text".to_string(), Value::String(n.text_content.clone()));
        out.insert("attrs".to_string(), string_map(&n.attrs));
        out.insert("style".to_string(), Self::style(&n.style));
        out.insert(
            "children".to_string(),
            Value::Array(n.children.iter().map(Self::node).collect()),
        );
        out.insert(
            "events".to_string(),
            Value::Array(
                n.events
                    .iter()
                    .map(|e| {
                        let mut ev = Map::new();
                        ev.insert("trigger".to_string(), Value::String(e.trigger.clone()));
                        ev.insert("action".to_string(), Value::String(e.action.clone()));
                        ev.insert("target".to_string(), Value::String(e.target.clone()));
                        Value::Object(ev)
                    })
                    .collect(),
            ),
        );
        if !n.reactive_text.is_empty() {
            out.insert("reactive_text".to_string(), Value::String(n.reactive_text.clone()));
        }
        if !n.reactive_class.is_empty() {
            out.insert("reactive_class".to_string(), Value::String(n.reactive_class.clone()));
        }
        if !n.dynamic_class_rules.is_empty() {
            out.insert(
                "dynamic_class_rules".to_string(),
                Value::Array(
                    n.dynamic_class_rules
                        .iter()
                        .map(|r| {
                            Value::Array(vec![
                                Value::Array(
                                    r.required_classes
                                        .iter()
                                        .map(|c| Value::String(c.clone()))
                                        .collect(),
                                ),
                                Value::Array(
                                    r.styles
                                        .iter()
                                        .map(|(p, v)| {
                                            Value::Array(vec![
                                                Value::String(p.clone()),
                                                Value::String(v.clone()),
                                            ])
                                        })
                                        .collect(),
                                ),
                            ])
                        })
                        .collect(),
                ),
            );
        }
        if !n.reactive_style.is_empty() {
            out.insert("reactive_style".to_string(), string_map(&n.reactive_style));
        }
        if !n.reactive_attrs.is_empty() {
            out.insert("reactive_attrs".to_string(), string_map(&n.reactive_attrs));
        }
        if !n.class_conditional_effects.is_empty() {
            out.insert(
                "class_conditional_effects".to_string(),
                Value::Array(
                    n.class_conditional_effects
                        .iter()
                        .map(|fx| {
                            Value::Array(vec![
                                Value::String(fx.condition.clone()),
                                string_map(&fx.on_styles),
                                string_map(&fx.off_styles),
                            ])
                        })
                        .collect(),
                ),
            );
        }
        if !n.condition_expr.is_empty() {
            out.insert("condition_expr".to_string(), Value::String(n.condition_expr.clone()));
            out.insert(
                "then_nodes".to_string(),
                Value::Array(n.then_nodes.iter().map(Self::node).collect()),
            );
            out.insert(
                "else_nodes".to_string(),
                Value::Array(n.else_nodes.iter().map(Self::node).collect()),
            );
        }
        if !n.list_expr.is_empty() {
            out.insert("list_expr".to_string(), Value::String(n.list_expr.clone()));
            out.insert("list_key_expr".to_string(), Value::String(n.list_key_expr.clone()));
        }
        if let Some(tmpl) = n.item_template.as_deref() {
            out.insert("item_template".to_string(), Self::node(tmpl));
        }
        if let Some(hover) = n.hover_style.as_ref() {
            out.insert("hover_style".to_string(), Self::style(hover));
        }
        if let Some(active) = n.active_style.as_ref() {
            out.insert("active_style".to_string(), Self::style(active));
        }
        if !n.media_styles.is_empty() {
            out.insert("media_styles".to_string(), Self::media_styles(n));
        }
        if n.transition_duration > 0.0 {
            out.insert("transition_duration".to_string(), num(n.transition_duration));
            out.insert("transition_easing".to_string(), Value::String(n.transition_easing.clone()));
        }
        if !n.animations.is_empty() {
            out.insert("animations".to_string(), Self::animations(&n.animations));
        }
        if !n.hover_animations.is_empty() {
            out.insert("hover_animations".to_string(), Self::animations(&n.hover_animations));
        }
        if let Some(scene) = n.svg_scene.as_deref() {
            // Canonical scene schema (morph-svg serde shape) is the dev
            // protocol contract; the deserializer mirrors these field names.
            out.insert("svg_scene".to_string(), serde_json::to_value(scene).unwrap_or(Value::Null));
        }
        Value::Object(out)
    }
}

/// Finite float as JSON, mirroring Python's `_clean_inf` (inf/NaN → null).
fn num(v: f32) -> Value {
    if v.is_finite() {
        Value::from(v)
    } else {
        Value::Null
    }
}

fn opt_num(v: Option<f32>) -> Value {
    v.map_or(Value::Null, num)
}

/// A length with units: px rides as a number (the pre-existing encoding),
/// every other unit as its CSS spelling (`"50%"`, `"1.5em"`, `"10vw"`).
fn opt_length(v: Option<Length>) -> Value {
    match v {
        None => Value::Null,
        Some(l) => length(l),
    }
}

fn length(v: Length) -> Value {
    match v {
        Length::Px(px) => num(px),
        other => Value::String(other.to_css()),
    }
}

fn lengths(values: &[Length]) -> Value {
    Value::Array(values.iter().map(|v| length(*v)).collect())
}

fn floats(values: &[f32]) -> Value {
    Value::Array(values.iter().map(|v| num(*v)).collect())
}

fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().map(|s| Value::String(s.clone())).collect())
}

fn string_map(map: &HashMap<String, String>) -> Value {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    Value::Object(
        keys.into_iter()
            .map(|k| {
                let v = map.get(k).map_or("", String::as_str);
                (k.clone(), Value::String(v.to_string()))
            })
            .collect(),
    )
}

fn length_comp(comp: LengthComp) -> Value {
    let unit = match comp.1 {
        LengthUnit::Px => "px",
        LengthUnit::Pct => "%",
    };
    Value::Array(vec![num(comp.0), Value::String(unit.to_string())])
}

/// Fallback declared-field set when a keyframe carries no explicit
/// `declared` list, mirroring Python's `_keyframe_style_dict` fallback.
// Exact equality is intentional change/dirty detection.
#[allow(clippy::float_cmp)]
fn fallback_declared(style: &IRStyle) -> HashSet<&'static str> {
    let mut keep = HashSet::new();
    if style.opacity != 1.0 {
        keep.insert("opacity");
    }
    if style.bg_color != [0.0, 0.0, 0.0, 0.0] {
        keep.insert("bg_color");
    }
    if style.color != [0.0, 0.0, 0.0, 1.0] {
        keep.insert("color");
    }
    if style.border_radius != Length::Px(0.0) {
        keep.insert("border_radius");
    }
    if style.border_top_left_radius.is_some() {
        keep.insert("border_top_left_radius");
    }
    if style.border_top_right_radius.is_some() {
        keep.insert("border_top_right_radius");
    }
    if style.border_bottom_right_radius.is_some() {
        keep.insert("border_bottom_right_radius");
    }
    if style.border_bottom_left_radius.is_some() {
        keep.insert("border_bottom_left_radius");
    }
    if style.font_size != Length::Px(16.0) {
        keep.insert("font_size");
    }
    if style.width.is_some() {
        keep.insert("width");
    }
    if style.height.is_some() {
        keep.insert("height");
    }
    if style.left.is_some() {
        keep.insert("left");
    }
    if style.top.is_some() {
        keep.insert("top");
    }
    if style.scroll_behavior_smooth {
        keep.insert("scroll_behavior_smooth");
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::IRMediaStyle;

    fn sample_window() -> IRWindow {
        let mut window = IRWindow {
            window_id: "win_0".to_string(),
            title: "Test".to_string(),
            width: 800,
            height: 600,
            visible: true,
            renderer: String::new(),
            ..Default::default()
        };
        let mut node = IRNode {
            node_id: "node_0000".to_string(),
            node_type: "div".to_string(),
            text_content: "hi".to_string(),
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            ..Default::default()
        };
        node.style.bg_color = [1.0, 0.0, 0.0, 1.0];
        node.attrs.insert("data-x".to_string(), "1".to_string());
        window.nodes.push(node);
        window
    }

    #[test]
    fn root_shape_windows_and_type() {
        let value = IRSerializer::to_dict(&[sample_window()], None);
        assert_eq!(value["type"], Value::String("app".to_string()));
        assert_eq!(value["windows"][0]["id"], Value::String("win_0".to_string()));
        assert_eq!(value["windows"][0]["title"], Value::String("Test".to_string()));
        assert!(value.get("logic_so_path").is_none());
    }

    #[test]
    fn logic_so_path_attached_at_root() {
        let value = IRSerializer::to_dict(&[sample_window()], Some("/tmp/logic.so"));
        assert_eq!(value["logic_so_path"], Value::String("/tmp/logic.so".to_string()));
    }

    #[test]
    fn node_shape_matches_dev_protocol() {
        let value = IRSerializer::to_dict(&[sample_window()], None);
        let node = &value["windows"][0]["nodes"][0];
        assert_eq!(node["id"], Value::String("node_0000".to_string()));
        assert_eq!(node["type"], Value::String("div".to_string()));
        assert_eq!(node["text"], Value::String("hi".to_string()));
        assert_eq!(node["x"], Value::from(1.0f32));
        assert_eq!(node["attrs"]["data-x"], Value::String("1".to_string()));
        assert_eq!(
            node["style"]["bg_color"],
            Value::Array(vec![
                Value::from(1.0f32),
                Value::from(0.0f32),
                Value::from(0.0f32),
                Value::from(1.0f32),
            ])
        );
        assert!(node.get("reactive_text").is_none());
        assert!(node.get("hover_style").is_none());
        assert!(node.get("animations").is_none());
    }

    #[test]
    fn svg_scene_serializes_with_canonical_shape() {
        use morph_svg::{
            FillRule, LineCap, LineJoin, PathCmd, PreserveAlign, PreserveAspectRatio, SvgGradient,
            SvgGradientKind, SvgGradientStop, SvgImage, SvgMask, SvgPaint, SvgPattern, SvgScene,
            SvgShape, SvgSpread, SvgText, TextAnchor,
        };
        let mut window = sample_window();
        let mut shape = SvgShape::new(
            vec![PathCmd::M(0.0, 0.0), PathCmd::L(10.0, 0.0), PathCmd::Z],
            SvgPaint::gradient(0),
        );
        shape.stroke = SvgPaint::color([0.0, 0.0, 0.0, 1.0]);
        shape.stroke_linecap = LineCap::Round;
        shape.stroke_linejoin = LineJoin::Bevel;
        shape.clips = vec![0];
        shape.masks = vec![0];
        shape.text = Some(SvgText {
            content: "A".to_string(),
            matrix: [1.0, 0.0, 0.0, 1.0, 2.0, 3.0],
            font_size: 12.0,
            font_weight_bold: true,
            font_family: "DejaVu Sans".to_string(),
            anchor: TextAnchor::Middle,
            text_length: Some(20.0),
            length_adjust: Default::default(),
        });
        let mut mask_shape = SvgShape::new(
            vec![PathCmd::M(0.0, 0.0)],
            SvgPaint::Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        );
        mask_shape.fill_rule = FillRule::EvenOdd;
        let scene = SvgScene {
            view_box: Some([0.0, 0.0, 24.0, 24.0]),
            width: Some(24.0),
            height: Some(24.0),
            image_context: true,
            preserve_aspect_ratio: PreserveAspectRatio {
                align: PreserveAlign::XMinYMax,
                slice: true,
            },
            shapes: vec![shape],
            gradients: vec![SvgGradient {
                kind: SvgGradientKind::Linear { x1: 0.0, y1: 0.0, x2: 1.0, y2: 0.0 },
                spread: SvgSpread::Repeat,
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                stops: vec![SvgGradientStop {
                    offset: 0.5,
                    color: SvgPaint::color([1.0, 0.0, 0.0, 1.0]),
                    opacity: 0.5,
                }],
            }],
            clips: vec![vec![morph_svg::SvgClipShape { path: vec![PathCmd::Z], even_odd: true }]],
            masks: vec![SvgMask {
                luminance: false,
                region: vec![PathCmd::M(0.0, 0.0)],
                shapes: vec![mask_shape],
            }],
            patterns: vec![SvgPattern {
                width: 4.0,
                height: 4.0,
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                shapes: vec![SvgShape::new(vec![PathCmd::Z], SvgPaint::None)],
            }],
            images: vec![SvgImage {
                href: "data:image/png;base64,AAAA".to_string(),
                width: 8.0,
                height: 8.0,
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                preserve_aspect_ratio: PreserveAspectRatio {
                    align: PreserveAlign::None,
                    slice: false,
                },
            }],
            elements: vec![],
            features: vec!["path".to_string(), "gradient".to_string()],
        };
        window.nodes[0].node_type = "svg".to_string();
        window.nodes[0].svg_scene = Some(Box::new(scene.clone()));
        let value = IRSerializer::to_dict(&[window], None);
        let svg = &value["windows"][0]["nodes"][0]["svg_scene"];
        assert_eq!(svg["view_box"], serde_json::json!([0.0, 0.0, 24.0, 24.0]));
        assert_eq!(svg["preserve_aspect_ratio"]["align"], "XMinYMax");
        assert_eq!(svg["preserve_aspect_ratio"]["slice"], true);
        assert_eq!(svg["shapes"][0]["path"][0], serde_json::json!({"m": [0.0, 0.0]}));
        assert_eq!(svg["shapes"][0]["path"][2], serde_json::json!("z"));
        assert_eq!(svg["shapes"][0]["fill"]["kind"], "gradient");
        assert_eq!(svg["shapes"][0]["clips"], serde_json::json!([0]));
        assert_eq!(svg["shapes"][0]["text"]["content"], "A");
        assert_eq!(svg["shapes"][0]["text"]["text_length"], 20.0);
        assert_eq!(svg["gradients"][0]["kind"]["kind"], "linear");
        assert_eq!(svg["gradients"][0]["kind"]["x2"], 1.0);
        assert_eq!(svg["clips"][0][0]["even_odd"], true);
        assert_eq!(svg["masks"][0]["luminance"], false);
        assert_eq!(svg["patterns"][0]["width"], 4.0);
        assert_eq!(svg["images"][0]["href"], "data:image/png;base64,AAAA");
        let round_trip: SvgScene = serde_json::from_value(svg.clone()).unwrap();
        assert_eq!(round_trip, scene);
    }

    #[test]
    fn node_without_svg_scene_omits_key() {
        let value = IRSerializer::to_dict(&[sample_window()], None);
        assert!(value["windows"][0]["nodes"][0].get("svg_scene").is_none());
    }

    #[test]
    fn responsive_styles_and_currentcolor_serialize() {
        let mut window = sample_window();
        let node = &mut window.nodes[0];
        node.style.outline_color_current = true;
        let mut variant = IRStyle::new();
        variant.outline_style = Some("solid".to_string());
        variant.outline_width = Some(Length::Px(2.0));
        variant.outline_color_current = true;
        node.media_styles.push(IRMediaStyle { min_width: 0, max_width: Some(599), style: variant });
        let value = IRSerializer::to_dict(&[window], None);
        let node = &value["windows"][0]["nodes"][0];
        assert_eq!(node["style"]["outline_color_current"], Value::from(true));
        assert_eq!(node["media_styles"][0]["min_width"], Value::from(0));
        assert_eq!(node["media_styles"][0]["max_width"], Value::from(599));
        assert_eq!(node["media_styles"][0]["style"]["outline_color_current"], Value::from(true));
    }

    #[test]
    fn unset_optionals_serialize_as_null() {
        let value = IRSerializer::to_dict(&[sample_window()], None);
        let style = &value["windows"][0]["nodes"][0]["style"];
        assert_eq!(style["width"], Value::Null);
        assert_eq!(style["z_index"], Value::Null);
        assert_eq!(style["transform_ops"], Value::Null);
        assert_eq!(style["transform_matrix"], Value::Null);
        assert_eq!(style["transform_origin"], Value::Null);
    }

    #[test]
    fn non_finite_floats_become_null() {
        let mut window = sample_window();
        window.nodes[0].style.opacity = f32::INFINITY;
        let value = IRSerializer::to_dict(&[window], None);
        assert_eq!(value["windows"][0]["nodes"][0]["style"]["opacity"], Value::Null);
    }

    #[test]
    fn gradient_serialization_carries_kind_and_geometry() {
        use crate::gradient::parse_gradient;
        let mut window = sample_window();
        window.nodes[0].style.bg_gradient =
            parse_gradient("conic-gradient(from 45deg at 30% 70%, red, blue)");
        let value = IRSerializer::to_dict(&[window.clone()], None);
        let grad = &value["windows"][0]["nodes"][0]["style"]["bg_gradient"];
        assert_eq!(grad["kind"], Value::from(2.0f32));
        assert_eq!(grad["repeating"], Value::from(false));
        assert_eq!(grad["conic_from"], Value::from(45.0f32));
        assert_eq!(
            grad["center"],
            Value::Array(vec![
                Value::Array(vec![Value::from(30.0f32), Value::String("percent".to_string())]),
                Value::Array(vec![Value::from(70.0f32), Value::String("percent".to_string())]),
            ])
        );

        window.nodes[0].style.bg_gradient =
            parse_gradient("radial-gradient(ellipse 40% 30% at center, red, blue)");
        let value = IRSerializer::to_dict(&[window], None);
        let grad = &value["windows"][0]["nodes"][0]["style"]["bg_gradient"];
        assert_eq!(grad["kind"], Value::from(1.0f32));
        assert_eq!(grad["radial_shape"], Value::from(1.0f32));
        assert_eq!(grad["radial_size"], Value::from(4.0f32));
        assert_eq!(
            grad["radial_x"],
            Value::Array(vec![Value::from(40.0f32), Value::String("percent".to_string())])
        );
        assert_eq!(
            grad["radial_y"],
            Value::Array(vec![Value::from(30.0f32), Value::String("percent".to_string())])
        );
    }

    #[test]
    fn scroll_behavior_and_shadow_flags_serialize() {
        let mut window = sample_window();
        window.nodes[0].style.scroll_behavior_smooth = true;
        window.nodes[0].style.box_shadows = Some(vec![]);
        let value = IRSerializer::to_dict(&[window.clone()], None);
        let style = &value["windows"][0]["nodes"][0]["style"];
        assert_eq!(style["scroll_behavior_smooth"], Value::from(true));
        assert_eq!(style["box_shadow_set"], Value::from(true));
        assert_eq!(style["box_shadows"], Value::Array(vec![]));

        window.nodes[0].style.box_shadows = None;
        let value = IRSerializer::to_dict(&[window], None);
        let style = &value["windows"][0]["nodes"][0]["style"];
        assert_eq!(style["box_shadow_set"], Value::from(false));
        assert_eq!(style["box_shadows"], Value::Null);
    }

    #[test]
    fn transform_serialization_shape() {
        use crate::transforms::TransformOp;
        let mut window = sample_window();
        window.nodes[0].style.transform_ops =
            Some(vec![TransformOp::Rotate(45.0), TransformOp::Scale(2.0, 3.0)]);
        window.nodes[0].style.transform_matrix = Some([1.0; 16]);
        window.nodes[0].style.transform_origin_resolved = Some((0.0, 1.0));
        window.nodes[0].style.transform_origin = Some(((0.0, false), (100.0, true)));
        let value = IRSerializer::to_dict(&[window], None);
        let style = &value["windows"][0]["nodes"][0]["style"];
        assert_eq!(
            style["transform_ops"],
            serde_json::json!([["rotate", 45.0], ["scale", [2.0, 3.0]]])
        );
        assert_eq!(style["transform_matrix"][0], Value::from(1.0f32));
        assert_eq!(style["transform_origin"], serde_json::json!([0.0, 1.0]));
        assert_eq!(style["transform_origin_raw"], serde_json::json!([[0.0, false], [100.0, true]]));
    }

    #[test]
    fn keyframes_keep_only_declared_fields() {
        let mut window = sample_window();
        let mut kf = IRKeyframe {
            offset: 0.5,
            style: IRStyle::new(),
            declared: vec!["opacity".to_string()],
            raw: HashMap::new(),
        };
        kf.style.opacity = 0.25;
        kf.style.bg_color = [1.0, 1.0, 1.0, 1.0];
        window.keyframes.insert("fade".to_string(), vec![kf]);
        let value = IRSerializer::to_dict(&[window], None);
        let frame = &value["windows"][0]["keyframes"]["fade"][0];
        assert_eq!(frame["offset"], Value::from(0.5f32));
        assert_eq!(frame["style"]["opacity"], Value::from(0.25f32));
        assert!(frame["style"].get("bg_color").is_none());
    }

    #[test]
    fn to_json_round_trips() {
        let text = IRSerializer::to_json(&[sample_window()], None).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["type"], Value::String("app".to_string()));
    }
}
