// SPDX-License-Identifier: GPL-3.0-only
//! Pack-time linking of JVM class files.
//!
//! A class file is standard JVM bytes; everything the interpreter needs to
//! *find* things in it — where each constant lies, which methods and fields
//! it declares, what a call site's descriptor means — used to be parsed into
//! RAM the first time a class was touched (`Parsed`, ~360 B a class, the
//! largest heap consumer on the device). This crate works that out once, at
//! pack time for an app and at firmware-build time for the framework, and
//! writes a **linked class** instead: a table of fixed-width records read in
//! place from flash, and a body with the bytecode and what has no fixed
//! width. It adds what the parser never had: a hash per method signature and
//! per superclass / interface name, so resolution compares integers, and an
//! argument count per `Methodref`, so an invoke learns it from one read.
//! Nothing of the class file's own framing is left (layout 4, 2026-12).
//!
//! Three layers, all sized for `u16` offsets (a class file is at most
//! 65,535 bytes):
//!
//! - [`Linked`]: one class, its table a [`Link`] (see [`layout`]).
//! - [`ClassSection`]: a set of linked classes and the pool their names are
//!   in, plus an [`IndexEntry`] array sorted by name hash and the set's
//!   string constants deduplicated into a [`Literal`] pool — the payload of
//!   a PAPK `CLSS` section and, byte for byte, the framework corpus embedded
//!   in firmware. One reader serves both.
//! - [`build`] (feature `build`, needs `alloc`): the builder.
//!
//! [`Linked::validate`] checks a class without its class file: everything
//! the runtime takes on trust, held to the rest of the table, the body and
//! the pool. The builder's output passes it, and unlinks to a class file
//! that links to the same bytes ([`build::unlinked`]); the tests and the
//! `link_class` fuzz target hold it to both.
//!
//! Names are hashed as the class file spells them. Under `--shrink` the
//! files are already renamed when they get here, so the hashes match what
//! the runtime computes over its own (shrunk) constants.

#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "build")]
extern crate alloc;

// The tables are little-endian and read in place as `u16` words; a
// big-endian target would need byte swaps this crate does not do.
#[cfg(target_endian = "big")]
compile_error!(
    "class-link reads little-endian tables in place; big-endian targets are unsupported"
);

pub mod bytecode;
pub mod classfile;
pub mod descriptor;
mod error;
pub mod hash;
pub mod layout;
pub mod section;
mod validate;

#[cfg(feature = "build")]
pub mod build;
#[cfg(feature = "build")]
mod linker;

#[cfg(all(test, feature = "build"))]
mod fixture;
#[cfg(all(test, feature = "build"))]
mod tests;

pub use descriptor::count_args;
pub use error::LinkError;
pub use hash::{name_hash, sig_hash, string_hash};
pub use layout::{
    field_kind, kind_slots, Bootstrap, DynamicRef, FieldInfo, FieldrefDesc, IfaceInfo, Link,
    Linked, MemberRef, MethodInfo, MethodrefDesc, StringDesc, HEADER_WORDS, KIND_DOUBLE,
    KIND_FLOAT, KIND_INT, KIND_LONG, KIND_REF, LINK_MAGIC, LIT_NONE, MREF_INTERFACE, M_EXC, M_LNT,
    SUPER_NONE,
};
pub use section::{
    cross_collisions, hash_in_sorted, ClassSection, IndexEntry, Literal, Literals, LIT_UTF8,
    MAX_LITERALS,
};
