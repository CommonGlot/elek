//! WARC reading: HTML responses (status 200) from a (multi-member) gzip WARC file.

use flate2::read::MultiGzDecoder;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};

pub struct Record {
    pub id: String,
    pub url: String,
    pub charset: Option<String>,
    pub body: Vec<u8>,
}

fn header_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (k, v) = line.split_once(':')?;
    if k.trim().eq_ignore_ascii_case(key) {
        Some(v.trim())
    } else {
        None
    }
}

fn dechunk(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let e = match memchr::memmem::find(&b[i..], b"\r\n") {
            Some(p) => i + p,
            None => break,
        };
        let sz = std::str::from_utf8(&b[i..e]).ok().and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok());
        let sz = match sz {
            Some(0) | None => break,
            Some(s) => s,
        };
        let st = e + 2;
        let en = (st + sz).min(b.len());
        out.extend_from_slice(&b[st..en]);
        i = en + 2;
    }
    out
}

/// Parse the HTTP part of a response record. Returns (charset, body) for HTML with status 200.
fn http_html(block: &[u8]) -> Option<(Option<String>, Vec<u8>)> {
    let end = memchr::memmem::find(block, b"\r\n\r\n")?;
    let head = std::str::from_utf8(&block[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?;
    if status.split_whitespace().nth(1) != Some("200") {
        return None;
    }
    let (mut html, mut charset, mut chunked, mut gz) = (false, None, false, false);
    for l in lines {
        if let Some(v) = header_value(l, "content-type") {
            let low = v.to_ascii_lowercase();
            html = low.contains("html");
            charset = low.split(';').find_map(|p| p.trim().strip_prefix("charset=").map(|c| c.trim_matches(['"', '\'']).to_string()));
        } else if let Some(v) = header_value(l, "transfer-encoding") {
            chunked = v.to_ascii_lowercase().contains("chunked");
        } else if let Some(v) = header_value(l, "content-encoding") {
            gz = v.to_ascii_lowercase().contains("gzip");
        }
    }
    if !html {
        return None;
    }
    let mut body = block[end + 4..].to_vec();
    if chunked {
        body = dechunk(&body);
    }
    if gz {
        let mut d = Vec::new();
        if flate2::read::GzDecoder::new(&body[..]).read_to_end(&mut d).is_ok() {
            body = d;
        }
    }
    Some((charset, body))
}

/// Call `f` for every HTML response record of a WARC file (.warc or .warc.gz).
pub fn each_html<F: FnMut(Record)>(path: &str, mut f: F) -> io::Result<()> {
    let file = File::open(path)?;
    let inner: Box<dyn Read> = if path.ends_with(".gz") { Box::new(MultiGzDecoder::new(file)) } else { Box::new(file) };
    let mut r = BufReader::with_capacity(1 << 20, inner);
    let mut line = Vec::new();
    loop {
        // WARC header
        let (mut typ, mut len, mut url, mut id) = (String::new(), 0usize, String::new(), String::new());
        let mut started = false;
        loop {
            line.clear();
            if r.read_until(b'\n', &mut line)? == 0 {
                return Ok(());
            }
            let l = String::from_utf8_lossy(&line);
            let l = l.trim_end();
            if l.is_empty() {
                if started {
                    break;
                }
                continue;
            }
            started = true;
            if let Some(v) = header_value(l, "warc-type") {
                typ = v.to_string();
            } else if let Some(v) = header_value(l, "content-length") {
                len = v.parse().unwrap_or(0);
            } else if let Some(v) = header_value(l, "warc-target-uri") {
                url = v.to_string();
            } else if let Some(v) = header_value(l, "warc-record-id") {
                id = v.trim_matches(['<', '>']).to_string();
            }
        }
        if typ == "response" {
            let mut block = vec![0u8; len];
            r.read_exact(&mut block)?;
            if let Some((charset, body)) = http_html(&block) {
                if !body.is_empty() {
                    f(Record { id, url, charset, body });
                }
            }
        } else {
            io::copy(&mut (&mut r).take(len as u64), &mut io::sink())?;
        }
    }
}
