"""Second block model: LightGBM on Claude's block labels of elek-bench (train + dev) and WCXB dev gold.

Usage: python train_second.py DATA_DIR WCXB_DIR FIRST_DIR OUT.txt [--cv]
DATA_DIR: elek-bench parquet files (train, dev, test). WCXB_DIR: WCXB checkout (dev/test html + ground-truth).
FIRST_DIR: the first model's output per page (FIRST_DIR/<file_id>.txt, FIRST_DIR/wcxb-<split>/<id>.txt), from
elek without the second model. Features: the 55 elek block features + "the first model keeps the block".
Weights: log(1 + characters) per block; elek-bench train pages 0.5; WCXB dev 0.5 of the Claude pages' weight.
--cv: host-grouped 5-fold CV on dev + test (train pages in every fold), word F1 per group (the elek rule:
keep rule-kept blocks above 0.25, add rule-dropped blocks above 0.5), and WCXB test of a model trained on dev.
Then the model on train + dev is saved; `convert.py OUT.txt PART.rs 2` writes its NODES2/LEAVES2/ROOTS2 for src/model_data.rs."""
import sys, os, re, json, glob, hashlib, collections, numpy as np, lightgbm as lgb, pyarrow.parquet as pq
import elek
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
DATA, WX, FIRST, OUT = sys.argv[1:5]
CV = "--cv" in sys.argv
N = lambda s: re.sub(r"[\s#*>|`_\-]+", " ", s).strip().lower()
NOSP = "\u0e00-\u0eff\u1000-\u109f\u1780-\u17ff\u3040-\u30ff\u3400-\u9fff\uf900-\ufaff"
TOK = re.compile("[%s]|[^\\W%s]+" % (NOSP, NOSP))


def f1(pred, gold):
    p, g = collections.Counter(TOK.findall(pred.lower())), collections.Counter(TOK.findall(gold.lower()))
    if not p or not g:
        return 1.0 if not p and not g else 0.0
    o = sum((p & g).values())
    return 2 * o / (sum(p.values()) + sum(g.values()))


def page(html, first, ids=None, gold=None):
    fs = elek.features(html)
    X = np.array([f for f, *_ in fs], np.float32).reshape(-1, 55); T = [x[1] for x in fs]; G = np.array([x[2] for x in fs], bool)
    o = N(first)
    X = np.hstack([X, np.array([[1.0 if N(t) and N(t) in o else 0.0] for t in T], np.float32).reshape(-1, 1)])
    y = np.zeros(len(T), bool)
    if ids is not None:   # Claude's ids count blocks with at least 2 characters
        kept = [k for k, t in enumerate(T) if len(N(t)) >= 2]
        for j in ids:
            if j < len(kept): y[kept[j]] = True
    else:
        g = N(gold); y = np.array([len(N(t)) >= 3 and N(t) in g for t in T], bool)
    return dict(X=X, T=T, G=G, y=y, w=1.0)


def read(f):
    return open(f, encoding="utf-8").read() if os.path.exists(f) else ""


B = []
for split in ("train", "dev", "test"):
    for r in pq.read_table(os.path.join(DATA, split + ".parquet")).to_pylist():
        p = page(r["html"], read(os.path.join(FIRST, r["file_id"] + ".txt")), ids=r["main_ids"])
        p.update(split=split, lang=r["language"], second=r["second"], gold=r["main_content"], w=0.5 if split == "train" else 1.0,
                 fold=int(hashlib.md5(re.sub(r"^https?://(www\.)?([^/:]+).*", r"\2", r["url"]).encode()).hexdigest(), 16) % 5)
        B.append(p)
W = {}
for split in ("dev", "test"):
    W[split] = []
    for gf in sorted(glob.glob(os.path.join(WX, split, "ground-truth", "*.json"))):
        i = os.path.basename(gf)[:-5]; gold = json.load(open(gf, encoding="utf-8"))["ground_truth"].get("main_content") or ""
        p = page(open(os.path.join(WX, split, "html", i + ".html"), "rb").read(), read(os.path.join(FIRST, "wcxb-" + split, i + ".txt")), gold=gold)
        p["gold"] = gold; W[split].append(p)
print("pages", collections.Counter(p["split"] for p in B), "wcxb dev", len(W["dev"]), flush=True)


def stack(pages):
    X = np.concatenate([p["X"] for p in pages]); y = np.concatenate([p["y"] for p in pages]).astype(np.float32)
    w = np.concatenate([np.log1p([len(t) for t in p["T"]]) * p["w"] for p in pages]).astype(np.float32)
    return X, y, w


def train(pages):
    Xc, yc, wc = stack(pages); Xw, yw, ww = stack(W["dev"]); ww = ww * (wc.sum() / ww.sum()) * 0.5
    P = {"objective": "binary", "learning_rate": 0.05, "num_leaves": 127, "min_data_in_leaf": 50, "feature_fraction": 0.8,
         "bagging_fraction": 0.8, "bagging_freq": 1, "verbose": -1, "num_threads": os.cpu_count()}
    return lgb.train(P, lgb.Dataset(np.concatenate([Xc, Xw]), np.concatenate([yc, yw]), weight=np.concatenate([wc, ww])), num_boost_round=400)


def text(p, prob):
    k = (p["G"] & (prob > 0.25)) | (~p["G"] & (prob > 0.5))
    k = k if k.any() else prob >= prob.max()
    seen, out = set(), []
    for t, x in zip(p["T"], k):
        if x and N(t) and N(t) not in seen:
            out.append(t); seen.add(N(t))
    return "\n".join(out)


pred = lambda m, p: text(p, m.predict(p["X"])) if len(p["X"]) else ""
if CV:
    ev = [p for p in B if p["split"] != "train"]
    for f in range(5):
        m = train([p for p in B if p["split"] == "train" or p["fold"] != f])
        for p in ev:
            if p["fold"] == f: p["out"] = pred(m, p)
    G = collections.defaultdict(list)
    for p in ev:
        if not p["gold"].strip(): continue
        s = f1(p["out"], p["gold"]); l = p["lang"]
        for k in ["all", "script " + l.split("_")[-1], "lang " + l] + (["zxx, second language in " + p["second"].split("_")[-1]] if l.startswith("zxx_") and p["second"] else []):
            G[k].append(s)
    print("| group | pages | CV F1 |\n|---|---|---|")
    for k in sorted(G, key=lambda k: (k != "all", k.startswith("lang "), -len(G[k]))):
        if len(G[k]) >= 10: print("| %s | %d | %.3f |" % (k, len(G[k]), np.mean(G[k])))
    m = train([p for p in B if p["split"] != "test"])
    print("WCXB test F1 (block text) %.3f" % np.mean([f1(pred(m, p), p["gold"]) for p in W["test"]]), flush=True)
m = train([p for p in B if p["split"] != "test"])
m.save_model(OUT)
print("saved", OUT)
