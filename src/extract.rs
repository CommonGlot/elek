//! Main-text extraction from the Lexbor event stream.
//!
//! 1. Blocks: the text between block-level tags, with its link characters, length in word units
//!    (scripts written without spaces count per character), and the hints of its ancestors
//!    (boilerplate tags/classes/roles, main/article, headings, lists, pre).
//! 2. Classes without stopword lists (so every language is treated alike): bad (links, hidden,
//!    short boilerplate), short, near, good.
//! 3. Context: near and short blocks next to good ones become good; headings before good text are kept.
//! 4. Main region: when <main>/<article> holds most good text, short good blocks outside it are dropped.
//! 5. Never empty: a page with real text and no good block keeps its best near blocks.
//! 6. Repeats: a block repeated inside the page is kept once; `remove_site_repeats` drops blocks
//!    that recur on many pages of the same host (menus and footers that the rules missed).

use crate::lexbor::{self, Ev};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Bad,
    Short,
    Near,
    Good,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub text: String,
    pub chars: usize,
    pub link_chars: usize,
    pub units: f32,
    pub boiler: bool,
    pub main: bool,
    pub heading: bool,
    pub pre: bool,
    /// open boilerplate-marked ancestors (element numbers)
    pub boil_anc: Vec<u32>,
    /// inside a hidden element (display:none, aria-hidden, ...)
    pub hidden: bool,
    /// innermost table row and table (0 = none)
    pub row: u32,
    pub table: u32,
    /// the joined cells of one table row
    pub cells: bool,
    /// class before context (for debugging)
    pub base: Class,
    pub class: Class,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub title: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// word units for a block to be good on its own
    pub good_units: f32,
    /// below this many word units a block is short
    pub short_units: f32,
    /// link characters / characters above which a block is bad
    pub max_link_density: f32,
    /// boilerplate-marked blocks shorter than this are bad
    pub boiler_units: f32,
    /// keep the list on pages whose content is a list of links (job boards, catalogues, link pages)
    pub listings: bool,
    /// keep data tables in the content area, one line per row with cells joined by " | "
    pub tables: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { good_units: 20.0, short_units: 7.0, max_link_density: 0.5, boiler_units: 40.0, listings: true, tables: true }
    }
}

const BLOCK_TAGS: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "caption", "center", "dd", "details", "dialog", "dir",
    "div", "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6",
    "header", "hgroup", "hr", "legend", "li", "main", "menu", "nav", "ol", "p", "pre", "section", "summary",
    "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul", "option", "label",
];
const BOILER_TAGS: &[&str] = &["nav", "footer", "aside", "form", "menu", "dialog"];
const BOILER_WORDS: &[&str] = &[
    "nav", "navbar", "navigation", "navlinks", "menu", "menubar", "submenu", "megamenu", "dropdown", "footer",
    "sidebar", "breadcrumb", "breadcrumbs", "cookie", "cookies", "consent", "gdpr", "banner", "share", "sharing",
    "sharer", "social", "socials", "related", "recommended", "widget", "widgets", "advert", "advertisement",
    "adsbygoogle", "ads", "ad", "sponsor", "sponsored", "promo", "newsletter", "subscribe", "signup", "login",
    "pagination", "pager", "paging", "toolbar", "skip", "popup", "modal", "overlay", "masthead", "topbar",
    "tagcloud", "sitemap", "copyright", "rss",
];
const BOILER_ROLES: &[&str] =
    &["navigation", "banner", "contentinfo", "complementary", "search", "menu", "menubar", "dialog", "alertdialog", "toolbar"];

fn in_list(s: &[u8], list: &[&str]) -> bool {
    list.iter().any(|w| w.as_bytes() == s)
}

fn words_hit(s: &[u8], list: &[&str]) -> bool {
    s.split(|c| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty() && t.len() <= 16)
        .any(|t| list.iter().any(|w| w.as_bytes().eq_ignore_ascii_case(t)))
}

/// Word units of one character for scripts written without spaces between words.
fn nsp_weight(c: char) -> f32 {
    match c as u32 {
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FFFF | 0xA000..=0xA4CF => 0.5,
        0x0E00..=0x0EFF | 0x0F00..=0x0FFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x1B00..=0x1B7F | 0xA980..=0xA9DF => 0.2,
        _ => 0.0,
    }
}

fn units(text: &str) -> (f32, usize) {
    let mut u = 0.0f32;
    let mut chars = 0usize;
    let mut in_word = false;
    for c in text.chars() {
        if c.is_whitespace() {
            in_word = false;
            continue;
        }
        chars += 1;
        let w = nsp_weight(c);
        if w > 0.0 {
            u += w;
            in_word = false;
        } else if c.is_alphanumeric() {
            if !in_word {
                u += 1.0;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    (u, chars)
}

fn has_letters(text: &str) -> bool {
    text.chars().any(|c| c.is_alphabetic())
}

const END: &[char] = &[
    '.', '!', '?', '。', '！', '？', '؟', '।', '॥', '։', '።', '፧', '…', ':', ';', '"', '\'', '”', '»', ')', ']',
    '။', '᠃', '۔', '‽', '჻', '៖', '។', '༎', '།',
];

fn ends_sentence(text: &str) -> bool {
    text.trim_end().chars().last().map_or(false, |c| END.contains(&c))
}

struct Cur {
    text: String,
    link_chars: usize,
    space: bool,
}

impl Cur {
    fn new() -> Self {
        Cur { text: String::new(), link_chars: 0, space: false }
    }
}

#[derive(Default)]
struct Depth {
    boiler: u32,
    main: u32,
    heading: u32,
    pre: u32,
    hidden: u32,
    link: u32,
}

struct Frame {
    rt: u8,
    block: bool,
    boiler: bool,
    main: bool,
    heading: bool,
    pre: bool,
    hidden: bool,
    link: bool,
    bidx: Option<u32>,
}

fn flush(cur: &mut Cur, d: &Depth, boil: &[u32], rt: (u32, u32), out: &mut Vec<Block>) {
    let t = cur.text.trim();
    if !t.is_empty() {
        let text: String = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        let (u, chars) = units(&text);
        out.push(Block {
            text,
            chars,
            link_chars: cur.link_chars.min(chars),
            units: u,
            boiler: d.boiler > 0,
            main: d.main > 0,
            heading: d.heading > 0,
            pre: d.pre > 0,
            boil_anc: boil.to_vec(),
            hidden: d.hidden > 0,
            row: rt.0,
            table: rt.1,
            cells: false,
            base: Class::Bad,
            class: Class::Bad,
        });
    }
    cur.text.clear();
    cur.link_chars = 0;
    cur.space = false;
}

/// Parse a UTF-8 HTML document into classified blocks.
pub fn page(html: &str, opt: &Options) -> Page {
    let mut p = Page::default();
    let ev = match lexbor::parse(html.as_bytes()) {
        Some(e) => e,
        None => return p,
    };
    let mut cur = Cur::new();
    let mut d = Depth::default();
    let mut stack: Vec<Frame> = Vec::with_capacity(64);
    let mut boil_open: Vec<u32> = Vec::new();
    let mut n_boil: u32 = 0;
    let (mut rows, mut tables): (Vec<u32>, Vec<u32>) = (Vec::new(), Vec::new());
    let mut n_rt: u32 = 0;
    for e in ev.iter() {
        match e {
            Ev::Title(t) => p.title = String::from_utf8_lossy(t).split_whitespace().collect::<Vec<_>>().join(" "),
            Ev::Open { tag, class, id, role, link, hidden } => {
                if tag == b"br" {
                    cur.text.push('\n');
                    cur.space = false;
                    stack.push(Frame { rt: 0, block: false, boiler: false, main: false, heading: false, pre: false, hidden: false, link: false, bidx: None });
                    continue;
                }
                let block = in_list(tag, BLOCK_TAGS);
                if block {
                    flush(&mut cur, &d, &boil_open, (rows.last().copied().unwrap_or(0), tables.last().copied().unwrap_or(0)), &mut p.blocks);
                }
                let is_main = tag == b"main" || tag == b"article" || role == b"main" || role == b"article";
                let header = tag == b"header" || words_hit(class, &["header"]) || words_hit(id, &["header"]);
                let boiler = in_list(tag, BOILER_TAGS)
                    || in_list(role, BOILER_ROLES)
                    || words_hit(class, BOILER_WORDS)
                    || words_hit(id, BOILER_WORDS)
                    || (header && d.main == 0);
                let heading = tag.len() == 2 && tag[0] == b'h' && (b'1'..=b'6').contains(&tag[1]);
                let pre = tag == b"pre";
                let boiler = boiler && !is_main;
                let bidx = if boiler {
                    n_boil += 1;
                    boil_open.push(n_boil - 1);
                    Some(n_boil - 1)
                } else {
                    None
                };
                let rt = if tag == b"tr" { 1 } else if tag == b"table" { 2 } else { 0 };
                if rt > 0 {
                    n_rt += 1;
                    if rt == 1 { rows.push(n_rt) } else { tables.push(n_rt); rows.push(0) }
                }
                let f = Frame { rt, block, boiler, main: is_main, heading, pre, hidden, link, bidx };
                if f.boiler { d.boiler += 1 }
                if f.main { d.main += 1 }
                if f.heading { d.heading += 1 }
                if f.pre { d.pre += 1 }
                if f.hidden { d.hidden += 1 }
                if f.link { d.link += 1 }
                stack.push(f);
            }
            Ev::Close => {
                if let Some(f) = stack.pop() {
                    if f.block {
                        flush(&mut cur, &d, &boil_open, (rows.last().copied().unwrap_or(0), tables.last().copied().unwrap_or(0)), &mut p.blocks);
                    }
                    if f.bidx.is_some() {
                        boil_open.pop();
                    }
                    if f.rt > 0 {
                        rows.pop();
                        if f.rt == 2 {
                            tables.pop();
                        }
                    }
                    if f.boiler { d.boiler -= 1 }
                    if f.main { d.main -= 1 }
                    if f.heading { d.heading -= 1 }
                    if f.pre { d.pre -= 1 }
                    if f.hidden { d.hidden -= 1 }
                    if f.link { d.link -= 1 }
                }
            }
            Ev::Text(t) => {
                let s = String::from_utf8_lossy(t);
                if d.pre > 0 {
                    cur.text.push_str(&s);
                    if d.link > 0 {
                        cur.link_chars += s.chars().filter(|c| !c.is_whitespace()).count();
                    }
                    continue;
                }
                let mut n = 0usize;
                for c in s.chars() {
                    if c.is_whitespace() {
                        cur.space = true;
                    } else {
                        if cur.space && !cur.text.is_empty() && !cur.text.ends_with('\n') {
                            cur.text.push(' ');
                        }
                        cur.space = false;
                        cur.text.push(c);
                        n += 1;
                    }
                }
                if d.link > 0 {
                    cur.link_chars += n;
                }
            }
        }
    }
    flush(&mut cur, &d, &boil_open, (rows.last().copied().unwrap_or(0), tables.last().copied().unwrap_or(0)), &mut p.blocks);
    unwrap_boiler(&mut p.blocks, n_boil as usize, opt);
    if opt.tables {
        merge_rows(&mut p.blocks, opt);
    }
    classify(&mut p.blocks, opt, false);
    // pages that show their text only after scripts run: hidden text, if nothing visible is left
    if !p.blocks.iter().any(|b| b.class == Class::Good) && p.blocks.iter().any(|b| b.hidden) {
        classify(&mut p.blocks, opt, true);
    }
    p
}

/// A boilerplate-marked element that holds a large share of the page's long text is a page wrapper
/// (e.g. class "has-sidebar" on the whole layout), not boilerplate: its mark is ignored.
fn unwrap_boiler(blocks: &mut [Block], n: usize, _o: &Options) {
    if n == 0 {
        return;
    }
    let long = |b: &Block| b.units >= 10.0 && (b.link_chars as f32) <= 0.3 * b.chars as f32;
    let total: usize = blocks.iter().filter(|b| long(b)).map(|b| b.chars).sum();
    let mut under = vec![0usize; n];
    for b in blocks.iter().filter(|b| long(b)) {
        for &i in &b.boil_anc {
            under[i as usize] += b.chars;
        }
    }
    let wrapper: Vec<bool> = under.iter().map(|&c| c >= 100 && c as f32 >= 0.25 * total as f32).collect();
    for b in blocks.iter_mut() {
        b.boiler = b.boil_anc.iter().any(|&i| !wrapper[i as usize]);
    }
}

/// The cells of a table row become one block ("a | b | c") when every cell is short and one line:
/// data tables. Rows of layout tables hold long blocks and stay as they are.
fn merge_rows(blocks: &mut Vec<Block>, o: &Options) {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    let mut i = 0;
    while i < blocks.len() {
        let r = blocks[i].row;
        let mut j = i + 1;
        while r != 0 && j < blocks.len() && blocks[j].row == r {
            j += 1;
        }
        let g = &blocks[i..j];
        if r != 0 && g.len() >= 2 && g.iter().all(|b| b.units < o.good_units && !b.text.contains('\n') && !b.heading) {
            let mut m = g[0].clone();
            m.text = g.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join(" | ");
            m.chars = g.iter().map(|b| b.chars).sum();
            m.link_chars = g.iter().map(|b| b.link_chars).sum();
            m.units = g.iter().map(|b| b.units).sum();
            m.boiler = g.iter().any(|b| b.boiler);
            m.hidden = g.iter().all(|b| b.hidden);
            m.cells = true;
            out.push(m);
        } else {
            out.extend(g.iter().cloned());
        }
        i = j;
    }
    *blocks = out;
}

fn classify(blocks: &mut [Block], o: &Options, show_hidden: bool) {
    // 1. on its own
    for b in blocks.iter_mut() {
        let ld = b.link_chars as f32 / b.chars.max(1) as f32;
        b.class = if (b.hidden && !show_hidden) || !has_letters(&b.text) || ld > o.max_link_density || (b.boiler && b.units < o.boiler_units) {
            Class::Bad
        } else if b.units < o.short_units {
            Class::Short
        } else if (b.units >= o.good_units && ld <= 0.3) || (b.units >= 10.0 && ld <= 0.2 && ends_sentence(&b.text)) {
            Class::Good
        } else {
            Class::Near
        };
    }
    for b in blocks.iter_mut() {
        b.base = b.class;
    }
    // 2. context: nearest non-short neighbours
    let n = blocks.len();
    let base: Vec<Class> = blocks.iter().map(|b| b.class).collect();
    let mut prev = vec![Class::Bad; n];
    let mut next = vec![Class::Bad; n];
    let mut last = Class::Bad;
    for i in 0..n {
        prev[i] = last;
        if base[i] != Class::Short {
            last = base[i];
        }
    }
    last = Class::Bad;
    for i in (0..n).rev() {
        next[i] = last;
        if base[i] != Class::Short {
            last = base[i];
        }
    }
    for i in 0..n {
        let b = &mut blocks[i];
        b.class = match base[i] {
            Class::Near if prev[i] == Class::Good || next[i] == Class::Good => Class::Good,
            Class::Near => Class::Near, // kept as a candidate for the never-empty fallback
            Class::Short if b.heading && next[i] == Class::Good => Class::Good,
            Class::Short if prev[i] == Class::Good && next[i] == Class::Good => Class::Good,
            Class::Short => Class::Bad,
            c => c,
        };
    }
    // 2b. data tables in the content area: rows of a table with at least 3 rows, few links, enough text
    if o.tables {
        let has_main = blocks.iter().any(|b| b.main);
        let mut agg: HashMap<u32, (usize, usize, usize, f32, bool)> = HashMap::new();
        for b in blocks.iter().filter(|b| b.cells) {
            let e = agg.entry(b.table).or_insert((0, 0, 0, 0.0, true));
            e.0 += 1;
            e.1 += b.chars;
            e.2 += b.link_chars;
            e.3 += b.units;
            e.4 &= !b.boiler && (b.main || !has_main) && (!b.hidden || show_hidden);
        }
        for b in blocks.iter_mut().filter(|b| b.cells && has_letters(&b.text)) {
            let (n, c, l, u, ok) = agg[&b.table];
            if ok && n >= 3 && u >= 20.0 && (l as f32) <= 0.5 * c as f32 && (b.link_chars as f32) <= 0.5 * b.chars as f32 {
                b.class = Class::Good;
            }
        }
    }
    // 3. main region
    let good_chars: usize = blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum();
    let main_chars: usize = blocks.iter().filter(|b| b.class == Class::Good && b.main).map(|b| b.chars).sum();
    if good_chars > 0 && main_chars as f32 >= 0.6 * good_chars as f32 {
        for b in blocks.iter_mut() {
            if b.class == Class::Good && !b.main && b.units < o.boiler_units {
                b.class = Class::Bad;
            }
        }
    }
    // 3b. listing pages: little good text next to a long list of entries in the content area
    // (inside main when the page marks one, else outside boilerplate) -> the list is the content
    let mut good_chars = good_chars;
    if o.listings {
        let has_main = blocks.iter().any(|b| b.main);
        let g: usize = blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum();
        let cand = |b: &Block| {
            b.class != Class::Good
                && !b.boiler
                && (b.main || !has_main)
                && (!b.hidden || show_hidden)
                && b.units >= 2.0
                && has_letters(&b.text)
        };
        let (n, c) = blocks.iter().filter(|b| cand(b)).fold((0usize, 0usize), |(n, c), b| (n + 1, c + b.chars));
        if n >= 8 && c >= 600 && c >= 3 * g {
            for b in blocks.iter_mut() {
                if cand(b) {
                    b.class = Class::Good;
                }
            }
            good_chars = g + c;
        }
    }
    // 4. never empty: no good block -> the near blocks; none -> the short text blocks, if they add up
    if good_chars == 0 {
        let mut any = false;
        for b in blocks.iter_mut() {
            if b.class == Class::Near {
                b.class = Class::Good;
                any = true;
            }
        }
        if !any {
            let ok = |b: &Block| {
                b.base == Class::Short && !b.boiler && (b.link_chars as f32) <= 0.5 * b.chars as f32 && has_letters(&b.text)
            };
            let u: f32 = blocks.iter().filter(|b| ok(b)).map(|b| b.units).sum();
            if u >= 10.0 {
                for b in blocks.iter_mut() {
                    if ok(b) {
                        b.class = Class::Good;
                        any = true;
                    }
                }
            }
        }
        // listings whose excerpts are whole links (blog and news index pages)
        if !any {
            for b in blocks.iter_mut() {
                if b.units >= o.good_units && (!b.boiler || b.main) && (!b.hidden || show_hidden) && has_letters(&b.text) {
                    b.class = Class::Good;
                }
            }
        }
    }
    for b in blocks.iter_mut() {
        if b.class == Class::Near {
            b.class = Class::Bad;
        }
    }
    // 5. a block repeated inside the page is kept once
    let mut seen = HashSet::new();
    for b in blocks.iter_mut() {
        if b.class == Class::Good && !seen.insert(b.text.clone()) {
            b.class = Class::Bad;
        }
    }
}

impl Page {
    pub fn text(&self) -> String {
        let mut s = String::new();
        for b in self.blocks.iter().filter(|b| b.class == Class::Good) {
            if !s.is_empty() {
                s.push('\n');
            }
            s.push_str(&b.text);
        }
        s
    }
}

fn h(s: &str) -> u64 {
    let mut x = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut x);
    x.finish()
}

/// Host of a URL (lowercase, without "www."), or "" when there is none.
pub fn host(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or("");
    let hp = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hp = hp.rsplit('@').next().unwrap_or(hp);
    let hname = hp.split(':').next().unwrap_or(hp).to_ascii_lowercase();
    hname.strip_prefix("www.").map(str::to_string).unwrap_or(hname)
}

/// Drop good blocks shorter than `max_units` that occur on at least `min_pages` pages of the same host.
/// A page that would lose all its text keeps it.
pub fn remove_site_repeats(pages: &mut [Page], hosts: &[String], min_pages: usize, max_units: f32) {
    use rayon::prelude::*;
    if min_pages < 2 {
        return;
    }
    // one hash per good block (0 = not a candidate), computed in parallel
    let hashes: Vec<Vec<u64>> = pages
        .par_iter()
        .map(|p| p.blocks.iter().map(|b| if b.class == Class::Good { h(&b.text) | 1 } else { 0 }).collect())
        .collect();
    let mut cnt: HashMap<(&str, u64), usize> = HashMap::new();
    for (i, v) in hashes.iter().enumerate() {
        if hosts[i].is_empty() {
            continue;
        }
        let mut u: Vec<u64> = v.iter().copied().filter(|&k| k != 0).collect();
        u.sort_unstable();
        u.dedup();
        for k in u {
            *cnt.entry((hosts[i].as_str(), k)).or_insert(0) += 1;
        }
    }
    pages.par_iter_mut().zip(hashes.par_iter()).enumerate().for_each(|(i, (p, hv))| {
        if hosts[i].is_empty() {
            return;
        }
        let drop: Vec<bool> = p
            .blocks
            .iter()
            .zip(hv)
            .map(|(b, &k)| k != 0 && b.units < max_units && cnt.get(&(hosts[i].as_str(), k)).copied().unwrap_or(0) >= min_pages)
            .collect();
        let left = p.blocks.iter().zip(&drop).any(|(b, &d)| b.class == Class::Good && !d);
        if left {
            for (b, d) in p.blocks.iter_mut().zip(drop) {
                if d {
                    b.class = Class::Bad;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(html: &str) -> String {
        page(html, &Options::default()).text()
    }

    #[test]
    fn article_kept_menu_dropped() {
        let html = r#"<html><head><title>T</title></head><body>
            <nav><ul><li><a href="/">Home</a></li><li><a href="/a">About us</a></li></ul></nav>
            <div class="content"><h1>Heading of the story</h1>
            <p>This is the first long paragraph of the article, with enough words to be real content for anyone.</p>
            <p>And a second paragraph follows here, also long enough to count as main text of the page.</p></div>
            <footer><p>Copyright 2026 Example Company. All rights reserved.</p></footer></body></html>"#;
        let t = ex(html);
        assert!(t.contains("first long paragraph"));
        assert!(t.contains("Heading of the story"));
        assert!(!t.contains("About us"));
        assert!(!t.contains("Copyright"));
    }

    #[test]
    fn cjk_counts_per_character() {
        let html = "<body><p>这是一个很长的中文段落，用来测试没有空格的文字是否能被正确地识别为正文内容，而不是被当作短的菜单行去掉。</p></body>";
        assert!(ex(html).contains("中文段落"));
    }

    #[test]
    fn short_page_not_empty() {
        let html = "<body><div>Kuna maneno machache hapa lakini ni maandishi halisi</div></body>";
        assert!(!ex(html).is_empty());
    }

    #[test]
    fn data_table_rows_joined() {
        let mut html = String::from("<body><main><p>Results of the club race on Saturday, sailed in light winds on the bay.</p><table>");
        for i in 0..5 {
            html += &format!("<tr><td>{i}</td><td>Boat {i}</td><td>Skipper Name {i}</td><td>01:3{i}:26</td></tr>");
        }
        html += "</table></main></body>";
        let t = ex(&html);
        assert!(t.contains("1 | Boat 1 | Skipper Name 1 | 01:31:26"), "{t}");
        let mut o = Options::default();
        o.tables = false;
        assert!(!page(&html, &o).text().contains("Boat 1"));
    }

    #[test]
    fn listing_page_keeps_its_list() {
        let mut html = String::from("<body><nav><a href='/'>Home</a> <a href='/jobs'>Jobs</a> <a href='/about'>About</a></nav><main><h1>Remote jobs</h1><ul>");
        for i in 0..12 {
            html += &format!("<li><a href='/j{i}'>Senior Rust Developer number {i} for data pipelines</a> <span>Remote, full-time</span></li>");
        }
        html += "</ul></main><footer><a href='/terms'>Terms</a></footer></body>";
        let t = ex(&html);
        assert!(t.contains("number 11"));
        assert!(!t.contains("Terms") && !t.contains("About"));
    }

    #[test]
    fn hidden_text_used_only_when_nothing_else() {
        let html = r#"<body><p>Loading page, please wait.</p><div style="display:none"><p>The festival opens on Friday with music from twelve countries, and the city has prepared three new stages for it.</p></div></body>"#;
        assert!(ex(html).contains("festival"));
    }

    #[test]
    fn link_excerpts_when_nothing_else() {
        let html = r#"<body><main><div><a href="/a">The council met on Monday and agreed on a new plan for the river banks, with trees and paths for walkers.</a></div>
            <div><a href="/b">Schools in the north reopen next week after the floods, the education office of the region said in a short statement today.</a></div></main></body>"#;
        let t = ex(html);
        assert!(t.contains("council") && t.contains("Schools"));
    }

    #[test]
    fn hidden_and_script_dropped() {
        let html = r#"<body><script>var x = "secret code words here";</script><div style="display: none">Hidden text that should not appear at all in output</div>
            <p>Visible paragraph with enough words to be kept as the main content of this small page.</p></body>"#;
        let t = ex(html);
        assert!(!t.contains("secret") && !t.contains("Hidden"));
        assert!(t.contains("Visible paragraph"));
    }

    #[test]
    fn wrapper_class_not_boilerplate() {
        let html = r#"<body><div class="page has-sidebar"><nav><a href="/">Home</a> <a href="/x">Blog</a></nav>
            <p>Some afternoon will be hazed with the problem of not having enough ingredients and our favourite vegetables at home.</p>
            <p>So here is a recipe that needs only what every pantry has, and it takes twenty minutes from start to finish.</p></div></body>"#;
        let t = ex(html);
        assert!(t.contains("pantry"));
        assert!(!t.contains("Blog"));
    }

    #[test]
    fn host_parsing() {
        assert_eq!(host("https://www.Example.org:8080/a?b"), "example.org");
        assert_eq!(host("not a url"), "");
    }
}
