//! Lexbor through the C shim (src/shim.c): one call parses a document and returns a flat event stream.

use std::os::raw::{c_int, c_uchar};

extern "C" {
    fn elek_parse(html: *const c_uchar, len: usize, out: *mut *mut c_uchar, out_len: *mut usize) -> c_int;
    fn elek_free(p: *mut c_uchar);
}

/// One parse result; the buffer is owned by C and freed on drop.
pub struct Events {
    ptr: *mut c_uchar,
    len: usize,
}

unsafe impl Send for Events {}

impl Drop for Events {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { elek_free(self.ptr) }
        }
    }
}

pub enum Ev<'a> {
    Title(&'a [u8]),
    Open { tag: &'a [u8], class: &'a [u8], id: &'a [u8], role: &'a [u8], link: bool, hidden: bool, deferred: bool, ad: bool, post: bool, citem: bool },
    Close,
    Text(&'a [u8]),
    /// JSON-LD script
    Json(&'a [u8]),
}

pub fn parse(html: &[u8]) -> Option<Events> {
    let mut out: *mut c_uchar = std::ptr::null_mut();
    let mut n: usize = 0;
    let rc = unsafe { elek_parse(html.as_ptr(), html.len(), &mut out, &mut n) };
    if rc != 0 {
        return None;
    }
    Some(Events { ptr: out, len: n })
}

impl Events {
    fn bytes(&self) -> &[u8] {
        if self.ptr.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    pub fn iter(&self) -> EvIter<'_> {
        EvIter { b: self.bytes(), i: 0 }
    }
}

pub struct EvIter<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> EvIter<'a> {
    fn s(&mut self) -> &'a [u8] {
        let l = u32::from_le_bytes(self.b[self.i..self.i + 4].try_into().unwrap()) as usize;
        self.i += 4;
        let r = &self.b[self.i..self.i + l];
        self.i += l;
        r
    }
}

impl<'a> Iterator for EvIter<'a> {
    type Item = Ev<'a>;
    fn next(&mut self) -> Option<Ev<'a>> {
        if self.i >= self.b.len() {
            return None;
        }
        let k = self.b[self.i];
        self.i += 1;
        Some(match k {
            b'H' => Ev::Title(self.s()),
            b'T' => Ev::Text(self.s()),
            b'J' => Ev::Json(self.s()),
            b'C' => Ev::Close,
            _ => {
                let tag = self.s();
                let class = self.s();
                let id = self.s();
                let role = self.s();
                let f = self.b[self.i];
                self.i += 1;
                Ev::Open { tag, class, id, role, link: f & 1 != 0, hidden: f & 2 != 0, deferred: f & 4 != 0, ad: f & 8 != 0, post: f & 16 != 0, citem: f & 32 != 0 }
            }
        })
    }
}
