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
/// A byte-order mark decides first. A body that is valid UTF-8 is UTF-8 whatever its label says: pages that
/// declare windows-1251 or gb2312 but are written in UTF-8 are common, and legacy text is never valid UTF-8 by chance.
pub fn to_utf8<'a>(body: &'a [u8], http_charset: Option<&str>) -> Cow<'a, str> {
    if let Some((e, _)) = Encoding::for_bom(body) {
        return e.decode_with_bom_removal(body).0;
    }
    if let Ok(s) = std::str::from_utf8(body) {
        return Cow::Borrowed(s);
    }
    let enc = http_charset.and_then(|c| Encoding::for_label(c.trim().as_bytes())).or_else(|| meta_charset(body));
    let enc = match enc {
        Some(e) => e, // a UTF-8 label with a few broken bytes stays UTF-8
        None => {
            let mut d = chardetng::EncodingDetector::new();
            d.feed(&body[..body.len().min(65536)], body.len() <= 65536);
            d.guess(None, true)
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
        // declared windows-1251, written in UTF-8
        let u = "<meta charset=windows-1251>Привет".as_bytes();
        assert!(to_utf8(u, Some("windows-1251")).contains("Привет"));
        assert!(to_utf8(u, None).contains("Привет"));
    }
}
