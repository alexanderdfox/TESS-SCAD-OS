use crate::math::{abs_f64, sin_cos_rad, Mat4, Vec3, TAU};

pub const MAX_SCENE_TRIS: usize = 20000;
pub const MAX_SCENE_LINES: usize = 1024;
pub const MAX_CSG_POLYS: usize = 24576;
pub const MAX_BSP_NODES: usize = 16384;
const MAX_BSP_DEPTH: usize = 48;
const CSG_EPS: f64 = 1e-5;

#[derive(Clone, Copy)]
pub struct Tri {
    pub v: [Vec3; 3],
    pub n: Vec3,
    pub color: u32,
    /// Bits 0,1,2 correspond to edges (0-1), (1-2), (2-0) being real CAD boundary edges.
    pub edge_mask: u8,
}

#[derive(Clone, Copy)]
pub struct Line3D {
    pub a: Vec3,
    pub b: Vec3,
    pub color: u32,
}

pub struct SceneMesh {
    pub tris: [Tri; MAX_SCENE_TRIS],
    pub tri_count: usize,
    pub lines: [Line3D; MAX_SCENE_LINES],
    pub line_count: usize,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    pub has_bounds: bool,
}

impl SceneMesh {
    pub fn reset(&mut self) {
        self.tri_count = 0;
        self.line_count = 0;
        self.bounds_min = Vec3::ZERO;
        self.bounds_max = Vec3::ZERO;
        self.has_bounds = false;
    }

    fn expand_bounds(&mut self, p: Vec3) {
        if !self.has_bounds {
            self.bounds_min = p;
            self.bounds_max = p;
            self.has_bounds = true;
        } else {
            if p.x < self.bounds_min.x { self.bounds_min.x = p.x; }
            if p.y < self.bounds_min.y { self.bounds_min.y = p.y; }
            if p.z < self.bounds_min.z { self.bounds_min.z = p.z; }
            if p.x > self.bounds_max.x { self.bounds_max.x = p.x; }
            if p.y > self.bounds_max.y { self.bounds_max.y = p.y; }
            if p.z > self.bounds_max.z { self.bounds_max.z = p.z; }
        }
    }

    pub fn push_tri(&mut self, v0: Vec3, v1: Vec3, v2: Vec3, color: u32, edge_mask: u8) {
        if self.tri_count >= MAX_SCENE_TRIS {
            return;
        }
        let n_raw = (v1 - v0).cross(v2 - v0);
        if n_raw.len_sq() < 1e-12 {
            return;
        }
        let n = n_raw.normalize();
        self.tris[self.tri_count] = Tri {
            v: [v0, v1, v2],
            n,
            color,
            edge_mask,
        };
        self.tri_count += 1;
        self.expand_bounds(v0);
        self.expand_bounds(v1);
        self.expand_bounds(v2);
    }

    pub fn push_quad(&mut self, v0: Vec3, v1: Vec3, v2: Vec3, v3: Vec3, color: u32) {
        // Split quad (0,1,2,3) along (0,2), hiding diagonal edge in both triangles.
        self.push_tri(v0, v1, v2, color, 0b011); // edges 0-1, 1-2
        self.push_tri(v0, v2, v3, color, 0b110); // edges 2-3, 3-0
    }

    pub fn push_line(&mut self, a: Vec3, b: Vec3, color: u32) {
        if self.line_count >= MAX_SCENE_LINES {
            return;
        }
        self.lines[self.line_count] = Line3D { a, b, color };
        self.line_count += 1;
        self.expand_bounds(a);
        self.expand_bounds(b);
    }
}

#[derive(Clone, Copy)]
pub struct EdgeSlot {
    key_a: [i64; 3],
    key_b: [i64; 3],
    tri_idx: u16,
    edge_bit: u8,
    used: bool,
    coplanar_hidden: bool,
}

pub const EDGE_HASH_CAP: usize = 32768;

#[inline]
fn quant_pt(v: Vec3) -> [i64; 3] {
    [
        (v.x * 512.0 + if v.x >= 0.0 { 0.5 } else { -0.5 }) as i64,
        (v.y * 512.0 + if v.y >= 0.0 { 0.5 } else { -0.5 }) as i64,
        (v.z * 512.0 + if v.z >= 0.0 { 0.5 } else { -0.5 }) as i64,
    ]
}

#[inline]
fn edge_hash(a: [i64; 3], b: [i64; 3]) -> usize {
    let mut h: u64 = 0x9e3779b97f4a7c15;
    for v in [a[0], a[1], a[2], b[0], b[1], b[2]] {
        h ^= (v as u64).wrapping_mul(0xbf58476d1ce4e5b9);
        h = h.rotate_left(27).wrapping_mul(0x94d049bb133111eb);
    }
    (h as usize) & (EDGE_HASH_CAP - 1)
}

/// Clears `edge_mask` bits on edges shared by coplanar same-color triangles (removes CSG/BSP face seams).
pub fn clean_coplanar_edges(mesh: &mut SceneMesh, table: &mut [EdgeSlot; EDGE_HASH_CAP]) {
    for slot in table.iter_mut() {
        slot.used = false;
        slot.coplanar_hidden = false;
    }
    let count = mesh.tri_count;
    for ti in 0..count {
        let tri = mesh.tris[ti];
        for ei in 0..3u8 {
            let bit = 1u8 << ei;
            if (tri.edge_mask & bit) == 0 {
                continue;
            }
            let p0 = quant_pt(tri.v[ei as usize]);
            let p1 = quant_pt(tri.v[((ei + 1) % 3) as usize]);
            if p0 == p1 {
                mesh.tris[ti].edge_mask &= !bit;
                continue;
            }
            let (ka, kb) = if p0 < p1 { (p0, p1) } else { (p1, p0) };
            let mut idx = edge_hash(ka, kb);
            for _ in 0..32 {
                let slot = &mut table[idx];
                if !slot.used {
                    *slot = EdgeSlot {
                        key_a: ka,
                        key_b: kb,
                        tri_idx: ti as u16,
                        edge_bit: bit,
                        used: true,
                        coplanar_hidden: false,
                    };
                    break;
                }
                if slot.key_a == ka && slot.key_b == kb {
                    let other_ti = slot.tri_idx as usize;
                    let other = mesh.tris[other_ti];
                    if tri.color == other.color && tri.n.dot(other.n) > 0.995 {
                        mesh.tris[ti].edge_mask &= !bit;
                        mesh.tris[other_ti].edge_mask &= !slot.edge_bit;
                        slot.coplanar_hidden = true;
                    }
                    break;
                }
                idx = (idx + 1) & (EDGE_HASH_CAP - 1);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct CsgPoly {
    pub verts: [Vec3; 16],
    pub count: u8,
    pub n: Vec3,
    pub w: f64,
    pub color: u32,
    pub next: i32,
}

impl CsgPoly {
    fn from_verts(verts: &[Vec3], color: u32) -> Option<Self> {
        if verts.len() < 3 || verts.len() > 16 {
            return None;
        }
        let n_raw = (verts[1] - verts[0]).cross(verts[2] - verts[0]);
        let l2 = n_raw.len_sq();
        if l2 < 1e-12 {
            // Try finding a non-collinear triple
            let mut found = None;
            for i in 2..verts.len() {
                let c = (verts[i - 1] - verts[0]).cross(verts[i] - verts[0]);
                if c.len_sq() >= 1e-12 {
                    found = Some(c);
                    break;
                }
            }
            let c = found?;
            let n = c.normalize();
            let mut arr = [Vec3::ZERO; 16];
            for (i, &v) in verts.iter().enumerate() {
                arr[i] = v;
            }
            return Some(Self {
                verts: arr,
                count: verts.len() as u8,
                n,
                w: n.dot(verts[0]),
                color,
                next: -1,
            });
        }
        let n = n_raw.normalize();
        let mut arr = [Vec3::ZERO; 16];
        for (i, &v) in verts.iter().enumerate() {
            arr[i] = v;
        }
        Some(Self {
            verts: arr,
            count: verts.len() as u8,
            n,
            w: n.dot(verts[0]),
            color,
            next: -1,
        })
    }

    fn flip(&mut self) {
        let c = self.count as usize;
        let mut i = 0;
        let mut j = c.saturating_sub(1);
        while i < j {
            let tmp = self.verts[i];
            self.verts[i] = self.verts[j];
            self.verts[j] = tmp;
            i += 1;
            j -= 1;
        }
        self.n = -self.n;
        self.w = -self.w;
    }
}

#[derive(Clone, Copy)]
pub struct BspNode {
    pub plane_n: Vec3,
    pub plane_w: f64,
    pub polys: i32,
    pub front: i32,
    pub back: i32,
}

pub struct CsgArena {
    pub polys: [CsgPoly; MAX_CSG_POLYS],
    pub poly_used: usize,
    pub nodes: [BspNode; MAX_BSP_NODES],
    pub node_used: usize,
}

impl CsgArena {
    pub fn reset(&mut self) {
        self.poly_used = 0;
        self.node_used = 0;
    }

    fn alloc_poly(&mut self, mut p: CsgPoly) -> Option<i32> {
        if self.poly_used >= MAX_CSG_POLYS {
            return None;
        }
        let idx = self.poly_used as i32;
        p.next = -1;
        self.polys[self.poly_used] = p;
        self.poly_used += 1;
        Some(idx)
    }

    fn alloc_node(&mut self, plane_n: Vec3, plane_w: f64) -> Option<i32> {
        if self.node_used >= MAX_BSP_NODES {
            return None;
        }
        let idx = self.node_used as i32;
        self.nodes[self.node_used] = BspNode {
            plane_n,
            plane_w,
            polys: -1,
            front: -1,
            back: -1,
        };
        self.node_used += 1;
        Some(idx)
    }

    pub fn push_poly_to_list(&mut self, head: &mut i32, tail: &mut i32, p: CsgPoly) {
        if let Some(idx) = self.alloc_poly(p) {
            if *head == -1 {
                *head = idx;
                *tail = idx;
            } else {
                self.polys[*tail as usize].next = idx;
                *tail = idx;
            }
        }
    }

    pub fn link_existing(&mut self, head: &mut i32, tail: &mut i32, idx: i32) {
        self.polys[idx as usize].next = -1;
        if *head == -1 {
            *head = idx;
            *tail = idx;
        } else {
            self.polys[*tail as usize].next = idx;
            *tail = idx;
        }
    }

    pub fn concat_lists(&mut self, a: i32, b: i32) -> i32 {
        if a == -1 {
            return b;
        }
        if b == -1 {
            return a;
        }
        let mut cur = a;
        while self.polys[cur as usize].next != -1 {
            cur = self.polys[cur as usize].next;
        }
        self.polys[cur as usize].next = b;
        a
    }

    pub fn emit_list_to_mesh(&self, list: i32, mesh: &mut SceneMesh) {
        let mut cur = list;
        while cur != -1 {
            let p = &self.polys[cur as usize];
            let c = p.count as usize;
            if c >= 3 {
                if c == 3 {
                    mesh.push_tri(p.verts[0], p.verts[1], p.verts[2], p.color, 0b111);
                } else {
                    for i in 1..(c - 1) {
                        let mut mask = 0b010u8; // edge 1-2 (outer)
                        if i == 1 {
                            mask |= 0b001; // edge 0-1
                        }
                        if i == c - 2 {
                            mask |= 0b100; // edge 2-0
                        }
                        mesh.push_tri(p.verts[0], p.verts[i], p.verts[i + 1], p.color, mask);
                    }
                }
            }
            cur = p.next;
        }
    }

    /// Split polygon `poly_idx` by plane `(pn, pw)`, appending existing/new indices to the 4 output lists.
    fn split_poly(
        &mut self,
        pn: Vec3,
        pw: f64,
        poly_idx: i32,
        co_front: &mut (i32, i32),
        co_back: &mut (i32, i32),
        front: &mut (i32, i32),
        back: &mut (i32, i32),
    ) {
        const COPLANAR: u8 = 0;
        const FRONT: u8 = 1;
        const BACK: u8 = 2;
        const SPANNING: u8 = 3;

        let p = self.polys[poly_idx as usize];
        let count = p.count as usize;
        if count < 3 {
            return;
        }

        let mut ptype = 0u8;
        let mut vtypes = [0u8; 16];
        for i in 0..count {
            let t = pn.dot(p.verts[i]) - pw;
            let vt = if t < -CSG_EPS {
                BACK
            } else if t > CSG_EPS {
                FRONT
            } else {
                COPLANAR
            };
            ptype |= vt;
            vtypes[i] = vt;
        }

        match ptype {
            COPLANAR => {
                if pn.dot(p.n) > 0.0 {
                    self.link_existing(&mut co_front.0, &mut co_front.1, poly_idx);
                } else {
                    self.link_existing(&mut co_back.0, &mut co_back.1, poly_idx);
                }
            }
            FRONT => {
                self.link_existing(&mut front.0, &mut front.1, poly_idx);
            }
            BACK => {
                self.link_existing(&mut back.0, &mut back.1, poly_idx);
            }
            _ => {
                // SPANNING
                let mut f_verts = [Vec3::ZERO; 16];
                let mut f_cnt = 0usize;
                let mut b_verts = [Vec3::ZERO; 16];
                let mut b_cnt = 0usize;

                for i in 0..count {
                    let j = (i + 1) % count;
                    let ti = vtypes[i];
                    let tj = vtypes[j];
                    let vi = p.verts[i];
                    let vj = p.verts[j];

                    if ti != BACK && f_cnt < 16 {
                        f_verts[f_cnt] = vi;
                        f_cnt += 1;
                    }
                    if ti != FRONT && b_cnt < 16 {
                        b_verts[b_cnt] = vi;
                        b_cnt += 1;
                    }
                    if (ti | tj) == SPANNING {
                        let denom = pn.dot(vj - vi);
                        if abs_f64(denom) > 1e-12 {
                            let t = ((pw - pn.dot(vi)) / denom).clamp(0.0, 1.0);
                            let v_mid = vi.lerp(vj, t);
                            if f_cnt < 16 {
                                f_verts[f_cnt] = v_mid;
                                f_cnt += 1;
                            }
                            if b_cnt < 16 {
                                b_verts[b_cnt] = v_mid;
                                b_cnt += 1;
                            }
                        }
                    }
                }

                if f_cnt >= 3 {
                    if let Some(fp) = CsgPoly::from_verts(&f_verts[..f_cnt], p.color) {
                        self.push_poly_to_list(&mut front.0, &mut front.1, fp);
                    }
                }
                if b_cnt >= 3 {
                    if let Some(bp) = CsgPoly::from_verts(&b_verts[..b_cnt], p.color) {
                        self.push_poly_to_list(&mut back.0, &mut back.1, bp);
                    }
                }
            }
        }
    }

    fn build_bsp(&mut self, node_idx: i32, list: i32, depth: usize) {
        if list == -1 {
            return;
        }
        if depth >= MAX_BSP_DEPTH {
            let existing = self.nodes[node_idx as usize].polys;
            self.nodes[node_idx as usize].polys = self.concat_lists(existing, list);
            return;
        }

        let pn = self.nodes[node_idx as usize].plane_n;
        let pw = self.nodes[node_idx as usize].plane_w;

        let mut co_f = (-1, -1);
        let mut co_b = (-1, -1);
        let mut front = (-1, -1);
        let mut back = (-1, -1);

        let mut cur = list;
        while cur != -1 {
            let nxt = self.polys[cur as usize].next;
            self.split_poly(pn, pw, cur, &mut co_f, &mut co_b, &mut front, &mut back);
            cur = nxt;
        }
        let co_all = self.concat_lists(co_f.0, co_b.0);

        if co_all != -1 {
            let existing = self.nodes[node_idx as usize].polys;
            self.nodes[node_idx as usize].polys = self.concat_lists(existing, co_all);
        }

        if front.0 != -1 {
            let mut f_node = self.nodes[node_idx as usize].front;
            if f_node == -1 {
                let fp = self.polys[front.0 as usize];
                if let Some(nidx) = self.alloc_node(fp.n, fp.w) {
                    self.nodes[node_idx as usize].front = nidx;
                    f_node = nidx;
                }
            }
            if f_node != -1 {
                self.build_bsp(f_node, front.0, depth + 1);
            }
        }

        if back.0 != -1 {
            let mut b_node = self.nodes[node_idx as usize].back;
            if b_node == -1 {
                let bp = self.polys[back.0 as usize];
                if let Some(nidx) = self.alloc_node(bp.n, bp.w) {
                    self.nodes[node_idx as usize].back = nidx;
                    b_node = nidx;
                }
            }
            if b_node != -1 {
                self.build_bsp(b_node, back.0, depth + 1);
            }
        }
    }

    pub fn build_tree(&mut self, list: i32) -> i32 {
        if list == -1 {
            return -1;
        }
        let first = self.polys[list as usize];
        if let Some(root) = self.alloc_node(first.n, first.w) {
            self.build_bsp(root, list, 0);
            root
        } else {
            -1
        }
    }

    fn invert_tree(&mut self, node_idx: i32, depth: usize) {
        if node_idx == -1 || depth >= MAX_BSP_DEPTH + 4 {
            return;
        }
        let mut cur = self.nodes[node_idx as usize].polys;
        while cur != -1 {
            self.polys[cur as usize].flip();
            cur = self.polys[cur as usize].next;
        }
        self.nodes[node_idx as usize].plane_n = -self.nodes[node_idx as usize].plane_n;
        self.nodes[node_idx as usize].plane_w = -self.nodes[node_idx as usize].plane_w;
        let f = self.nodes[node_idx as usize].front;
        let b = self.nodes[node_idx as usize].back;
        self.nodes[node_idx as usize].front = b;
        self.nodes[node_idx as usize].back = f;
        self.invert_tree(b, depth + 1);
        self.invert_tree(f, depth + 1);
    }

    fn clip_polys(&mut self, node_idx: i32, list: i32, depth: usize) -> i32 {
        if node_idx == -1 || list == -1 {
            return list;
        }
        if depth >= MAX_BSP_DEPTH + 4 {
            return list;
        }

        let pn = self.nodes[node_idx as usize].plane_n;
        let pw = self.nodes[node_idx as usize].plane_w;
        let f_child = self.nodes[node_idx as usize].front;
        let b_child = self.nodes[node_idx as usize].back;

        let mut co_f = (-1, -1);
        let mut co_b = (-1, -1);
        let mut front = (-1, -1);
        let mut back = (-1, -1);
        let mut cur = list;
        while cur != -1 {
            let nxt = self.polys[cur as usize].next;
            self.split_poly(pn, pw, cur, &mut co_f, &mut co_b, &mut front, &mut back);
            cur = nxt;
        }
        let front_head = self.concat_lists(co_f.0, front.0);
        let back_head = self.concat_lists(co_b.0, back.0);

        let clipped_front = if f_child != -1 {
            self.clip_polys(f_child, front_head, depth + 1)
        } else {
            front_head
        };
        let clipped_back = if b_child != -1 {
            self.clip_polys(b_child, back_head, depth + 1)
        } else {
            -1
        };

        self.concat_lists(clipped_front, clipped_back)
    }

    fn clip_to(&mut self, a: i32, b: i32, depth: usize) {
        if a == -1 || b == -1 || depth >= MAX_BSP_DEPTH + 4 {
            return;
        }
        let ap = self.nodes[a as usize].polys;
        self.nodes[a as usize].polys = self.clip_polys(b, ap, 0);
        let af = self.nodes[a as usize].front;
        let ab = self.nodes[a as usize].back;
        self.clip_to(af, b, depth + 1);
        self.clip_to(ab, b, depth + 1);
    }

    fn collect_all_polys(&mut self, node_idx: i32, depth: usize) -> i32 {
        if node_idx == -1 || depth >= MAX_BSP_DEPTH + 4 {
            return -1;
        }
        let own = self.nodes[node_idx as usize].polys;
        let f = self.nodes[node_idx as usize].front;
        let b = self.nodes[node_idx as usize].back;
        let fp = self.collect_all_polys(f, depth + 1);
        let bp = self.collect_all_polys(b, depth + 1);
        let ab = self.concat_lists(own, fp);
        self.concat_lists(ab, bp)
    }

    pub fn csg_union(&mut self, list_a: i32, list_b: i32) -> i32 {
        if list_a == -1 { return list_b; }
        if list_b == -1 { return list_a; }
        let a = self.build_tree(list_a);
        let b = self.build_tree(list_b);
        if a == -1 || b == -1 { return list_a; }
        self.clip_to(a, b, 0);
        self.clip_to(b, a, 0);
        self.invert_tree(b, 0);
        self.clip_to(b, a, 0);
        self.invert_tree(b, 0);
        let bp = self.collect_all_polys(b, 0);
        self.build_bsp(a, bp, 0);
        self.collect_all_polys(a, 0)
    }

    pub fn csg_subtract(&mut self, list_a: i32, list_b: i32) -> i32 {
        if list_a == -1 { return -1; }
        if list_b == -1 { return list_a; }
        let a = self.build_tree(list_a);
        let b = self.build_tree(list_b);
        if a == -1 || b == -1 { return list_a; }
        self.invert_tree(a, 0);
        self.clip_to(a, b, 0);
        self.clip_to(b, a, 0);
        self.invert_tree(b, 0);
        self.clip_to(b, a, 0);
        self.invert_tree(b, 0);
        let bp = self.collect_all_polys(b, 0);
        self.build_bsp(a, bp, 0);
        self.invert_tree(a, 0);
        self.collect_all_polys(a, 0)
    }

    pub fn csg_intersect(&mut self, list_a: i32, list_b: i32) -> i32 {
        if list_a == -1 || list_b == -1 { return -1; }
        let a = self.build_tree(list_a);
        let b = self.build_tree(list_b);
        if a == -1 || b == -1 { return -1; }
        self.invert_tree(a, 0);
        self.clip_to(b, a, 0);
        self.invert_tree(b, 0);
        self.clip_to(a, b, 0);
        self.clip_to(b, a, 0);
        let bp = self.collect_all_polys(b, 0);
        self.build_bsp(a, bp, 0);
        self.invert_tree(a, 0);
        self.collect_all_polys(a, 0)
    }
}

/// Sink that emits either directly to SceneMesh or into a CsgArena poly list.
pub enum GeomSink<'a> {
    Mesh {
        mesh: &'a mut SceneMesh,
        csg: &'a mut CsgArena,
    },
    Csg {
        arena: &'a mut CsgArena,
        head: i32,
        tail: i32,
    },
}

impl<'a> GeomSink<'a> {
    pub fn arena_mut(&mut self) -> &mut CsgArena {
        match self {
            GeomSink::Mesh { csg, .. } => csg,
            GeomSink::Csg { arena, .. } => arena,
        }
    }

    pub fn emit_quad(
        &mut self,
        xf: &Mat4,
        flip_winding: bool,
        v0: Vec3,
        v1: Vec3,
        v2: Vec3,
        v3: Vec3,
        color: u32,
    ) {
        let p0 = xf.transform_point(v0);
        let p1 = xf.transform_point(v1);
        let p2 = xf.transform_point(v2);
        let p3 = xf.transform_point(v3);
        let (a, b, c, d) = if flip_winding {
            (p0, p3, p2, p1)
        } else {
            (p0, p1, p2, p3)
        };
        match self {
            GeomSink::Mesh { mesh, .. } => mesh.push_quad(a, b, c, d, color),
            GeomSink::Csg { arena, head, tail } => {
                if let Some(poly) = CsgPoly::from_verts(&[a, b, c, d], color) {
                    arena.push_poly_to_list(head, tail, poly);
                }
            }
        }
    }

    pub fn emit_tri(
        &mut self,
        xf: &Mat4,
        flip_winding: bool,
        v0: Vec3,
        v1: Vec3,
        v2: Vec3,
        color: u32,
        edge_mask: u8,
    ) {
        let p0 = xf.transform_point(v0);
        let p1 = xf.transform_point(v1);
        let p2 = xf.transform_point(v2);
        let (a, b, c, mask) = if flip_winding {
            let m0 = edge_mask & 1;
            let m1 = (edge_mask >> 1) & 1;
            let m2 = (edge_mask >> 2) & 1;
            (p0, p2, p1, (m2) | (m1 << 1) | (m0 << 2))
        } else {
            (p0, p1, p2, edge_mask)
        };
        match self {
            GeomSink::Mesh { mesh, .. } => mesh.push_tri(a, b, c, color, mask),
            GeomSink::Csg { arena, head, tail } => {
                if let Some(poly) = CsgPoly::from_verts(&[a, b, c], color) {
                    arena.push_poly_to_list(head, tail, poly);
                }
            }
        }
    }

    pub fn emit_ngon(
        &mut self,
        xf: &Mat4,
        flip_winding: bool,
        pts: &[Vec3],
        color: u32,
    ) {
        if pts.len() < 3 {
            return;
        }
        match self {
            GeomSink::Mesh { mesh: m, .. } => {
                let p0 = xf.transform_point(pts[0]);
                for i in 1..(pts.len() - 1) {
                    let p1 = xf.transform_point(pts[i]);
                    let p2 = xf.transform_point(pts[i + 1]);
                    let mut mask = 0b010u8;
                    if i == 1 { mask |= 0b001; }
                    if i == pts.len() - 2 { mask |= 0b100; }
                    if flip_winding {
                        let m0 = mask & 1;
                        let m1 = (mask >> 1) & 1;
                        let m2 = (mask >> 2) & 1;
                        m.push_tri(p0, p2, p1, color, m2 | (m1 << 1) | (m0 << 2));
                    } else {
                        m.push_tri(p0, p1, p2, color, mask);
                    }
                }
            }
            GeomSink::Csg { arena, head, tail } => {
                if pts.len() <= 16 {
                    let mut xformed = [Vec3::ZERO; 16];
                    if flip_winding {
                        for i in 0..pts.len() {
                            xformed[i] = xf.transform_point(pts[pts.len() - 1 - i]);
                        }
                    } else {
                        for i in 0..pts.len() {
                            xformed[i] = xf.transform_point(pts[i]);
                        }
                    }
                    if let Some(poly) = CsgPoly::from_verts(&xformed[..pts.len()], color) {
                        arena.push_poly_to_list(head, tail, poly);
                        return;
                    }
                }
                // Fallback fan if > 16 sides in CSG
                let p0 = xf.transform_point(pts[0]);
                for i in 1..(pts.len() - 1) {
                    let p1 = xf.transform_point(pts[i]);
                    let p2 = xf.transform_point(pts[i + 1]);
                    let (a, b, c) = if flip_winding { (p0, p2, p1) } else { (p0, p1, p2) };
                    if let Some(poly) = CsgPoly::from_verts(&[a, b, c], color) {
                        arena.push_poly_to_list(head, tail, poly);
                    }
                }
            }
        }
    }
}

pub fn emit_cube(sink: &mut GeomSink<'_>, xf: &Mat4, size: Vec3, center: bool, color: u32) {
    let (x0, x1) = if center { (-size.x * 0.5, size.x * 0.5) } else { (0.0, size.x) };
    let (y0, y1) = if center { (-size.y * 0.5, size.y * 0.5) } else { (0.0, size.y) };
    let (z0, z1) = if center { (-size.z * 0.5, size.z * 0.5) } else { (0.0, size.z) };
    let flip = xf.det3() < 0.0;

    let v000 = Vec3::new(x0, y0, z0);
    let v100 = Vec3::new(x1, y0, z0);
    let v110 = Vec3::new(x1, y1, z0);
    let v010 = Vec3::new(x0, y1, z0);
    let v001 = Vec3::new(x0, y0, z1);
    let v101 = Vec3::new(x1, y0, z1);
    let v111 = Vec3::new(x1, y1, z1);
    let v011 = Vec3::new(x0, y1, z1);

    // Outward CCW faces
    sink.emit_quad(xf, flip, v001, v101, v111, v011, color); // +Z top
    sink.emit_quad(xf, flip, v000, v010, v110, v100, color); // -Z bottom
    sink.emit_quad(xf, flip, v000, v100, v101, v001, color); // -Y front
    sink.emit_quad(xf, flip, v110, v010, v011, v111, color); // +Y back
    sink.emit_quad(xf, flip, v100, v110, v111, v101, color); // +X right
    sink.emit_quad(xf, flip, v010, v000, v001, v011, color); // -X left
}

pub fn emit_sphere(sink: &mut GeomSink<'_>, xf: &Mat4, r: f64, fn_segs: usize, color: u32) {
    if r <= 1e-6 {
        return;
    }
    let slices = fn_segs.clamp(6, 32);
    let stacks = (slices / 2).clamp(4, 16);
    let flip = xf.det3() < 0.0;

    let pt = |st: usize, sl: usize| -> Vec3 {
        let phi = (st as f64) * core::f64::consts::PI / (stacks as f64); // 0 (north +Z) .. PI (south -Z)
        let theta = (sl as f64) * TAU / (slices as f64);
        let (sp, cp) = sin_cos_rad(phi);
        let (st_a, ct_a) = sin_cos_rad(theta);
        Vec3::new(r * sp * ct_a, r * sp * st_a, r * cp)
    };

    for st in 0..stacks {
        for sl in 0..slices {
            let sl_n = (sl + 1) % slices;
            if st == 0 {
                let p0 = pt(0, 0);
                let p1 = pt(1, sl);
                let p2 = pt(1, sl_n);
                sink.emit_tri(xf, flip, p0, p1, p2, color, 0b111);
            } else if st == stacks - 1 {
                let p0 = pt(stacks, 0);
                let p1 = pt(st, sl_n);
                let p2 = pt(st, sl);
                sink.emit_tri(xf, flip, p0, p1, p2, color, 0b111);
            } else {
                let p00 = pt(st, sl);
                let p10 = pt(st + 1, sl);
                let p11 = pt(st + 1, sl_n);
                let p01 = pt(st, sl_n);
                sink.emit_quad(xf, flip, p00, p10, p11, p01, color);
            }
        }
    }
}

pub fn emit_cylinder(
    sink: &mut GeomSink<'_>,
    xf: &Mat4,
    h: f64,
    r1: f64,
    r2: f64,
    center: bool,
    fn_segs: usize,
    color: u32,
) {
    if h <= 1e-6 || (r1 <= 1e-6 && r2 <= 1e-6) {
        return;
    }
    let segs = fn_segs.clamp(3, 36);
    let flip = xf.det3() < 0.0;
    let (z0, z1) = if center { (-h * 0.5, h * 0.5) } else { (0.0, h) };

    let mut bot = [Vec3::ZERO; 36];
    let mut top = [Vec3::ZERO; 36];
    for i in 0..segs {
        let a = (i as f64) * TAU / (segs as f64);
        let (s, c) = sin_cos_rad(a);
        bot[i] = Vec3::new(r1 * c, r1 * s, z0);
        top[i] = Vec3::new(r2 * c, r2 * s, z1);
    }

    for i in 0..segs {
        let j = (i + 1) % segs;
        if r1 > 1e-6 && r2 > 1e-6 {
            sink.emit_quad(xf, flip, bot[i], bot[j], top[j], top[i], color);
        } else if r1 > 1e-6 {
            sink.emit_tri(xf, flip, bot[i], bot[j], Vec3::new(0.0, 0.0, z1), color, 0b111);
        } else {
            sink.emit_tri(xf, flip, Vec3::new(0.0, 0.0, z0), top[j], top[i], color, 0b111);
        }
    }

    if r1 > 1e-6 {
        let mut rev = [Vec3::ZERO; 36];
        for i in 0..segs {
            rev[i] = bot[segs - 1 - i];
        }
        sink.emit_ngon(xf, flip, &rev[..segs], color);
    }
    if r2 > 1e-6 {
        sink.emit_ngon(xf, flip, &top[..segs], color);
    }
}

pub fn emit_torus(
    sink: &mut GeomSink<'_>,
    xf: &Mat4,
    major_r: f64,
    minor_r: f64,
    fn_segs: usize,
    color: u32,
) {
    let maj = fn_segs.clamp(8, 32);
    let min = (fn_segs / 2).clamp(6, 20);
    let flip = xf.det3() < 0.0;

    let pt = |i: usize, j: usize| -> Vec3 {
        let u = (i as f64) * TAU / (maj as f64);
        let v = (j as f64) * TAU / (min as f64);
        let (su, cu) = sin_cos_rad(u);
        let (sv, cv) = sin_cos_rad(v);
        let rr = major_r + minor_r * cv;
        Vec3::new(rr * cu, rr * su, minor_r * sv)
    };

    for i in 0..maj {
        let i1 = (i + 1) % maj;
        for j in 0..min {
            let j1 = (j + 1) % min;
            sink.emit_quad(xf, flip, pt(i, j), pt(i1, j), pt(i1, j1), pt(i, j1), color);
        }
    }
}

pub fn emit_tesseract(
    mesh: &mut SceneMesh,
    xf: &Mat4,
    size: f64,
    xw_deg: f64,
    yw_deg: f64,
    zw_deg: f64,
    color: u32,
) {
    let half = size * 0.5;
    let (sxw, cxw) = sin_cos_rad(xw_deg * core::f64::consts::PI / 180.0);
    let (syw, cyw) = sin_cos_rad(yw_deg * core::f64::consts::PI / 180.0);
    let (szw, czw) = sin_cos_rad(zw_deg * core::f64::consts::PI / 180.0);

    let mut pts = [Vec3::ZERO; 16];
    let mut w_vals = [0.0f64; 16];
    for idx in 0..16 {
        let mut x = if idx & 1 != 0 { 1.0 } else { -1.0 };
        let mut y = if idx & 2 != 0 { 1.0 } else { -1.0 };
        let mut z = if idx & 4 != 0 { 1.0 } else { -1.0 };
        let mut w = if idx & 8 != 0 { 1.0 } else { -1.0 };

        // XW rotation
        let nx = x * cxw - w * sxw;
        let nw = x * sxw + w * cxw;
        x = nx;
        w = nw;

        // YW rotation
        let ny = y * cyw - w * syw;
        let nw2 = y * syw + w * cyw;
        y = ny;
        w = nw2;

        // ZW rotation
        let nz = z * czw - w * szw;
        let nw3 = z * szw + w * czw;
        z = nz;
        w = nw3;

        let persp4 = 2.4 / (2.6 - w);
        let p3 = Vec3::new(x * persp4 * half, y * persp4 * half, z * persp4 * half);
        pts[idx] = xf.transform_point(p3);
        w_vals[idx] = w;
    }

    for i in 0..16u32 {
        for j in (i + 1)..16u32 {
            if (i ^ j).count_ones() == 1 {
                let w_avg = (w_vals[i as usize] + w_vals[j as usize]) * 0.5;
                let t = ((w_avg + 1.4) / 2.8).clamp(0.0, 1.0);
                // Blend between cyan (#38BDF8) and gold (#FACC15) or tint by color
                let r_c = ((color >> 16) & 0xFF) as f64;
                let g_c = ((color >> 8) & 0xFF) as f64;
                let b_c = (color & 0xFF) as f64;
                let r = (r_c * (0.45 + 0.55 * t) + (1.0 - t) * 40.0).min(255.0) as u32;
                let g = (g_c * (0.5 + 0.5 * (1.0 - (t - 0.5).abs()))).min(255.0) as u32;
                let b = (b_c * (0.35 + 0.65 * (1.0 - t)) + 40.0).min(255.0) as u32;
                mesh.push_line(pts[i as usize], pts[j as usize], (r << 16) | (g << 8) | b);
            }
        }
    }
}
