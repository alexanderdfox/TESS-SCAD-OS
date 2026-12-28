use core::ptr;

use crate::csg::SceneMesh;
use crate::font::{glyph_rows, GLYPH_H, GLYPH_W};
use crate::math::{abs_f64, clamp_f64, cos_deg, sin_deg, Vec3};
use crate::scad::{EvalResult, PRESETS};
use crate::slicer::{MoveKind, SlicerConfig, SlicerData};

pub const EDITOR_CAP: usize = 36864;
pub const TOP_BAR_H: usize = 30;
pub const BOT_BAR_H: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaneFocus {
    Viewport,
    Editor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LeftPaneMode {
    ScadEditor,
    GcodeViewer,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ArrowMode {
    Orbit,
    Move,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    SolidEdges,
    Solid,
    Wireframe,
}

#[derive(Clone, Copy)]
pub struct Camera {
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub dist: f64,
    pub target: Vec3,
    pub ortho: bool,
    pub arrow_mode: ArrowMode,
    pub render_mode: RenderMode,
    pub show_axes: bool,
    pub show_grid: bool,
    pub dark_theme: bool,
    pub auto_spin: bool,
    pub t_anim: f64,
}

impl Camera {
    pub const fn default_view() -> Self {
        Self {
            yaw: -38.0,
            pitch: 26.0,
            roll: 0.0,
            dist: 76.0,
            target: Vec3::new(0.0, 0.0, 2.0),
            ortho: false,
            arrow_mode: ArrowMode::Orbit,
            render_mode: RenderMode::SolidEdges,
            show_axes: true,
            show_grid: true,
            dark_theme: true,
            auto_spin: false,
            t_anim: 0.0,
        }
    }

    pub fn reset_pose(&mut self) {
        self.yaw = -38.0;
        self.pitch = 26.0;
        self.roll = 0.0;
        self.dist = 76.0;
        self.target = Vec3::new(0.0, 0.0, 2.0);
    }

    pub fn basis(&self) -> (Vec3, Vec3, Vec3, Vec3) {
        let cy = cos_deg(self.yaw);
        let sy = sin_deg(self.yaw);
        let cp = cos_deg(self.pitch);
        let sp = sin_deg(self.pitch);

        // Camera direction from target toward camera
        let cam_dir = Vec3::new(cp * cy, cp * sy, sp);
        let cam_pos = self.target + cam_dir * self.dist;
        let forward = (-cam_dir).normalize();

        let world_up = Vec3::new(0.0, 0.0, 1.0);
        let raw_right = forward.cross(world_up);
        let right0 = if raw_right.len_sq() < 1e-8 {
            Vec3::new(-sy, cy, 0.0).normalize()
        } else {
            raw_right.normalize()
        };
        let up0 = right0.cross(forward).normalize();

        let cr = cos_deg(self.roll);
        let sr = sin_deg(self.roll);
        let right = right0 * cr + up0 * sr;
        let up = up0 * cr - right0 * sr;

        (cam_pos, right, up, forward)
    }

    pub fn pan_screen(&mut self, dx: f64, dy: f64) {
        let (_, right, up, _) = self.basis();
        let step = self.dist * 0.032;
        self.target = self.target + right * (dx * step) + up * (dy * step);
    }

    pub fn zoom_factor(&mut self, factor: f64) {
        self.dist = clamp_f64(self.dist * factor, 8.0, 450.0);
    }
}

#[derive(Clone, Copy)]
pub struct EditorState {
    pub buf: [u8; EDITOR_CAP],
    pub len: usize,
    pub cursor: usize,
    pub scroll_row: usize,
    pub scroll_col: usize,
    pub overwrite: bool,
    pub revision: u32,
}

pub struct FrameBuf {
    pub vram: *mut u32,
    pub pixels: *mut u32,
    pub zbuf: *mut f32,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub is_rgbx: bool,
}

impl FrameBuf {
    #[inline]
    fn encode_rgb(&self, rgb: u32) -> u32 {
        if self.is_rgbx {
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            (b << 16) | (g << 8) | r
        } else {
            rgb
        }
    }

    #[inline]
    pub fn put_px(&mut self, x: isize, y: isize, rgb: u32) {
        if x < 0 || y < 0 || x >= self.width as isize || y >= self.height as isize {
            return;
        }
        let c = self.encode_rgb(rgb);
        unsafe {
            *self.pixels.add((y as usize) * self.width + (x as usize)) = c;
        }
    }

    #[inline]
    pub fn put_px_clipped(&mut self, x: isize, y: isize, rgb: u32, min_x: usize, min_y: usize, max_x: usize, max_y: usize) {
        if x < min_x as isize || y < min_y as isize || x >= max_x as isize || y >= max_y as isize {
            return;
        }
        let c = self.encode_rgb(rgb);
        unsafe {
            *self.pixels.add((y as usize) * self.width + (x as usize)) = c;
        }
    }

    pub fn fill_rect(&mut self, x0: usize, y0: usize, w: usize, h: usize, rgb: u32) {
        let x1 = (x0 + w).min(self.width);
        let y1 = (y0 + h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let c = self.encode_rgb(rgb);
        for y in y0..y1 {
            let row = y * self.width;
            for x in x0..x1 {
                unsafe {
                    *self.pixels.add(row + x) = c;
                }
            }
        }
    }

    pub fn clear_viewport_depth(&mut self, x0: usize, y0: usize, w: usize, h: usize, bg_rgb: u32) {
        let x1 = (x0 + w).min(self.width);
        let y1 = (y0 + h).min(self.height);
        let c = self.encode_rgb(bg_rgb);
        for y in y0..y1 {
            let row = y * self.width;
            for x in x0..x1 {
                unsafe {
                    *self.pixels.add(row + x) = c;
                    *self.zbuf.add(row + x) = 1e30f32;
                }
            }
        }
    }

    pub fn draw_rect_outline(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: u32) {
        if w < 2 || h < 2 {
            return;
        }
        self.fill_rect(x, y, w, 1, rgb);
        self.fill_rect(x, y + h - 1, w, 1, rgb);
        self.fill_rect(x, y, 1, h, rgb);
        self.fill_rect(x + w - 1, y, 1, h, rgb);
    }

    pub fn draw_char_clipped(
        &mut self,
        x: usize,
        y: usize,
        ch: u8,
        fg: u32,
        max_x: usize,
        max_y: usize,
    ) {
        let rows = glyph_rows(ch);
        for (r, bits) in rows.iter().enumerate() {
            let py = y + r;
            if py >= max_y {
                break;
            }
            for c in 0..GLYPH_W {
                let px = x + c;
                if px >= max_x {
                    break;
                }
                if (bits >> (7 - c)) & 1 != 0 {
                    self.put_px(px as isize, py as isize, fg);
                }
            }
        }
    }

    pub fn draw_ascii(&mut self, x: usize, y: usize, s: &[u8], fg: u32) {
        self.draw_ascii_clipped(x, y, s, fg, self.width, self.height);
    }

    pub fn draw_ascii_clipped(
        &mut self,
        x: usize,
        y: usize,
        s: &[u8],
        fg: u32,
        max_x: usize,
        max_y: usize,
    ) {
        for (i, &b) in s.iter().enumerate() {
            let cx = x + i * GLYPH_W;
            if cx >= max_x {
                break;
            }
            self.draw_char_clipped(cx, y, b, fg, max_x, max_y);
        }
    }

    pub fn draw_line_2d_clipped(
        &mut self,
        mut x0: isize,
        mut y0: isize,
        x1: isize,
        y1: isize,
        rgb: u32,
        min_x: usize,
        min_y: usize,
        max_x: usize,
        max_y: usize,
    ) {
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut steps = 0usize;
        while steps < 4096 {
            self.put_px_clipped(x0, y0, rgb, min_x, min_y, max_x, max_y);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
            steps += 1;
        }
    }

    pub fn present(&self) {
        if self.stride == self.width {
            unsafe {
                ptr::copy_nonoverlapping(self.pixels, self.vram, self.width * self.height);
            }
        } else {
            for y in 0..self.height {
                unsafe {
                    ptr::copy_nonoverlapping(
                        self.pixels.add(y * self.width),
                        self.vram.add(y * self.stride),
                        self.width,
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ProjPt {
    sx: f64,
    sy: f64,
    cz: f64,
}

struct ViewportProj {
    cam_pos: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    ortho: bool,
    ortho_scale: f64,
    focal: f64,
    vcx: f64,
    vcy: f64,
    vx0: usize,
    vy0: usize,
    vx1: usize,
    vy1: usize,
}

impl ViewportProj {
    fn new(cam: &Camera, vx: usize, vy: usize, vw: usize, vh: usize) -> Self {
        let (cam_pos, right, up, forward) = cam.basis();
        let min_dim = (vw.min(vh) as f64).max(64.0);
        let focal = min_dim * 1.15;
        let ortho_scale = focal / cam.dist.max(1.0);
        Self {
            cam_pos,
            right,
            up,
            forward,
            ortho: cam.ortho,
            ortho_scale,
            focal,
            vcx: (vx as f64) + (vw as f64) * 0.5,
            vcy: (vy as f64) + (vh as f64) * 0.5,
            vx0: vx,
            vy0: vy,
            vx1: vx + vw,
            vy1: vy + vh,
        }
    }

    #[inline]
    fn to_cam(&self, p: Vec3) -> Vec3 {
        let d = p - self.cam_pos;
        Vec3::new(d.dot(self.right), d.dot(self.up), d.dot(self.forward))
    }

    #[inline]
    fn project_cam(&self, c: Vec3) -> ProjPt {
        if self.ortho {
            ProjPt {
                sx: self.vcx + c.x * self.ortho_scale,
                sy: self.vcy - c.y * self.ortho_scale,
                cz: c.z,
            }
        } else {
            let z = c.z.max(0.2);
            let inv_z = 1.0 / z;
            ProjPt {
                sx: self.vcx + c.x * inv_z * self.focal,
                sy: self.vcy - c.y * inv_z * self.focal,
                cz: c.z,
            }
        }
    }
}

fn draw_line_3d(
    fb: &mut FrameBuf,
    vp: &ViewportProj,
    a: Vec3,
    b: Vec3,
    rgb: u32,
    depth_bias: f32,
) {
    let mut ca = vp.to_cam(a);
    let mut cb = vp.to_cam(b);

    if !vp.ortho {
        let near = 0.5;
        if ca.z < near && cb.z < near {
            return;
        }
        if ca.z < near {
            let t = (near - ca.z) / (cb.z - ca.z);
            ca = ca.lerp(cb, t);
        } else if cb.z < near {
            let t = (near - cb.z) / (ca.z - cb.z);
            cb = cb.lerp(ca, t);
        }
    }

    let pa = vp.project_cam(ca);
    let pb = vp.project_cam(cb);

    let dx_f = pb.sx - pa.sx;
    let dy_f = pb.sy - pa.sy;
    let steps = (abs_f64(dx_f).max(abs_f64(dy_f)) as usize).clamp(1, 1600);
    let enc = fb.encode_rgb(rgb);

    for s in 0..=steps {
        let t = (s as f64) / (steps as f64);
        let x = (pa.sx + dx_f * t + 0.5) as isize;
        let y = (pa.sy + dy_f * t + 0.5) as isize;
        if x < vp.vx0 as isize || y < vp.vy0 as isize || x >= vp.vx1 as isize || y >= vp.vy1 as isize {
            continue;
        }
        let z = (pa.cz + (pb.cz - pa.cz) * t) as f32 - depth_bias;
        let idx = (y as usize) * fb.width + (x as usize);
        unsafe {
            if z < *fb.zbuf.add(idx) {
                *fb.zbuf.add(idx) = z;
                *fb.pixels.add(idx) = enc;
            }
        }
    }
}

fn shade_color(base: u32, n_world: Vec3, light_dir: Vec3, cam_fwd: Vec3) -> u32 {
    // Two-sided lighting so mirrored or open geometry never goes black
    let mut n = n_world;
    if n.dot(cam_fwd) > 0.0 {
        n = -n;
    }
    let ndotl = n.dot(light_dir).max(0.0);
    let hemi = 0.28 + 0.10 * (n.z * 0.5 + 0.5);
    let intensity = clamp_f64(hemi + 0.68 * ndotl, 0.22, 1.08);

    let r = (((base >> 16) & 0xFF) as f64 * intensity).min(255.0) as u32;
    let g = (((base >> 8) & 0xFF) as f64 * intensity).min(255.0) as u32;
    let b = ((base & 0xFF) as f64 * intensity).min(255.0) as u32;
    (r << 16) | (g << 8) | b
}

#[inline]
fn edge_fn(ax: f64, ay: f64, bx: f64, by: f64, px: f64, py: f64) -> f64 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

fn rasterize_cam_tri(fb: &mut FrameBuf, vp: &ViewportProj, c0: Vec3, c1: Vec3, c2: Vec3, enc_col: u32) {
    let p0 = vp.project_cam(c0);
    let p1 = vp.project_cam(c1);
    let p2 = vp.project_cam(c2);

    let area = edge_fn(p0.sx, p0.sy, p1.sx, p1.sy, p2.sx, p2.sy);
    if abs_f64(area) < 0.25 {
        return;
    }

    let min_x = (p0.sx.min(p1.sx).min(p2.sx) as isize).max(vp.vx0 as isize);
    let max_x = ((p0.sx.max(p1.sx).max(p2.sx) + 1.0) as isize).min(vp.vx1 as isize - 1);
    let min_y = (p0.sy.min(p1.sy).min(p2.sy) as isize).max(vp.vy0 as isize);
    let max_y = ((p0.sy.max(p1.sy).max(p2.sy) + 1.0) as isize).min(vp.vy1 as isize - 1);

    if min_x > max_x || min_y > max_y {
        return;
    }

    let inv_area = 1.0 / area;
    let sign = if area > 0.0 { 1.0 } else { -1.0 };

    for y in min_y..=max_y {
        let py = (y as f64) + 0.5;
        let row = (y as usize) * fb.width;
        for x in min_x..=max_x {
            let px = (x as f64) + 0.5;
            let w0 = edge_fn(p1.sx, p1.sy, p2.sx, p2.sy, px, py);
            let w1 = edge_fn(p2.sx, p2.sy, p0.sx, p0.sy, px, py);
            let w2 = edge_fn(p0.sx, p0.sy, p1.sx, p1.sy, px, py);

            if w0 * sign >= -0.05 && w1 * sign >= -0.05 && w2 * sign >= -0.05 {
                let b0 = w0 * inv_area;
                let b1 = w1 * inv_area;
                let b2 = w2 * inv_area;
                let z = (b0 * p0.cz + b1 * p1.cz + b2 * p2.cz) as f32;
                let idx = row + (x as usize);
                unsafe {
                    if z < *fb.zbuf.add(idx) {
                        *fb.zbuf.add(idx) = z;
                        *fb.pixels.add(idx) = enc_col;
                    }
                }
            }
        }
    }
}

fn draw_shaded_tri(fb: &mut FrameBuf, vp: &ViewportProj, v0: Vec3, v1: Vec3, v2: Vec3, enc_col: u32) {
    let c = [vp.to_cam(v0), vp.to_cam(v1), vp.to_cam(v2)];
    if vp.ortho {
        rasterize_cam_tri(fb, vp, c[0], c[1], c[2], enc_col);
        return;
    }

    let near = 0.5;
    let mut poly = [Vec3::ZERO; 4];
    let mut n = 0usize;
    for i in 0..3 {
        let a = c[i];
        let b = c[(i + 1) % 3];
        let a_in = a.z >= near;
        let b_in = b.z >= near;
        if a_in && b_in {
            poly[n] = b;
            n += 1;
        } else if a_in && !b_in {
            let t = (near - a.z) / (b.z - a.z);
            poly[n] = a.lerp(b, t);
            n += 1;
        } else if !a_in && b_in {
            let t = (near - a.z) / (b.z - a.z);
            poly[n] = a.lerp(b, t);
            n += 1;
            poly[n] = b;
            n += 1;
        }
    }
    if n >= 3 {
        rasterize_cam_tri(fb, vp, poly[0], poly[1], poly[2], enc_col);
    }
    if n == 4 {
        rasterize_cam_tri(fb, vp, poly[0], poly[2], poly[3], enc_col);
    }
}

// ---- Integer / Float ASCII formatting helpers ----

pub fn fmt_i32(mut v: i32, out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let mut pos = 0usize;
    if v < 0 {
        out[pos] = b'-';
        pos += 1;
        v = -v;
    }
    let mut tmp = [0u8; 12];
    let mut n = 0usize;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        let mut x = v as u32;
        while x > 0 && n < 12 {
            tmp[n] = b'0' + (x % 10) as u8;
            x /= 10;
            n += 1;
        }
    }
    while n > 0 && pos < out.len() {
        n -= 1;
        out[pos] = tmp[n];
        pos += 1;
    }
    pos
}

fn append_bytes(dst: &mut [u8], pos: &mut usize, src: &[u8]) {
    for &b in src {
        if *pos < dst.len() {
            dst[*pos] = b;
            *pos += 1;
        }
    }
}

// ---- Syntax Highlighting for OpenSCAD ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScadTokColor {
    Plain,
    Keyword,
    Prim,
    Str,
    Comment,
    Num,
    Punct,
    Ident,
}

fn is_scad_kw(w: &[u8]) -> bool {
    matches!(
        w,
        b"module" | b"function" | b"if" | b"else" | b"for" | b"let"
            | b"true" | b"false" | b"PI" | b"$fn" | b"$t"
            | b"union" | b"difference" | b"intersection"
            | b"translate" | b"rotate" | b"scale" | b"mirror" | b"color"
    )
}

fn is_scad_prim(w: &[u8]) -> bool {
    matches!(
        w,
        b"cube" | b"sphere" | b"cylinder" | b"cone" | b"torus" | b"tesseract"
            | b"sin" | b"cos" | b"tan" | b"sqrt" | b"abs" | b"min" | b"max" | b"pow"
            | b"center" | b"h" | b"r" | b"r1" | b"r2" | b"d" | b"R" | b"size"
    )
}

fn highlight_scad(ed: &EditorState, out: &mut [ScadTokColor; EDITOR_CAP]) {
    let len = ed.len.min(EDITOR_CAP);
    let mut i = 0usize;
    while i < len {
        let b = ed.buf[i];
        if b == b'/' && i + 1 < len && ed.buf[i + 1] == b'/' {
            while i < len && ed.buf[i] != b'\n' {
                out[i] = ScadTokColor::Comment;
                i += 1;
            }
            continue;
        }
        if b == b'"' {
            out[i] = ScadTokColor::Str;
            i += 1;
            while i < len {
                let c = ed.buf[i];
                out[i] = ScadTokColor::Str;
                i += 1;
                if c == b'"' || c == b'\n' {
                    break;
                }
            }
            continue;
        }
        if b.is_ascii_digit() {
            while i < len && (ed.buf[i].is_ascii_digit() || ed.buf[i] == b'.') {
                out[i] = ScadTokColor::Num;
                i += 1;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < len && (ed.buf[i].is_ascii_alphanumeric() || ed.buf[i] == b'_') {
                i += 1;
            }
            let word = &ed.buf[start..i];
            let k = if is_scad_kw(word) {
                ScadTokColor::Keyword
            } else if is_scad_prim(word) {
                ScadTokColor::Prim
            } else {
                ScadTokColor::Ident
            };
            for idx in start..i {
                out[idx] = k;
            }
            continue;
        }
        if b == b'\n' || b == b' ' || b == b'\t' {
            out[i] = ScadTokColor::Plain;
            i += 1;
            continue;
        }
        out[i] = ScadTokColor::Punct;
        i += 1;
    }
}

fn tok_rgb(k: ScadTokColor) -> u32 {
    match k {
        ScadTokColor::Plain => 0x00E2E8F0,
        ScadTokColor::Keyword => 0x00C084FC,
        ScadTokColor::Prim => 0x0038BDF8,
        ScadTokColor::Str => 0x004ADE80,
        ScadTokColor::Comment => 0x0064748B,
        ScadTokColor::Num => 0x00FB923C,
        ScadTokColor::Punct => 0x0094A3B8,
        ScadTokColor::Ident => 0x00F8FAFC,
    }
}

pub fn editor_pane_width(fb_w: usize) -> usize {
    (fb_w * 43) / 100
}

fn draw_editor(
    fb: &mut FrameBuf,
    ed: &EditorState,
    eval: &EvalResult,
    focused: bool,
    tick: u32,
) {
    let pane_w = editor_pane_width(fb.width);
    let pane_y0 = TOP_BAR_H;
    let pane_h = fb.height.saturating_sub(TOP_BAR_H + BOT_BAR_H);

    fb.fill_rect(0, pane_y0, pane_w, pane_h, 0x000B101B);
    let border_col = if focused { 0x0038BDF8 } else { 0x001E293B };
    fb.draw_rect_outline(0, pane_y0, pane_w, pane_h, border_col);

    // Gutter background
    let gutter_w = 34usize;
    fb.fill_rect(1, pane_y0 + 1, gutter_w, pane_h.saturating_sub(2), 0x000F172A);

    let mut tokens = [ScadTokColor::Plain; EDITOR_CAP];
    highlight_scad(ed, &mut tokens);

    let text_x0 = gutter_w + 8;
    let text_y0 = pane_y0 + 8;
    let max_x = pane_w.saturating_sub(6);
    let max_y = pane_y0 + pane_h.saturating_sub(6);
    let cols = ((max_x.saturating_sub(text_x0)) / GLYPH_W).max(1);
    let rows = ((max_y.saturating_sub(text_y0)) / GLYPH_H).max(1);

    let mut row = 0usize;
    let mut col = 0usize;
    let mut cur_row = 0usize;
    let mut cur_col = 0usize;
    let blink = focused && ((tick / 18) % 2 == 0);

    for i in 0..=ed.len {
        if i == ed.cursor {
            cur_row = row;
            cur_col = col;
            if row >= ed.scroll_row && row - ed.scroll_row < rows {
                if col >= ed.scroll_col && col - ed.scroll_col < cols {
                    let vy = text_y0 + (row - ed.scroll_row) * GLYPH_H;
                    let vx = text_x0 + (col - ed.scroll_col) * GLYPH_W;
                    if blink {
                        let cw = if ed.overwrite { GLYPH_W } else { 2 };
                        fb.fill_rect(vx, vy, cw, GLYPH_H, 0x00FACC15);
                    }
                }
            }
        }
        if i == ed.len {
            break;
        }

        let b = ed.buf[i];
        if b == b'\n' {
            if row >= ed.scroll_row && row - ed.scroll_row < rows && col == 0 {
                draw_gutter_num(fb, text_y0 + (row - ed.scroll_row) * GLYPH_H, row, eval);
            }
            row += 1;
            col = 0;
            continue;
        }

        if row >= ed.scroll_row && row - ed.scroll_row < rows {
            let vy = text_y0 + (row - ed.scroll_row) * GLYPH_H;
            if col == 0 {
                draw_gutter_num(fb, vy, row, eval);
            }
            if col >= ed.scroll_col && col - ed.scroll_col < cols {
                let vx = text_x0 + (col - ed.scroll_col) * GLYPH_W;
                let fg = if i == ed.cursor && blink && ed.overwrite {
                    0x000B101B
                } else {
                    tok_rgb(tokens[i])
                };
                fb.draw_char_clipped(vx, vy, b, fg, max_x, max_y);
            }
        }
        col += 1;
    }

    // Bottom status bar for Editor
    let bot_y = fb.height.saturating_sub(BOT_BAR_H);
    fb.fill_rect(0, bot_y, pane_w, BOT_BAR_H, 0x00111827);
    let mut status = [0u8; 48];
    let mut sp = 0usize;
    append_bytes(&mut status, &mut sp, b"Ln ");
    sp += fmt_i32((cur_row + 1) as i32, &mut status[sp..]);
    append_bytes(&mut status, &mut sp, b", Col ");
    sp += fmt_i32((cur_col + 1) as i32, &mut status[sp..]);
    append_bytes(
        &mut status,
        &mut sp,
        if ed.overwrite { b" | OVR" } else { b" | INS" },
    );
    fb.draw_ascii_clipped(10, bot_y + 4, &status[..sp], 0x0094A3B8, pane_w - 4, fb.height);
}

fn draw_gutter_num(fb: &mut FrameBuf, vy: usize, row: usize, eval: &EvalResult) {
    let ln = (row + 1) % 100;
    let is_err = !eval.ok && row == eval.error_line;
    let g_col = if is_err { 0x00EF4444 } else { 0x0064748B };
    fb.draw_char_clipped(8, vy, b'0' + (ln / 10) as u8, g_col, 34, fb.height);
    fb.draw_char_clipped(16, vy, b'0' + (ln % 10) as u8, g_col, 34, fb.height);
}

fn draw_gcode_pane(
    fb: &mut FrameBuf,
    slicer: &SlicerData,
    scroll_row: usize,
    focused: bool,
) {
    let pane_w = editor_pane_width(fb.width);
    let pane_y0 = TOP_BAR_H;
    let pane_h = fb.height.saturating_sub(TOP_BAR_H + BOT_BAR_H);

    fb.fill_rect(0, pane_y0, pane_w, pane_h, 0x000B101B);
    let border_col = if focused { 0x0022C55E } else { 0x001E293B };
    fb.draw_rect_outline(0, pane_y0, pane_w, pane_h, border_col);

    let gutter_w = 42usize;
    fb.fill_rect(1, pane_y0 + 1, gutter_w, pane_h.saturating_sub(2), 0x000F172A);

    let text_x0 = gutter_w + 8;
    let text_y0 = pane_y0 + 8;
    let max_x = pane_w.saturating_sub(6);
    let max_y = pane_y0 + pane_h.saturating_sub(6);
    let cols = ((max_x.saturating_sub(text_x0)) / GLYPH_W).max(1);
    let rows = ((max_y.saturating_sub(text_y0)) / GLYPH_H).max(1);

    let mut row = 0usize;
    let mut i = 0usize;
    let bytes = &slicer.gcode[..slicer.gcode_len];
    while i < bytes.len() {
        let line_start = i;
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
        let line = &bytes[line_start..i];
        if i < bytes.len() && bytes[i] == b'\n' {
            i += 1;
        }

        if row >= scroll_row && row - scroll_row < rows {
            let vy = text_y0 + (row - scroll_row) * GLYPH_H;
            // 4-digit line number
            let ln = (row + 1) % 10000;
            let digits = [
                b'0' + (ln / 1000) as u8,
                b'0' + ((ln / 100) % 10) as u8,
                b'0' + ((ln / 10) % 10) as u8,
                b'0' + (ln % 10) as u8,
            ];
            fb.draw_ascii_clipped(6, vy, &digits, 0x0064748B, gutter_w, max_y);

            let mut in_comment = false;
            for (col, &b) in line.iter().enumerate() {
                if col >= cols {
                    break;
                }
                if b == b';' {
                    in_comment = true;
                }
                let fg = if in_comment {
                    0x0064748B
                } else if col == 0 && (b == b'G' || b == b'M') {
                    0x0038BDF8
                } else if b == b'X' || b == b'Y' || b == b'Z' {
                    0x00FB923C
                } else if b == b'E' || b == b'F' || b == b'S' {
                    0x004ADE80
                } else {
                    0x00E2E8F0
                };
                fb.draw_char_clipped(text_x0 + col * GLYPH_W, vy, b, fg, max_x, max_y);
            }
        }
        row += 1;
        if row >= scroll_row + rows {
            break;
        }
    }

    let bot_y = fb.height.saturating_sub(BOT_BAR_H);
    fb.fill_rect(0, bot_y, pane_w, BOT_BAR_H, 0x00111827);
    let mut status = [0u8; 64];
    let mut sp = 0usize;
    append_bytes(&mut status, &mut sp, b"GCODE ");
    sp += fmt_i32(slicer.gcode_lines as i32, &mut status[sp..]);
    append_bytes(&mut status, &mut sp, b"L | Fil:");
    let fil_m_x100 = (slicer.filament_mm * 0.1 + 0.5) as i32; // in cm
    sp += fmt_i32(fil_m_x100 / 100, &mut status[sp..]);
    append_bytes(&mut status, &mut sp, b".");
    let frac = (fil_m_x100 % 100).abs();
    status[sp] = b'0' + (frac / 10) as u8;
    status[sp + 1] = b'0' + (frac % 10) as u8;
    sp += 2;
    append_bytes(&mut status, &mut sp, b"m | ");
    let mins = (slicer.est_seconds / 60) as i32;
    let secs = (slicer.est_seconds % 60) as i32;
    sp += fmt_i32(mins, &mut status[sp..]);
    append_bytes(&mut status, &mut sp, b"m");
    if secs < 10 {
        append_bytes(&mut status, &mut sp, b"0");
    }
    sp += fmt_i32(secs, &mut status[sp..]);
    append_bytes(&mut status, &mut sp, b"s");
    fb.draw_ascii_clipped(8, bot_y + 4, &status[..sp], 0x004ADE80, pane_w - 4, fb.height);
}

fn draw_viewport_grid_and_axes(fb: &mut FrameBuf, vp: &ViewportProj, cam: &Camera) {
    if cam.show_grid {
        let minor_col = if cam.dark_theme { 0x001B283C } else { 0x00D8D8B8 };
        let major_col = if cam.dark_theme { 0x00283C58 } else { 0x00B8B890 };
        let mut g = -50;
        while g <= 50 {
            let fg = if g == 0 {
                g += 10;
                continue;
            } else if g % 50 == 0 {
                major_col
            } else {
                minor_col
            };
            let gf = g as f64;
            draw_line_3d(fb, vp, Vec3::new(gf, -50.0, 0.0), Vec3::new(gf, 50.0, 0.0), fg, 0.0);
            draw_line_3d(fb, vp, Vec3::new(-50.0, gf, 0.0), Vec3::new(50.0, gf, 0.0), fg, 0.0);
            g += 10;
        }
    }

    if cam.show_axes {
        let dim_x = if cam.dark_theme { 0x00662222 } else { 0x00CC8888 };
        let dim_y = if cam.dark_theme { 0x00226633 } else { 0x0088BB88 };
        let dim_z = if cam.dark_theme { 0x00224477 } else { 0x008899CC };

        draw_line_3d(fb, vp, Vec3::new(-50.0, 0.0, 0.0), Vec3::ZERO, dim_x, 0.0);
        draw_line_3d(fb, vp, Vec3::ZERO, Vec3::new(55.0, 0.0, 0.0), 0x00EF4444, 0.02);

        draw_line_3d(fb, vp, Vec3::new(0.0, -50.0, 0.0), Vec3::ZERO, dim_y, 0.0);
        draw_line_3d(fb, vp, Vec3::ZERO, Vec3::new(0.0, 55.0, 0.0), 0x0022C55E, 0.02);

        draw_line_3d(fb, vp, Vec3::new(0.0, 0.0, -40.0), Vec3::ZERO, dim_z, 0.0);
        draw_line_3d(fb, vp, Vec3::ZERO, Vec3::new(0.0, 0.0, 55.0), 0x003B82F6, 0.02);
    }
}

fn draw_axis_triad(fb: &mut FrameBuf, vp: &ViewportProj) {
    let cx = (vp.vx1.saturating_sub(42)) as f64;
    let cy = (vp.vy1.saturating_sub(42)) as f64;
    let len = 24.0;
    let axes = [
        (Vec3::new(1.0, 0.0, 0.0), 0x00EF4444, b"X" as &[u8]),
        (Vec3::new(0.0, 1.0, 0.0), 0x0022C55E, b"Y"),
        (Vec3::new(0.0, 0.0, 1.0), 0x003B82F6, b"Z"),
    ];
    for (a, col, lbl) in axes {
        let ex = cx + a.dot(vp.right) * len;
        let ey = cy - a.dot(vp.up) * len;
        fb.draw_line_2d_clipped(
            cx as isize,
            cy as isize,
            ex as isize,
            ey as isize,
            col,
            vp.vx0,
            vp.vy0,
            vp.vx1,
            vp.vy1,
        );
        let lx = (cx + a.dot(vp.right) * (len + 8.0) - 3.0).max(vp.vx0 as f64) as usize;
        let ly = (cy - a.dot(vp.up) * (len + 8.0) - 7.0).max(vp.vy0 as f64) as usize;
        fb.draw_ascii_clipped(lx, ly, lbl, col, vp.vx1, vp.vy1);
    }
}

fn draw_help_overlay(fb: &mut FrameBuf, vx: usize, vy: usize, vw: usize, vh: usize) {
    let w = 428usize.min(vw.saturating_sub(16));
    let h = 342usize.min(vh.saturating_sub(16));
    let x0 = vx + (vw.saturating_sub(w)) / 2;
    let y0 = vy + (vh.saturating_sub(h)) / 2;

    fb.fill_rect(x0, y0, w, h, 0x000F172A);
    fb.draw_rect_outline(x0, y0, w, h, 0x0038BDF8);
    fb.fill_rect(x0 + 1, y0 + 1, w - 2, 24, 0x001E293B);
    fb.draw_ascii_clipped(x0 + 12, y0 + 5, b"TESS-SCAD OS KEYBOARD CONTROLS", 0x0038BDF8, x0 + w, y0 + h);

    let lines: [&[u8]; 17] = [
        b"TAB / F6     : Switch View <-> Editor",
        b"F5           : Recompile OpenSCAD script",
        b"F2 / F9      : Cycle built-in CAD presets",
        b"F4 / F7      : Toggle G-Code Slicer / G-Code View",
        b"F1           : Toggle this Help overlay",
        b"",
        b"--- 3D VIEWPORT CONTROLS ---",
        b"Arrows       : Rotate (or Move if Mode=Move)",
        b"Shift+Arrows : Pan / Move camera target",
        b"W / A / S / D: Pan Up/Left/Down/Right (Q/E: Z)",
        b"+ / - / PgUp : Zoom In / Out",
        b"M            : Toggle Arrows (Orbit / Move)",
        b"1..7 / R     : Standard Views / Reset camera",
        b"P / X / G / Z: Ortho | Axes | Grid | Wireframe",
        b"SPACE / C    : Animate $t | Light/Dark theme",
        b"--- SLICER CONTROLS (in F4 Slicer Mode) ---",
        b"[ ] / , .    : Layer -/+1 | -/+5  H:Hgt N:Inf V:Trv",
    ];
    for (idx, line) in lines.iter().enumerate() {
        let ly = y0 + 34 + idx * 17;
        let col = if idx == 6 || idx == 15 { 0x00FACC15 } else { 0x00E2E8F0 };
        fb.draw_ascii_clipped(x0 + 12, ly, line, col, x0 + w - 6, y0 + h - 6);
    }
}

pub fn render_frame(
    fb: &mut FrameBuf,
    mesh: &SceneMesh,
    slicer: &SlicerData,
    slicer_cfg: &SlicerConfig,
    slice_mode: bool,
    preview_layer: usize,
    left_mode: LeftPaneMode,
    gcode_scroll: usize,
    cam: &Camera,
    ed: &EditorState,
    eval: &EvalResult,
    focus: PaneFocus,
    preset_idx: usize,
    show_help: bool,
    mouse_x: usize,
    mouse_y: usize,
    show_mouse: bool,
    tick: u32,
) {
    // 1. Top Bar
    fb.fill_rect(0, 0, fb.width, TOP_BAR_H, 0x00111827);
    fb.fill_rect(0, TOP_BAR_H - 1, fb.width, 1, 0x001E293B);
    fb.draw_ascii(10, 7, b"TESS-SCAD OS", 0x0038BDF8);

    // Preset pill
    let pname = PRESETS[preset_idx % PRESETS.len()].name;
    let px = 118usize;
    fb.fill_rect(px, 4, 146, 22, 0x001E293B);
    fb.draw_ascii_clipped(px + 6, 7, b"F2:", 0x0094A3B8, px + 144, TOP_BAR_H);
    fb.draw_ascii_clipped(px + 30, 7, pname, 0x00FACC15, px + 144, TOP_BAR_H);

    // Focus pill
    let fx = 270usize;
    let (f_bg, f_fg, f_txt) = match focus {
        PaneFocus::Viewport => (0x000E7490, 0x00F8FAFC, b"TAB:VIEW" as &[u8]),
        PaneFocus::Editor => (0x00B45309, 0x00F8FAFC, b"TAB:EDIT" as &[u8]),
    };
    fb.fill_rect(fx, 4, 78, 22, f_bg);
    fb.draw_ascii_clipped(fx + 7, 7, f_txt, f_fg, fx + 76, TOP_BAR_H);

    // Compile / Status pill
    let sx = 354usize;
    if eval.ok {
        fb.fill_rect(sx, 4, 68, 22, 0x0014532D);
        fb.draw_ascii_clipped(sx + 6, 7, b"F5:LIVE", 0x004ADE80, sx + 66, TOP_BAR_H);
    } else {
        fb.fill_rect(sx, 4, 76, 22, 0x007F1D1D);
        let mut eb = [0u8; 12];
        let mut ep = 0usize;
        append_bytes(&mut eb, &mut ep, b"ERR L");
        ep += fmt_i32((eval.error_line + 1) as i32, &mut eb[ep..]);
        fb.draw_ascii_clipped(sx + 5, 7, &eb[..ep], 0x00FCA5A5, sx + 74, TOP_BAR_H);
    }

    // Slicer toggle pill
    let slx = 436usize;
    let (sl_bg, sl_fg) = if slice_mode {
        (0x00C2410C, 0x00FFF7ED)
    } else {
        (0x001E293B, 0x00CBD5E1)
    };
    fb.fill_rect(slx, 4, 78, 22, sl_bg);
    fb.draw_ascii_clipped(slx + 6, 7, b"F4:SLICE", sl_fg, slx + 76, TOP_BAR_H);

    // G-Code pane toggle pill
    if fb.width >= 680 {
        let gx = 520usize;
        let (g_bg, g_fg) = if left_mode == LeftPaneMode::GcodeViewer {
            (0x0015803D, 0x00F0FDF4)
        } else {
            (0x001E293B, 0x00CBD5E1)
        };
        fb.fill_rect(gx, 4, 78, 22, g_bg);
        fb.draw_ascii_clipped(gx + 6, 7, b"F7:GCODE", g_fg, gx + 76, TOP_BAR_H);
    }

    // Help pill on right of top bar
    if fb.width > 640 {
        let hx = fb.width.saturating_sub(76);
        fb.fill_rect(hx, 4, 68, 22, 0x001E293B);
        fb.draw_ascii_clipped(hx + 6, 7, b"F1:Help", 0x00CBD5E1, fb.width, TOP_BAR_H);
    }

    // 2. Left Pane (SCAD Editor or G-Code Viewer)
    match left_mode {
        LeftPaneMode::ScadEditor => draw_editor(fb, ed, eval, focus == PaneFocus::Editor, tick),
        LeftPaneMode::GcodeViewer => draw_gcode_pane(fb, slicer, gcode_scroll, focus == PaneFocus::Editor),
    }

    // 3. 3D OpenSCAD / Slicer Viewport (Right)
    let pane_w = editor_pane_width(fb.width);
    let vx = pane_w + 2;
    let vy = TOP_BAR_H;
    let vw = fb.width.saturating_sub(vx);
    let vh = fb.height.saturating_sub(TOP_BAR_H + BOT_BAR_H);

    let vp_bg = if cam.dark_theme { 0x000A111D } else { 0x00FFFFE5 };
    fb.clear_viewport_depth(vx, vy, vw, vh, vp_bg);

    let vp = ViewportProj::new(cam, vx, vy, vw, vh);
    draw_viewport_grid_and_axes(fb, &vp, cam);

    if slice_mode {
        // Optional subtle wireframe ghost of original CAD mesh when Wireframe or SolidEdges? Keep faint outline in Wireframe mode
        if cam.render_mode == RenderMode::Wireframe {
            let ghost_col = if cam.dark_theme { 0x001E293B } else { 0x00CBD5E1 };
            for i in 0..mesh.tri_count {
                let tri = &mesh.tris[i];
                if (tri.edge_mask & 1) != 0 { draw_line_3d(fb, &vp, tri.v[0], tri.v[1], ghost_col, 0.0); }
                if (tri.edge_mask & 2) != 0 { draw_line_3d(fb, &vp, tri.v[1], tri.v[2], ghost_col, 0.0); }
                if (tri.edge_mask & 4) != 0 { draw_line_3d(fb, &vp, tri.v[2], tri.v[0], ghost_col, 0.0); }
            }
        }

        let max_lyr = preview_layer.min(slicer.layer_count);
        for i in 0..slicer.move_count {
            let m = &slicer.moves[i];
            let lyr1 = (m.layer as usize) + 1;
            if lyr1 > max_lyr {
                continue;
            }
            if m.kind == MoveKind::Travel && !slicer_cfg.show_travel {
                continue;
            }
            let is_top = lyr1 == max_lyr;
            let col = match (m.kind, is_top) {
                (MoveKind::Perimeter, true) => 0x00FB923C,  // bright orange
                (MoveKind::Perimeter, false) => 0x00B45309, // warm amber
                (MoveKind::Infill, true) => 0x0022D3EE,     // bright cyan
                (MoveKind::Infill, false) => 0x000E7490,    // deep teal
                (MoveKind::Travel, true) => 0x00E879F9,     // bright magenta
                (MoveKind::Travel, false) => 0x006B21A8,    // dim purple
            };
            draw_line_3d(
                fb,
                &vp,
                Vec3::new(m.ax as f64, m.ay as f64, m.az as f64),
                Vec3::new(m.bx as f64, m.by as f64, m.bz as f64),
                col,
                if is_top { 0.12 } else { 0.05 },
            );
        }
    } else {
        let light_dir = (vp.right * 0.42 + vp.up * 0.65 - vp.forward * 0.68).normalize();
        let edge_col_rgb = if cam.dark_theme { 0x00090E17 } else { 0x001E293B };

        if cam.render_mode != RenderMode::Wireframe {
            for i in 0..mesh.tri_count {
                let tri = &mesh.tris[i];
                let lit = shade_color(tri.color, tri.n, light_dir, vp.forward);
                let enc = fb.encode_rgb(lit);
                draw_shaded_tri(fb, &vp, tri.v[0], tri.v[1], tri.v[2], enc);
            }
        }

        if cam.render_mode != RenderMode::Solid {
            for i in 0..mesh.tri_count {
                let tri = &mesh.tris[i];
                let col = if cam.render_mode == RenderMode::Wireframe {
                    tri.color
                } else {
                    edge_col_rgb
                };
                if (tri.edge_mask & 1) != 0 {
                    draw_line_3d(fb, &vp, tri.v[0], tri.v[1], col, 0.08);
                }
                if (tri.edge_mask & 2) != 0 {
                    draw_line_3d(fb, &vp, tri.v[1], tri.v[2], col, 0.08);
                }
                if (tri.edge_mask & 4) != 0 {
                    draw_line_3d(fb, &vp, tri.v[2], tri.v[0], col, 0.08);
                }
            }
        }

        // Draw explicit 3D wireframe lines (e.g. tesseract() 4D hypercube edges)
        for i in 0..mesh.line_count {
            let ln = &mesh.lines[i];
            draw_line_3d(fb, &vp, ln.a, ln.b, ln.color, 0.08);
        }
    }

    draw_axis_triad(fb, &vp);

    // Viewport top HUD overlay
    let mut hud = [0u8; 72];
    let mut hp = 0usize;
    append_bytes(&mut hud, &mut hp, b"Yaw:");
    hp += fmt_i32(cam.yaw as i32, &mut hud[hp..]);
    append_bytes(&mut hud, &mut hp, b" Pit:");
    hp += fmt_i32(cam.pitch as i32, &mut hud[hp..]);
    append_bytes(&mut hud, &mut hp, b" Dst:");
    hp += fmt_i32(cam.dist as i32, &mut hud[hp..]);
    append_bytes(
        &mut hud,
        &mut hp,
        if cam.ortho { b" [ORTHO]" } else { b" [PERSP]" },
    );
    append_bytes(
        &mut hud,
        &mut hp,
        match cam.arrow_mode {
            ArrowMode::Orbit => b" [ARR:ROT]",
            ArrowMode::Move => b" [ARR:MOV]",
        },
    );
    let hud_fg = if cam.dark_theme { 0x00CBD5E1 } else { 0x001E293B };
    fb.draw_ascii_clipped(vx + 8, vy + 6, &hud[..hp], hud_fg, vx + vw - 4, vy + vh);

    if slice_mode {
        let mut shud = [0u8; 72];
        let mut shp = 0usize;
        append_bytes(&mut shud, &mut shp, b"SLICE Lyr:");
        shp += fmt_i32(preview_layer.min(slicer.layer_count) as i32, &mut shud[shp..]);
        append_bytes(&mut shud, &mut shp, b"/");
        shp += fmt_i32(slicer.layer_count as i32, &mut shud[shp..]);
        append_bytes(&mut shud, &mut shp, b" H:");
        let lh10 = (slicer_cfg.layer_height * 10.0 + 0.5) as i32;
        shp += fmt_i32(lh10 / 10, &mut shud[shp..]);
        append_bytes(&mut shud, &mut shp, b".");
        shp += fmt_i32(lh10 % 10, &mut shud[shp..]);
        append_bytes(&mut shud, &mut shp, b"mm Inf:");
        shp += fmt_i32(slicer_cfg.infill_pct as i32, &mut shud[shp..]);
        append_bytes(&mut shud, &mut shp, b"%");
        if slicer_cfg.show_travel {
            append_bytes(&mut shud, &mut shp, b" [TRV]");
        }
        fb.draw_ascii_clipped(vx + 8, vy + 24, &shud[..shp], 0x00FB923C, vx + vw - 4, vy + vh);
    }

    // Error message banner in viewport if script has syntax/eval error
    if !eval.ok && eval.error_msg_len > 0 {
        let ey = if slice_mode { vy + 44 } else { vy + 26 };
        fb.fill_rect(vx + 8, ey, vw.saturating_sub(16), 22, 0x007F1D1D);
        fb.draw_ascii_clipped(
            vx + 14,
            ey + 3,
            &eval.error_msg[..eval.error_msg_len],
            0x00FECACA,
            vx + vw - 10,
            vy + vh,
        );
    }

    // Viewport border highlight when focused
    let vp_border = if focus == PaneFocus::Viewport {
        0x0038BDF8
    } else {
        0x001E293B
    };
    fb.draw_rect_outline(vx, vy, vw, vh, vp_border);

    // Splitter
    fb.fill_rect(pane_w, vy, 2, vh, 0x00243B53);

    // Viewport bottom keybind strip
    let bot_y = fb.height.saturating_sub(BOT_BAR_H);
    fb.fill_rect(pane_w, bot_y, fb.width.saturating_sub(pane_w), BOT_BAR_H, 0x000F172A);
    let hint = if slice_mode {
        b"[ ]:Layer , .:5Lyr \\:All H:Hgt N:Inf V:Trv F7:GCode F4:CAD" as &[u8]
    } else {
        match (focus, cam.arrow_mode) {
            (PaneFocus::Viewport, ArrowMode::Orbit) => {
                b"Arr:Rot Sh+Arr/WASD:Mov +/-:Zm M:Mode 1-7:Vw F4:Slice Tab:Ed" as &[u8]
            }
            (PaneFocus::Viewport, ArrowMode::Move) => {
                b"Arr/WASD:Move +/-:Zoom M:Mode(Rot) 1-7:Vw F4:Slice Tab:Ed" as &[u8]
            }
            (PaneFocus::Editor, _) => {
                b"Arrows:Cursor Alt+Arr:Rot Esc/Tab:View F4:Slice F2:Preset" as &[u8]
            }
        }
    };
    fb.draw_ascii_clipped(vx + 6, bot_y + 4, hint, 0x0094A3B8, fb.width - 4, fb.height);

    if show_help {
        draw_help_overlay(fb, vx, vy, vw, vh);
    }

    if show_mouse {
        draw_cursor_arrow(fb, mouse_x as isize, mouse_y as isize);
    }

    fb.present();
}

fn draw_cursor_arrow(fb: &mut FrameBuf, x: isize, y: isize) {
    let rows: [&[u8]; 12] = [
        b"#",
        b"##",
        b"#.#",
        b"#..#",
        b"#...#",
        b"#....#",
        b"#.....#",
        b"#......#",
        b"#...####",
        b"#..#",
        b"#.#",
        b"##",
    ];
    for (dy, r) in rows.iter().enumerate() {
        for (dx, &c) in r.iter().enumerate() {
            let col = if c == b'#' { 0x000F172A } else { 0x00F8FAFC };
            fb.put_px(x + dx as isize, y + dy as isize, col);
        }
    }
}
