use morph_svg::path::{ellipse_path, parse_path_data, parse_transform};
use morph_svg::{
    build_scene, parse_svg_str, parse_svg_str_as_image, FillRule, Matrix, PathCmd, SvgElement,
    SvgPaint,
};

fn el(tag: &str, attrs: &[(&str, &str)], children: Vec<SvgElement>) -> SvgElement {
    SvgElement {
        tag: tag.into(),
        attrs: attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        children,
        line: 1,
        text: String::new(),
        ..Default::default()
    }
}

#[test]
fn path_relative_and_shorthand() {
    let (cmds, arc) = parse_path_data("M10 10 h5 v5 l-5 0 z").unwrap();
    assert!(!arc);
    assert_eq!(
        cmds,
        vec![
            PathCmd::M(10.0, 10.0),
            PathCmd::L(15.0, 10.0),
            PathCmd::L(15.0, 15.0),
            PathCmd::L(10.0, 15.0),
            PathCmd::Z,
        ]
    );
}

#[test]
fn path_implicit_lineto_after_move() {
    let (cmds, _) = parse_path_data("M0 0 10 0 10 10").unwrap();
    assert_eq!(cmds.len(), 3);
    assert_eq!(cmds[1], PathCmd::L(10.0, 0.0));
    assert_eq!(cmds[2], PathCmd::L(10.0, 10.0));
}

#[test]
fn path_quadratic_to_cubic() {
    let (cmds, _) = parse_path_data("M0 0 Q 30 0 30 30").unwrap();
    let PathCmd::C(x1, y1, x2, y2, x, y) = cmds[1] else { panic!("expected cubic") };
    assert!((x1 - 20.0).abs() < 1e-4 && y1.abs() < 1e-4);
    assert!((x2 - 30.0).abs() < 1e-4 && (y2 - 10.0).abs() < 1e-4);
    assert!((x - 30.0).abs() < 1e-4 && (y - 30.0).abs() < 1e-4);
}

#[test]
fn path_smooth_cubic_reflects_control() {
    let (cmds, _) = parse_path_data("M0 0 C 10 0 20 0 20 10 S 30 20 30 10").unwrap();
    let PathCmd::C(x1, y1, ..) = cmds[2] else { panic!("expected cubic") };
    assert!((x1 - 20.0).abs() < 1e-4);
    assert!((y1 - 20.0).abs() < 1e-4);
}

#[test]
fn arc_semicircle_reaches_endpoint() {
    let (cmds, used_arc) = parse_path_data("M0 0 A 10 10 0 0 1 20 0").unwrap();
    assert!(used_arc);
    assert!(cmds.len() >= 2);
    let last = cmds.last().unwrap();
    match last {
        PathCmd::C(_, _, _, _, x, y) => {
            assert!((x - 20.0).abs() < 1e-3);
            assert!(y.abs() < 1e-3);
        }
        other => panic!("expected cubic, got {other:?}"),
    }
}

#[test]
fn arc_zero_radius_is_line() {
    let (cmds, _) = parse_path_data("M0 0 A 0 10 0 0 1 20 0").unwrap();
    assert_eq!(cmds[1], PathCmd::L(20.0, 0.0));
}

#[test]
fn transform_composition_order() {
    let m = parse_transform("translate(10 20) scale(2)").unwrap();
    let (x, y) = m.apply(1.0, 1.0);
    assert!((x - 12.0).abs() < 1e-4);
    assert!((y - 22.0).abs() < 1e-4);
}

#[test]
fn rotate_about_center() {
    let m = parse_transform("rotate(90 10 10)").unwrap();
    let (x, y) = m.apply(20.0, 10.0);
    assert!((x - 10.0).abs() < 1e-4);
    assert!((y - 20.0).abs() < 1e-4);
}

#[test]
fn scene_inherits_fill_and_folds_transform() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 24 24")],
        vec![el(
            "g",
            &[("fill", "#ff0000"), ("transform", "translate(2 3)")],
            vec![
                el("rect", &[("x", "0"), ("y", "0"), ("width", "10"), ("height", "5")], vec![]),
                el(
                    "path",
                    &[
                        ("d", "M0 0 L4 0 L4 4 Z"),
                        ("fill", "currentColor"),
                        ("stroke", "black"),
                        ("stroke-width", "2"),
                    ],
                    vec![],
                ),
            ],
        )],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert_eq!(scene.view_box, Some([0.0, 0.0, 24.0, 24.0]));
    assert_eq!(scene.shapes.len(), 2);
    assert_eq!(scene.shapes[0].fill, SvgPaint::color([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(scene.shapes[0].path[0], PathCmd::M(2.0, 3.0));
    assert_eq!(scene.shapes[1].fill, SvgPaint::CurrentColor);
    assert_eq!(scene.shapes[1].stroke, SvgPaint::color([0.0, 0.0, 0.0, 1.0]));
    assert!(scene.has_feature("stroke"));
    assert!(scene.has_feature("path"));
}

#[test]
fn fill_rule_evenodd() {
    let root = el(
        "svg",
        &[],
        vec![el("path", &[("d", "M0 0 H10 V10 H0 Z"), ("fill-rule", "evenodd")], vec![])],
    );
    let scene = build_scene(&root).into_result().unwrap();
    assert_eq!(scene.shapes[0].fill_rule, FillRule::EvenOdd);
}

#[test]
fn use_expands_referenced_shape() {
    let root = el(
        "svg",
        &[],
        vec![
            el(
                "defs",
                &[],
                vec![el(
                    "rect",
                    &[("id", "r"), ("width", "4"), ("height", "4"), ("fill", "blue")],
                    vec![],
                )],
            ),
            el("use", &[("href", "#r"), ("x", "10"), ("y", "20")], vec![]),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.scene.shapes.len(), 1);
    assert_eq!(parsed.scene.shapes[0].path[0], PathCmd::M(10.0, 20.0));
    assert!(parsed.scene.has_feature("use"));
}

#[test]
fn use_style_inherits_from_use_context() {
    let root = el(
        "svg",
        &[],
        vec![
            el("defs", &[], vec![el("path", &[("id", "p"), ("d", "M0 0 L4 0 L4 4 Z")], vec![])]),
            el("use", &[("href", "#p"), ("fill", "currentColor")], vec![]),
        ],
    );
    let scene = build_scene(&root).into_result().unwrap();
    assert_eq!(scene.shapes[0].fill, SvgPaint::CurrentColor);
}

#[test]
fn unsupported_element_reports_element_and_line() {
    let root = el(
        "svg",
        &[],
        vec![SvgElement {
            tag: "filter".into(),
            attrs: vec![],
            children: vec![],
            line: 7,
            text: String::new(),
            ..Default::default()
        }],
    );
    let err = build_scene(&root).into_result().unwrap_err();
    assert_eq!(err[0].line, 7);
    assert!(err[0].message.contains("filter"));
}

#[test]
fn unsupported_attribute_reports() {
    let root =
        el("svg", &[], vec![el("path", &[("d", "M0 0 L1 1"), ("filter", "url(#f)")], vec![])]);
    let err = build_scene(&root).into_result().unwrap_err();
    assert!(err[0].message.contains("filter"));
}

#[test]
fn linear_gradient_object_bbox_resolves() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 50")],
        vec![
            el(
                "defs",
                &[],
                vec![el(
                    "linearGradient",
                    &[("id", "g"), ("x1", "0"), ("y1", "0"), ("x2", "1"), ("y2", "0")],
                    vec![
                        el("stop", &[("offset", "0"), ("stop-color", "#ff0000")], vec![]),
                        el(
                            "stop",
                            &[
                                ("offset", "100%"),
                                ("stop-color", "#0000ff"),
                                ("stop-opacity", "0.5"),
                            ],
                            vec![],
                        ),
                    ],
                )],
            ),
            el(
                "rect",
                &[("x", "10"), ("y", "5"), ("width", "40"), ("height", "20"), ("fill", "url(#g)")],
                vec![],
            ),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert!(scene.features.contains(&"gradient".to_string()));
    assert_eq!(scene.gradients.len(), 1);
    let g = &scene.gradients[0];
    assert_eq!(g.kind, morph_svg::SvgGradientKind::Linear { x1: 0.0, y1: 0.0, x2: 1.0, y2: 0.0 });
    assert_eq!(g.stops.len(), 2);
    assert_eq!(g.stops[1].opacity, 0.5);
    // bbox (10,5)-(50,25) maps gradient space into the rect.
    assert_eq!(g.matrix, [40.0, 0.0, 0.0, 20.0, 10.0, 5.0]);
    assert_eq!(scene.shapes[0].fill, SvgPaint::Gradient { index: 0 });
}

#[test]
fn gradient_href_inherits_attrs_and_stops() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 10 10")],
        vec![
            el(
                "defs",
                &[],
                vec![
                    el(
                        "linearGradient",
                        &[("id", "base"), ("gradientUnits", "userSpaceOnUse"), ("x2", "20")],
                        vec![
                            el("stop", &[("offset", "0"), ("stop-color", "red")], vec![]),
                            el("stop", &[("offset", "1"), ("stop-color", "blue")], vec![]),
                        ],
                    ),
                    el(
                        "linearGradient",
                        &[("id", "child"), ("href", "#base"), ("spreadMethod", "repeat")],
                        vec![],
                    ),
                ],
            ),
            el("rect", &[("width", "10"), ("height", "10"), ("fill", "url(#child)")], vec![]),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let g = &parsed.scene.gradients[0];
    assert_eq!(g.spread, morph_svg::SvgSpread::Repeat);
    assert!(matches!(g.kind, morph_svg::SvgGradientKind::Linear { x2, .. } if x2 == 20.0));
    assert_eq!(g.stops.len(), 2);
}

#[test]
fn rounded_rect_and_percentage_lengths() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 50")],
        vec![el(
            "rect",
            &[("x", "10%"), ("width", "50%"), ("height", "100%"), ("rx", "10"), ("fill", "red")],
            vec![],
        )],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let shape = &parsed.scene.shapes[0];
    // Rounded path starts at x+rx, y.
    assert_eq!(shape.path[0], PathCmd::M(20.0, 0.0));
    assert!(shape.path.iter().any(|c| matches!(c, PathCmd::C(..))));
}

#[test]
fn extended_stroke_attributes_parse() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 100")],
        vec![el(
            "path",
            &[
                ("d", "M0 0 L100 0"),
                ("stroke", "black"),
                ("stroke-width", "4"),
                ("stroke-linecap", "round"),
                ("stroke-linejoin", "bevel"),
                ("stroke-miterlimit", "6"),
                ("stroke-dasharray", "10 5"),
                ("stroke-dashoffset", "2"),
            ],
            vec![],
        )],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let s = &parsed.scene.shapes[0];
    assert_eq!(s.stroke_linecap, morph_svg::LineCap::Round);
    assert_eq!(s.stroke_linejoin, morph_svg::LineJoin::Bevel);
    assert_eq!(s.stroke_miterlimit, 6.0);
    assert_eq!(s.stroke_dasharray, vec![10.0, 5.0]);
    assert_eq!(s.stroke_dashoffset, 2.0);
}

#[test]
fn clip_path_resolves_into_scene_coordinates() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 100")],
        vec![
            el(
                "defs",
                &[],
                vec![el(
                    "clipPath",
                    &[("id", "c"), ("transform", "translate(10 0)")],
                    vec![el(
                        "rect",
                        &[("x", "0"), ("y", "0"), ("width", "50"), ("height", "50")],
                        vec![],
                    )],
                )],
            ),
            el(
                "g",
                &[("transform", "translate(5 5)"), ("clip-path", "url(#c)")],
                vec![el("rect", &[("width", "80"), ("height", "80"), ("fill", "red")], vec![])],
            ),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert!(scene.features.contains(&"clip".to_string()));
    assert_eq!(scene.clips.len(), 1);
    assert_eq!(scene.shapes[0].clips, vec![0]);
    // Clip child: translate(10 0) inside group translate(5 5) -> (15,5).
    let first = &scene.clips[0][0].path[0];
    assert_eq!(*first, PathCmd::M(15.0, 5.0));
}

#[test]
fn mask_resolves_luminance_alpha_and_region() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 100")],
        vec![
            el(
                "defs",
                &[],
                vec![
                    el(
                        "mask",
                        &[("id", "lum"), ("maskContentUnits", "objectBoundingBox")],
                        vec![el(
                            "rect",
                            &[("width", "1"), ("height", "1"), ("fill", "white")],
                            vec![],
                        )],
                    ),
                    el(
                        "mask",
                        &[
                            ("id", "alpha"),
                            ("mask-type", "alpha"),
                            ("x", "10"),
                            ("y", "10"),
                            ("width", "50"),
                            ("height", "50"),
                            ("maskUnits", "userSpaceOnUse"),
                        ],
                        vec![el(
                            "circle",
                            &[("cx", "30"), ("cy", "30"), ("r", "20"), ("fill", "black")],
                            vec![],
                        )],
                    ),
                ],
            ),
            el(
                "rect",
                &[
                    ("x", "10"),
                    ("y", "20"),
                    ("width", "40"),
                    ("height", "30"),
                    ("fill", "red"),
                    ("mask", "url(#lum)"),
                ],
                vec![],
            ),
            el(
                "rect",
                &[
                    ("x", "0"),
                    ("y", "0"),
                    ("width", "80"),
                    ("height", "80"),
                    ("fill", "blue"),
                    ("mask", "url(#alpha)"),
                ],
                vec![],
            ),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert!(scene.features.contains(&"mask".to_string()));
    assert_eq!(scene.masks.len(), 2);
    assert_eq!(scene.shapes[0].masks, vec![0]);
    assert_eq!(scene.shapes[1].masks, vec![1]);
    let lum = &scene.masks[0];
    assert!(lum.luminance);
    assert_eq!(lum.shapes.len(), 1);
    // objectBoundingBox mask content maps (0,0)-(1,1) onto rect (10,20,40,30).
    assert_eq!(lum.shapes[0].path[0], PathCmd::M(10.0, 20.0));
    let alpha = &scene.masks[1];
    assert!(!alpha.luminance);
    // userSpaceOnUse region rect (10,10,50,50).
    assert_eq!(alpha.region[0], PathCmd::M(10.0, 10.0));
}

#[test]
fn mask_reports_invalid_units_and_cycle() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 10 10")],
        vec![
            el("mask", &[("id", "bad"), ("maskUnits", "bogus")], vec![]),
            el("rect", &[("width", "10"), ("height", "10"), ("mask", "url(#bad)")], vec![]),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.iter().any(|d| d.message.contains("invalid `maskUnits`")));
}

#[test]
fn pattern_resolves_units_transform_and_content() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 100")],
        vec![
            el(
                "defs",
                &[],
                vec![
                    el(
                        "pattern",
                        &[
                            ("id", "p"),
                            ("x", "5"),
                            ("y", "5"),
                            ("width", "20"),
                            ("height", "10"),
                            ("patternUnits", "userSpaceOnUse"),
                            ("patternTransform", "translate(2 3)"),
                        ],
                        vec![el(
                            "rect",
                            &[("width", "5"), ("height", "5"), ("fill", "red")],
                            vec![],
                        )],
                    ),
                    el(
                        "pattern",
                        &[
                            ("id", "obb"),
                            ("x", "0.25"),
                            ("y", "0.5"),
                            ("width", "0.5"),
                            ("height", "0.25"),
                            ("patternContentUnits", "objectBoundingBox"),
                        ],
                        vec![el(
                            "rect",
                            &[("width", "0.5"), ("height", "0.5"), ("fill", "blue")],
                            vec![],
                        )],
                    ),
                ],
            ),
            el(
                "rect",
                &[("x", "10"), ("y", "20"), ("width", "40"), ("height", "20"), ("fill", "url(#p)")],
                vec![],
            ),
            el(
                "rect",
                &[
                    ("x", "10"),
                    ("y", "20"),
                    ("width", "40"),
                    ("height", "20"),
                    ("fill", "url(#obb)"),
                ],
                vec![],
            ),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert!(scene.features.contains(&"pattern".to_string()));
    assert_eq!(scene.patterns.len(), 2);
    assert_eq!(scene.shapes[0].fill, SvgPaint::Pattern { index: 0 });
    assert_eq!(scene.shapes[1].fill, SvgPaint::Pattern { index: 1 });
    let p = &scene.patterns[0];
    assert_eq!((p.width, p.height), (20.0, 10.0));
    // tile origin = patternTransform(translate 2,3) * pattern x/y (5,5) = (7,8)
    assert_eq!((p.matrix[4], p.matrix[5]), (7.0, 8.0));
    assert_eq!(p.shapes.len(), 1);
    assert_eq!(p.shapes[0].path[0], PathCmd::M(0.0, 0.0));
    // objectBoundingBox: rect (10,20,40,20) -> tile 20x5 at origin (20,30).
    let q = &scene.patterns[1];
    assert_eq!((q.width, q.height), (20.0, 5.0));
    assert_eq!((q.matrix[4], q.matrix[5]), (20.0, 30.0));
    // Content units objectBoundingBox scale by bbox size (40x20): 0.5 -> 20x10.
    assert_eq!(q.shapes[0].path[1], PathCmd::L(20.0, 0.0));
    assert_eq!(q.shapes[0].path[2], PathCmd::L(20.0, 10.0));
}

#[test]
fn pattern_reports_href_errors() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 10 10")],
        vec![
            el("pattern", &[("id", "a"), ("href", "#b"), ("width", "2"), ("height", "2")], vec![]),
            el("pattern", &[("id", "b"), ("href", "#a"), ("width", "2"), ("height", "2")], vec![]),
            el("rect", &[("width", "10"), ("height", "10"), ("fill", "url(#a)")], vec![]),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.iter().any(|d| d.message.contains("cyclic pattern")));
}

#[test]
fn text_lowers_attributes_inheritance_and_text_length() {
    let mut root = el(
        "svg",
        &[("viewBox", "0 0 100 50")],
        vec![el(
            "g",
            &[("font-size", "20"), ("font-weight", "bold"), ("text-anchor", "middle")],
            vec![el(
                "text",
                &[
                    ("x", "50"),
                    ("y", "25"),
                    ("dx", "2"),
                    ("dy", "-1"),
                    ("fill", "#ff0000"),
                    ("fill-opacity", "0.5"),
                    ("textLength", "80"),
                    ("lengthAdjust", "spacingAndGlyphs"),
                ],
                vec![],
            )],
        )],
    );
    root.children[0].children[0].text = "  Hello\n  World  ".into();
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert!(scene.features.contains(&"text".to_string()));
    assert_eq!(scene.shapes.len(), 1);
    let shape = &scene.shapes[0];
    assert!(shape.path.is_empty());
    assert_eq!(shape.fill, SvgPaint::Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    assert!((shape.fill_opacity - 0.5).abs() < 1e-6);
    let text = shape.text.as_ref().expect("text payload");
    assert_eq!(text.content, "Hello World");
    assert_eq!(text.font_size, 20.0);
    assert!(text.font_weight_bold);
    assert_eq!(text.anchor, morph_svg::TextAnchor::Middle);
    assert_eq!(text.text_length, Some(80.0));
    assert_eq!(text.length_adjust, morph_svg::LengthAdjust::SpacingAndGlyphs);
    // Baseline origin: (50 + 2, 25 - 1) = (52, 24).
    assert_eq!(&text.matrix[4..6], &[52.0, 24.0]);
}

#[test]
fn text_tspan_is_rejected_with_element_and_line() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 10 10")],
        vec![el("text", &[("x", "1"), ("y", "5")], vec![el("tspan", &[], vec![])])],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.iter().any(|d| d.element == "tspan"
        && d.message.contains("unsupported element `<tspan>` inside `<text>`")));
}

#[test]
fn xml_text_entities_and_cdata_are_retained() {
    let parsed = parse_svg_str(
        r#"<svg viewBox="0 0 100 50"><text x="5" y="20" font-size="12">A &amp; B<![CDATA[ <C> ]]></text></svg>"#,
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let text = parsed.scene.shapes[0].text.as_ref().expect("text");
    assert_eq!(text.content, "A & B <C>");
    assert_eq!(text.font_size, 12.0);
    assert!(parsed.scene.features.contains(&"text".to_string()));
}

#[test]
fn image_lowers_viewport_matrix_preserve_and_clip() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 100 50")],
        vec![
            el(
                "clipPath",
                &[("id", "c")],
                vec![el(
                    "rect",
                    &[("x", "0"), ("y", "0"), ("width", "20"), ("height", "20")],
                    vec![],
                )],
            ),
            el(
                "image",
                &[
                    ("x", "10"),
                    ("y", "5"),
                    ("width", "40"),
                    ("height", "20"),
                    ("href", "data:image/png;base64,AAAA"),
                    ("preserveAspectRatio", "xMinYMax slice"),
                    ("clip-path", "url(#c)"),
                ],
                vec![],
            ),
        ],
    );
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert!(scene.features.contains(&"image".to_string()));
    assert_eq!(scene.images.len(), 1);
    let img = &scene.images[0];
    assert_eq!(img.href, "data:image/png;base64,AAAA");
    assert_eq!((img.width, img.height), (40.0, 20.0));
    assert_eq!(img.matrix, [40.0, 0.0, 0.0, 20.0, 10.0, 5.0]);
    assert_eq!(img.preserve_aspect_ratio.align, morph_svg::PreserveAlign::XMinYMax);
    assert!(img.preserve_aspect_ratio.slice);
    assert_eq!(scene.shapes.len(), 1);
    let shape = &scene.shapes[0];
    assert_eq!(shape.fill, SvgPaint::image(0));
    assert_eq!(shape.clips, vec![0]);
    assert_eq!(shape.path[0], PathCmd::M(10.0, 5.0));
}

#[test]
fn image_rejects_external_network_and_bad_data_uris() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 10 10")],
        vec![
            el(
                "image",
                &[("width", "10"), ("height", "10"), ("href", "https://example.com/a.png")],
                vec![],
            ),
            el(
                "image",
                &[("width", "10"), ("height", "10"), ("href", "data:image/svg+xml;base64,AAAA")],
                vec![],
            ),
            el("image", &[("width", "10"), ("height", "10")], vec![]),
        ],
    );
    let parsed = build_scene(&root);
    assert_eq!(parsed.diagnostics.len(), 3, "{:?}", parsed.diagnostics);
    assert!(parsed.diagnostics.iter().any(|d| d.message.contains("network image references")));
    assert!(parsed.diagnostics.iter().any(|d| d.message.contains("SVG images inside `<image>`")));
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| d.element == "image" && d.message.contains("requires a non-empty `href`")));
    assert!(parsed.scene.shapes.is_empty());
}

#[test]
fn xml_frontend_matches_element_tree() {
    let src = r##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
  <!-- comment -->
  <g fill="#00ff00" transform="translate(1 2)">
    <circle cx="3" cy="3" r="2" />
  </g>
</svg>"##;
    let parsed = parse_svg_str(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let scene = parsed.scene;
    assert_eq!(scene.view_box, Some([0.0, 0.0, 10.0, 10.0]));
    assert_eq!(scene.shapes.len(), 1);
    assert_eq!(scene.shapes[0].fill, SvgPaint::color([0.0, 1.0, 0.0, 1.0]));
    assert_eq!(scene.shapes[0].path[0], PathCmd::M(6.0, 5.0));
}

#[test]
fn xml_malformed_reports_diagnostic() {
    let parsed = parse_svg_str("<svg><path d='M0 0'></svg>");
    assert!(!parsed.diagnostics.is_empty());
}

#[test]
fn image_context_seals_animation_and_marks_scene() {
    let src = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
  <path fill="currentColor" d="M0 0 L24 0 L24 24 Z" style="animation: spin 1s" />
</svg>"#;
    // Inline context reports the branch but keeps the scene; image context
    // rejects the animation declaration and seals the metadata.
    let parsed = parse_svg_str_as_image(src);
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    let diag = &parsed.diagnostics[0];
    assert_eq!(diag.element, "path");
    assert_eq!(diag.line, 2);
    assert!(diag.message.contains("not supported in SVG-as-image context"), "{diag}");
    let scene = parsed.scene;
    assert!(scene.image_context);
    assert!(!scene.has_feature("animate_css"), "{:?}", scene.features);
    assert!(scene.elements.iter().all(|e| e.animations.is_empty()));
    assert!(scene.shapes.iter().all(|s| s.chain.is_empty()));
    // currentColor stays symbolic in the scene; the runtime seals it.
    assert_eq!(scene.shapes[0].fill, SvgPaint::CurrentColor);
    assert_eq!(scene.intrinsic_size(), Some([24.0, 24.0]));
}

#[test]
fn image_context_rejects_external_image_and_script() {
    let src = "<svg viewBox=\"0 0 10 10\">\n  <image href=\"photo.png\" width=\"4\" height=\"4\" />\n  <script>alert(1)</script>\n</svg>";
    let parsed = parse_svg_str_as_image(src);
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| d.element == "image" && d.line == 2 && d.message.contains("external subresources")),
        "{:?}", parsed.diagnostics);
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| d.element == "script" && d.message.contains("unsupported SVG element")),
        "{:?}", parsed.diagnostics);
    assert!(parsed.scene.image_context);
}

#[test]
fn image_context_allows_data_uri_raster_and_same_document_use() {
    let src = r##"<svg viewBox="0 0 10 10">
  <defs><rect id="r" width="4" height="4" /></defs>
  <use href="#r" />
  <image href="data:image/png;base64,AAAA" width="4" height="4" />
</svg>"##;
    let parsed = parse_svg_str_as_image(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert!(parsed.scene.has_feature("use"));
    assert!(parsed.scene.has_feature("image"));
}

#[test]
fn intrinsic_size_prefers_root_attrs_then_viewbox_ratio() {
    let both = parse_svg_str(r#"<svg width="48" height="32" viewBox="0 0 24 24"></svg>"#);
    assert_eq!(both.scene.intrinsic_size(), Some([48.0, 32.0]));
    assert_eq!(both.scene.width, Some(48.0));

    let width_only = parse_svg_str(r#"<svg width="48" viewBox="0 0 24 12"></svg>"#);
    assert_eq!(width_only.scene.intrinsic_size(), Some([48.0, 24.0]));

    let viewbox_only = parse_svg_str(r#"<svg viewBox="0 0 24 12"></svg>"#);
    assert_eq!(viewbox_only.scene.intrinsic_size(), Some([24.0, 12.0]));

    let percentage = parse_svg_str(r#"<svg width="100%" height="100%" viewBox="0 0 24 12"></svg>"#);
    assert_eq!(percentage.scene.width, None);
    assert_eq!(percentage.scene.intrinsic_size(), Some([24.0, 12.0]));

    let bare = parse_svg_str("<svg></svg>");
    assert_eq!(bare.scene.intrinsic_size(), None);
}

#[test]
fn local_svg_file_inside_image_element_is_rejected() {
    let root = el(
        "svg",
        &[("viewBox", "0 0 10 10")],
        vec![el(
            "image",
            &[("width", "10"), ("height", "10"), ("href", "icon.svg?v=2")],
            vec![],
        )],
    );
    let parsed = build_scene(&root);
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| d.element == "image" && d.message.contains("SVG images inside `<image>`")),
        "{:?}", parsed.diagnostics);
}

#[test]
fn ellipse_path_closes() {
    let p = ellipse_path(0.0, 0.0, 1.0, 1.0);
    assert_eq!(p.len(), 6);
    assert_eq!(*p.last().unwrap(), PathCmd::Z);
}

#[test]
fn identity_transform() {
    assert_eq!(parse_transform("").unwrap(), Matrix::IDENTITY);
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

#[test]
fn transform_origin_fill_box_center() {
    let mut rect = el(
        "rect",
        &[("x", "10"), ("y", "20"), ("width", "40"), ("height", "30"), ("fill", "#f00")],
        vec![],
    );
    rect.css = vec![
        ("transform-box".into(), "fill-box".into()),
        ("transform-origin".into(), "50% 50%".into()),
        ("transform".into(), "rotate(90)".into()),
    ];
    let root = el("svg", &[("width", "200"), ("height", "100")], vec![rect]);
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    // Center (30, 35); corner (10, 20) offset (-20, -15) rotated 90° -> (15, -20).
    match parsed.scene.shapes[0].path[0] {
        PathCmd::M(x, y) => assert!(close(x, 45.0) && close(y, 15.0), "{x},{y}"),
        other => panic!("expected M, got {other:?}"),
    }
    assert!(parsed.scene.has_feature("animate_css"));
}

#[test]
fn transform_origin_view_box_percentages() {
    let mut rect =
        el("rect", &[("x", "10"), ("y", "20"), ("width", "20"), ("height", "30")], vec![]);
    rect.css = vec![
        ("transform-box".into(), "view-box".into()),
        ("transform-origin".into(), "50% 50%".into()),
        ("transform".into(), "rotate(180)".into()),
    ];
    let root =
        el("svg", &[("viewBox", "10 20 100 50"), ("width", "200"), ("height", "100")], vec![rect]);
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    // View-box rect is (10, 20, 100, 50): origin (60, 45); (10, 20) -> (110, 70).
    let first = parsed.scene.shapes[0].path[0];
    match first {
        PathCmd::M(x, y) => assert!(close(x, 110.0) && close(y, 70.0), "{first:?}"),
        other => panic!("expected M, got {other:?}"),
    }
}

#[test]
fn transform_origin_child_default_is_reference_corner() {
    let rect = el(
        "rect",
        &[("x", "10"), ("y", "20"), ("width", "20"), ("height", "30"), ("transform", "rotate(90)")],
        vec![],
    );
    let root = el("svg", &[("width", "200"), ("height", "100")], vec![rect]);
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    // Default origin (0, 0): (10, 20) rotated 90° -> (-20, 10).
    match parsed.scene.shapes[0].path[0] {
        PathCmd::M(x, y) => assert!(close(x, -20.0) && close(y, 10.0), "{x},{y}"),
        other => panic!("expected M, got {other:?}"),
    }
}

#[test]
fn css_and_style_override_presentation_attributes() {
    let mut rect = el(
        "rect",
        &[("x", "0"), ("y", "0"), ("width", "10"), ("height", "10"), ("fill", "#f00")],
        vec![],
    );
    rect.css = vec![("fill".into(), "#00f".into())];
    let root = el("svg", &[], vec![rect]);
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.scene.shapes[0].fill, SvgPaint::color([0.0, 0.0, 1.0, 1.0]));

    // Inline `style` attribute beats both.
    let rect2 = el(
        "rect",
        &[
            ("x", "0"),
            ("y", "0"),
            ("width", "10"),
            ("height", "10"),
            ("fill", "#f00"),
            ("style", "fill: #0f0; opacity: 0.5"),
        ],
        vec![],
    );
    let mut rect2 = rect2;
    rect2.css = vec![("fill".into(), "#00f".into())];
    let root2 = el("svg", &[], vec![rect2]);
    let parsed2 = build_scene(&root2);
    assert!(parsed2.diagnostics.is_empty(), "{:?}", parsed2.diagnostics);
    assert_eq!(parsed2.scene.shapes[0].fill, SvgPaint::color([0.0, 1.0, 0.0, 1.0]));
    assert!(close(parsed2.scene.shapes[0].opacity, 0.5));
}

#[test]
fn element_animation_metadata_and_chain() {
    let mut rect =
        el("rect", &[("x", "10"), ("y", "20"), ("width", "40"), ("height", "30")], vec![]);
    rect.animations =
        vec![morph_svg::SvgAnimConfig { name: "spin".into(), duration: 2.0, ..Default::default() }];
    let root = el("svg", &[("width", "200"), ("height", "100")], vec![rect]);
    let parsed = build_scene(&root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert!(parsed.scene.has_feature("animate_css"));
    assert_eq!(parsed.scene.elements.len(), 2);
    assert_eq!(parsed.scene.elements[1].animations[0].name, "spin");
    let chain = &parsed.scene.shapes[0].chain;
    assert_eq!(chain.len(), 2);
    assert!(chain[0].is_root);
    assert_eq!(chain[1].element, 1);
}
