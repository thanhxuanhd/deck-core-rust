//! Writes Deck's icon as a Windows `.ico` for the installer and shortcuts:
//! `cargo run -p deck-app --example write_ico -- deck.ico`.

#[path = "../src/icon.rs"]
mod icon;

/// Sizes Windows picks from: small icons, the taskbar, Explorer's views.
const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

/// One icon image as a bottom-up 32-bit BMP, as `.ico` files store them.
fn bmp(size: u32) -> Vec<u8> {
    let rgba = icon::rgba(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut out = Vec::new();
    for value in [40, size, size * 2] {
        out.extend_from_slice(&value.to_le_bytes()); // header size, width, height (with mask)
    }
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&[0; 24]); // no compression, sizes and palette left to defaults
    for row in (0..size).rev() {
        for column in 0..size {
            let i = ((row * size + column) * 4) as usize;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    // The AND mask: all zero, transparency comes from the alpha channel.
    out.resize(out.len() + (mask_row * size) as usize, 0);
    out
}

fn main() -> std::io::Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| "deck.ico".into());
    let images: Vec<Vec<u8>> = SIZES.iter().map(|&s| bmp(s)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]); // reserved, type 1 (icon)
    out.extend_from_slice(&(SIZES.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * SIZES.len() as u32;
    for (&size, image) in SIZES.iter().zip(&images) {
        let side = if size >= 256 { 0 } else { size as u8 }; // 0 means 256
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(image.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in &images {
        out.extend_from_slice(image);
    }
    std::fs::write(&path, out)?;
    println!("wrote {path}");
    Ok(())
}
