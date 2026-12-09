//! Only the explicitly selected remote model is considered during local discovery.
pub fn shutter_name(mut data: &[u8]) -> bool {
    while let Some(&size) = data.first() {
        if size == 0 {
            break;
        }
        let Some(field) = data.get(1..=size as usize) else {
            return false;
        };
        if matches!(field.first(), Some(8 | 9)) && &field[1..] == b"AB Shutter3" {
            return true;
        }
        data = &data[1 + size as usize..];
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_name_is_exact_and_truncated_advertisements_are_not_candidates() {
        assert!(shutter_name(b"\x02\x01\x06\x0c\x09AB Shutter3"));
        assert!(shutter_name(b"\x0c\x08AB Shutter3"));
        assert!(!shutter_name(b"\x0c\x09AB Shutter"));
        assert!(!shutter_name(b"\x0d\x09AB Shutter30"));
        assert!(!shutter_name(b"\x0c\xffAB Shutter3"));
        assert!(!shutter_name(&[0]));
    }
}
