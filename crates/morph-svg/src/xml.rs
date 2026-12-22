//! Minimal XML frontend for `.svg` files.
//!
//! Produces the same `SvgElement` tree the inline JSX frontend feeds into
//! `build_scene`, so `.svg` file import reuses every bit of scene lowering
//! and the entire runtime engine. Handles elements, attributes, comments,
//! processing instructions, declarations, and CDATA; character data is
//! retained on the element for `<text>` lowering (other elements ignore it).

use crate::build::build_scene;
use crate::scene::{ParsedSvg, SvgDiagnostic, SvgElement};

/// Parse an `.svg` document into the canonical scene.
pub fn parse_svg_str(src: &str) -> ParsedSvg {
    match parse_elements(src) {
        Ok(root) => build_scene(&root),
        Err(diag) => ParsedSvg {
            scene: crate::scene::SvgScene {
                view_box: None,
                preserve_aspect_ratio: crate::scene::PreserveAspectRatio::default(),
                shapes: Vec::new(),
                gradients: Vec::new(),
                clips: Vec::new(),
                masks: Vec::new(),
                patterns: Vec::new(),
                images: Vec::new(),
                elements: Vec::new(),
                features: vec!["path".into()],
            },
            diagnostics: vec![diag],
        },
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
