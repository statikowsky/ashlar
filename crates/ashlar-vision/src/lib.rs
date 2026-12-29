//! Looks at a picture with the Vision framework of macOS. All of it runs on
//! this computer. This crate knows only the bytes of an image file.

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
#[path = "other.rs"]
mod system;

pub use system::{go_slowly, print, version, words};

/// True if this system can look at a picture.
pub const WORKS: bool = cfg!(target_os = "macos");

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// A BMP file; `shade` gives the red, green and blue of a point.
    fn picture(shade: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        const SIDE: u32 = 240;
        let mut file = b"BM".to_vec();
        let numbers = [54 + SIDE * SIDE * 3, 0, 54, 40, SIDE, SIDE, 1 | 24 << 16];
        file.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
        file.extend([0; 24]);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let [red, green, blue] = shade(x, y);
                file.extend([blue, green, red]);
            }
        }
        file
    }

    #[test]
    fn pictures_that_look_alike_have_near_numbers() {
        go_slowly();
        let stripes = |wide: u32| picture(move |x, _| [(x / wide % 2 * 255) as u8; 3]);
        let sky = picture(|_, y| [90, 140, 255 - (y / 2) as u8]);
        let print = |file: Vec<u8>| print(&file).unwrap();
        let (one, near, other) = (print(stripes(12)), print(stripes(13)), print(sky));
        assert!(one.len() > 100 && one.len() == other.len());
        let distance = |a: &[f32], b: &[f32]| {
            let parts = a.iter().zip(b).map(|(a, b)| (a - b).powi(2));
            parts.sum::<f32>().sqrt()
        };
        assert!(distance(&one, &near) < distance(&one, &other) / 2.0);
        assert!(version() > 0);
    }

    #[test]
    fn a_picture_without_words_has_none() {
        assert_eq!(words(&picture(|_, _| [200; 3])).as_deref(), Ok(""));
        assert!(words(b"not a picture").is_err());
        assert!(print(b"not a picture").is_err());
    }
}
