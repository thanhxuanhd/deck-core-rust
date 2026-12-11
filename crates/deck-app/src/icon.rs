//! Deck's icon, drawn in code so the window, the tray and the Windows
//! installer share one picture: a small monitor, a light frame around a blue
//! screen, on a stand. `packaging/linux/deck.svg` draws the same shapes.

/// Rectangles on a 32 x 32 grid: `(left, top, right, bottom)`, ends excluded.
const FRAME: (u32, u32, u32, u32) = (2, 4, 30, 23);
const SCREEN: (u32, u32, u32, u32) = (4, 6, 28, 21);
const NECK: (u32, u32, u32, u32) = (14, 23, 18, 27);
const FOOT: (u32, u32, u32, u32) = (9, 27, 23, 29);

const BLUE: [u8; 4] = [0x3b, 0x82, 0xf6, 0xff];
const LIGHT: [u8; 4] = [0xe5, 0xe7, 0xeb, 0xff];

fn inside((left, top, right, bottom): (u32, u32, u32, u32), x: f64, y: f64) -> bool {
    x >= f64::from(left) && x < f64::from(right) && y >= f64::from(top) && y < f64::from(bottom)
}

/// The icon as `size` x `size` RGBA pixels, rows from the top.
pub fn rgba(size: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    let unit = 32.0 / f64::from(size);
    for row in 0..size {
        for column in 0..size {
            // Sample each pixel at its centre on the 32-unit grid.
            let (x, y) = (
                (f64::from(column) + 0.5) * unit,
                (f64::from(row) + 0.5) * unit,
            );
            let colour = if inside(SCREEN, x, y) {
                BLUE
            } else if [FRAME, NECK, FOOT].iter().any(|&r| inside(r, x, y)) {
                LIGHT
            } else {
                [0; 4]
            };
            pixels.extend_from_slice(&colour);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pixels: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn draws_the_same_picture_at_any_size() {
        for size in [16, 32, 256] {
            let pixels = rgba(size);
            assert_eq!(pixels.len(), (size * size * 4) as usize);
            assert_eq!(at(&pixels, size, 0, 0), [0; 4]);
            assert_eq!(at(&pixels, size, size / 2, size * 13 / 32), BLUE);
            // The frame, left of the screen.
            assert_eq!(at(&pixels, size, size * 3 / 32, size * 13 / 32), LIGHT);
        }
    }
}
