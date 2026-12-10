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
