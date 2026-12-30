"""Block features and rival votes on a language-stratified Common Crawl sample.

Usage: consensus.py WARC_DIR RES.pkl OUT.npz
RES.pkl holds the page languages ("lang", GlotLID) and the Atlantic-CC outputs ("acc") of
bench/cc_compare.py, in WARC record order. A block's vote from each extractor is 1 if its text occurs in
that extractor's output. Every page of a language outside the top 30 is used, and up to 400 pages of each
top-30 language."""
import pickle, glob, sys, re, random, collections
import numpy as np
from multiprocessing import Pool
sys.path.insert(0, __import__("os").path.join(__import__("os").path.dirname(__file__), "..")); import cc_compare as C
from resiliparse.extract.html2text import extract_plain_text
from resiliparse.parse.encoding import bytes_to_str, detect_encoding
from resiliparse.parse.html import HTMLTree
import trafilatura, rs_trafilatura, elek
WARCS, RES, OUT = sys.argv[1:4]
r = pickle.load(open(RES, "rb"))
items = [x for p in sorted(glob.glob(WARCS + "/*.warc.gz")) for x in C.records(p)]
lang = r["lang"]; cnt = collections.Counter(l for l in lang if l)
top = {l for l, _ in cnt.most_common(30)}
by = collections.defaultdict(list)
for i, l in enumerate(lang):
    if l: by[l].append(i)
random.seed(0); idx = []
for l, v in by.items():
    random.shuffle(v); idx += v[:400] if l in top else v
idx.sort(); print("pages", len(idx), "top", sum(lang[i] in top for i in idx), flush=True)
N = lambda s: re.sub(r"[\s#*>|`_\-]+", " ", s).strip().lower()
def work(i):
    b = items[i][2]; html = bytes_to_str(b, detect_encoding(b))
    outs = []
    try: outs.append(extract_plain_text(HTMLTree.parse(html), main_content=True) or "")
    except Exception: outs.append("")
    try: outs.append(trafilatura.extract(html, include_comments=False, deduplicate=True) or "")
    except Exception: outs.append("")
    try: outs.append(rs_trafilatura.extract(html).main_content or "")
    except BaseException: outs.append("")
    outs.append(r["acc"][i])
    outs = [N(o) for o in outs]
    rows = []
    for f, t, good, _tokens in elek.features(b):
        t = N(t)
        if len(t) < 3: v = [-1] * 4
        else: v = [int(t in o) for o in outs]
        rows.append((f, v, good, len(t)))
    return i, rows
X, V, G, P, L = [], [], [], [], []
with Pool() as pool:
    for k, (i, rows) in enumerate(pool.imap_unordered(work, idx, chunksize=4)):
        for f, v, g, n in rows:
            X.append(f); V.append(v); G.append(g); P.append(i); L.append(n)
        if k % 2000 == 0: print(k, flush=True)
np.savez_compressed(OUT, X=np.array(X, np.float32), V=np.array(V, np.int8), G=np.array(G, bool), P=np.array(P, np.int32), L=np.array(L, np.int32))
print("blocks", len(X))
