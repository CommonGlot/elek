//! elek command line: WARC files in, JSON lines out (id, url, title, text).
//!
//!   elek [--threads N] [--site-repeats K] [--markdown] [--no-listings] [--no-tables] [--comments] [--no-model] FILE.warc.gz ... > out.jsonl

use std::io::{BufWriter, Write};

fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let mut threads = 0usize;
    let mut s = elek::Settings { site_repeats: 3, ..Default::default() };
    let mut files = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--threads" => threads = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--site-repeats" => s.site_repeats = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--markdown" => s.options.markdown = true,
            "--no-listings" => s.options.listings = false,
            "--no-tables" => s.options.tables = false,
            "--comments" => s.options.comments = true,
            "--no-model" => s.options.model = false,
            "-h" | "--help" => {
                eprintln!("elek [--threads N] [--site-repeats K] [--markdown] [--no-listings] [--no-tables] [--comments] [--no-model] FILE.warc.gz ... > out.jsonl");
                return;
            }
            _ => files.push(a),
        }
    }
    if threads > 0 {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build_global().ok();
    }
    let stdout = std::io::stdout();
    let mut w = BufWriter::with_capacity(1 << 20, stdout.lock());
    for f in files {
        match elek::extract_warc(&f, &s) {
            Ok(docs) => {
                let mut line = String::new();
                for d in docs {
                    line.clear();
                    line.push_str("{\"id\":");
                    json_str(&d.id, &mut line);
                    line.push_str(",\"url\":");
                    json_str(&d.url, &mut line);
                    line.push_str(",\"title\":");
                    json_str(&d.title, &mut line);
                    line.push_str(",\"text\":");
                    json_str(&d.text, &mut line);
                    line.push_str("}\n");
                    if w.write_all(line.as_bytes()).is_err() {
                        return;
                    }
                }
            }
            Err(e) => eprintln!("{f}: {e}"),
        }
    }
}
