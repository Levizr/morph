//! SVG path data tokenizer and normalizer.
//!
//! Accepts the full SVG 1.1 path grammar (`M L H V C S Q T A Z`, both cases,
//! implicit repeats, scientific notation) and lowers it to absolute
//! `M`/`L`/`C`/`Z` commands. Arcs are converted with the endpoint→center
//! parameterization from the SVG spec, split into ≤90° cubic segments.
//! Quadratic requests are raised to cubics exactly.

use crate::scene::PathCmd;

/// Lower a raw `d` attribute to absolute normalized commands.
/// `has_arc` is set when an `A`/`a` command was present (for feature gating).
pub fn parse_path_data(d: &str) -> Result<(Vec<PathCmd>, bool), String> {
    let mut scanner = Scanner::new(d);
    let mut out = Vec::new();
    let mut used_arc = false;

    let mut cx = 0.0_f32;
    let mut cy = 0.0_f32;
    let mut sx = 0.0_f32;
    let mut sy = 0.0_f32;
    let mut prev_cmd: Option<char> = None;
    let mut prev_ctrl_x = 0.0_f32;
    let mut prev_ctrl_y = 0.0_f32;

    while let Some(next) = scanner.peek_command() {
        let c = next;
        scanner.bump();
        if c == 'Z' || c == 'z' {
            out.push(PathCmd::Z);
            cx = sx;
            cy = sy;
            prev_cmd = Some(c);
            continue;
        }
        if !matches!(
            c,
            'M' | 'm'
                | 'L'
                | 'l'
                | 'H'
                | 'h'
                | 'V'
                | 'v'
                | 'C'
                | 'c'
                | 'S'
                | 's'
                | 'Q'
                | 'q'
                | 'T'
                | 't'
                | 'A'
                | 'a'
        ) {
            return Err(format!("invalid path command `{c}`"));
        }
        let mut cmd = Some(c);
        let mut first_pair = true;
        loop {
            let c = cmd.unwrap();
            let rel = c.is_ascii_lowercase();
            let upper = c.to_ascii_uppercase();
            match upper {
                'M' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("M requires coordinates".into());
                        }
                        break;
                    }
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    if first_pair {
                        out.push(PathCmd::M(nx, ny));
                        sx = nx;
                        sy = ny;
                        first_pair = false;
                        // Subsequent pairs are implicit lineto.
                        cmd = Some(if rel { 'l' } else { 'L' });
                    } else {
                        out.push(PathCmd::L(nx, ny));
                    }
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                }
                'L' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("L requires coordinates".into());
                        }
                        break;
                    }
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    out.push(PathCmd::L(nx, ny));
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'H' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("H requires a coordinate".into());
                        }
                        break;
                    }
                    let x = scanner.number()?;
                    let nx = if rel { cx + x } else { x };
                    out.push(PathCmd::L(nx, cy));
                    cx = nx;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'V' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("V requires a coordinate".into());
                        }
                        break;
                    }
                    let y = scanner.number()?;
                    let ny = if rel { cy + y } else { y };
                    out.push(PathCmd::L(cx, ny));
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'C' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("C requires coordinates".into());
                        }
                        break;
                    }
                    let x1 = scanner.number()?;
                    let y1 = scanner.number()?;
                    let x2 = scanner.number()?;
                    let y2 = scanner.number()?;
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (x1, y1) = if rel { (cx + x1, cy + y1) } else { (x1, y1) };
                    let (x2, y2) = if rel { (cx + x2, cy + y2) } else { (x2, y2) };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    out.push(PathCmd::C(x1, y1, x2, y2, nx, ny));
                    prev_ctrl_x = x2;
                    prev_ctrl_y = y2;
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'S' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("S requires coordinates".into());
                        }
                        break;
                    }
                    let x2 = scanner.number()?;
                    let y2 = scanner.number()?;
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (x1, y1) = match prev_cmd {
                        Some(p) if matches!(p.to_ascii_uppercase(), 'C' | 'S') => {
                            (2.0 * cx - prev_ctrl_x, 2.0 * cy - prev_ctrl_y)
                        }
                        _ => (cx, cy),
                    };
                    let (x2, y2) = if rel { (cx + x2, cy + y2) } else { (x2, y2) };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    out.push(PathCmd::C(x1, y1, x2, y2, nx, ny));
                    prev_ctrl_x = x2;
                    prev_ctrl_y = y2;
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'Q' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("Q requires coordinates".into());
                        }
                        break;
                    }
                    let qx = scanner.number()?;
                    let qy = scanner.number()?;
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (qx, qy) = if rel { (cx + qx, cy + qy) } else { (qx, qy) };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    let c1x = cx + 2.0 / 3.0 * (qx - cx);
                    let c1y = cy + 2.0 / 3.0 * (qy - cy);
                    let c2x = nx + 2.0 / 3.0 * (qx - nx);
                    let c2y = ny + 2.0 / 3.0 * (qy - ny);
                    out.push(PathCmd::C(c1x, c1y, c2x, c2y, nx, ny));
                    prev_ctrl_x = qx;
                    prev_ctrl_y = qy;
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'T' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("T requires coordinates".into());
                        }
                        break;
                    }
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (qx, qy) = match prev_cmd {
                        Some(p) if matches!(p.to_ascii_uppercase(), 'Q' | 'T') => {
                            (2.0 * cx - prev_ctrl_x, 2.0 * cy - prev_ctrl_y)
                        }
                        _ => (cx, cy),
                    };
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    let c1x = cx + 2.0 / 3.0 * (qx - cx);
                    let c1y = cy + 2.0 / 3.0 * (qy - cy);
                    let c2x = nx + 2.0 / 3.0 * (qx - nx);
                    let c2y = ny + 2.0 / 3.0 * (qy - ny);
                    out.push(PathCmd::C(c1x, c1y, c2x, c2y, nx, ny));
                    prev_ctrl_x = qx;
                    prev_ctrl_y = qy;
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                'A' => {
                    if !scanner.has_number() {
                        if first_pair {
                            return Err("A requires parameters".into());
                        }
                        break;
                    }
                    let rx = scanner.number()?;
                    let ry = scanner.number()?;
                    let rot = scanner.number()?;
                    let large = scanner.flag()?;
                    let sweep = scanner.flag()?;
                    let x = scanner.number()?;
                    let y = scanner.number()?;
                    let (nx, ny) = if rel { (cx + x, cy + y) } else { (x, y) };
                    used_arc = true;
                    append_arc(&mut out, cx, cy, rx, ry, rot, large, sweep, nx, ny);
                    cx = nx;
                    cy = ny;
                    prev_cmd = Some(c);
                    first_pair = false;
                }
                _ => unreachable!(),
            }
        }
    }
    Ok((out, used_arc))
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn new(s: &'a str) -> Self {
        Self { bytes: s.as_bytes(), pos: 0 }
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len() {
            let c = self.bytes[self.pos];
            if c.is_ascii_whitespace() || c == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek_command(&mut self) -> Option<char> {
        self.skip_sep();
        let c = *self.bytes.get(self.pos)?;
        if c.is_ascii_alphabetic() {
            Some(c as char)
        } else {
            None
        }
    }

    fn bump(&mut self) {
        self.pos += 1;
    }

    fn has_number(&mut self) -> bool {
        self.skip_sep();
        let Some(&c) = self.bytes.get(self.pos) else { return false };
        c == b'+' || c == b'-' || c == b'.' || c.is_ascii_digit()
    }

    fn number(&mut self) -> Result<f32, String> {
        self.skip_sep();
        let start = self.pos;
        if self.pos < self.bytes.len()
            && (self.bytes[self.pos] == b'+' || self.bytes[self.pos] == b'-')
        {
            self.pos += 1;
        }
        let mut saw_digit = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
            saw_digit = true;
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
                saw_digit = true;
            }
        }
        if !saw_digit {
            return Err(format!("expected number at byte {}", self.pos));
        }
        if self.pos < self.bytes.len()
            && (self.bytes[self.pos] == b'e' || self.bytes[self.pos] == b'E')
        {
            let save = self.pos;
            self.pos += 1;
            if self.pos < self.bytes.len()
                && (self.bytes[self.pos] == b'+' || self.bytes[self.pos] == b'-')
            {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
                exp_digits = true;
            }
            if !exp_digits {
                self.pos = save;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|e| e.to_string())?;
        s.parse::<f32>().map_err(|_| format!("invalid number `{s}`"))
    }

    fn flag(&mut self) -> Result<bool, String> {
        self.skip_sep();
        let Some(&c) = self.bytes.get(self.pos) else {
            return Err("expected arc flag".into());
        };
        match c {
            b'0' => {
                self.pos += 1;
                Ok(false)
            }
            b'1' => {
                self.pos += 1;
                Ok(true)
            }
            _ => Err("arc flag must be 0 or 1".into()),
        }
    }
}

/// Convert one SVG elliptical arc (endpoint parameterization) to cubics.
#[allow(clippy::too_many_arguments)]
fn append_arc(
    out: &mut Vec<PathCmd>,
    x1: f32,
    y1: f32,
    rx: f32,
    ry: f32,
    rotation_deg: f32,
    large_arc: bool,
    sweep: bool,
    x2: f32,
    y2: f32,
) {
    let mut rx = rx.abs();
    let mut ry = ry.abs();
    // Per spec: zero radius or identical endpoints degenerates to a line /
    // nothing.
    if (x1 - x2).abs() < f32::EPSILON && (y1 - y2).abs() < f32::EPSILON {
        return;
    }
    if rx == 0.0 || ry == 0.0 {
        out.push(PathCmd::L(x2, y2));
        return;
    }
    let phi = rotation_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx = (x1 - x2) * 0.5;
    let dy = (y1 - y2) * 0.5;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;

    // Ensure radii are large enough.
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = rx2 * y1p2 + ry2 * x1p2;
    let coef = if den <= 0.0 {
        0.0
    } else {
        let sign = if large_arc != sweep { 1.0 } else { -1.0 };
        sign * (num / den).sqrt()
    };
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);
    let cx = cos_phi * cxp - sin_phi * cyp + (x1 + x2) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (y1 + y2) * 0.5;

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = uy.atan2(ux);
    let mut delta = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }

    let segments = (delta.abs() / (std::f32::consts::FRAC_PI_2)).ceil().max(1.0) as usize;
    let step = delta / segments as f32;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |theta: f32| -> (f32, f32) {
        let (s, c) = theta.sin_cos();
        (cx + rx * c * cos_phi - ry * s * sin_phi, cy + rx * c * sin_phi + ry * s * cos_phi)
    };
    let deriv = |theta: f32| -> (f32, f32) {
        let (s, c) = theta.sin_cos();
        (-rx * s * cos_phi - ry * c * sin_phi, -rx * s * sin_phi + ry * c * cos_phi)
    };
    let mut theta = theta1;
    for i in 0..segments {
        let theta_next = theta + step;
        let (px, py) = point(theta);
        let (qx, qy) = if i + 1 == segments { (x2, y2) } else { point(theta_next) };
        let (dx0, dy0) = deriv(theta);
        let (dx1, dy1) = deriv(theta_next);
        let c1x = px + k * dx0;
        let c1y = py + k * dy0;
        let c2x = qx - k * dx1;
        let c2y = qy - k * dy1;
        out.push(PathCmd::C(c1x, c1y, c2x, c2y, qx, qy));
        theta = theta_next;
    }
}

/// Parse an SVG `points` attribute into absolute lines.
pub fn parse_points(points: &str, close: bool) -> Result<Vec<PathCmd>, String> {
    let mut scanner = Scanner::new(points);
    let mut out = Vec::new();
    let mut first = true;
    while scanner.has_number() {
        let x = scanner.number()?;
        if !scanner.has_number() {
            return Err("odd number of coordinates in `points`".into());
        }
        let y = scanner.number()?;
        if first {
            out.push(PathCmd::M(x, y));
            first = false;
        } else {
            out.push(PathCmd::L(x, y));
        }
    }
    if close && !out.is_empty() {
        out.push(PathCmd::Z);
    }
    Ok(out)
}

/// Build an ellipse as four cubic Bézier segments.
pub fn ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<PathCmd> {
    const K: f32 = 0.552_284_8;
    let (kx, ky) = (rx * K, ry * K);
    vec![
        PathCmd::M(cx + rx, cy),
        PathCmd::C(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
        PathCmd::C(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        PathCmd::C(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
        PathCmd::C(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
        PathCmd::Z,
    ]
}

/// Build a rectangle path.
pub fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Vec<PathCmd> {
    vec![
        PathCmd::M(x, y),
        PathCmd::L(x + w, y),
        PathCmd::L(x + w, y + h),
        PathCmd::L(x, y + h),
        PathCmd::Z,
    ]
}

/// Build a rounded-rectangle path with cubic corners. Radii are clamped to
/// half the width/height per SVG.
pub fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) -> Vec<PathCmd> {
    let rx = rx.max(0.0).min(w * 0.5);
    let ry = ry.max(0.0).min(h * 0.5);
    if rx <= 0.0 || ry <= 0.0 {
        return rect_path(x, y, w, h);
    }
    const K: f32 = 0.552_284_8;
    let kx = rx * K;
    let ky = ry * K;
    vec![
        PathCmd::M(x + rx, y),
        PathCmd::L(x + w - rx, y),
        PathCmd::C(x + w - rx + kx, y, x + w, y + ry - ky, x + w, y + ry),
        PathCmd::L(x + w, y + h - ry),
        PathCmd::C(x + w, y + h - ry + ky, x + w - rx + kx, y + h, x + w - rx, y + h),
        PathCmd::L(x + rx, y + h),
        PathCmd::C(x + rx - kx, y + h, x, y + h - ry + ky, x, y + h - ry),
        PathCmd::L(x, y + ry),
        PathCmd::C(x, y + ry - ky, x + rx - kx, y, x + rx, y),
        PathCmd::Z,
    ]
}

/// Tight axis-aligned bounding box of a path in its own coordinate space.
/// Cubic extrema are solved analytically so objectBoundingBox gradients and
/// clips match browser boxes rather than control-point hulls.
pub fn path_bbox(cmds: &[PathCmd]) -> Option<[f32; 4]> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut cur = (0.0_f32, 0.0_f32);
    let mut start = cur;
    let mut any = false;
    let mut add = |x: f32, y: f32| {
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
    };
    for cmd in cmds {
        match *cmd {
            PathCmd::M(x, y) => {
                cur = (x, y);
                start = cur;
                add(x, y);
                any = true;
            }
            PathCmd::L(x, y) => {
                add(x, y);
                cur = (x, y);
                any = true;
            }
            PathCmd::C(x1, y1, x2, y2, x, y) => {
                let (p0x, p0y) = cur;
                add(p0x, p0y);
                add(x, y);
                let eval = |t: f32, a: f32, b: f32, c: f32, d: f32| {
                    let u = 1.0 - t;
                    u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                };
                cubic_extrema(p0x, x1, x2, x, &mut |t| {
                    add(eval(t, p0x, x1, x2, x), p0y);
                });
                cubic_extrema(p0y, y1, y2, y, &mut |t| {
                    add(p0x, eval(t, p0y, y1, y2, y));
                });
                cur = (x, y);
                any = true;
            }
            PathCmd::Z => {
                cur = start;
            }
        }
    }
    if any {
        Some([min_x, min_y, max_x - min_x, max_y - min_y])
    } else {
        None
    }
}

fn cubic_extrema(a: f32, b: f32, c: f32, d: f32, f: &mut dyn FnMut(f32)) {
    let da = -3.0 * a + 9.0 * b - 9.0 * c + 3.0 * d;
    let db = 6.0 * a - 12.0 * b + 6.0 * c;
    let dc = -3.0 * a + 3.0 * b;
    if da.abs() < 1e-9 {
        if db.abs() > 1e-9 {
            let t = -dc / db;
            if t > 0.0 && t < 1.0 {
                f(t);
            }
        }
    } else {
        let disc = db * db - 4.0 * da * dc;
        if disc >= 0.0 {
            let sq = disc.sqrt();
            for t in [(-db + sq) / (2.0 * da), (-db - sq) / (2.0 * da)] {
                if t > 0.0 && t < 1.0 {
                    f(t);
                }
            }
        }
    }
}

/// Parse an SVG `transform` list into a 2D affine matrix. Percentages are
/// rejected (the attribute grammar has none).
pub fn parse_transform(s: &str) -> Result<crate::scene::Matrix, String> {
    parse_transform_impl(s, [0.0, 0.0], false)
}

/// Parse a CSS `transform` value where `translate()` lengths may be
/// percentages, resolved against `bases` (`[width, height]` of the
/// reference box). Percentages anywhere else are an error.
pub fn parse_transform_pct(s: &str, bases: [f32; 2]) -> Result<crate::scene::Matrix, String> {
    parse_transform_impl(s, bases, true)
}

fn parse_transform_impl(
    s: &str,
    bases: [f32; 2],
    allow_pct: bool,
) -> Result<crate::scene::Matrix, String> {
    use crate::scene::Matrix;
    let mut total = Matrix::IDENTITY;
    let bytes = s.as_bytes();
    let mut i = 0;
    let skip = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b',') {
            *i += 1;
        }
    };
    skip(&mut i);
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            i += 1;
        }
        let name = std::str::from_utf8(&bytes[start..i]).map_err(|e| e.to_string())?;
        if name.is_empty() {
            return Err(format!("unexpected character in transform at byte {i}"));
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            return Err(format!("expected `(` after transform `{name}`"));
        }
        i += 1;
        let arg_start = i;
        while i < bytes.len() && bytes[i] != b')' {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(format!("unclosed transform `{name}(`"));
        }
        let args_str = &s[arg_start..i];
        i += 1; // ')'
        let args = if allow_pct && name == "translate" {
            parse_number_list_pct(args_str, bases)?
        } else {
            parse_number_list(args_str)?
        };
        let local = match name {
            "translate" => match args.as_slice() {
                [tx] => Matrix::translate(*tx, 0.0),
                [tx, ty] => Matrix::translate(*tx, *ty),
                _ => return Err("translate expects 1 or 2 arguments".into()),
            },
            "scale" => match args.as_slice() {
                [sx] => Matrix::scale(*sx, *sx),
                [sx, sy] => Matrix::scale(*sx, *sy),
                _ => return Err("scale expects 1 or 2 arguments".into()),
            },
            "rotate" => match args.as_slice() {
                [deg] => Matrix::rotate(*deg),
                [deg, cx, cy] => Matrix::translate(*cx, *cy)
                    .mul(&Matrix::rotate(*deg))
                    .mul(&Matrix::translate(-*cx, -*cy)),
                _ => return Err("rotate expects 1 or 3 arguments".into()),
            },
            "matrix" => match args.as_slice() {
                [a, b, c, d, e, f] => Matrix { a: *a, b: *b, c: *c, d: *d, e: *e, f: *f },
                _ => return Err("matrix expects 6 arguments".into()),
            },
            "skewX" => match args.as_slice() {
                [deg] => {
                    Matrix { a: 1.0, b: 0.0, c: deg.to_radians().tan(), d: 1.0, e: 0.0, f: 0.0 }
                }
                _ => return Err("skewX expects 1 argument".into()),
            },
            "skewY" => match args.as_slice() {
                [deg] => {
                    Matrix { a: 1.0, b: deg.to_radians().tan(), c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
                }
                _ => return Err("skewY expects 1 argument".into()),
            },
            other => return Err(format!("unsupported transform function `{other}`")),
        };
        total = total.mul(&local);
        skip(&mut i);
    }
    Ok(total)
}

fn parse_number_list_pct(s: &str, bases: [f32; 2]) -> Result<Vec<f32>, String> {
    let mut scanner = Scanner::new(s);
    let mut out = Vec::new();
    while scanner.has_number() {
        let index = out.len();
        let value = scanner.number()?;
        // `px` (and other absolute units) suffixes are accepted and ignored,
        // matching CSS length syntax in user units.
        if scanner.pos < scanner.bytes.len() && scanner.bytes[scanner.pos].is_ascii_alphabetic() {
            while scanner.pos < scanner.bytes.len()
                && scanner.bytes[scanner.pos].is_ascii_alphabetic()
            {
                scanner.pos += 1;
            }
            out.push(value);
            continue;
        }
        if scanner.pos < scanner.bytes.len() && scanner.bytes[scanner.pos] == b'%' {
            scanner.pos += 1;
            let basis = match index {
                0 => bases[0],
                1 => bases[1],
                _ => return Err("percentages are only valid for `translate` x/y".into()),
            };
            out.push(value / 100.0 * basis);
        } else {
            out.push(value);
        }
    }
    scanner.skip_sep();
    if scanner.pos != scanner.bytes.len() {
        return Err(format!("invalid number list `{s}`"));
    }
    Ok(out)
}

fn parse_number_list(s: &str) -> Result<Vec<f32>, String> {
    let mut scanner = Scanner::new(s);
    let mut out = Vec::new();
    while scanner.has_number() {
        let value = scanner.number()?;
        // Swallow an absolute-unit suffix (`px`, `pt`, ...): CSS transforms
        // carry units where SVG attributes are unitless; both mean user units.
        while scanner.pos < scanner.bytes.len() && scanner.bytes[scanner.pos].is_ascii_alphabetic()
        {
            scanner.pos += 1;
        }
        out.push(value);
    }
    scanner.skip_sep();
    if scanner.pos != scanner.bytes.len() {
        return Err(format!("invalid number list `{s}`"));
    }
    Ok(out)
}
