//! State-bound `<img>` sources lower to React-style identity effects plus
//! an explicit `reloadKey` refresh. Guards both emitters (shipping C++ and
//! the dev runtime) against regressing to unconditional reloads.

use std::collections::HashMap;
use std::path::PathBuf;

const APP: &str = r#"
import { morphState } from 'morph'

export const windowConfig = { title: "Images", width: 400, height: 300 }

export default function App() {
  const [src, setSrc] = morphState("src/a.png")
  const [revision, setRevision] = morphState(0)
  return (
    <body>
      <img src={src} reloadKey={revision} alt="photo" />
      <button onClick={() => setSrc("src/b.png")}>swap</button>
      <button onClick={() => setRevision(revision + 1)}>reload</button>
    </body>
  )
}
"#;

fn project() -> PathBuf {
    let root = std::env::temp_dir().join(format!("morph_image_reactive_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("mkdir src");
    std::fs::write(src.join("App.mx"), APP.trim_start()).expect("write App.mx");
    root
}

#[test]
fn dynamic_image_source_and_reload_key_emit_identity_effects() {
    let root = project();
    let entry = root.join("src/App.mx");
    let graph = morph_parser::resolve_graph(&entry, &root).expect("resolve graph");
    let lints = morph_parser::linter::lint_graph(&graph);
    assert!(lints.is_empty(), "{lints:?}");

    let windows = morph_ir::IRBuilder::new()
        .build_with_graph(&graph, &[], &HashMap::new())
        .expect("build IR");
    assert_eq!(windows.len(), 1);

    let out_dir = root.join("out");
    morph_codegen::CppEmitter::new(&windows).emit(&out_dir).expect("emit C++");
    let app_cpp = std::fs::read_to_string(out_dir.join(morph_codegen::cpp::paths::APP_CPP))
        .expect("read app.cpp");

    assert!(app_cpp.contains("img->setSrc(_src)"), "{app_cpp}");
    assert!(app_cpp.contains("img->requestReload()"), "{app_cpp}");
    assert!(app_cpp.contains("markDirty(LayoutDirty)"), "{app_cpp}");
    assert!(!app_cpp.contains("img->src = _src"), "{app_cpp}");
    assert!(!app_cpp.contains("img->loaded = false"), "{app_cpp}");

    let logic = morph_codegen::logic_emitter::emit_logic(&windows);
    assert!(logic.source.contains("img->setSrc(_src)"), "{}", logic.source);
    assert!(logic.source.contains("img->requestReload()"), "{}", logic.source);
    assert!(logic.source.contains("markDirty(LayoutDirty)"), "{}", logic.source);
    assert!(!logic.source.contains("img->src = _src"), "{}", logic.source);

    let _ = std::fs::remove_dir_all(&root);
}

const SVG_APP: &str = r#"
export default function App() {
  return (
    <body>
      <img src="./icon.svg" alt="mark" />
    </body>
  )
}
"#;

#[test]
fn svg_file_img_bakes_svgnode_with_sealed_image_context() {
    let root = std::env::temp_dir().join(format!("morph_svg_file_img_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let src_dir = root.join("src");
    std::fs::create_dir_all(&src_dir).expect("mkdir src");
    std::fs::write(src_dir.join("App.mx"), SVG_APP.trim_start()).expect("write App.mx");
    std::fs::write(
        src_dir.join("icon.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\">\n  <path fill=\"currentColor\" d=\"M0 0 L24 0 L24 24 Z\" />\n  <linearGradient id=\"g\"><stop offset=\"0\" stop-color=\"#f00\" /><stop offset=\"1\" stop-color=\"#00f\" /></linearGradient>\n  <rect width=\"4\" height=\"4\" fill=\"url(#g)\" />\n</svg>\n",
    )
    .expect("write icon.svg");

    let entry = src_dir.join("App.mx");
    let graph = morph_parser::resolve_graph(&entry, &root).expect("resolve graph");
    let windows = morph_ir::IRBuilder::new()
        .build_with_graph(&graph, &[], &HashMap::new())
        .expect("build IR");

    // Feature defines propagate from the linked file's scene: gradient
    // math is linked because the file uses it, arc math is not.
    let mut fs = morph_codegen::feature_set::FeatureSet::new();
    fs.scan(&windows);
    let defines = fs.required_defines();
    for want in ["MORPH_FEATURE_SVG", "MORPH_FEATURE_SVG_PATH", "MORPH_FEATURE_SVG_GRADIENT"] {
        assert!(defines.contains(&want.to_string()), "{want} should be defined: {defines:?}");
    }
    assert!(!defines.contains(&"MORPH_FEATURE_SVG_ARC".to_string()), "{defines:?}");
    assert!(!defines.contains(&"MORPH_FEATURE_SVG_ANIMATE_CSS".to_string()), "{defines:?}");
    assert!(fs.required_headers().contains(&"ui/svg.h".to_string()));

    let out_dir = root.join("out");
    morph_codegen::CppEmitter::new(&windows).emit(&out_dir).expect("emit C++");
    let app_cpp = std::fs::read_to_string(out_dir.join(morph_codegen::cpp::paths::APP_CPP))
        .expect("read app.cpp");
    assert!(app_cpp.contains("SvgNode*"), "{app_cpp}");
    assert!(app_cpp.contains("->imageContext = true;"), "{app_cpp}");
    assert!(app_cpp.contains("->intrinsicW = 24.0f;"), "{app_cpp}");
    assert!(app_cpp.contains("->intrinsicH = 24.0f;"), "{app_cpp}");
    assert!(app_cpp.contains("SvgPaint::currentColor()"), "{app_cpp}");
    assert!(!app_cpp.contains("ImageNode"), "{app_cpp}");

    let _ = std::fs::remove_dir_all(&root);
}
