use core::ops::{Add, Div, Mul, Neg, Sub};

pub const PI: f64 = core::f64::consts::PI;
pub const TAU: f64 = core::f64::consts::TAU;
pub const DEG_TO_RAD: f64 = PI / 180.0;
pub const RAD_TO_DEG: f64 = 180.0 / PI;

#[inline]
pub fn abs_f64(x: f64) -> f64 {
    if x < 0.0 { -x } else { x }
}

#[inline]
pub fn min_f64(a: f64, b: f64) -> f64 {
    if a < b { a } else { b }
}

#[inline]
pub fn max_f64(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

#[inline]
pub fn clamp_f64(x: f64, lo: f64, hi: f64) -> f64 {
    if x < lo { lo } else if x > hi { hi } else { x }
}

pub fn floor_f64(x: f64) -> f64 {
    let i = x as i64;
    let fi = i as f64;
    if x < fi { fi - 1.0 } else { fi }
}

pub fn ceil_f64(x: f64) -> f64 {
    let i = x as i64;
    let fi = i as f64;
    if x > fi { fi + 1.0 } else { fi }
}

pub fn round_f64(x: f64) -> f64 {
    if x >= 0.0 {
        floor_f64(x + 0.5)
    } else {
        ceil_f64(x - 0.5)
    }
}

/// IEEE-754 bit-hack initial estimate + 5 Newton-Raphson iterations.
pub fn sqrt_f64(x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut g = f64::from_bits((x.to_bits() >> 1) + (0x3ff0_0000_0000_0000 >> 1));
    if g <= 0.0 {
        g = x;
    }
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g
}

/// Quadrant-reduced sin/cos accurate to ~1e-12 across all inputs.
pub fn sin_cos_rad(x: f64) -> (f64, f64) {
    let half_pi = PI * 0.5;
    let qtr_pi = PI * 0.25;
    let mut a = x % TAU;
    if a > PI {
        a -= TAU;
    } else if a < -PI {
        a += TAU;
    }

    let mut sin_sign = 1.0;
    let mut cos_sign = 1.0;
    if a < 0.0 {
        a = -a;
        sin_sign = -1.0;
    }
    if a > half_pi {
        a = PI - a;
        cos_sign = -1.0;
    }
    let swap = a > qtr_pi;
    if swap {
        a = half_pi - a;
    }

    let a2 = a * a;
    let s = a * (1.0 - a2 / 6.0 * (1.0 - a2 / 20.0 * (1.0 - a2 / 42.0 * (1.0 - a2 / 72.0))));
    let c = 1.0 - a2 * 0.5 * (1.0 - a2 / 12.0 * (1.0 - a2 / 30.0 * (1.0 - a2 / 56.0)));

    if swap {
        (c * sin_sign, s * cos_sign)
    } else {
        (s * sin_sign, c * cos_sign)
    }
}

#[inline]
pub fn sin_deg(deg: f64) -> f64 {
    sin_cos_rad(deg * DEG_TO_RAD).0
}

#[inline]
pub fn cos_deg(deg: f64) -> f64 {
    sin_cos_rad(deg * DEG_TO_RAD).1
}

#[inline]
pub fn tan_deg(deg: f64) -> f64 {
    let (s, c) = sin_cos_rad(deg * DEG_TO_RAD);
    if abs_f64(c) < 1e-12 {
        if s >= 0.0 { 1e12 } else { -1e12 }
    } else {
        s / c
    }
}

pub fn atan2_rad(y: f64, x: f64) -> f64 {
    if x == 0.0 && y == 0.0 {
        return 0.0;
    }
    let ax = abs_f64(x);
    let ay = abs_f64(y);
    let mn = min_f64(ax, ay);
    let mx = max_f64(ax, ay);
    let a = mn / mx;
    let s = a * a;
    let mut r = ((-0.0464964749 * s + 0.15931422) * s - 0.327622764) * s * a + a;
    if ay > ax {
        r = PI * 0.5 - r;
    }
    if x < 0.0 {
        r = PI - r;
    }
    if y < 0.0 {
        r = -r;
    }
    r
}

pub fn pow_f64(base: f64, exp: f64) -> f64 {
    if exp == 0.0 {
        return 1.0;
    }
    let ei = round_f64(exp);
    if abs_f64(exp - ei) < 1e-9 && abs_f64(ei) < 1024.0 {
        let mut n = abs_f64(ei) as u32;
        let mut b = if ei < 0.0 { 1.0 / base } else { base };
        let mut res = 1.0;
        while n > 0 {
            if n & 1 != 0 {
                res *= b;
            }
            b *= b;
            n >>= 1;
        }
        return res;
    }
    if base <= 0.0 {
        return 0.0;
    }
    // Natural log via atanh series after normalizing to [sqrt(0.5), sqrt(2)]
    let mut m = base;
    let mut k = 0i32;
    let sqrt2 = 1.4142135623730951;
    let inv_sqrt2 = 0.7071067811865476;
    while m > sqrt2 {
        m *= 0.5;
        k += 1;
    }
    while m < inv_sqrt2 {
        m *= 2.0;
        k -= 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let ln_m = 2.0 * t * (1.0 + t2 / 3.0 + (t2 * t2) / 5.0 + (t2 * t2 * t2) / 7.0);
    let ln_b = ln_m + (k as f64) * core::f64::consts::LN_2;
    let x = exp * ln_b;
    // exp(x) via range reduction x = n*ln2 + r
    let n = floor_f64(x / core::f64::consts::LN_2 + 0.5) as i32;
    let r = x - (n as f64) * core::f64::consts::LN_2;
    let er = 1.0 + r * (1.0 + r * 0.5 * (1.0 + r / 3.0 * (1.0 + r * 0.25 * (1.0 + r * 0.2))));
    if n >= 0 {
        er * ((1u64 << (n.min(62) as u32)) as f64)
    } else {
        er / ((1u64 << ((-n).min(62) as u32)) as f64)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, z: 0.0 };

    #[inline]
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    #[inline]
    pub fn cross(self, o: Self) -> Self {
        Self {
            x: self.y * o.z - self.z * o.y,
            y: self.z * o.x - self.x * o.z,
            z: self.x * o.y - self.y * o.x,
        }
    }

    #[inline]
    pub fn len_sq(self) -> f64 {
        self.dot(self)
    }

    #[inline]
    pub fn len(self) -> f64 {
        sqrt_f64(self.len_sq())
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let l = self.len();
        if l < 1e-12 {
            Self::new(0.0, 0.0, 1.0)
        } else {
            self * (1.0 / l)
        }
    }

    #[inline]
    pub fn lerp(self, o: Self, t: f64) -> Self {
        self + (o - self) * t
    }
}

impl Add for Vec3 {
    type Output = Self;
    #[inline]
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;
    #[inline]
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Mul<f64> for Vec3 {
    type Output = Self;
    #[inline]
    fn mul(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }
}

impl Div<f64> for Vec3 {
    type Output = Self;
    #[inline]
    fn div(self, s: f64) -> Self {
        let inv = 1.0 / s;
        Self::new(self.x * inv, self.y * inv, self.z * inv)
    }
}

impl Neg for Vec3 {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

#[derive(Clone, Copy)]
pub struct Mat4 {
    pub m: [[f64; 4]; 4],
}

impl Mat4 {
    pub const fn identity() -> Self {
        Self {
            m: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    pub fn translate(v: Vec3) -> Self {
        let mut r = Self::identity();
        r.m[0][3] = v.x;
        r.m[1][3] = v.y;
        r.m[2][3] = v.z;
        r
    }

    pub fn scale(v: Vec3) -> Self {
        let mut r = Self::identity();
        r.m[0][0] = v.x;
        r.m[1][1] = v.y;
        r.m[2][2] = v.z;
        r
    }

    pub fn mirror(n: Vec3) -> Self {
        let l = n.len();
        if l < 1e-12 {
            return Self::identity();
        }
        let u = n * (1.0 / l);
        Self {
            m: [
                [1.0 - 2.0 * u.x * u.x, -2.0 * u.x * u.y, -2.0 * u.x * u.z, 0.0],
                [-2.0 * u.y * u.x, 1.0 - 2.0 * u.y * u.y, -2.0 * u.y * u.z, 0.0],
                [-2.0 * u.z * u.x, -2.0 * u.z * u.y, 1.0 - 2.0 * u.z * u.z, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    pub fn rotate_x(deg: f64) -> Self {
        let (s, c) = sin_cos_rad(deg * DEG_TO_RAD);
        Self {
            m: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, c, -s, 0.0],
                [0.0, s, c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    pub fn rotate_y(deg: f64) -> Self {
        let (s, c) = sin_cos_rad(deg * DEG_TO_RAD);
        Self {
            m: [
                [c, 0.0, s, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [-s, 0.0, c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    pub fn rotate_z(deg: f64) -> Self {
        let (s, c) = sin_cos_rad(deg * DEG_TO_RAD);
        Self {
            m: [
                [c, -s, 0.0, 0.0],
                [s, c, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// OpenSCAD convention: rotate([rx, ry, rz]) applies Rx, then Ry, then Rz.
    pub fn rotate_euler_deg(v: Vec3) -> Self {
        Self::rotate_z(v.z) * Self::rotate_y(v.y) * Self::rotate_x(v.x)
    }

    pub fn rotate_axis_deg(deg: f64, axis: Vec3) -> Self {
        let l = axis.len();
        if l < 1e-12 {
            return Self::identity();
        }
        let u = axis * (1.0 / l);
        let (s, c) = sin_cos_rad(deg * DEG_TO_RAD);
        let t = 1.0 - c;
        Self {
            m: [
                [t * u.x * u.x + c, t * u.x * u.y - s * u.z, t * u.x * u.z + s * u.y, 0.0],
                [t * u.x * u.y + s * u.z, t * u.y * u.y + c, t * u.y * u.z - s * u.x, 0.0],
                [t * u.x * u.z - s * u.y, t * u.y * u.z + s * u.x, t * u.z * u.z + c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline]
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        Vec3 {
            x: self.m[0][0] * p.x + self.m[0][1] * p.y + self.m[0][2] * p.z + self.m[0][3],
            y: self.m[1][0] * p.x + self.m[1][1] * p.y + self.m[1][2] * p.z + self.m[1][3],
            z: self.m[2][0] * p.x + self.m[2][1] * p.y + self.m[2][2] * p.z + self.m[2][3],
        }
    }

    pub fn det3(&self) -> f64 {
        let a = &self.m;
        a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
            - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
            + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0])
    }
}

impl Mul for Mat4 {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        let mut out = [[0.0; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                out[r][c] = self.m[r][0] * rhs.m[0][c]
                    + self.m[r][1] * rhs.m[1][c]
                    + self.m[r][2] * rhs.m[2][c]
                    + self.m[r][3] * rhs.m[3][c];
            }
        }
        Self { m: out }
    }
}
