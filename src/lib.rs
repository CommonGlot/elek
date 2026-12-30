//! elek: fast main-text extraction from web pages, for every language.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub mod decode;
pub mod extract;
mod model_data;
mod lexbor;
pub mod warc;

pub use extract::{Options, Page};
use rayon::prelude::*;

/// Extraction settings for batches and WARC files.
#[derive(Clone, Debug)]
pub struct Settings {
    pub options: Options,
    /// drop short blocks found on at least this many pages of the same host (0 = off)
    pub site_repeats: usize,
    /// blocks with at least this many word units are never dropped as site repeats
    pub site_repeat_max_units: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { options: Options::default(), site_repeats: 0, site_repeat_max_units: 60.0 }
    }
}

/// Main text of one page (UTF-8 HTML).
pub fn extract(html: &str) -> String {
    extract::page(html, &Options::default()).text()
}

/// Main text of one page given as raw bytes, with an optional HTTP charset.
pub fn extract_bytes(html: &[u8], charset: Option<&str>) -> String {
    extract::page(&decode::to_utf8(html, charset), &Options::default()).text()
}

/// Pages in parallel. `urls` (same length, or empty) enable site-repeat removal.
pub fn extract_many(htmls: &[Vec<u8>], urls: &[String], s: &Settings) -> Vec<(String, String)> {
    let mut pages: Vec<Page> = htmls.par_iter().map(|b| extract::page(&decode::to_utf8(b, None), &s.options)).collect();
    finish(&mut pages, urls, s)
}

fn finish(pages: &mut [Page], urls: &[String], s: &Settings) -> Vec<(String, String)> {
    if s.site_repeats >= 2 && urls.len() == pages.len() {
        let hosts: Vec<String> = urls.iter().map(|u| extract::host(u)).collect();
        extract::remove_site_repeats(pages, &hosts, s.site_repeats, s.site_repeat_max_units);
    }
    pages.par_iter().map(|p| (p.title.clone(), p.render(s.options.markdown))).collect()
}

/// One extracted WARC record.
pub struct Doc {
    pub id: String,
    pub url: String,
    pub title: String,
    pub text: String,
}

/// All HTML responses of a WARC file, extracted in parallel (site repeats within the file).
pub fn extract_warc(path: &str, s: &Settings) -> std::io::Result<Vec<Doc>> {
    const CHUNK: usize = 2048;
    let mut meta: Vec<(String, String)> = Vec::new();
    let mut pages: Vec<Page> = Vec::new();
    let mut buf: Vec<warc::Record> = Vec::with_capacity(CHUNK);
    let run = |buf: &mut Vec<warc::Record>, pages: &mut Vec<Page>, meta: &mut Vec<(String, String)>| {
        let got: Vec<Page> =
            buf.par_iter().map(|r| extract::page(&decode::to_utf8(&r.body, r.charset.as_deref()), &s.options)).collect();
        pages.extend(got);
        meta.extend(buf.drain(..).map(|r| (r.id, r.url)));
    };
    warc::each_html(path, |r| {
        buf.push(r);
        if buf.len() == CHUNK {
            run(&mut buf, &mut pages, &mut meta);
        }
    })?;
    run(&mut buf, &mut pages, &mut meta);
    let urls: Vec<String> = meta.iter().map(|m| m.1.clone()).collect();
    let out = finish(&mut pages, &urls, s);
    Ok(meta.into_iter().zip(out).map(|((id, url), (title, text))| Doc { id, url, title, text }).collect())
}

#[cfg(feature = "python")]
mod python {
    use super::Settings;
    use pyo3::exceptions::PyIOError;
    use pyo3::prelude::*;
    use pyo3::types::{PyBytes, PyString};

    fn bytes_of(o: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
        if let Ok(s) = o.downcast::<PyString>() {
            Ok(s.to_cow()?.as_bytes().to_vec())
        } else {
            Ok(o.downcast::<PyBytes>()?.as_bytes().to_vec())
        }
    }

    /// Settings from the Python arguments.
    fn settings(site_repeats: usize, markdown: bool, listings: bool, tables: bool, comments: bool, model: bool) -> Settings {
        let mut o = crate::Options::default();
        o.markdown = markdown;
        o.listings = listings;
        o.tables = tables;
        o.comments = comments;
        o.model = model;
        Settings { options: o, site_repeats, ..Settings::default() }
    }

    fn pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
        if threads == 0 {
            f()
        } else {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().map(|p| p.install(f)).unwrap_or_else(|_| panic!("thread pool"))
        }
    }

    /// Main text of one page (str, or bytes in any encoding).
    /// `markdown=True` keeps the structure: headings, lists, tables, code blocks, math in TeX.
    /// `model=False` turns off the learned block model and keeps the rules' choice.
    #[pyfunction]
    #[pyo3(name = "extract", signature = (html, markdown=false, listings=true, tables=true, comments=false, model=true))]
    fn py_extract(
        py: Python<'_>,
        html: &Bound<'_, PyAny>,
        markdown: bool,
        listings: bool,
        tables: bool,
        comments: bool,
        model: bool,
    ) -> PyResult<String> {
        let b = bytes_of(html)?;
        let o = settings(0, markdown, listings, tables, comments, model).options;
        Ok(py.allow_threads(|| crate::extract::page(&crate::decode::to_utf8(&b, None), &o).render(o.markdown)))
    }

    /// Main texts of many pages in parallel. With `urls`, blocks repeated on at least
    /// `site_repeats` pages of the same host are dropped.
    #[pyfunction]
    #[pyo3(name = "extract_batch", signature = (htmls, urls=None, threads=0, site_repeats=0, markdown=false, listings=true, tables=true, comments=false, model=true))]
    fn py_extract_batch(
        py: Python<'_>,
        htmls: Vec<Bound<'_, PyAny>>,
        urls: Option<Vec<String>>,
        threads: usize,
        site_repeats: usize,
        markdown: bool,
        listings: bool,
        tables: bool,
        comments: bool,
        model: bool,
    ) -> PyResult<Vec<String>> {
        let b: Vec<Vec<u8>> = htmls.iter().map(bytes_of).collect::<PyResult<_>>()?;
        let u = urls.unwrap_or_default();
        let s = settings(site_repeats, markdown, listings, tables, comments, model);
        let out = py.allow_threads(|| pool(threads, || super::extract_many(&b, &u, &s)));
        Ok(out.into_iter().map(|(_, t)| t).collect())
    }

    /// All HTML responses of a WARC file: list of (record_id, url, title, text).
    #[pyfunction]
    #[pyo3(name = "extract_warc", signature = (path, threads=0, site_repeats=3, markdown=false, listings=true, tables=true, comments=false, model=true))]
    fn py_extract_warc(
        py: Python<'_>,
        path: String,
        threads: usize,
        site_repeats: usize,
        markdown: bool,
        listings: bool,
        tables: bool,
        comments: bool,
        model: bool,
    ) -> PyResult<Vec<(String, String, String, String)>> {
        let s = settings(site_repeats, markdown, listings, tables, comments, model);
        let docs = py.allow_threads(|| pool(threads, || super::extract_warc(&path, &s))).map_err(|e| PyIOError::new_err(e.to_string()))?;
        Ok(docs.into_iter().map(|d| (d.id, d.url, d.title, d.text)).collect())
    }

    /// Debugging: every block of a page as (class, class before context, word units, link density,
    /// boilerplate hint, main hint, heading, text).
    #[pyfunction]
    #[pyo3(name = "blocks")]
    fn py_blocks(py: Python<'_>, html: &Bound<'_, PyAny>) -> PyResult<Vec<(String, String, f32, f32, bool, bool, bool, String)>> {
        let b = bytes_of(html)?;
        let p = py.allow_threads(|| crate::extract::page(&crate::decode::to_utf8(&b, None), &crate::Options::default()));
        Ok(p.blocks
            .into_iter()
            .map(|x| {
                let ld = x.link_chars as f32 / x.chars.max(1) as f32;
                (format!("{:?}", x.class), format!("{:?}", x.base), x.units, ld, x.boiler, x.main, x.heading, x.text)
            })
            .collect())
    }

    /// Block features for training a block model: (features, text, elek's class) per block.
    #[pyfunction]
    #[pyo3(name = "features")]
    fn py_features(py: Python<'_>, html: &Bound<'_, PyAny>) -> PyResult<Vec<(Vec<f32>, String, bool, Vec<Vec<u32>>)>> {
        let b = bytes_of(html)?;
        let o = crate::Options { keep_tree: true, model: false, ..Default::default() };
        let p = py.allow_threads(|| crate::extract::page(&crate::decode::to_utf8(&b, None), &o));
        let f = crate::extract::features(&p);
        let toks: Vec<Vec<Vec<u32>>> = p.blocks.iter().map(|x| crate::extract::block_tokens(&p, x)).collect();
        Ok(p.blocks.into_iter().zip(f).zip(toks).map(|((x, f), t)| (f.to_vec(), x.text, x.class == crate::extract::Class::Good, t)).collect())
    }

    #[pymodule]
    fn _elek(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add_function(wrap_pyfunction!(py_extract, m)?)?;
        m.add_function(wrap_pyfunction!(py_extract_batch, m)?)?;
        m.add_function(wrap_pyfunction!(py_extract_warc, m)?)?;
        m.add_function(wrap_pyfunction!(py_blocks, m)?)?;
        m.add_function(wrap_pyfunction!(py_features, m)?)?;
        m.add("__version__", env!("CARGO_PKG_VERSION"))?;
        Ok(())
    }
}
