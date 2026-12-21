//! SVG paint / color parsing.

use crate::scene::SvgPaint;

/// Parsed `fill`/`stroke` attribute value: either a direct paint or a
/// same-document `url(#id)` paint-server reference with optional fallback.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintValue {
    Paint(SvgPaint),
    Url { id: String, fallback: SvgPaint },
}

/// Parse an SVG paint value (`none`, `currentColor`, hex, rgb(), named), or
/// a `url(#id)` paint-server reference.
pub fn parse_paint_value(raw: &str) -> Result<PaintValue, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty paint value".into());
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("url(") {
        let close = s.find(')').ok_or_else(|| format!("unterminated `url(` in paint `{s}`"))?;
        let target = s[4..close].trim();
        let target = target
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .or_else(|| target.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
            .unwrap_or(target);
        let Some(id) = target.strip_prefix('#') else {
            return Err(format!(
                "only same-document `url(#id)` paint references are supported (got `{target}`)"
            ));
        };
        if id.is_empty() {
            return Err("empty paint reference `url(#)`".into());
        }
        let rest = s[close + 1..].trim();
        let fallback = if rest.is_empty() { SvgPaint::None } else { parse_paint(rest)? };
        return Ok(PaintValue::Url { id: id.to_string(), fallback });
    }
    parse_paint(s).map(PaintValue::Paint)
}

/// Parse a direct paint value (`none`, `currentColor`, hex, rgb(), named).
pub fn parse_paint(raw: &str) -> Result<SvgPaint, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty paint value".into());
    }
    let lower = s.to_ascii_lowercase();
    if lower == "none" {
        return Ok(SvgPaint::None);
    }
    if lower == "currentcolor" {
        return Ok(SvgPaint::CurrentColor);
    }
    if let Some(hex) = lower.strip_prefix('#') {
        return parse_hex(hex).map(SvgPaint::color);
    }
    if lower.starts_with("url(") {
        return Err(format!("unexpected paint server reference `{s}`"));
    }
    if lower.starts_with("rgb(") || lower.starts_with("rgba(") {
        return parse_rgb_func(&lower).map(SvgPaint::color);
    }
    named_color(&lower).map(SvgPaint::color)
}

/// Parse a `<stop>` `stop-color` value: color or `currentColor` (no `none`).
pub fn parse_stop_color(raw: &str) -> Result<SvgPaint, String> {
    let p = parse_paint(raw)?;
    match p {
        SvgPaint::None | SvgPaint::Gradient { .. } | SvgPaint::Pattern { .. } => {
            Err(format!("invalid stop color `{raw}`"))
        }
        other => Ok(other),
    }
}

fn parse_hex(hex: &str) -> Result<[f32; 4], String> {
    let digits: Vec<u8> = hex
        .bytes()
        .map(|b| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(format!("invalid hex color `#{hex}`")),
        })
        .collect::<Result<_, _>>()?;
    let chan = |hi: u8, lo: u8| -> f32 { ((hi * 16 + lo) as f32) / 255.0 };
    match digits.len() {
        3 => Ok([
            chan(digits[0], digits[0]),
            chan(digits[1], digits[1]),
            chan(digits[2], digits[2]),
            1.0,
        ]),
        4 => Ok([
            chan(digits[0], digits[0]),
            chan(digits[1], digits[1]),
            chan(digits[2], digits[2]),
            chan(digits[3], digits[3]),
        ]),
        6 => Ok([
            chan(digits[0], digits[1]),
            chan(digits[2], digits[3]),
            chan(digits[4], digits[5]),
            1.0,
        ]),
        8 => Ok([
            chan(digits[0], digits[1]),
            chan(digits[2], digits[3]),
            chan(digits[4], digits[5]),
            chan(digits[6], digits[7]),
        ]),
        _ => Err(format!("invalid hex color `#{hex}`")),
    }
}

fn parse_rgb_func(s: &str) -> Result<[f32; 4], String> {
    let open = s.find('(').ok_or_else(|| "malformed rgb()".to_string())?;
    let close = s.rfind(')').ok_or_else(|| "malformed rgb()".to_string())?;
    let inner = &s[open + 1..close];
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 && parts.len() != 4 {
        return Err(format!("rgb() expects 3 or 4 components, got `{s}`"));
    }
    let component = |p: &str| -> Result<f32, String> {
        if let Some(pct) = p.strip_suffix('%') {
            let v: f32 = pct.parse().map_err(|_| format!("invalid color component `{p}`"))?;
            Ok((v / 100.0).clamp(0.0, 1.0))
        } else {
            let v: f32 = p.parse().map_err(|_| format!("invalid color component `{p}`"))?;
            Ok((v / 255.0).clamp(0.0, 1.0))
        }
    };
    let r = component(parts[0])?;
    let g = component(parts[1])?;
    let b = component(parts[2])?;
    let a = if parts.len() == 4 {
        let p = parts[3];
        if let Some(pct) = p.strip_suffix('%') {
            let v: f32 = pct.parse().map_err(|_| format!("invalid alpha `{p}`"))?;
            (v / 100.0).clamp(0.0, 1.0)
        } else {
            p.parse::<f32>().map_err(|_| format!("invalid alpha `{p}`"))?.clamp(0.0, 1.0)
        }
    } else {
        1.0
    };
    Ok([r, g, b, a])
}

fn named_color(name: &str) -> Result<[f32; 4], String> {
    let rgb = match name {
        "black" => 0x000000,
        "silver" => 0xc0c0c0,
        "gray" | "grey" => 0x808080,
        "white" => 0xffffff,
        "maroon" => 0x800000,
        "red" => 0xff0000,
        "purple" => 0x800080,
        "fuchsia" | "magenta" => 0xff00ff,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "olive" => 0x808000,
        "yellow" => 0xffff00,
        "navy" => 0x000080,
        "blue" => 0x0000ff,
        "teal" => 0x008080,
        "aqua" | "cyan" => 0x00ffff,
        "orange" => 0xffa500,
        "orangered" => 0xff4500,
        "gold" => 0xffd700,
        "pink" => 0xffc0cb,
        "hotpink" => 0xff69b4,
        "indigo" => 0x4b0082,
        "violet" => 0xee82ee,
        "brown" => 0xa52a2a,
        "crimson" => 0xdc143c,
        "coral" => 0xff7f50,
        "tomato" => 0xff6347,
        "salmon" => 0xfa8072,
        "khaki" => 0xf0e68c,
        "beige" => 0xf5f5dc,
        "ivory" => 0xfffff0,
        "linen" => 0xfaf0e6,
        "lavender" => 0xe6e6fa,
        "plum" => 0xdda0dd,
        "orchid" => 0xda70d6,
        "skyblue" => 0x87ceeb,
        "steelblue" => 0x4682b4,
        "royalblue" => 0x4169e1,
        "dodgerblue" => 0x1e90ff,
        "midnightblue" => 0x191970,
        "forestgreen" => 0x228b22,
        "seagreen" => 0x2e8b57,
        "darkgreen" => 0x006400,
        "limegreen" => 0x32cd32,
        "darkgray" | "darkgrey" => 0xa9a9a9,
        "lightgray" | "lightgrey" => 0xd3d3d3,
        "dimgray" | "dimgrey" => 0x696969,
        "slategray" | "slategrey" => 0x708090,
        "transparent" => return Ok([0.0, 0.0, 0.0, 0.0]),
        _ => return Err(format!("unknown color `{name}`")),
    };
    Ok([
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
        1.0,
    ])
}
