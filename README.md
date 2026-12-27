# elek

Main-text extraction from web pages, for every language.

- *elek* means "sieve" in Turkish, Persian and Hungarian.
- It keeps the text of a page and drops menus, footers, cookie notes and link lists.
- It is built for web-scale corpora in many languages: Common Crawl WARC files in, clean text out.
- Status: early development, no release yet.

## Design

- Parsing: [Lexbor](https://github.com/lexbor/lexbor), a fast HTML5 parser in C, through a small shim.
- Core: Rust, multi-threaded. Python bindings through [PyO3](https://pyo3.rs).
- Rules without stopword lists: link density, text length, sentence ends, tag, class, id and role hints.
  The same rules apply to every language.
- Length is counted per character for scripts written without spaces (Chinese, Japanese, Thai, Khmer and others).
- Context: short lines between good paragraphs are kept, as are headings before good text.
- Listing pages (job boards, catalogues) keep their list; data tables become one line per row (`a | b | c`).
  Both can be turned off (`listings=False`, `tables=False`).
- Site repeats: in a batch, short blocks found on many pages of the same host are dropped.
- Fallbacks for pages that would come out empty: short blocks, then hidden text (pages filled by scripts),
  then long link blocks (index pages of blogs and news sites).
- WARC reading and charset detection are built in.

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

text = elek.extract(html)  # str, or bytes in any encoding
text = elek.extract(html, listings=False, tables=False)  # leaner text for corpora
texts = elek.extract_batch(pages, urls=urls, threads=16, site_repeats=3)
for record_id, url, title, text in elek.extract_warc("file.warc.gz", threads=16):
    ...
```

Command line (JSON lines out):

```
elek --threads 16 --site-repeats 3 [--no-listings] [--no-tables] file.warc.gz > out.jsonl
```

## Benchmarks

Versions: elek 0.1.0, Resiliparse 0.15.2 (`main_content=True`), Trafilatura 2.0.0.
Time is CPU per page on one core.

[WCXB](https://huggingface.co/datasets/murrough-foley/web-content-extraction-benchmark), word F1 with the benchmark's
own `evaluate.py` (`bench/wcxb.py`), default settings of each tool:

| | test F1 | dev F1 | ms/page |
|---|---|---|---|
| elek | 0.847 | 0.806 | 3–4 |
| Trafilatura | 0.819 | 0.776 | 102–125 |
| Resiliparse | 0.791 | 0.771 | 7–8 |

- elek is ahead on forum, listing, collection, product and service pages, and behind on articles and documentation.

Common Crawl (`bench/cc_compare.py`): 4 WARC files of CC-MAIN-2026-51, 90,463 HTML pages.
Shares of extracted characters: "short" = lines under 5 words without a sentence end (menus, link lists),
"off-lang" = lines of 20+ letters that GlotLID v4 does not label with the page's language (code, tables and other
`zxx` lines included). The page language is GlotLID's best natural-language label on the text of all methods.

| | empty % | chars/page | short % | off-lang % |
|---|---|---|---|---|
| elek | 4.2 | 2961 | 5.2 | 8.4 |
| elek, `listings=False, tables=False` | 4.4 | 2678 | 3.2 | 7.2 |
| Resiliparse | 2.4 | 3360 | 11.6 | 8.1 |
| Trafilatura, FineWeb-2 settings (`favor_precision=True`) | 7.6 | 2556 | 5.4 | 9.3 |

- For text corpora, `listings=False, tables=False` gives the cleanest text.
- Pages in languages outside the top 30 (lean settings): 6.3% empty, 3.5% short, 14.3% off-lang;
  Trafilatura 9.4%, 5.6%, 13.9%.
- Batch speed: about 3,000 pages per second with 90 threads on a 48-core machine.

## Credits

- elek draws on ideas from [Trafilatura](https://github.com/adbar/trafilatura),
  [rs-trafilatura](https://github.com/Murrough-Foley/rs-trafilatura), [Resiliparse](https://github.com/chatnoir-eu/chatnoir-resiliparse),
  [jusText](https://github.com/miso-belica/jusText) and [Readability](https://github.com/mozilla/readability).
- Lexbor is included in `vendor/lexbor` (Apache-2.0).

## License

- Apache-2.0. See `LICENSE` and `NOTICE`.

## Contributing

- Issues and pull requests are welcome.
