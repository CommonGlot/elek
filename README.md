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
texts = elek.extract_batch(pages, urls=urls, threads=16, site_repeats=3)
for record_id, url, title, text in elek.extract_warc("file.warc.gz", threads=16):
    ...
```

Command line (JSON lines out):

```
elek --threads 16 --site-repeats 3 file.warc.gz > out.jsonl
```

## Benchmarks

Versions: elek 0.1.0, Resiliparse 0.15.2 (`main_content=True`), Trafilatura 2.0.0 (default settings,
and "FineWeb-2" = `favor_precision=True`). Time is CPU per page on one core.

[WCXB](https://huggingface.co/datasets/murrough-foley/web-content-extraction-benchmark), word F1 with the benchmark's
own `evaluate.py` (`bench/wcxb.py`):

| | test F1 | dev F1 | boilerplate kept (test) | ms/page |
|---|---|---|---|---|
| elek | 0.821 | 0.780 | 0.070 | 3–4 |
| Resiliparse | 0.791 | 0.771 | 0.184 | 7–8 |
| Trafilatura | 0.819 | 0.776 | 0.065 | 109–123 |
| Trafilatura, FineWeb-2 | 0.783 | 0.749 | 0.049 | 107–119 |

- elek is weaker on listing, collection and documentation pages, and stronger on forum, product and service pages.

Common Crawl (`bench/cc_compare.py`): 4 WARC files of CC-MAIN-2026-51, 90,453 HTML pages, language by GlotLID v4.
Shares of extracted characters: "short" = lines under 5 words without a sentence end (menus, link lists),
"off-lang" = lines of 20+ letters that GlotLID labels with another language than the page.

| | empty % | short % | off-lang % | repeated lines % |
|---|---|---|---|---|
| elek | 4.4 | 3.2 | 6.0 | 2.0 |
| Resiliparse | 2.4 | 11.6 | 7.4 | 3.7 |
| Trafilatura | 7.6 | 5.4 | 6.3 | 2.3 |

- Pages in languages outside the top 30: elek 6.5 / 7.0 / 13.3 (empty / short / off-lang), Trafilatura 9.7 / 9.3 / 12.5.
- Pages that are mostly code are a weak point: 31% off-lang for elek, 12% for Trafilatura.
- Batch speed: about 2,500–3,000 pages per second with 90 threads on a 48-core machine.

## Credits

- elek draws on ideas from [Trafilatura](https://github.com/adbar/trafilatura),
  [rs-trafilatura](https://github.com/Murrough-Foley/rs-trafilatura), [Resiliparse](https://github.com/chatnoir-eu/chatnoir-resiliparse),
  [jusText](https://github.com/miso-belica/jusText) and [Readability](https://github.com/mozilla/readability).
- Lexbor is included in `vendor/lexbor` (Apache-2.0).

## License

- Apache-2.0. See `LICENSE` and `NOTICE`.

## Contributing

- Issues and pull requests are welcome.
