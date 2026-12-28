// SPDX-License-Identifier: GPL-3.0-only
//! Deep validation of a linked class: everything the runtime reads without
//! checking again.

use crate::bytecode::{constant_fits, walk_code};
use crate::classfile::{
    be16, body_entry_len, check_utf8, is_methodref, TAG_CLASS, TAG_DOUBLE, TAG_DYNAMIC,
    TAG_FIELDREF, TAG_INVOKE_DYNAMIC, TAG_LONG, TAG_METHOD_HANDLE, TAG_METHOD_TYPE, TAG_STRING,
};
use crate::descriptor::count_args;
use crate::error::LinkError;
use crate::hash::{name_hash, sig_hash};
use crate::layout::{
    field_kind, hdr, kind_slots, mref_flags, FieldInfo, Linked, MethodInfo, CODE_PREAMBLE,
    HEADER_WORDS, MAX_OWN_SLOTS, M_EXC, M_LNT,
};

/// Turns a missing part into the table word that names it.
fn at_word<T>(v: Option<T>, word: usize) -> Result<T, LinkError> {
    v.ok_or(LinkError::BadOffset { word: word as u16 })
}

/// The table word `word` must hold what the rest says it does.
fn agree(ok: bool, word: usize) -> Result<(), LinkError> {
    if ok {
        Ok(())
    } else {
        Err(LinkError::WordMismatch { word: word as u16 })
    }
}

impl<'a> Linked<'a> {
    /// Check everything the runtime takes on trust: every ref names a pool
    /// entry and every name the runtime decodes is UTF-8; every hash, slot,
    /// kind and argument count is what the name or descriptor beside it
    /// derives to; every descriptor is the one its constant-pool entry owns;
    /// every offset, code range and side table lies in the body; every
    /// method's bytecode passes [`crate::bytecode::check_code`]; and every
    /// constant-pool index in bytecode, an exception table or a bootstrap
    /// entry names an entry of a kind that may stand there.
    ///
    /// No allocation; O(table words + body bytes). Run once per class when a
    /// set is built, embedded or installed: the runtime then trusts the
    /// table. The words that name something in the section are the section's
    /// to check ([`crate::ClassSection::validate`]).
    pub fn validate(&self) -> Result<(), LinkError> {
        let l = &self.link;
        agree(l.body_len() == self.body.len(), hdr::BODY_LEN)?;
        self.validate_class()?;
        self.validate_constants()?;
        self.validate_bootstraps()?;
        self.validate_fields()?;
        for (i, m) in l.methods().iter().enumerate() {
            self.validate_method(i, m)?;
        }
        Ok(())
    }

    /// The name `r`, which must be a UTF-8 pool entry; `word` holds it.
    fn name_ref(&self, r: u16, word: usize) -> Result<&'a [u8], LinkError> {
        let b = at_word(self.link.utf8_ref(r as usize), word)?;
        check_utf8(b, word)?;
        Ok(b)
    }

    /// The same for a class name, which is never empty: ref 0, the pool's
    /// empty string, is how "no superclass" is spelled.
    fn class_ref(&self, r: u16, word: usize) -> Result<&'a [u8], LinkError> {
        let b = self.name_ref(r, word)?;
        agree(!b.is_empty(), word)?;
        Ok(b)
    }

    fn validate_class(&self) -> Result<(), LinkError> {
        let l = &self.link;
        let name = self.class_ref(l.name_ref() as u16, hdr::NAME_REF)?;
        agree(l.name_hash() == name_hash(name), hdr::NAME_HASH)?;
        let super_hash = match l.super_ref() {
            0 => 0,
            r => name_hash(self.class_ref(r as u16, hdr::SUPER_REF)?),
        };
        agree(l.super_hash() == super_hash, hdr::SUPER_HASH)?;
        at_word(l.utf8_ref(l.source_file_ref()), hdr::SOURCE_FILE_REF)?;
        for (j, f) in l.interfaces().iter().enumerate() {
            let word = l.methods_off() - 3 * (l.ifaces_len() - j);
            agree(
                f.hash() == name_hash(self.class_ref(f.utf8_ref, word)?),
                word + 1,
            )?;
        }
        // The pad word, when the last region ends on an odd word.
        let end = l.strs_off() + 2 * l.strs_len();
        if end < l.words().len() {
            agree(l.words()[end] == 0, end)?;
        }
        Ok(())
    }

    fn validate_constants(&self) -> Result<(), LinkError> {
        let l = &self.link;
        let n = l.cp_count();
        let (mut mrefs, mut frefs, mut strs) = (0, 0, 0);
        let mut wide = true; // entry 0 is unused, as the slot after a Long is
        for i in 0..n {
            let at = HEADER_WORDS + i;
            let word = at_word(l.cp_word(i), at)? as usize;
            let tag = at_word(l.cp_tag(i), at)?;
            if wide {
                agree(tag == 0 && word == 0, at)?;
                wide = false;
                continue;
            }
            wide = matches!(tag, TAG_LONG | TAG_DOUBLE);
            match tag {
                TAG_CLASS => {
                    self.class_ref(word as u16, at)?;
                }
                TAG_METHOD_TYPE => {
                    self.name_ref(word as u16, at)?;
                }
                // Each descriptor belongs to one entry, in order.
                TAG_STRING => {
                    agree(word == l.strs_off() + 2 * strs, at)?;
                    let d = at_word(l.string_desc(i), at)?;
                    at_word(l.utf8_ref(d.utf8_ref as usize), word)?;
                    strs += 1;
                }
                TAG_FIELDREF => {
                    agree(word == l.frefs_off() + 3 * frefs, at)?;
                    let d = at_word(l.fieldref_desc(i), at)?;
                    self.class_ref(d.class_ref, word)?;
                    self.name_ref(d.name_ref, word + 1)?;
                    self.name_ref(d.desc_ref, word + 2)?;
                    frefs += 1;
                }
                t if is_methodref(t) => {
                    agree(word == l.mrefs_off() + 4 * mrefs, at)?;
                    let d = at_word(l.methodref_desc(i), at)?;
                    self.class_ref(d.class_ref, word)?;
                    self.name_ref(d.name_ref, word + 1)?;
                    let desc = self.name_ref(d.desc_ref, word + 2)?;
                    let flags = mref_flags(t);
                    agree(
                        count_args(desc) == Some(d.argc()) && d.flags() == flags,
                        word + 3,
                    )?;
                    mrefs += 1;
                }
                t => {
                    let len = body_entry_len(t).ok_or(LinkError::UnknownTag {
                        cp: i as u16,
                        tag: t,
                    })?;
                    at_word(self.body.get(word..word + len), at)?;
                    let bad = LinkError::BadDynamic { cp: i as u16 };
                    match t {
                        TAG_METHOD_HANDLE => {
                            let (kind, target) = self.cp_method_handle(i).ok_or(bad)?;
                            let tag = l.cp_tag(target as usize).unwrap_or(0);
                            let fits = tag == TAG_FIELDREF || is_methodref(tag);
                            if !(1..=9).contains(&kind) || !fits {
                                return Err(bad);
                            }
                        }
                        TAG_INVOKE_DYNAMIC | TAG_DYNAMIC => {
                            let parts = if t == TAG_DYNAMIC {
                                self.cp_dynamic(i)
                            } else {
                                self.cp_invoke_dynamic(i)
                            };
                            let (bsm, name, desc) = parts.ok_or(bad)?;
                            check_utf8(name, i)?;
                            check_utf8(desc, i)?;
                            if bsm as usize >= self.bootstraps() {
                                return Err(bad);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        // A Long or Double as the last entry has no second slot, and the
        // tag byte past an odd count is unused.
        agree(!wide || n == 0, hdr::CP_COUNT)?;
        if !n.is_multiple_of(2) {
            let last = HEADER_WORDS + n + n / 2;
            agree(l.words()[last] >> 8 == 0, last)?;
        }
        agree(mrefs == l.mrefs_len(), hdr::MREFS_LEN)?;
        agree(frefs == l.frefs_len(), hdr::FREFS_LEN)?;
        agree(strs == l.strs_len(), hdr::TOTAL_WORDS)
    }

    fn validate_bootstraps(&self) -> Result<(), LinkError> {
        let l = &self.link;
        if l.bsm_off() == 0 {
            return Ok(());
        }
        let bad = LinkError::BadBootstrapMethods;
        let n = be16(self.body, l.bsm_off()).ok_or(bad)?;
        let mut pos = l.bsm_off() + 2;
        for _ in 0..n {
            let method = be16(self.body, pos).ok_or(bad)? as usize;
            let argc = be16(self.body, pos + 2).ok_or(bad)? as usize;
            if l.cp_tag(method) != Some(TAG_METHOD_HANDLE) {
                return Err(bad);
            }
            for k in 0..argc {
                let arg = be16(self.body, pos + 4 + 2 * k).ok_or(bad)? as usize;
                if l.cp_tag(arg).unwrap_or(0) == 0 {
                    return Err(bad);
                }
            }
            pos += 4 + 2 * argc;
        }
        Ok(())
    }

    fn validate_fields(&self) -> Result<(), LinkError> {
        let l = &self.link;
        let base = l.methods_off() - 3 * (l.ifaces_len() + l.statics_len() + l.fields_len());
        let mut slots = 0;
        for (j, f) in l.fields().iter().chain(l.static_fields()).enumerate() {
            let word = base + 3 * j;
            self.name_ref(f.name_ref, word)?;
            let kind = field_kind(self.name_ref(f.desc_ref, word + 1)?);
            let slot = if j < l.fields_len() {
                let slot = slots;
                slots += kind_slots(kind);
                slot
            } else {
                j - l.fields_len()
            };
            agree(slot <= MAX_OWN_SLOTS, word + 2)?;
            agree(f.slot_kind() == FieldInfo::pack(slot, kind), word + 2)?;
        }
        agree(l.own_slots() == slots, hdr::OWN_SLOTS)
    }

    fn validate_method(&self, i: usize, m: &MethodInfo) -> Result<(), LinkError> {
        let l = &self.link;
        let word = l.methods_off() + 6 * i;
        let name = self.name_ref(m.name_ref, word)?;
        let desc = self.name_ref(m.desc_ref, word + 1)?;
        agree(m.sig_hash() == sig_hash(name, desc), word + 4)?;
        let start = m.code_offset as usize;
        if start == 0 {
            return agree(m.access_flags & (M_EXC | M_LNT) == 0, word + 3);
        }
        agree(start >= CODE_PREAMBLE, word + 2)?;
        let len = self.method_code_len(m);
        let code = at_word(self.body.get(start..start + len), word + 2)?;
        walk_code(code, &mut |pc, op, index| match l.cp_tag(index as usize) {
            Some(tag) if constant_fits(op, tag) => Ok(()),
            _ => Err(LinkError::BadConstant { pc: pc as u16 }),
        })?;
        // The side tables, one after the other. Their accessors answer an
        // empty table for one that overruns the body, so measure them here.
        let mut at = start + len;
        if m.access_flags & M_EXC != 0 {
            let n = at_word(be16(self.body, at), word + 3)? as usize;
            let table = self.exception_table(m);
            agree(n > 0 && table.len() == n, word + 3)?;
            for e in table {
                let [from, to, handler, catch] =
                    [0, 2, 4, 6].map(|k| u16::from_be_bytes([e[k], e[k + 1]]) as usize);
                let catches = catch == 0 || l.cp_tag(catch) == Some(TAG_CLASS);
                if from > to || to > len || handler >= len || !catches {
                    return Err(LinkError::BadExceptionTable { method: i as u16 });
                }
            }
            at += 2 + 8 * n;
        }
        if m.access_flags & M_LNT != 0 {
            let n = at_word(be16(self.body, at), word + 3)? as usize;
            agree(n > 0 && self.line_table(m).len() == n, word + 3)?;
        }
        Ok(())
    }
}
