/* Lexbor shim: parse one HTML document and write a flat event stream for the Rust side.
 *
 * Events (little-endian u32 lengths):
 *   'H' str          document title
 *   'O' str str str str u8   element open: tag, class, id, role, flags
 *   'C'              element close
 *   'T' str          text node
 * flags: 1 = <a> with href, 2 = hidden (hidden attribute, aria-hidden=true, display:none, visibility:hidden)
 * Subtrees of script, style, noscript, template, svg, math, iframe, object, embed, canvas, select, button,
 * textarea, input, head are not written.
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
    case 3: return eq(t, n, "svg");
    case 4: return eq(t, n, "math") || eq(t, n, "head");
    case 5: return eq(t, n, "style") || eq(t, n, "embed") || eq(t, n, "input");
    case 6: return eq(t, n, "script") || eq(t, n, "iframe") || eq(t, n, "object") || eq(t, n, "canvas")
                   || eq(t, n, "select") || eq(t, n, "button");
    case 8: return eq(t, n, "noscript") || eq(t, n, "template") || eq(t, n, "textarea");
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

static const lxb_char_t *attr(lxb_dom_element_t *el, const char *name, size_t *len) {
    const lxb_char_t *v = lxb_dom_element_get_attribute(el, (const lxb_char_t *) name, strlen(name), len);
    if (!v) *len = 0;
    return v;
}

static void open_el(buf_t *b, lxb_dom_element_t *el, const lxb_char_t *name, size_t nlen) {
    size_t cl, il, rl, hl, al, sl;
    const lxb_char_t *c = attr(el, "class", &cl);
    const lxb_char_t *i = attr(el, "id", &il);
    const lxb_char_t *r = attr(el, "role", &rl);
    unsigned char flags = 0;
    if (nlen == 1 && name[0] == 'a' && attr(el, "href", &hl) != NULL) flags |= 1;
    if (lxb_dom_element_has_attribute(el, (const lxb_char_t *) "hidden", 6)) flags |= 2;
    const lxb_char_t *ah = attr(el, "aria-hidden", &al);
    if (ah && eq(ah, al, "true")) flags |= 2;
    const lxb_char_t *st = attr(el, "style", &sl);
    if (st && sl && hidden_style(st, sl)) flags |= 2;
    put_u8(b, 'O');
    put_str(b, name, nlen);
    put_str(b, c, cl);
    put_str(b, i, il);
    put_str(b, r, rl);
    put_u8(b, flags);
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

    lxb_dom_node_t *root = (lxb_dom_node_t *) lxb_html_document_body_element(doc);
    if (!root) root = lxb_dom_document_root(&doc->dom_document);
    lxb_dom_node_t *n = root ? root->first_child : NULL;
    while (n) {
        int descend = 0;
        if (n->type == LXB_DOM_NODE_TYPE_ELEMENT) {
            size_t nl = 0;
            lxb_dom_element_t *el = lxb_dom_interface_element(n);
            const lxb_char_t *name = lxb_dom_element_local_name(el, &nl);
            if (!skipped(name, nl)) {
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
