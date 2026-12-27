"""Score elek, Resiliparse and Trafilatura on WCXB (web-content-extraction-benchmark) with its own word F1.

python bench/wcxb.py WCXB_DIR [--split test] [--procs 32]
WCXB_DIR is a clone of huggingface.co/datasets/murrough-foley/web-content-extraction-benchmark.
"""
import argparse, json, sys, time, collections
from pathlib import Path
from multiprocessing import Pool


def run(args):
    name, html = args
    t = time.perf_counter()
    if name == "elek":
        import elek
        out = elek.extract(html)
    elif name == "resiliparse":
        from resiliparse.extract.html2text import extract_plain_text
        out = extract_plain_text(html, main_content=True)
    elif name == "trafilatura":
        import trafilatura
        out = trafilatura.extract(html) or ""
    elif name == "rs_trafilatura":
        import rs_trafilatura
        try:
            out = rs_trafilatura.extract(html).main_content or ""
        except BaseException:  # Rust panics on some pages
            out = ""
    elif name == "atlantic_cc":  # Atlantic-CC extractor (resiliparse-rs fork), as production called it
        from resiliparse._extract_rs import extract_plain_text
        try:
            out = extract_plain_text(html, main_content=True, preserve_formatting="markdown") or ""
        except BaseException:
            out = ""
    elif name == "trafilatura_fw2":
        import trafilatura
        out = trafilatura.extract(html, favor_precision=True, include_comments=False, deduplicate=True) or ""
    return out, time.perf_counter() - t


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("wcxb")
    ap.add_argument("--split", default="test")
    ap.add_argument("--procs", type=int, default=32)
    ap.add_argument("--methods", default="elek,resiliparse,trafilatura,trafilatura_fw2")
    a = ap.parse_args()
    root = Path(a.wcxb)
    sys.path.insert(0, str(root))
    from evaluate import word_f1, snippet_check, load_ground_truth  # the benchmark's own metric
    gt = load_ground_truth(a.split)
    ids = [i for i in sorted(gt) if (root / a.split / "html" / f"{i}.html").exists()]
    html = {i: (root / a.split / "html" / f"{i}.html").read_text(encoding="utf-8", errors="replace") for i in ids}
    print(f"{a.split}: {len(ids)} pages")
    rows = []
    with Pool(a.procs) as pool:
        for m in a.methods.split(","):
            res = pool.map(run, [(m, html[i]) for i in ids], chunksize=4)
            per = collections.defaultdict(list)
            ms = sum(t for _, t in res) / len(res) * 1000
            for i, (out, _) in zip(ids, res):
                p, r, f = word_f1(out, gt[i]["main_content"])
                w = snippet_check(out, gt[i]["with"])
                wo = snippet_check(out, gt[i]["without"]) if gt[i]["without"] else 0.0
                for k in ("all", gt[i]["page_type"]):
                    per[k].append((p, r, f, w, wo, not out.strip()))
            rows.append((m, ms, per))
    types = ["all"] + sorted({gt[i]["page_type"] for i in ids})
    print("\n| method | ms/page | F1 | P | R | with | without (boilerplate kept) | empty % |")
    print("|---|---|---|---|---|---|---|---|")
    for m, ms, per in rows:
        v = per["all"]; n = len(v)
        mean = lambda j: sum(x[j] for x in v) / n
        print(f"| {m} | {ms:.1f} | {mean(2):.3f} | {mean(0):.3f} | {mean(1):.3f} | {mean(3):.3f} | {mean(4):.3f} | {100*mean(5):.1f} |")
    print("\nF1 by page type")
    print("| type | n | " + " | ".join(m for m, _, _ in rows) + " |")
    print("|---|---|" + "---|" * len(rows))
    for t in types[1:]:
        n = len(rows[0][2][t])
        print(f"| {t} | {n} | " + " | ".join(f"{sum(x[2] for x in per[t]) / n:.3f}" for _, _, per in rows) + " |")


if __name__ == "__main__":
    main()
