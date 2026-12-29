//! The colors of an image. The server sends a blurhash with each image: a
//! very small picture in a few characters. Thus a search for a color needs
//! no image file.

use std::f32::consts::PI;

/// The side of the small picture, in points.
const SIDE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    Brown,
    Grey,
    Black,
    White,
}

impl Color {
    pub const ALL: [Self; 11] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Brown,
        Self::Grey,
        Self::Black,
        Self::White,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::Brown => "brown",
            Self::Grey => "grey",
            Self::Black => "black",
            Self::White => "white",
        }
    }

    /// The name for a part of the linear RGB colors, as most people say it.
    fn of(rgb: [f32; 3]) -> Self {
        let [light, a, b] = oklab(rgb);
        let strength = a.hypot(b);
        // A dark color needs more strength before the eye sees it.
        if light < 0.25 || light < 0.32 && strength < 0.04 {
            return Self::Black;
        }
        if strength < 0.035 {
            return if light > 0.88 {
                Self::White
            } else {
                Self::Grey
            };
        }
        let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
        match hue {
            // Red with much white is pink, also when it is a little orange.
            5.0..42.0 if light > 0.72 && strength < 0.13 => Self::Pink,
            12.0..38.0 => Self::Red,
            38.0..100.0 if light < 0.62 && strength < 0.13 => Self::Brown,
            // The color of sand, of skin and of old paper.
            38.0..80.0 if strength < 0.07 => Self::Brown,
            38.0..75.0 => Self::Orange,
            // A dark yellow is olive.
            95.0..112.0 if light < 0.65 => Self::Green,
            75.0..112.0 => Self::Yellow,
            112.0..185.0 => Self::Green,
            185.0..285.0 => Self::Blue,
            285.0..335.0 => Self::Purple,
            // A dark pink is a dark red.
            _ if light < 0.55 => Self::Red,
            _ => Self::Pink,
        }
    }
}

/// How much of an image has each color, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shares([u8; Color::ALL.len()]);

impl Shares {
    pub fn of(self, color: Color) -> u8 {
        self.0[color as usize]
    }

    pub fn from_blurhash(hash: &str) -> Option<Self> {
        let mut counts = [0; Color::ALL.len()];
        for point in picture(hash)? {
            counts[Color::of(point) as usize] += 1;
        }
        Some(Self(
            counts.map(|count: usize| (count * 100 / (SIDE * SIDE)) as u8),
        ))
    }
}

/// A number in the base 83 of a blurhash.
fn number(text: &[u8]) -> Option<u32> {
    const DIGITS: &[u8] =
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";
    text.iter().try_fold(0, |sum, byte| {
        let digit = DIGITS.iter().position(|digit| digit == byte)?;
        Some(sum * 83 + digit as u32)
    })
}

/// The mean color, 0xRRGGBB.
pub(crate) fn mean(hash: &str) -> Option<u32> {
    number(hash.as_bytes().get(2..6)?).filter(|&color| color <= 0xFF_FFFF)
}

/// The small picture in linear RGB. A blurhash is a sum of cosine waves.
fn picture(hash: &str) -> Option<[[f32; 3]; SIDE * SIDE]> {
    let bytes = hash.as_bytes();
    let size = number(bytes.get(..1)?)? as usize;
    let (columns, rows) = (size % 9 + 1, size / 9 + 1);
    if bytes.len() != 4 + 2 * columns * rows {
        return None;
    }
    let most = (number(&bytes[1..2])? + 1) as f32 / 166.0;
    let mean = mean(hash)?;
    let mut waves = vec![[16, 8, 0].map(|shift| linear((mean >> shift & 0xFF) as f32 / 255.0))];
    for wave in bytes[6..].as_chunks::<2>().0 {
        let value = number(wave)?;
        waves.push([value / 361, value / 19 % 19, value % 19].map(|part| {
            let part = (part as f32 - 9.0) / 9.0;
            part * part.abs() * most
        }));
    }
    let wave = |step: usize, at: usize| (PI * step as f32 * (at as f32 + 0.5) / SIDE as f32).cos();
    let mut points = [[0.0; 3]; SIDE * SIDE];
    for (index, point) in points.iter_mut().enumerate() {
        let (x, y) = (index % SIDE, index / SIDE);
        for (number, color) in waves.iter().enumerate() {
            let height = wave(number % columns, x) * wave(number / columns, y);
            for (sum, part) in point.iter_mut().zip(color) {
                *sum += part * height;
            }
        }
    }
    Some(points)
}

fn linear(part: f32) -> f32 {
    if part <= 0.04045 {
        part / 12.92
    } else {
        ((part + 0.055) / 1.055).powf(2.4)
    }
}

/// The lightness, and the color as two numbers. The same distance here looks
/// like the same distance to the eye: <https://bottosson.github.io/posts/oklab/>
fn oklab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|part| part.clamp(0.0, 1.0));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(color: u32) -> Color {
        Color::of([16, 8, 0].map(|shift| linear((color >> shift & 0xFF) as f32 / 255.0)))
    }

    #[test]
    fn the_colors_have_their_usual_names() {
        for (color, names) in [
            (Color::Red, vec![0xFF0000, 0xC8483B, 0x8B1A1A, 0x701030]),
            (Color::Orange, vec![0xFFA500, 0xE08A3C, 0xD98032, 0xFF7F50]),
            (Color::Yellow, vec![0xFFFF00, 0xE8C552, 0xE3BE4B, 0xFFD700]),
            (Color::Green, vec![0x00FF00, 0x6E9665, 0x26592A, 0x808000]),
            (Color::Blue, vec![0x0000FF, 0x5F86AB, 0x87CEEB, 0x2C3E80]),
            (Color::Purple, vec![0x800080, 0x8A5CC2, 0x5B2C83]),
            (Color::Pink, vec![0xFFC0CB, 0xFF69B4, 0xE7A6A6]),
            (Color::Brown, vec![0x8A6B50, 0x6A5644, 0x5A3A1E, 0xC2A88C]),
            (Color::Grey, vec![0x808080, 0xA9ACB1, 0x4A4F57]),
            (Color::Black, vec![0x000000, 0x1B1B1B, 0x101418]),
            (Color::White, vec![0xFFFFFF, 0xF2F2F0]),
        ] {
            for value in names {
                assert_eq!(name(value), color, "{value:06X}");
            }
        }
    }

    #[test]
    fn a_blurhash_gives_the_share_of_each_color() {
        // One wave from the left to the right, dark blue to orange.
        let shares = Shares::from_blurhash("LEHV6nWB2yk8pyo0adR*.7kCMdnj").unwrap();
        let sum: u32 = shares.0.iter().map(|&share| u32::from(share)).sum();
        assert!((90..=100).contains(&sum), "{shares:?}");
        // One color only: the hash has no waves.
        let grey = Shares::from_blurhash(&hash("00", 0x80_8080)).unwrap();
        assert_eq!(grey.of(Color::Grey), 100);
        for bad in ["", "L", "LEHV", "00é", "LEHV6nWB2yk8pyo0adR*.7kCMdn"] {
            assert_eq!(Shares::from_blurhash(bad), None, "{bad}");
        }
    }

    /// A blurhash that starts with `start` and has this mean color.
    fn hash(start: &str, color: u32) -> String {
        const D: &[u8] =
            b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";
        let digits = [3, 2, 1, 0].map(|power| D[(color / 83_u32.pow(power) % 83) as usize]);
        start.chars().chain(digits.map(char::from)).collect()
    }

    #[test]
    fn the_mean_color_is_a_part_of_the_blurhash() {
        assert_eq!(mean(&hash("L0", 0x12_80FE)), Some(0x12_80FE));
        assert_eq!(mean("L"), None);
        assert_eq!(mean("L0~~~~"), None);
    }
}
