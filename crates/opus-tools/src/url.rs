//! Pure-Rust `file:` URL parser matching RFC 3986 and `xiph/opusfile/src/http.c:op_parse_file_url`.

/// Attempts to parse `input` as a local `file:` URL, returning the percent-decoded filesystem path.
///
/// Matches `libopusfile` rules:
/// - Scheme must be case-insensitive `file:`.
/// - Supports `file:///abs/path`, `file://localhost/abs/path`, `file:/abs/path`, and `file:rel/path`.
/// - Rejects non-localhost hosts, `:port`, IP literals `[...]`, `?query`, `#fragment`,
///   invalid `%XX` escapes, and embedded NUL (`%00`) bytes.
/// - Returns `None` if `input` is not a `file:` URL or is not a valid local `file:` URL.
pub fn parse_file_url(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    if bytes.len() < 5 {
        return None;
    }
    if !bytes[..5].eq_ignore_ascii_case(b"file:") {
        return None;
    }

    let rest = &input[5..];
    let raw_path = if let Some(after_slashes) = rest.strip_prefix("//") {
        if after_slashes.starts_with('/') {
            // file:///abs/path (empty authority)
            after_slashes
        } else {
            // file://host/abs/path — host must be "localhost" (case-insensitive, no port)
            let slash_pos = after_slashes.find('/')?;
            let host_raw = &after_slashes[..slash_pos];
            if host_raw.is_empty()
                || host_raw.len() > 27
                || host_raw.contains(':')
                || host_raw.contains('[')
                || host_raw.contains(']')
            {
                return None;
            }
            let host_decoded = percent_decode(host_raw)?;
            if !host_decoded.eq_ignore_ascii_case("localhost") {
                return None;
            }
            &after_slashes[slash_pos..]
        }
    } else {
        // file:rel/path or file:/abs/path
        rest
    };

    if raw_path.is_empty() || raw_path.contains('?') || raw_path.contains('#') {
        return None;
    }

    let decoded = percent_decode(raw_path)?;
    if decoded.is_empty() {
        return None;
    }
    Some(decoded)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            let val = (hi << 4) | lo;
            if val == 0 {
                return None;
            }
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::parse_file_url;

    #[test]
    fn parses_standard_file_urls() {
        assert_eq!(
            parse_file_url("file:///tmp/test%20file.opus").as_deref(),
            Some("/tmp/test file.opus")
        );
        assert_eq!(
            parse_file_url("FILE://LocalHost/tmp/a.opus").as_deref(),
            Some("/tmp/a.opus")
        );
        assert_eq!(
            parse_file_url("file:relative/audio.opus").as_deref(),
            Some("relative/audio.opus")
        );
        assert_eq!(
            parse_file_url("file:/abs/audio.opus").as_deref(),
            Some("/abs/audio.opus")
        );
    }

    #[test]
    fn rejects_invalid_or_remote_file_urls() {
        assert_eq!(parse_file_url("http://example.com/a.opus"), None);
        assert_eq!(parse_file_url("file://example.com/a.opus"), None);
        assert_eq!(parse_file_url("file://localhost:80/a.opus"), None);
        assert_eq!(parse_file_url("file:///tmp/a.opus?q=1"), None);
        assert_eq!(parse_file_url("file:///tmp/a.opus#frag"), None);
        assert_eq!(parse_file_url("file:///tmp/bad%00.opus"), None);
        assert_eq!(parse_file_url("file:///tmp/bad%ZZ.opus"), None);
        assert_eq!(parse_file_url("regular_file.opus"), None);
    }
}
