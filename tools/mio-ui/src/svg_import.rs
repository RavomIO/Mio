//! Offline static SVG icon importer for `mio-ui`.
//!
//! Parses a restricted, safe subset of static SVG (`viewBox`, `<g>`, basic
//! shapes, nested 2D affine `transform`s, and solid `fill` colors) into a
//! normalized JSON-serializable vector representation ready for icon baking.
//!
//! External resources, scripts, filters, gradients, and unsupported elements
//! are rejected with explicit element tag names and 1-based line/column
//! locations.

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A single normalized 2D path command in target icon coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PathCmd {
    MoveTo { x: f32, y: f32 },
    LineTo { x: f32, y: f32 },
    Close,
}

/// A flattened, transformed vector path with optional solid fill color.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedPath {
    pub fill: Option<String>,
    pub commands: Vec<PathCmd>,
}

/// Normalized output of importing a static SVG icon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedIcon {
    pub schema_version: u32,
    pub source_view_box: [f32; 4],
    pub target_size: f32,
    pub paths: Vec<ImportedPath>,
}

/// 2D affine transform matrix in SVG order:
/// `x' = a * x + c * y + e`
/// `y' = b * x + d * y + f`
#[derive(Debug, Clone, Copy, PartialEq)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    fn mul(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    fn translate(tx: f32, ty: f32) -> Self {
        Self {
            e: tx,
            f: ty,
            ..Self::IDENTITY
        }
    }

    fn scale(sx: f32, sy: f32) -> Self {
        Self {
            a: sx,
            d: sy,
            ..Self::IDENTITY
        }
    }

    fn rotate_deg(deg: f32) -> Self {
        let rad = deg.to_radians();
        let (s, c) = rad.sin_cos();
        Self {
            a: c,
            b: s,
            c: -s,
            d: c,
            e: 0.0,
            f: 0.0,
        }
    }
}

#[derive(Debug, Clone)]
struct ElementStart {
    name: String,
    attrs: HashMap<String, String>,
    self_closing: bool,
    line: usize,
    col: usize,
}

#[derive(Debug, Clone)]
enum Token {
    Start(ElementStart),
    End { name: String, line: usize, col: usize },
}

#[derive(Debug, Clone)]
struct FrameState {
    tag: String,
    transform: Affine,
    fill: Option<String>,
}

/// Import a static SVG string into a normalized [`ImportedIcon`].
pub fn import_svg(svg: &str, target_size: f32) -> Result<ImportedIcon> {
    if !(target_size.is_finite() && target_size > 0.0) {
        bail!("target_size must be a positive finite number, got {target_size}");
    }

    let tokens = tokenize(svg)?;
    let mut stack: Vec<FrameState> = Vec::new();
    let mut view_box: Option<[f32; 4]> = None;
    let mut paths: Vec<ImportedPath> = Vec::new();

    for token in tokens {
        match token {
            Token::End { name, line, col } => {
                let top = stack
                    .pop()
                    .ok_or_else(|| anyhow!("unexpected closing tag </{name}> at line {line}, col {col}"))?;
                if top.tag != name {
                    bail!(
                        "mismatched closing tag </{name}> (expected </{}>) at line {line}, col {col}",
                        top.tag
                    );
                }
            }
            Token::Start(el) => {
                check_forbidden_element_and_attrs(&el)?;

                let parent_transform = stack.last().map_or(Affine::IDENTITY, |s| s.transform);
                let parent_fill = stack.last().and_then(|s| s.fill.clone());

                let local_transform = match el.attrs.get("transform") {
                    Some(t) => parse_transform(t, &el)?,
                    None => Affine::IDENTITY,
                };
                let fill = match el.attrs.get("fill") {
                    Some(raw) => parse_fill(raw, &el)?,
                    None => parent_fill,
                };

                if el.name == "svg" {
                    if !stack.is_empty() {
                        bail!("nested <svg> is not supported at line {}, col {}", el.line, el.col);
                    }
                    let vb_raw = el
                        .attrs
                        .get("viewBox")
                        .ok_or_else(|| anyhow!("<svg> missing required viewBox attribute at line {}, col {}", el.line, el.col))?;
                    let vb = parse_view_box(vb_raw, &el)?;
                    view_box = Some(vb);
                    let vb_transform = view_box_to_target(vb, target_size);
                    let state = FrameState {
                        tag: el.name,
                        transform: vb_transform.mul(local_transform),
                        fill,
                    };
                    if !el.self_closing {
                        stack.push(state);
                    }
                    continue;
                }

                if view_box.is_none() {
                    bail!(
                        "element <{}> appeared before root <svg> at line {}, col {}",
                        el.name,
                        el.line,
                        el.col
                    );
                }

                let world = parent_transform.mul(local_transform);

                match el.name.as_str() {
                    "g" => {
                        if !el.self_closing {
                            stack.push(FrameState {
                                tag: el.name,
                                transform: world,
                                fill,
                            });
                        }
                    }
                    "rect" => {
                        let cmds = rect_to_cmds(&el, world)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    "line" => {
                        let cmds = line_to_cmds(&el, world)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    "circle" => {
                        let cmds = circle_to_cmds(&el, world)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    "ellipse" => {
                        let cmds = ellipse_to_cmds(&el, world)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    "polygon" => {
                        let cmds = poly_to_cmds(&el, world, true)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    "polyline" => {
                        let cmds = poly_to_cmds(&el, world, false)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    "path" => {
                        let cmds = path_to_cmds(&el, world)?;
                        paths.push(ImportedPath { fill, commands: cmds });
                        if !el.self_closing {
                            stack.push(FrameState { tag: el.name, transform: world, fill: None });
                        }
                    }
                    other => {
                        bail!(
                            "unsupported SVG element <{other}> at line {}, col {}",
                            el.line,
                            el.col
                        );
                    }
                }
            }
        }
    }

    if let Some(unclosed) = stack.last() {
        bail!("unclosed SVG element <{}>", unclosed.tag);
    }

    let source_view_box =
        view_box.ok_or_else(|| anyhow!("SVG document does not contain a root <svg> element"))?;

    Ok(ImportedIcon {
        schema_version: 1,
        source_view_box,
        target_size,
        paths,
    })
}

fn check_forbidden_element_and_attrs(el: &ElementStart) -> Result<()> {
    const FORBIDDEN_ELEMENTS: &[&str] = &[
        "script",
        "style",
        "foreignObject",
        "filter",
        "feGaussianBlur",
        "feDropShadow",
        "feOffset",
        "feBlend",
        "feColorMatrix",
        "image",
        "use",
        "a",
        "linearGradient",
        "radialGradient",
        "pattern",
        "clipPath",
        "mask",
        "defs",
    ];
    if FORBIDDEN_ELEMENTS.contains(&el.name.as_str()) {
        bail!(
            "unsupported SVG element <{}> at line {}, col {}",
            el.name,
            el.line,
            el.col
        );
    }

    for (k, v) in &el.attrs {
        if k == "href" || k == "xlink:href" {
            bail!(
                "external resource reference {k}=\"{v}\" on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            );
        }
        if matches!(k.as_str(), "filter" | "clip-path" | "mask") {
            bail!(
                "unsupported attribute {k}=\"{v}\" on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            );
        }
        if k.starts_with("on") && k.len() > 2 {
            bail!(
                "script event handler attribute {k} on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            );
        }
    }
    Ok(())
}

fn view_box_to_target(vb: [f32; 4], target_size: f32) -> Affine {
    let [min_x, min_y, w, h] = vb;
    let scale = (target_size / w).min(target_size / h);
    let tx = (target_size - w * scale) * 0.5 - min_x * scale;
    let ty = (target_size - h * scale) * 0.5 - min_y * scale;
    Affine {
        a: scale,
        b: 0.0,
        c: 0.0,
        d: scale,
        e: tx,
        f: ty,
    }
}

fn parse_view_box(raw: &str, el: &ElementStart) -> Result<[f32; 4]> {
    let nums = parse_number_list(raw);
    if nums.len() != 4 {
        bail!(
            "invalid viewBox \"{raw}\" on <{}> at line {}, col {}: expected 4 numbers",
            el.name,
            el.line,
            el.col
        );
    }
    if nums[2] <= 0.0 || nums[3] <= 0.0 {
        bail!(
            "invalid viewBox \"{raw}\" on <{}> at line {}, col {}: width and height must be positive",
            el.name,
            el.line,
            el.col
        );
    }
    Ok([nums[0], nums[1], nums[2], nums[3]])
}

fn parse_fill(raw: &str, el: &ElementStart) -> Result<Option<String>> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if trimmed.starts_with("url(") {
        bail!(
            "unsupported non-solid fill \"{trimmed}\" on <{}> at line {}, col {}",
            el.name,
            el.line,
            el.col
        );
    }
    if trimmed.eq_ignore_ascii_case("currentColor") {
        return Ok(Some("currentColor".to_string()));
    }
    if let Some(hex) = trimmed.strip_prefix('#')
        && (hex.len() == 3 || hex.len() == 6)
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(Some(trimmed.to_ascii_lowercase()));
    }
    bail!(
        "unsupported fill value \"{trimmed}\" on <{}> at line {}, col {}: expected #rgb, #rrggbb, currentColor, or none",
        el.name,
        el.line,
        el.col
    )
}

fn parse_transform(raw: &str, el: &ElementStart) -> Result<Affine> {
    let mut acc = Affine::IDENTITY;
    let mut rest = raw.trim();
    while !rest.is_empty() {
        let open = rest.find('(').ok_or_else(|| {
            anyhow!(
                "invalid transform \"{raw}\" on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            )
        })?;
        let name = rest[..open].trim();
        let after_open = &rest[open + 1..];
        let close = after_open.find(')').ok_or_else(|| {
            anyhow!(
                "unclosed transform \"{raw}\" on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            )
        })?;
        let args = parse_number_list(&after_open[..close]);
        let m = match name {
            "translate" => match args.as_slice() {
                [tx] => Affine::translate(*tx, 0.0),
                [tx, ty] => Affine::translate(*tx, *ty),
                _ => bail!(
                    "translate() expects 1 or 2 args on <{}> at line {}, col {}",
                    el.name,
                    el.line,
                    el.col
                ),
            },
            "scale" => match args.as_slice() {
                [sx] => Affine::scale(*sx, *sx),
                [sx, sy] => Affine::scale(*sx, *sy),
                _ => bail!(
                    "scale() expects 1 or 2 args on <{}> at line {}, col {}",
                    el.name,
                    el.line,
                    el.col
                ),
            },
            "rotate" => match args.as_slice() {
                [deg] => Affine::rotate_deg(*deg),
                [deg, cx, cy] => Affine::translate(*cx, *cy)
                    .mul(Affine::rotate_deg(*deg))
                    .mul(Affine::translate(-*cx, -*cy)),
                _ => bail!(
                    "rotate() expects 1 or 3 args on <{}> at line {}, col {}",
                    el.name,
                    el.line,
                    el.col
                ),
            },
            "matrix" => match args.as_slice() {
                [a, b, c, d, e, f] => Affine {
                    a: *a,
                    b: *b,
                    c: *c,
                    d: *d,
                    e: *e,
                    f: *f,
                },
                _ => bail!(
                    "matrix() expects 6 args on <{}> at line {}, col {}",
                    el.name,
                    el.line,
                    el.col
                ),
            },
            other => bail!(
                "unsupported transform function \"{other}\" on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            ),
        };
        acc = acc.mul(m);
        rest = after_open[close + 1..].trim_start_matches([',', ' ', '\t', '\n', '\r']);
    }
    Ok(acc)
}

fn attr_f32(el: &ElementStart, name: &str, default: f32) -> Result<f32> {
    match el.attrs.get(name) {
        Some(v) => v.trim().parse::<f32>().map_err(|_| {
            anyhow!(
                "invalid number \"{v}\" for attribute {name} on <{}> at line {}, col {}",
                el.name,
                el.line,
                el.col
            )
        }),
        None => Ok(default),
    }
}

fn rect_to_cmds(el: &ElementStart, world: Affine) -> Result<Vec<PathCmd>> {
    let x = attr_f32(el, "x", 0.0)?;
    let y = attr_f32(el, "y", 0.0)?;
    let w = attr_f32(el, "width", 0.0)?;
    let h = attr_f32(el, "height", 0.0)?;
    let pts = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
    let mut cmds = Vec::with_capacity(5);
    for (i, (px, py)) in pts.into_iter().enumerate() {
        let (tx, ty) = world.apply(px, py);
        if i == 0 {
            cmds.push(PathCmd::MoveTo { x: tx, y: ty });
        } else {
            cmds.push(PathCmd::LineTo { x: tx, y: ty });
        }
    }
    cmds.push(PathCmd::Close);
    Ok(cmds)
}

fn line_to_cmds(el: &ElementStart, world: Affine) -> Result<Vec<PathCmd>> {
    let (x1, y1) = world.apply(attr_f32(el, "x1", 0.0)?, attr_f32(el, "y1", 0.0)?);
    let (x2, y2) = world.apply(attr_f32(el, "x2", 0.0)?, attr_f32(el, "y2", 0.0)?);
    Ok(vec![
        PathCmd::MoveTo { x: x1, y: y1 },
        PathCmd::LineTo { x: x2, y: y2 },
    ])
}

fn circle_to_cmds(el: &ElementStart, world: Affine) -> Result<Vec<PathCmd>> {
    let cx = attr_f32(el, "cx", 0.0)?;
    let cy = attr_f32(el, "cy", 0.0)?;
    let r = attr_f32(el, "r", 0.0)?;
    ellipse_points_to_cmds(cx, cy, r, r, world)
}

fn ellipse_to_cmds(el: &ElementStart, world: Affine) -> Result<Vec<PathCmd>> {
    let cx = attr_f32(el, "cx", 0.0)?;
    let cy = attr_f32(el, "cy", 0.0)?;
    let rx = attr_f32(el, "rx", 0.0)?;
    let ry = attr_f32(el, "ry", 0.0)?;
    ellipse_points_to_cmds(cx, cy, rx, ry, world)
}

fn ellipse_points_to_cmds(cx: f32, cy: f32, rx: f32, ry: f32, world: Affine) -> Result<Vec<PathCmd>> {
    const SEGMENTS: usize = 16;
    let mut cmds = Vec::with_capacity(SEGMENTS + 1);
    for i in 0..SEGMENTS {
        let angle = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let (s, c) = angle.sin_cos();
        let (tx, ty) = world.apply(cx + rx * c, cy + ry * s);
        if i == 0 {
            cmds.push(PathCmd::MoveTo { x: tx, y: ty });
        } else {
            cmds.push(PathCmd::LineTo { x: tx, y: ty });
        }
    }
    cmds.push(PathCmd::Close);
    Ok(cmds)
}

fn poly_to_cmds(el: &ElementStart, world: Affine, close: bool) -> Result<Vec<PathCmd>> {
    let raw = el.attrs.get("points").map(String::as_str).unwrap_or("");
    let nums = parse_number_list(raw);
    if nums.len() < 4 || !nums.len().is_multiple_of(2) {
        bail!(
            "invalid points attribute on <{}> at line {}, col {}",
            el.name,
            el.line,
            el.col
        );
    }
    let mut cmds = Vec::with_capacity(nums.len() / 2 + usize::from(close));
    for (i, pair) in nums.as_chunks::<2>().0.iter().enumerate() {
        let (tx, ty) = world.apply(pair[0], pair[1]);
        if i == 0 {
            cmds.push(PathCmd::MoveTo { x: tx, y: ty });
        } else {
            cmds.push(PathCmd::LineTo { x: tx, y: ty });
        }
    }
    if close {
        cmds.push(PathCmd::Close);
    }
    Ok(cmds)
}

fn path_to_cmds(el: &ElementStart, world: Affine) -> Result<Vec<PathCmd>> {
    let d = el
        .attrs
        .get("d")
        .ok_or_else(|| anyhow!("<path> missing d attribute at line {}, col {}", el.line, el.col))?;
    let mut cmds = Vec::new();
    let mut cur_x = 0.0f32;
    let mut cur_y = 0.0f32;
    let mut start_x = 0.0f32;
    let mut start_y = 0.0f32;
    let mut chars = d.chars().peekable();
    let mut cmd = '\0';

    let next_num = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| -> Option<f32> {
        while matches!(it.peek(), Some(' ' | ',' | '\t' | '\n' | '\r')) {
            it.next();
        }
        let mut s = String::new();
        while let Some(&ch) = it.peek() {
            if ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+' || ch == 'e' || ch == 'E' {
                if (ch == '-' || ch == '+') && !s.is_empty() && !s.ends_with(['e', 'E']) {
                    break;
                }
                s.push(ch);
                it.next();
            } else {
                break;
            }
        }
        if s.is_empty() {
            None
        } else {
            s.parse::<f32>().ok()
        }
    };

    loop {
        while matches!(chars.peek(), Some(' ' | ',' | '\t' | '\n' | '\r')) {
            chars.next();
        }
        let Some(&ch) = chars.peek() else {
            break;
        };
        if ch.is_ascii_alphabetic() {
            cmd = ch;
            chars.next();
        }
        match cmd {
            'M' | 'm' => {
                let Some(x) = next_num(&mut chars) else { break };
                let Some(y) = next_num(&mut chars) else { break };
                if cmd == 'm' {
                    cur_x += x;
                    cur_y += y;
                    cmd = 'l';
                } else {
                    cur_x = x;
                    cur_y = y;
                    cmd = 'L';
                }
                start_x = cur_x;
                start_y = cur_y;
                let (tx, ty) = world.apply(cur_x, cur_y);
                cmds.push(PathCmd::MoveTo { x: tx, y: ty });
            }
            'L' | 'l' => {
                let Some(x) = next_num(&mut chars) else { break };
                let Some(y) = next_num(&mut chars) else { break };
                if cmd == 'l' {
                    cur_x += x;
                    cur_y += y;
                } else {
                    cur_x = x;
                    cur_y = y;
                }
                let (tx, ty) = world.apply(cur_x, cur_y);
                cmds.push(PathCmd::LineTo { x: tx, y: ty });
            }
            'H' | 'h' => {
                let Some(x) = next_num(&mut chars) else { break };
                cur_x = if cmd == 'h' { cur_x + x } else { x };
                let (tx, ty) = world.apply(cur_x, cur_y);
                cmds.push(PathCmd::LineTo { x: tx, y: ty });
            }
            'V' | 'v' => {
                let Some(y) = next_num(&mut chars) else { break };
                cur_y = if cmd == 'v' { cur_y + y } else { y };
                let (tx, ty) = world.apply(cur_x, cur_y);
                cmds.push(PathCmd::LineTo { x: tx, y: ty });
            }
            'Z' | 'z' => {
                cur_x = start_x;
                cur_y = start_y;
                cmds.push(PathCmd::Close);
            }
            other => {
                bail!(
                    "unsupported path command '{other}' on <path> at line {}, col {}",
                    el.line,
                    el.col
                );
            }
        }
    }
    Ok(cmds)
}

fn parse_number_list(raw: &str) -> Vec<f32> {
    raw.split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f32>().ok())
        .collect()
}

fn tokenize(input: &str) -> Result<Vec<Token>> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens = Vec::new();

    let advance = |i: &mut usize, line: &mut usize, col: &mut usize| {
        if bytes[*i] == b'\n' {
            *line += 1;
            *col = 1;
        } else {
            *col += 1;
        }
        *i += 1;
    };

    while i < bytes.len() {
        if bytes[i] != b'<' {
            advance(&mut i, &mut line, &mut col);
            continue;
        }
        let start_line = line;
        let start_col = col;
        advance(&mut i, &mut line, &mut col); // skip '<'

        // Comments <!-- ... -->
        if bytes[i..].starts_with(b"!--") {
            let end = input[i..].find("-->").ok_or_else(|| {
                anyhow!("unterminated XML comment at line {start_line}, col {start_col}")
            })?;
            for _ in 0..end + 3 {
                advance(&mut i, &mut line, &mut col);
            }
            continue;
        }
        // Processing instructions <? ... ?>
        if i < bytes.len() && bytes[i] == b'?' {
            let end = input[i..].find("?>").ok_or_else(|| {
                anyhow!("unterminated XML processing instruction at line {start_line}, col {start_col}")
            })?;
            for _ in 0..end + 2 {
                advance(&mut i, &mut line, &mut col);
            }
            continue;
        }
        // DOCTYPE declaration
        if bytes[i..].starts_with(b"!DOCTYPE") {
            bail!(
                "DOCTYPE declaration is not allowed at line {start_line}, col {start_col}"
            );
        }

        // Closing tag </name>
        if i < bytes.len() && bytes[i] == b'/' {
            advance(&mut i, &mut line, &mut col);
            let name_start = i;
            while i < bytes.len() && bytes[i] != b'>' && !bytes[i].is_ascii_whitespace() {
                advance(&mut i, &mut line, &mut col);
            }
            let name = input[name_start..i].to_string();
            while i < bytes.len() && bytes[i] != b'>' {
                advance(&mut i, &mut line, &mut col);
            }
            if i < bytes.len() {
                advance(&mut i, &mut line, &mut col);
            }
            tokens.push(Token::End {
                name,
                line: start_line,
                col: start_col,
            });
            continue;
        }

        // Opening or self-closing tag
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            advance(&mut i, &mut line, &mut col);
        }
        let name = input[name_start..i].to_string();
        let mut attrs = HashMap::new();
        let mut self_closing = false;

        loop {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                advance(&mut i, &mut line, &mut col);
            }
            if i >= bytes.len() {
                bail!("unterminated tag <{name}> at line {start_line}, col {start_col}");
            }
            if bytes[i] == b'/' {
                self_closing = true;
                advance(&mut i, &mut line, &mut col);
                while i < bytes.len() && bytes[i] != b'>' {
                    advance(&mut i, &mut line, &mut col);
                }
                if i < bytes.len() {
                    advance(&mut i, &mut line, &mut col);
                }
                break;
            }
            if bytes[i] == b'>' {
                advance(&mut i, &mut line, &mut col);
                break;
            }
            let attr_start = i;
            while i < bytes.len()
                && bytes[i] != b'='
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
            {
                advance(&mut i, &mut line, &mut col);
            }
            let attr_name = input[attr_start..i].to_string();
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                advance(&mut i, &mut line, &mut col);
            }
            if i >= bytes.len() || bytes[i] != b'=' {
                bail!(
                    "expected '=' after attribute {attr_name} on <{name}> at line {start_line}, col {start_col}"
                );
            }
            advance(&mut i, &mut line, &mut col); // skip '='
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                advance(&mut i, &mut line, &mut col);
            }
            let quote = bytes.get(i).copied().ok_or_else(|| {
                anyhow!("missing attribute value for {attr_name} on <{name}> at line {start_line}, col {start_col}")
            })?;
            if quote != b'"' && quote != b'\'' {
                bail!(
                    "attribute {attr_name} on <{name}> must be quoted at line {start_line}, col {start_col}"
                );
            }
            advance(&mut i, &mut line, &mut col);
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                advance(&mut i, &mut line, &mut col);
            }
            if i >= bytes.len() {
                bail!(
                    "unterminated attribute value for {attr_name} on <{name}> at line {start_line}, col {start_col}"
                );
            }
            let val = input[val_start..i].to_string();
            advance(&mut i, &mut line, &mut col);
            attrs.insert(attr_name, val);
        }

        tokens.push(Token::Start(ElementStart {
            name,
            attrs,
            self_closing,
            line: start_line,
            col: start_col,
        }));
    }

    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_nested_transforms_negative_coords_and_non_square_viewbox() {
        let svg = r##"<svg viewBox="-10 -5 40 20">
  <g transform="translate(5, 2)" fill="#fff">
    <g transform="scale(2, 1)">
      <rect x="-5" y="0" width="10" height="5" />
    </g>
  </g>
</svg>"##;
        let icon = import_svg(svg, 24.0).expect("valid static svg");
        assert_eq!(icon.source_view_box, [-10.0, -5.0, 40.0, 20.0]);
        assert_eq!(icon.paths.len(), 1);
        assert_eq!(icon.paths[0].fill.as_deref(), Some("#fff"));
        // scale = min(24/40, 24/20) = 0.6; tx = 0 - (-10)*0.6 = 6.0; ty = (24-12)/2 - (-5)*0.6 = 9.0
        // local rect (-5, 0) -> scale(2,1) -> (-10, 0) -> translate(5,2) -> (-5, 2)
        // world: x = -5*0.6 + 6.0 = 3.0, y = 2*0.6 + 9.0 = 10.2
        match &icon.paths[0].commands[0] {
            PathCmd::MoveTo { x, y } => {
                assert!((*x - 3.0).abs() < 1e-4, "expected x=3.0, got {x}");
                assert!((*y - 10.2).abs() < 1e-4, "expected y=10.2, got {y}");
            }
            other => panic!("expected MoveTo, got {other:?}"),
        }
    }

    #[test]
    fn rejects_filter_with_element_location() {
        let svg = "<svg viewBox=\"0 0 24 24\">\n  <filter id=\"blur\"></filter>\n</svg>";
        let err = import_svg(svg, 24.0).expect_err("filter must be rejected");
        let msg = err.to_string();
        assert!(msg.contains("<filter>"), "unexpected error: {msg}");
        assert!(msg.contains("line 2"), "unexpected error: {msg}");
        assert!(msg.contains("col 3"), "unexpected error: {msg}");
    }

    #[test]
    fn rejects_external_href_with_element_location() {
        let svg = "<svg viewBox=\"0 0 24 24\">\n  <image href=\"https://example.com/a.png\" />\n</svg>";
        let err = import_svg(svg, 24.0).expect_err("external image must be rejected");
        let msg = err.to_string();
        assert!(msg.contains("<image>"), "unexpected error: {msg}");
        assert!(msg.contains("line 2"), "unexpected error: {msg}");
    }

    #[test]
    fn rejects_script_and_url_fill() {
        let svg = "<svg viewBox=\"0 0 24 24\"><script>alert(1)</script></svg>";
        assert!(import_svg(svg, 24.0).is_err());

        let svg_url = "<svg viewBox=\"0 0 24 24\"><rect width=\"10\" height=\"10\" fill=\"url(#g)\"/></svg>";
        let err = import_svg(svg_url, 24.0).expect_err("url() fill must be rejected");
        assert!(err.to_string().contains("non-solid fill"));
    }

    #[test]
    fn imports_basic_path_commands() {
        let svg = r#"<svg viewBox="0 0 24 24"><path fill="currentColor" d="M2 3 L10 3 H12 V8 Z"/></svg>"#;
        let icon = import_svg(svg, 24.0).expect("valid path");
        assert_eq!(icon.paths.len(), 1);
        assert_eq!(icon.paths[0].commands.len(), 5);
        assert_eq!(icon.paths[0].commands[4], PathCmd::Close);
    }
}
