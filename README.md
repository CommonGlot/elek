# elek

Main-text extraction from web pages, for every language.

- *elek* means "sieve" in Turkish, Persian and Hungarian.
- It keeps everything of value on a page: paragraphs, headings, lists, tables, code, math and numbers.
- It drops menus, footers, cookie dialogs, ads, share buttons, related-post lists and comments.
- It is built for web-scale corpora in many languages: Common Crawl WARC files in, clean text out.
- Status: early development, no release yet.

## Output

- Plain text (default): one block per line.
- Markdown (`markdown=True`): headings as `#`, lists as `-` / `1.` with nesting, tables as `| a | b |`,
  code blocks in fences with their indentation and language, inline code in backticks, `**bold**`, `*italic*`,
  quotes as `>`, definition terms in bold.
- Math becomes TeX in both modes (`$...$`, `$$...$$`), from:
  - MathML: its TeX annotation or `alttext`, else converted from presentation MathML;
  - MathJax and KaTeX sources (`<script type="math/tex">`, `\(...\)`, `\[...\]`);
  - formula images whose alt text is TeX (Wikipedia, WordPress LaTeX, CodeCogs).

## Design

- Parsing: [Lexbor](https://github.com/lexbor/lexbor), a fast HTML5 parser in C, through a small shim.
- Core: Rust, multi-threaded. Python bindings through [PyO3](https://pyo3.rs).
- Rules without stopword lists: link density, text length, sentence ends, tag, class, id and role hints.
  The same rules apply to every language.
- Length is counted per character for scripts written without spaces (Chinese, Japanese, Thai, Khmer and others).
- Content root: the deepest element that holds most of the good text. Short lines inside it are kept
  (list items, captions, table cells); short lines outside it are dropped.
- Class names: cookie, consent, newsletter, popup, advert, sponsor and paywall blocks are always dropped.
  Share, login and search boxes, bylines, "you may also like" lists and similar chrome names are dropped.
  Page-builder names (`elementor-widget`) and wrapper names do not count as boilerplate; blog post containers
  (`hentry`, `entry-content`) count as content.
- Hidden text (`hidden`, `d-none`, `sr-only`, `font-size:0` and similar) is dropped. `noscript` text is used only
  when the page is otherwise empty.
- Not text: ruby annotations (`rt`, `rp`), audio and video fallback text, citation marks (`<sup><a>[1]</a></sup>`),
  icon-font glyphs, zero-width spaces, ad slots (`data-ad`).
- JSON-LD: the `articleBody` or the forum and Q&A posts of a page are used when the page shows little of that text.
- Listing pages (job boards, catalogues, search results) keep their repeated items.
- Data tables keep all rows, numbers included. Calendars and layout tables do not count as data.
- Code blocks are kept when they are not link lists.
- Comments are dropped when the page has its own text (`comments=True` keeps them).
- Forum and Q&A posts marked with schema.org (`DiscussionForumPosting`, `Question`, `Answer`, `Review`) are content.
  Comments inside them stay comments. Replies marked `Comment` next to such a post count as posts (vBulletin).
- Headings left without text below them are dropped.
- A learned block model reviews the rules' choice. It is a gradient-boosted tree model (400 trees) over 50
  language-independent block features: length, link density, tags and flags, position, ancestors, neighbours,
  the share of letters in the page's main script and word overlap with the rest of the kept text.
  - Labels: blocks kept by at least 3 of 4 other extractors on Common Crawl pages in all languages
    (every page of the languages outside the top 30, up to 400 pages of each top-30 language), plus WCXB dev gold.
  - Kept blocks it scores below 0.2 are dropped, unless the page would come out empty. A page the rules leave
    empty gets the blocks it scores above 0.7.
  - The trees are compiled into the Rust core (`src/model_data.rs`); training scripts are in `bench/ml`.
  - `model=False` (`--no-model`) keeps the rules' choice.
- Site repeats: in a batch, short blocks found on many pages of the same host are dropped.
- Fallbacks for pages that would come out empty: short blocks, then hidden text (pages filled by scripts),
  then long link blocks (index pages of blogs and news sites).
- WARC reading and charset detection are built in. A page that is valid UTF-8 is read as UTF-8, whatever charset
  it declares.

## Install

From source (needs Rust, CMake and a C compiler):

```
git clone --recursive https://github.com/CommonGlot/elek
cd elek
pip install .
```

## Use

```python
import elek

text = elek.extract(html)                 # str, or bytes in any encoding
text = elek.extract(html, markdown=True)  # headings, lists, tables, code, math
texts = elek.extract_batch(pages, urls=urls, threads=16, site_repeats=3, markdown=True)
for record_id, url, title, text in elek.extract_warc("file.warc.gz", threads=16, markdown=True):
    ...
```

- Options: `markdown`, `listings`, `tables`, `comments`, `model`.

Command line (JSON lines out):

```
elek --threads 16 --site-repeats 3 --markdown [--no-listings] [--no-tables] [--comments] [--no-model] file.warc.gz > out.jsonl
```

## Benchmarks

Versions: elek 0.1.0, rs-trafilatura 0.1.1, the Atlantic-CC extractor (resiliparse-rs fork, tag `atlantic-cc-v1.0`,
`main_content=True, preserve_formatting="markdown"`), Resiliparse 0.15.2 (`main_content=True`), Trafilatura 2.0.0.
Time is CPU per page on one core.

[WCXB](https://huggingface.co/datasets/murrough-foley/web-content-extraction-benchmark), word F1 with the benchmark's
own `evaluate.py` (`bench/wcxb.py`), default settings of each tool:

| | test F1 | dev F1 | ms/page |
|---|---|---|---|
| elek | 0.885 | 0.852 | 5–7 |
| rs-trafilatura | 0.884 | 0.844 | 36–82 |
| Atlantic-CC extractor | 0.821 | 0.804 | 9–12 |
| Trafilatura | 0.819 | 0.776 | 102–125 |
| Resiliparse | 0.791 | 0.771 | 7–8 |

- By page type (test): rs-trafilatura is ahead on collection (0.775 vs 0.613) and documentation pages (0.973 vs 0.933).
  elek is ahead on forum (0.902 vs 0.787), service, product and listing pages.
- Boilerplate snippets left in the output (test): elek 0.065, rs-trafilatura 0.099, Atlantic-CC 0.162.
- rs-trafilatura is by the author of WCXB.

Common Crawl (`bench/cc_compare.py`): 4 WARC files of CC-MAIN-2026-51, 92,406 HTML pages with a page language.
The page language is GlotLID v4's best natural-language label on the text of all methods.
Shares of extracted characters: "repeated" = lines found on 3+ pages, "short" = lines under 5 words without a
sentence end (menus, link lists), "off-lang" = lines of 20+ letters that GlotLID v4 labels with another natural
language than the page's (code, tables and numbers are kept and not counted).

| | empty % | chars/page | repeated % | short % | off-lang % | ms/page |
|---|---|---|---|---|---|---|
| elek | 1.6 | 2720 | 1.7 | 6.3 | 4.4 | 6.0 |
| rs-trafilatura | 0.0 | 2847 | 2.8 | 10.5 | 3.9 | 62 |
| Atlantic-CC extractor | 3.0 | 3721 | 3.7 | 11.0 | 6.6 | 6.3 |
| Trafilatura, FineWeb-2 settings (`favor_precision=True`) | 9.3 | 2549 | 2.3 | 5.4 | 4.2 | 138 |
| Resiliparse | 3.8 | 3339 | 3.7 | 11.6 | 5.6 | 6.1 |

- Pages in languages outside the top 30 (3,043 pages): elek 3.0% empty, 5.5% short, 11.4% off-lang;
  rs-trafilatura 0.1%, 10.4%, 12.8%; Atlantic-CC 3.9%, 10.6%, 14.5%; Trafilatura 11.8%, 6.0%, 10.7%.
- rs-trafilatura never returns an empty page. Most of elek's empty pages have only menus and footers.
- Without the block model (`model=False`), elek has 5.7% empty pages and 2981 chars/page.
  The model costs about 0.6 ms/page (1.8 vs 2.4 ms/page on one core, same machine and pages).
- Forum pages (415 pages; posts found by the markup of XenForo, vBulletin, phpBB, Invision, SMF, MyBB, Discuz,
  Discourse or schema.org): share of post sentences kept: elek 0.88, Atlantic-CC 0.86, rs-trafilatura 0.69.

## Credits

- elek draws on ideas from [Trafilatura](https://github.com/adbar/trafilatura),
  [rs-trafilatura](https://github.com/Murrough-Foley/rs-trafilatura) (content scoring, repeated items, class-name rules),
  the [Atlantic-CC extractor](https://github.com/marin-community/atlantic-cc-resiliparse) (chrome class names, Markdown details),
  [Resiliparse](https://github.com/chatnoir-eu/chatnoir-resiliparse), [jusText](https://github.com/miso-belica/jusText)
  and [Readability](https://github.com/mozilla/readability).
- Lexbor is included in `vendor/lexbor` (Apache-2.0).

## License

- Apache-2.0. See `LICENSE` and `NOTICE`.

## Contributing

- Issues and pull requests are welcome.
