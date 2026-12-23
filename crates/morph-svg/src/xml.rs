//! Minimal XML frontend for `.svg` files.
//!
//! Produces the same `SvgElement` tree the inline JSX frontend feeds into
//! `build_scene`, so `.svg` file import reuses every bit of scene lowering
//! and the entire runtime engine. Handles elements, attributes, comments,
//! processing instructions, declarations, and CDATA; character data is
//! retained on the element for `<text>` lowering (other elements ignore it).

use crate::build::build_scene;
use crate::scene::{ParsedSvg, SvgDiagnostic, SvgElement, SvgScene, SvgShape};

/// Parse an `.svg` document into the canonical scene.
pub fn parse_svg_str(src: &str) -> ParsedSvg {
    match parse_elements(src) {
        Ok(root) => build_scene(&root),
        Err(diag) => ParsedSvg {
            scene: empty_scene(false),
            diagnostics: vec![diag],
        },
    }
}

fn empty_scene(image_context: bool) -> SvgScene {
    SvgScene {
        view_box: None,
        width: None,
        height: None,
        image_context,
        preserve_aspect_ratio: crate::scene::PreserveAspectRatio::default(),
        shapes: Vec::new(),
        gradients: Vec::new(),
        clips: Vec::new(),
        masks: Vec::new(),
        patterns: Vec::new(),
        images: Vec::new(),
        elements: Vec::new(),
        features: vec!["path".into()],
    }
}

/// Parse an `.svg` document in **image context** (`<img src="…svg">`), the
/// Chrome SVG-as-image rules: the document is sealed from the host page —
/// no scripts, no interaction, no external subresources, no inherited
/// `currentColor`, and no CSS animation of its internals.
///
/// Everything the shared scene builder already rejects (unsupported
/// elements/attributes, external `<use>`/gradient/pattern references)
/// stays a hard diagnostic; this entry point adds the image-only rules
/// (raster `<image>` sources must be data URIs, `animation`/`transition`
/// style declarations are rejected) and strips any Phase-2 animation
/// metadata so the runtime can never sample host CSS into the picture.
pub fn parse_svg_str_as_image(src: &str) -> ParsedSvg {
    match parse_elements(src) {
        Ok(root) => {
            let mut diagnostics = Vec::new();
            image_context_diagnostics(&root, &mut diagnostics);
            let mut parsed = build_scene(&root);
            parsed.scene.image_context = true;
            seal_image_context(&mut parsed.scene);
            diagnostics.extend(parsed.diagnostics);
            parsed.diagnostics = diagnostics;
            parsed
        }
        Err(diag) => ParsedSvg { scene: empty_scene(true), diagnostics: vec![diag] },
    }
}

/// Image-context-only rejections the shared builder does not know about.
/// Diagnostics name the offending element and its source line, like every
/// other entry in the subset contract.
fn image_context_diagnostics(el: &SvgElement, out: &mut Vec<SvgDiagnostic>) {
    if el.tag == "image" {
        if let Some(href) = el.attr("href").or_else(|| el.attr("xlink:href")) {
            let href = href.trim();
            if !href.to_ascii_lowercase().starts_with("data:") {
                out.push(SvgDiagnostic {
                    line: el.line,
                    element: el.tag.clone(),
                    message: format!(
                        "external subresources are not allowed in SVG-as-image context (`<image href=\"{href}\">`); embed a raster data URI instead"
                    ),
                });
            }
        }
    }
    if let Some(style) = el.attr("style") {
        for decl in style.split(';') {
            let Some((prop, _)) = decl.split_once(':') else { continue };
            let prop = prop.trim().to_ascii_lowercase();
            if prop == "animation"
                || prop.starts_with("animation-")
                || prop == "transition"
                || prop.starts_with("transition-")
            {
                out.push(SvgDiagnostic {
                    line: el.line,
                    element: el.tag.clone(),
                    message: format!(
                        "`{prop}` CSS animation is not supported in SVG-as-image context; use an inline `<svg>` for animated content"
                    ),
                });
                break;
            }
        }
    }
    for child in &el.children {
        image_context_diagnostics(child, out);
    }
}

/// Remove every Phase-2 animation hook from a lowered scene: the runtime
/// sampler keys off `elements`, so a sealed scene can never animate, and
/// the `animate_css` capability (and its math) is never linked for it.
fn seal_image_context(scene: &mut SvgScene) {
    scene.features.retain(|f| f != "animate_css");
    for el in &mut scene.elements {
        el.animations.clear();
        el.transition_duration = 0.0;
        el.transition_easing.clear();
        el.hover = Default::default();
        el.active = Default::default();
    }
    fn clear_chains(shapes: &mut [SvgShape]) {
        for shape in shapes {
            shape.chain.clear();
        }
    }
    clear_chains(&mut scene.shapes);
    for pattern in &mut scene.patterns {
        clear_chains(&mut pattern.shapes);
    }
    for mask in &mut scene.masks {
        clear_chains(&mut mask.shapes);
    }
}

fn line_at(src: &str, idx: usize) -> usize {
    src[..idx.min(src.len())].bytes().filter(|&b| b == b'\n').count() + 1
}

fn parse_elements(src: &str) -> Result<SvgElement, SvgDiagnostic> {
    let mut parser = XmlParser { src, pos: 0 };
    parser.skip_misc()?;
    let root = parser.element()?;
    parser.skip_misc()?;
    Ok(root)
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlParser<'a> {
    fn bytes(&self) -> &[u8] {
        self.src.as_bytes()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn err(&self, message: impl Into<String>) -> SvgDiagnostic {
        SvgDiagnostic {
            line: line_at(self.src, self.pos),
            element: String::new(),
            message: message.into(),
        }
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.bytes().get(self.pos) {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn starts_with(&self, pat: &str) -> bool {
        self.rest().starts_with(pat)
    }

    /// Skip whitespace, comments, processing instructions, DOCTYPE, CDATA.
    fn skip_misc(&mut self) -> Result<(), SvgDiagnostic> {
        loop {
            self.skip_ws();
            if self.starts_with("<!--") {
                if let Some(end) = self.rest().find("-->") {
                    self.pos += end + 3;
                } else {
                    return Err(self.err("unterminated XML comment"));
                }
            } else if self.starts_with("<?") {
                if let Some(end) = self.rest().find("?>") {
                    self.pos += end + 2;
                } else {
                    return Err(self.err("unterminated XML processing instruction"));
                }
            } else if self.starts_with("<!DOCTYPE") || self.starts_with("<!doctype") {
                if let Some(end) = self.rest().find('>') {
                    self.pos += end + 1;
                } else {
                    return Err(self.err("unterminated DOCTYPE"));
                }
            } else if self.starts_with("<![CDATA[") {
                if let Some(end) = self.rest().find("]]>") {
                    self.pos += end + 3;
                } else {
                    return Err(self.err("unterminated CDATA section"));
                }
            } else {
                break;
            }
        }
        Ok(())
    }

    fn name(&mut self) -> Result<String, SvgDiagnostic> {
        let start = self.pos;
        while let Some(&b) = self.bytes().get(self.pos) {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected XML name"));
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn attr_value(&mut self) -> Result<String, SvgDiagnostic> {
        let Some(&quote) = self.bytes().get(self.pos) else {
            return Err(self.err("expected attribute value"));
        };
        if quote != b'"' && quote != b'\'' {
            return Err(self.err("attribute value must be quoted"));
        }
        self.pos += 1;
        let start = self.pos;
        while let Some(&b) = self.bytes().get(self.pos) {
            if b == quote {
                let val = decode_entities(&self.src[start..self.pos]);
                self.pos += 1;
                return Ok(val);
            }
            self.pos += 1;
        }
        Err(self.err("unterminated attribute value"))
    }

    fn element(&mut self) -> Result<SvgElement, SvgDiagnostic> {
        if !self.starts_with("<") {
            return Err(self.err("expected `<`"));
        }
        let line = line_at(self.src, self.pos);
        self.pos += 1;
        let tag = self.name()?;
        let mut attrs = Vec::new();
        let mut text = String::new();
        loop {
            self.skip_ws();
            if self.starts_with("/>") {
                self.pos += 2;
                return Ok(SvgElement {
                    tag,
                    attrs,
                    children: Vec::new(),
                    line,
                    text: String::new(),
                    ..Default::default()
                });
            }
            if self.starts_with(">") {
                self.pos += 1;
                break;
            }
            if self.pos >= self.bytes().len() {
                return Err(self.err(format!("unterminated start tag `<{tag}>`")));
            }
            let key = self.name()?;
            self.skip_ws();
            if !self.starts_with("=") {
                return Err(self.err(format!("expected `=` after attribute `{key}`")));
            }
            self.pos += 1;
            self.skip_ws();
            let value = self.attr_value()?;
            attrs.push((key, value));
        }
        let mut children = Vec::new();
        loop {
            if self.pos >= self.bytes().len() {
                return Err(self.err(format!("unexpected EOF: unclosed `<{tag}>`")));
            }
            if self.starts_with("</") {
                self.pos += 2;
                let close = self.name()?;
                self.skip_ws();
                if !self.starts_with(">") {
                    return Err(self.err(format!("expected `>` closing `<{close}>`")));
                }
                self.pos += 1;
                if close != tag {
                    return Err(
                        self.err(format!("mismatched closing tag `</{close}>` for `<{tag}>`"))
                    );
                }
                return Ok(SvgElement { tag, attrs, children, line, text, ..Default::default() });
            }
            if self.starts_with("<![CDATA[") {
                if let Some(end) = self.rest().find("]]>") {
                    text.push_str(&self.rest()[9..end]);
                    self.pos += end + 3;
                    continue;
                }
            }
            if self.starts_with("<!--") || self.starts_with("<?") {
                self.skip_misc()?;
                continue;
            }
            if self.starts_with("<") {
                children.push(self.element()?);
            } else {
                let next = self.rest().find('<').unwrap_or(self.rest().len());
                text.push_str(&decode_entities(&self.rest()[..next]));
                self.pos += next;
            }
        }
    }
}

fn decode_entities(raw: &str) -> String {
    raw.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}
