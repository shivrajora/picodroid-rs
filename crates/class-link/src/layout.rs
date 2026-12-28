// SPDX-License-Identifier: GPL-3.0-only
//! One linked class: its table, its body, and how to read them in place.
//!
//! A section holds no class files. The builder ([`crate::build`]) reads one
//! and writes what the runtime needs of it in two parts:
//!
//! - the **table**, little-endian `u16` words, 4-byte aligned, immutable:
//!   the class, its members, and the constants its bytecode names;
//! - the **body**, bytes at any alignment, big-endian as the class file has
//!   them: bytecode, exception and line-number tables, numeric constants
//!   and bootstrap entries.
//!
//! Every byte offset in the table is into the body, every word offset into
//! the table itself, every *ref* into the section's `Utf8` pool
//! ([`crate::section`]), in 4-byte units. A name is always a ref: there are
//! no `Utf8` or `NameAndType` entries, and the constant pool is only the
//! entries an instruction, an exception table or a bootstrap entry names,
//! renumbered in their class-file order.
//!
//! ```text
//! header, 26 words:
//!  w0  LINK_MAGIC (0x4B04: 'K', layout version 4)
//!  w1  total_words       the whole table, header included (even)
//!  w2  body_len          the body's length in bytes
//!  w3  cp_count          constant-pool entries, the unused entry 0 included
//!  w4  fields_len        instance fields   w5 statics_len   w6 ifaces_len
//!  w7  methods_len       w8 mrefs_len     (Methodref + InterfaceMethodref)
//!  w9  frefs_len         Fieldref entries
//!  w10 methods_off       word offset of the method records
//!  w11 mrefs_off         word offset of the Methodref descriptors
//!  w12 bsm_off           byte offset of the bootstrap entries, 0 = none
//!  w13 access_flags
//!  w14 name_ref          this class's name
//!  w15 super_ref         the superclass name; 0 = no superclass
//!                        (java/lang/Object itself: the runtime treats a
//!                        super whose hash is Object's the same way)
//!  w16 source_file_ref   the SourceFile name, 0 = none
//!  w17 own_slots         slots this class's own instance fields take (a
//!                        long or double takes two)
//!  w18-19 name_hash      u32, low word first
//!  w20-21 super_hash     u32, 0 when super_ref == 0
//!  w22 super_idx         the superclass's position in the section's
//!                        directory, SUPER_NONE when it is not in the section
//!  w23-24 pool_rel       u32, byte distance from this table's first byte
//!                        to the section pool's
//!  w25 pool_words        the pool's length in 4-byte units
//! regions, in this order:
//!  cp_words[cp_count]        by the entry's tag:
//!                              Class, MethodType    the name's or
//!                                                   descriptor's ref
//!                              Methodref, Fieldref, String
//!                                                   the WORD offset of its
//!                                                   descriptor
//!                              any other            the body offset of its
//!                                                   value
//!                            0 for entry 0 and the slot after a Long/Double
//!  tags[(cp_count+1)/2]      the tags, two a word, entry i at byte i
//!  fields[fields_len]        FieldInfo, 3 words
//!  statics[statics_len]      FieldInfo, 3 words
//!  ifaces[ifaces_len]        IfaceInfo, 3 words
//!  methods[methods_len]      MethodInfo, 6 words
//!  mrefs[mrefs_len]          MethodrefDesc, 4 words
//!  frefs[frefs_len]          FieldrefDesc, 3 words
//!  strs[..]                  StringDesc, 2 words, to the end of the table
//!  [pad word]                to an even total; 0
//!
//! body, per method with bytecode, in method order:
//!  u16 max_stack, u16 max_locals, u16 code_len, code[code_len]
//!  if M_EXC: u16 n, n x { start, end, handler, catch_type }   (JVMS 4.7.3)
//!  if M_LNT: u16 n, n x { start_pc, line }                    (JVMS 4.7.12)
//! then the values of the constants, in constant-pool order:
//!  Integer, Float: 4 bytes; Long, Double: 8
//!  MethodHandle: u8 kind, u16 constant-pool index of its target
//!  InvokeDynamic, Dynamic: u16 bootstrap entry, name ref, descriptor ref
//! then, when an InvokeDynamic or Dynamic is named, the bootstrap entries:
//!  u16 n, n x { u16 method_ref, u16 argc, u16 args[argc] }    (JVMS 4.7.23)
//! ```
//!
//! Three kinds of word name something in the *section* ([`crate::section`])
//! and not in the class: a [`StringDesc`]'s literal id (a row of the
//! section's literal pool), `super_idx` (where the superclass sits in the
//! section) and the pool's place (`pool_rel`, `pool_words`). The section
//! builder fills them in and the section's validation checks them.

use crate::classfile::{
    be16, be32, is_methodref, pool_utf8, tag_words, POOL_ALIGN, TAG_CLASS, TAG_DOUBLE, TAG_DYNAMIC,
    TAG_FIELDREF, TAG_FLOAT, TAG_INTEGER, TAG_INTERFACE_METHODREF, TAG_INVOKE_DYNAMIC, TAG_LONG,
    TAG_METHOD_HANDLE, TAG_METHOD_TYPE, TAG_STRING,
};
use crate::error::LinkError;

/// `'K'` in the low byte, layout version 4 in the high byte.
pub const LINK_MAGIC: u16 = 0x4B04;
/// Header length, in words.
pub const HEADER_WORDS: usize = 26;

/// The [`StringDesc`] literal id a table is derived with, before the
/// section builder numbers its literals. Every table in a section carries
/// a real row.
pub const LIT_NONE: u16 = u16::MAX;
/// A `super_idx` meaning "not in this section": the class has no
/// superclass, or its superclass is in another set or has no class file.
pub const SUPER_NONE: u16 = u16::MAX;

/// What a field holds, as far as its default value and its width go
/// ([`FieldInfo::kind`]).
pub const KIND_REF: u8 = 0;
/// `boolean`, `byte`, `char`, `short`, `int`.
pub const KIND_INT: u8 = 1;
pub const KIND_FLOAT: u8 = 2;
/// Two slots.
pub const KIND_LONG: u8 = 3;
/// Two slots.
pub const KIND_DOUBLE: u8 = 4;

/// The kind of a field with descriptor `desc`.
#[inline]
pub const fn field_kind(desc: &[u8]) -> u8 {
    if desc.is_empty() {
        return KIND_REF;
    }
    match desc[0] {
        b'I' | b'S' | b'B' | b'C' | b'Z' => KIND_INT,
        b'F' => KIND_FLOAT,
        b'J' => KIND_LONG,
        b'D' => KIND_DOUBLE,
        _ => KIND_REF,
    }
}

/// Slots a field of `kind` takes.
#[inline]
pub const fn kind_slots(kind: u8) -> usize {
    if kind == KIND_LONG || kind == KIND_DOUBLE {
        2
    } else {
        1
    }
}

/// Bound on the slots one class's own instance fields may take: a
/// [`FieldInfo`] keeps its slot in 12 bits.
pub const MAX_OWN_SLOTS: usize = 0x0FFF;

/// [`MethodrefDesc`] flag: the entry is an `InterfaceMethodref`.
pub const MREF_INTERFACE: u8 = 1 << 0;

/// [`MethodrefDesc::flags`] of an entry with `tag`.
pub(crate) const fn mref_flags(tag: u8) -> u8 {
    if tag == TAG_INTERFACE_METHODREF {
        MREF_INTERFACE
    } else {
        0
    }
}

/// The flags JVMS §4.6 gives a method; the table keeps its own above them.
pub const ACC_METHOD_MASK: u16 = 0x1FFF;
/// [`MethodInfo::access_flags`]: an exception table follows the bytecode.
pub const M_EXC: u16 = 0x4000;
/// [`MethodInfo::access_flags`]: a line-number table follows the bytecode
/// (and its exception table).
pub const M_LNT: u16 = 0x8000;
/// Bytes of `max_stack`, `max_locals` and `code_len` before a method's
/// bytecode.
pub const CODE_PREAMBLE: usize = 6;

pub(crate) mod hdr {
    pub const MAGIC: usize = 0;
    pub const TOTAL_WORDS: usize = 1;
    pub const BODY_LEN: usize = 2;
    pub const CP_COUNT: usize = 3;
    pub const FIELDS_LEN: usize = 4;
    pub const STATICS_LEN: usize = 5;
    pub const IFACES_LEN: usize = 6;
    pub const METHODS_LEN: usize = 7;
    pub const MREFS_LEN: usize = 8;
    pub const FREFS_LEN: usize = 9;
    pub const METHODS_OFF: usize = 10;
    pub const MREFS_OFF: usize = 11;
    pub const BSM_OFF: usize = 12;
    pub const ACCESS_FLAGS: usize = 13;
    pub const NAME_REF: usize = 14;
    pub const SUPER_REF: usize = 15;
    pub const SOURCE_FILE_REF: usize = 16;
    pub const OWN_SLOTS: usize = 17;
    pub const NAME_HASH: usize = 18;
    pub const SUPER_HASH: usize = 20;
    pub const SUPER_IDX: usize = 22;
    pub const POOL_REL: usize = 23;
    pub const POOL_WORDS: usize = 25;
}

/// Word index of `super_idx`, for the section builder that fills it in.
pub const SUPER_IDX_WORD: usize = hdr::SUPER_IDX;
/// Word index of `pool_rel` (two words) and of `pool_words`, likewise.
pub const POOL_REL_WORD: usize = hdr::POOL_REL;
pub const POOL_WORDS_WORD: usize = hdr::POOL_WORDS;

/// A record stored inline in the table.
///
/// # Safety
/// Implementors are `#[repr(C)]` structs made only of `u16` fields: size a
/// multiple of two, alignment two, no padding, every bit pattern valid.
/// That is what lets a `&[u16]` region be viewed as `&[T]`.
pub unsafe trait WordRecord: Copy {
    const WORDS: usize;
}

/// A field this class declares.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldInfo {
    /// Ref of the field's name.
    pub name_ref: u16,
    /// Ref of its descriptor.
    pub desc_ref: u16,
    /// Low 12 bits: for an instance field, its first slot among this
    /// class's own instance fields; for a static, its position among the
    /// class's statics. High 4 bits: its kind.
    slot_kind: u16,
}

impl FieldInfo {
    /// The third word: `slot` and `kind` packed.
    pub(crate) const fn pack(slot: usize, kind: u8) -> u16 {
        slot as u16 | (kind as u16) << 12
    }

    pub(crate) fn slot_kind(&self) -> u16 {
        self.slot_kind
    }

    /// First slot of the field, counted from the class's own first slot
    /// (instance field) or the field's position among the statics.
    #[inline]
    pub fn slot(&self) -> usize {
        (self.slot_kind & 0x0FFF) as usize
    }

    /// `KIND_*`: what the field's default is and whether it takes two slots.
    #[inline]
    pub fn kind(&self) -> u8 {
        (self.slot_kind >> 12) as u8
    }
}

/// A directly implemented interface.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IfaceInfo {
    /// `Utf8` ref of the interface name.
    pub utf8_ref: u16,
    hash_lo: u16,
    hash_hi: u16,
}

impl IfaceInfo {
    /// [`crate::name_hash`] of the interface name.
    #[inline]
    pub fn hash(&self) -> u32 {
        self.hash_lo as u32 | (self.hash_hi as u32) << 16
    }
}

/// A method this class declares.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MethodInfo {
    /// Ref of the method's name.
    pub name_ref: u16,
    /// Ref of its descriptor.
    pub desc_ref: u16,
    /// Body offset of the bytecode; 0 for a method without any (native or
    /// abstract). `max_stack`, `max_locals` and the code's length precede
    /// it at −6, −4 and −2.
    pub code_offset: u16,
    /// The method's flags ([`ACC_METHOD_MASK`]) and the table's own above
    /// them: [`M_EXC`], [`M_LNT`].
    pub access_flags: u16,
    sig_lo: u16,
    sig_hi: u16,
}

impl MethodInfo {
    /// [`crate::sig_hash`] of the method's name and descriptor.
    #[inline]
    pub fn sig_hash(&self) -> u32 {
        self.sig_lo as u32 | (self.sig_hi as u32) << 16
    }

    /// Has bytecode.
    #[inline]
    pub fn has_code(&self) -> bool {
        self.code_offset != 0
    }
}

/// What an invoke site names: its argument count, which is all it needs
/// before it resolves, and the three names a miss resolves by.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MethodrefDesc {
    pub class_ref: u16,
    pub name_ref: u16,
    pub desc_ref: u16,
    argc_flags: u16,
}

impl MethodrefDesc {
    /// Parameters, excluding `this`.
    #[inline]
    pub fn argc(&self) -> u8 {
        self.argc_flags as u8
    }

    #[inline]
    pub fn flags(&self) -> u8 {
        (self.argc_flags >> 8) as u8
    }

    /// The entry is an `InterfaceMethodref`.
    #[inline]
    pub fn is_interface(&self) -> bool {
        self.flags() & MREF_INTERFACE != 0
    }
}

/// What a field access names.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldrefDesc {
    pub class_ref: u16,
    pub name_ref: u16,
    pub desc_ref: u16,
}

/// A `String` constant: its bytes and which literal of the section it is.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StringDesc {
    /// Ref of the string's bytes.
    pub utf8_ref: u16,
    /// Row of the section's literal pool, or [`LIT_NONE`].
    pub lit: u16,
}

// SAFETY: `#[repr(C)]`, three `u16` fields and nothing else (size 6,
// asserted below).
unsafe impl WordRecord for FieldInfo {
    const WORDS: usize = 3;
}
// SAFETY: `#[repr(C)]`, three `u16` fields and nothing else (size 6).
unsafe impl WordRecord for IfaceInfo {
    const WORDS: usize = 3;
}
// SAFETY: `#[repr(C)]`, six `u16` fields and nothing else (size 12,
// alignment 2, asserted below).
unsafe impl WordRecord for MethodInfo {
    const WORDS: usize = 6;
}
// SAFETY: `#[repr(C)]`, four `u16` fields and nothing else (size 8).
unsafe impl WordRecord for MethodrefDesc {
    const WORDS: usize = 4;
}
// SAFETY: `#[repr(C)]`, three `u16` fields and nothing else (size 6).
unsafe impl WordRecord for FieldrefDesc {
    const WORDS: usize = 3;
}
// SAFETY: `#[repr(C)]`, two `u16` fields and nothing else (size 4).
unsafe impl WordRecord for StringDesc {
    const WORDS: usize = 2;
}

const _: () = assert!(core::mem::size_of::<FieldInfo>() == 6);
const _: () = assert!(core::mem::size_of::<IfaceInfo>() == 6);
const _: () = assert!(core::mem::size_of::<MethodInfo>() == 12);
const _: () = assert!(core::mem::size_of::<MethodrefDesc>() == 8);
const _: () = assert!(core::mem::size_of::<FieldrefDesc>() == 6);
const _: () = assert!(core::mem::size_of::<StringDesc>() == 4);
const _: () = assert!(core::mem::align_of::<MethodInfo>() == 2);

/// View a word region as records. The region's length must be a multiple
/// of the record size (the header's counts make it so).
#[inline]
fn words_as<T: WordRecord>(w: &[u16]) -> &[T] {
    debug_assert!(w.len().is_multiple_of(T::WORDS));
    // SAFETY: `WordRecord`'s contract — `T` is a `#[repr(C)]` record of
    // `u16`s, so alignment 2 (that of `w`), no padding and no invalid bit
    // patterns; the length is the region's, in whole records.
    unsafe { core::slice::from_raw_parts(w.as_ptr().cast::<T>(), w.len() / T::WORDS) }
}

/// One class's link table, read in place, with the pool of the section
/// it belongs to.
#[derive(Clone, Copy, Debug)]
pub struct Link<'a> {
    words: &'a [u16],
    pool: &'a [u8],
}

impl<'a> Link<'a> {
    /// A table from its words and its section's pool. Checks the header's
    /// magic and that `total_words` is the slice's length — nothing deeper;
    /// that is [`Self::validate`]'s job, done once when a set is built or
    /// installed. That `pool` is where the header's pool words say is the
    /// section's to check ([`crate::ClassSection`]).
    pub fn new(words: &'a [u16], pool: &'a [u8]) -> Result<Self, LinkError> {
        if words.len() < HEADER_WORDS
            || words[hdr::MAGIC] != LINK_MAGIC
            || words[hdr::TOTAL_WORDS] as usize != words.len()
        {
            return Err(LinkError::BadHeader);
        }
        // The regions must tile the table in order, so that every slice an
        // accessor takes is in bounds by construction.
        let l = Link { words, pool };
        let cp_end = HEADER_WORDS + l.cp_count() + tag_words(l.cp_count());
        let members_end = cp_end + 3 * l.fields_len() + 3 * l.statics_len() + 3 * l.ifaces_len();
        if members_end != l.methods_off()
            || l.methods_off() + 6 * l.methods_len() != l.mrefs_off()
            || l.strs_off() > words.len()
        {
            return Err(LinkError::BadHeader);
        }
        Ok(l)
    }

    /// A table from its bytes, which must be 2-byte aligned (the section
    /// writer 4-aligns them), and its section's pool.
    pub fn from_bytes(bytes: &'a [u8], pool: &'a [u8]) -> Result<Self, LinkError> {
        if !(bytes.as_ptr() as usize).is_multiple_of(2) {
            return Err(LinkError::Misaligned);
        }
        if !bytes.len().is_multiple_of(2) {
            return Err(LinkError::BadHeader);
        }
        // Little-endian target only (asserted at the crate root), so the
        // words read as written.
        // SAFETY: 2-aligned, even length; every bit pattern is a valid
        // `u16`; the lifetime is the bytes'.
        let words =
            unsafe { core::slice::from_raw_parts(bytes.as_ptr().cast::<u16>(), bytes.len() / 2) };
        Self::new(words, pool)
    }

    /// A table from a pointer to its first word; the pool is where the
    /// table's header says.
    ///
    /// # Safety
    /// `ptr` must point at a table that [`crate::ClassSection::class`]
    /// handed out, alive for `'a`: the table's `total_words` (word 1) is
    /// its length, and its pool words were checked there to name the
    /// section's pool, which lives as long.
    pub unsafe fn from_raw(ptr: *const u16) -> Self {
        // SAFETY: the caller's contract: word 1 is within any table, and
        // the `total_words` it holds, starting at `ptr`, are the table.
        let words =
            unsafe { core::slice::from_raw_parts(ptr, *ptr.add(hdr::TOTAL_WORDS) as usize) };
        let l = Link { words, pool: &[] };
        // SAFETY: the caller's contract: `pool_rel` bytes past the table's
        // first byte lie `4 * pool_words` bytes of the same section.
        let pool = unsafe {
            core::slice::from_raw_parts(ptr.cast::<u8>().add(l.pool_rel()), l.pool_len())
        };
        Link { words, pool }
    }

    /// The table's words.
    #[inline]
    pub fn words(&self) -> &'a [u16] {
        self.words
    }

    /// The section's `Utf8` pool.
    #[inline]
    pub fn pool(&self) -> &'a [u8] {
        self.pool
    }

    /// The bytes `Utf8` ref `r` names.
    #[inline]
    pub fn utf8_ref(&self, r: usize) -> Option<&'a [u8]> {
        pool_utf8(self.pool, r)
    }

    /// Byte distance from the table's first byte to the pool's.
    #[inline]
    pub fn pool_rel(&self) -> usize {
        self.word32(hdr::POOL_REL) as usize
    }

    /// The pool's length in bytes, as the header gives it.
    #[inline]
    pub fn pool_len(&self) -> usize {
        POOL_ALIGN * self.words[hdr::POOL_WORDS] as usize
    }

    /// Pointer to the first word — what a 12-byte class-table entry keeps.
    #[inline]
    pub fn as_ptr(&self) -> *const u16 {
        self.words.as_ptr()
    }

    #[inline]
    fn word32(&self, w: usize) -> u32 {
        self.words[w] as u32 | (self.words[w + 1] as u32) << 16
    }

    #[inline]
    pub fn total_words(&self) -> usize {
        self.words[hdr::TOTAL_WORDS] as usize
    }
    /// The body's length in bytes.
    #[inline]
    pub fn body_len(&self) -> usize {
        self.words[hdr::BODY_LEN] as usize
    }
    #[inline]
    pub fn cp_count(&self) -> usize {
        self.words[hdr::CP_COUNT] as usize
    }
    #[inline]
    pub fn fields_len(&self) -> usize {
        self.words[hdr::FIELDS_LEN] as usize
    }
    #[inline]
    pub fn statics_len(&self) -> usize {
        self.words[hdr::STATICS_LEN] as usize
    }
    #[inline]
    pub fn ifaces_len(&self) -> usize {
        self.words[hdr::IFACES_LEN] as usize
    }
    #[inline]
    pub fn methods_len(&self) -> usize {
        self.words[hdr::METHODS_LEN] as usize
    }
    #[inline]
    pub fn mrefs_len(&self) -> usize {
        self.words[hdr::MREFS_LEN] as usize
    }
    #[inline]
    pub fn frefs_len(&self) -> usize {
        self.words[hdr::FREFS_LEN] as usize
    }
    /// `String` entries: the last region runs to the end of the table, less
    /// the pad word.
    #[inline]
    pub fn strs_len(&self) -> usize {
        (self.words.len() - self.strs_off()) / 2
    }
    /// Slots this class's own instance fields take.
    #[inline]
    pub fn own_slots(&self) -> usize {
        self.words[hdr::OWN_SLOTS] as usize
    }
    /// The superclass's position in the section's directory; `None` when
    /// it is not in the section (see [`SUPER_NONE`]).
    #[inline]
    pub fn super_idx(&self) -> Option<usize> {
        let w = self.words[hdr::SUPER_IDX];
        (w != SUPER_NONE).then_some(w as usize)
    }
    /// Word offset of the Fieldref descriptors, right after the Methodrefs'.
    #[inline]
    pub fn frefs_off(&self) -> usize {
        self.mrefs_off() + 4 * self.mrefs_len()
    }
    /// Word offset of the String descriptors, right after the Fieldrefs'.
    #[inline]
    pub fn strs_off(&self) -> usize {
        self.frefs_off() + 3 * self.frefs_len()
    }
    #[inline]
    pub fn methods_off(&self) -> usize {
        self.words[hdr::METHODS_OFF] as usize
    }
    #[inline]
    pub fn mrefs_off(&self) -> usize {
        self.words[hdr::MREFS_OFF] as usize
    }
    /// Body offset of the bootstrap entries; 0 = none.
    #[inline]
    pub fn bsm_off(&self) -> usize {
        self.words[hdr::BSM_OFF] as usize
    }
    #[inline]
    pub fn access_flags(&self) -> u16 {
        self.words[hdr::ACCESS_FLAGS]
    }
    /// `Utf8` ref of this class's name.
    #[inline]
    pub fn name_ref(&self) -> usize {
        self.words[hdr::NAME_REF] as usize
    }
    /// `Utf8` ref of the superclass name; 0 = no superclass.
    #[inline]
    pub fn super_ref(&self) -> usize {
        self.words[hdr::SUPER_REF] as usize
    }
    /// `Utf8` ref of the `SourceFile` name; 0 = none.
    #[inline]
    pub fn source_file_ref(&self) -> usize {
        self.words[hdr::SOURCE_FILE_REF] as usize
    }
    /// [`crate::name_hash`] of this class's name.
    #[inline]
    pub fn name_hash(&self) -> u32 {
        self.word32(hdr::NAME_HASH)
    }
    /// [`crate::name_hash`] of the superclass name; 0 when there is none.
    #[inline]
    pub fn super_hash(&self) -> u32 {
        self.word32(hdr::SUPER_HASH)
    }

    #[inline]
    fn fields_off(&self) -> usize {
        HEADER_WORDS + self.cp_count() + tag_words(self.cp_count())
    }
    #[inline]
    fn statics_off(&self) -> usize {
        self.fields_off() + 3 * self.fields_len()
    }
    #[inline]
    fn ifaces_off(&self) -> usize {
        self.statics_off() + 3 * self.statics_len()
    }

    /// Tag of constant-pool entry `i`; `None` past the pool. 0 for index 0
    /// and the pad slot after a `Long`/`Double`.
    #[inline]
    pub fn cp_tag(&self, i: usize) -> Option<u8> {
        if i >= self.cp_count() {
            return None;
        }
        let w = self.words[HEADER_WORDS + self.cp_count() + i / 2];
        Some(if i.is_multiple_of(2) {
            w as u8
        } else {
            (w >> 8) as u8
        })
    }

    /// The table word of entry `i`: a ref, a word offset or a body offset,
    /// by its tag (see the module's table).
    #[inline]
    pub fn cp_word(&self, i: usize) -> Option<u16> {
        if i >= self.cp_count() {
            return None;
        }
        Some(self.words[HEADER_WORDS + i])
    }

    /// The word of entry `i` when its tag is `tag`.
    #[inline]
    fn word_of(&self, i: usize, tag: u8) -> Option<usize> {
        if self.cp_tag(i)? != tag {
            return None;
        }
        Some(self.words[HEADER_WORDS + i] as usize)
    }

    /// The descriptor at word `w` of the region that starts at word `base`.
    #[inline]
    fn desc_at<T: WordRecord>(&self, region: &'a [T], base: usize, w: usize) -> Option<&'a T> {
        let at = w.checked_sub(base)?;
        if !at.is_multiple_of(T::WORDS) {
            return None;
        }
        region.get(at / T::WORDS)
    }

    /// The descriptor of `String` entry `i`; `None` for any other entry.
    #[inline]
    pub fn string_desc(&self, i: usize) -> Option<&'a StringDesc> {
        let w = self.word_of(i, TAG_STRING)?;
        self.desc_at(self.strings(), self.strs_off(), w)
    }

    /// The String descriptors, in constant-pool order.
    #[inline]
    pub fn strings(&self) -> &'a [StringDesc] {
        let off = self.strs_off();
        words_as(&self.words[off..off + 2 * self.strs_len()])
    }

    /// The descriptor of `Methodref` / `InterfaceMethodref` entry `i`.
    #[inline]
    pub fn methodref_desc(&self, i: usize) -> Option<&'a MethodrefDesc> {
        if !is_methodref(self.cp_tag(i)?) {
            return None;
        }
        let w = self.words[HEADER_WORDS + i] as usize;
        self.desc_at(self.methodrefs(), self.mrefs_off(), w)
    }

    /// The descriptor of `Fieldref` entry `i`.
    #[inline]
    pub fn fieldref_desc(&self, i: usize) -> Option<&'a FieldrefDesc> {
        let w = self.word_of(i, TAG_FIELDREF)?;
        self.desc_at(self.fieldrefs(), self.frefs_off(), w)
    }

    #[inline]
    pub fn fields(&self) -> &'a [FieldInfo] {
        let off = self.fields_off();
        words_as(&self.words[off..off + 3 * self.fields_len()])
    }

    #[inline]
    pub fn static_fields(&self) -> &'a [FieldInfo] {
        let off = self.statics_off();
        words_as(&self.words[off..off + 3 * self.statics_len()])
    }

    #[inline]
    pub fn interfaces(&self) -> &'a [IfaceInfo] {
        let off = self.ifaces_off();
        words_as(&self.words[off..off + 3 * self.ifaces_len()])
    }

    #[inline]
    pub fn methods(&self) -> &'a [MethodInfo] {
        let off = self.methods_off();
        words_as(&self.words[off..off + 6 * self.methods_len()])
    }

    #[inline]
    pub fn methodrefs(&self) -> &'a [MethodrefDesc] {
        let off = self.mrefs_off();
        words_as(&self.words[off..off + 4 * self.mrefs_len()])
    }

    #[inline]
    pub fn fieldrefs(&self) -> &'a [FieldrefDesc] {
        let off = self.frefs_off();
        words_as(&self.words[off..off + 3 * self.frefs_len()])
    }

    /// Position of method `m` in [`Self::methods`].
    #[inline]
    pub fn method_index(&self, m: &MethodInfo) -> Option<usize> {
        let base = self.methods().as_ptr() as usize;
        let at = m as *const MethodInfo as usize;
        if at < base {
            return None;
        }
        let i = (at - base) / core::mem::size_of::<MethodInfo>();
        (i < self.methods_len()).then_some(i)
    }
}

/// A linked class: its table and its body, which is where every read that
/// needs both lives.
#[derive(Clone, Copy, Debug)]
pub struct Linked<'a> {
    pub body: &'a [u8],
    pub link: Link<'a>,
}

/// A bootstrap entry, located in the body and decoded on demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bootstrap {
    /// Constant-pool index of the bootstrap method's `MethodHandle`.
    pub method_ref: u16,
    /// Body offset of the first argument's constant-pool index.
    args_off: u16,
    /// Number of arguments.
    pub num_args: u16,
}

/// `(class name, member name, descriptor)`.
pub type MemberRef<'a> = (&'a [u8], &'a [u8], &'a [u8]);
/// `(bootstrap entry, name, descriptor)`.
pub type DynamicRef<'a> = (u16, &'a [u8], &'a [u8]);

impl<'a> Linked<'a> {
    /// This class's name, as the class file spells it.
    #[inline]
    pub fn name(&self) -> Option<&'a [u8]> {
        self.link.utf8_ref(self.link.name_ref())
    }

    /// The superclass name, `None` when the class has none (it is
    /// `java/lang/Object`). A class that extends Object *does* report
    /// Object here; the runtime recognises that by hash.
    #[inline]
    pub fn super_name(&self) -> Option<&'a [u8]> {
        let r = self.link.super_ref();
        if r == 0 {
            return None;
        }
        self.link.utf8_ref(r)
    }

    /// Name of interface record `f`.
    #[inline]
    pub fn interface_name(&self, f: &IfaceInfo) -> Option<&'a [u8]> {
        self.link.utf8_ref(f.utf8_ref as usize)
    }

    /// The name a `Class` entry `i` refers to.
    #[cfg_attr(not(feature = "hot-in-ram"), inline)]
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn cp_class_name(&self, i: usize) -> Option<&'a [u8]> {
        self.link.utf8_ref(self.link.word_of(i, TAG_CLASS)?)
    }

    /// The names a `Methodref` or `InterfaceMethodref` entry `i` refers to.
    #[cfg_attr(not(feature = "hot-in-ram"), inline)]
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn cp_methodref(&self, i: usize) -> Option<MemberRef<'a>> {
        let d = self.link.methodref_desc(i)?;
        self.member(d.class_ref, d.name_ref, d.desc_ref)
    }

    /// The names a `Fieldref` entry `i` refers to.
    #[cfg_attr(not(feature = "hot-in-ram"), inline)]
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn cp_fieldref(&self, i: usize) -> Option<MemberRef<'a>> {
        let d = self.link.fieldref_desc(i)?;
        self.member(d.class_ref, d.name_ref, d.desc_ref)
    }

    #[inline]
    fn member(&self, class: u16, name: u16, desc: u16) -> Option<MemberRef<'a>> {
        let l = &self.link;
        Some((
            l.utf8_ref(class as usize)?,
            l.utf8_ref(name as usize)?,
            l.utf8_ref(desc as usize)?,
        ))
    }

    /// The bytes of `String` entry `i`'s constant.
    #[inline]
    pub fn cp_string_utf8(&self, i: usize) -> Option<&'a [u8]> {
        self.link
            .utf8_ref(self.link.string_desc(i)?.utf8_ref as usize)
    }

    /// `Integer` entry `i`.
    #[inline]
    pub fn cp_integer(&self, i: usize) -> Option<i32> {
        Some(be32(self.body, self.link.word_of(i, TAG_INTEGER)?)? as i32)
    }

    /// `Float` entry `i`.
    #[inline]
    pub fn cp_float(&self, i: usize) -> Option<f32> {
        be32(self.body, self.link.word_of(i, TAG_FLOAT)?).map(f32::from_bits)
    }

    #[inline]
    fn cp_wide(&self, i: usize, tag: u8) -> Option<u64> {
        let off = self.link.word_of(i, tag)?;
        let hi = be32(self.body, off)? as u64;
        Some(hi << 32 | be32(self.body, off + 4)? as u64)
    }

    /// `Long` entry `i`.
    #[inline]
    pub fn cp_long(&self, i: usize) -> Option<i64> {
        self.cp_wide(i, TAG_LONG).map(|v| v as i64)
    }

    /// `Double` entry `i`.
    #[inline]
    pub fn cp_double(&self, i: usize) -> Option<f64> {
        self.cp_wide(i, TAG_DOUBLE).map(f64::from_bits)
    }

    /// `(reference kind, constant-pool index of the target)` of
    /// `MethodHandle` entry `i`.
    #[inline]
    pub fn cp_method_handle(&self, i: usize) -> Option<(u8, u16)> {
        let off = self.link.word_of(i, TAG_METHOD_HANDLE)?;
        Some((*self.body.get(off)?, be16(self.body, off + 1)?))
    }

    /// The descriptor `MethodType` entry `i` refers to.
    #[inline]
    pub fn cp_method_type(&self, i: usize) -> Option<&'a [u8]> {
        self.link.utf8_ref(self.link.word_of(i, TAG_METHOD_TYPE)?)
    }

    /// `(bootstrap entry, name, descriptor)` of `InvokeDynamic` entry `i`.
    #[inline]
    pub fn cp_invoke_dynamic(&self, i: usize) -> Option<DynamicRef<'a>> {
        self.dynamic(self.link.word_of(i, TAG_INVOKE_DYNAMIC)?)
    }

    /// The same of `Dynamic` entry `i`.
    #[inline]
    pub fn cp_dynamic(&self, i: usize) -> Option<DynamicRef<'a>> {
        self.dynamic(self.link.word_of(i, TAG_DYNAMIC)?)
    }

    fn dynamic(&self, off: usize) -> Option<DynamicRef<'a>> {
        Some((
            be16(self.body, off)?,
            self.link.utf8_ref(be16(self.body, off + 2)? as usize)?,
            self.link.utf8_ref(be16(self.body, off + 4)? as usize)?,
        ))
    }

    /// Bootstrap entries this class has.
    pub fn bootstraps(&self) -> usize {
        match self.link.bsm_off() {
            0 => 0,
            base => be16(self.body, base).unwrap_or(0) as usize,
        }
    }

    /// Bootstrap entry `idx`.
    pub fn bootstrap(&self, idx: u16) -> Option<Bootstrap> {
        if idx as usize >= self.bootstraps() {
            return None;
        }
        let mut pos = self.link.bsm_off() + 2;
        for _ in 0..idx {
            pos += 4 + 2 * be16(self.body, pos + 2)? as usize;
        }
        Some(Bootstrap {
            method_ref: be16(self.body, pos)?,
            num_args: be16(self.body, pos + 2)?,
            args_off: u16::try_from(pos + 4).ok()?,
        })
    }

    /// Constant-pool index of argument `k` of `b`.
    pub fn bootstrap_arg(&self, b: &Bootstrap, k: usize) -> Option<u16> {
        if k >= b.num_args as usize {
            return None;
        }
        be16(self.body, b.args_off as usize + 2 * k)
    }

    #[inline]
    pub fn method_name(&self, m: &MethodInfo) -> Option<&'a [u8]> {
        self.link.utf8_ref(m.name_ref as usize)
    }

    #[inline]
    pub fn method_descriptor(&self, m: &MethodInfo) -> Option<&'a [u8]> {
        self.link.utf8_ref(m.desc_ref as usize)
    }

    /// The preamble word `before` bytes ahead of `m`'s bytecode; 0 for a
    /// method without any.
    ///
    /// A validated table puts the code at least [`CODE_PREAMBLE`] bytes in;
    /// on any other, a smaller offset wraps to one `be16` refuses (a plain
    /// subtraction panicked in a test build: the `papk` fuzz target).
    #[inline]
    fn preamble(&self, m: &MethodInfo, before: usize) -> u16 {
        if m.code_offset == 0 {
            return 0;
        }
        be16(self.body, (m.code_offset as usize).wrapping_sub(before)).unwrap_or(0)
    }

    /// `max_stack` of method `m`; 0 for a method without bytecode.
    #[inline]
    pub fn method_max_stack(&self, m: &MethodInfo) -> u16 {
        self.preamble(m, 6)
    }

    /// `max_locals` of method `m`; 0 for a method without bytecode.
    #[inline]
    pub fn method_max_locals(&self, m: &MethodInfo) -> u16 {
        self.preamble(m, 4)
    }

    /// Length of method `m`'s bytecode; 0 for a method without any.
    #[inline]
    pub fn method_code_len(&self, m: &MethodInfo) -> usize {
        self.preamble(m, 2) as usize
    }

    /// The bytecode of method `m`; empty for a method without any.
    #[inline]
    pub fn method_code(&self, m: &MethodInfo) -> &'a [u8] {
        let start = m.code_offset as usize;
        self.body
            .get(start..start + self.method_code_len(m))
            .unwrap_or(&[])
    }

    /// The entries of `N` bytes after their count at `at`; empty when they
    /// overrun the body.
    fn counted<const N: usize>(&self, at: usize) -> &'a [[u8; N]] {
        be16(self.body, at)
            .and_then(|n| self.body.get(at + 2..at + 2 + N * n as usize))
            .map_or(&[], |b| b.as_chunks::<N>().0)
    }

    /// Method `m`'s exception table: big-endian `start`, `end`, `handler`,
    /// `catch_type` an entry (JVMS §4.7.3). Empty when it has none.
    pub fn exception_table(&self, m: &MethodInfo) -> &'a [[u8; 8]] {
        if m.code_offset == 0 || m.access_flags & M_EXC == 0 {
            return &[];
        }
        self.counted(m.code_offset as usize + self.method_code_len(m))
    }

    /// Method `m`'s line-number table: big-endian `start_pc`, `line` an entry
    /// (JVMS §4.7.12). Empty when it has none.
    pub fn line_table(&self, m: &MethodInfo) -> &'a [[u8; 4]] {
        if m.code_offset == 0 || m.access_flags & M_LNT == 0 {
            return &[];
        }
        let mut at = m.code_offset as usize + self.method_code_len(m);
        if m.access_flags & M_EXC != 0 {
            at += 2 + 8 * be16(self.body, at).unwrap_or(0) as usize;
        }
        self.counted(at)
    }

    #[inline]
    pub fn field_name(&self, f: &FieldInfo) -> Option<&'a [u8]> {
        self.link.utf8_ref(f.name_ref as usize)
    }

    #[inline]
    pub fn field_descriptor(&self, f: &FieldInfo) -> Option<&'a [u8]> {
        self.link.utf8_ref(f.desc_ref as usize)
    }

    /// The `SourceFile` name, when the class carries one.
    #[inline]
    pub fn source_file(&self) -> Option<&'a [u8]> {
        match self.link.source_file_ref() {
            0 => None,
            r => self.link.utf8_ref(r),
        }
    }
}
