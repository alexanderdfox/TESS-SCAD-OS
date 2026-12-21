use crate::csg::SceneMesh;
use crate::math::{abs_f64, cos_deg, sin_deg, sqrt_f64, Vec3};

pub const MAX_SLICE_MOVES: usize = 24576;
pub const MAX_LAYER_SEGS: usize = 4096;
pub const GCODE_CAP: usize = 65536;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MoveKind {
    Travel = 0,
    Perimeter = 1,
    Infill = 2,
}

#[derive(Clone, Copy)]
pub struct SliceMove {
    pub ax: f32,
    pub ay: f32,
    pub az: f32,
    pub bx: f32,
    pub by: f32,
    pub bz: f32,
    pub layer: u16,
    pub kind: MoveKind,
}

#[derive(Clone, Copy)]
pub struct Seg2D {
    pub ax: f64,
    pub ay: f64,
    pub bx: f64,
    pub by: f64,
    pub used: bool,
}

#[derive(Clone, Copy)]
pub struct SlicerConfig {
    pub layer_height: f64,
    pub infill_pct: u8,
    pub show_travel: bool,
    pub nozzle_temp: i32,
    pub bed_temp: i32,
    pub bed_cx: f64,
    pub bed_cy: f64,
}

impl SlicerConfig {
    pub const fn default_cfg() -> Self {
        Self {
            layer_height: 1.0,
            infill_pct: 25,
            show_travel: false,
            nozzle_temp: 205,
            bed_temp: 60,
            bed_cx: 110.0,
            bed_cy: 110.0,
        }
    }

    pub fn infill_spacing(&self) -> f64 {
        match self.infill_pct {
            15 => 4.0,
            25 => 2.6,
            40 => 1.7,
            60 => 1.15,
            _ => 2.6,
        }
    }
}

pub struct SlicerData {
    pub moves: [SliceMove; MAX_SLICE_MOVES],
    pub move_count: usize,
    pub gcode: [u8; GCODE_CAP],
    pub gcode_len: usize,
    pub gcode_lines: usize,
    pub layer_count: usize,
    pub filament_mm: f64,
    pub est_seconds: u32,
    pub z_base: f64,
    segs: [Seg2D; MAX_LAYER_SEGS],
}

fn push_bytes(dst: &mut [u8], pos: &mut usize, src: &[u8]) {
    for &b in src {
        if *pos < dst.len() {
            dst[*pos] = b;
            *pos += 1;
        }
    }
}

fn push_i32(dst: &mut [u8], pos: &mut usize, mut v: i32) {
    if v < 0 {
        push_bytes(dst, pos, b"-");
        v = -v;
    }
    let mut tmp = [0u8; 12];
    let mut n = 0usize;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        let mut u = v as u32;
        while u > 0 && n < 12 {
            tmp[n] = b'0' + (u % 10) as u8;
            u /= 10;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        push_bytes(dst, pos, &[tmp[n]]);
    }
}

fn push_fixed2(dst: &mut [u8], pos: &mut usize, val: f64) {
    let scaled = if val >= 0.0 {
        (val * 100.0 + 0.5) as i32
    } else {
        -(((-val) * 100.0 + 0.5) as i32)
    };
    if scaled < 0 {
        push_bytes(dst, pos, b"-");
    }
    let abs_s = if scaled < 0 { -scaled } else { scaled };
    let whole = abs_s / 100;
    let frac = abs_s % 100;
    push_i32(dst, pos, whole);
    push_bytes(dst, pos, &[b'.', b'0' + (frac / 10) as u8, b'0' + (frac % 10) as u8]);
}

fn push_fixed4(dst: &mut [u8], pos: &mut usize, val: f64) {
    let scaled = if val >= 0.0 {
        (val * 10000.0 + 0.5) as i64
    } else {
        -(((-val) * 10000.0 + 0.5) as i64)
    };
    if scaled < 0 {
        push_bytes(dst, pos, b"-");
    }
    let abs_s = if scaled < 0 { -scaled } else { scaled };
    let whole = (abs_s / 10000) as i32;
    let frac = (abs_s % 10000) as i32;
    push_i32(dst, pos, whole);
    push_bytes(
        dst,
        pos,
        &[
            b'.',
            b'0' + ((frac / 1000) % 10) as u8,
            b'0' + ((frac / 100) % 10) as u8,
            b'0' + ((frac / 10) % 10) as u8,
            b'0' + (frac % 10) as u8,
        ],
    );
}

#[inline]
fn nudge_d(z: f64, plane_z: f64) -> f64 {
    let d = z - plane_z;
    if abs_f64(d) < 1e-6 {
        1e-6
    } else {
        d
    }
}

fn emit_move(
    slicer: &mut SlicerData,
    ax: f64,
    ay: f64,
    az: f64,
    bx: f64,
    by: f64,
    bz: f64,
    layer: u16,
    kind: MoveKind,
) {
    if slicer.move_count >= MAX_SLICE_MOVES {
        return;
    }
    slicer.moves[slicer.move_count] = SliceMove {
        ax: ax as f32,
        ay: ay as f32,
        az: az as f32,
        bx: bx as f32,
        by: by as f32,
        bz: bz as f32,
        layer,
        kind,
    };
    slicer.move_count += 1;
}

fn emit_gcode_line_count(slicer: &mut SlicerData, pos: &mut usize, line_bytes: &[u8]) {
    if *pos + line_bytes.len() + 1 < GCODE_CAP {
        push_bytes(&mut slicer.gcode, pos, line_bytes);
        slicer.gcode_lines += 1;
    }
}

pub fn slice_mesh(mesh: &SceneMesh, cfg: &SlicerConfig, slicer: &mut SlicerData) {
    slicer.move_count = 0;
    slicer.gcode_len = 0;
    slicer.gcode_lines = 0;
    slicer.layer_count = 0;
    slicer.filament_mm = 0.0;
    slicer.est_seconds = 0;

    if mesh.tri_count == 0 || !mesh.has_bounds {
        let mut p = 0usize;
        emit_gcode_line_count(slicer, &mut p, b"; No solid mesh to slice\n");
        slicer.gcode_len = p;
        return;
    }

    let z_min = mesh.bounds_min.z;
    let z_max = mesh.bounds_max.z;
    slicer.z_base = z_min;
    let height = (z_max - z_min).max(0.0);
    let lh = cfg.layer_height.clamp(0.2, 4.0);
    let num_layers = ((height / lh) as usize).clamp(1, 160);
    slicer.layer_count = num_layers;

    let mut gp = 0usize;
    // Header
    push_bytes(&mut slicer.gcode, &mut gp, b"; TESS-SCAD OS G-Code Slicer\n; Layer height: ");
    push_fixed2(&mut slicer.gcode, &mut gp, lh);
    push_bytes(&mut slicer.gcode, &mut gp, b" mm | Infill: ");
    push_i32(&mut slicer.gcode, &mut gp, cfg.infill_pct as i32);
    push_bytes(&mut slicer.gcode, &mut gp, b"%\n");
    slicer.gcode_lines += 2;

    emit_gcode_line_count(slicer, &mut gp, b"G21 ; millimeters\n");
    emit_gcode_line_count(slicer, &mut gp, b"G90 ; absolute positioning\n");
    emit_gcode_line_count(slicer, &mut gp, b"M82 ; absolute extrusion\n");

    push_bytes(&mut slicer.gcode, &mut gp, b"M104 S");
    push_i32(&mut slicer.gcode, &mut gp, cfg.nozzle_temp);
    push_bytes(&mut slicer.gcode, &mut gp, b" ; set nozzle temp\n");
    slicer.gcode_lines += 1;

    push_bytes(&mut slicer.gcode, &mut gp, b"M140 S");
    push_i32(&mut slicer.gcode, &mut gp, cfg.bed_temp);
    push_bytes(&mut slicer.gcode, &mut gp, b" ; set bed temp\n");
    slicer.gcode_lines += 1;

    emit_gcode_line_count(slicer, &mut gp, b"G28 ; home all axes\n");

    push_bytes(&mut slicer.gcode, &mut gp, b"M109 S");
    push_i32(&mut slicer.gcode, &mut gp, cfg.nozzle_temp);
    push_bytes(&mut slicer.gcode, &mut gp, b" ; wait nozzle\n");
    slicer.gcode_lines += 1;

    emit_gcode_line_count(slicer, &mut gp, b"G92 E0\n");

    let mut cur_x = 0.0f64;
    let mut cur_y = 0.0f64;
    let mut cur_z = z_min;
    let mut has_pos = false;
    let mut total_e = 0.0f64;
    let mut total_time_s = 12.0f64;
    let e_per_mm = 0.042 * (lh / 1.0);
    let spacing = cfg.infill_spacing();

    for layer_idx in 0..num_layers {
        let z_slice = z_min + ((layer_idx as f64) + 0.5) * lh;
        let z_print = ((layer_idx + 1) as f64) * lh;
        if z_slice > z_max + 1e-6 {
            break;
        }

        // 1. Intersect mesh triangles with horizontal plane z = z_slice
        let mut seg_cnt = 0usize;
        for ti in 0..mesh.tri_count {
            if seg_cnt >= MAX_LAYER_SEGS {
                break;
            }
            let tri = &mesh.tris[ti];
            let v0 = tri.v[0];
            let v1 = tri.v[1];
            let v2 = tri.v[2];

            let min_tz = v0.z.min(v1.z).min(v2.z);
            let max_tz = v0.z.max(v1.z).max(v2.z);
            if z_slice < min_tz - 1e-5 || z_slice > max_tz + 1e-5 {
                continue;
            }

            let d0 = nudge_d(v0.z, z_slice);
            let d1 = nudge_d(v1.z, z_slice);
            let d2 = nudge_d(v2.z, z_slice);

            let verts = [v0, v1, v2];
            let ds = [d0, d1, d2];
            let mut hits = [Vec3::ZERO; 2];
            let mut hc = 0usize;

            for e in 0..3 {
                let n = (e + 1) % 3;
                if (ds[e] > 0.0) != (ds[n] > 0.0) {
                    let t = ds[e] / (ds[e] - ds[n]);
                    if hc < 2 {
                        hits[hc] = verts[e].lerp(verts[n], t);
                        hc += 1;
                    }
                }
            }

            if hc == 2 {
                let dx = hits[1].x - hits[0].x;
                let dy = hits[1].y - hits[0].y;
                if dx * dx + dy * dy > 1e-6 {
                    slicer.segs[seg_cnt] = Seg2D {
                        ax: hits[0].x,
                        ay: hits[0].y,
                        bx: hits[1].x,
                        by: hits[1].y,
                        used: false,
                    };
                    seg_cnt += 1;
                }
            }
        }

        if seg_cnt == 0 {
            continue;
        }

        // G-code layer marker + Z lift
        if gp + 64 < GCODE_CAP {
            push_bytes(&mut slicer.gcode, &mut gp, b"\n;LAYER:");
            push_i32(&mut slicer.gcode, &mut gp, layer_idx as i32);
            push_bytes(&mut slicer.gcode, &mut gp, b"\nG0 Z");
            push_fixed2(&mut slicer.gcode, &mut gp, z_print);
            push_bytes(&mut slicer.gcode, &mut gp, b" F1200\n;TYPE:WALL-OUTER\n");
            slicer.gcode_lines += 4;
        }
        cur_z = z_slice;

        // 2. Chain perimeter segments greedily for smooth continuous walls
        let mut remaining = seg_cnt;
        while remaining > 0 {
            // Find nearest unused segment start to (cur_x, cur_y)
            let mut best_idx = 0usize;
            let mut best_rev = false;
            let mut best_d2 = 1e30f64;

            for i in 0..seg_cnt {
                if slicer.segs[i].used {
                    continue;
                }
                if !has_pos {
                    best_idx = i;
                    best_rev = false;
                    break;
                }
                let s = slicer.segs[i];
                let d2_a = (s.ax - cur_x) * (s.ax - cur_x) + (s.ay - cur_y) * (s.ay - cur_y);
                let d2_b = (s.bx - cur_x) * (s.bx - cur_x) + (s.by - cur_y) * (s.by - cur_y);
                if d2_a < best_d2 {
                    best_d2 = d2_a;
                    best_idx = i;
                    best_rev = false;
                }
                if d2_b < best_d2 {
                    best_d2 = d2_b;
                    best_idx = i;
                    best_rev = true;
                }
            }

            let first = slicer.segs[best_idx];
            slicer.segs[best_idx].used = true;
            remaining -= 1;

            let (mut sx, mut sy, mut ex, mut ey) = if best_rev {
                (first.bx, first.by, first.ax, first.ay)
            } else {
                (first.ax, first.ay, first.bx, first.by)
            };

            if has_pos {
                let hop_d = sqrt_f64((sx - cur_x) * (sx - cur_x) + (sy - cur_y) * (sy - cur_y));
                if hop_d > 0.12 {
                    emit_move(slicer, cur_x, cur_y, cur_z, sx, sy, z_slice, layer_idx as u16, MoveKind::Travel);
                    total_time_s += hop_d / 90.0;
                    if gp + 48 < GCODE_CAP {
                        push_bytes(&mut slicer.gcode, &mut gp, b"G0 X");
                        push_fixed2(&mut slicer.gcode, &mut gp, sx + cfg.bed_cx);
                        push_bytes(&mut slicer.gcode, &mut gp, b" Y");
                        push_fixed2(&mut slicer.gcode, &mut gp, sy + cfg.bed_cy);
                        push_bytes(&mut slicer.gcode, &mut gp, b" F6000\n");
                        slicer.gcode_lines += 1;
                    }
                }
            } else if gp + 48 < GCODE_CAP {
                push_bytes(&mut slicer.gcode, &mut gp, b"G0 X");
                push_fixed2(&mut slicer.gcode, &mut gp, sx + cfg.bed_cx);
                push_bytes(&mut slicer.gcode, &mut gp, b" Y");
                push_fixed2(&mut slicer.gcode, &mut gp, sy + cfg.bed_cy);
                push_bytes(&mut slicer.gcode, &mut gp, b" F6000\n");
                slicer.gcode_lines += 1;
            }
            has_pos = true;

            // Emit chain
            loop {
                let len = sqrt_f64((ex - sx) * (ex - sx) + (ey - sy) * (ey - sy));
                total_e += len * e_per_mm;
                total_time_s += len / 32.0;
                emit_move(slicer, sx, sy, z_slice, ex, ey, z_slice, layer_idx as u16, MoveKind::Perimeter);
                if gp + 56 < GCODE_CAP {
                    push_bytes(&mut slicer.gcode, &mut gp, b"G1 X");
                    push_fixed2(&mut slicer.gcode, &mut gp, ex + cfg.bed_cx);
                    push_bytes(&mut slicer.gcode, &mut gp, b" Y");
                    push_fixed2(&mut slicer.gcode, &mut gp, ey + cfg.bed_cy);
                    push_bytes(&mut slicer.gcode, &mut gp, b" E");
                    push_fixed4(&mut slicer.gcode, &mut gp, total_e);
                    push_bytes(&mut slicer.gcode, &mut gp, b" F1800\n");
                    slicer.gcode_lines += 1;
                }
                cur_x = ex;
                cur_y = ey;

                // Look for next connected segment within 0.08 mm
                let mut next_idx = None;
                let mut next_rev = false;
                let mut best_conn = 0.0064f64;
                for i in 0..seg_cnt {
                    if slicer.segs[i].used {
                        continue;
                    }
                    let s = slicer.segs[i];
                    let da = (s.ax - cur_x) * (s.ax - cur_x) + (s.ay - cur_y) * (s.ay - cur_y);
                    if da < best_conn {
                        best_conn = da;
                        next_idx = Some(i);
                        next_rev = false;
                    }
                    let db = (s.bx - cur_x) * (s.bx - cur_x) + (s.by - cur_y) * (s.by - cur_y);
                    if db < best_conn {
                        best_conn = db;
                        next_idx = Some(i);
                        next_rev = true;
                    }
                }

                if let Some(ni) = next_idx {
                    let ns = slicer.segs[ni];
                    slicer.segs[ni].used = true;
                    remaining -= 1;
                    if next_rev {
                        sx = ns.bx;
                        sy = ns.by;
                        ex = ns.ax;
                        ey = ns.ay;
                    } else {
                        sx = ns.ax;
                        sy = ns.ay;
                        ex = ns.bx;
                        ey = ns.by;
                    }
                } else {
                    break;
                }
            }
        }

        // 3. Rectilinear +-45deg scanline infill via even-odd rule
        let angle = if layer_idx % 2 == 0 { 45.0 } else { -45.0 };
        let c_neg = cos_deg(-angle);
        let s_neg = sin_deg(-angle);
        let c_pos = cos_deg(angle);
        let s_pos = sin_deg(angle);

        let mut min_ry = 1e30f64;
        let mut max_ry = -1e30f64;
        for i in 0..seg_cnt {
            let s = slicer.segs[i];
            let ry0 = s.ax * s_neg + s.ay * c_neg;
            let ry1 = s.bx * s_neg + s.by * c_neg;
            if ry0 < min_ry { min_ry = ry0; }
            if ry1 < min_ry { min_ry = ry1; }
            if ry0 > max_ry { max_ry = ry0; }
            if ry1 > max_ry { max_ry = ry1; }
        }

        if gp + 24 < GCODE_CAP {
            push_bytes(&mut slicer.gcode, &mut gp, b";TYPE:FILL\n");
            slicer.gcode_lines += 1;
        }

        let mut scan_y = min_ry + spacing * 0.5;
        let mut row_idx = 0usize;
        let mut xs = [0.0f64; 256];

        while scan_y < max_ry {
            let mut hit_cnt = 0usize;
            for i in 0..seg_cnt {
                let s = slicer.segs[i];
                let ax = s.ax * c_neg - s.ay * s_neg;
                let ay = s.ax * s_neg + s.ay * c_neg;
                let bx = s.bx * c_neg - s.by * s_neg;
                let by = s.bx * s_neg + s.by * c_neg;

                if (ay <= scan_y && by > scan_y) || (by <= scan_y && ay > scan_y) {
                    let denom = by - ay;
                    if abs_f64(denom) > 1e-12 && hit_cnt < xs.len() {
                        let t = (scan_y - ay) / denom;
                        xs[hit_cnt] = ax + t * (bx - ax);
                        hit_cnt += 1;
                    }
                }
            }

            // Insertion sort xs[0..hit_cnt]
            for i in 1..hit_cnt {
                let key = xs[i];
                let mut j = i;
                while j > 0 && xs[j - 1] > key {
                    xs[j] = xs[j - 1];
                    j -= 1;
                }
                xs[j] = key;
            }

            let mut k = 0usize;
            while k + 1 < hit_cnt {
                let x0 = xs[k] + 0.25;
                let x1 = xs[k + 1] - 0.25;
                if x1 - x0 > 0.45 {
                    let (ra, rb) = if row_idx % 2 == 1 { (x1, x0) } else { (x0, x1) };
                    let wx0 = ra * c_pos - scan_y * s_pos;
                    let wy0 = ra * s_pos + scan_y * c_pos;
                    let wx1 = rb * c_pos - scan_y * s_pos;
                    let wy1 = rb * s_pos + scan_y * c_pos;

                    let hop = sqrt_f64((wx0 - cur_x) * (wx0 - cur_x) + (wy0 - cur_y) * (wy0 - cur_y));
                    if hop > 0.15 {
                        emit_move(slicer, cur_x, cur_y, z_slice, wx0, wy0, z_slice, layer_idx as u16, MoveKind::Travel);
                        total_time_s += hop / 90.0;
                        if gp + 48 < GCODE_CAP {
                            push_bytes(&mut slicer.gcode, &mut gp, b"G0 X");
                            push_fixed2(&mut slicer.gcode, &mut gp, wx0 + cfg.bed_cx);
                            push_bytes(&mut slicer.gcode, &mut gp, b" Y");
                            push_fixed2(&mut slicer.gcode, &mut gp, wy0 + cfg.bed_cy);
                            push_bytes(&mut slicer.gcode, &mut gp, b" F6000\n");
                            slicer.gcode_lines += 1;
                        }
                    }

                    let seg_len = sqrt_f64((wx1 - wx0) * (wx1 - wx0) + (wy1 - wy0) * (wy1 - wy0));
                    total_e += seg_len * e_per_mm;
                    total_time_s += seg_len / 42.0;
                    emit_move(slicer, wx0, wy0, z_slice, wx1, wy1, z_slice, layer_idx as u16, MoveKind::Infill);
                    if gp + 56 < GCODE_CAP {
                        push_bytes(&mut slicer.gcode, &mut gp, b"G1 X");
                        push_fixed2(&mut slicer.gcode, &mut gp, wx1 + cfg.bed_cx);
                        push_bytes(&mut slicer.gcode, &mut gp, b" Y");
                        push_fixed2(&mut slicer.gcode, &mut gp, wy1 + cfg.bed_cy);
                        push_bytes(&mut slicer.gcode, &mut gp, b" E");
                        push_fixed4(&mut slicer.gcode, &mut gp, total_e);
                        push_bytes(&mut slicer.gcode, &mut gp, b" F2400\n");
                        slicer.gcode_lines += 1;
                    }
                    cur_x = wx1;
                    cur_y = wy1;
                }
                k += 2;
            }

            scan_y += spacing;
            row_idx += 1;
        }
    }

    emit_gcode_line_count(slicer, &mut gp, b"\n; End G-code\n");
    emit_gcode_line_count(slicer, &mut gp, b"M104 S0 ; nozzle off\n");
    emit_gcode_line_count(slicer, &mut gp, b"M140 S0 ; bed off\n");
    emit_gcode_line_count(slicer, &mut gp, b"G28 X0 ; home X\n");
    emit_gcode_line_count(slicer, &mut gp, b"M84 ; disable steppers\n");

    slicer.gcode_len = gp;
    slicer.filament_mm = total_e;
    slicer.est_seconds = total_time_s as u32;
}
