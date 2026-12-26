//! Translate only drive and UNC paths at the display/Explorer boundary.
//! Never round-trip file names through a lossy Unicode conversion.
pub(super) fn ordinary(mut path: Vec<u16>) -> Vec<u16> {
    // Only ASCII can form a namespace prefix. Inspect at most eight units.
    let mut head = [0u8; 8];
    for (byte, &unit) in head.iter_mut().zip(&path) {
        *byte = u8::try_from(unit).unwrap_or_default();
    }
    if head.eq_ignore_ascii_case(br"\\?\UNC\") {
        path.splice(..8, r"\\".encode_utf16());
    } else if head.starts_with(br"\\?\") && head[4].is_ascii_alphabetic() && &head[5..7] == br":\" {
        path.drain(..4);
    }
    path
}

pub(super) fn display(path: Vec<u16>) -> String {
    let mut s = String::new();
    for c in char::decode_utf16(ordinary(path)) {
        // A literal escape must stay distinct from an unpaired surrogate.
        match c {
            Ok('%') => s.push_str("%25"),
            Ok(c) => s.push(c),
            Err(e) => s.push_str(&format!("%u{:04X}", e.unpaired_surrogate())),
        }
    }
    s
}

#[test]
fn display_drive_and_unc_paths_but_leave_device_names_alone() {
    for (input, plain) in [
        (r"\\?\C:\lab\out\Only on the old disk", r"C:\lab\out\Only on the old disk"),
        (r"\\?\D:\", r"D:\"),
        (r"\\?\UNC\server\share\Мои фото", r"\\server\share\Мои фото"),
        (r"\\?\unc\server\dir", r"\\server\dir"),
        (r"C:\lab", r"C:\lab"),
        (r"\\server\share", r"\\server\share"),
        (r"\\?\Volume{abc}\dir", r"\\?\Volume{abc}\dir"),
        (r"\\.\C:", r"\\.\C:"),
        (r"\\?\D:relative", r"\\?\D:relative"),
    ] {
        assert_eq!(display(input.encode_utf16().collect()), plain);
    }
}
