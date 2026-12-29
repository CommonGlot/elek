/* Lexbor shim: parse one HTML document and write a flat event stream for the Rust side.
 *
 * Events (little-endian u32 lengths):
 *   'H' str          document title
 *   'O' str str str str u8   element open: tag, class, id, role, flags
 *   'C'              element close
 *   'T' str          text node
 *   'J' str          content of a <script type="application/ld+json">
 * flags: 1 = <a> with href, 2 = hidden (hidden attribute, aria-hidden=true, display:none, visibility:hidden, font-size:0),
 *        4 = deferred (hidden attribute, noscript), 8 = ad slot (data-ad, data-ad-slot, data-advertisement, data-text-ad),
 *        16 = a post in schema.org microdata (itemtype DiscussionForumPosting, Answer, Question, Review, ...)
 *        32 = a comment in schema.org microdata (itemtype Comment, UserComments)
 * Math becomes text in TeX, $...$ inline and $$...$$ for display math: <math> from its TeX annotation (MathML,
 * KaTeX), its alttext, or else converted from presentation MathML; MathJax 2 <script type="math/tex"> from its
 * content (its rendered spans are skipped); formula images from their alt text.
 * Subtrees of script, style, template, svg, iframe, object, embed, canvas, select, button,
 * textarea, input, head are not written, nor ruby annotations (rt, rp), the fallback text of audio, video and
 * noembed, datalist, and citation marks (<sup> with a link and only a number or a short bracketed label).
 */
#include <lexbor/html/html.h>
#include <lexbor/dom/dom.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct { unsigned char *p; size_t n, cap; int err; } buf_t;

static void put(buf_t *b, const void *d, size_t n) {
    if (b->err) return;
    if (b->n + n > b->cap) {
        size_t c = b->cap ? b->cap * 2 : 65536;
        while (c < b->n + n) c *= 2;
        unsigned char *q = realloc(b->p, c);
        if (!q) { b->err = 1; return; }
        b->p = q; b->cap = c;
    }
    memcpy(b->p + b->n, d, n);
    b->n += n;
}

static void put_u8(buf_t *b, unsigned char c) { put(b, &c, 1); }

static void put_str(buf_t *b, const unsigned char *s, size_t n) {
    uint32_t l = (uint32_t) n;
    put(b, &l, 4);
    if (n) put(b, s, n);
}

static int eq(const lxb_char_t *a, size_t n, const char *b) {
    size_t m = strlen(b);
    return n == m && memcmp(a, b, m) == 0;
}

static int skipped(const lxb_char_t *t, size_t n) {
    switch (n) {
    case 2: return eq(t, n, "rt") || eq(t, n, "rp");
    case 3: return eq(t, n, "svg");
    case 4: return eq(t, n, "head");
    case 5: return eq(t, n, "style") || eq(t, n, "embed") || eq(t, n, "input") || eq(t, n, "audio") || eq(t, n, "video");
    case 6: return eq(t, n, "script") || eq(t, n, "iframe") || eq(t, n, "object") || eq(t, n, "canvas")
                   || eq(t, n, "select") || eq(t, n, "button");
    case 7: return eq(t, n, "noembed");
    case 8: return eq(t, n, "template") || eq(t, n, "textarea") || eq(t, n, "datalist");
    default: return 0;
    }
}

static int has_ci(const lxb_char_t *s, size_t n, const char *pat) {
    size_t m = strlen(pat);
    for (size_t i = 0; i + m <= n; i++) {
        size_t j = 0;
        while (j < m) {
            lxb_char_t c = s[i + j];
            if (c >= 'A' && c <= 'Z') c += 32;
            if (c != (lxb_char_t) pat[j]) break;
            j++;
        }
        if (j == m) return 1;
    }
    return 0;
}

static int hidden_style(const lxb_char_t *s, size_t n) {
    /* remove spaces so "display : none" matches */
    lxb_char_t tmp[512];
    size_t k = 0;
    for (size_t i = 0; i < n && k < sizeof tmp; i++)
        if (s[i] != ' ' && s[i] != '\t' && s[i] != '\n' && s[i] != '\r') tmp[k++] = s[i];
    return has_ci(tmp, k, "display:none") || has_ci(tmp, k, "visibility:hidden");
}

/* font-size of an inline style without spaces: 0 = none given, 1 = zero, 2 = other */
static int font_size(const lxb_char_t *s, size_t n) {
    lxb_char_t tmp[512];
    size_t k = 0;
    for (size_t i = 0; i < n && k < sizeof tmp; i++)
        if (s[i] != ' ' && s[i] != '\t' && s[i] != '\n' && s[i] != '\r') tmp[k++] = s[i] | 0x20;
    for (size_t i = 0; i + 10 <= k; i++) {
        if (memcmp(tmp + i, "font-size:", 10) != 0) continue;
        size_t j = i + 10;
        while (j < k && (tmp[j] == '0' || tmp[j] == '.')) j++;
        if (j == i + 10) return 2;
        if (j < k && tmp[j] >= '1' && tmp[j] <= '9') return 2;
        return 1;
    }
    return 0;
}

/* text in font-size 0 is hidden (keyword stuffing), unless a descendant sets its own font size again
   (inline-block layouts set 0 on the row and the real size on each cell) */
static int zero_font(lxb_dom_element_t *el, const lxb_char_t *st, size_t sl) {
    if (font_size(st, sl) != 1) return 0;
    lxb_dom_node_t *root = lxb_dom_interface_node(el), *n = root->first_child;
    int seen = 0;
    while (n && seen < 5000) {
        seen++;
        if (n->type == LXB_DOM_NODE_TYPE_ELEMENT) {
            size_t l;
            const lxb_char_t *v = lxb_dom_element_get_attribute(lxb_dom_interface_element(n), (const lxb_char_t *) "style", 5, &l);
            if (v && l && font_size(v, l) == 2) return 0;
        }
        if (n->first_child) { n = n->first_child; continue; }
        while (n != root && !n->next) n = n->parent;
        if (n == root) break;
        n = n->next;
    }
    return 1;
}

static const lxb_char_t *attr(lxb_dom_element_t *el, const char *name, size_t *len) {
    const lxb_char_t *v = lxb_dom_element_get_attribute(el, (const lxb_char_t *) name, strlen(name), len);
    if (!v) *len = 0;
    return v;
}

/* schema.org types written by people: 1 = forum posts, questions and answers, reviews; 2 = comments */
static int post_type(const lxb_char_t *v, size_t n) {
    static const char *T[] = {"DiscussionForumPosting", "SocialMediaPosting", "/Answer", "/Question", "/Review", "/Comment",
                              "/UserComments", NULL};
    for (int k = 0; T[k]; k++) {
        size_t m = strlen(T[k]);
        for (size_t i = 0; i + m <= n; i++)
            if (memcmp(v + i, T[k], m) == 0 && (i + m == n || v[i + m] == ' ' || v[i + m] == '"')) return k < 5 ? 1 : 2;
    }
    return 0;
}

static void open_el(buf_t *b, lxb_dom_element_t *el, const lxb_char_t *name, size_t nlen) {
    size_t cl, il, rl, hl, al, sl;
    const lxb_char_t *c = attr(el, "class", &cl);
    const lxb_char_t *i = attr(el, "id", &il);
    const lxb_char_t *r = attr(el, "role", &rl);
    unsigned char flags = 0;
    if (nlen == 1 && name[0] == 'a' && attr(el, "href", &hl) != NULL) flags |= 1;
    if (lxb_dom_element_has_attribute(el, (const lxb_char_t *) "hidden", 6)) flags |= 2 | 4;
    /* 4 = deferred: content kept back until scripts run (hidden attribute of streamed React pages, noscript copies
       such as Discourse topics for crawlers); 2 = any hidden text */
    if (eq(name, nlen, "noscript")) flags |= 2 | 4;
    const lxb_char_t *ah = attr(el, "aria-hidden", &al);
    if (ah && eq(ah, al, "true")) flags |= 2;
    const lxb_char_t *st = attr(el, "style", &sl);
    if (st && sl && (hidden_style(st, sl) || zero_font(el, st, sl))) flags |= 2;
    for (lxb_dom_attr_t *at = lxb_dom_element_first_attribute(el); at; at = lxb_dom_element_next_attribute(at)) {
        size_t an = 0;
        const lxb_char_t *a = lxb_dom_attr_local_name(at, &an);
        if (an >= 7 && a[0] == 'd' && a[4] == '-' && (eq(a, an, "data-ad") || eq(a, an, "data-ad-slot")
            || eq(a, an, "data-advertisement") || eq(a, an, "data-text-ad"))) flags |= 8;
        else if (an == 8 && eq(a, an, "itemtype")) {
            size_t vl = 0;
            const lxb_char_t *v = lxb_dom_attr_value(at, &vl);
            int t = v ? post_type(v, vl) : 0;
            if (t) flags |= t == 1 ? 16 : 32;
        }
    }
    put_u8(b, 'O');
    put_str(b, name, nlen);
    put_str(b, c, cl);
    put_str(b, i, il);
    put_str(b, r, rl);
    put_u8(b, flags);
}

static int starts_ci(const lxb_char_t *s, size_t n, const char *pat) {
    size_t m = strlen(pat);
    if (n < m) return 0;
    for (size_t i = 0; i < m; i++) {
        lxb_char_t c = s[i];
        if (c >= 'A' && c <= 'Z') c += 32;
        if (c != (lxb_char_t) pat[i]) return 0;
    }
    return 1;
}

static int is_sp(lxb_char_t c) { return c == ' ' || c == '\n' || c == '\t' || c == '\r'; }

static void put_math(buf_t *b, const lxb_char_t *tex, size_t n, int display) {
    while (n && is_sp(*tex)) { tex++; n--; }
    while (n && is_sp(tex[n - 1])) n--;
    /* one form for all sources: no $ delimiters, no {\displaystyle ...} wrapper (Wikipedia) */
    while (n >= 2 && tex[0] == '$' && tex[n - 1] == '$') { tex++; n -= 2; }
    if (n >= 2 && tex[0] == '\\' && (tex[1] == '(' || tex[1] == '[') && tex[n - 2] == '\\'
        && (tex[n - 1] == ')' || tex[n - 1] == ']')) { tex += 2; n -= 4; }
    for (int k = 0; k < 2; k++) {
        const char *w = k ? "{\\textstyle" : "{\\displaystyle";
        size_t wl = strlen(w);
        if (n > wl + 1 && memcmp(tex, w, wl) == 0 && tex[n - 1] == '}') {
            tex += wl; n -= wl + 1;
            if (k == 0) display = display ? 1 : 0;
        }
    }
    while (n && is_sp(*tex)) { tex++; n--; }
    while (n && is_sp(tex[n - 1])) n--;
    if (!n) return;
    /* macro definitions (MathJax preambles) are not content */
    if (starts_ci(tex, n, "\\newcommand") || starts_ci(tex, n, "\\renewcommand") || starts_ci(tex, n, "\\def\\")
        || starts_ci(tex, n, "\\declaremathoperator")) return;
    const char *d = display ? "$$" : "$";
    size_t dl = display ? 2 : 1;
    uint32_t l = (uint32_t) (n + 2 * dl + 2);
    put_u8(b, 'T');
    put(b, &l, 4);
    put(b, " ", 1); put(b, d, dl); put(b, tex, n); put(b, d, dl); put(b, " ", 1);
}


/* a class token that starts with pat (case-sensitive) */
static int tok_prefix(const lxb_char_t *c, size_t n, const char *pat) {
    size_t m = strlen(pat);
    for (size_t i = 0; i < n; i++) {
        if (i > 0 && !is_sp(c[i - 1])) continue;
        if (i + m <= n && memcmp(c + i, pat, m) == 0) return 1;
    }
    return 0;
}

/* a class token equal to pat (ASCII case-insensitive) */
static int tok_eq(const lxb_char_t *c, size_t n, const char *pat) {
    size_t m = strlen(pat), i = 0;
    while (i < n) {
        while (i < n && is_sp(c[i])) i++;
        size_t j = i;
        while (j < n && !is_sp(c[j])) j++;
        if (j - i == m && starts_ci(c + i, m, pat)) return 1;
        i = j;
    }
    return 0;
}

/* an image of a formula whose alt text is its TeX (WordPress LaTeX, CodeCogs, Wikipedia fallback images) */
static int math_img(lxb_dom_element_t *el, int *display) {
    size_t cl = 0, sl = 0, al = 0;
    const lxb_char_t *c = attr(el, "class", &cl), *src = attr(el, "src", &sl), *alt = attr(el, "alt", &al);
    if (!alt || !al) return 0;
    /* a formula renderer as the image source: its alt text is the TeX */
    int src_hit = src && (has_ci(src, sl, "latex.php") || has_ci(src, sl, "codecogs") || has_ci(src, sl, "mathtex")
                          || has_ci(src, sl, "mimetex") || has_ci(src, sl, "cht=tx") || has_ci(src, sl, "/math/render")
                          || has_ci(src, sl, "wp.com/latex") || has_ci(src, sl, "tex2img"));
    /* or a class made for formula images */
    int cls_hit = c && (has_ci(c, cl, "latex") || has_ci(c, cl, "mwe-math-fallback") || tok_eq(c, cl, "tex")
                        || tok_eq(c, cl, "math") || tok_eq(c, cl, "mathtex") || tok_eq(c, cl, "equation")
                        || tok_eq(c, cl, "formula"));
    if (!src_hit && !cls_hit) return 0;
    /* from a class alone, the alt text must look like TeX */
    int sym = 0;
    for (size_t i = 0; i < al; i++) {
        lxb_char_t ch = alt[i];
        if (ch == '\\' || ch == '^' || ch == '_' || ch == '=' || ch == '{' || ch == '+' || ch == '<' || ch == '>') sym++;
    }
    if (!sym && !src_hit) return 0;
    *display = c && (has_ci(c, cl, "display") || has_ci(c, cl, "block"));
    return 1;
}

/* ---- Presentation MathML to TeX, for <math> without a TeX annotation or alttext ---- */

static const char *SYM[][2] = {
    {"α","\\alpha"},{"β","\\beta"},{"γ","\\gamma"},{"δ","\\delta"},{"ε","\\varepsilon"},{"ϵ","\\epsilon"},
    {"ζ","\\zeta"},{"η","\\eta"},{"θ","\\theta"},{"ϑ","\\vartheta"},{"ι","\\iota"},{"κ","\\kappa"},
    {"λ","\\lambda"},{"μ","\\mu"},{"ν","\\nu"},{"ξ","\\xi"},{"π","\\pi"},{"ρ","\\rho"},{"σ","\\sigma"},
    {"ς","\\varsigma"},{"τ","\\tau"},{"υ","\\upsilon"},{"φ","\\phi"},{"ϕ","\\phi"},{"χ","\\chi"},
    {"ψ","\\psi"},{"ω","\\omega"},{"Γ","\\Gamma"},{"Δ","\\Delta"},{"Θ","\\Theta"},{"Λ","\\Lambda"},
    {"Ξ","\\Xi"},{"Π","\\Pi"},{"Σ","\\Sigma"},{"Υ","\\Upsilon"},{"Φ","\\Phi"},{"Ψ","\\Psi"},{"Ω","\\Omega"},
    {"×","\\times"},{"·","\\cdot"},{"⋅","\\cdot"},{"∙","\\cdot"},{"÷","\\div"},{"±","\\pm"},{"∓","\\mp"},
    {"≤","\\leq"},{"≥","\\geq"},{"≦","\\leq"},{"≧","\\geq"},{"≠","\\neq"},{"≈","\\approx"},{"≡","\\equiv"},
    {"∼","\\sim"},{"≃","\\simeq"},{"≅","\\cong"},{"∝","\\propto"},{"≪","\\ll"},{"≫","\\gg"},
    {"→","\\to"},{"←","\\leftarrow"},{"↔","\\leftrightarrow"},{"⇒","\\Rightarrow"},{"⇐","\\Leftarrow"},
    {"⇔","\\Leftrightarrow"},{"⟹","\\implies"},{"⟺","\\iff"},{"↦","\\mapsto"},{"↑","\\uparrow"},
    {"↓","\\downarrow"},{"∞","\\infty"},{"∑","\\sum"},{"∏","\\prod"},{"∐","\\coprod"},{"∫","\\int"},
    {"∬","\\iint"},{"∭","\\iiint"},{"∮","\\oint"},{"∂","\\partial"},{"∇","\\nabla"},{"∈","\\in"},
    {"∉","\\notin"},{"∋","\\ni"},{"⊂","\\subset"},{"⊆","\\subseteq"},{"⊃","\\supset"},{"⊇","\\supseteq"},
    {"∪","\\cup"},{"∩","\\cap"},{"⋃","\\bigcup"},{"⋂","\\bigcap"},{"∅","\\emptyset"},{"∀","\\forall"},
    {"∃","\\exists"},{"∄","\\nexists"},{"¬","\\neg"},{"∧","\\land"},{"∨","\\lor"},{"⊕","\\oplus"},
    {"⊗","\\otimes"},{"∘","\\circ"},{"∗","\\ast"},{"⋆","\\star"},{"−","-"},{"′","'"},{"″","''"},
    {"…","\\ldots"},{"⋯","\\cdots"},{"⋮","\\vdots"},{"⋱","\\ddots"},{"⟨","\\langle"},{"⟩","\\rangle"},
    {"〈","\\langle"},{"〉","\\rangle"},{"‖","\\|"},{"∣","|"},{"⌊","\\lfloor"},{"⌋","\\rfloor"},
    {"⌈","\\lceil"},{"⌉","\\rceil"},{"°","^\\circ"},{"ℝ","\\mathbb{R}"},{"ℕ","\\mathbb{N}"},
    {"ℤ","\\mathbb{Z}"},{"ℚ","\\mathbb{Q}"},{"ℂ","\\mathbb{C}"},{"ℓ","\\ell"},{"ℏ","\\hbar"},
    {"ħ","\\hbar"},{"ℵ","\\aleph"},{"⊥","\\perp"},{"∥","\\parallel"},{"∠","\\angle"},{"△","\\triangle"},
    {"√","\\surd"},{"∴","\\therefore"},{"∵","\\because"},{"⊢","\\vdash"},{"⊨","\\models"},
    {"\xe2\x81\xa1",""},{"\xe2\x81\xa2",""},{"\xe2\x81\xa3",""},{"\xe2\x81\xa4",""},{"\xc2\xa0"," "},
    {"{","\\{"},{"}","\\}"},{"%","\\%"},{"#","\\#"},{"&","\\&"},{"_","\\_"},{"$","\\$"},
};
static const char *FUNCS[] = {"sin","cos","tan","cot","sec","csc","arcsin","arccos","arctan","sinh","cosh",
    "tanh","coth","log","ln","lg","exp","lim","liminf","limsup","max","min","sup","inf","det","dim","ker",
    "deg","gcd","arg","Pr","hom",NULL};

/* append TeX, with a space between a control word and a following letter */
static void app(buf_t *o, const char *s, size_t n) {
    if (!n) return;
    unsigned char c0 = (unsigned char) s[0];
    if (o->n && ((c0 >= 'a' && c0 <= 'z') || (c0 >= 'A' && c0 <= 'Z'))) {
        size_t i = o->n;
        while (i > 0 && ((o->p[i - 1] >= 'a' && o->p[i - 1] <= 'z') || (o->p[i - 1] >= 'A' && o->p[i - 1] <= 'Z'))) i--;
        if (i > 0 && i < o->n && o->p[i - 1] == '\\') put(o, " ", 1);
    }
    put(o, s, n);
}
static void apps(buf_t *o, const char *s) { app(o, s, strlen(s)); }

/* token text with symbols mapped to TeX */
static void tok(buf_t *o, const lxb_char_t *t, size_t n) {
    size_t i = 0;
    while (i < n) {
        int hit = 0;
        for (size_t k = 0; k < sizeof SYM / sizeof SYM[0]; k++) {
            size_t sl = strlen(SYM[k][0]);
            if (i + sl <= n && memcmp(t + i, SYM[k][0], sl) == 0) { apps(o, SYM[k][1]); i += sl; hit = 1; break; }
        }
        if (hit) continue;
        if (is_sp(t[i])) { i++; continue; }
        app(o, (const char *) t + i, 1);
        i++;
    }
}

static const lxb_char_t *tag(lxb_dom_node_t *n, size_t *l) {
    return lxb_dom_element_local_name(lxb_dom_interface_element(n), l);
}

static lxb_dom_node_t *kid(lxb_dom_node_t *n, int idx) {
    for (lxb_dom_node_t *c = n->first_child; c; c = c->next)
        if (c->type == LXB_DOM_NODE_TYPE_ELEMENT && idx-- == 0) return c;
    return NULL;
}

static void mml(buf_t *o, lxb_dom_node_t *n, int depth);

static void kids(buf_t *o, lxb_dom_node_t *n, int depth) {
    for (lxb_dom_node_t *c = n->first_child; c; c = c->next)
        if (c->type == LXB_DOM_NODE_TYPE_ELEMENT) mml(o, c, depth + 1);
}

/* one argument: braces unless it is a single character or a single control word */
static void arg(buf_t *o, lxb_dom_node_t *n, int depth, int braces) {
    buf_t t = {0};
    if (n) mml(&t, n, depth + 1);
    int simple = t.n == 1;
    if (!simple && t.n > 1 && t.p[0] == '\\') {
        simple = 1;
        for (size_t i = 1; i < t.n; i++)
            if (!((t.p[i] >= 'a' && t.p[i] <= 'z') || (t.p[i] >= 'A' && t.p[i] <= 'Z'))) { simple = 0; break; }
    }
    if (!simple && t.n > 1 && (t.p[0] & 0xC0) == 0xC0) {      /* one UTF-8 character */
        size_t cl = (t.p[0] & 0xE0) == 0xC0 ? 2 : (t.p[0] & 0xF0) == 0xE0 ? 3 : 4;
        simple = t.n == cl;
    }
    if (braces || !simple) { put(o, "{", 1); put(o, t.p, t.n); put(o, "}", 1); }
    else app(o, (const char *) t.p, t.n);
    free(t.p);
}

static int big_op(lxb_dom_node_t *n) {
    size_t l = 0;
    if (!n) return 0;
    const lxb_char_t *nm = tag(n, &l);
    if (!eq(nm, l, "mo")) return 0;
    size_t tl = 0;
    lxb_char_t *t = lxb_dom_node_text_content(n, &tl);
    int r = 0;
    if (t) {
        const char *ops[] = {"∑","∏","∐","∫","∬","∭","∮","⋃","⋂","lim","max","min","sup","inf",NULL};
        for (int i = 0; ops[i]; i++) if (has_ci(t, tl, ops[i])) r = 1;
        lxb_dom_document_destroy_text(n->owner_document, t);
    }
    return r;
}

static void mml(buf_t *o, lxb_dom_node_t *n, int depth) {
    if (depth > 64) return;
    size_t nl = 0;
    const lxb_char_t *name = tag(n, &nl);
    lxb_dom_element_t *el = lxb_dom_interface_element(n);
    if (eq(name, nl, "mi") || eq(name, nl, "mn") || eq(name, nl, "mo") || eq(name, nl, "mtext") || eq(name, nl, "ms")) {
        size_t tl = 0;
        lxb_char_t *t = lxb_dom_node_text_content(n, &tl);
        if (!t) return;
        const lxb_char_t *s = t;
        size_t sl = tl;
        while (sl && is_sp(*s)) { s++; sl--; }
        while (sl && is_sp(s[sl - 1])) sl--;
        if (eq(name, nl, "mtext")) {
            if (sl) { apps(o, "\\text{"); put(o, s, sl); put(o, "}", 1); } else if (tl) put(o, "\\ ", 2);
        } else if (eq(name, nl, "mi") && sl > 1 && (s[0] & 0x80) == 0) {
            int f = 0;
            for (int i = 0; FUNCS[i]; i++) if (eq(s, sl, FUNCS[i])) { put(o, "\\", 1); app(o, FUNCS[i], sl); f = 1; break; }
            if (!f) { apps(o, "\\mathrm{"); tok(o, s, sl); put(o, "}", 1); }
        } else if (eq(name, nl, "mo") && sl > 1 && (s[0] & 0x80) == 0 && s[0] != '\\') {
            int f = 0;
            for (int i = 0; FUNCS[i]; i++) if (eq(s, sl, FUNCS[i])) { put(o, "\\", 1); app(o, FUNCS[i], sl); f = 1; break; }
            if (!f) tok(o, s, sl);
        } else {
            tok(o, s, sl);
        }
        lxb_dom_document_destroy_text(n->owner_document, t);
    } else if (eq(name, nl, "mfrac")) {
        size_t ll = 0;
        const lxb_char_t *lt = attr(el, "linethickness", &ll);
        apps(o, lt && (eq(lt, ll, "0") || eq(lt, ll, "0px")) ? "\\binom" : "\\frac");
        arg(o, kid(n, 0), depth, 1); arg(o, kid(n, 1), depth, 1);
    } else if (eq(name, nl, "msqrt")) {
        apps(o, "\\sqrt{"); kids(o, n, depth); put(o, "}", 1);
    } else if (eq(name, nl, "mroot")) {
        apps(o, "\\sqrt["); { buf_t t = {0}; if (kid(n, 1)) mml(&t, kid(n, 1), depth + 1); put(o, t.p, t.n); free(t.p); }
        put(o, "]", 1); arg(o, kid(n, 0), depth, 1);
    } else if (eq(name, nl, "msup") || eq(name, nl, "msub") || eq(name, nl, "msubsup")
               || eq(name, nl, "munder") || eq(name, nl, "mover") || eq(name, nl, "munderover")) {
        lxb_dom_node_t *base = kid(n, 0), *a = kid(n, 1), *b = kid(n, 2);
        int under = name[1] == 'u' && name[2] == 'n';          /* munder, munderover */
        int over = eq(name, nl, "mover");
        if ((under || over) && !big_op(base)) {
            /* accents and labels over or under a base */
            const char *acc = NULL;
            lxb_dom_node_t *mark = over ? a : (eq(name, nl, "munder") ? a : NULL);
            if (mark) {
                size_t tl = 0;
                lxb_char_t *t = lxb_dom_node_text_content(mark, &tl);
                if (t) {
                    const char *m[][2] = {{"^","\\hat"},{"ˆ","\\hat"},{"~","\\tilde"},{"˜","\\tilde"},
                        {"¯","\\bar"},{"‾","\\overline"},{"_","\\underline"},{"→","\\vec"},{"⃗","\\vec"},
                        {"˙","\\dot"},{"¨","\\ddot"},{"⏞","\\overbrace"},{"⏟","\\underbrace"},{"̲","\\underline"}};
                    for (size_t k = 0; k < sizeof m / sizeof m[0]; k++) if (eq(t, tl, m[k][0])) acc = m[k][1];
                    lxb_dom_document_destroy_text(n->owner_document, t);
                }
            }
            if (acc) { apps(o, acc); arg(o, base, depth, 1); }
            else if (eq(name, nl, "munderover")) {
                apps(o, "\\underset"); arg(o, a, depth, 1); apps(o, "{\\overset"); arg(o, b, depth, 1);
                arg(o, base, depth, 1); put(o, "}", 1);
            } else { apps(o, over ? "\\overset" : "\\underset"); arg(o, a, depth, 1); arg(o, base, depth, 1); }
        } else {
            arg(o, base, depth, 0);
            if (eq(name, nl, "msup") || over) { put(o, "^", 1); arg(o, a, depth, 0); }
            else if (eq(name, nl, "msub") || eq(name, nl, "munder")) { put(o, "_", 1); arg(o, a, depth, 0); }
            else { put(o, "_", 1); arg(o, a, depth, 0); put(o, "^", 1); arg(o, b, depth, 0); }
        }
    } else if (eq(name, nl, "mfenced")) {
        size_t ol = 0, cl = 0, sl = 0;
        const lxb_char_t *op = attr(el, "open", &ol), *cp = attr(el, "close", &cl), *sp = attr(el, "separators", &sl);
        if (op) tok(o, op, ol); else put(o, "(", 1);
        int i = 0;
        for (lxb_dom_node_t *c = n->first_child; c; c = c->next) {
            if (c->type != LXB_DOM_NODE_TYPE_ELEMENT) continue;
            if (i++) { if (sp) { if (sl) put(o, sp, 1); } else put(o, ",", 1); }
            mml(o, c, depth + 1);
        }
        if (cp) tok(o, cp, cl); else put(o, ")", 1);
    } else if (eq(name, nl, "mtable")) {
        apps(o, "\\begin{matrix}");
        int r = 0;
        for (lxb_dom_node_t *row = n->first_child; row; row = row->next) {
            if (row->type != LXB_DOM_NODE_TYPE_ELEMENT) continue;
            size_t rl = 0;
            const lxb_char_t *rn = tag(row, &rl);
            if (r++) apps(o, " \\\\ ");
            int c = 0, lab = eq(rn, rl, "mlabeledtr");
            for (lxb_dom_node_t *cell = row->first_child; cell; cell = cell->next) {
                if (cell->type != LXB_DOM_NODE_TYPE_ELEMENT) continue;
                if (lab) { lab = 0; continue; }
                if (c++) apps(o, " & ");
                mml(o, cell, depth + 1);
            }
        }
        apps(o, "\\end{matrix}");
    } else if (eq(name, nl, "mspace")) {
        put(o, " ", 1);
    } else if (eq(name, nl, "mphantom") || eq(name, nl, "annotation") || eq(name, nl, "annotation-xml")
               || eq(name, nl, "mprescripts") || eq(name, nl, "none")) {
        return;
    } else if (eq(name, nl, "semantics")) {
        lxb_dom_node_t *c = kid(n, 0);
        if (c) mml(o, c, depth + 1);
    } else {
        kids(o, n, depth);      /* math, mrow, mstyle, mpadded, menclose, merror, unknown */
    }
}

/* <math>: the TeX annotation if there is one, else alttext */
static void math_el(buf_t *b, lxb_dom_node_t *m) {
    lxb_dom_element_t *me = lxb_dom_interface_element(m);
    size_t dl = 0;
    const lxb_char_t *disp = attr(me, "display", &dl);
    int display = disp && eq(disp, dl, "block");
    if (!display && (disp = attr(me, "mode", &dl)) && eq(disp, dl, "display")) display = 1;
    lxb_dom_node_t *n = m->first_child;
    while (n && n != m) {
        if (n->type == LXB_DOM_NODE_TYPE_ELEMENT) {
            size_t nl = 0, el = 0;
            lxb_dom_element_t *e = lxb_dom_interface_element(n);
            const lxb_char_t *name = lxb_dom_element_local_name(e, &nl);
            const lxb_char_t *enc = attr(e, "encoding", &el);
            if (eq(name, nl, "annotation") && enc && has_ci(enc, el, "tex")) {
                size_t tl = 0;
                lxb_char_t *t = lxb_dom_node_text_content(n, &tl);
                if (t) {
                    put_math(b, t, tl, display);
                    lxb_dom_document_destroy_text(n->owner_document, t);
                }
                return;
            }
        }
        if (n->first_child) { n = n->first_child; continue; }
        while (n && n != m && !n->next) n = n->parent;
        if (n && n != m) n = n->next;
    }
    size_t al = 0;
    const lxb_char_t *alt = attr(me, "alttext", &al);
    if (alt && al) { put_math(b, alt, al, display); return; }
    buf_t t = {0};
    kids(&t, m, 0);
    if (t.n && !t.err) put_math(b, t.p, t.n, display);
    free(t.p);
}

/* <sup><a href="#cite_note-1">[1]</a></sup>: a citation mark. Its text is a number, numbers with commas or dashes,
   or a short label in brackets ("[a]", "[note 2]"); the mark would glue onto the word before it ("TEL1" + "1"). */
static int cite_sup(lxb_dom_node_t *n) {
    int links = 0;
    for (lxb_dom_node_t *c = n->first_child; c; c = c->next) {
        if (c->type == LXB_DOM_NODE_TYPE_ELEMENT) {
            size_t l = 0;
            const lxb_char_t *t = lxb_dom_element_local_name(lxb_dom_interface_element(c), &l);
            if (!eq(t, l, "a")) return 0;
            links++;
        }
    }
    if (!links) return 0;
    size_t tl = 0;
    lxb_char_t *t = lxb_dom_node_text_content(n, &tl);
    if (!t) return 0;
    size_t a = 0, b = tl;
    while (a < b && is_sp(t[a])) a++;
    while (b > a && is_sp(t[b - 1])) b--;
    int ok = b > a && b - a <= 12;
    int br = ok && t[a] == '[' && t[b - 1] == ']';
    int digits = 0;
    for (size_t i = a; ok && i < b; i++) {
        lxb_char_t c = t[i];
        if (c >= '0' && c <= '9') digits++;
        else if (c == ',' || c == '-' || c == ' ' || c == '[' || c == ']') {}
        else if (br && ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'))) {}
        else ok = 0;
    }
    if (ok && !br && !digits) ok = 0;
    lxb_dom_document_destroy_text(n->owner_document, t);
    return ok;
}

int elek_parse(const unsigned char *html, size_t len, unsigned char **out, size_t *out_len) {
    *out = NULL; *out_len = 0;
    lxb_html_document_t *doc = lxb_html_document_create();
    if (!doc) return -1;
    if (lxb_html_document_parse(doc, html, len) != LXB_STATUS_OK) {
        lxb_html_document_destroy(doc);
        return -2;
    }
    buf_t b = {0};
    size_t tl = 0;
    const lxb_char_t *title = lxb_html_document_title(doc, &tl);
    if (title && tl) { put_u8(&b, 'H'); put_str(&b, title, tl); }

    /* JSON-LD scripts in the head */
    lxb_dom_node_t *hd = (lxb_dom_node_t *) lxb_html_document_head_element(doc);
    for (lxb_dom_node_t *h = hd ? hd->first_child : NULL; h; ) {
        if (h->type == LXB_DOM_NODE_TYPE_ELEMENT) {
            size_t hl = 0, tyl = 0;
            lxb_dom_element_t *el = lxb_dom_interface_element(h);
            const lxb_char_t *name = lxb_dom_element_local_name(el, &hl);
            const lxb_char_t *ty = attr(el, "type", &tyl);
            if (eq(name, hl, "script") && ty && starts_ci(ty, tyl, "application/ld+json")) {
                size_t jl = 0;
                lxb_char_t *t = lxb_dom_node_text_content(h, &jl);
                if (t) {
                    put_u8(&b, 'J');
                    put_str(&b, t, jl);
                    lxb_dom_document_destroy_text(h->owner_document, t);
                }
            } else if (h->first_child && !eq(name, hl, "script") && !eq(name, hl, "style")) {
                h = h->first_child;
                continue;
            }
        }
        while (h && h != hd && !h->next) h = h->parent;
        h = (h && h != hd) ? h->next : NULL;
    }

    lxb_dom_node_t *root = (lxb_dom_node_t *) lxb_html_document_body_element(doc);
    if (!root) root = lxb_dom_document_root(&doc->dom_document);
    lxb_dom_node_t *n = root ? root->first_child : NULL;
    while (n) {
        int descend = 0;
        if (n->type == LXB_DOM_NODE_TYPE_ELEMENT) {
            size_t nl = 0;
            lxb_dom_element_t *el = lxb_dom_interface_element(n);
            const lxb_char_t *name = lxb_dom_element_local_name(el, &nl);
            size_t tyl = 0, cll = 0;
            const lxb_char_t *ty = NULL, *cls = NULL;
            int disp = 0;
            if (eq(name, nl, "math")) {
                math_el(&b, n);
            } else if (eq(name, nl, "script") && (ty = attr(el, "type", &tyl)) && starts_ci(ty, tyl, "application/ld+json")) {
                size_t jl = 0;
                lxb_char_t *t = lxb_dom_node_text_content(n, &jl);
                if (t) {
                    put_u8(&b, 'J');
                    put_str(&b, t, jl);
                    lxb_dom_document_destroy_text(n->owner_document, t);
                }
            } else if (eq(name, nl, "script") && (ty = attr(el, "type", &tyl)) && starts_ci(ty, tyl, "math/tex")) {
                size_t tl = 0;
                lxb_char_t *t = lxb_dom_node_text_content(n, &tl);
                if (t) {
                    put_math(&b, t, tl, has_ci(ty, tyl, "display"));
                    lxb_dom_document_destroy_text(n->owner_document, t);
                }
            } else if (eq(name, nl, "img") && math_img(el, &disp)) {
                size_t al = 0;
                const lxb_char_t *alt = attr(el, "alt", &al);
                put_math(&b, alt, al, disp);
            } else if ((cls = attr(el, "class", &cll)) && (tok_prefix(cls, cll, "MathJax") || tok_prefix(cls, cll, "MJX_Assistive"))) {
                /* MathJax 2 output next to its <script type="math/tex"> source: the source is used */
            } else if (eq(name, nl, "sup") && cite_sup(n)) {
                /* citation mark: not written */
            } else if (!skipped(name, nl)) {
                open_el(&b, el, name, nl);
                if (n->first_child) descend = 1;
                else put_u8(&b, 'C');
            }
        } else if (n->type == LXB_DOM_NODE_TYPE_TEXT) {
            lxb_dom_text_t *t = lxb_dom_interface_text(n);
            if (t->char_data.data.length) {
                put_u8(&b, 'T');
                put_str(&b, t->char_data.data.data, t->char_data.data.length);
            }
        }
        if (descend) { n = n->first_child; continue; }
        while (n && n != root && !n->next) {
            n = n->parent;
            if (n == root) { n = NULL; break; }
            put_u8(&b, 'C');
        }
        if (n) n = n->next;
    }
    lxb_html_document_destroy(doc);
    if (b.err) { free(b.p); return -3; }
    *out = b.p; *out_len = b.n;
    return 0;
}

void elek_free(unsigned char *p) { free(p); }
