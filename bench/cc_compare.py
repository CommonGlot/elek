"""Compare elek, Resiliparse and Trafilatura on Common Crawl WARC files, per language and script.

  python bench/cc_compare.py OUT --warc F.warc.gz ... --model glotlid_v4.bin [--procs 64]

Per method and group (all, English, other languages, each script, small languages):
  empty %      pages with no text (pages lost)
  chars/page   characters kept per non-empty page
  rep_lines %  characters in lines that occur on >= 3 pages (menus, footers)
  short %      characters in lines of < 5 words without sentence-final punctuation (menus, link lists)
  off_lang %   characters in lines (>= 20 letters) that GlotLID labels with another language than the page
  ms/page      CPU time of the extractor alone (one core)
Methods: Resiliparse (main_content=True), Trafilatura with FineWeb-2 settings (favor_precision), elek, elek_site
(batch with site repeats), elek_lean (listings=False, tables=False).
The page language is GlotLID's best natural-language label (zxx_* skipped) on the union of all methods' text,
so every method is judged on the same pages and code, tables and other zxx lines count as off-language.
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
    el = elek.extract(body, listings=False, tables=False)
    return rid, r, tr, e, el, t1 - t0, t2 - t1, t3 - t2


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

    # elek batch speed with its own threads, with site repeats per file
    urls = [u for _, u, _ in items]
    t = time.time(); batch = elek.extract_batch([b for _, _, b in items], urls=urls, threads=a.procs, site_repeats=3)
    wall = time.time() - t
    print("elek batch (site repeats) %.1f s wall on %d threads: %.0f pages/s" % (wall, a.procs, len(items) / wall), flush=True)

    M = ["resiliparse", "trafilatura", "elek", "elek_site", "elek_lean"]
    pages = []
    for (rid, r, tr, e, el, tr_t, tt_t, te_t), es in zip(res, batch):
        pages.append({"id": rid, "text": {"resiliparse": r, "trafilatura": tr, "elek": e, "elek_site": es, "elek_lean": el},
                      "time": {"resiliparse": tr_t, "trafilatura": tt_t, "elek": te_t}})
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
        off = collections.Counter()
        for l, i, x in zip(flat, own, ll):
            if pages[i]["lang"] and x and x[0][9:] != pages[i]["lang"]:
                off[i] += len(l)
        for i, p in enumerate(pages):
            L = lines(p["text"][m])
            p.setdefault("chars", {})[m] = sum(len(l) for l in L)
            p.setdefault("rep", {})[m] = sum(len(l) for l in L if l in rep[m])
            p.setdefault("short", {})[m] = sum(len(l) for l in L if len(l.split()) < 5 and not END.search(l))
            p.setdefault("off", {})[m] = off[i]
            p.setdefault("lchars", {})[m] = sum(len(l) for l in L if letters(l) >= 20)

    langs = collections.Counter(p["lang"] for p in pages if p["lang"])
    big = {l for l, _ in langs.most_common(a.top)}
    groups = collections.OrderedDict()
    groups["all"] = [p for p in pages if p["lang"]]
    groups["eng_Latn"] = [p for p in pages if p["lang"] == "eng_Latn"]
    groups["non-eng"] = [p for p in pages if p["lang"] and p["lang"] != "eng_Latn"]
    groups["small (not top %d)" % a.top] = [p for p in pages if p["lang"] and p["lang"] not in big]
    groups["zxx pages (code, tables, data)"] = [p for p in pages if p["lang"] and p["zxx_page"]]
    for s, _ in collections.Counter(script_of(p["lang"]) for p in groups["all"]).most_common(10):
        groups["script " + s] = [p for p in groups["all"] if script_of(p["lang"]) == s]

    with open(os.path.join(a.out, "summary.md"), "w") as f:
        n = len(pages)
        f.write("pages %d; CPU ms/page: %s; elek batch %.0f pages/s on %d threads\n\n" % (
            n, ", ".join("%s %.2f" % (m, 1000 * sum(p["time"][m] for p in pages) / n) for m in ("resiliparse", "trafilatura", "elek")),
            len(pages) / wall, a.procs))
        f.write("| group | pages | method | empty % | chars/page | rep_lines % | short % | off_lang % |\n|---|---|---|---|---|---|---|---|\n")
        for g, ps in groups.items():
            if not ps:
                continue
            for m in M:
                has = [p for p in ps if p["chars"][m] > 0]
                ch = max(1, sum(p["chars"][m] for p in has)); lc = max(1, sum(p["lchars"][m] for p in has))
                f.write("| %s | %d | %s | %.1f | %.0f | %.1f | %.1f | %.1f |\n" % (
                    g, len(ps), m, 100 * (1 - len(has) / len(ps)), ch / max(1, len(has)),
                    100 * sum(p["rep"][m] for p in has) / ch, 100 * sum(p["short"][m] for p in has) / ch,
                    100 * sum(p["off"][m] for p in has) / lc))
    with open(os.path.join(a.out, "samples.jsonl"), "w") as f:
        for p in pages[:: max(1, len(pages) // 300)]:
            f.write(json.dumps({"id": p["id"], "lang": p["lang"], "text": p["text"]}, ensure_ascii=False) + "\n")
    print(open(os.path.join(a.out, "summary.md")).read())


if __name__ == "__main__":
    main()
