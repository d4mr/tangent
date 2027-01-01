//! The chrome's value types: colors, lengths, geometry, shadows, touch phases
//! and encoded images, with no UI framework underneath them.
//!
//! The numeric semantics are load-bearing. Theme derivation, the OKLCH manifold
//! and the underlay's tests compare these values bit for bit, so the color
//! conversions, clamps, orderings and hashes here must not drift.

use std::cmp::Ordering;
use std::fmt::{self, Debug, Display, Formatter};
use std::hash::{Hash, Hasher};
use std::iter::Sum;
use std::ops::{
    Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Rem, RemAssign, Sub, SubAssign,
};

// --- Colors -------------------------------------------------------------------

/// An RGB hex code as an opaque [`Rgba`].
pub fn rgb(hex: u32) -> Rgba {
    let [_, r, g, b] = hex.to_be_bytes().map(|byte| (byte as f32) / 255.0);
    Rgba { r, g, b, a: 1.0 }
}

/// An RGBA hex code as an [`Rgba`].
pub fn rgba(hex: u32) -> Rgba {
    let [r, g, b, a] = hex.to_be_bytes().map(|byte| (byte as f32) / 255.0);
    Rgba { r, g, b, a }
}

#[derive(PartialEq, Clone, Copy, Default)]
#[repr(C)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Debug for Rgba {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "rgba({:#010x})", u32::from(*self))
    }
}

impl Rgba {
    pub fn blend(&self, other: Rgba) -> Self {
        if other.a >= 1.0 {
            other
        } else if other.a <= 0.0 {
            *self
        } else {
            Rgba {
                r: (self.r * (1.0 - other.a)) + (other.r * other.a),
                g: (self.g * (1.0 - other.a)) + (other.g * other.a),
                b: (self.b * (1.0 - other.a)) + (other.b * other.a),
                a: self.a,
            }
        }
    }

    pub fn alpha(&self, a: f32) -> Self {
        Rgba {
            a: a.clamp(0., 1.),
            ..*self
        }
    }

    pub fn opacity(&self, factor: f32) -> Self {
        Rgba {
            a: self.a * factor.clamp(0., 1.),
            ..*self
        }
    }
}

impl From<Rgba> for u32 {
    fn from(rgba: Rgba) -> Self {
        let r = (rgba.r * 255.0) as u32;
        let g = (rgba.g * 255.0) as u32;
        let b = (rgba.b * 255.0) as u32;
        let a = (rgba.a * 255.0) as u32;
        (r << 24) | (g << 16) | (b << 8) | a
    }
}

impl From<Hsla> for Rgba {
    fn from(color: Hsla) -> Self {
        let Hsla { h, s, l, a } = color;

        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - ((h * 6.0) % 2.0 - 1.0).abs());
        let m = l - c / 2.0;
        let cm = c + m;
        let xm = x + m;

        let (r, g, b) = match (h * 6.0).floor() as i32 {
            0 | 6 => (cm, xm, m),
            1 => (xm, cm, m),
            2 => (m, cm, xm),
            3 => (m, xm, cm),
            4 => (xm, m, cm),
            _ => (cm, m, xm),
        };

        Rgba {
            r: r.clamp(0., 1.),
            g: g.clamp(0., 1.),
            b: b.clamp(0., 1.),
            a,
        }
    }
}

/// A color as hue, saturation, lightness and alpha, each in `0..=1`.
///
/// Equality, ordering and hashing are by exact bits (`total_cmp`), so a color
/// can key a memo and two colors compare equal only when they paint the same.
#[derive(Default, Copy, Clone, Debug)]
#[repr(C)]
pub struct Hsla {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

impl PartialEq for Hsla {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl PartialOrd for Hsla {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Hsla {
    fn cmp(&self, other: &Self) -> Ordering {
        self.h
            .total_cmp(&other.h)
            .then(self.s.total_cmp(&other.s))
            .then(self.l.total_cmp(&other.l).then(self.a.total_cmp(&other.a)))
    }
}

impl Eq for Hsla {}

impl Hash for Hsla {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u32(u32::from_be_bytes(self.h.to_be_bytes()));
        state.write_u32(u32::from_be_bytes(self.s.to_be_bytes()));
        state.write_u32(u32::from_be_bytes(self.l.to_be_bytes()));
        state.write_u32(u32::from_be_bytes(self.a.to_be_bytes()));
    }
}

impl Display for Hsla {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "hsla({:.2}, {:.2}%, {:.2}%, {:.2})",
            self.h * 360.,
            self.s * 100.,
            self.l * 100.,
            self.a
        )
    }
}

/// An [`Hsla`] from plain values, each clamped to `0..=1`.
pub const fn hsla(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla {
        h: h.clamp(0., 1.),
        s: s.clamp(0., 1.),
        l: l.clamp(0., 1.),
        a: a.clamp(0., 1.),
    }
}

pub const fn black() -> Hsla {
    Hsla {
        h: 0.,
        s: 0.,
        l: 0.,
        a: 1.,
    }
}

pub const fn white() -> Hsla {
    Hsla {
        h: 0.,
        s: 0.,
        l: 1.,
        a: 1.,
    }
}

pub const fn transparent_black() -> Hsla {
    Hsla {
        h: 0.,
        s: 0.,
        l: 0.,
        a: 0.,
    }
}

impl Hsla {
    pub fn to_rgb(self) -> Rgba {
        self.into()
    }

    pub const fn black() -> Self {
        black()
    }

    pub const fn white() -> Self {
        white()
    }

    pub const fn transparent_black() -> Self {
        transparent_black()
    }

    pub fn is_transparent(&self) -> bool {
        self.a == 0.0
    }

    pub fn is_opaque(&self) -> bool {
        self.a == 1.0
    }

    /// `other` composited over `self`, keeping `self`'s alpha. An opaque
    /// `other` replaces `self` and a clear one leaves it, both exactly.
    pub fn blend(self, other: Hsla) -> Hsla {
        let alpha = other.a;
        if alpha >= 1.0 {
            other
        } else if alpha <= 0.0 {
            self
        } else {
            Hsla::from(Rgba::from(self).blend(Rgba::from(other)))
        }
    }

    pub fn grayscale(&self) -> Self {
        Hsla { s: 0., ..*self }
    }

    pub fn fade_out(&mut self, factor: f32) {
        self.a *= 1.0 - factor.clamp(0., 1.);
    }

    pub fn opacity(&self, factor: f32) -> Self {
        Hsla {
            a: self.a * factor.clamp(0., 1.),
            ..*self
        }
    }

    pub fn alpha(&self, a: f32) -> Self {
        Hsla {
            a: a.clamp(0., 1.),
            ..*self
        }
    }
}

impl From<Rgba> for Hsla {
    fn from(color: Rgba) -> Self {
        let Rgba { r, g, b, a } = color;

        let max = r.max(g.max(b));
        let min = r.min(g.min(b));
        let delta = max - min;

        let l = (max + min) / 2.0;
        let s = if l == 0.0 || l == 1.0 {
            0.0
        } else if l < 0.5 {
            delta / (2.0 * l)
        } else {
            delta / (2.0 - 2.0 * l)
        };

        let h = if delta == 0.0 {
            0.0
        } else if max == r {
            ((g - b) / delta).rem_euclid(6.0) / 6.0
        } else if max == g {
            ((b - r) / delta + 2.0) / 6.0
        } else {
            ((r - g) / delta + 4.0) / 6.0
        };

        Hsla { h, s, l, a }
    }
}

// --- Lengths ------------------------------------------------------------------

/// A length in logical pixels.
///
/// `==` is the float's, while ordering and hashing are by `total_cmp` and
/// bits, the combination every layout comparison in the chrome was written
/// against.
#[derive(Clone, Copy, Default, PartialEq)]
#[repr(transparent)]
pub struct Pixels(f32);

/// A length of `pixels` logical pixels.
pub const fn px(pixels: f32) -> Pixels {
    Pixels(pixels)
}

impl Pixels {
    pub const ZERO: Pixels = Pixels(0.0);
    pub const MAX: Pixels = Pixels(f32::MAX);
    pub const MIN: Pixels = Pixels(f32::MIN);

    pub fn as_f32(self) -> f32 {
        self.0
    }

    pub fn to_f64(self) -> f64 {
        self.0 as f64
    }

    pub fn floor(&self) -> Self {
        Self(self.0.floor())
    }

    pub fn round(&self) -> Self {
        Self(self.0.round())
    }

    pub fn ceil(&self) -> Self {
        Self(self.0.ceil())
    }

    pub fn pow(&self, exponent: f32) -> Self {
        Self(self.0.powf(exponent))
    }

    pub fn abs(&self) -> Self {
        Self(self.0.abs())
    }

    pub fn signum(&self) -> f32 {
        self.0.signum()
    }
}

impl Display for Pixels {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}px", self.0)
    }
}

impl Debug for Pixels {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        Display::fmt(self, f)
    }
}

impl Eq for Pixels {}

impl PartialOrd for Pixels {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pixels {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl Hash for Pixels {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl Add for Pixels {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl AddAssign for Pixels {
    fn add_assign(&mut self, rhs: Self) {
        self.0 += rhs.0;
    }
}

impl Sub for Pixels {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0)
    }
}

impl SubAssign for Pixels {
    fn sub_assign(&mut self, rhs: Self) {
        self.0 -= rhs.0;
    }
}

impl Neg for Pixels {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

impl Div for Pixels {
    type Output = f32;
    fn div(self, rhs: Self) -> f32 {
        self.0 / rhs.0
    }
}

impl Div<f32> for Pixels {
    type Output = Self;
    fn div(self, rhs: f32) -> Self {
        Self(self.0 / rhs)
    }
}

impl DivAssign<f32> for Pixels {
    fn div_assign(&mut self, rhs: f32) {
        self.0 /= rhs;
    }
}

impl Rem for Pixels {
    type Output = Self;
    fn rem(self, rhs: Self) -> Self {
        Self(self.0 % rhs.0)
    }
}

impl RemAssign for Pixels {
    fn rem_assign(&mut self, rhs: Self) {
        self.0 %= rhs.0;
    }
}

impl Mul<f32> for Pixels {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self(self.0 * rhs)
    }
}

impl Mul<Pixels> for f32 {
    type Output = Pixels;
    fn mul(self, rhs: Pixels) -> Pixels {
        rhs * self
    }
}

impl Mul<usize> for Pixels {
    type Output = Self;
    fn mul(self, rhs: usize) -> Self {
        self * (rhs as f32)
    }
}

impl Mul<Pixels> for usize {
    type Output = Pixels;
    fn mul(self, rhs: Pixels) -> Pixels {
        rhs * self
    }
}

impl MulAssign<f32> for Pixels {
    fn mul_assign(&mut self, rhs: f32) {
        self.0 *= rhs;
    }
}

impl Sum for Pixels {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |total, length| total + length)
    }
}

impl<'a> Sum<&'a Pixels> for Pixels {
    fn sum<I: Iterator<Item = &'a Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |total, length| total + *length)
    }
}

impl From<f32> for Pixels {
    fn from(pixels: f32) -> Self {
        Pixels(pixels)
    }
}

impl From<f64> for Pixels {
    fn from(pixels: f64) -> Self {
        Pixels(pixels as f32)
    }
}

impl From<u32> for Pixels {
    fn from(pixels: u32) -> Self {
        Pixels(pixels as f32)
    }
}

impl From<usize> for Pixels {
    fn from(pixels: usize) -> Self {
        Pixels(pixels as f32)
    }
}

impl From<Pixels> for f32 {
    fn from(pixels: Pixels) -> Self {
        pixels.0
    }
}

impl From<&Pixels> for f32 {
    fn from(pixels: &Pixels) -> Self {
        pixels.0
    }
}

impl From<Pixels> for f64 {
    fn from(pixels: Pixels) -> Self {
        pixels.0 as f64
    }
}

impl From<Pixels> for u32 {
    fn from(pixels: Pixels) -> Self {
        pixels.0 as u32
    }
}

impl From<Pixels> for usize {
    fn from(pixels: Pixels) -> Self {
        pixels.0 as usize
    }
}

// --- Geometry -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Point<T> {
    pub x: T,
    pub y: T,
}

pub const fn point<T>(x: T, y: T) -> Point<T> {
    Point { x, y }
}

impl<T: Display> Display for Point<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

impl<T: Add<Output = T>> Add for Point<T> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Point {
            x: self.x + rhs.x,
            y: self.y + rhs.y,
        }
    }
}

impl<T: Sub<Output = T>> Sub for Point<T> {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Point {
            x: self.x - rhs.x,
            y: self.y - rhs.y,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Size<T> {
    pub width: T,
    pub height: T,
}

pub const fn size<T>(width: T, height: T) -> Size<T> {
    Size { width, height }
}

impl<T: Debug> Debug for Size<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Size {{ {:?} × {:?} }}", self.width, self.height)
    }
}

impl<T: Display> Display for Size<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} × {}", self.width, self.height)
    }
}

impl<T: Add<Output = T>> Add for Size<T> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Size {
            width: self.width + rhs.width,
            height: self.height + rhs.height,
        }
    }
}

impl<T: Sub<Output = T>> Sub for Size<T> {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Size {
            width: self.width - rhs.width,
            height: self.height - rhs.height,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Bounds<T> {
    pub origin: Point<T>,
    pub size: Size<T>,
}

impl<T> Bounds<T> {
    pub const fn new(origin: Point<T>, size: Size<T>) -> Self {
        Bounds { origin, size }
    }
}

impl<T: Clone + Add<Output = T>> Bounds<T> {
    pub fn top(&self) -> T {
        self.origin.y.clone()
    }

    pub fn bottom(&self) -> T {
        self.origin.y.clone() + self.size.height.clone()
    }

    pub fn left(&self) -> T {
        self.origin.x.clone()
    }

    pub fn right(&self) -> T {
        self.origin.x.clone() + self.size.width.clone()
    }
}

impl Bounds<Pixels> {
    pub fn center(&self) -> Point<Pixels> {
        point(
            self.origin.x + self.size.width / 2.0,
            self.origin.y + self.size.height / 2.0,
        )
    }
}

impl<T: Clone + PartialOrd + Add<Output = T>> Bounds<T> {
    /// Whether `point` is inside: the top and left edges are, the bottom and
    /// right edges are not.
    pub fn contains(&self, point: &Point<T>) -> bool {
        point.x >= self.origin.x
            && point.x < self.origin.x.clone() + self.size.width.clone()
            && point.y >= self.origin.y
            && point.y < self.origin.y.clone() + self.size.height.clone()
    }
}

// --- Shadows and touch --------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct BoxShadow {
    pub color: Hsla,
    pub offset: Point<Pixels>,
    pub blur_radius: Pixels,
    pub spread_radius: Pixels,
    pub inset: bool,
}

/// The phase of a touch or trackpad motion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchPhase {
    Started,
    #[default]
    Moved,
    Ended,
    /// The system took the touch: unwind as if it never committed.
    Cancelled,
}

// --- Encoded images -----------------------------------------------------------

/// An encoded PNG. Held behind an `Arc` ([`crate::state::Png`]) so a render
/// hands out the same allocation, which is what the decode caches key on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngImage {
    bytes: Vec<u8>,
}

// Decode once on receipt. Cloning the panel model shares the bitmap.
pub(crate) fn read_icon<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<secant::prelude::Bitmap>, D::Error> {
    let encoded = <String as serde::Deserialize>::deserialize(d)?;
    if !encoded.is_ascii() || encoded.len() > 32768 || encoded.len() % 2 != 0 {
        return Ok(None);
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>();
    Ok(bytes
        .ok()
        .and_then(|b| secant::prelude::Bitmap::from_png(&b).ok()))
}

impl PngImage {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_exclude_their_far_edges() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(30.0), px(40.0)));
        assert!(bounds.contains(&point(px(10.0), px(20.0))));
        assert!(!bounds.contains(&point(px(40.0), px(20.0))));
        assert!(!bounds.contains(&point(px(10.0), px(60.0))));
        assert_eq!((bounds.right(), bounds.bottom()), (px(40.0), px(60.0)));
    }
}
