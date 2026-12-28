// SPDX-License-Identifier: GPL-3.0-only
//! What a class file and a linked class both are made of: the constant-pool
//! tags, big-endian reads, the method flags, the `Utf8` pool's entries. The
//! class file itself is read by the builder ([`crate::build`]) and by nobody
//! else: a section holds linked classes ([`crate::layout`]).

use crate::error::LinkError;

/// Every offset a table stores is a `u16`; a class file past this is
/// refused at link time rather than truncated.
pub const MAX_CLASS_BYTES: usize = u16::MAX as usize;

pub const TAG_UTF8: u8 = 1;
pub const TAG_INTEGER: u8 = 3;
pub const TAG_FLOAT: u8 = 4;
pub const TAG_LONG: u8 = 5;
pub const TAG_DOUBLE: u8 = 6;
pub const TAG_CLASS: u8 = 7;
pub const TAG_STRING: u8 = 8;
pub const TAG_FIELDREF: u8 = 9;
pub const TAG_METHODREF: u8 = 10;
pub const TAG_INTERFACE_METHODREF: u8 = 11;
pub const TAG_NAME_AND_TYPE: u8 = 12;
pub const TAG_METHOD_HANDLE: u8 = 15;
pub const TAG_METHOD_TYPE: u8 = 16;
pub const TAG_DYNAMIC: u8 = 17;
pub const TAG_INVOKE_DYNAMIC: u8 = 18;
pub const TAG_MODULE: u8 = 19;
pub const TAG_PACKAGE: u8 = 20;

/// Is `tag` a `Methodref` or `InterfaceMethodref` — the entries that get a
/// descriptor.
#[inline]
pub const fn is_methodref(tag: u8) -> bool {
    matches!(tag, TAG_METHODREF | TAG_INTERFACE_METHODREF)
}

/// Is `tag` one of the constants whose value stays in the body, and how
/// many bytes is it there. `InvokeDynamic` and `Dynamic` are the bootstrap
/// entry's index and the name's and descriptor's refs; `MethodHandle` its
/// kind and the constant-pool index of its target.
pub const fn body_entry_len(tag: u8) -> Option<usize> {
    match tag {
        TAG_INTEGER | TAG_FLOAT => Some(4),
        TAG_LONG | TAG_DOUBLE => Some(8),
        TAG_METHOD_HANDLE => Some(3),
        TAG_DYNAMIC | TAG_INVOKE_DYNAMIC => Some(6),
        _ => None,
    }
}

/// Big-endian `u16` at `off` in the class bytes.
#[inline]
pub fn be16(d: &[u8], off: usize) -> Option<u16> {
    let b = d.get(off..off.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

/// Big-endian `u32` at `off` in the class bytes.
#[inline]
pub fn be32(d: &[u8], off: usize) -> Option<u32> {
    let b = d.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Pool entries are 4-aligned, and a `Utf8` ref counts 4-byte units.
pub const POOL_ALIGN: usize = 4;
/// A ref is a `u16` and so is the pool's length in units: what that reaches.
pub const MAX_POOL_BYTES: usize = POOL_ALIGN * u16::MAX as usize;

/// The bytes of the pool entry `r` refers to.
#[inline]
pub fn pool_utf8(pool: &[u8], r: usize) -> Option<&[u8]> {
    utf8_at(pool, POOL_ALIGN * r)
}

/// The bytes of a `Utf8` entry whose data (`[u16 len][bytes]`) starts at
/// `off` — in a standard class file, or in a section's pool.
#[inline]
pub fn utf8_at(class: &[u8], off: usize) -> Option<&[u8]> {
    let len = be16(class, off)? as usize;
    class.get(off + 2..off + 2 + len)
}

/// A name the runtime decodes without re-checking must be UTF-8.
pub(crate) fn check_utf8(bytes: &[u8], cp_index: usize) -> Result<(), LinkError> {
    core::str::from_utf8(bytes)
        .map(|_| ())
        .map_err(|_| LinkError::BadUtf8 {
            cp: cp_index as u16,
        })
}

/// Words the packed tag bytes take.
#[inline]
pub const fn tag_words(cp_count: usize) -> usize {
    cp_count.div_ceil(2)
}
