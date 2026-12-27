"""Compare elek, Resiliparse and Trafilatura on Common Crawl WARC files, per language and script.

  python bench/cc_compare.py OUT --warc F.warc.gz ... --model glotlid_v4.bin [--procs 64]

Per method and group (all, English, other languages, each script, small languages):
  empty %      pages with no text (pages lost)
  chars/page   characters kept per non-empty page
  rep_lines %  characters in lines that occur on >= 3 pages (menus, footers)
  short %      characters in lines of < 5 words without sentence-final punctuation (menus, link lists)
  off_lang %   characters in lines (>= 20 letters) that GlotLID labels with another natural language than the page
  zxx %        characters in lines GlotLID labels zxx_* (code, tables, numbers, math): kept content, not noise
  ms/page      CPU time of the extractor alone (one core)
Methods: Resiliparse (main_content=True), Trafilatura with FineWeb-2 settings (favor_precision), rs-trafilatura
(defaults), elek, elek_site
(batch with site repeats), elek_comments (comments=True).
The page language is GlotLID's best natural-language label (zxx_* skipped) on the union of all methods' text,
so every method is judged on the same pages.
"""
import argparse, collections, json, os, re, time
from multiprocessing import Pool

import fasttext
from fastwarc.warc import ArchiveIterator, WarcRecordType
from resiliparse.extract.html2text import extract_plain_text
from resiliparse.parse.encoding import bytes_to_str, detect_encoding
from resiliparse.parse.html import HTMLTree
import trafilatura
import elek
import rs_trafilatura
from resiliparse._extract_rs import extract_plain_text as atlantic_extract  # Atlantic-CC extractor (resiliparse-rs fork)

END = re.compile(r"[.!?。！？؟।॥։።፧…:;\"'”»)\]]\s*$")
WORD = re.compile(r"\w", re.U)


def records(path):
    out = []
    for r in ArchiveIterator(open(path, "rb"), record_types=WarcRecordType.response, parse_http=True):
        if r.http_headers is None or r.http_headers.status_code != 200 or "html" not in (r.http_content_type or "").lower():
            continue
        b = r.reader.read()
        if b:
            out.append((r.record_id.strip("<>"), r.headers.get("WARC-Target-URI", ""), b))
    return out


def other(item):
    rid, url, body = item
    html = bytes_to_str(body, detect_encoding(body))
    t0 = time.process_time()
    try:
        r = extract_plain_text(HTMLTree.parse(html), main_content=True)
    except Exception:
        r = ""
    t1 = time.process_time()
    try:  # FineWeb-2 settings
        tr = trafilatura.extract(html, favor_precision=True, include_comments=False, deduplicate=True) or ""
    except Exception:
        tr = ""
    t2 = time.process_time()
    e = elek.extract(body)
    t3 = time.process_time()
    el = elek.extract(body, comments=True)
    t4 = time.process_time()
    try:
        rs = rs_trafilatura.extract(html).main_content or ""
    except BaseException:  # rs-trafilatura raises a Rust panic (not an Exception) on some pages
        rs = ""
    t5 = time.process_time()
    em = elek.extract(body, markdown=True)
    t6 = time.process_time()
    return rid, r, tr, e, el, rs, em, t1 - t0, t2 - t1, t3 - t2, t5 - t4, t6 - t5


ITEMS = []  # set before forking: children read pages from here


def atlantic_run(idx, conn):
    out = []
    for i in idx:
        body = ITEMS[i][2]
        html = bytes_to_str(body, detect_encoding(body))
        t0 = time.process_time()
        try:  # as Atlantic-CC production called it
            ac = atlantic_extract(html, main_content=True, preserve_formatting="markdown") or ""
        except BaseException:
            ac = ""
        out.append((i, ac, time.process_time() - t0))
    conn.send(out)
    conn.close()


def atlantic_all(n, procs, chunk=64):
    """The Atlantic-CC extractor crashes the process on some pages: chunks run in forked children; a chunk whose
    child dies is rerun one page per child, and pages that crash count as empty."""
    import multiprocessing as mp
    ctx = mp.get_context("fork")
    todo = [list(range(i, min(n, i + chunk))) for i in range(0, n, chunk)]
    res = {}; crashed = 0; running = []
    while todo or running:
        while todo and len(running) < procs:
            idx = todo.pop()
            a, b = ctx.Pipe(duplex=False)
            pr = ctx.Process(target=atlantic_run, args=(idx, b)); pr.start(); b.close()
            running.append((pr, a, idx, time.time()))
        still = []
        for pr, a, idx, t0 in running:
            if a.poll(0.01):
                try:
                    for i, ac, t in a.recv():
                        res[i] = (ac, t)
                except EOFError:
                    pass
                pr.join()
            elif not pr.is_alive() or time.time() - t0 > 60 * len(idx):
                if pr.is_alive():
                    pr.kill()
                pr.join()
                if len(idx) > 1:
                    todo.extend([[i] for i in idx])
                else:
                    res[idx[0]] = ("", 0.0); crashed += 1
            else:
                still.append((pr, a, idx, t0)); continue
            a.close()
        running = still
    print("atlantic_cc: %d pages crashed or hung" % crashed, flush=True)
    return [res.get(i, ("", 0.0)) for i in range(n)]


def lines(t):
    return [l.strip() for l in t.split("\n") if l.strip()]


def letters(s):
    return sum(c.isalpha() for c in s)


def script_of(lab):
    return lab.rsplit("_", 1)[-1] if lab else "none"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out"); ap.add_argument("--warc", nargs="+", required=True); ap.add_argument("--model", required=True)
    ap.add_argument("--procs", type=int, default=os.cpu_count()); ap.add_argument("--top", type=int, default=30)
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    items = [x for p in a.warc for x in records(p)]
    print("pages", len(items), flush=True)
    t = time.time()
    with Pool(a.procs) as pool:
        res = pool.map(other, items, chunksize=32)
    print("extracted (all methods) in %.0f s" % (time.time() - t), flush=True)
    global ITEMS
    ITEMS = items
    t = time.time(); acc = atlantic_all(len(items), a.procs)
    print("atlantic_cc extracted in %.0f s" % (time.time() - t), flush=True)

    # elek batch speed with its own threads, with site repeats per file
    urls = [u for _, u, _ in items]
    t = time.time(); batch = elek.extract_batch([b for _, _, b in items], urls=urls, threads=a.procs, site_repeats=3)
    wall = time.time() - t
    print("elek batch (site repeats) %.1f s wall on %d threads: %.0f pages/s" % (wall, a.procs, len(items) / wall), flush=True)

    M = ["resiliparse", "trafilatura", "rs_trafilatura", "atlantic_cc", "elek", "elek_md", "elek_site", "elek_comments"]
    pages = []
    for (rid, r, tr, e, el, rs, em, tr_t, tt_t, te_t, trs_t, tem_t), es, (ac, tac_t) in zip(res, batch, acc):
        pages.append({"id": rid, "text": {"resiliparse": r, "trafilatura": tr, "rs_trafilatura": rs, "atlantic_cc": ac, "elek": e, "elek_md": em,
                                          "elek_site": es, "elek_comments": el},
                      "time": {"resiliparse": tr_t, "trafilatura": tt_t, "elek": te_t, "rs_trafilatura": trs_t, "atlantic_cc": tac_t, "elek_md": tem_t}})
    del items, res

    model = fasttext.load_model(a.model)
    # page language from the union of all texts
    union = [" ".join(dict.fromkeys(l for m in M for l in lines(p["text"][m]))) for p in pages]
    # page language = best natural-language label (zxx_* skipped), so code-like text never sets it
    lab = model.predict([u[:5000] for u in union], k=10, threads=a.procs)[0]
    for p, l, u in zip(pages, lab, union):
        ls = [x[9:] for x in l]
        nat = [x for x in ls if not x.startswith("zxx_")]
        p["lang"] = nat[0] if letters(u) >= 20 and nat else None
        p["zxx_page"] = bool(ls) and ls[0].startswith("zxx_")

    rep = {}
    for m in M:
        cnt = collections.Counter()
        for p in pages:
            cnt.update(set(lines(p["text"][m])))
        rep[m] = {l for l, k in cnt.items() if k >= 3}
    for m in M:
        flat, own = [], []
        for i, p in enumerate(pages):
            for l in lines(p["text"][m]):
                if letters(l) >= 20:
                    flat.append(l); own.append(i)
        ll = model.predict(flat, k=1, threads=a.procs)[0] if flat else []
        off = collections.Counter(); zx = collections.Counter()
        for l, i, x in zip(flat, own, ll):
            if not (pages[i]["lang"] and x):
                continue
            if x[0][9:].startswith("zxx_"):
                zx[i] += len(l)  # code, tables, numbers, math: kept, not counted as noise
            elif x[0][9:] != pages[i]["lang"]:
                off[i] += len(l)
        for i, p in enumerate(pages):
            L = lines(p["text"][m])
            p.setdefault("chars", {})[m] = sum(len(l) for l in L)
            p.setdefault("rep", {})[m] = sum(len(l) for l in L if l in rep[m])
            p.setdefault("short", {})[m] = sum(len(l) for l in L if len(l.split()) < 5 and not END.search(l))
            p.setdefault("off", {})[m] = off[i]
            p.setdefault("zxx", {})[m] = zx[i]
            p.setdefault("lchars", {})[m] = sum(len(l) for l in L if letters(l) >= 20)

    langs = collections.Counter(p["lang"] for p in pages if p["lang"])
    big = {l for l, _ in langs.most_common(a.top)}
    groups = collections.OrderedDict()
    groups["all"] = [p for p in pages if p["lang"]]
    groups["eng_Latn"] = [p for p in pages if p["lang"] == "eng_Latn"]
    groups["non-eng"] = [p for p in pages if p["lang"] and p["lang"] != "eng_Latn"]
    groups["small (not top %d)" % a.top] = [p for p in pages if p["lang"] and p["lang"] not in big]
    groups["zxx pages (code, tables, data)"] = [p for p in pages if p["lang"] and p["zxx_page"]]
    for s, k in collections.Counter(script_of(p["lang"]) for p in groups["all"]).most_common():
        if k >= 30:
            groups["script " + s] = [p for p in groups["all"] if script_of(p["lang"]) == s]

    with open(os.path.join(a.out, "summary.md"), "w") as f:
        n = len(pages)
        f.write("pages %d; CPU ms/page: %s; elek batch %.0f pages/s on %d threads\n\n" % (
            n, ", ".join("%s %.2f" % (m, 1000 * sum(p["time"][m] for p in pages) / n) for m in ("resiliparse", "trafilatura", "rs_trafilatura", "atlantic_cc", "elek", "elek_md")),
            len(pages) / wall, a.procs))
        f.write("| group | pages | method | empty % | chars/page | rep_lines % | short % | off_lang % | zxx % |\n|---|---|---|---|---|---|---|---|---|\n")
        for g, ps in groups.items():
            if not ps:
                continue
            for m in M:
                has = [p for p in ps if p["chars"][m] > 0]
                ch = max(1, sum(p["chars"][m] for p in has)); lc = max(1, sum(p["lchars"][m] for p in has))
                f.write("| %s | %d | %s | %.1f | %.0f | %.1f | %.1f | %.1f | %.1f |\n" % (
                    g, len(ps), m, 100 * (1 - len(has) / len(ps)), ch / max(1, len(has)),
                    100 * sum(p["rep"][m] for p in has) / ch, 100 * sum(p["short"][m] for p in has) / ch,
                    100 * sum(p["off"][m] for p in has) / lc, 100 * sum(p["zxx"][m] for p in has) / lc))
        # per language (>= 20 pages): chars/page and off-language share, for every method
        f.write("\n| language | pages | " + " | ".join(M) + " |\n|---|---|" + "---|" * len(M) + "\n")
        for l, k in langs.most_common():
            if k < 20:
                break
            ps = [p for p in pages if p["lang"] == l]
            cells = []
            for m in M:
                has = [p for p in ps if p["chars"][m] > 0]
                lc = max(1, sum(p["lchars"][m] for p in has))
                cells.append("%d / %.0f%% / %.1f" % (sum(p["chars"][m] for p in has) / max(1, len(has)), 100 * (1 - len(has) / len(ps)),
                                                     100 * sum(p["off"][m] for p in has) / lc))
            f.write("| %s | %d | %s |\n" % (l, k, " | ".join(cells)))
        f.write("\ncells: chars/page / empty %% / off-lang %%\n")
    with open(os.path.join(a.out, "samples.jsonl"), "w") as f:
        for p in pages[:: max(1, len(pages) // 300)]:
            f.write(json.dumps({"id": p["id"], "lang": p["lang"], "text": p["text"]}, ensure_ascii=False) + "\n")
    print(open(os.path.join(a.out, "summary.md")).read())


if __name__ == "__main__":
    main()
