use crate::csg::{
    clean_coplanar_edges, emit_cube, emit_cylinder, emit_sphere, emit_tesseract, emit_torus,
    CsgArena, EdgeSlot, GeomSink, SceneMesh, EDGE_HASH_CAP,
};
use crate::math::{
    abs_f64, atan2_rad, ceil_f64, clamp_f64, cos_deg, floor_f64, max_f64, min_f64, pow_f64,
    round_f64, sin_deg, sqrt_f64, tan_deg, Mat4, Vec3, PI, RAD_TO_DEG,
};

pub const MAX_TOKENS: usize = 2048;
const MAX_VARS: usize = 96;
const MAX_MODULES: usize = 24;
const MAX_PARAMS: usize = 8;
const MAX_ARGS: usize = 10;
const MAX_EVAL_DEPTH: usize = 32;
const MAX_LOOP_ITERS: usize = 128;

pub const DEFAULT_MODEL_COLOR: u32 = 0x00F5C542; // Classic OpenSCAD gold

pub struct Preset {
    pub name: &'static [u8],
    pub code: &'static [u8],
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        name: b"CSG Bracket",
        code: b"// OpenSCAD OS - Press TAB to toggle View/Edit
$fn = 20;

difference() {
  union() {
    color(\"gold\") cube([34, 24, 8], center=true);
    translate([0, 0, 5])
      color(\"orange\") cylinder(h=10, r=9, center=true);
  }
  // Central axle bore
  color(\"crimson\") cylinder(h=28, r=5, center=true);
  // 4 corner bolt holes
  for (sx = [-12, 12])
    for (sy = [-7, 7])
      translate([sx, sy, 0])
        color(\"cyan\") cylinder(h=14, r=2.2, center=true);
}

// Accent ring on top
translate([0, 0, 10])
  color(\"cyan\") torus(R=7.2, r=1.4);
",
    },
    Preset {
        name: b"Gear & Rotor",
        code: b"// Parametric Gear (Press SPACE to animate $t)
$fn = 18;
teeth = 12;
spin = $t * 360;

rotate([0, 0, spin]) {
  difference() {
    union() {
      color(\"gold\") cylinder(h=5, r=14, center=true);
      for (i = [0 : teeth - 1]) {
        rotate([0, 0, i * (360 / teeth)])
          translate([15, 0, 0])
            color(\"orange\") cube([5, 3.2, 5], center=true);
      }
    }
    color(\"red\") cylinder(h=10, r=4.5, center=true);
    for (j = [0 : 3]) {
      rotate([0, 0, j * 90 + 45])
        translate([9, 0, 0])
          color(\"cyan\") cylinder(h=10, r=2.2, center=true);
    }
  }
  translate([0, 0, 4])
    color(\"silver\") cylinder(h=5, r=4.2, center=true);
}
",
    },
    Preset {
        name: b"Tesseract 4D",
        code: b"// 4D Hypercube inside OpenSCAD CAD Frame
$fn = 16;
a = 28 + $t * 360;

color(\"cyan\")
  tesseract(size=20, xw=a, yw=24, zw=12);

// Outer CAD gimbal ring
rotate([90, 0, $t * 180])
  color(\"gold\") torus(R=20, r=1.1);

translate([0, 0, -21])
  color(\"slate\") cylinder(h=2, r=18, center=true);
",
    },
    Preset {
        name: b"Spiral Tower",
        code: b"// Parametric Module + For-Loop Helix
$fn = 16;

module step_arm(ang, zpos) {
  translate([0, 0, zpos])
  rotate([0, 0, ang]) {
    translate([7, 0, 0])
      color(\"cyan\") cube([12, 3, 1.8], center=true);
    translate([13, 0, 0])
      color(\"orange\") sphere(r=2.1);
  }
}

color(\"silver\") cylinder(h=30, r=2.5, center=true);
for (i = [0 : 14]) {
  step_arm(i * 26 + $t * 360, -13 + i * 1.9);
}
",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TokKind {
    Ident,
    Num,
    Str,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    Question,
    Colon,
    Semi,
    Comma,
    Dot,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Hash,
    Eof,
}

#[derive(Clone, Copy)]
pub struct Token {
    pub kind: TokKind,
    pub start: u16,
    pub len: u16,
    pub line: u16,
    pub num: f64,
}

#[derive(Clone, Copy)]
pub enum Val {
    Num(f64),
    Bool(bool),
    Vec([f64; 3], u8),
    Str(u16, u16),
}

impl Val {
    fn as_f64(&self) -> Option<f64> {
        match *self {
            Val::Num(v) => Some(v),
            Val::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    fn as_bool(&self) -> bool {
        match *self {
            Val::Bool(b) => b,
            Val::Num(v) => abs_f64(v) > 1e-12,
            Val::Vec(_, n) => n > 0,
            Val::Str(_, l) => l > 0,
        }
    }

    fn as_vec3(&self, default_fill: f64) -> Option<Vec3> {
        match *self {
            Val::Num(v) => Some(Vec3::new(v, v, v)),
            Val::Vec(a, n) => {
                let x = if n >= 1 { a[0] } else { default_fill };
                let y = if n >= 2 { a[1] } else { default_fill };
                let z = if n >= 3 { a[2] } else { default_fill };
                Some(Vec3::new(x, y, z))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct VarEntry {
    name: [u8; 32],
    name_len: u8,
    val: Val,
    depth: u16,
}

impl VarEntry {
    const EMPTY: Self = Self {
        name: [0; 32],
        name_len: 0,
        val: Val::Num(0.0),
        depth: 0,
    };
}

#[derive(Clone, Copy)]
struct ParamDef {
    name: [u8; 24],
    name_len: u8,
    default_tok: Option<u16>,
}

impl ParamDef {
    const EMPTY: Self = Self {
        name: [0; 24],
        name_len: 0,
        default_tok: None,
    };
}

#[derive(Clone, Copy)]
struct ModuleDef {
    name: [u8; 32],
    name_len: u8,
    params: [ParamDef; MAX_PARAMS],
    param_count: u8,
    body_tok: u16,
}

impl ModuleDef {
    const EMPTY: Self = Self {
        name: [0; 32],
        name_len: 0,
        params: [ParamDef::EMPTY; MAX_PARAMS],
        param_count: 0,
        body_tok: 0,
    };
}

#[derive(Clone, Copy)]
struct CallArg {
    name_start: u16,
    name_len: u16,
    val: Val,
}

impl CallArg {
    const EMPTY: Self = Self {
        name_start: 0,
        name_len: 0,
        val: Val::Num(0.0),
    };
}

pub struct ScadRuntime {
    pub tokens: [Token; MAX_TOKENS],
    pub tok_count: usize,
    vars: [VarEntry; MAX_VARS],
    var_count: usize,
    modules: [ModuleDef; MAX_MODULES],
    mod_count: usize,
    pub csg: CsgArena,
    pub edge_table: [EdgeSlot; EDGE_HASH_CAP],
}

pub struct EvalResult {
    pub ok: bool,
    pub error_line: usize,
    pub error_msg: [u8; 64],
    pub error_msg_len: usize,
}

impl EvalResult {
    pub const fn ok() -> Self {
        Self {
            ok: true,
            error_line: 0,
            error_msg: [0; 64],
            error_msg_len: 0,
        }
    }
}

struct Parser<'a> {
    src: &'a [u8],
    tokens: &'a [Token],
    pos: usize,
    vars: &'a mut [VarEntry; MAX_VARS],
    var_count: &'a mut usize,
    modules: &'a mut [ModuleDef; MAX_MODULES],
    mod_count: &'a mut usize,
    scope_depth: u16,
    eval_depth: usize,
    has_err: bool,
    err_line: usize,
    err_msg: [u8; 64],
    err_msg_len: usize,
}

fn copy_name(dst: &mut [u8], src: &[u8]) -> u8 {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n as u8
}

fn eq_ci(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for i in 0..a.len() {
        if a[i].to_ascii_lowercase() != b[i].to_ascii_lowercase() {
            return false;
        }
    }
    true
}

fn hex_nibble(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

fn parse_named_color(s: &[u8]) -> Option<u32> {
    if s.len() == 7 && s[0] == b'#' {
        let mut rgb = 0u32;
        for i in 1..7 {
            rgb = (rgb << 4) | hex_nibble(s[i])?;
        }
        return Some(rgb);
    }
    if eq_ci(s, b"red") { return Some(0x00EF4444); }
    if eq_ci(s, b"crimson") { return Some(0x00DC2626); }
    if eq_ci(s, b"green") { return Some(0x0022C55E); }
    if eq_ci(s, b"lime") { return Some(0x0084CC16); }
    if eq_ci(s, b"blue") { return Some(0x003B82F6); }
    if eq_ci(s, b"navy") { return Some(0x001D4ED8); }
    if eq_ci(s, b"yellow") { return Some(0x00FACC15); }
    if eq_ci(s, b"gold") { return Some(0x00F5C542); }
    if eq_ci(s, b"orange") { return Some(0x00FB923C); }
    if eq_ci(s, b"cyan") || eq_ci(s, b"aqua") { return Some(0x0022D3EE); }
    if eq_ci(s, b"teal") { return Some(0x0014B8A6); }
    if eq_ci(s, b"magenta") || eq_ci(s, b"fuchsia") { return Some(0x00E879F9); }
    if eq_ci(s, b"purple") || eq_ci(s, b"violet") { return Some(0x00A855F7); }
    if eq_ci(s, b"pink") || eq_ci(s, b"coral") { return Some(0x00F472B6); }
    if eq_ci(s, b"white") { return Some(0x00F8FAFC); }
    if eq_ci(s, b"silver") { return Some(0x00CBD5E1); }
    if eq_ci(s, b"gray") || eq_ci(s, b"grey") { return Some(0x0094A3B8); }
    if eq_ci(s, b"slate") { return Some(0x0064748B); }
    if eq_ci(s, b"black") { return Some(0x00334155); }
    None
}

fn lex_scad(src: &[u8], out: &mut [Token; MAX_TOKENS]) -> usize {
    let mut i = 0usize;
    let mut line = 0u16;
    let mut count = 0usize;
    let len = src.len();

    while i < len && count + 1 < MAX_TOKENS {
        let b = src[i];
        if b == b'\n' {
            line = line.saturating_add(1);
            i += 1;
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < len && src[i + 1] == b'/' {
            i += 2;
            while i < len && src[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && src[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(src[i] == b'*' && src[i + 1] == b'/') {
                if src[i] == b'\n' {
                    line = line.saturating_add(1);
                }
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // String literal
        if b == b'"' {
            i += 1;
            let start = i;
            while i < len && src[i] != b'"' && src[i] != b'\n' {
                i += 1;
            }
            let slen = i - start;
            if i < len && src[i] == b'"' {
                i += 1;
            }
            out[count] = Token {
                kind: TokKind::Str,
                start: start as u16,
                len: slen as u16,
                line,
                num: 0.0,
            };
            count += 1;
            continue;
        }
        // Number (digits or .digit)
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && src[i + 1].is_ascii_digit()) {
            let start = i;
            let mut val = 0.0f64;
            while i < len && src[i].is_ascii_digit() {
                val = val * 10.0 + ((src[i] - b'0') as f64);
                i += 1;
            }
            if i < len && src[i] == b'.' {
                i += 1;
                let mut place = 0.1f64;
                while i < len && src[i].is_ascii_digit() {
                    val += ((src[i] - b'0') as f64) * place;
                    place *= 0.1;
                    i += 1;
                }
            }
            out[count] = Token {
                kind: TokKind::Num,
                start: start as u16,
                len: (i - start) as u16,
                line,
                num: val,
            };
            count += 1;
            continue;
        }
        // Identifier or $special
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < len && (src[i].is_ascii_alphanumeric() || src[i] == b'_') {
                i += 1;
            }
            out[count] = Token {
                kind: TokKind::Ident,
                start: start as u16,
                len: (i - start) as u16,
                line,
                num: 0.0,
            };
            count += 1;
            continue;
        }

        // Two-char operators
        let next = if i + 1 < len { src[i + 1] } else { 0 };
        let two = match (b, next) {
            (b'=', b'=') => Some(TokKind::EqEq),
            (b'!', b'=') => Some(TokKind::BangEq),
            (b'<', b'=') => Some(TokKind::Le),
            (b'>', b'=') => Some(TokKind::Ge),
            (b'&', b'&') => Some(TokKind::AndAnd),
            (b'|', b'|') => Some(TokKind::OrOr),
            _ => None,
        };
        if let Some(kind) = two {
            out[count] = Token {
                kind,
                start: i as u16,
                len: 2,
                line,
                num: 0.0,
            };
            count += 1;
            i += 2;
            continue;
        }

        let one = match b {
            b'+' => Some(TokKind::Plus),
            b'-' => Some(TokKind::Minus),
            b'*' => Some(TokKind::Star),
            b'/' => Some(TokKind::Slash),
            b'%' => Some(TokKind::Percent),
            b'=' => Some(TokKind::Eq),
            b'<' => Some(TokKind::Lt),
            b'>' => Some(TokKind::Gt),
            b'!' => Some(TokKind::Bang),
            b'?' => Some(TokKind::Question),
            b':' => Some(TokKind::Colon),
            b';' => Some(TokKind::Semi),
            b',' => Some(TokKind::Comma),
            b'.' => Some(TokKind::Dot),
            b'(' => Some(TokKind::LParen),
            b')' => Some(TokKind::RParen),
            b'[' => Some(TokKind::LBracket),
            b']' => Some(TokKind::RBracket),
            b'{' => Some(TokKind::LBrace),
            b'}' => Some(TokKind::RBrace),
            b'#' => Some(TokKind::Hash),
            _ => None,
        };
        if let Some(kind) = one {
            out[count] = Token {
                kind,
                start: i as u16,
                len: 1,
                line,
                num: 0.0,
            };
            count += 1;
        }
        i += 1;
    }

    out[count] = Token {
        kind: TokKind::Eof,
        start: len as u16,
        len: 0,
        line,
        num: 0.0,
    };
    count + 1
}

impl<'a> Parser<'a> {
    #[inline]
    fn peek(&self) -> Token {
        self.tokens[self.pos]
    }

    #[inline]
    fn peek_n(&self, n: usize) -> Token {
        let idx = (self.pos + n).min(self.tokens.len() - 1);
        self.tokens[idx]
    }

    #[inline]
    fn slice(&self, t: Token) -> &'a [u8] {
        let s = (t.start as usize).min(self.src.len());
        let e = (s + t.len as usize).min(self.src.len());
        &self.src[s..e]
    }

    fn set_error(&mut self, line: u16, msg: &[u8]) {
        if !self.has_err {
            self.has_err = true;
            self.err_line = line as usize;
            let n = msg.len().min(self.err_msg.len());
            self.err_msg[..n].copy_from_slice(&msg[..n]);
            self.err_msg_len = n;
        }
    }

    fn advance(&mut self) -> Token {
        let t = self.tokens[self.pos];
        if t.kind != TokKind::Eof {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, kind: TokKind) -> bool {
        if self.peek().kind == kind {
            self.advance();
            true
        } else {
            false
        }
    }

    fn push_scope(&mut self) {
        self.scope_depth += 1;
    }

    fn pop_scope(&mut self) {
        while *self.var_count > 0 && self.vars[*self.var_count - 1].depth >= self.scope_depth {
            *self.var_count -= 1;
        }
        self.scope_depth = self.scope_depth.saturating_sub(1);
    }

    fn set_var(&mut self, name: &[u8], val: Val) {
        // Update in current scope if already present
        let mut i = *self.var_count;
        while i > 0 {
            i -= 1;
            if self.vars[i].depth < self.scope_depth {
                break;
            }
            let nlen = self.vars[i].name_len as usize;
            if &self.vars[i].name[..nlen] == name {
                self.vars[i].val = val;
                return;
            }
        }
        if *self.var_count < MAX_VARS {
            let mut entry = VarEntry::EMPTY;
            entry.name_len = copy_name(&mut entry.name, name);
            entry.val = val;
            entry.depth = self.scope_depth;
            self.vars[*self.var_count] = entry;
            *self.var_count += 1;
        }
    }

    fn get_var(&self, name: &[u8]) -> Option<Val> {
        let mut i = *self.var_count;
        while i > 0 {
            i -= 1;
            let nlen = self.vars[i].name_len as usize;
            if &self.vars[i].name[..nlen] == name {
                return Some(self.vars[i].val);
            }
        }
        None
    }

    fn get_fn(&self) -> usize {
        match self.get_var(b"$fn") {
            Some(Val::Num(v)) => (round_f64(v) as isize).clamp(3, 36) as usize,
            _ => 18,
        }
    }

    fn skip_balanced(&mut self, open: TokKind, close: TokKind) {
        if !self.eat(open) {
            return;
        }
        let mut depth = 1usize;
        while depth > 0 && self.peek().kind != TokKind::Eof {
            let k = self.advance().kind;
            if k == open {
                depth += 1;
            } else if k == close {
                depth -= 1;
            }
        }
    }

    fn skip_expr_until_comma_or_rparen(&mut self) {
        let mut pdepth = 0usize;
        let mut bdepth = 0usize;
        while self.peek().kind != TokKind::Eof {
            let k = self.peek().kind;
            if pdepth == 0 && bdepth == 0 && (k == TokKind::Comma || k == TokKind::RParen) {
                break;
            }
            if k == TokKind::LParen { pdepth += 1; }
            else if k == TokKind::RParen { pdepth = pdepth.saturating_sub(1); }
            else if k == TokKind::LBracket { bdepth += 1; }
            else if k == TokKind::RBracket { bdepth = bdepth.saturating_sub(1); }
            self.advance();
        }
    }

    fn skip_stmt(&mut self) {
        while !matches!(
            self.peek().kind,
            TokKind::Semi | TokKind::LBrace | TokKind::Eof | TokKind::RBrace
        ) {
            if self.peek().kind == TokKind::LParen {
                self.skip_balanced(TokKind::LParen, TokKind::RParen);
            } else {
                self.advance();
            }
        }
        if self.peek().kind == TokKind::LBrace {
            self.skip_balanced(TokKind::LBrace, TokKind::RBrace);
        } else {
            self.eat(TokKind::Semi);
        }
    }

    // ---- Expressions ----

    fn parse_expr(&mut self) -> Val {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Val {
        let cond = self.parse_or();
        if self.eat(TokKind::Question) {
            let a = self.parse_expr();
            if !self.eat(TokKind::Colon) {
                self.set_error(self.peek().line, b"Expected ':' in ternary expression");
                return a;
            }
            let b = self.parse_expr();
            if cond.as_bool() { a } else { b }
        } else {
            cond
        }
    }

    fn parse_or(&mut self) -> Val {
        let mut v = self.parse_and();
        while self.eat(TokKind::OrOr) {
            let r = self.parse_and();
            v = Val::Bool(v.as_bool() || r.as_bool());
        }
        v
    }

    fn parse_and(&mut self) -> Val {
        let mut v = self.parse_eq();
        while self.eat(TokKind::AndAnd) {
            let r = self.parse_eq();
            v = Val::Bool(v.as_bool() && r.as_bool());
        }
        v
    }

    fn parse_eq(&mut self) -> Val {
        let mut v = self.parse_rel();
        loop {
            if self.eat(TokKind::EqEq) {
                let r = self.parse_rel();
                v = Val::Bool(match (v.as_f64(), r.as_f64()) {
                    (Some(a), Some(b)) => abs_f64(a - b) < 1e-9,
                    _ => false,
                });
            } else if self.eat(TokKind::BangEq) {
                let r = self.parse_rel();
                v = Val::Bool(match (v.as_f64(), r.as_f64()) {
                    (Some(a), Some(b)) => abs_f64(a - b) >= 1e-9,
                    _ => true,
                });
            } else {
                break;
            }
        }
        v
    }

    fn parse_rel(&mut self) -> Val {
        let mut v = self.parse_add();
        loop {
            let k = self.peek().kind;
            if matches!(k, TokKind::Lt | TokKind::Le | TokKind::Gt | TokKind::Ge) {
                self.advance();
                let r = self.parse_add();
                let a = v.as_f64().unwrap_or(0.0);
                let b = r.as_f64().unwrap_or(0.0);
                v = Val::Bool(match k {
                    TokKind::Lt => a < b,
                    TokKind::Le => a <= b,
                    TokKind::Gt => a > b,
                    _ => a >= b,
                });
            } else {
                break;
            }
        }
        v
    }

    fn parse_add(&mut self) -> Val {
        let mut v = self.parse_mul();
        loop {
            let k = self.peek().kind;
            if k == TokKind::Plus || k == TokKind::Minus {
                self.advance();
                let r = self.parse_mul();
                v = match (v, r) {
                    (Val::Vec(a, na), Val::Vec(b, nb)) => {
                        let n = na.max(nb);
                        let s = if k == TokKind::Plus { 1.0 } else { -1.0 };
                        Val::Vec([a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2]], n)
                    }
                    _ => {
                        let a = v.as_f64().unwrap_or(0.0);
                        let b = r.as_f64().unwrap_or(0.0);
                        Val::Num(if k == TokKind::Plus { a + b } else { a - b })
                    }
                };
            } else {
                break;
            }
        }
        v
    }

    fn parse_mul(&mut self) -> Val {
        let mut v = self.parse_unary();
        loop {
            let k = self.peek().kind;
            if matches!(k, TokKind::Star | TokKind::Slash | TokKind::Percent) {
                self.advance();
                let r = self.parse_unary();
                v = match (k, v, r) {
                    (TokKind::Star, Val::Vec(a, n), Val::Num(s))
                    | (TokKind::Star, Val::Num(s), Val::Vec(a, n)) => {
                        Val::Vec([a[0] * s, a[1] * s, a[2] * s], n)
                    }
                    (TokKind::Slash, Val::Vec(a, n), Val::Num(s)) => {
                        let inv = if abs_f64(s) > 1e-12 { 1.0 / s } else { 0.0 };
                        Val::Vec([a[0] * inv, a[1] * inv, a[2] * inv], n)
                    }
                    _ => {
                        let a = v.as_f64().unwrap_or(0.0);
                        let b = r.as_f64().unwrap_or(0.0);
                        Val::Num(match k {
                            TokKind::Star => a * b,
                            TokKind::Slash => if abs_f64(b) > 1e-12 { a / b } else { 0.0 },
                            _ => if abs_f64(b) > 1e-12 { a % b } else { 0.0 },
                        })
                    }
                };
            } else {
                break;
            }
        }
        v
    }

    fn parse_unary(&mut self) -> Val {
        if self.eat(TokKind::Minus) {
            let v = self.parse_unary();
            match v {
                Val::Vec(a, n) => Val::Vec([-a[0], -a[1], -a[2]], n),
                _ => Val::Num(-v.as_f64().unwrap_or(0.0)),
            }
        } else if self.eat(TokKind::Plus) {
            self.parse_unary()
        } else if self.eat(TokKind::Bang) {
            let v = self.parse_unary();
            Val::Bool(!v.as_bool())
        } else {
            self.parse_postfix()
        }
    }

    fn parse_postfix(&mut self) -> Val {
        let mut v = self.parse_primary();
        loop {
            if self.eat(TokKind::LBracket) {
                let idx = self.parse_expr().as_f64().unwrap_or(0.0) as isize;
                self.eat(TokKind::RBracket);
                if let Val::Vec(a, n) = v {
                    if idx >= 0 && (idx as usize) < n as usize {
                        v = Val::Num(a[idx as usize]);
                    } else {
                        v = Val::Num(0.0);
                    }
                }
            } else if self.eat(TokKind::Dot) {
                let f = self.advance();
                let s = self.slice(f);
                if let Val::Vec(a, _) = v {
                    if s == b"x" { v = Val::Num(a[0]); }
                    else if s == b"y" { v = Val::Num(a[1]); }
                    else if s == b"z" { v = Val::Num(a[2]); }
                }
            } else {
                break;
            }
        }
        v
    }

    fn parse_primary(&mut self) -> Val {
        let t = self.peek();
        match t.kind {
            TokKind::Num => {
                self.advance();
                Val::Num(t.num)
            }
            TokKind::Str => {
                self.advance();
                Val::Str(t.start, t.len)
            }
            TokKind::LParen => {
                self.advance();
                let v = self.parse_expr();
                if !self.eat(TokKind::RParen) {
                    self.set_error(t.line, b"Expected ')'");
                }
                v
            }
            TokKind::LBracket => {
                self.advance();
                let mut arr = [0.0f64; 3];
                let mut cnt = 0u8;
                if self.peek().kind != TokKind::RBracket {
                    loop {
                        let elem = self.parse_expr();
                        if (cnt as usize) < 3 {
                            arr[cnt as usize] = elem.as_f64().unwrap_or(0.0);
                            cnt += 1;
                        }
                        if !self.eat(TokKind::Comma) {
                            break;
                        }
                        if self.peek().kind == TokKind::RBracket {
                            break;
                        }
                    }
                }
                if !self.eat(TokKind::RBracket) {
                    self.set_error(t.line, b"Expected ']'");
                }
                Val::Vec(arr, cnt)
            }
            TokKind::Ident => {
                self.advance();
                let name = self.slice(t);
                if self.peek().kind == TokKind::LParen {
                    self.eval_builtin_fn(name, t.line)
                } else if name == b"true" {
                    Val::Bool(true)
                } else if name == b"false" {
                    Val::Bool(false)
                } else if name == b"PI" {
                    Val::Num(PI)
                } else if let Some(val) = self.get_var(name) {
                    val
                } else {
                    self.set_error(t.line, b"Undefined variable");
                    Val::Num(0.0)
                }
            }
            _ => {
                self.set_error(t.line, b"Unexpected token in expression");
                self.advance();
                Val::Num(0.0)
            }
        }
    }

    fn eval_builtin_fn(&mut self, name: &[u8], line: u16) -> Val {
        self.eat(TokKind::LParen);
        let mut args = [Val::Num(0.0); 4];
        let mut argc = 0usize;
        if self.peek().kind != TokKind::RParen {
            loop {
                let v = self.parse_expr();
                if argc < 4 {
                    args[argc] = v;
                    argc += 1;
                }
                if !self.eat(TokKind::Comma) {
                    break;
                }
                if self.peek().kind == TokKind::RParen {
                    break;
                }
            }
        }
        self.eat(TokKind::RParen);

        let a0 = args[0].as_f64().unwrap_or(0.0);
        let a1 = args[1].as_f64().unwrap_or(0.0);
        if name == b"sin" { return Val::Num(sin_deg(a0)); }
        if name == b"cos" { return Val::Num(cos_deg(a0)); }
        if name == b"tan" { return Val::Num(tan_deg(a0)); }
        if name == b"atan2" { return Val::Num(atan2_rad(a0, a1) * RAD_TO_DEG); }
        if name == b"sqrt" { return Val::Num(sqrt_f64(a0)); }
        if name == b"abs" { return Val::Num(abs_f64(a0)); }
        if name == b"floor" { return Val::Num(floor_f64(a0)); }
        if name == b"ceil" { return Val::Num(ceil_f64(a0)); }
        if name == b"round" { return Val::Num(round_f64(a0)); }
        if name == b"sign" {
            return Val::Num(if a0 > 0.0 { 1.0 } else if a0 < 0.0 { -1.0 } else { 0.0 });
        }
        if name == b"min" { return Val::Num(min_f64(a0, a1)); }
        if name == b"max" { return Val::Num(max_f64(a0, a1)); }
        if name == b"pow" { return Val::Num(pow_f64(a0, a1)); }
        if name == b"norm" {
            if let Some(v) = args[0].as_vec3(0.0) {
                return Val::Num(v.len());
            }
            return Val::Num(abs_f64(a0));
        }
        if name == b"cross" {
            if let (Some(u), Some(v)) = (args[0].as_vec3(0.0), args[1].as_vec3(0.0)) {
                let c = u.cross(v);
                return Val::Vec([c.x, c.y, c.z], 3);
            }
        }
        self.set_error(line, b"Unknown function");
        Val::Num(0.0)
    }

    fn parse_call_args(&mut self) -> ([CallArg; MAX_ARGS], usize) {
        let mut args = [CallArg::EMPTY; MAX_ARGS];
        let mut argc = 0usize;
        if !self.eat(TokKind::LParen) {
            return (args, 0);
        }
        if self.peek().kind != TokKind::RParen {
            loop {
                let mut nstart = 0u16;
                let mut nlen = 0u16;
                if self.peek().kind == TokKind::Ident && self.peek_n(1).kind == TokKind::Eq {
                    let nt = self.advance();
                    self.advance(); // '='
                    nstart = nt.start;
                    nlen = nt.len;
                }
                let val = self.parse_expr();
                if argc < MAX_ARGS {
                    args[argc] = CallArg {
                        name_start: nstart,
                        name_len: nlen,
                        val,
                    };
                    argc += 1;
                }
                if !self.eat(TokKind::Comma) {
                    break;
                }
                if self.peek().kind == TokKind::RParen {
                    break;
                }
            }
        }
        if !self.eat(TokKind::RParen) {
            self.set_error(self.peek().line, b"Expected ')'");
        }
        (args, argc)
    }

    fn find_arg<'b>(&self, args: &'b [CallArg], name: &[u8], pos_idx: usize) -> Option<Val> {
        for a in args {
            if a.name_len > 0 {
                let s = a.name_start as usize;
                let e = (s + a.name_len as usize).min(self.src.len());
                if &self.src[s..e] == name {
                    return Some(a.val);
                }
            }
        }
        // Check positional arg at pos_idx (counting only unnamed args)
        let mut p = 0usize;
        for a in args {
            if a.name_len == 0 {
                if p == pos_idx {
                    return Some(a.val);
                }
                p += 1;
            }
        }
        None
    }

    // ---- Statements & Geometry ----

    fn exec_block_or_stmt(
        &mut self,
        xf: Mat4,
        color: u32,
        highlight: bool,
        sink: &mut GeomSink<'_>,
    ) {
        if self.eval_depth >= MAX_EVAL_DEPTH {
            self.set_error(self.peek().line, b"Max recursion depth");
            self.skip_stmt();
            return;
        }
        self.eval_depth += 1;
        if self.eat(TokKind::LBrace) {
            self.push_scope();
            while self.peek().kind != TokKind::RBrace && self.peek().kind != TokKind::Eof {
                self.exec_stmt(xf, color, highlight, sink);
            }
            if !self.eat(TokKind::RBrace) {
                self.set_error(self.peek().line, b"Expected '}'");
            }
            self.pop_scope();
        } else {
            self.exec_stmt(xf, color, highlight, sink);
        }
        self.eval_depth -= 1;
    }

    fn exec_stmt(&mut self, xf: Mat4, color: u32, highlight: bool, sink: &mut GeomSink<'_>) {
        if self.eval_depth >= MAX_EVAL_DEPTH {
            self.set_error(self.peek().line, b"Max recursion depth");
            self.skip_stmt();
            return;
        }

        // Skip stray semicolons
        while self.eat(TokKind::Semi) {}
        if self.peek().kind == TokKind::Eof || self.peek().kind == TokKind::RBrace {
            return;
        }

        // Modifiers: * (disable), # (highlight), ! (ignore/pass)
        if self.eat(TokKind::Star) {
            self.skip_stmt();
            return;
        }
        if self.eat(TokKind::Hash) {
            self.exec_stmt(xf, 0x00FF5577, true, sink);
            return;
        }
        if self.eat(TokKind::Bang) {
            self.exec_stmt(xf, color, highlight, sink);
            return;
        }

        // Block `{ ... }`
        if self.peek().kind == TokKind::LBrace {
            self.exec_block_or_stmt(xf, color, highlight, sink);
            return;
        }

        let t = self.peek();
        if t.kind != TokKind::Ident {
            self.set_error(t.line, b"Expected statement");
            self.advance();
            return;
        }

        let name = self.slice(t);

        // Assignment `var = expr;`
        if self.peek_n(1).kind == TokKind::Eq {
            self.advance(); // ident
            self.advance(); // '='
            let val = self.parse_expr();
            self.eat(TokKind::Semi);
            self.set_var(name, val);
            return;
        }

        // `module name(...) { ... }`
        if name == b"module" {
            self.advance();
            let mname_tok = self.advance();
            let mname = self.slice(mname_tok);
            let mut mdef = ModuleDef::EMPTY;
            mdef.name_len = copy_name(&mut mdef.name, mname);
            if self.eat(TokKind::LParen) {
                if self.peek().kind != TokKind::RParen {
                    loop {
                        let ptok = self.advance();
                        let pname = self.slice(ptok);
                        let mut pdef = ParamDef::EMPTY;
                        pdef.name_len = copy_name(&mut pdef.name, pname);
                        if self.eat(TokKind::Eq) {
                            pdef.default_tok = Some(self.pos as u16);
                            self.skip_expr_until_comma_or_rparen();
                        }
                        if (mdef.param_count as usize) < MAX_PARAMS {
                            mdef.params[mdef.param_count as usize] = pdef;
                            mdef.param_count += 1;
                        }
                        if !self.eat(TokKind::Comma) {
                            break;
                        }
                        if self.peek().kind == TokKind::RParen {
                            break;
                        }
                    }
                }
                self.eat(TokKind::RParen);
            }
            mdef.body_tok = self.pos as u16;
            self.skip_stmt();
            if *self.mod_count < MAX_MODULES {
                self.modules[*self.mod_count] = mdef;
                *self.mod_count += 1;
            }
            return;
        }

        // `if (cond) stmt [else stmt]`
        if name == b"if" {
            self.advance();
            self.eat(TokKind::LParen);
            let cond = self.parse_expr().as_bool();
            self.eat(TokKind::RParen);
            if cond {
                self.exec_block_or_stmt(xf, color, highlight, sink);
                if self.peek().kind == TokKind::Ident && self.slice(self.peek()) == b"else" {
                    self.advance();
                    self.skip_stmt();
                }
            } else {
                self.skip_stmt();
                if self.peek().kind == TokKind::Ident && self.slice(self.peek()) == b"else" {
                    self.advance();
                    self.exec_block_or_stmt(xf, color, highlight, sink);
                }
            }
            return;
        }

        // `for (i = [start : end])` / `for (i = [start : step : end])` / `for (i = [a, b, ...])`
        if name == b"for" {
            self.exec_for(xf, color, highlight, sink);
            return;
        }

        // Module/Transform/CSG/Primitive invocation
        self.advance(); // consume name
        let (args_arr, argc) = self.parse_call_args();
        let args = &args_arr[..argc];

        // --- Transforms ---
        if name == b"translate" {
            let v = self
                .find_arg(args, b"v", 0)
                .and_then(|x| x.as_vec3(0.0))
                .unwrap_or(Vec3::ZERO);
            self.exec_block_or_stmt(xf * Mat4::translate(v), color, highlight, sink);
            return;
        }
        if name == b"rotate" {
            let a0 = self.find_arg(args, b"a", 0);
            let v_arg = self.find_arg(args, b"v", 1);
            let rmat = match (a0, v_arg) {
                (Some(Val::Num(deg)), Some(v)) => {
                    Mat4::rotate_axis_deg(deg, v.as_vec3(0.0).unwrap_or(Vec3::new(0.0, 0.0, 1.0)))
                }
                (Some(Val::Num(deg)), None) => Mat4::rotate_z(deg),
                (Some(v), _) => Mat4::rotate_euler_deg(v.as_vec3(0.0).unwrap_or(Vec3::ZERO)),
                _ => Mat4::identity(),
            };
            self.exec_block_or_stmt(xf * rmat, color, highlight, sink);
            return;
        }
        if name == b"scale" {
            let v = self
                .find_arg(args, b"v", 0)
                .and_then(|x| x.as_vec3(1.0))
                .unwrap_or(Vec3::new(1.0, 1.0, 1.0));
            self.exec_block_or_stmt(xf * Mat4::scale(v), color, highlight, sink);
            return;
        }
        if name == b"mirror" {
            let v = self
                .find_arg(args, b"v", 0)
                .and_then(|x| x.as_vec3(0.0))
                .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
            self.exec_block_or_stmt(xf * Mat4::mirror(v), color, highlight, sink);
            return;
        }
        if name == b"color" {
            let next_col = if highlight {
                color
            } else if let Some(cval) = self.find_arg(args, b"c", 0) {
                match cval {
                    Val::Str(s, l) => {
                        let ss = s as usize;
                        let ee = (ss + l as usize).min(self.src.len());
                        parse_named_color(&self.src[ss..ee]).unwrap_or(color)
                    }
                    Val::Vec(a, n) if n >= 3 => {
                        let r = (clamp_f64(a[0], 0.0, 1.0) * 255.0) as u32;
                        let g = (clamp_f64(a[1], 0.0, 1.0) * 255.0) as u32;
                        let b = (clamp_f64(a[2], 0.0, 1.0) * 255.0) as u32;
                        (r << 16) | (g << 8) | b
                    }
                    _ => color,
                }
            } else {
                color
            };
            self.exec_block_or_stmt(xf, next_col, highlight, sink);
            return;
        }

        // --- CSG Combinators ---
        if name == b"union" {
            match sink {
                GeomSink::Mesh { .. } => self.exec_block_or_stmt(xf, color, highlight, sink),
                GeomSink::Csg { .. } => self.exec_csg_op(0, xf, color, highlight, sink),
            }
            return;
        }
        if name == b"difference" {
            self.exec_csg_op(1, xf, color, highlight, sink);
            return;
        }
        if name == b"intersection" {
            self.exec_csg_op(2, xf, color, highlight, sink);
            return;
        }

        // --- Primitives ---
        if name == b"cube" {
            let size = self
                .find_arg(args, b"size", 0)
                .and_then(|x| x.as_vec3(1.0))
                .unwrap_or(Vec3::new(1.0, 1.0, 1.0));
            let center = self
                .find_arg(args, b"center", 1)
                .map(|x| x.as_bool())
                .unwrap_or(false);
            self.eat(TokKind::Semi);
            emit_cube(sink, &xf, size, center, color);
            return;
        }

        if name == b"sphere" {
            let r = if let Some(rv) = self.find_arg(args, b"r", 0).and_then(|x| x.as_f64()) {
                rv
            } else if let Some(dv) = self.find_arg(args, b"d", 0).and_then(|x| x.as_f64()) {
                dv * 0.5
            } else {
                1.0
            };
            let fn_segs = self
                .find_arg(args, b"$fn", 99)
                .and_then(|x| x.as_f64())
                .map(|v| (round_f64(v) as isize).clamp(6, 32) as usize)
                .unwrap_or_else(|| self.get_fn());
            self.eat(TokKind::Semi);
            let capped_fn = match sink {
                GeomSink::Csg { .. } => fn_segs.min(18),
                GeomSink::Mesh { .. } => fn_segs,
            };
            emit_sphere(sink, &xf, r, capped_fn, color);
            return;
        }

        if name == b"cylinder" || name == b"cone" {
            let is_cone = name == b"cone";
            let h = self
                .find_arg(args, b"h", 0)
                .and_then(|x| x.as_f64())
                .unwrap_or(10.0);
            let r_def = self
                .find_arg(args, b"r", 1)
                .and_then(|x| x.as_f64())
                .or_else(|| self.find_arg(args, b"d", 1).and_then(|x| x.as_f64()).map(|d| d * 0.5));
            let r1 = self
                .find_arg(args, b"r1", 1)
                .and_then(|x| x.as_f64())
                .or_else(|| self.find_arg(args, b"d1", 99).and_then(|x| x.as_f64()).map(|d| d * 0.5))
                .or(r_def)
                .unwrap_or(5.0);
            let r2 = if is_cone {
                0.0
            } else {
                self.find_arg(args, b"r2", 2)
                    .and_then(|x| x.as_f64())
                    .or_else(|| self.find_arg(args, b"d2", 99).and_then(|x| x.as_f64()).map(|d| d * 0.5))
                    .or(r_def)
                    .unwrap_or(r1)
            };
            let center = self
                .find_arg(args, b"center", 3)
                .map(|x| x.as_bool())
                .unwrap_or(false);
            let fn_segs = self
                .find_arg(args, b"$fn", 99)
                .and_then(|x| x.as_f64())
                .map(|v| (round_f64(v) as isize).clamp(3, 36) as usize)
                .unwrap_or_else(|| self.get_fn());
            self.eat(TokKind::Semi);
            let capped_fn = match sink {
                GeomSink::Csg { .. } => fn_segs.min(22),
                GeomSink::Mesh { .. } => fn_segs,
            };
            emit_cylinder(sink, &xf, h, r1, r2, center, capped_fn, color);
            return;
        }

        if name == b"torus" {
            let maj = self
                .find_arg(args, b"R", 0)
                .and_then(|x| x.as_f64())
                .unwrap_or(10.0);
            let min = self
                .find_arg(args, b"r", 1)
                .and_then(|x| x.as_f64())
                .unwrap_or(3.0);
            let fn_segs = self
                .find_arg(args, b"$fn", 99)
                .and_then(|x| x.as_f64())
                .map(|v| (round_f64(v) as isize).clamp(6, 32) as usize)
                .unwrap_or_else(|| self.get_fn());
            self.eat(TokKind::Semi);
            emit_torus(sink, &xf, maj, min, fn_segs, color);
            return;
        }

        if name == b"tesseract" {
            let size = self
                .find_arg(args, b"size", 0)
                .and_then(|x| x.as_f64())
                .unwrap_or(16.0);
            let xw = self.find_arg(args, b"xw", 1).and_then(|x| x.as_f64()).unwrap_or(25.0);
            let yw = self.find_arg(args, b"yw", 2).and_then(|x| x.as_f64()).unwrap_or(15.0);
            let zw = self.find_arg(args, b"zw", 3).and_then(|x| x.as_f64()).unwrap_or(0.0);
            self.eat(TokKind::Semi);
            if let GeomSink::Mesh { mesh, .. } = sink {
                emit_tesseract(mesh, &xf, size, xw, yw, zw, color);
            }
            return;
        }

        // --- User-defined module call ---
        let mut found_mod: Option<ModuleDef> = None;
        for m in 0..*self.mod_count {
            let mlen = self.modules[m].name_len as usize;
            if &self.modules[m].name[..mlen] == name {
                found_mod = Some(self.modules[m]);
                break;
            }
        }
        if let Some(mdef) = found_mod {
            self.eat(TokKind::Semi);
            let saved_pos = self.pos;
            self.push_scope();
            for pi in 0..(mdef.param_count as usize) {
                let pdef = mdef.params[pi];
                let pname = &pdef.name[..pdef.name_len as usize];
                let val = if let Some(v) = self.find_arg(args, pname, pi) {
                    v
                } else if let Some(dtok) = pdef.default_tok {
                    self.pos = dtok as usize;
                    self.parse_expr()
                } else {
                    Val::Num(0.0)
                };
                self.set_var(pname, val);
            }
            self.pos = mdef.body_tok as usize;
            self.exec_block_or_stmt(xf, color, highlight, sink);
            self.pop_scope();
            self.pos = saved_pos;
            return;
        }

        self.set_error(t.line, b"Unknown module or primitive");
        self.skip_stmt();
    }

    fn exec_for(&mut self, xf: Mat4, color: u32, highlight: bool, sink: &mut GeomSink<'_>) {
        self.advance(); // 'for'
        if !self.eat(TokKind::LParen) {
            self.set_error(self.peek().line, b"Expected '(' after for");
            self.skip_stmt();
            return;
        }
        let vtok = self.advance();
        let vname = self.slice(vtok);
        if !self.eat(TokKind::Eq) {
            self.set_error(vtok.line, b"Expected '=' in for");
            self.skip_stmt();
            return;
        }
        if !self.eat(TokKind::LBracket) {
            self.set_error(self.peek().line, b"Expected '[' in for range");
            self.skip_stmt();
            return;
        }

        // Parse either [a : b], [a : step : b], or [v0, v1, ...]
        let mut iter_vals = [0.0f64; MAX_LOOP_ITERS];
        let mut iter_cnt = 0usize;

        if self.peek().kind != TokKind::RBracket {
            let first = self.parse_expr().as_f64().unwrap_or(0.0);
            if self.eat(TokKind::Colon) {
                let second = self.parse_expr().as_f64().unwrap_or(0.0);
                let (step, end) = if self.eat(TokKind::Colon) {
                    (second, self.parse_expr().as_f64().unwrap_or(0.0))
                } else {
                    (1.0, second)
                };
                if abs_f64(step) > 1e-9 {
                    let mut cur = first;
                    while iter_cnt < MAX_LOOP_ITERS {
                        if (step > 0.0 && cur > end + 1e-9) || (step < 0.0 && cur < end - 1e-9) {
                            break;
                        }
                        iter_vals[iter_cnt] = cur;
                        iter_cnt += 1;
                        cur += step;
                    }
                }
            } else {
                iter_vals[0] = first;
                iter_cnt = 1;
                while self.eat(TokKind::Comma) && iter_cnt < MAX_LOOP_ITERS {
                    if self.peek().kind == TokKind::RBracket {
                        break;
                    }
                    iter_vals[iter_cnt] = self.parse_expr().as_f64().unwrap_or(0.0);
                    iter_cnt += 1;
                }
            }
        }

        self.eat(TokKind::RBracket);
        self.eat(TokKind::RParen);

        let body_pos = self.pos;
        if iter_cnt == 0 {
            self.skip_stmt();
            return;
        }

        for idx in 0..iter_cnt {
            self.pos = body_pos;
            self.push_scope();
            self.set_var(vname, Val::Num(iter_vals[idx]));
            self.exec_block_or_stmt(xf, color, highlight, sink);
            self.pop_scope();
        }
    }

    /// csg_op: 0 = union, 1 = difference, 2 = intersection
    fn exec_csg_op(
        &mut self,
        csg_op: u8,
        xf: Mat4,
        color: u32,
        highlight: bool,
        sink: &mut GeomSink<'_>,
    ) {
        if !self.eat(TokKind::LBrace) {
            self.exec_block_or_stmt(xf, color, highlight, sink);
            return;
        }

        let outer_is_mesh = matches!(sink, GeomSink::Mesh { .. });
        let arena = sink.arena_mut();
        let saved_poly_used = arena.poly_used;
        let saved_node_used = arena.node_used;

        self.push_scope();
        let mut acc_list: i32 = -1;
        let mut first = true;

        while self.peek().kind != TokKind::RBrace && self.peek().kind != TokKind::Eof {
            while self.eat(TokKind::Semi) {}
            if self.peek().kind == TokKind::RBrace || self.peek().kind == TokKind::Eof {
                break;
            }
            let is_decl = (self.peek().kind == TokKind::Ident && self.peek_n(1).kind == TokKind::Eq)
                || (self.peek().kind == TokKind::Ident && self.slice(self.peek()) == b"module");

            if is_decl {
                let mut dummy = GeomSink::Csg {
                    arena,
                    head: -1,
                    tail: -1,
                };
                self.exec_stmt(xf, color, highlight, &mut dummy);
                continue;
            }

            let child_list = {
                let mut child_sink = GeomSink::Csg {
                    arena,
                    head: -1,
                    tail: -1,
                };
                self.exec_stmt(xf, color, highlight, &mut child_sink);
                match child_sink {
                    GeomSink::Csg { head, .. } => head,
                    _ => -1,
                }
            };

            if child_list == -1 {
                if !first && csg_op == 2 {
                    acc_list = -1;
                }
                first = false;
                continue;
            }

            if first {
                acc_list = child_list;
                first = false;
            } else if csg_op == 0 {
                acc_list = arena.csg_union(acc_list, child_list);
            } else if csg_op == 1 {
                acc_list = arena.csg_subtract(acc_list, child_list);
            } else {
                acc_list = arena.csg_intersect(acc_list, child_list);
            }
        }
        self.eat(TokKind::RBrace);
        self.pop_scope();

        match sink {
            GeomSink::Mesh { mesh, csg } => {
                csg.emit_list_to_mesh(acc_list, mesh);
                if outer_is_mesh {
                    csg.poly_used = saved_poly_used;
                    csg.node_used = saved_node_used;
                }
            }
            GeomSink::Csg { arena, head, tail } => {
                if *head == -1 {
                    *head = acc_list;
                    let mut c = acc_list;
                    while c != -1 && arena.polys[c as usize].next != -1 {
                        c = arena.polys[c as usize].next;
                    }
                    *tail = c;
                } else if acc_list != -1 {
                    arena.polys[*tail as usize].next = acc_list;
                    let mut c = acc_list;
                    while arena.polys[c as usize].next != -1 {
                        c = arena.polys[c as usize].next;
                    }
                    *tail = c;
                }
            }
        }
    }
}

pub fn eval_scad(
    rt: &mut ScadRuntime,
    src: &[u8],
    t_anim: f64,
    mesh: &mut SceneMesh,
) -> EvalResult {
    mesh.reset();
    rt.csg.reset();
    rt.var_count = 0;
    rt.mod_count = 0;
    rt.tok_count = lex_scad(src, &mut rt.tokens);

    let mut parser = Parser {
        src,
        tokens: &rt.tokens[..rt.tok_count],
        pos: 0,
        vars: &mut rt.vars,
        var_count: &mut rt.var_count,
        modules: &mut rt.modules,
        mod_count: &mut rt.mod_count,
        scope_depth: 0,
        eval_depth: 0,
        has_err: false,
        err_line: 0,
        err_msg: [0; 64],
        err_msg_len: 0,
    };

    parser.set_var(b"$fn", Val::Num(18.0));
    parser.set_var(b"$t", Val::Num(t_anim));

    let mut sink = GeomSink::Mesh {
        mesh,
        csg: &mut rt.csg,
    };
    while parser.peek().kind != TokKind::Eof {
        parser.exec_stmt(Mat4::identity(), DEFAULT_MODEL_COLOR, false, &mut sink);
    }
    clean_coplanar_edges(mesh, &mut rt.edge_table);

    EvalResult {
        ok: !parser.has_err,
        error_line: parser.err_line,
        error_msg: parser.err_msg,
        error_msg_len: parser.err_msg_len,
    }
}
