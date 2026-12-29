"""LightGBM block model from Common Crawl rival consensus and WCXB dev gold.

Usage: train.py CONS.npz WCXB_DIR OUT.txt [both|cc|wcxb]
Labels: a CC block is positive if at least 3 of the 4 rival extractors keep it, negative if at most 1 does
(2 votes: skipped). WCXB dev blocks are positive if their text is in the gold main content; dev weighs as
much as all CC blocks together. Reports WCXB test (held out) and accuracy on held-out CC pages."""
import sys, re, numpy as np, lightgbm as lgb
CONS, WCXB, OUT = sys.argv[1:4]
sys.path.insert(0, WCXB); from evaluate import word_f1, load_ground_truth
import elek
N = lambda s: re.sub(r"[\s#*>|`_\-]+", " ", s).strip().lower()
d = np.load(CONS); X, V, G, P, L = d["X"], d["V"], d["G"], d["P"], d["L"]
votes = V.sum(1); valid = V[:, 0] >= 0
pos = valid & (votes >= 3); neg = valid & (votes <= 1)
rng = np.random.RandomState(0); pages = np.unique(P); hold = set(rng.choice(pages, len(pages) // 10, replace=False))
ho = np.isin(P, list(hold))
m = (pos | neg) & ~ho
Xc, yc, wc = X[m], pos[m].astype(np.float32), np.log1p(L[m]).astype(np.float32)
def wcxb(split):
    gt = load_ground_truth(split); out = []
    for i, g in gt.items():
        h = open(f"{WCXB}/{split}/html/{i}.html", "rb").read()
        fs = elek.features(h); gold = N(g["main_content"])
        out.append((i, g, h, np.array([f for f, t, k in fs], np.float32).reshape(-1, 50), [t for f, t, k in fs], np.array([k for f, t, k in fs]), np.array([N(t) in gold if len(N(t)) >= 3 else False for f, t, k in fs])))
    return out
dev = wcxb("dev"); test = wcxb("test")
Xd = np.concatenate([x[3] for x in dev]); yd = np.concatenate([x[6] for x in dev]).astype(np.float32)
wd = np.log1p(np.concatenate([[len(t) for t in x[4]] for x in dev])).astype(np.float32)
mode = sys.argv[4] if len(sys.argv) > 4 else "both"
if mode == "cc": Xt, yt, wt = Xc, yc, wc
elif mode == "wcxb": Xt, yt, wt = Xd, yd, wd
else:
    s = wc.sum() / wd.sum()   # dev gold weighs as much as all CC consensus together
    Xt, yt, wt = np.concatenate([Xc, Xd]), np.concatenate([yc, yd]), np.concatenate([wc, wd * s])
print(mode, "train blocks", len(Xt), flush=True)
mdl = lgb.train({"objective": "binary", "learning_rate": 0.05, "num_leaves": 63, "min_data_in_leaf": 50, "feature_fraction": 0.8, "bagging_fraction": 0.8, "bagging_freq": 1, "verbose": -1, "num_threads": 0},
                lgb.Dataset(Xt, yt, weight=wt), num_boost_round=400)
mdl.save_model(OUT)
def f1s(data, th):
    F, E = [], []
    for i, g, h, Xp, texts, good, y in data:
        if len(Xp) == 0: F.append(word_f1("", g["main_content"])[2]); E.append(F[-1]); continue
        p = mdl.predict(Xp)
        F.append(word_f1("\n".join(t for t, q in zip(texts, p) if q > th), g["main_content"])[2])
        E.append(word_f1("\n".join(t for t, k in zip(texts, good) if k), g["main_content"])[2])
    return np.mean(F), np.mean(E)
for th in (0.3, 0.4, 0.5, 0.6):
    print("th %.1f  dev %.3f (elek %.3f)  test %.3f (elek %.3f)" % ((th,) + f1s(dev, th) + f1s(test, th)), flush=True)
mh = ho & (pos | neg); p = mdl.predict(X[mh]) > 0.5
print("held-out CC consensus accuracy: model %.3f elek %.3f" % ((p == pos[mh]).mean(), (G[mh] == pos[mh]).mean()))
