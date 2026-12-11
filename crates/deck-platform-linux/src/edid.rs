//! The few EDID fields the X11 backend needs to name and recognise a
//! monitor. No OS calls here.

/// What an EDID block says about the monitor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edid {
    /// Three-letter PNP manufacturer ID, such as `AUS`.
    pub vendor: String,
    /// Manufacturer's product code.
    pub product: u16,
    /// The serial-number text descriptor, else the numeric serial when it is
    /// not zero, else empty.
    pub serial: String,
    /// The monitor-name descriptor, such as `PA279`.
    pub name: Option<String>,
}

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];
const TAG_SERIAL: u8 = 0xff;
const TAG_NAME: u8 = 0xfc;

/// Reads the base block; `None` if `bytes` is not an EDID.
pub fn parse(bytes: &[u8]) -> Option<Edid> {
    if bytes.len() < 128 || bytes[..8] != HEADER {
        return None;
    }
    let id = u16::from_be_bytes([bytes[8], bytes[9]]);
    let letter = |shift: u16| {
        let code = ((id >> shift) & 0x1f) as u8;
        (1..=26)
            .contains(&code)
            .then(|| char::from(b'A' + code - 1))
    };
    let vendor: String = [letter(10), letter(5), letter(0)]
        .into_iter()
        .collect::<Option<String>>()
        .unwrap_or_default();
    let product = u16::from_le_bytes([bytes[10], bytes[11]]);
    let number = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);

    let mut name = None;
    let mut serial_text = None;
    for start in [54, 72, 90, 108] {
        let d = &bytes[start..start + 18];
        if d[0] != 0 || d[1] != 0 || d[2] != 0 {
            continue; // a detailed timing, not a text descriptor
        }
        let text = text(&d[5..]);
        if text.is_empty() {
            continue;
        }
        match d[3] {
            TAG_NAME => name = Some(text),
            TAG_SERIAL => serial_text = Some(text),
            _ => {}
        }
    }
    let serial = serial_text.unwrap_or_else(|| {
        if number == 0 {
            String::new()
        } else {
            number.to_string()
        }
    });
    Some(Edid {
        vendor,
        product,
        serial,
        name,
    })
}

/// A descriptor's text: up to a line feed, trailing spaces removed,
/// printable ASCII only.
fn text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != b'\n' && b != 0)
        .filter(|b| b.is_ascii_graphic() || **b == b' ')
        .map(|&b| char::from(b))
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal EDID base block.
    pub(crate) fn block(
        vendor: &str,
        product: u16,
        number: u32,
        name: Option<&str>,
        serial: Option<&str>,
    ) -> Vec<u8> {
        let mut bytes = vec![0u8; 128];
        bytes[..8].copy_from_slice(&HEADER);
        let v: Vec<u16> = vendor.bytes().map(|b| u16::from(b - b'A' + 1)).collect();
        let id = (v[0] << 10) | (v[1] << 5) | v[2];
        bytes[8..10].copy_from_slice(&id.to_be_bytes());
        bytes[10..12].copy_from_slice(&product.to_le_bytes());
        bytes[12..16].copy_from_slice(&number.to_le_bytes());
        // The first descriptor stays a (fake) detailed timing.
        bytes[54] = 1;
        let mut put = |start: usize, tag: u8, text: &str| {
            bytes[start + 3] = tag;
            let mut field = [b' '; 13];
            field[..text.len()].copy_from_slice(text.as_bytes());
            if text.len() < 13 {
                field[text.len()] = b'\n';
            }
            bytes[start + 5..start + 18].copy_from_slice(&field);
        };
        if let Some(name) = name {
            put(72, TAG_NAME, name);
        }
        if let Some(serial) = serial {
            put(90, TAG_SERIAL, serial);
        }
        bytes
    }

    #[test]
    fn reads_vendor_product_name_and_serial() {
        let edid = parse(&block("AUS", 0x27a1, 77, Some("PA279"), Some("M3LMQS0"))).unwrap();
        assert_eq!(
            edid,
            Edid {
                vendor: "AUS".into(),
                product: 0x27a1,
                serial: "M3LMQS0".into(),
                name: Some("PA279".into()),
            }
        );
    }

    #[test]
    fn falls_back_to_the_numeric_serial() {
        let edid = parse(&block("ACM", 1, 1234, None, None)).unwrap();
        assert_eq!(edid.serial, "1234");
        assert_eq!(edid.name, None);
        assert_eq!(parse(&block("ACM", 1, 0, None, None)).unwrap().serial, "");
    }

    #[test]
    fn rejects_what_is_not_an_edid() {
        assert_eq!(parse(&[0; 128]), None);
        assert_eq!(parse(&HEADER), None);
    }
}
