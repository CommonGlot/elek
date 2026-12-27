//! Bytes of a web page to UTF-8: HTTP charset, then <meta charset>, then valid UTF-8, then chardetng.

use encoding_rs::Encoding;
use std::borrow::Cow;

fn meta_charset(b: &[u8]) -> Option<&'static Encoding> {
    let head = &b[..b.len().min(4096)];
    let low: Vec<u8> = head.iter().map(|c| c.to_ascii_lowercase()).collect();
    let mut i = 0;
    while let Some(p) = memchr::memmem::find(&low[i..], b"charset") {
        let mut j = i + p + 7;
        while j < low.len() && (low[j] == b' ' || low[j] == b'=' || low[j] == b'"' || low[j] == b'\'') {
            j += 1;
        }
        let k = low[j..].iter().position(|&c| !(c.is_ascii_alphanumeric() || c == b'-' || c == b'_')).map_or(low.len(), |q| j + q);
        if k > j {
            if let Some(e) = Encoding::for_label(&low[j..k]) {
                return Some(e);
            }
        }
        i = i + p + 7;
    }
    None
}

/// Decode a page body. `http_charset` is the charset parameter of the Content-Type header, if any.
pub fn to_utf8<'a>(body: &'a [u8], http_charset: Option<&str>) -> Cow<'a, str> {
    let enc = http_charset.and_then(|c| Encoding::for_label(c.trim().as_bytes())).or_else(|| meta_charset(body));
    let enc = match enc {
        // a page that says latin1/ascii but is valid UTF-8 is UTF-8 in practice
        Some(e) if e != encoding_rs::UTF_8 && e != encoding_rs::WINDOWS_1252 => e,
        _ => {
            if let Ok(s) = std::str::from_utf8(body) {
                return Cow::Borrowed(s);
            }
            match enc {
                Some(e) if e == encoding_rs::WINDOWS_1252 => e,
                Some(e) if e == encoding_rs::UTF_8 => e,
                _ => {
                    let mut d = chardetng::EncodingDetector::new();
                    d.feed(&body[..body.len().min(65536)], body.len() <= 65536);
                    d.guess(None, true)
                }
            }
        }
    };
    let (s, _, _) = enc.decode(body);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_meta() {
        assert_eq!(to_utf8("héllo".as_bytes(), None), "héllo");
        let (b, _, _) = encoding_rs::WINDOWS_1251.encode("<meta charset=windows-1251>Привет");
        assert!(to_utf8(&b, None).contains("Привет"));
        assert!(to_utf8(&b, Some("windows-1251")).contains("Привет"));
    }
}
