// SPDX-License-Identifier: GPL-3.0-only
//! Linking one class: from the class file javac wrote to the table and body
//! of [`crate::layout`], and back.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::build::Pool;
use crate::bytecode::{constant_fits, walk_code, OP_LDC};
use crate::classfile::{
    be16, be32, body_entry_len, check_utf8, is_methodref, tag_words, utf8_at, MAX_CLASS_BYTES,
    TAG_CLASS, TAG_DOUBLE, TAG_DYNAMIC, TAG_FIELDREF, TAG_FLOAT, TAG_INTEGER,
    TAG_INTERFACE_METHODREF, TAG_INVOKE_DYNAMIC, TAG_LONG, TAG_METHODREF, TAG_METHOD_HANDLE,
    TAG_METHOD_TYPE, TAG_MODULE, TAG_NAME_AND_TYPE, TAG_PACKAGE, TAG_STRING, TAG_UTF8,
};
use crate::descriptor::count_args;
use crate::error::LinkError;
use crate::hash::{name_hash, sig_hash};
use crate::layout::{
    field_kind, hdr, kind_slots, mref_flags, FieldInfo, Linked, ACC_METHOD_MASK, HEADER_WORDS,
    LINK_MAGIC, LIT_NONE, MAX_OWN_SLOTS, M_EXC, M_LNT, SUPER_NONE,
};

const ACC_STATIC: u16 = 0x0008;

/// Data size of a fixed-size constant-pool entry (after its tag byte).
/// `None` for `Utf8` (variable) and for tags JVMS §4.4 does not define.
pub const fn fixed_entry_len(tag: u8) -> Option<usize> {
    match tag {
        TAG_INTEGER | TAG_FLOAT => Some(4),
        TAG_LONG | TAG_DOUBLE => Some(8),
        TAG_CLASS | TAG_STRING => Some(2),
        TAG_FIELDREF | TAG_METHODREF | TAG_INTERFACE_METHODREF => Some(4),
        TAG_NAME_AND_TYPE => Some(4),
        TAG_METHOD_HANDLE => Some(3),
        TAG_METHOD_TYPE => Some(2),
        TAG_DYNAMIC | TAG_INVOKE_DYNAMIC => Some(4),
        TAG_MODULE | TAG_PACKAGE => Some(2),
        _ => None,
    }
}

/// A bounds-checked reader over the class bytes; every read past the end
/// is [`LinkError::Truncated`].
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn at(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn u8(&mut self) -> Result<u8, LinkError> {
        let v = *self.data.get(self.pos).ok_or(LinkError::Truncated)?;
        self.pos += 1;
        Ok(v)
    }

    fn u16(&mut self) -> Result<u16, LinkError> {
        let v = be16(self.data, self.pos).ok_or(LinkError::Truncated)?;
        self.pos += 2;
        Ok(v)
    }

    fn u32(&mut self) -> Result<u32, LinkError> {
        let v = be32(self.data, self.pos).ok_or(LinkError::Truncated)?;
        self.pos += 4;
        Ok(v)
    }

    fn skip(&mut self, n: usize) -> Result<(), LinkError> {
        self.seek(self.pos.checked_add(n).ok_or(LinkError::Truncated)?)
    }

    fn seek(&mut self, pos: usize) -> Result<(), LinkError> {
        if pos > self.data.len() {
            return Err(LinkError::Truncated);
        }
        self.pos = pos;
        Ok(())
    }
}

/// A class file's constant pool: every entry's tag and data offset, by
/// class-file index. Tag 0 is entry 0 and the slot after a `Long` or
/// `Double`.
struct Constants<'c> {
    class: &'c [u8],
    tags: Vec<u8>,
    offsets: Vec<usize>,
}

impl<'c> Constants<'c> {
    /// Read the pool; returns it and the position after it. Refuses a file
    /// over [`MAX_CLASS_BYTES`], a bad magic, an unknown tag or a truncated
    /// entry.
    fn read(class: &'c [u8]) -> Result<(Self, usize), LinkError> {
        if class.len() > MAX_CLASS_BYTES {
            return Err(LinkError::ClassTooLarge);
        }
        let mut c = Cursor::at(class, 0);
        if c.u32()? != 0xCAFE_BABE {
            return Err(LinkError::BadMagic);
        }
        c.skip(4)?; // minor_version, major_version
        let n = c.u16()? as usize;
        let mut cp = Constants {
            class,
            tags: alloc::vec![0; n.max(1)],
            offsets: alloc::vec![0; n.max(1)],
        };
        let mut i = 1;
        while i < n {
            let tag = c.u8()?;
            cp.tags[i] = tag;
            cp.offsets[i] = c.pos;
            let len = match tag {
                TAG_UTF8 => 2 + be16(class, c.pos).ok_or(LinkError::Truncated)? as usize,
                t => fixed_entry_len(t).ok_or(LinkError::UnknownTag {
                    cp: i as u16,
                    tag: t,
                })?,
            };
            c.skip(len)?;
            i += if matches!(tag, TAG_LONG | TAG_DOUBLE) {
                2
            } else {
                1
            };
        }
        Ok((cp, c.pos))
    }

    fn tag(&self, i: usize) -> u8 {
        self.tags.get(i).copied().unwrap_or(0)
    }

    /// The `k`th `u16` of entry `i`, when its tag is `tag`.
    fn part(&self, i: usize, tag: u8, k: usize) -> Option<usize> {
        if self.tag(i) != tag {
            return None;
        }
        be16(self.class, self.offsets[i] + 2 * k).map(|v| v as usize)
    }

    fn utf8(&self, i: usize) -> Option<&'c [u8]> {
        if self.tag(i) != TAG_UTF8 {
            return None;
        }
        utf8_at(self.class, self.offsets[i])
    }

    /// `Utf8` entry `i` as a name: valid UTF-8, or `bad` when it is no
    /// `Utf8` at all.
    fn name(&self, i: usize, bad: LinkError) -> Result<&'c [u8], LinkError> {
        let b = self.utf8(i).ok_or(bad)?;
        check_utf8(b, i)?;
        Ok(b)
    }

    /// The name of `Class` entry `i`, never empty (ref 0, the pool's empty
    /// string, is how "no superclass" is spelled).
    fn class_name(&self, i: usize, bad: LinkError) -> Result<&'c [u8], LinkError> {
        let b = self.name(self.part(i, TAG_CLASS, 0).ok_or(bad)?, bad)?;
        if b.is_empty() {
            return Err(bad);
        }
        Ok(b)
    }

    /// Both halves of `NameAndType` entry `i`.
    fn name_and_type(&self, i: usize, bad: LinkError) -> Result<(&'c [u8], &'c [u8]), LinkError> {
        let name = self.part(i, TAG_NAME_AND_TYPE, 0).ok_or(bad)?;
        let desc = self.part(i, TAG_NAME_AND_TYPE, 1).ok_or(bad)?;
        Ok((self.name(name, bad)?, self.name(desc, bad)?))
    }
}

/// A method's bytecode and side tables, as spans of the class file.
struct Code<'c> {
    max_stack: u16,
    max_locals: u16,
    code: &'c [u8],
    /// Whole entries: 8 bytes each, 4 bytes each.
    exceptions: &'c [u8],
    lines: &'c [u8],
}

struct Member<'c> {
    access: u16,
    name: &'c [u8],
    desc: &'c [u8],
    code: Option<Code<'c>>,
}

struct BootstrapEntry {
    method: usize,
    args: Vec<usize>,
}

/// What the linker keeps of a class file.
struct Parsed<'c> {
    cp: Constants<'c>,
    access: u16,
    name: &'c [u8],
    sup: Option<&'c [u8]>,
    ifaces: Vec<&'c [u8]>,
    fields: Vec<Member<'c>>,
    methods: Vec<Member<'c>>,
    bootstraps: Vec<BootstrapEntry>,
    source_file: Option<&'c [u8]>,
}

/// The `n` entries of `size` bytes at the cursor.
fn entries<'c>(c: &mut Cursor<'c>, size: usize) -> Result<&'c [u8], LinkError> {
    let n = c.u16()? as usize;
    let at = c.pos;
    c.skip(size * n)?;
    Ok(&c.data[at..c.pos])
}

/// What [`attributes`] calls for each: its name, a cursor at its body, the
/// body's length.
type OnAttribute<'f, 'c> =
    dyn FnMut(Option<&'c [u8]>, &mut Cursor<'c>, usize) -> Result<(), LinkError> + 'f;

/// Call `each` for every attribute at the cursor.
fn attributes<'c>(
    c: &mut Cursor<'c>,
    cp: &Constants<'c>,
    each: &mut OnAttribute<'_, 'c>,
) -> Result<(), LinkError> {
    for _ in 0..c.u16()? {
        let name = cp.utf8(c.u16()? as usize);
        let len = c.u32()? as usize;
        let end = c.pos.checked_add(len).ok_or(LinkError::Truncated)?;
        let mut body = Cursor::at(c.data, c.pos);
        c.seek(end)?;
        each(name, &mut body, len)?;
        // What an attribute's entries add up to is its declared length at
        // most.
        if body.pos > end {
            return Err(LinkError::Truncated);
        }
    }
    Ok(())
}

fn read_code<'c>(c: &mut Cursor<'c>, cp: &Constants<'c>) -> Result<Code<'c>, LinkError> {
    let max_stack = c.u16()?;
    let max_locals = c.u16()?;
    let len = c.u32()? as usize;
    let at = c.pos;
    c.skip(len)?;
    let code = &c.data[at..c.pos];
    let exceptions = entries(c, 8)?;
    let mut lines: &[u8] = &[];
    attributes(c, cp, &mut |name, body, _| {
        // javac writes one LineNumberTable a method; a second would have to
        // be merged, and is dropped.
        if lines.is_empty() && name == Some(b"LineNumberTable") {
            lines = entries(body, 4)?;
        }
        Ok(())
    })?;
    Ok(Code {
        max_stack,
        max_locals,
        code,
        exceptions,
        lines,
    })
}

fn read_members<'c>(c: &mut Cursor<'c>, cp: &Constants<'c>) -> Result<Vec<Member<'c>>, LinkError> {
    let mut out = Vec::new();
    for i in 0..c.u16()? {
        let bad = LinkError::BadMember { index: i };
        let access = c.u16()?;
        let name = cp.name(c.u16()? as usize, bad)?;
        let desc = cp.name(c.u16()? as usize, bad)?;
        let mut code = None;
        attributes(c, cp, &mut |attr, body, _| {
            if attr == Some(b"Code") {
                code = Some(read_code(body, cp)?);
            }
            Ok(())
        })?;
        out.push(Member {
            access,
            name,
            desc,
            code,
        });
    }
    Ok(out)
}

impl<'c> Parsed<'c> {
    fn read(class: &'c [u8]) -> Result<Self, LinkError> {
        let (cp, pos) = Constants::read(class)?;
        let mut c = Cursor::at(class, pos);
        let access = c.u16()?;
        let name = cp.class_name(c.u16()? as usize, LinkError::BadThisClass)?;
        let sup = match c.u16()? as usize {
            0 => None,
            i => Some(cp.class_name(i, LinkError::BadSuperClass)?),
        };
        let mut ifaces = Vec::new();
        for index in 0..c.u16()? {
            ifaces.push(cp.class_name(c.u16()? as usize, LinkError::BadInterface { index })?);
        }
        let fields = read_members(&mut c, &cp)?;
        let methods = read_members(&mut c, &cp)?;
        let mut bootstraps = Vec::new();
        let mut source_file = None;
        attributes(&mut c, &cp, &mut |attr, body, len| {
            if attr == Some(b"BootstrapMethods") {
                bootstraps.clear();
                for _ in 0..body.u16()? {
                    let method = body.u16()? as usize;
                    let mut args = Vec::new();
                    for _ in 0..body.u16()? {
                        args.push(body.u16()? as usize);
                    }
                    bootstraps.push(BootstrapEntry { method, args });
                }
            } else if attr == Some(b"SourceFile") && len == 2 {
                source_file = cp.utf8(body.u16()? as usize);
            }
            Ok(())
        })?;
        Ok(Parsed {
            cp,
            access,
            name,
            sup,
            ifaces,
            fields,
            methods,
            bootstraps,
            source_file,
        })
    }

    /// Check each method's code and mark every constant the linked class
    /// keeps: what its bytecode and exception tables name and, once one of
    /// those is dynamic, what the bootstrap entries do.
    fn used(&self) -> Result<Vec<bool>, LinkError> {
        let cp = &self.cp;
        let mut used = alloc::vec![false; cp.tags.len()];
        for (i, m) in self.methods.iter().enumerate() {
            let Some(code) = &m.code else { continue };
            walk_code(code.code, &mut |pc, op, index| {
                if !constant_fits(op, cp.tag(index as usize)) {
                    return Err(LinkError::BadConstant { pc: pc as u16 });
                }
                used[index as usize] = true;
                Ok(())
            })?;
            let len = code.code.len();
            for e in code.exceptions.as_chunks::<8>().0 {
                let [from, to, handler, catch] =
                    [0, 2, 4, 6].map(|k| u16::from_be_bytes([e[k], e[k + 1]]) as usize);
                let catches = catch == 0 || cp.tag(catch) == TAG_CLASS;
                if from > to || to > len || handler >= len || !catches {
                    return Err(LinkError::BadExceptionTable { method: i as u16 });
                }
                if catch != 0 {
                    used[catch] = true;
                }
            }
        }
        // The bootstrap entries are kept or dropped as one, so an entry's
        // index stays what the dynamic constants say.
        if self.keeps_bootstraps(&used) {
            for b in &self.bootstraps {
                if cp.tag(b.method) != TAG_METHOD_HANDLE {
                    return Err(LinkError::BadBootstrapMethods);
                }
                for &i in core::iter::once(&b.method).chain(&b.args) {
                    // A Utf8, a NameAndType or a slot that is no entry
                    // cannot be an argument, nor survive the linking.
                    if matches!(
                        cp.tag(i),
                        0 | TAG_UTF8 | TAG_NAME_AND_TYPE | TAG_MODULE | TAG_PACKAGE
                    ) {
                        return Err(LinkError::BadBootstrapMethods);
                    }
                    used[i] = true;
                }
            }
        }
        for i in 0..used.len() {
            if used[i] && cp.tag(i) == TAG_METHOD_HANDLE {
                used[self.handle_target(i)?.1] = true;
            }
        }
        Ok(used)
    }

    fn keeps_bootstraps(&self, used: &[bool]) -> bool {
        used.iter()
            .zip(&self.cp.tags)
            .any(|(&u, &t)| u && matches!(t, TAG_DYNAMIC | TAG_INVOKE_DYNAMIC))
    }

    /// `(kind, constant-pool index of the target)` of `MethodHandle` `i`.
    fn handle_target(&self, i: usize) -> Result<(u8, usize), LinkError> {
        let bad = LinkError::BadDynamic { cp: i as u16 };
        let at = self.cp.offsets[i];
        let kind = *self.cp.class.get(at).ok_or(bad)?;
        let target = be16(self.cp.class, at + 1).ok_or(bad)? as usize;
        let tag = self.cp.tag(target);
        if !(1..=9).contains(&kind) || !(tag == TAG_FIELDREF || is_methodref(tag)) {
            return Err(bad);
        }
        Ok((kind, target))
    }
}

fn word(v: usize) -> Result<u16, LinkError> {
    u16::try_from(v).map_err(|_| LinkError::ClassTooLarge)
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn push32(out: &mut Vec<u16>, v: u32) {
    out.extend_from_slice(&[v as u16, (v >> 16) as u16]);
}

/// Link the class file `class`: its table, with the section's words at
/// their placeholders, and its body. Every name it keeps goes into `pool`.
/// Fails on anything the runtime could not rely on.
pub(crate) fn link<'c>(
    class: &'c [u8],
    pool: &mut Pool<'c>,
) -> Result<(Vec<u16>, Vec<u8>), LinkError> {
    let p = Parsed::read(class)?;
    let used = p.used()?;
    let cp = &p.cp;

    // The kept entries, renumbered in order. An index only ever falls, so
    // an `ldc`'s byte still holds it.
    let mut renumbered = alloc::vec![0u16; used.len()];
    let mut kept: Vec<usize> = Vec::new();
    let mut cp_count = 1usize;
    for i in (1..used.len()).filter(|&i| used[i]) {
        renumbered[i] = cp_count as u16;
        kept.push(i);
        cp_count += if matches!(cp.tag(i), TAG_LONG | TAG_DOUBLE) {
            2
        } else {
            1
        };
    }

    let name_ref = pool.intern(p.name)?;
    let super_ref = p.sup.map_or(Ok(0), |s| pool.intern(s))?;
    let source_file_ref = p.source_file.map_or(Ok(0), |s| pool.intern(s))?;

    // Members: an instance field's slot is counted from this class's own
    // first slot, a static's is its position among the statics.
    let (mut fields, mut statics): (Vec<u16>, Vec<u16>) = (Vec::new(), Vec::new());
    let mut own_slots = 0usize;
    // The instance fields first, as the table and a class unlinked from it
    // have them.
    let is_static = |f: &&Member<'_>| f.access & ACC_STATIC != 0;
    let instance = p.fields.iter().filter(|f| !is_static(f));
    for f in instance.chain(p.fields.iter().filter(is_static)) {
        let kind = field_kind(f.desc);
        let (region, slot) = if f.access & ACC_STATIC == 0 {
            let slot = own_slots;
            own_slots += kind_slots(kind);
            (&mut fields, slot)
        } else {
            let slot = statics.len() / 3;
            (&mut statics, slot)
        };
        if slot > MAX_OWN_SLOTS || own_slots > MAX_OWN_SLOTS {
            return Err(LinkError::ClassTooLarge);
        }
        region.extend_from_slice(&[
            pool.intern(f.name)?,
            pool.intern(f.desc)?,
            FieldInfo::pack(slot, kind),
        ]);
    }
    let mut ifaces: Vec<u16> = Vec::new();
    for name in &p.ifaces {
        ifaces.push(pool.intern(name)?);
        push32(&mut ifaces, name_hash(name));
    }

    let mut body: Vec<u8> = Vec::new();
    let mut methods: Vec<u16> = Vec::new();
    for m in &p.methods {
        let mut access = m.access & ACC_METHOD_MASK;
        let mut code_offset = 0;
        if let Some(c) = &m.code {
            put16(&mut body, c.max_stack);
            put16(&mut body, c.max_locals);
            put16(&mut body, word(c.code.len())?);
            code_offset = body.len();
            body.extend_from_slice(c.code);
            let code = &mut body[code_offset..];
            // `used` walked it once and every index is one it marked.
            walk_code(c.code, &mut |pc, op, index| {
                let to = renumbered[index as usize];
                if op == OP_LDC {
                    code[pc + 1] = to as u8;
                } else {
                    code[pc + 1..pc + 3].copy_from_slice(&to.to_be_bytes());
                }
                Ok(())
            })?;
            if !c.exceptions.is_empty() {
                access |= M_EXC;
                put16(&mut body, word(c.exceptions.len() / 8)?);
                for e in c.exceptions.as_chunks::<8>().0 {
                    body.extend_from_slice(&e[..6]);
                    let catch = u16::from_be_bytes([e[6], e[7]]);
                    put16(&mut body, renumbered[catch as usize]);
                }
            }
            if !c.lines.is_empty() {
                access |= M_LNT;
                put16(&mut body, word(c.lines.len() / 4)?);
                body.extend_from_slice(c.lines);
            }
        }
        methods.extend_from_slice(&[
            pool.intern(m.name)?,
            pool.intern(m.desc)?,
            word(code_offset)?,
            access,
        ]);
        push32(&mut methods, sig_hash(m.name, m.desc));
    }

    // Where the regions lie; the String descriptors end the table.
    let methods_off =
        HEADER_WORDS + cp_count + tag_words(cp_count) + fields.len() + statics.len() + ifaces.len();
    let mrefs_off = methods_off + methods.len();
    let count = |want: fn(u8) -> bool| kept.iter().filter(|&&i| want(cp.tag(i))).count();
    let mrefs_len = count(is_methodref);
    let frefs_len = count(|t| t == TAG_FIELDREF);
    let frefs_off = mrefs_off + 4 * mrefs_len;
    let strs_off = frefs_off + 3 * frefs_len;

    // The constants: a word and a tag each, a descriptor for those with
    // names, a value in the body for the others.
    let mut words: Vec<u16> = alloc::vec![0];
    let mut tags: Vec<u8> = alloc::vec![0];
    let (mut mrefs, mut frefs, mut strs) = (Vec::new(), Vec::new(), Vec::new());
    let bootstraps: &[BootstrapEntry] = if p.keeps_bootstraps(&used) {
        &p.bootstraps
    } else {
        &[]
    };
    for &i in &kept {
        let tag = cp.tag(i);
        let w = match tag {
            TAG_CLASS => {
                pool.intern(cp.class_name(i, LinkError::BadUtf8 { cp: i as u16 })?)? as usize
            }
            TAG_METHOD_TYPE => {
                let bad = LinkError::BadDynamic { cp: i as u16 };
                let desc = cp.part(i, TAG_METHOD_TYPE, 0).ok_or(bad)?;
                pool.intern(cp.name(desc, bad)?)? as usize
            }
            TAG_STRING => {
                let ui = cp.part(i, TAG_STRING, 0).ok_or(LinkError::Internal)?;
                let bytes = cp.utf8(ui).ok_or(LinkError::BadString { cp: i as u16 })?;
                strs.extend_from_slice(&[pool.intern(bytes)?, LIT_NONE]);
                strs_off + strs.len() - 2
            }
            TAG_FIELDREF | TAG_METHODREF | TAG_INTERFACE_METHODREF => {
                let bad = LinkError::BadMemberRef { cp: i as u16 };
                let owner = cp.class_name(cp.part(i, tag, 0).ok_or(bad)?, bad)?;
                let (name, desc) = cp.name_and_type(cp.part(i, tag, 1).ok_or(bad)?, bad)?;
                let refs = [pool.intern(owner)?, pool.intern(name)?, pool.intern(desc)?];
                if tag == TAG_FIELDREF {
                    frefs.extend_from_slice(&refs);
                    frefs_off + frefs.len() - 3
                } else {
                    let argc = count_args(desc).ok_or(LinkError::BadDescriptor { cp: i as u16 })?;
                    mrefs.extend_from_slice(&refs);
                    mrefs.push(argc as u16 | (mref_flags(tag) as u16) << 8);
                    mrefs_off + mrefs.len() - 4
                }
            }
            TAG_METHOD_HANDLE => {
                let (kind, target) = p.handle_target(i)?;
                body.push(kind);
                put16(&mut body, renumbered[target]);
                body.len() - 3
            }
            TAG_INVOKE_DYNAMIC | TAG_DYNAMIC => {
                let bad = LinkError::BadDynamic { cp: i as u16 };
                let entry = cp.part(i, tag, 0).ok_or(bad)?;
                if entry >= bootstraps.len() {
                    return Err(bad);
                }
                let (name, desc) = cp.name_and_type(cp.part(i, tag, 1).ok_or(bad)?, bad)?;
                put16(&mut body, entry as u16);
                put16(&mut body, pool.intern(name)?);
                put16(&mut body, pool.intern(desc)?);
                body.len() - 6
            }
            _ => {
                let len = body_entry_len(tag).ok_or(LinkError::Internal)?;
                let at = cp.offsets[i];
                body.extend_from_slice(&class[at..at + len]);
                body.len() - len
            }
        };
        words.push(word(w)?);
        tags.push(tag);
        if matches!(tag, TAG_LONG | TAG_DOUBLE) {
            words.push(0);
            tags.push(0);
        }
    }
    debug_assert_eq!(words.len(), cp_count);
    let mut bsm_off = 0;
    if !bootstraps.is_empty() {
        bsm_off = body.len();
        put16(&mut body, word(bootstraps.len())?);
        for b in bootstraps {
            put16(&mut body, renumbered[b.method]);
            put16(&mut body, word(b.args.len())?);
            for &a in &b.args {
                put16(&mut body, renumbered[a]);
            }
        }
    }

    let mut table: Vec<u16> = alloc::vec![0; HEADER_WORDS];
    table.extend_from_slice(&words);
    if !tags.len().is_multiple_of(2) {
        tags.push(0);
    }
    table.extend(
        tags.as_chunks::<2>()
            .0
            .iter()
            .map(|&t| u16::from_le_bytes(t)),
    );
    for region in [&fields, &statics, &ifaces, &methods, &mrefs, &frefs, &strs] {
        table.extend_from_slice(region);
    }
    if !table.len().is_multiple_of(2) {
        table.push(0);
    }
    for (at, v) in [
        (hdr::MAGIC, LINK_MAGIC as usize),
        (hdr::TOTAL_WORDS, table.len()),
        (hdr::BODY_LEN, body.len()),
        (hdr::CP_COUNT, cp_count),
        (hdr::FIELDS_LEN, fields.len() / 3),
        (hdr::STATICS_LEN, statics.len() / 3),
        (hdr::IFACES_LEN, ifaces.len() / 3),
        (hdr::METHODS_LEN, methods.len() / 6),
        (hdr::MREFS_LEN, mrefs_len),
        (hdr::FREFS_LEN, frefs_len),
        (hdr::METHODS_OFF, methods_off),
        (hdr::MREFS_OFF, mrefs_off),
        (hdr::BSM_OFF, bsm_off),
        (hdr::ACCESS_FLAGS, p.access as usize),
        (hdr::NAME_REF, name_ref as usize),
        (hdr::SUPER_REF, super_ref as usize),
        (hdr::SOURCE_FILE_REF, source_file_ref as usize),
        (hdr::OWN_SLOTS, own_slots),
        (hdr::SUPER_IDX, SUPER_NONE as usize),
    ] {
        table[at] = word(v)?;
    }
    for (at, h) in [
        (hdr::NAME_HASH, name_hash(p.name)),
        (hdr::SUPER_HASH, p.sup.map_or(0, name_hash)),
    ] {
        table[at] = h as u16;
        table[at + 1] = (h >> 16) as u16;
    }
    Ok((table, body))
}

/// The class file an [`unlinked`] class is written as while its constant
/// pool still grows: entries past the linked class's own, each once.
struct Out<'a> {
    /// Entries `1..` as they are written, tag and data.
    entries: Vec<u8>,
    next: usize,
    utf8: BTreeMap<&'a [u8], u16>,
    pairs: BTreeMap<(u8, u16, u16), u16>,
}

impl<'a> Out<'a> {
    fn add(&mut self, tag: u8, data: &[u8]) -> Result<u16, LinkError> {
        let i = word(self.next)?;
        self.next += 1;
        self.entries.push(tag);
        self.entries.extend_from_slice(data);
        Ok(i)
    }

    fn utf8(&mut self, s: &'a [u8]) -> Result<u16, LinkError> {
        if let Some(&i) = self.utf8.get(s) {
            return Ok(i);
        }
        let mut data = Vec::with_capacity(2 + s.len());
        put16(&mut data, word(s.len())?);
        data.extend_from_slice(s);
        let i = self.add(TAG_UTF8, &data)?;
        self.utf8.insert(s, i);
        Ok(i)
    }

    fn class(&mut self, name: &'a [u8]) -> Result<u16, LinkError> {
        let n = self.utf8(name)?;
        self.pair(TAG_CLASS, n, 0)
    }

    fn name_and_type(&mut self, name: &'a [u8], desc: &'a [u8]) -> Result<u16, LinkError> {
        let (n, d) = (self.utf8(name)?, self.utf8(desc)?);
        self.pair(TAG_NAME_AND_TYPE, n, d)
    }

    /// A `Class` (one index) or a `NameAndType` (two), shared.
    fn pair(&mut self, tag: u8, a: u16, b: u16) -> Result<u16, LinkError> {
        if let Some(&i) = self.pairs.get(&(tag, a, b)) {
            return Ok(i);
        }
        let mut data = Vec::new();
        put16(&mut data, a);
        if tag == TAG_NAME_AND_TYPE {
            put16(&mut data, b);
        }
        let i = self.add(tag, &data)?;
        self.pairs.insert((tag, a, b), i);
        Ok(i)
    }
}

/// A class file that links to exactly `linked`: what a tool that relinks a
/// section's classes (`papk-pack --repack`) hands the linker. It is not the
/// file the class came from: what the linker drops (a field's access flags
/// but `static`, attributes the runtime never reads, constants no
/// instruction names) is gone, and the constants are in the linked order
/// with the names after them.
pub fn unlinked(linked: &Linked<'_>) -> Result<Vec<u8>, LinkError> {
    let l = &linked.link;
    let lost = LinkError::Internal;
    let cp_count = l.cp_count().max(1);
    let mut out = Out {
        entries: Vec::new(),
        next: cp_count,
        utf8: BTreeMap::new(),
        pairs: BTreeMap::new(),
    };

    // The linked class's own entries keep their numbers, so its bytecode is
    // copied as it stands; what they name is appended.
    let mut own: Vec<u8> = Vec::new();
    for i in 1..cp_count {
        let tag = l.cp_tag(i).ok_or(lost)?;
        if tag == 0 {
            continue;
        }
        own.push(tag);
        match tag {
            TAG_CLASS => {
                let n = out.utf8(linked.cp_class_name(i).ok_or(lost)?)?;
                put16(&mut own, n);
            }
            TAG_METHOD_TYPE => {
                let n = out.utf8(linked.cp_method_type(i).ok_or(lost)?)?;
                put16(&mut own, n);
            }
            TAG_STRING => {
                let n = out.utf8(linked.cp_string_utf8(i).ok_or(lost)?)?;
                put16(&mut own, n);
            }
            TAG_FIELDREF | TAG_METHODREF | TAG_INTERFACE_METHODREF => {
                let (owner, name, desc) = if tag == TAG_FIELDREF {
                    linked.cp_fieldref(i)
                } else {
                    linked.cp_methodref(i)
                }
                .ok_or(lost)?;
                let owner = out.class(owner)?;
                let nat = out.name_and_type(name, desc)?;
                put16(&mut own, owner);
                put16(&mut own, nat);
            }
            TAG_INVOKE_DYNAMIC | TAG_DYNAMIC => {
                let (entry, name, desc) = if tag == TAG_DYNAMIC {
                    linked.cp_dynamic(i)
                } else {
                    linked.cp_invoke_dynamic(i)
                }
                .ok_or(lost)?;
                let nat = out.name_and_type(name, desc)?;
                put16(&mut own, entry);
                put16(&mut own, nat);
            }
            _ => {
                let len = body_entry_len(tag).ok_or(lost)?;
                let at = l.cp_word(i).ok_or(lost)? as usize;
                own.extend_from_slice(linked.body.get(at..at + len).ok_or(lost)?);
            }
        }
    }

    let mut tail: Vec<u8> = Vec::new();
    put16(&mut tail, l.access_flags());
    let this = out.class(linked.name().ok_or(lost)?)?;
    put16(&mut tail, this);
    let sup = linked.super_name().map_or(Ok(0), |s| out.class(s))?;
    put16(&mut tail, sup);
    put16(&mut tail, word(l.ifaces_len())?);
    for f in l.interfaces() {
        let i = out.class(linked.interface_name(f).ok_or(lost)?)?;
        put16(&mut tail, i);
    }

    put16(&mut tail, word(l.fields_len() + l.statics_len())?);
    let statics = l.static_fields().iter().map(|f| (ACC_STATIC, f));
    for (access, f) in l.fields().iter().map(|f| (0, f)).chain(statics) {
        put16(&mut tail, access);
        let name = out.utf8(linked.field_name(f).ok_or(lost)?)?;
        put16(&mut tail, name);
        let desc = out.utf8(linked.field_descriptor(f).ok_or(lost)?)?;
        put16(&mut tail, desc);
        put16(&mut tail, 0); // attributes
    }

    put16(&mut tail, word(l.methods_len())?);
    for m in l.methods() {
        put16(&mut tail, m.access_flags & ACC_METHOD_MASK);
        let name = out.utf8(linked.method_name(m).ok_or(lost)?)?;
        put16(&mut tail, name);
        let desc = out.utf8(linked.method_descriptor(m).ok_or(lost)?)?;
        put16(&mut tail, desc);
        put16(&mut tail, m.has_code() as u16);
        if !m.has_code() {
            continue;
        }
        let code = linked.method_code(m);
        let exceptions = linked.exception_table(m).as_flattened();
        let lines = linked.line_table(m).as_flattened();
        let lnt = if lines.is_empty() {
            0
        } else {
            6 + 2 + lines.len()
        };
        let attr = out.utf8(b"Code")?;
        put16(&mut tail, attr);
        let len = 8 + code.len() + 2 + exceptions.len() + 2 + lnt;
        tail.extend_from_slice(&(len as u32).to_be_bytes());
        put16(&mut tail, linked.method_max_stack(m));
        put16(&mut tail, linked.method_max_locals(m));
        tail.extend_from_slice(&(code.len() as u32).to_be_bytes());
        tail.extend_from_slice(code);
        put16(&mut tail, word(exceptions.len() / 8)?);
        tail.extend_from_slice(exceptions);
        put16(&mut tail, (lnt != 0) as u16);
        if lnt != 0 {
            let attr = out.utf8(b"LineNumberTable")?;
            put16(&mut tail, attr);
            tail.extend_from_slice(&(2 + lines.len() as u32).to_be_bytes());
            put16(&mut tail, word(lines.len() / 4)?);
            tail.extend_from_slice(lines);
        }
    }

    let bootstraps = linked.bootstraps();
    let source = linked.source_file();
    put16(
        &mut tail,
        (bootstraps != 0) as u16 + source.is_some() as u16,
    );
    if bootstraps != 0 {
        let mut data: Vec<u8> = Vec::new();
        put16(&mut data, word(bootstraps)?);
        for e in 0..bootstraps {
            let b = linked.bootstrap(word(e)?).ok_or(lost)?;
            put16(&mut data, b.method_ref);
            put16(&mut data, b.num_args);
            for k in 0..b.num_args as usize {
                put16(&mut data, linked.bootstrap_arg(&b, k).ok_or(lost)?);
            }
        }
        let attr = out.utf8(b"BootstrapMethods")?;
        put16(&mut tail, attr);
        tail.extend_from_slice(&(data.len() as u32).to_be_bytes());
        tail.extend_from_slice(&data);
    }
    if let Some(s) = source {
        let attr = out.utf8(b"SourceFile")?;
        put16(&mut tail, attr);
        tail.extend_from_slice(&2u32.to_be_bytes());
        let name = out.utf8(s)?;
        put16(&mut tail, name);
    }

    // Version 52 (Java 8), the one the SDK and the apps compile to.
    let mut class: Vec<u8> = alloc::vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 52];
    put16(&mut class, word(out.next)?);
    class.extend_from_slice(&own);
    class.extend_from_slice(&out.entries);
    class.extend_from_slice(&tail);
    if class.len() > MAX_CLASS_BYTES {
        return Err(LinkError::ClassTooLarge);
    }
    Ok(class)
}
