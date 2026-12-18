//! ansi2png CAPTURE OUT.png COLS ROWS [PX] [TITLE]
//!
//! Render a `tmux capture-pane -e -p` dump (truecolor SGR) as a PNG terminal
//! window. Used by `scripts/screenshot.sh` for the README images. Box drawing
//! and block characters are drawn as shapes so borders join without gaps.
//! Fonts: DejaVu Sans Mono (+ DejaVu Sans fallback) from $ANSI2PNG_FONTS.
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
struct Cell {
    ch: char,
    fg: [u8; 3],
    bg: [u8; 3],
    bold: bool,
    italic: bool,
    ul: bool,
    wide_tail: bool,
}

fn ansi(n: u32) -> [u8; 3] {
    const P: [[u8; 3]; 16] = [
        [0x1e, 0x1e, 0x1e], [0xcd, 0x31, 0x31], [0x0d, 0xbc, 0x79], [0xe5, 0xe5, 0x10], [0x24, 0x72, 0xc8], [0xbc, 0x3f, 0xbc], [0x11, 0xa8, 0xcd], [0xe5, 0xe5, 0xe5],
        [0x66, 0x66, 0x66], [0xf1, 0x4c, 0x4c], [0x23, 0xd1, 0x8b], [0xf5, 0xf5, 0x43], [0x3b, 0x8e, 0xea], [0xd6, 0x70, 0xd6], [0x29, 0xb8, 0xdb], [0xff, 0xff, 0xff],
    ];
    if n < 16 {
        return P[n as usize];
    }
    if n < 232 {
        let n = n - 16;
        let f = |v: u32| if v == 0 { 0 } else { (55 + v * 40) as u8 };
        return [f(n / 36), f(n / 6 % 6), f(n % 6)];
    }
    let g = (8 + (n - 232) * 10) as u8;
    [g, g, g]
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let src = std::fs::read_to_string(&a[1]).unwrap();
    let (cols, rows): (usize, usize) = (a[3].parse().unwrap(), a[4].parse().unwrap());
    let px: f32 = a.get(5).map(|s| s.parse().unwrap()).unwrap_or(28.0);
    let title = a.get(6).cloned().unwrap_or_default();
    let def_fg = [0xcc, 0xcc, 0xcc];
    let def_bg = [0x1f, 0x1f, 0x1f];
    let blank = Cell { ch: ' ', fg: def_fg, bg: def_bg, bold: false, italic: false, ul: false, wide_tail: false };
    let mut grid = vec![vec![blank; cols]; rows];
    let mut cur = blank;
    for (y, line) in src.split('\n').take(rows).enumerate() {
        let mut x = 0;
        let mut it = line.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                if it.peek() == Some(&'[') {
                    it.next();
                    let mut p = String::new();
                    let mut fin = ' ';
                    for c in it.by_ref() {
                        if c.is_ascii_alphabetic() {
                            fin = c;
                            break;
                        }
                        p.push(c);
                    }
                    if fin != 'm' {
                        continue;
                    }
                    let v: Vec<u32> = p.split([';', ':']).map(|s| s.parse().unwrap_or(0)).collect();
                    let mut i = 0;
                    while i < v.len().max(1) {
                        let n = *v.get(i).unwrap_or(&0);
                        match n {
                            0 => cur = Cell { ch: ' ', ..blank },
                            1 => cur.bold = true,
                            3 => cur.italic = true,
                            4 => cur.ul = true,
                            22 => cur.bold = false,
                            23 => cur.italic = false,
                            24 => cur.ul = false,
                            30..=37 => cur.fg = ansi(n - 30),
                            90..=97 => cur.fg = ansi(n - 90 + 8),
                            40..=47 => cur.bg = ansi(n - 40),
                            100..=107 => cur.bg = ansi(n - 100 + 8),
                            39 => cur.fg = def_fg,
                            49 => cur.bg = def_bg,
                            38 | 48 => {
                                let c = if v.get(i + 1) == Some(&2) {
                                    // 38;2;r;g;b (or 38:2::r:g:b)
                                    let off = if v.len() > i + 5 && p.contains("::") { 3 } else { 2 };
                                    let c = [v[i + off] as u8, v[i + off + 1] as u8, v[i + off + 2] as u8];
                                    i += off + 2;
                                    c
                                } else {
                                    let c = ansi(v[i + 2]);
                                    i += 2;
                                    c
                                };
                                if n == 38 { cur.fg = c } else { cur.bg = c }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                }
                continue;
            }
            if x >= cols {
                continue;
            }
            let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            if w == 0 {
                continue;
            }
            grid[y][x] = Cell { ch: c, ..cur };
            if w == 2 && x + 1 < cols {
                grid[y][x + 1] = Cell { ch: ' ', wide_tail: true, ..cur };
            }
            x += w;
        }
    }

    let fonts = std::env::var("ANSI2PNG_FONTS").unwrap_or_else(|_| "/usr/share/fonts/truetype/dejavu".into());
    let load = |f: &str| {
        let p = format!("{fonts}/{f}");
        let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{p}: {e} (set ANSI2PNG_FONTS to a folder with the DejaVu fonts)"));
        fontdue::Font::from_bytes(bytes, Default::default()).unwrap()
    };
    let reg = load("DejaVuSansMono.ttf");
    let bold = load("DejaVuSansMono-Bold.ttf");
    let ital = load("DejaVuSansMono-Oblique.ttf");
    let fallback = load("DejaVuSans.ttf");
    let lm = reg.horizontal_line_metrics(px).unwrap();
    let cw = reg.metrics('M', px).advance_width.round() as usize;
    let ch = (px * 1.22).round() as usize;
    let base = ((ch as f32 - (lm.ascent - lm.descent)) / 2.0 + lm.ascent).round() as i32;
    let pad = (px * 0.9) as usize;
    let bar = if title.is_empty() { 0 } else { (px * 1.6) as usize };
    let (w, h) = (cols * cw + pad * 2, rows * ch + pad * 2 + bar);
    let frame = [0x2b, 0x2b, 0x2b];
    let mut img = vec![0u8; w * h * 3];
    let mut put = |img: &mut Vec<u8>, x: i32, y: i32, c: [u8; 3], a: f32| {
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return;
        }
        let o = (y as usize * w + x as usize) * 3;
        for k in 0..3 {
            img[o + k] = (img[o + k] as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
        }
    };
    let window_bg = grid.get(1).and_then(|r| r.get(1)).map(|c| c.bg).unwrap_or(def_bg);
    for y in 0..h {
        for x in 0..w {
            put(&mut img, x as i32, y as i32, if y < bar { frame } else { window_bg }, 1.0);
        }
    }
    if bar > 0 {
        for (k, c) in [[0xff, 0x5f, 0x57], [0xfe, 0xbc, 0x2e], [0x28, 0xc8, 0x40]].iter().enumerate() {
            let (cx, cy, r) = (pad as f32 + k as f32 * px * 0.95, bar as f32 / 2.0, px * 0.27);
            for y in (cy - r - 2.0) as i32..(cy + r + 2.0) as i32 {
                for x in (cx - r - 2.0) as i32..(cx + r + 2.0) as i32 {
                    let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                    put(&mut img, x, y, *c, (r + 0.5 - d).clamp(0.0, 1.0));
                }
            }
        }
        let tw = title.chars().count() * cw;
        let mut tx = (w - tw) / 2;
        for c in title.chars() {
            let (m, bm) = reg.rasterize(c, px * 0.8);
            let by = (bar as f32 / 2.0 + px * 0.28) as i32;
            for (i, a) in bm.iter().enumerate() {
                put(&mut img, tx as i32 + m.xmin + (i % m.width.max(1)) as i32, by - m.height as i32 - m.ymin + (i / m.width.max(1)) as i32, [0xa0, 0xa0, 0xa0], *a as f32 / 255.0);
            }
            tx += cw;
        }
    }
    let mut cache: HashMap<(char, u8), (fontdue::Metrics, Vec<u8>)> = HashMap::new();
    let oy = pad + bar;
    for (y, row) in grid.iter().enumerate() {
        for (x, c) in row.iter().enumerate() {
            let (x0, y0) = ((pad + x * cw) as i32, (oy + y * ch) as i32);
            let cells = if x + 1 < cols && row[x + 1].wide_tail { 2 } else { 1 };
            if !c.wide_tail {
                for yy in 0..ch as i32 {
                    for xx in 0..(cw * cells) as i32 {
                        put(&mut img, x0 + xx, y0 + yy, c.bg, 1.0);
                    }
                }
            }
            if c.wide_tail || c.ch == ' ' {
                continue;
            }
            if box_draw(&mut img, &mut put, c.ch, x0, y0, cw as i32, ch as i32, c.fg) {
                continue;
            }
            let style = if c.bold { 1 } else if c.italic { 2 } else { 0 };
            let font = match style {
                1 => &bold,
                2 => &ital,
                _ => &reg,
            };
            let font = if font.lookup_glyph_index(c.ch) != 0 { font } else { &fallback };
            let (m, bm) = cache.entry((c.ch, style)).or_insert_with(|| font.rasterize(c.ch, px)).clone();
            let gx = x0 + m.xmin + ((cw * cells) as i32 - m.advance_width.round() as i32).max(0) / 2;
            let gy = y0 + base - m.height as i32 - m.ymin;
            for (i, a) in bm.iter().enumerate() {
                if *a > 0 {
                    put(&mut img, gx + (i % m.width) as i32, gy + (i / m.width) as i32, c.fg, *a as f32 / 255.0);
                }
            }
            if c.ul {
                for xx in 0..cw as i32 {
                    put(&mut img, x0 + xx, y0 + base + 2, c.fg, 1.0);
                }
            }
        }
    }
    let f = std::fs::File::create(&a[2]).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&img).unwrap();
}

/// Box drawing and block elements, drawn as shapes so lines join across cells.
fn box_draw(img: &mut Vec<u8>, put: &mut impl FnMut(&mut Vec<u8>, i32, i32, [u8; 3], f32), c: char, x0: i32, y0: i32, cw: i32, ch: i32, fg: [u8; 3]) -> bool {
    let t = (cw / 9).max(1); // line thickness
    let (mx, my) = (x0 + cw / 2 - t / 2, y0 + ch / 2 - t / 2);
    macro_rules! rect {
        ($img:expr, $x1:expr, $y1:expr, $x2:expr, $y2:expr) => {{
            let (x1, y1, x2, y2) = ($x1, $y1, $x2, $y2);
            for y in y1..y2 {
                for x in x1..x2 {
                    put($img, x, y, fg, 1.0);
                }
            }
        }};
    }
    // (up, down, left, right)
    let seg = match c {
        '─' | '━' => Some((false, false, true, true)),
        '│' | '┃' => Some((true, true, false, false)),
        '┌' => Some((false, true, false, true)),
        '┐' => Some((false, true, true, false)),
        '└' => Some((true, false, false, true)),
        '┘' => Some((true, false, true, false)),
        '├' => Some((true, true, false, true)),
        '┤' => Some((true, true, true, false)),
        '┬' => Some((false, true, true, true)),
        '┴' => Some((true, false, true, true)),
        '┼' => Some((true, true, true, true)),
        '╴' => Some((false, false, true, false)),
        '╶' => Some((false, false, false, true)),
        '╵' => Some((true, false, false, false)),
        '╷' => Some((false, true, false, false)),
        _ => None,
    };
    if let Some((u, d, l, r)) = seg {
        if u {
            rect!(img, mx, y0, mx + t, my + t);
        }
        if d {
            rect!(img, mx, my, mx + t, y0 + ch);
        }
        if l {
            rect!(img, x0, my, mx + t, my + t);
        }
        if r {
            rect!(img, mx, my, x0 + cw, my + t);
        }
        return true;
    }
    match c {
        '╭' | '╮' | '╰' | '╯' => {
            let rad = (cw / 2) as f32;
            let (sx, sy) = match c {
                '╭' => (1, 1),
                '╮' => (-1, 1),
                '╰' => (1, -1),
                _ => (-1, -1),
            };
            // arc center sits `rad` from the cell middle toward the open side
            let cx = (mx as f32 + t as f32 / 2.0) + sx as f32 * rad;
            let cy = (my as f32 + t as f32 / 2.0) + sy as f32 * rad;
            for y in y0..y0 + ch {
                for x in x0..x0 + cw {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let in_quad = (px - cx) * sx as f32 <= 0.0 && (py - cy) * sy as f32 <= 0.0;
                    if in_quad {
                        let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                        let a = (t as f32 / 2.0 + 0.5 - (d - rad).abs()).clamp(0.0, 1.0);
                        if a > 0.0 {
                            put(img, x, y, fg, a);
                        }
                    }
                }
            }
            // straight continuation to the cell edges
            if sy == 1 { rect!(img, mx, cy as i32, mx + t, y0 + ch) } else { rect!(img, mx, y0, mx + t, cy as i32 + 1) }
            if sx == 1 { rect!(img, cx as i32, my, x0 + cw, my + t) } else { rect!(img, x0, my, cx as i32 + 1, my + t) }
            true
        }
        '┆' | '┊' => {
            let n = 3;
            for k in 0..n {
                let s = y0 + k * ch / n;
                rect!(img, mx, s + 1, mx + t, s + ch / n - 1);
            }
            true
        }
        '█' => { rect!(img, x0, y0, x0 + cw, y0 + ch); true }
        '▌' => { rect!(img, x0, y0, x0 + cw / 2, y0 + ch); true }
        '▐' => { rect!(img, x0 + cw / 2, y0, x0 + cw, y0 + ch); true }
        '▎' => { rect!(img, x0, y0, x0 + cw / 4, y0 + ch); true }
        '▏' => { rect!(img, x0, y0, x0 + (cw / 8).max(1), y0 + ch); true }
        '▔' => { rect!(img, x0, y0, x0 + cw, y0 + (ch / 8).max(1)); true }
        '▁' => { rect!(img, x0, y0 + ch - (ch / 8).max(1), x0 + cw, y0 + ch); true }
        _ => false,
    }
}
