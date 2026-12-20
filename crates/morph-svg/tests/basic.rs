use morph_svg::path::{ellipse_path, parse_path_data, parse_transform};
use morph_svg::{build_scene, parse_svg_str, FillRule, Matrix, PathCmd, SvgElement, SvgPaint};

fn el(tag: &str, attrs: &[(&str, &str)], children: Vec<SvgElement>) -> SvgElement {
    SvgElement {
        tag: tag.into(),
        attrs: attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        children,
        line: 1,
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
        vec![SvgElement { tag: "linearGradient".into(), attrs: vec![], children: vec![], line: 7 }],
    );
    let err = build_scene(&root).into_result().unwrap_err();
    assert_eq!(err[0].line, 7);
    assert!(err[0].message.contains("linearGradient"));
}

#[test]
fn unsupported_attribute_reports() {
    let root = el(
        "svg",
        &[],
        vec![el("path", &[("d", "M0 0 L1 1"), ("stroke-linecap", "round")], vec![])],
    );
    let err = build_scene(&root).into_result().unwrap_err();
    assert!(err[0].message.contains("stroke-linecap"));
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
fn ellipse_path_closes() {
    let p = ellipse_path(0.0, 0.0, 1.0, 1.0);
    assert_eq!(p.len(), 6);
    assert_eq!(*p.last().unwrap(), PathCmd::Z);
}

#[test]
fn identity_transform() {
    assert_eq!(parse_transform("").unwrap(), Matrix::IDENTITY);
}
