//! Converts between a file's bytes and the text shown in the editor.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

/// Decodes a file for editing. Returns `None` if saving the text again could
/// damage the file, because it is not UTF-8 or contains NUL characters.
pub fn decode(bytes: &[u8]) -> Option<(String, LineEnding)> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.contains('\0') {
        return None;
    }
    // Files with mixed line endings are left exactly as they are.
    let crlf = text.matches("\r\n").count();
    if crlf > 0 && crlf == text.matches('\n').count() {
        Some((text.replace("\r\n", "\n"), LineEnding::CrLf))
    } else {
        Some((text.to_owned(), LineEnding::Lf))
    }
}

pub fn encode(text: &str, ending: LineEnding) -> Vec<u8> {
    match ending {
        LineEnding::Lf => text.as_bytes().to_vec(),
        // Pasted text may bring its own CRLFs.
        LineEnding::CrLf => text
            .replace("\r\n", "\n")
            .replace('\n', "\r\n")
            .into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unedited_files_are_unchanged() {
        for bytes in [
            &b""[..],
            b"a\nb",
            b"a\r\nb\r\n",
            b"a\r\nb\n",
            b"\xef\xbb\xbfa\n\n",
        ] {
            let (text, ending) = decode(bytes).unwrap();
            assert_eq!(encode(&text, ending), bytes);
        }
    }

    #[test]
    fn new_lines_follow_the_file() {
        let (text, ending) = decode(b"a\r\n").unwrap();
        assert_eq!(encode(&(text + "b\n"), ending), b"a\r\nb\r\n");
    }

    #[test]
    fn unsafe_files_are_refused() {
        assert_eq!(decode(b"caf\xe9"), None);
        assert_eq!(decode(b"a\0b"), None);
    }
}
