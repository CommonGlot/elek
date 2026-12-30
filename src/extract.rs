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

/// What a block is, for Markdown output.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Para,
    /// h1..h6
    Heading(u8),
    /// list item: ordered, number, nesting depth (1 = top)
    Item(bool, u32, u8),
    /// code or preformatted text, kept as written
    Pre,
    /// term of a definition list (dt)
    Term,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: Kind,
    /// blockquote depth
    pub quote: u8,
    /// language of a code block, from its class (language-x, lang-x, brush: x)
    pub lang: String,
    /// all cells of this (table row) block are header cells
    pub th: bool,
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
    /// inside never-content boilerplate (cookie dialog, ad, popup, newsletter box)
    pub strong: bool,
    /// hidden only until scripts run (hidden attribute, noscript): content that pages defer
    pub deferred: bool,
    /// innermost table row and table (0 = none)
    pub row: u32,
    pub table: u32,
    /// the joined cells of one table row
    pub cells: bool,
    /// element that holds the text (index into Page::parents)
    pub elem: u32,
    /// inside a comment section
    pub comment: bool,
    /// inside a post in schema.org microdata (forum post, question, answer, review): kept like main text
    pub post: bool,
    /// inside a schema.org comment item outside any post: a reply when the page has posts (vBulletin)
    pub citem: bool,
    /// class before context (for debugging)
    pub base: Class,
    pub class: Class,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub title: String,
    pub blocks: Vec<Block>,
    /// parent of each element, in document order (0 = the document)
    pub parents: Vec<u32>,
    /// hashed class and id tokens of each element (kept for the block model)
    pub tokens: Vec<Vec<u32>>,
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
    /// find the element that holds most of the good text and keep its shorter blocks too
    pub content_root: bool,
    /// share of the good text the content root must hold
    pub root_share: f32,
    /// inside the root, blocks with at least this many word units are kept
    pub root_min_units: f32,
    /// the root's good text must be at least this share of its visible non-boilerplate text
    pub root_purity: f32,
    /// keep comment sections on pages that have their own main text (pages of comments, as forums, keep them anyway)
    pub comments: bool,
    /// repeated items are kept when they hold at least this many times the word units of the good blocks
    pub items_ratio: f32,
    /// keep the element tree (Page::parents) after extraction, for block features
    pub keep_tree: bool,
    /// the learned block model reviews the rules' choice: drops kept blocks it scores below 0.2, and fills
    /// pages the rules leave empty with blocks it scores above 0.7
    pub model: bool,
    /// use deferred text (hidden attribute, noscript) when it holds far more good text than the visible page
    pub hidden_dominant: bool,
    /// Markdown output: headings, lists, tables, code blocks; inline code in backticks
    pub markdown: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { good_units: 20.0, short_units: 7.0, max_link_density: 0.5, boiler_units: 40.0, listings: true, tables: true, content_root: true, root_share: 0.75, root_min_units: 2.0, root_purity: 0.3, comments: false, items_ratio: 1.0,
            keep_tree: false, model: true, hidden_dominant: false, markdown: false }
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
    "tagcloud", "sitemap", "copyright", "rss", "noprint", "mgid", "revcontent", "zergnet", "criteo", "addtoany",
    "shareaholic", "dpsp", "crumbs", "actionbar", "tawk", "livechat", "postprofile", "votecell", "yclinks", "votelinks",
];
const BOILER_ROLES: &[&str] =
    &["navigation", "banner", "contentinfo", "complementary", "search", "menu", "menubar", "dialog", "alertdialog", "toolbar"];
const BOILER_ROLES_MORE: &[&str] = &["alert", "menuitem", "searchbox", "tooltip", "tab", "tablist", "separator"];

fn in_list(s: &[u8], list: &[&str]) -> bool {
    list.iter().any(|w| w.as_bytes() == s)
}

/// Boilerplate that is never content, whatever its length (cookie and consent dialogs, ads, popups, newsletters).
const STRONG_WORDS: &[&str] = &[
    "cookie", "cookies", "consent", "gdpr", "cmp", "newsletter", "popup", "modal", "advert", "advertisement",
    "adsbygoogle", "sponsor", "sponsored", "paywall", "tawk", "livechat", "mgid", "revcontent",
    "zergnet", "criteo",
];
/// Class names of CSS frameworks that hide an element (Bootstrap, Tailwind, WordPress and others).
const HIDE_CLASSES: &[&str] = &[
    "d-none", "hidden", "hide", "is-hidden", "visually-hidden", "sr-only", "screen-reader-text", "invisible", "u-hidden",
];

/// Collapsed panels: tab panels, accordions and collapsed regions hold content a reader opens with one click.
/// They count as visible; the block models still decide whether their text is content.
fn collapsed_panel(class: &[u8], role: &[u8]) -> bool {
    if eq_ci(role, "tabpanel") {
        return true;
    }
    class.split(|c| c.is_ascii_whitespace()).filter(|n| !n.is_empty()).any(|n| {
        let l = n.to_ascii_lowercase();
        let w = |p: &str| l.starts_with(p.as_bytes()) || l.ends_with(p.as_bytes());
        w("tabpanel") || w("tab-pane") || w("tabs-panel") || w("tab-content") || w("tabcontent") || w("accordion") || l == b"collapse"
            || w("collapsed") || w("panel-collapse")
    })
}

fn class_is(s: &[u8], list: &[&str]) -> bool {
    s.split(|c| c.is_ascii_whitespace()).filter(|n| !n.is_empty()).any(|n| list.iter().any(|w| eq_ci(n, w)))
}

const COMMENT_WORDS: &[&str] = &["comment", "comments", "commentlist", "disqus", "respond", "discussion"];
const SIDEBAR_BEFORE: &[&str] = &["left", "right", "primary", "secondary", "main", "widget", "page", "site"];

fn eq_ci(a: &[u8], b: &str) -> bool {
    a.eq_ignore_ascii_case(b.as_bytes())
}

/// Boilerplate words in class or id names, with the false positives of page builders and themes left out
/// (after rs-trafilatura): "elementor-widget-*" holds content, "sidebar" counts at the start of a name or after
/// a position word ("left-sidebar"), "ad"/"ads" only at the start of a name ("ad-slot", not "load-ad-wrapper").
/// Chrome names written as several parts ("share-buttons", "sign-in", "you-may-also-like", "post-meta"):
/// matched on 2-4 consecutive parts joined, so "post-share-buttons" hits and "designing" does not.
const BOILER_PHRASES: &[&str] = &[
    "sharebuttons", "sharebar", "sharelinks", "sharethis", "sharepost", "addthis", "sharedaddy", "sociable", "signin",
    "signup", "login", "logon", "searchform", "searchbox", "searchbar", "sitefooter", "taglist", "taglinks", "posttags",
    "catlinks", "metanav", "metalinks", "readnext", "aroundtheweb", "youmaylike", "youmayalsolike",
    "outbrain", "taboola", "relatedposts", "relatedarticles", "morestories", "editorspicks", "trending", "popularposts",
    "byline", "vcard", "entrymeta", "postmeta", "entrydate", "postdate", "postfooter", "authorbox", "authorbio",
    "spinner", "lightbox", "printbutton", "mostread", "mostpopular", "mostviewed", "relatedcontent", "relatedstories",
    "relatednews", "relatedtopics", "morefrom", "postedin", "filedunder", "categorylist", "authorinfo", "authoravatar",
    "authormeta", "aboutauthor", "abouttheauthor", "sharebtn", "socialshare", "socialbtn", "sitenav",
    "topnav", "mainmenu", "mainnav", "pagefooter", "sphinxsidebar", "hotnetworkquestions", "postsignature", "userinfo",
    "userdetails", "rstotherversions",
];

fn phrase_hit(parts: &[&[u8]]) -> bool {
    static SET: std::sync::OnceLock<HashSet<&'static [u8]>> = std::sync::OnceLock::new();
    let set = SET.get_or_init(|| BOILER_PHRASES.iter().map(|w| w.as_bytes()).collect());
    let mut j: Vec<u8> = Vec::with_capacity(48);
    for i in 0..parts.len() {
        j.clear();
        for k in i..(i + 4).min(parts.len()) {
            j.extend(parts[k].iter().map(|c| c.to_ascii_lowercase()));
            if j.len() > 24 {
                break;
            }
            if set.contains(j.as_slice()) {
                return true;
            }
        }
    }
    false
}

/// A class or id part is one of the boilerplate words (ASCII case-insensitive).
fn boiler_word(t: &[u8]) -> bool {
    static SET: std::sync::OnceLock<HashSet<&'static [u8]>> = std::sync::OnceLock::new();
    let set = SET.get_or_init(|| BOILER_WORDS.iter().map(|w| w.as_bytes()).collect());
    if t.iter().any(|c| c.is_ascii_uppercase()) {
        set.contains(t.to_ascii_lowercase().as_slice())
    } else {
        set.contains(t)
    }
}

/// Classes of post containers in WordPress, microformats and blog engines: content, whatever else matches
const CONTENT_CLASSES: &[&str] = &["hentry", "h-entry", "type-post", "entry-content", "post-body", "instapaper_body", "post-content", "article-body"];

fn boiler_hit(s: &[u8]) -> bool {
    for name in s.split(|c| c.is_ascii_whitespace()).filter(|n| !n.is_empty()) {
        let parts: Vec<&[u8]> = name.split(|c| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
        if phrase_hit(&parts) {
            return true;
        }
        for (i, t) in parts.iter().enumerate() {
            if t.len() > 16 || !boiler_word(t) {
                continue;
            }
            let prev = if i > 0 { Some(parts[i - 1]) } else { None };
            let hit = if eq_ci(t, "widget") || eq_ci(t, "widgets") {
                !prev.is_some_and(|p| eq_ci(p, "elementor"))
            } else if eq_ci(t, "sidebar") {
                i == 0 || prev.is_some_and(|p| SIDEBAR_BEFORE.iter().any(|w| eq_ci(p, w)))
            } else if eq_ci(t, "ad") || eq_ci(t, "ads") {
                i == 0
            } else {
                true
            };
            if hit {
                return true;
            }
        }
    }
    false
}

/// Class and id tokens of an element, hashed (FNV-1a, 32 bit): split at ASCII characters other than letters and
/// digits, lowercased, trailing digits removed ("item3" = "item"); any script, 2 to 32 bytes, at most 12.
fn class_tokens(class: &[u8], id: &[u8]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for t in class.split(|c| c.is_ascii() && !c.is_ascii_alphanumeric()).chain(id.split(|c| c.is_ascii() && !c.is_ascii_alphanumeric())) {
        let mut n = t.len();
        while n > 0 && t[n - 1].is_ascii_digit() {
            n -= 1;
        }
        let t = &t[..n];
        if t.len() < 2 || t.len() > 32 {
            continue;
        }
        let mut h: u32 = 0x811c9dc5;
        for &c in t {
            h = (h ^ c.to_ascii_lowercase() as u32).wrapping_mul(0x01000193);
        }
        if !out.contains(&h) {
            out.push(h);
            if out.len() >= 12 {
                break;
            }
        }
    }
    out
}

/// Class and id tokens of a block's element and its ancestors, nearest first (TOKEN_LEVELS levels).
pub const TOKEN_LEVELS: usize = 8;
pub fn block_tokens(p: &Page, b: &Block) -> Vec<Vec<u32>> {
    let ne = p.parents.len();
    let mut e = (b.elem as usize).min(ne.saturating_sub(1));
    let mut out = Vec::with_capacity(TOKEN_LEVELS);
    for _ in 0..TOKEN_LEVELS {
        out.push(p.tokens.get(e).cloned().unwrap_or_default());
        if e == 0 || e >= ne {
            break;
        }
        e = p.parents[e] as usize;
    }
    out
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
        } else if is_alnum(c) {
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
    text.chars().any(|c| is_alpha(c))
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
    lang: String,
}

impl Cur {
    fn new() -> Self {
        Cur { text: String::new(), link_chars: 0, space: false, lang: String::new() }
    }
}

#[derive(Default)]
struct Depth {
    strong: u32,
    th: u32,
    deferred: u32,
    comment: u32,
    boiler: u32,
    main: u32,
    heading: u32,
    pre: u32,
    hidden: u32,
    link: u32,
    skip: u32,
    quote: u32,
    post: u32,
    /// comment containers opened inside a post (comments under an answer): comments again
    cin: u32,
    /// schema.org comment items outside any post
    citem: u32,
}

struct Frame {
    /// 1 = h1..h6, 2 = ul/ol, 3 = th, 4 = inline code
    mark: u8,
    strong: bool,
    eid: u32,
    deferred: bool,
    comment: bool,
    rt: u8,
    block: bool,
    boiler: bool,
    main: bool,
    heading: bool,
    pre: bool,
    hidden: bool,
    link: bool,
    skip: bool,
    quote: bool,
    /// a post in schema.org microdata: never a dropped comment
    post: bool,
    /// a comment container inside a post
    cin: bool,
    /// a schema.org comment item outside any post
    citem: bool,
    bidx: Option<u32>,
}

/// TeX written in the page (MathJax and KaTeX sources): \(..\) becomes $..$ and \[..\] becomes $$..$$,
/// the form used for converted MathML, so all math has one notation.
fn unify_tex(s: String) -> String {
    if !s.contains("\\(") && !s.contains("\\[") {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    loop {
        let a = rest.find("\\(");
        let b = rest.find("\\[");
        let (i, close, d) = match (a, b) {
            (Some(x), Some(y)) if y < x => (y, "\\]", "$$"),
            (Some(x), _) => (x, "\\)", "$"),
            (None, Some(y)) => (y, "\\]", "$$"),
            (None, None) => break,
        };
        // "\\[" is a TeX line break with spacing, not a delimiter
        if i > 0 && rest.as_bytes()[i - 1] == b'\\' {
            out.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
            continue;
        }
        match rest[i + 2..].find(close) {
            Some(j) if !rest[i + 2..i + 2 + j].trim().is_empty() => {
                let inner = rest[i + 2..i + 2 + j].trim();
                out.push_str(&rest[..i]);
                // macro definitions (MathJax preambles) are not content
                if !["\\newcommand", "\\renewcommand", "\\def\\", "\\DeclareMathOperator"].iter().any(|m| inner.starts_with(m)) {
                    out.push_str(d);
                    out.push_str(inner);
                    out.push_str(d);
                }
                rest = &rest[i + 2 + j + 2..];
            }
            _ => {
                out.push_str(&rest[..i + 2]);
                rest = &rest[i + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn flush(cur: &mut Cur, d: &Depth, boil: &[u32], rt: (u32, u32), elem: u32, kind: Kind, out: &mut Vec<Block>) {
    let t = if d.pre > 0 { cur.text.trim_matches(|c| c == '\n' || c == '\r') } else { cur.text.trim() };
    if !t.trim().is_empty() {
        let text: String = if d.pre > 0 {
            // code: lines as written (indentation kept), trailing spaces and outer blank lines removed
            t.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string()
        } else {
            unify_tex(t.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n"))
        };
        let kind = if d.pre > 0 { Kind::Pre } else { kind };
        let (u, chars) = units(&text);
        out.push(Block {
            kind,
            quote: d.quote.min(9) as u8,
            lang: if d.pre > 0 { std::mem::take(&mut cur.lang) } else { String::new() },
            th: d.th > 0,
            text,
            chars,
            link_chars: cur.link_chars.min(chars),
            units: u,
            boiler: d.boiler > 0,
            main: d.main > 0,
            heading: d.heading > 0,
            pre: d.pre > 0,
            boil_anc: boil.to_vec(),
            hidden: d.hidden > 0 && (d.post == 0 || d.cin > 0), // answers in FAQ accordions are collapsed, not hidden
            strong: d.strong > 0,
            row: rt.0,
            table: rt.1,
            cells: false,
            elem,
            comment: d.comment > 0 && (d.post == 0 || d.cin > 0),
            post: d.post > 0 && d.cin == 0,
            citem: d.citem > 0 && d.post == 0,
            deferred: d.deferred > 0,
            base: Class::Bad,
            class: Class::Bad,
        });
    }
    cur.text.clear();
    cur.link_chars = 0;
    cur.space = false;
    if d.pre == 0 {
        cur.lang.clear();
    }
}

/// Language of a code block from its class: "language-x", "lang-x", "highlight-source-x", "brush: x"
fn fence_lang(class: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(class).ok()?;
    let ok = |l: &str| !l.is_empty() && l.len() <= 20 && l.bytes().all(|c| c.is_ascii_alphanumeric() || b"+#-_.".contains(&c));
    let mut toks = s.split(|c: char| c.is_ascii_whitespace() || c == ';').filter(|t| !t.is_empty());
    while let Some(t) = toks.next() {
        let t = t.to_ascii_lowercase();
        for pre in ["language-", "lang-", "highlight-source-"] {
            if let Some(l) = t.strip_prefix(pre) {
                if ok(l) && l != "none" && l != "plaintext" && l != "text" {
                    return Some(l.to_string());
                }
            }
        }
        if t == "brush:" {
            if let Some(l) = toks.next() {
                let l = l.to_ascii_lowercase();
                if ok(&l) {
                    return Some(l);
                }
            }
        } else if let Some(l) = t.strip_prefix("brush:") {
            if ok(l) {
                return Some(l.to_string());
            }
        }
    }
    None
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
    let mut strong_boil: Vec<bool> = Vec::new();
    let (mut rows, mut tables): (Vec<u32>, Vec<u32>) = (Vec::new(), Vec::new());
    let mut n_rt: u32 = 0;
    p.parents.push(u32::MAX);
    p.tokens.push(Vec::new());
    let mut hlevels: Vec<u8> = Vec::new();
    let mut lists: Vec<(bool, u32)> = Vec::new();
    let mut item: Option<Kind> = None;
    // text positions just after open emphasis markers
    let mut emph: Vec<(usize, usize, usize)> = Vec::new(); // (position after the marker, marker length, block count)
    // a block break inside an open emphasis: its markers in the text being flushed are removed
    macro_rules! strip_emph {
        () => {
            for e in emph.iter_mut().rev() {
                if e.2 == p.blocks.len() && e.0 <= cur.text.len() && e.0 >= e.1 {
                    cur.text.replace_range(e.0 - e.1..e.0, "");
                    e.2 = usize::MAX;
                }
            }
        };
    }
    // kind of the text gathered so far: list item (once), heading, or paragraph
    macro_rules! kind_now {
        () => {
            match item.take() {
                Some(k) => k,
                None => match hlevels.last() {
                    Some(&l) => Kind::Heading(l),
                    None => Kind::Para,
                },
            }
        };
    }
    let mut ld: Vec<&[u8]> = Vec::new();
    for e in ev.iter() {
        match e {
            Ev::Json(j) => ld.push(j),
            Ev::Title(t) => p.title = String::from_utf8_lossy(t).split_whitespace().collect::<Vec<_>>().join(" "),
            Ev::Open { tag, class, id, role, link, hidden, deferred, ad, post, citem } => {
                if tag == b"br" {
                    cur.text.push('\n');
                    cur.space = false;
                    let eid = stack.last().map(|f| f.eid).unwrap_or(0);
                    stack.push(Frame { mark: 0, strong: false, eid, deferred: false, comment: false, rt: 0, block: false, boiler: false, main: false, heading: false, pre: false, hidden: false, link: false, skip: false, quote: false, post: false, cin: false, citem: false, bidx: None });
                    continue;
                }
                let panel = tag != b"noscript" && collapsed_panel(class, role);
                let hidden = (hidden || class_is(class, HIDE_CLASSES)) && !panel;
                let deferred = deferred && !panel;
                // hidden inline text inside visible text (screen-reader labels, hidden MathML copies next to
                // formula images) is skipped, so the sentence stays whole; other hidden elements are their own
                // block, so their text keeps the hidden mark (used when the page has nothing visible)
                let skip = hidden && !deferred && d.hidden == 0 && !in_list(tag, BLOCK_TAGS);
                let block = in_list(tag, BLOCK_TAGS) || (hidden && !skip);
                let par = stack.last().map(|f| f.eid).unwrap_or(0);
                if block {
                    strip_emph!();
                    let had = !cur.text.trim().is_empty();
                    let k = if had { kind_now!() } else { Kind::Para };
                    flush(&mut cur, &d, &boil_open, (rows.last().copied().unwrap_or(0), tables.last().copied().unwrap_or(0)), par, k, &mut p.blocks);
                }
                p.parents.push(par);
                p.tokens.push(if opt.model || opt.keep_tree { class_tokens(class, id) } else { Vec::new() });
                let eid = (p.parents.len() - 1) as u32;
                let is_main = tag == b"main" || tag == b"article" || role == b"main" || role == b"article"
                    || class_is(class, CONTENT_CLASSES);
                let header = tag == b"header" || words_hit(class, &["header"]) || words_hit(id, &["header"]);
                let boiler = ad
                    || in_list(tag, BOILER_TAGS)
                    || in_list(role, BOILER_ROLES)
                    || in_list(role, BOILER_ROLES_MORE)
                    || boiler_hit(class)
                    || boiler_hit(id)
                    || (header && d.main == 0);
                let heading = tag.len() == 2 && tag[0] == b'h' && (b'1'..=b'6').contains(&tag[1]);
                let pre = tag == b"pre";
                let page_el = tag == b"body" || tag == b"html";
                let boiler = boiler && !is_main && !page_el;
                let strong = boiler && (ad || words_hit(class, STRONG_WORDS) || words_hit(id, STRONG_WORDS));
                let comment = !is_main && !post && !page_el && (words_hit(class, COMMENT_WORDS) || words_hit(id, COMMENT_WORDS));
                let bidx = if boiler {
                    n_boil += 1;
                    strong_boil.push(strong);
                    boil_open.push(n_boil - 1);
                    Some(n_boil - 1)
                } else {
                    None
                };
                let mark = if heading {
                    hlevels.push(tag[1] - b'0');
                    1
                } else if tag == b"ul" || tag == b"ol" {
                    lists.push((tag == b"ol", 0));
                    2
                } else if tag == b"th" {
                    d.th += 1;
                    3
                } else if tag == b"code" && d.pre == 0 && opt.markdown {
                    if cur.space && !cur.text.is_empty() && !cur.text.ends_with('\n') {
                        cur.text.push(' ');
                    }
                    cur.space = false;
                    cur.text.push('`');
                    4
                } else if opt.markdown && d.pre == 0 && d.heading == 0 && !heading
                    && (tag == b"b" || tag == b"strong" || tag == b"em" || tag == b"i")
                    && !stack.iter().any(|f| f.mark >= 4)
                {
                    // inline emphasis: **bold**, *italic* (not in headings, code or another emphasis)
                    if cur.space && !cur.text.is_empty() && !cur.text.ends_with('\n') {
                        cur.text.push(' ');
                    }
                    cur.space = false;
                    let m = if tag == b"b" || tag == b"strong" { "**" } else { "*" };
                    cur.text.push_str(m);
                    emph.push((cur.text.len(), m.len(), p.blocks.len()));
                    if m.len() == 2 { 5 } else { 6 }
                } else {
                    0
                };
                if tag == b"dt" {
                    item = Some(Kind::Term);
                }
                if opt.markdown && (pre || (tag == b"code" && d.pre > 0)) && cur.lang.is_empty() {
                    if let Some(l) = fence_lang(class) {
                        cur.lang = l;
                    }
                }
                if tag == b"li" {
                    let depth = lists.len().max(1) as u8;
                    let (ordered, n) = match lists.last_mut() {
                        Some(l) => {
                            l.1 += 1;
                            (l.0, l.1)
                        }
                        None => (false, 0),
                    };
                    item = Some(Kind::Item(ordered, n, depth));
                }
                let rt = if tag == b"tr" { 1 } else if tag == b"table" { 2 } else { 0 };
                if rt > 0 {
                    n_rt += 1;
                    if rt == 1 { rows.push(n_rt) } else { tables.push(n_rt); rows.push(0) }
                }
                let f = Frame { mark, strong, eid, deferred, comment, rt, block, boiler, main: is_main, heading, pre, hidden, link, skip, quote: tag == b"blockquote", post, cin: comment && d.post > 0, citem: citem && d.post == 0 && d.citem == 0, bidx };
                if f.strong { d.strong += 1 }
                if f.deferred { d.deferred += 1 }
                if f.comment { d.comment += 1 }
                if f.boiler { d.boiler += 1 }
                if f.main { d.main += 1 }
                if f.heading { d.heading += 1 }
                if f.pre { d.pre += 1 }
                if f.hidden { d.hidden += 1 }
                if f.skip { d.skip += 1 }
                if f.quote { d.quote += 1 }
                if f.post { d.post += 1 }
                if f.cin { d.cin += 1 }
                if f.citem { d.citem += 1 }
                if f.link { d.link += 1 }
                stack.push(f);
            }
            Ev::Close => {
                if let Some(f) = stack.pop() {
                    if f.mark == 4 {
                        cur.text.push('`');
                    } else if f.mark == 5 || f.mark == 6 {
                        let m = if f.mark == 5 { "**" } else { "*" };
                        if let Some((pos, _, g)) = emph.pop() {
                            if g == p.blocks.len() && pos <= cur.text.len() && cur.text.is_char_boundary(pos) {
                                if cur.text[pos..].trim().is_empty() {
                                    // empty span: the opener goes
                                    cur.text.truncate(pos - m.len());
                                    let n = cur.text.trim_end().len();
                                    if n < cur.text.len() {
                                        cur.text.truncate(n);
                                        cur.space = true;
                                    }
                                } else {
                                    // spaces move outside the markers ("** a **" is not Markdown)
                                    let lead = cur.text[pos..].len() - cur.text[pos..].trim_start().len();
                                    if lead > 0 {
                                        cur.text.replace_range(pos - m.len()..pos + lead, &format!(" {m}"));
                                    }
                                    let n = cur.text.trim_end().len();
                                    let tail = cur.text.split_off(n);
                                    cur.text.push_str(m);
                                    if !tail.is_empty() {
                                        cur.space = true;
                                    }
                                }
                            }
                        }
                    }
                    if f.block {
                        strip_emph!();
                        let had = !cur.text.trim().is_empty();
                        let k = if had { kind_now!() } else { Kind::Para };
                        flush(&mut cur, &d, &boil_open, (rows.last().copied().unwrap_or(0), tables.last().copied().unwrap_or(0)), f.eid, k, &mut p.blocks);
                    }
                    match f.mark {
                        1 => {
                            hlevels.pop();
                        }
                        2 => {
                            lists.pop();
                        }
                        3 => d.th -= 1,
                        _ => {}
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
                    if f.strong { d.strong -= 1 }
                    if f.deferred { d.deferred -= 1 }
                    if f.comment { d.comment -= 1 }
                    if f.boiler { d.boiler -= 1 }
                    if f.main { d.main -= 1 }
                    if f.heading { d.heading -= 1 }
                    if f.pre { d.pre -= 1 }
                    if f.hidden { d.hidden -= 1 }
                    if f.skip { d.skip -= 1 }
                    if f.quote { d.quote -= 1 }
                    if f.post { d.post -= 1 }
                    if f.cin { d.cin -= 1 }
                    if f.citem { d.citem -= 1 }
                    if f.link { d.link -= 1 }
                }
            }
            Ev::Text(t) => {
                if d.skip > 0 {
                    continue;
                }
                let s = String::from_utf8_lossy(t);
                // icon-font glyphs (a text node of private-use characters only) and the pilcrow of heading
                // anchors are not text
                if s.len() <= 16 {
                    let st = s.trim();
                    if !st.is_empty() && st.chars().count() <= 3 && st.chars().all(|c| ('\u{E000}'..='\u{F8FF}').contains(&c))
                        || (d.link > 0 && st == "\u{B6}")
                    {
                        continue;
                    }
                }
                if d.pre > 0 {
                    // zero-width spaces and byte-order marks are never shown
                    if s.contains(['\u{200B}', '\u{FEFF}']) {
                        cur.text.push_str(&s.replace(['\u{200B}', '\u{FEFF}'], ""));
                    } else {
                        cur.text.push_str(&s);
                    }
                    if d.link > 0 {
                        cur.link_chars += s.chars().filter(|c| !c.is_whitespace()).count();
                    }
                    continue;
                }
                let mut n = 0usize;
                for c in s.chars() {
                    if c.is_whitespace() {
                        cur.space = true;
                    } else if c == '\u{200B}' || c == '\u{FEFF}' {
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
    strip_emph!();
    let k = kind_now!();
    flush(&mut cur, &d, &boil_open, (0, 0), 0, k, &mut p.blocks);
    unwrap_boiler(&mut p.blocks, &strong_boil, opt);
    if opt.tables {
        merge_rows(&mut p.blocks, opt);
    }
    // replies marked as comments beside a marked post (vBulletin): posts, like the first one
    if p.blocks.iter().any(|b| b.post) {
        for b in p.blocks.iter_mut().filter(|b| b.citem) {
            b.post = true;
            b.comment = false;
        }
    }
    classify(&mut p.blocks, &p.parents, opt, 0);
    // pages that show their text only after scripts run (streamed React pages, noscript copies for crawlers):
    // hidden text, if nothing visible is left or the hidden text holds far more good text than the visible page
    if p.blocks.iter().any(|b| b.hidden) {
        let good = |bs: &[Block]| bs.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum::<usize>();
        let g1 = good(&p.blocks);
        if g1 == 0 {
            classify(&mut p.blocks, &p.parents, opt, 2);
        } else if opt.hidden_dominant && p.blocks.iter().any(|b| b.deferred) {
            let mut alt = p.blocks.clone();
            classify(&mut alt, &p.parents, opt, 1);
            let g2 = good(&alt);
            if g2 >= 3 * g1 && g2 >= g1 + 500 {
                p.blocks = alt;
            }
        }
    }
    // the text in the page's JSON-LD (articleBody, forum and Q&A posts) when the page shows little of it:
    // pages that render their text by script, or show a teaser of an article the markup holds in full
    let good: usize = p.blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum();
    let raw: usize = ld.iter().map(|j| j.len()).sum();
    if let Some(body) = if raw >= 500 && (good < 200 || raw >= 2 * good) { ld_text(&ld) } else { None } {
        let n: usize = body.iter().map(|l| l.chars().count()).sum();
        if n >= 500 && (good < 200 || n >= 2 * good) {
            // a near-empty page gets the JSON-LD text; a page with text keeps it and gets the lines it lacks
            let have: String = if good < 200 {
                for b in p.blocks.iter_mut() {
                    b.class = Class::Bad;
                }
                String::new()
            } else {
                p.blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.text.as_str()).collect::<Vec<_>>().join("\n")
            };
            for l in body {
                if have.is_empty() || !have.contains(l.as_str()) {
                    p.blocks.push(text_block(l));
                }
            }
        }
    }
    if opt.model && !p.blocks.is_empty() {
        review(&mut p, opt);
    }
    if debug() {
        for b in &p.blocks {
            let t: String = b.text.chars().take(70).collect();
            eprintln!("{:?} base={:?} u={:.0} ld={:.2} boil={} strong={} hid={} main={} com={} | {}", b.class, b.base, b.units,
                b.link_chars as f32 / b.chars.max(1) as f32, b.boiler, b.strong, b.hidden, b.main, b.comment, t.replace('\n', " "));
        }
    }
    if !opt.keep_tree {
        p.parents = Vec::new();
        p.tokens = Vec::new();
    }
    p
}

/// A good paragraph block made from plain text (JSON-LD text).
fn text_block(text: String) -> Block {
    let (u, chars) = units(&text);
    Block {
        kind: Kind::Para, quote: 0, lang: String::new(), th: false, text, chars, link_chars: 0, units: u,
        boiler: false, main: true, heading: false, pre: false, boil_anc: Vec::new(), hidden: false, strong: false,
        deferred: false, row: 0, table: 0, cells: false, elem: 0, comment: false, post: false, citem: false, base: Class::Good, class: Class::Good,
    }
}

/// Schema.org types whose "text" is a post: forum threads, Q&A pages, comments, reviews.
const LD_POSTS: &[&str] = &[
    "DiscussionForumPosting", "SocialMediaPosting", "Question", "Answer", "Comment", "BlogPosting", "Article",
    "NewsArticle", "Review",
];

/// Main text held in JSON-LD scripts, as paragraphs: the longest articleBody, or the posts of a forum or Q&A page
/// (text of DiscussionForumPosting, Question, Answer, Comment, ...), whichever is longer.
fn ld_text(scripts: &[&[u8]]) -> Option<Vec<String>> {
    fn walk(v: &serde_json::Value, body: &mut String, posts: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                let is_post = match m.get("@type") {
                    Some(serde_json::Value::String(t)) => LD_POSTS.contains(&t.as_str()),
                    Some(serde_json::Value::Array(a)) => a.iter().any(|t| t.as_str().is_some_and(|t| LD_POSTS.contains(&t))),
                    _ => false,
                };
                for (k, x) in m {
                    match (k.as_str(), x) {
                        ("articleBody", serde_json::Value::String(t)) => {
                            if t.len() > body.len() {
                                *body = t.clone();
                            }
                        }
                        ("text", serde_json::Value::String(t)) if is_post => {
                            if !posts.contains(t) {
                                posts.push(t.clone());
                            }
                        }
                        _ => walk(x, body, posts),
                    }
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, body, posts)),
            _ => {}
        }
    }
    let (mut body, mut posts) = (String::new(), Vec::new());
    for j in scripts {
        if memchr::memmem::find(j, b"articleBody").is_none() && memchr::memmem::find(j, b"\"text\"").is_none() {
            continue;
        }
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(j) {
            walk(&v, &mut body, &mut posts);
        }
    }
    let joined = posts.join("\n");
    let t = if joined.len() > body.len() { joined } else { body };
    let lines: Vec<String> = strip_markup(&t)
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines)
    }
}

/// HTML in JSON-LD text to plain text: tags go (block ends become line breaks), common entities are decoded.
fn strip_markup(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['<', '&']) {
        o.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with('<') {
            match rest.find('>') {
                Some(j) if j < 1000 => {
                    let tag = rest[1..j].trim_start_matches('/').to_ascii_lowercase();
                    let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                    if matches!(name.as_str(), "br" | "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" | "blockquote") {
                        o.push('\n');
                    }
                    rest = &rest[j + 1..];
                }
                _ => {
                    o.push('<');
                    rest = &rest[1..];
                }
            }
        } else {
            let end = rest[1..].find(';').map(|j| j + 1).filter(|&j| j <= 10);
            let ent = end.map(|j| &rest[1..j]);
            let c = match ent {
                Some("amp") => Some('&'),
                Some("lt") => Some('<'),
                Some("gt") => Some('>'),
                Some("quot") => Some('"'),
                Some("apos") => Some('\''),
                Some("nbsp") => Some(' '),
                Some(e) if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
                Some(e) if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            match (c, end) {
                (Some(c), Some(j)) => {
                    o.push(c);
                    rest = &rest[j + 1..];
                }
                _ => {
                    o.push('&');
                    rest = &rest[1..];
                }
            }
        }
    }
    o.push_str(rest);
    o
}

/// ELEK_DEBUG=1: print every block with its decision to stderr
fn debug() -> bool {
    static D: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *D.get_or_init(|| std::env::var_os("ELEK_DEBUG").is_some())
}

/// A boilerplate-marked element that holds a large share of the page's long text is a page wrapper
/// (e.g. class "has-sidebar" on the whole layout), not boilerplate: its mark is ignored.
/// The same holds for strong marks (cookie, popup, modal): a "modal" class on the page layout does not drop the page.
fn unwrap_boiler(blocks: &mut [Block], strong: &[bool], _o: &Options) {
    let n = strong.len();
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
        b.strong = b.boil_anc.iter().any(|&i| strong[i as usize] && !wrapper[i as usize]);
    }
}

/// show: 0 = visible text only, 1 = also deferred text, 2 = all hidden text too
fn visible(b: &Block, show: u8) -> bool {
    !b.hidden || show == 2 || (show == 1 && b.deferred)
}

fn repeated_items(blocks: &mut [Block], parents: &[u32], show_hidden: u8, ratio: f32) -> bool {
    let n = parents.len();
    let ok = |b: &Block| !b.boiler && !b.comment && visible(b, show_hidden) && has_letters(&b.text);
    let mut units = vec![0f32; n];
    let mut links = vec![0usize; n];
    let mut chars = vec![0usize; n];
    for b in blocks.iter().filter(|b| ok(b)) {
        let mut e = b.elem;
        while (e as usize) < n {
            units[e as usize] += b.units;
            links[e as usize] += b.link_chars;
            chars[e as usize] += b.chars;
            e = parents[e as usize];
        }
    }
    // per parent: number and word units of children that are items
    let mut cnt = vec![0u32; n];
    let mut tot = vec![0f32; n];
    for e in 1..n {
        let p = parents[e];
        if (p as usize) < n && units[e] >= 15.0 && (links[e] as f32) <= 0.6 * chars[e] as f32 {
            cnt[p as usize] += 1;
            tot[p as usize] += units[e];
        }
    }
    let best = (1..n).filter(|&e| cnt[e] >= 3).max_by(|&a, &b| tot[a].total_cmp(&tot[b]));
    let best = match best {
        Some(b) => b as u32,
        None => return false,
    };
    let good_units: f32 = blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.units).sum();
    if tot[best as usize] < ratio * good_units {
        return false;
    }
    // blocks inside an item of `best`
    let item_of = |mut e: u32| {
        let mut child = u32::MAX;
        while (e as usize) < n && e > best {
            child = e;
            e = parents[e as usize];
        }
        if e == best && child != u32::MAX && units[child as usize] >= 15.0 && (links[child as usize] as f32) <= 0.6 * chars[child as usize] as f32 {
            Some(child)
        } else {
            None
        }
    };
    let mut changed = false;
    for b in blocks.iter_mut() {
        // link lines inside an item (post numbers, dates, attachments) stay out
        if b.class != Class::Good && ok(b) && b.units >= 2.0 && (b.units >= 8.0 || 2 * b.link_chars <= b.chars) && item_of(b.elem).is_some() {
            b.class = Class::Good;
            changed = true;
        }
    }
    changed
}

fn content_root(blocks: &mut [Block], parents: &[u32], o: &Options, show_hidden: u8) {
    let n = parents.len();
    let total: usize = blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum();
    if total < 200 {
        return;
    }
    let up = |acc: &mut Vec<usize>, mut e: u32, c: usize| {
        while (e as usize) < n {
            acc[e as usize] += c;
            e = parents[e as usize];
        }
    };
    let mut good = vec![0usize; n];
    let mut vis = vec![0usize; n];
    for b in blocks.iter() {
        if b.class == Class::Good {
            up(&mut good, b.elem, b.chars);
        }
        if !b.boiler && visible(b, show_hidden) {
            up(&mut vis, b.elem, b.chars);
        }
    }
    // elements holding >= root_share of the good text form one chain; the last one in document order is the deepest
    let need = (o.root_share * total as f32) as usize;
    let root = match (1..n).rev().find(|&e| good[e] >= need) {
        Some(r) => r as u32,
        None => return,
    };
    if (good[root as usize] as f32) < o.root_purity * vis[root as usize] as f32 {
        return;
    }
    let inside = |mut e: u32| {
        while e > root && (e as usize) < n {
            e = parents[e as usize];
        }
        e == root
    };
    for b in blocks.iter_mut() {
        if inside(b.elem) {
            let ld = b.link_chars as f32 / b.chars.max(1) as f32;
            if b.class != Class::Good
                && !b.boiler
                && visible(b, show_hidden)
                && ld <= o.max_link_density
                && b.units >= o.root_min_units
                && has_letters(&b.text)
            {
                b.class = Class::Good;
            }
        } else if b.class == Class::Good && b.units < o.boiler_units && !(o.comments && b.comment) && !(b.post && b.units >= 6.0) {
            b.class = Class::Bad;
        }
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
            m.th = g.iter().all(|b| b.th);
            m.kind = Kind::Para;
            out.push(m);
        } else {
            out.extend(g.iter().cloned());
        }
        i = j;
    }
    *blocks = out;
}

/// A heading with no kept text under it (before the next heading of the same or a higher level) goes.
fn drop_dangling_headings(blocks: &mut [Block]) {
    // a heading is short; a long block inside heading markup is an unclosed tag around the text
    let lvl = |b: &Block| {
        if b.units > 30.0 || (b.units >= 10.0 && ends_sentence(&b.text)) {
            return None;
        }
        match b.kind {
            Kind::Heading(l) => Some(l),
            _ if b.heading => Some(6),
            _ => None,
        }
    };
    let mut keep_under = vec![false; blocks.len()];
    let mut open: Vec<(usize, u8)> = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if b.class != Class::Good {
            continue;
        }
        match lvl(b) {
            Some(l) => {
                while open.last().is_some_and(|&(_, ol)| ol >= l) {
                    open.pop();
                }
                open.push((i, l));
            }
            None => {
                for &(j, _) in &open {
                    keep_under[j] = true;
                }
                open.clear();
            }
        }
    }
    // three or more headings of one level in a row, with nothing under them, are a list of titles: kept
    let good: Vec<usize> = (0..blocks.len()).filter(|&i| blocks[i].class == Class::Good).collect();
    let mut k = 0;
    while k < good.len() {
        let i = good[k];
        let l = match lvl(&blocks[i]) {
            Some(l) if !keep_under[i] => l,
            _ => {
                k += 1;
                continue;
            }
        };
        let mut e = k + 1;
        while e < good.len() && !keep_under[good[e]] && lvl(&blocks[good[e]]) == Some(l) {
            e += 1;
        }
        if e - k >= 3 {
            for &j in &good[k..e] {
                keep_under[j] = true;
            }
        }
        k = e;
    }
    // never empties a page
    if blocks.iter().enumerate().all(|(i, b)| b.class != Class::Good || (lvl(b).is_some() && !keep_under[i])) {
        return;
    }
    for (i, b) in blocks.iter_mut().enumerate() {
        if b.class == Class::Good && lvl(b).is_some() && !keep_under[i] {
            b.class = Class::Bad;
        }
    }
}

fn classify(blocks: &mut [Block], parents: &[u32], o: &Options, show_hidden: u8) {
    // 1. on its own
    for b in blocks.iter_mut() {
        let ld = b.link_chars as f32 / b.chars.max(1) as f32;
        b.class = if b.strong || !visible(b, show_hidden) || !has_letters(&b.text) || ld > o.max_link_density || (b.boiler && b.units < o.boiler_units) {
            Class::Bad
        } else if b.kind == Kind::Pre && ld <= 0.2 && b.units >= 3.0 {
            // code and preformatted text have no sentence ends: kept on their own
            Class::Good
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
            // rows with letters (number-only rows are kept with their table, but do not make one)
            e.0 += has_letters(&b.text) as usize;
            e.1 += b.chars;
            e.2 += b.link_chars;
            e.3 += b.units;
            e.4 &= !b.boiler && (b.main || !has_main) && visible(b, show_hidden);
        }
        for b in blocks.iter_mut().filter(|b| b.cells && !b.strong && visible(b, show_hidden)) {
            let (n, c, l, u, ok) = agg[&b.table];
            if ok && n >= 2 && u >= 8.0 && (l as f32) <= 0.5 * c as f32 && (b.link_chars as f32) <= 0.5 * b.chars as f32 {
                b.class = Class::Good;
            }
        }
    }
    // 2b2. comment sections go when the page has its own main text
    if !o.comments {
        let other: usize = blocks.iter().filter(|b| b.class == Class::Good && !b.comment).map(|b| b.chars).sum();
        if other >= 300 {
            for b in blocks.iter_mut().filter(|b| b.comment) {
                b.class = Class::Bad;
            }
        }
    }
    // 2c. content root (as Readability and Trafilatura pick a content node): the deepest element that
    // holds most of the good text. Inside it shorter blocks are kept; outside it short good blocks go.
    if o.content_root && parents.len() > 1 {
        content_root(blocks, parents, o, show_hidden);
    }
    // 3. main region
    let good_chars: usize = blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum();
    let main_chars: usize = blocks.iter().filter(|b| b.class == Class::Good && b.main).map(|b| b.chars).sum();
    if good_chars > 0 && main_chars as f32 >= 0.6 * good_chars as f32 {
        for b in blocks.iter_mut() {
            if b.class == Class::Good && !b.main && b.units < o.boiler_units && !(o.comments && b.comment) && !(b.post && b.units >= 6.0) {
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
                && visible(b, show_hidden)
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
    // 3c. repeated items (card grids, lists of posts, products, courses; after rs-trafilatura): the parent with the
    // most children that each hold >= 15 word units; its items are kept when they hold more text than the good blocks
    if o.listings && parents.len() > 1 {
        if repeated_items(blocks, parents, show_hidden, o.items_ratio) {
            good_chars = blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars).sum();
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
                if b.units >= o.good_units && (!b.boiler || b.main) && visible(b, show_hidden) && has_letters(&b.text) {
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
    drop_dangling_headings(blocks);
}

impl Page {
    /// Plain text: one line per paragraph, list item and table row; code as written.
    pub fn text(&self) -> String {
        self.render(false)
    }

    /// Plain text, or Markdown: "#" headings, "-"/"1." list items, "| a | b |" tables with a header row,
    /// ``` code blocks; paragraphs separated by a blank line.
    pub fn render(&self, markdown: bool) -> String {
        let mut s = String::new();
        let mut prev: Option<&Block> = None;
        for b in self.blocks.iter().filter(|b| b.class == Class::Good) {
            if !markdown {
                if !s.is_empty() {
                    s.push('\n');
                }
                s.push_str(&b.text);
                continue;
            }
            let same_table = prev.is_some_and(|p| p.cells && b.cells && p.table == b.table);
            let tight = same_table || prev.is_some_and(|p| matches!(p.kind, Kind::Item(..)) && matches!(b.kind, Kind::Item(..)));
            if !s.is_empty() {
                s.push_str(if tight { "\n" } else { "\n\n" });
            }
            let start = s.len();
            if b.cells {
                let cols: Vec<&str> = b.text.split(" | ").collect();
                s.push_str("| ");
                s.push_str(&cols.iter().map(|c| c.replace('|', "\\|").replace('\n', " ")).collect::<Vec<_>>().join(" | "));
                s.push_str(" |");
                if !same_table {
                    s.push_str("\n|");
                    for _ in &cols {
                        s.push_str(" --- |");
                    }
                }
            } else {
                match b.kind {
                    Kind::Heading(l) => {
                        for _ in 0..l.clamp(1, 6) {
                            s.push('#');
                        }
                        s.push(' ');
                        s.push_str(&b.text.replace('\n', " "));
                    }
                    Kind::Item(ordered, n, depth) => {
                        let ind = "  ".repeat(depth.saturating_sub(1) as usize);
                        s.push_str(&ind);
                        if ordered {
                            s.push_str(&format!("{}. ", n.max(1)));
                        } else {
                            s.push_str("- ");
                        }
                        s.push_str(&b.text.replace('\n', &format!("\n{ind}  ")));
                    }
                    Kind::Pre => {
                        s.push_str("```");
                        s.push_str(&b.lang);
                        s.push('\n');
                        s.push_str(&b.text);
                        s.push_str("\n```");
                    }
                    Kind::Term => {
                        s.push_str("**");
                        s.push_str(&b.text.replace('\n', " "));
                        s.push_str("**");
                    }
                    Kind::Para => s.push_str(&b.text),
                }
            }
            if b.quote > 0 {
                // blockquote: every line gets "> " per level (a quoted post in a forum reply stays apart)
                let q = "> ".repeat(b.quote as usize);
                let body = s.split_off(start);
                s.push_str(&body.lines().map(|l| format!("{q}{l}").trim_end().to_string()).collect::<Vec<_>>().join("\n"));
            }
            prev = Some(b);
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

/// Coarse script of a letter (0 = none): enough to tell a block's script from the page's main script.
/// Bit tables over the BMP for char::is_alphabetic and char::is_alphanumeric, and a byte table for script_of:
/// built once from the same functions, so the answers are identical (the std slow path was ~10% of the time).
struct CharTabs {
    alpha: Vec<u64>,
    alnum: Vec<u64>,
    script: Vec<u8>,
}

fn tabs() -> &'static CharTabs {
    static T: std::sync::OnceLock<CharTabs> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = CharTabs { alpha: vec![0; 1024], alnum: vec![0; 1024], script: vec![0; 65536] };
        for u in 0..0x10000u32 {
            if let Some(c) = char::from_u32(u) {
                if c.is_alphabetic() {
                    t.alpha[(u >> 6) as usize] |= 1 << (u & 63);
                }
                if c.is_alphanumeric() {
                    t.alnum[(u >> 6) as usize] |= 1 << (u & 63);
                }
                t.script[u as usize] = script_of_slow(c);
            }
        }
        t
    })
}

#[inline]
fn is_alpha(c: char) -> bool {
    let u = c as u32;
    if u < 0x80 {
        return c.is_ascii_alphabetic();
    }
    if u < 0x10000 {
        tabs().alpha[(u >> 6) as usize] >> (u & 63) & 1 == 1
    } else {
        c.is_alphabetic()
    }
}

#[inline]
fn is_alnum(c: char) -> bool {
    let u = c as u32;
    if u < 0x80 {
        return c.is_ascii_alphanumeric();
    }
    if u < 0x10000 {
        tabs().alnum[(u >> 6) as usize] >> (u & 63) & 1 == 1
    } else {
        c.is_alphanumeric()
    }
}

#[inline]
fn script_of(c: char) -> u8 {
    let u = c as u32;
    if u < 0x10000 {
        tabs().script[u as usize]
    } else {
        script_of_slow(c)
    }
}

fn script_of_slow(c: char) -> u8 {
    let u = c as u32;
    if !c.is_alphabetic() {
        return 0;
    }
    match u {
        0x0000..=0x024F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xFF21..=0xFF5A => 1,
        0x0370..=0x03FF | 0x1F00..=0x1FFF => 2,
        0x0400..=0x052F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => 3,
        0x0530..=0x058F => 4,
        0x0590..=0x05FF => 5,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => 6,
        0x0700..=0x074F => 7,
        0x0780..=0x07BF => 8,
        0x0900..=0x097F => 9,
        0x0980..=0x09FF => 10,
        0x0A00..=0x0A7F => 11,
        0x0A80..=0x0AFF => 12,
        0x0B00..=0x0B7F => 13,
        0x0B80..=0x0BFF => 14,
        0x0C00..=0x0C7F => 15,
        0x0C80..=0x0CFF => 16,
        0x0D00..=0x0D7F => 17,
        0x0D80..=0x0DFF => 18,
        0x0E00..=0x0E7F => 19,
        0x0E80..=0x0EFF => 20,
        0x0F00..=0x0FFF => 21,
        0x1000..=0x109F => 22,
        0x10A0..=0x10FF => 23,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => 24,
        0x1200..=0x139F | 0x2D80..=0x2DDF => 25,
        0x13A0..=0x13FF => 26,
        0x1400..=0x167F => 27,
        0x1780..=0x17FF => 28,
        0x1800..=0x18AF => 29,
        0x3040..=0x30FF | 0x31F0..=0x31FF => 30,
        0x2E80..=0x2FDF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => 31,
        _ => 32,
    }
}

/// FNV-1a: a fast hash for short keys (word tokens, block texts).
#[derive(Default)]
struct Fnv(u64);
impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut h = if self.0 == 0 { 0xcbf29ce484222325 } else { self.0 };
        for &x in bytes {
            h = (h ^ x as u64).wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = x;
    }
}
type FnvMap<V> = HashMap<u64, V, std::hash::BuildHasherDefault<Fnv>>;

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = Fnv::default();
    h.write(bytes);
    h.0
}

/// Word tokens of a text for the in-page vocabulary feature, as hashes: lowercased words, or single
/// characters of scripts written without spaces.
fn tokens(t: &str) -> Vec<u64> {
    let mut out = Vec::new();
    let mut h: u64 = 0xcbf29ce484222325;
    let mut in_word = false;
    let mut buf = [0u8; 4];
    for c in t.chars() {
        if is_alnum(c) {
            if matches!(script_of(c), 19 | 20 | 22 | 28 | 30 | 31) {
                if in_word {
                    out.push(h);
                    in_word = false;
                    h = 0xcbf29ce484222325;
                }
                out.push(fnv(c.encode_utf8(&mut buf).as_bytes()));
            } else {
                for l in c.to_lowercase() {
                    for &x in l.encode_utf8(&mut buf).as_bytes() {
                        h = (h ^ x as u64).wrapping_mul(0x100000001b3);
                    }
                }
                in_word = true;
            }
        } else if in_word {
            out.push(h);
            in_word = false;
            h = 0xcbf29ce484222325;
        }
    }
    if in_word {
        out.push(h);
    }
    out
}

/// Learned weight of a class or id token (src/model_data.rs), if the token is known.
fn token_weight(t: u32) -> Option<f32> {
    use crate::model_data::TOKW;
    TOKW.binary_search_by_key(&t, |x| x.0).ok().map(|k| TOKW[k].1)
}

/// Largest f32 that is <= t, so `f <= down(t)` equals `(f as f64) <= t` for every f32 f.
fn down(t: f64) -> f32 {
    let x = t as f32;
    if (x as f64) <= t || x.is_nan() {
        return x;
    }
    if x == 0.0 {
        return -f32::from_bits(1);
    }
    f32::from_bits(if x > 0.0 { x.to_bits() - 1 } else { x.to_bits() + 1 })
}

/// The block model's nodes in a compact form: (threshold, left, right, feature).
fn nodes() -> &'static [(f32, i32, i32, u8)] {
    static N: std::sync::OnceLock<Vec<(f32, i32, i32, u8)>> = std::sync::OnceLock::new();
    N.get_or_init(|| crate::model_data::NODES.iter().map(|&(a, t, l, r)| (down(t), l, r, a)).collect())
}

/// Probabilities from a tree model given as compact nodes, leaves and roots. It walks tree by tree over
/// all blocks, so each tree stays in cache.
fn tree_probs<const F: usize>(nodes: &[(f32, i32, i32, u8)], leaves: &[f64], roots: &[i32], fs: &[[f32; F]]) -> Vec<f32> {
    const LANES: usize = 8;
    let mut raw = vec![0f64; fs.len()];
    for &root in roots.iter() {
        for (fc, rc) in fs.chunks(LANES).zip(raw.chunks_mut(LANES)) {
            // walk up to 8 blocks through the same tree together, so their memory loads overlap
            let n = fc.len();
            let mut k = [root; LANES];
            let mut live = n;
            while live > 0 {
                live = 0;
                for i in 0..n {
                    let ki = k[i];
                    if ki >= 0 {
                        let (t, l, rt, a) = nodes[ki as usize];
                        let nk = if fc[i][a as usize] <= t { l } else { rt };
                        k[i] = nk;
                        live += (nk >= 0) as usize;
                    }
                }
            }
            for i in 0..n {
                rc[i] += leaves[!k[i] as usize];
            }
        }
    }
    raw.iter().map(|&x| (1.0 / (1.0 + (-x).exp())) as f32).collect()
}

/// Probabilities that blocks are main content, from the block model (src/model_data.rs).
pub fn block_probs(fs: &[[f32; NFEAT]]) -> Vec<f32> {
    tree_probs(nodes(), &crate::model_data::LEAVES, &crate::model_data::ROOTS, fs)
}

/// The second block model's nodes in the compact form.
fn nodes2() -> &'static [(f32, i32, i32, u8)] {
    static N: std::sync::OnceLock<Vec<(f32, i32, i32, u8)>> = std::sync::OnceLock::new();
    N.get_or_init(|| crate::model_data::NODES2.iter().map(|&(a, t, l, r)| (down(t), l, r, a)).collect())
}

/// Number of features of the second block model: the block features and the first model's decision.
pub const NFEAT2: usize = NFEAT + 1;

/// Probabilities from the second block model (src/model_data.rs).
pub fn block_probs2(fs: &[[f32; NFEAT2]]) -> Vec<f32> {
    tree_probs(nodes2(), &crate::model_data::LEAVES2, &crate::model_data::ROOTS2, fs)
}

/// Probability that one block is main content.
pub fn block_prob(f: &[f32; NFEAT]) -> f32 {
    block_probs(std::slice::from_ref(f))[0]
}

/// The block models review the rules' choice. First model: kept blocks it scores below 0.2 go, unless that would
/// empty the page; a page the rules leave empty gets the blocks it scores above 0.7. Blocks the rules drop
/// and the model scores above 0.9 are added, except what options and hard rules remove (table rows, comments
/// unless asked for, hidden, deferred and strong boilerplate) and short blocks. Each added text is kept once.
fn review(p: &mut Page, opt: &Options) {
    let good: Vec<bool> = p.blocks.iter().map(|b| b.class == Class::Good).collect();
    let empty = !good.iter().any(|&g| g);
    let cand: Vec<bool> = p.blocks.iter().zip(&good).map(|(b, &g)| {
        !g && b.row == 0 && !b.hidden && !b.deferred && !b.strong && !(b.comment && !opt.comments) && b.units >= 3.0 && has_letters(&b.text)
    }).collect();
    let want: Vec<bool> = good.iter().zip(&cand).map(|(&g, &c)| g || c || empty).collect();
    let fs = features_at(p, &want);
    let probs = block_probs(&fs.iter().map(|x| x.1).collect::<Vec<_>>());
    let mut pr = vec![0f32; good.len()];
    for ((i, _), q) in fs.iter().zip(probs) {
        pr[*i] = q;
    }
    let keep: Vec<bool> = good.iter().zip(&pr).map(|(&g, &q)| g && q > 0.2).collect();
    let mut keep = if keep.iter().any(|&k| k) {
        keep
    } else if good.iter().any(|&g| g) {
        good.clone()
    } else {
        let mut seen = HashSet::new();
        p.blocks.iter().zip(&pr).map(|(b, &q)| q > 0.7 && has_letters(&b.text) && seen.insert(b.text.clone())).collect()
    };
    let mut seen: HashSet<&str> = p.blocks.iter().zip(&keep).filter(|x| *x.1).map(|x| x.0.text.as_str()).collect();
    let mut add = vec![false; good.len()];
    for (i, b) in p.blocks.iter().enumerate() {
        if cand[i] && !keep[i] && pr[i] > 0.9 && seen.insert(b.text.as_str()) {
            add[i] = true;
        }
    }
    for (k, a) in keep.iter_mut().zip(add) {
        *k |= a;
    }
    // second model: the block features and the first decision. It keeps blocks the rules keep above 0.25 and
    // adds blocks the rules drop above 0.5, within the same hard limits (options, hidden, strong boilerplate).
    // Table rows stay only if the first decision kept them; the second model never adds a row.
    let want2: Vec<bool> = (0..good.len()).map(|i| good[i] || keep[i] || allowed_add(&p.blocks[i], opt)).collect();
    // a block's features depend only on the page and the block, not on which blocks are asked for: reuse the
    // first call's features and compute only the blocks it did not have
    let need: Vec<bool> = (0..good.len()).map(|i| want2[i] && !want[i]).collect();
    let extra = if need.iter().any(|&x| x) { features_at(p, &need) } else { Vec::new() };
    let mut fa: Vec<(usize, [f32; NFEAT])> = fs.iter().filter(|x| want2[x.0]).copied().chain(extra).collect();
    fa.sort_unstable_by_key(|x| x.0);
    let f2: Vec<[f32; NFEAT2]> = fa.iter().map(|(i, f)| {
        let mut g = [0f32; NFEAT2];
        g[..NFEAT].copy_from_slice(f);
        g[NFEAT] = keep[*i] as u8 as f32;
        g
    }).collect();
    let q2 = block_probs2(&f2);
    let mut p2 = vec![0f32; good.len()];
    for ((i, _), q) in fa.iter().zip(q2) {
        p2[*i] = q;
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut fin = vec![false; good.len()];
    for (i, b) in p.blocks.iter().enumerate() {
        let allowed = allowed_add(b, opt);
        let k = if b.table != 0 && !opt.tables { keep[i] } else if keep[i] && b.row > 0 { p2[i] > 0.25 } else if good[i] { b.row == 0 && p2[i] > 0.25 } else { allowed && p2[i] > 0.5 };
        fin[i] = k && seen.insert(b.text.as_str());
    }
    if !fin.iter().any(|&k| k) {
        // nothing passes: the first decision stands; if that is empty too, the best allowed block above 0.5
        if keep.iter().any(|&k| k) {
            fin = keep;
        } else if let Some(i) = (0..good.len()).filter(|&i| allowed_add(&p.blocks[i], opt) && p2[i] > 0.5).max_by(|&a, &b| p2[a].total_cmp(&p2[b])) {
            fin[i] = true;
        }
    }
    for (b, k) in p.blocks.iter_mut().zip(fin) {
        b.class = if k { Class::Good } else { Class::Bad };
    }
}

/// A block the rules dropped that the second block model may add: visible, not strong boilerplate, not a
/// comment unless comments are asked for, not a table row, not in a table when tables are off, with letters.
fn allowed_add(b: &Block, opt: &Options) -> bool {
    !b.hidden && !b.strong && !(b.comment && !opt.comments) && b.row == 0 && (opt.tables || b.table == 0) && has_letters(&b.text)
}

/// Number of block features for the learned block model.
pub const NFEAT: usize = 55;

/// Language-independent features of each block (for training and running a block model):
/// size, links, punctuation, elek's flags and classes, position, depth, the text share of the
/// block's ancestors, the neighbours and the page.
pub fn features(p: &Page) -> Vec<[f32; NFEAT]> {
    let all = vec![true; p.blocks.len()];
    features_at(p, &all).into_iter().map(|(_, f)| f).collect()
}

/// Features of the blocks marked in `want`, as (block index, features).
fn features_at(p: &Page, want: &[bool]) -> Vec<(usize, [f32; NFEAT])> {
    let n = p.blocks.len();
    let ne = p.parents.len();
    let cls = |c: Class| match c {
        Class::Bad => 0.0,
        Class::Short => 1.0,
        Class::Near => 2.0,
        Class::Good => 3.0,
    };
    let mut depth = vec![0f32; ne];
    for e in 1..ne {
        let q = p.parents[e] as usize;
        depth[e] = if q < e { depth[q] + 1.0 } else { 0.0 };
    }
    let mut all = vec![0f32; ne];
    let mut good = vec![0f32; ne];
    let mut cnt = vec![0f32; ne];
    for b in &p.blocks {
        let mut e = b.elem as usize;
        while e < ne {
            all[e] += b.chars as f32;
            cnt[e] += 1.0;
            if b.class == Class::Good {
                good[e] += b.chars as f32;
            }
            if e == 0 {
                break;
            }
            e = p.parents[e] as usize;
        }
    }
    let total: f32 = p.blocks.iter().map(|b| b.chars as f32).sum::<f32>().max(1.0);
    let total_good: f32 = p.blocks.iter().filter(|b| b.class == Class::Good).map(|b| b.chars as f32).sum();
    let has_main = p.blocks.iter().any(|b| b.main) as u8 as f32;
    let has_post = p.blocks.iter().any(|b| b.post) as u8 as f32;
    let max_units = p.blocks.iter().map(|b| b.units).fold(1.0f32, f32::max);
    let text_hash: Vec<u64> = p.blocks.iter().map(|b| fnv(b.text.as_bytes())).collect();
    let mut seen: FnvMap<f32> = FnvMap::default();
    for &h in &text_hash {
        *seen.entry(h).or_insert(0.0) += 1.0;
    }
    // the page's main script (by letters in all blocks) and the vocabulary of the text elek keeps
    let mut sc = [0f32; 33];
    for b in &p.blocks {
        for c in b.text.chars() {
            sc[script_of(c) as usize] += 1.0;
        }
    }
    sc[0] = 0.0;
    let main_script = (1..33).max_by(|&a, &b| sc[a].total_cmp(&sc[b])).unwrap_or(1) as u8;
    let toks: Vec<Vec<u64>> =
        p.blocks.iter().zip(want).map(|(b, &w)| if w || b.class == Class::Good { tokens(&b.text) } else { Vec::new() }).collect();
    let mut vocab: FnvMap<f32> = FnvMap::default();
    for (b, t) in p.blocks.iter().zip(&toks) {
        if b.class == Class::Good {
            for &w in t {
                *vocab.entry(w).or_insert(0.0) += 1.0;
            }
        }
    }
    let mut out = Vec::with_capacity(n);
    let mut before = 0f32;
    for (i, b) in p.blocks.iter().enumerate() {
        if !want[i] {
            before += b.chars as f32;
            continue;
        }
        let mut f = [0f32; NFEAT];
        let (mut punct, mut digit, mut letter, mut upper) = (0f32, 0f32, 0f32, 0f32);
        for c in b.text.chars() {
            if is_alpha(c) {
                letter += 1.0;
                if c.is_uppercase() {
                    upper += 1.0;
                }
            } else if c.is_numeric() {
                digit += 1.0;
            } else if matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '।' | '؟' | '۔' | '።' | '෴' | '။' | ',' | '،' | '、' | '，' | ';') {
                punct += 1.0;
            }
        }
        let ch = b.chars.max(1) as f32;
        f[0] = match b.kind {
            Kind::Para => 0.0,
            Kind::Heading(l) => l as f32,
            Kind::Item(..) => 7.0,
            Kind::Pre => 8.0,
            Kind::Term => 9.0,
        };
        f[1] = b.quote as f32;
        f[2] = b.th as u8 as f32;
        f[3] = (b.chars as f32 + 1.0).ln();
        f[4] = b.link_chars as f32 / ch;
        f[5] = b.units;
        f[6] = b.boiler as u8 as f32;
        f[7] = b.main as u8 as f32;
        f[8] = b.heading as u8 as f32;
        f[9] = b.pre as u8 as f32;
        f[10] = b.hidden as u8 as f32;
        f[11] = b.strong as u8 as f32;
        f[12] = b.deferred as u8 as f32;
        f[13] = (b.row > 0) as u8 as f32;
        f[14] = b.cells as u8 as f32;
        f[15] = b.comment as u8 as f32;
        f[16] = b.post as u8 as f32;
        f[17] = b.citem as u8 as f32;
        f[18] = cls(b.base);
        f[19] = cls(b.class);
        f[20] = b.boil_anc.len() as f32;
        let e = (b.elem as usize).min(ne.saturating_sub(1));
        f[21] = depth.get(e).copied().unwrap_or(0.0);
        f[22] = i as f32 / n.max(1) as f32;
        f[23] = before / total;
        before += b.chars as f32;
        f[24] = punct / b.units.max(1.0);
        f[25] = digit / ch;
        f[26] = letter / ch;
        f[27] = upper / letter.max(1.0);
        // ancestors 1, 2 and 4 levels up: share of the page's text, share of it that elek keeps, blocks under it
        let mut a = e;
        let mut k = 28;
        for up in [1, 1, 2] {
            for _ in 0..up {
                if a > 0 && a < ne {
                    a = p.parents[a] as usize;
                }
            }
            let aa = a.min(ne.saturating_sub(1));
            let t = all.get(aa).copied().unwrap_or(0.0);
            f[k] = t / total;
            f[k + 1] = good.get(aa).copied().unwrap_or(0.0) / t.max(1.0);
            f[k + 2] = (cnt.get(aa).copied().unwrap_or(0.0) + 1.0).ln();
            k += 3;
        }
        for (j, d) in [(37usize, -1i64), (40, 1)] {
            let q = i as i64 + d;
            if q >= 0 && (q as usize) < n {
                let o = &p.blocks[q as usize];
                f[j] = o.units;
                f[j + 1] = o.link_chars as f32 / o.chars.max(1) as f32;
                f[j + 2] = cls(o.class);
            } else {
                f[j + 2] = -1.0;
            }
        }
        f[43] = (seen[&text_hash[i]] > 1.0) as u8 as f32;
        f[44] = has_main;
        f[45] = has_post;
        f[46] = total_good / total;
        f[47] = b.units / max_units;
        let (mut same, mut lett) = (0f32, 0f32);
        for c in b.text.chars() {
            let k = script_of(c);
            if k > 0 {
                lett += 1.0;
                same += (k == main_script) as u8 as f32;
            }
        }
        f[48] = if lett > 0.0 { same / lett } else { -1.0 };
        // share of the block's words found in the text elek keeps elsewhere on the page
        let t = &toks[i];
        let mut own: FnvMap<f32> = FnvMap::default();
        if b.class == Class::Good {
            for &w in t {
                *own.entry(w).or_insert(0.0) += 1.0;
            }
        }
        let hit = t.iter().filter(|&&w| vocab.get(&w).copied().unwrap_or(0.0) - own.get(&w).copied().unwrap_or(0.0) > 0.0);
        f[49] = if t.is_empty() { -1.0 } else { hit.count() as f32 / t.len() as f32 };
        // learned class and id token weights (log-odds of boilerplate) of the element and its ancestors
        let (mut tmin, mut tmax, mut tsum, mut tnear, mut tn) = (0f32, 0f32, 0f32, 0f32, 0f32);
        let mut near_done = false;
        for lv in block_tokens(p, b) {
            let mut lsum = 0f32;
            let mut lhit = false;
            for t in lv {
                if let Some(w) = token_weight(t) {
                    if tn == 0.0 {
                        tmin = w;
                        tmax = w;
                    } else {
                        tmin = tmin.min(w);
                        tmax = tmax.max(w);
                    }
                    tsum += w;
                    tn += 1.0;
                    lsum += w;
                    lhit = true;
                }
            }
            if lhit && !near_done {
                tnear = lsum;
                near_done = true;
            }
        }
        f[50] = tmin;
        f[51] = tmax;
        f[52] = tsum;
        f[53] = tnear;
        f[54] = tn;
        out.push((i, f));
    }
    out
}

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
            drop_dangling_headings(&mut p.blocks);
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
    fn block_model() {
        // thresholds rounded down to f32 give the same decisions as the f64 ones
        for t in [0.1f64, -0.1, 1e-35, 0.0, 3.5, 0.046750603243708] {
            let d = down(t);
            assert!((d as f64) <= t && (f32::from_bits(d.to_bits().wrapping_add(if d >= 0.0 { 1 } else { u32::MAX })) as f64 > t || d == 0.0));
        }
        let html = r#"<body><nav><a href="/">Home</a> <a href="/b">Blog</a></nav><article><h1>A trip to the mountains</h1>
            <p>We left early in the morning and reached the first hut before noon, tired but happy with the weather.</p>
            <p>The second day was harder, with snow on the pass and a long way down to the valley on the other side.</p></article>
            <footer>Copyright 2026 Example. All rights reserved.</footer></body>"#;
        let on = ex(html);
        let off = page(html, &Options { model: false, ..Default::default() }).text();
        for t in [&on, &off] {
            assert!(t.contains("first hut") && t.contains("snow on the pass"), "{t}");
            assert!(!t.contains("Copyright"), "{t}");
        }
        let p = page(html, &Options { keep_tree: true, model: false, ..Default::default() });
        let fs = features(&p);
        assert_eq!(fs.len(), p.blocks.len());
        let pr = block_probs(&fs);
        for (b, q) in p.blocks.iter().zip(&pr) {
            assert!((0.0..=1.0).contains(q));
            assert!((block_prob(&fs[p.blocks.iter().position(|x| std::ptr::eq(x, b)).unwrap()]) - q).abs() < 1e-6);
            if b.text.contains("first hut") {
                assert!(*q > 0.5, "{q}");
            }
        }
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
    fn cookie_dialog_and_dangling_headings_dropped() {
        let html = r#"<body><div id="consent-manager" class="d-none"><div id="consent-banner"><p>By clicking accept all you allow the use of the following services on our website, and you can change this at any time later in the settings of the shop.</p></div></div>
            <article><h1>Pool heat pump control unit</h1><p>The control unit replaces the old display of the heat pump and works with the app on the phone, also over the home network.</p>
            <h4>Explore more</h4><h2>You may also like</h2></article></body>"#;
        let t = ex(html);
        assert!(t.contains("control unit replaces") && t.contains("Pool heat pump"), "{t}");
        assert!(!t.contains("clicking accept") && !t.contains("Explore more") && !t.contains("You may also like"), "{t}");
    }

    #[test]
    fn data_table_keeps_number_rows_calendar_dropped() {
        let mut html = String::from("<body><main><p>Monthly rainfall in the city, measured at the airport station since the year two thousand.</p><table><tr><th>Month</th><th>Rain</th><th>Days</th></tr>");
        html += "<tr><td>January</td><td>48</td><td>9</td></tr><tr><td>February</td><td>41</td><td>8</td></tr><tr><td>2024</td><td>612</td><td>101</td></tr></table>";
        html += "<table><tr><td>mo</td><td>tu</td><td>we</td><td>th</td><td>fr</td><td>sa</td><td>su</td></tr><tr><td>1</td><td>2</td><td>3</td><td>4</td><td>5</td><td>6</td><td>7</td></tr><tr><td>8</td><td>9</td><td>10</td><td>11</td><td>12</td><td>13</td><td>14</td></tr></table></main></body>";
        let t = ex(&html);
        assert!(t.contains("January | 48 | 9") && t.contains("2024 | 612 | 101"), "{t}");
        assert!(!t.contains("mo | tu"), "{t}");
    }

    #[test]
    fn markdown_structure() {
        let html = r#"<body><nav><a href="/">Home</a> <a href="/b">Blog</a></nav><article><h2>Setup steps</h2>
            <p>Install the package with the command below and then restart the shell before you go on with the next step.</p>
            <pre><code>pip install elek
if x:
    print(x)</code></pre>
            <p>The options are shown in the table, and each one can be changed later in the file called <code>config.toml</code>.</p>
            <ol><li>Open the settings file in your editor</li><li>Change the number of threads to eight</li></ol>
            <table><tr><th>Option</th><th>Default</th></tr><tr><td>threads</td><td>4</td></tr><tr><td>site repeats</td><td>3</td></tr><tr><td>tables</td><td>yes</td></tr></table>
            <p>The area of a circle is <math><semantics><mi>A</mi><annotation encoding="application/x-tex">A = \pi r^2</annotation></semantics></math> for radius r.</p>
            </article><footer><a href="/terms">Terms</a></footer></body>"#;
        let mut o = Options::default();
        o.markdown = true;
        let t = page(html, &o).render(true);
        assert!(t.contains("## Setup steps"), "{t}");
        assert!(t.contains("```\npip install elek\nif x:\n    print(x)\n```"), "{t}");
        assert!(t.contains("`config.toml`"), "{t}");
        assert!(t.contains("1. Open the settings file") && t.contains("2. Change the number"), "{t}");
        assert!(t.contains("| Option | Default |\n| --- | --- |\n| threads | 4 |"), "{t}");
        assert!(t.contains("$A = \\pi r^2$"), "{t}");
        assert!(!t.contains("Terms") && !t.contains("Blog"), "{t}");
    }

    #[test]
    fn math_in_one_notation() {
        let html = r#"<body><article>
            <p>The roots of the equation are <math><mi>x</mi><mo>=</mo><mfrac><mrow><mo>−</mo><mi>b</mi><mo>±</mo><msqrt><msup><mi>b</mi><mn>2</mn></msup><mo>−</mo><mn>4</mn><mi>a</mi><mi>c</mi></msqrt></mrow><mrow><mn>2</mn><mi>a</mi></mrow></mfrac></math> for every quadratic.</p>
            <p>Wikipedia shows the energy as <span class="mwe-math-element"><span class="mwe-math-mathml-inline" style="display: none;"><math><semantics><mi>E</mi><annotation encoding="application/x-tex">{\displaystyle E=mc^{2}}</annotation></semantics></math></span><img class="mwe-math-fallback-image-inline" src="/media/math/render/svg/abc" alt="{\displaystyle E=mc^{2}}"></span> in this article.</p>
            <p>A sum of angles is <math><munderover><mo>∑</mo><mrow><mi>i</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi></munderover><msub><mi>θ</mi><mi>i</mi></msub></math> in the plane, as the book says.</p>
            <p>The script form <span class="MathJax" id="MathJax-Element-1-Frame">y = x²</span><script type="math/tex">y = x^2</script> is shown once, and inline \(a+b\) and display \[c+d\] keep their math.</p>
            <p>An image formula <img src="https://s0.wp.com/latex.php?latex=a%5E2&bg=fff" alt="a^2+b^2=c^2" class="latex"> from a blog with many posts.</p>
            </article></body>"#;
        let t = ex(html);
        assert!(t.contains("$x=\\frac{-b\\pm\\sqrt{b^2-4ac}}{2a}$"), "{t}");
        assert!(t.contains("energy as $E=mc^{2}$ in this article") && t.matches("mc^{2}").count() == 1, "{t}");
        assert!(t.contains("$\\sum_{i=1}^n\\theta_i$"), "{t}");
        assert!(t.contains("$y = x^2$") && !t.contains("x²"), "{t}");
        assert!(t.contains("inline $a+b$ and display $$c+d$$"), "{t}");
        assert!(t.contains("$a^2+b^2=c^2$"), "{t}");
    }

    #[test]
    fn modal_class_on_layout_keeps_page() {
        let html = r#"<body><div class="page modal-wrapper"><nav><a href="/">Home</a></nav>
            <p>The museum opens at nine in the morning and closes at six, every day of the week except Mondays.</p>
            <p>Tickets cost twelve euros for adults, and children under twelve years of age get in for free.</p>
            <div class="cookie-banner">We use cookies to improve your experience on this site, see our policy.</div></div></body>"#;
        let t = ex(html);
        assert!(t.contains("nine in the morning") && t.contains("twelve euros"), "{t}");
        assert!(!t.contains("cookies"), "{t}");
    }

    #[test]
    fn zero_font_size_is_hidden() {
        let html = r#"<body><article>
            <p>The museum opens at nine in the morning and closes at six, every day of the week except Mondays.</p>
            <p>Tickets cost twelve euros for adults, and children under twelve years of age get in for free.</p>
            <div style="font-size:0"><span style="font-size: 15px">Guided tours start every hour from the main hall, and they last about forty minutes.</span></div>
            </article><table><tr><td><span style="font-size:0px; line-height:0px;">seer . oracle . medium . healer . psychic . horoscope . tarot . fortune teller . palm reading</span></td></tr></table></body>"#;
        let t = ex(html);
        assert!(t.contains("nine in the morning") && t.contains("Guided tours"), "{t}");
        assert!(!t.contains("oracle"), "{t}");
    }

    #[test]
    fn ruby_media_citations_icons_ads() {
        let html = r##"<body><article>
            <p>The word <ruby>漢字<rp>(</rp><rt>かんじ</rt><rp>)</rp></ruby> means Chinese characters, and it is written with two of them.</p>
            <p>The gene TEL1<sup class="reference"><a href="#cite_note-1">[1]</a></sup> is studied in yeast<sup><a href="#n2">2, 3</a></sup> and in x<sup>2</sup> mice.</p>
            <video src="a.mp4">Your browser does not support the video element at all.</video>
            <h2>Install<a class="headerlink" href="#install">¶</a></h2>
            <p><span class="icon"></span>Call us any day of the week, the shop is open from nine to five o'clock.</p>
            <p>Zero​width spaces are removed from this sentence about the opening hours of the shop.</p>
            </article><div data-ad-slot="123"><p>Buy the best cheap watches online today with free shipping to every country in the world.</p></div></body>"##;
        let t = ex(html);
        assert!(t.contains("The word 漢字 means") && !t.contains("かんじ"), "{t}");
        assert!(t.contains("TEL1 is studied in yeast and in x2 mice"), "{t}");
        assert!(!t.contains("browser does not support") && !t.contains('\u{B6}') && !t.contains('\u{E80D}'), "{t}");
        assert!(t.contains("Zerowidth") && !t.contains("watches"), "{t}");
    }

    #[test]
    fn json_ld_article_body() {
        let html = r##"<html><head><script type="application/ld+json">{"@context":"https://schema.org","@type":"NewsArticle",
            "headline":"Rain","articleBody":"<p>Heavy rain fell over the city on Monday &amp; Tuesday, and several streets near the river were closed for hours.</p><p>The weather service expects more rain later this week, with strong winds along the coast and cooler nights in the hills.</p><p>Schools stayed open, but buses ran late in the morning, and the city asked people to avoid the old bridge until Wednesday evening at least.</p><p>Shops in the old town opened later than usual, and the river level is checked every hour by the fire service.</p><p>Farmers in the valley said the rain came at a good time for the fields after a long and dry summer.</p>"}</script></head>
            <body><div id="app"><p>Loading the article for you, please wait.</p></div></body></html>"##;
        let t = ex(html);
        assert!(t.starts_with("Heavy rain fell over the city on Monday & Tuesday"), "{t}");
        assert!(t.contains("\nThe weather service") && !t.contains("Loading"), "{t}");
    }

    #[test]
    fn schema_posts_and_comments() {
        // vBulletin: replies are schema Comment items beside the first post and carry "comment" classes
        let html = r##"<body><ul class="thread">
            <li class="b-post js-comment-entry" itemscope itemtype="https://schema.org/DiscussionForumPosting"><a href="/p1">#1</a>
            <div itemprop="text">I bought new speakers for the living room last week and the sound is much better than before.</div></li>
            <li class="b-post js-comment-entry" itemscope itemtype="https://schema.org/Comment"><a href="/p2">#2</a>
            <div itemprop="text">Which amplifier do you use with them? Mine sounds thin at low volume in a small room.</div></li>
            <li class="b-post js-comment-entry" itemscope itemtype="https://schema.org/Comment"><a href="/p3">#3</a>
            <div itemprop="text">Place them a little away from the wall and the bass gets much fuller, at least in my flat.</div></li>
            </ul></body>"##;
        let t = ex(html);
        assert!(t.contains("Which amplifier") && t.contains("away from the wall"), "{t}");
        assert!(!t.contains("#2"), "{t}");
        // StackExchange: comments inside an answer stay comments
        let html = r##"<body><div itemscope itemtype="https://schema.org/Question"><div itemprop="text"><p>Is this sentence correct, or should the verb come before the subject in a question like this one here?</p></div>
            <div class="comments"><ul><li itemscope itemtype="https://schema.org/Comment"><span itemprop="text">I do not see a problem with the sentence at all, it reads fine to me.</span></li></ul></div></div>
            <div itemscope itemtype="https://schema.org/Answer"><div itemprop="text"><p>The sentence is correct as it is. In a statement the subject comes first, and the verb follows it directly.</p>
            <p>In a question the order changes, so you would write the verb first and then the subject of the sentence.</p>
            <p>Both orders are common in older texts and in poems, where the writer moves words for the sound of the line.</p></div></div></body>"##;
        let t = ex(html);
        assert!(t.contains("Is this sentence correct") && t.contains("The sentence is correct"), "{t}");
        assert!(!t.contains("I do not see a problem"), "{t}");
    }

    #[test]
    fn markdown_quotes_terms_code_language_emphasis() {
        let html = r#"<body><article>
            <p>I tried the fix from the first answer and it works on my machine, <strong>but not</strong> on the <em>server</em> yet.</p>
            <blockquote><p>Restart the service after you change the configuration file, then check the log again.</p></blockquote>
            <p>That was the missing step, thanks a lot for the detailed help with this problem today.</p>
            <pre class="language-python"><code>def main():
    print("hi")</code></pre>
            <dl><dt>Threads</dt><dd>The number of worker threads used for extraction, four by default on small machines.</dd></dl>
            <p>An empty <b> </b> span and <b>bold<p>across a block</p></b> leave no stray markers in the text here.</p>
            </article></body>"#;
        let mut o = Options::default();
        o.markdown = true;
        let t = page(html, &o).render(true);
        assert!(t.contains("works on my machine, **but not** on the *server* yet."), "{t}");
        assert!(t.contains("> Restart the service"), "{t}");
        assert!(t.contains("```python\ndef main():\n    print(\"hi\")\n```"), "{t}");
        assert!(t.contains("**Threads**\n\nThe number of worker threads"), "{t}");
        assert!(t.contains("An empty span and **bold**"), "{t}");
        assert!(!t.contains("** **") && !t.contains("****"), "{t}");
    }

    #[test]
    fn builder_classes_not_boilerplate() {
        let html = r#"<body class="page-template-elementor_header_footer"><div class="elementor-widget elementor-widget-text-editor"><div class="elementor-widget-container">
            <p>The trail is five miles long and suits riders who already know how to handle roots and tight corners.</p></div></div>
            <div class="sidebar-widget"><a href="/x">Recent posts</a> about the club and its trails</div></body>"#;
        let t = ex(html);
        assert!(t.contains("five miles"), "{t}");
        assert!(!t.contains("Recent posts"));
    }

    #[test]
    fn comments_dropped_when_page_has_main_text() {
        let html = r#"<body><article><p>The city council approved the new budget on Tuesday after a long debate about schools and roads in the north.</p>
            <p>The plan adds money for two new bridges and for repairs to older buildings in the centre of the town.</p>
            <p>Work on the first bridge will start in spring and should end before the winter of the following year.</p></article>
            <div id="comments"><p>I think this budget is a mistake and the council should have asked the people of the town first about it.</p></div></body>"#;
        let t = ex(html);
        assert!(t.contains("bridges") && !t.contains("mistake"), "{t}");
        let mut o = Options::default();
        o.comments = true;
        assert!(page(html, &o).text().contains("mistake"));
    }

    #[test]
    fn noscript_used_only_when_nothing_else() {
        let html = r#"<body><div id="splash">Loading</div><noscript><div role="main"><h1>Multiple agents crashing</h1><p>Since the last update all of our agents crash a few minutes after start, and the logs show nothing useful.</p></div></noscript></body>"#;
        let t = ex(html);
        assert!(t.contains("agents crash") && !t.contains("<"), "{t}");
        let html2 = r#"<body><p>The library opens at nine every morning and closes at six, except on public holidays and Sundays.</p><noscript>Please enable JavaScript to use this site properly.</noscript></body>"#;
        assert!(!ex(html2).contains("JavaScript"));
    }

    #[test]
    fn hidden_text_used_only_when_nothing_else() {
        let html = r#"<body><p>Loading page, please wait.</p><div style="display:none"><p>The festival opens on Friday with music from twelve countries, and the city has prepared three new stages for it.</p></div></body>"#;
        assert!(ex(html).contains("festival"));
    }

    #[test]
    fn collapsed_panels_are_visible() {
        let html = r#"<body><article><h1>Garden shears GL-16</h1><p>Strong shears for hedges and small branches, with long handles made of steel and a soft grip for both hands.</p>
            <div role="tabpanel" hidden><p>Care: wipe the blades after use, oil the joint once a month and keep the shears in a dry place in winter.</p></div>
            <div class="accordion-body collapse"><p>Delivery takes three to five working days, and the shears can be collected from the shop in the city centre.</p></div>
            <div style="display:none"><p>Secret coupon text that the page never shows to anyone who visits it.</p></div></article></body>"#;
        let t = ex(html);
        assert!(t.contains("wipe the blades") && t.contains("Delivery takes"), "{t}");
        assert!(!t.contains("Secret coupon"), "{t}");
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
