//! Reads the description ("desc" tag) of an ICC profile, so a profile can be
//! shown by the name its maker gave it rather than its file name. Plain Rust,
//! so it is tested on every OS; it never panics on malformed input.

/// The profile's description, or `None` if the data has none that can be read.
/// Handles ICC v2 (`desc`, ASCII) and v4 (`mluc`, UTF-16), preferring English.
pub fn description(data: &[u8]) -> Option<String> {
    let count = be32(data, 128)? as usize;
    let (offset, size) = (0..count.min(1024)).find_map(|i| {
        let entry = 132 + i * 12;
        (data.get(entry..entry + 4)? == b"desc").then(|| {
            Some((
                be32(data, entry + 4)? as usize,
                be32(data, entry + 8)? as usize,
            ))
        })?
    })?;
    let tag = data.get(offset..offset.checked_add(size)?)?;
    let text = match tag.get(0..4)? {
        b"desc" => text_description(tag),
        b"mluc" => multi_localized(tag),
        _ => None,
    }?;
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// v2 textDescriptionType: a length, then NUL-terminated ASCII.
fn text_description(tag: &[u8]) -> Option<String> {
    let length = be32(tag, 8)? as usize;
    let bytes = tag.get(12..12usize.checked_add(length)?)?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// v4 multiLocalizedUnicodeType: records of language, country, UTF-16BE text.
fn multi_localized(tag: &[u8]) -> Option<String> {
    let count = be32(tag, 8)? as usize;
    let record_size = be32(tag, 12)? as usize;
    if record_size < 12 {
        return None;
    }
    let mut first = None;
    for i in 0..count.min(256) {
        let record = 16 + i * record_size;
        let language = tag.get(record..record + 2)?;
        let length = be32(tag, record + 4)? as usize;
        let offset = be32(tag, record + 8)? as usize;
        let bytes = tag.get(offset..offset.checked_add(length)?)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_be_bytes(c))
            .take_while(|&u| u != 0)
            .collect();
        let text = String::from_utf16_lossy(&units);
        if language == b"en" {
            return Some(text);
        }
        first.get_or_insert(text);
    }
    first
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile header with one `desc` tag holding `tag`.
    fn profile(tag: &[u8]) -> Vec<u8> {
        let mut data = vec![0u8; 128];
        data.extend(1u32.to_be_bytes());
        data.extend(b"desc");
        data.extend(144u32.to_be_bytes());
        data.extend((tag.len() as u32).to_be_bytes());
        data.extend(tag);
        data
    }

    fn v2(text: &str) -> Vec<u8> {
        let mut tag = b"desc\0\0\0\0".to_vec();
        tag.extend((text.len() as u32 + 1).to_be_bytes());
        tag.extend(text.as_bytes());
        tag.push(0);
        tag.extend([0u8; 12]); // Unicode and ScriptCode parts, empty.
        tag
    }

    fn v4(records: &[(&[u8; 2], &str)]) -> Vec<u8> {
        let mut tag = b"mluc\0\0\0\0".to_vec();
        tag.extend((records.len() as u32).to_be_bytes());
        tag.extend(12u32.to_be_bytes());
        let mut strings = Vec::new();
        let start = 16 + records.len() * 12;
        for (language, text) in records {
            let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            tag.extend(*language);
            tag.extend(b"US");
            tag.extend((units.len() as u32).to_be_bytes());
            tag.extend(((start + strings.len()) as u32).to_be_bytes());
            strings.extend(units);
        }
        tag.extend(strings);
        tag
    }

    #[test]
    fn reads_a_v2_description() {
        let data = profile(&v2("sRGB IEC61966-2.1"));
        assert_eq!(description(&data).as_deref(), Some("sRGB IEC61966-2.1"));
    }

    #[test]
    fn reads_a_v4_description_preferring_english() {
        let data = profile(&v4(&[(b"de", "Kalibriert"), (b"en", "Calibrated")]));
        assert_eq!(description(&data).as_deref(), Some("Calibrated"));
        let data = profile(&v4(&[(b"fr", "Étalonné")]));
        assert_eq!(description(&data).as_deref(), Some("Étalonné"));
    }

    #[test]
    fn malformed_data_gives_none() {
        assert_eq!(description(&[]), None);
        assert_eq!(description(&[0u8; 200]), None);
        let data = profile(&v2(""));
        assert_eq!(description(&data), None);
        let mut cut = profile(&v2("sRGB"));
        cut.truncate(150);
        assert_eq!(description(&cut), None);
        // A tag that points past the end.
        let mut data = profile(&v2("sRGB"));
        data[136..140].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(description(&data), None);
        let mut data = profile(&v4(&[(b"en", "x")]));
        data[144 + 12..144 + 16].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(description(&data), None);
    }
}
