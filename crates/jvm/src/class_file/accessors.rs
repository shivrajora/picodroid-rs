// SPDX-License-Identifier: GPL-3.0-only
//! Reads through the link table: constant-pool entries, members, code.
//! Every accessor is a few loads from flash; none allocates or parses.

use class_link::classfile::TAG_CLASS;

use super::{Bootstrap, ClassFile, ExceptionTable, FieldInfo, IfaceInfo, MethodInfo};
use crate::names::c;

/// The hash of `java/lang/Object`'s loaded spelling: a class whose
/// superclass hashes to this — and spells it — extends Object, which the
/// hierarchy walks treat as having no superclass.
const OBJECT_HASH: u32 = class_link::name_hash(c::java_lang_Object.as_bytes());

impl ClassFile {
    /// Methods declared in this class.
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn methods(&self) -> &'static [MethodInfo] {
        self.link().methods()
    }

    /// Non-static instance fields declared in this class.
    #[inline]
    pub fn fields(&self) -> &'static [FieldInfo] {
        self.link().fields()
    }

    /// Static fields declared in this class.
    #[inline]
    pub fn static_fields(&self) -> &'static [FieldInfo] {
        self.link().static_fields()
    }

    /// Returns the descriptor bytes for the given FieldInfo (e.g. `b"I"`, `b"Lfoo/Bar;"`).
    #[inline]
    pub fn field_descriptor(&self, fi: &FieldInfo) -> Option<&'static [u8]> {
        self.view().field_descriptor(fi)
    }

    /// The directly implemented interfaces: each with its name's ref and
    /// hash, so a hierarchy check compares integers first.
    #[inline]
    pub fn interfaces(&self) -> &'static [IfaceInfo] {
        self.link().interfaces()
    }

    /// The name of interface record `f`.
    #[inline]
    pub fn iface_name(&self, f: &IfaceInfo) -> Option<&'static [u8]> {
        self.view().interface_name(f)
    }

    /// Returns the Utf8 name bytes for the Nth implemented interface (0-based).
    pub fn interface_name(&self, pos: usize) -> Option<&'static [u8]> {
        self.iface_name(self.interfaces().get(pos)?)
    }

    /// Bootstrap entry `idx`, decoded from flash.
    #[inline]
    pub fn bootstrap_method(&self, idx: u16) -> Option<Bootstrap> {
        self.view().bootstrap(idx)
    }

    /// CP index of bootstrap argument `k` of `b`.
    #[inline]
    pub fn bootstrap_argument(&self, b: &Bootstrap, k: usize) -> Option<u16> {
        self.view().bootstrap_arg(b, k)
    }

    /// The method's exception table, read from the body right after its
    /// bytecode. Empty for a method without one.
    pub fn exception_table(&self, m: &MethodInfo) -> ExceptionTable {
        ExceptionTable {
            entries: self.view().exception_table(m).iter(),
        }
    }

    /// Raw access flags bitset.
    #[inline]
    pub fn access_flags(&self) -> u16 {
        self.link().access_flags()
    }

    /// Returns the Utf8 bytes for this class's name (e.g. b"apps/HelloWorld").
    #[inline]
    pub fn class_name(&self) -> Option<&'static [u8]> {
        Some(self.scanned_name())
    }

    /// The literal-pool row of `String` entry `index` in the class's
    /// section; `None` when the entry is not a `String`.
    #[inline]
    pub fn cp_string_literal(&self, index: u16) -> Option<u16> {
        Some(self.view().link.string_desc(index as usize)?.lit)
    }

    /// Resolves a CONSTANT_String CP entry to its Utf8 bytes.
    pub fn cp_string_utf8(&self, index: u16) -> Option<&'static [u8]> {
        self.view().cp_string_utf8(index as usize)
    }

    /// Resolves a CONSTANT_Methodref or CONSTANT_InterfaceMethodref to
    /// (class_name_utf8, method_name_utf8, descriptor_utf8).
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn cp_methodref(&self, index: u16) -> Option<super::MemberRef<'static>> {
        self.view().cp_methodref(index as usize)
    }

    /// The pack-time descriptor of a `Methodref` / `InterfaceMethodref`
    /// entry: its argument count without touching a name.
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn methodref_desc(&self, index: u16) -> Option<&'static super::MethodrefDesc> {
        self.link().methodref_desc(index as usize)
    }

    /// Returns the raw bytecode slice for a method.
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn method_code(&self, m: &MethodInfo) -> &'static [u8] {
        self.view().method_code(m)
    }

    /// `code_length` of method `m`; 0 for a method without bytecode.
    #[inline]
    pub fn method_code_len(&self, m: &MethodInfo) -> usize {
        self.view().method_code_len(m)
    }

    /// `max_stack` of method `m`; 0 for a method without bytecode.
    #[inline]
    pub fn method_max_stack(&self, m: &MethodInfo) -> u16 {
        self.view().method_max_stack(m)
    }

    /// `max_locals` of method `m`; 0 for a method without bytecode.
    #[inline]
    pub fn method_max_locals(&self, m: &MethodInfo) -> u16 {
        self.view().method_max_locals(m)
    }

    /// Method `m`'s name.
    #[inline]
    pub fn method_name(&self, m: &MethodInfo) -> Option<&'static [u8]> {
        #[cfg(test)]
        super::METHOD_NAME_READS.with(|n| n.set(n.get() + 1));
        self.view().method_name(m)
    }

    /// Method `m`'s descriptor.
    #[inline]
    pub fn method_descriptor(&self, m: &MethodInfo) -> Option<&'static [u8]> {
        self.view().method_descriptor(m)
    }

    /// Resolves a CONSTANT_Class CP entry to its class name Utf8 bytes.
    pub fn cp_class_name(&self, index: u16) -> Option<&'static [u8]> {
        self.view().cp_class_name(index as usize)
    }

    /// Returns the Utf8 bytes for this class's super class name (e.g. b"apps/Animal").
    /// Returns None if this class directly extends java/lang/Object.
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn super_class_name(&self) -> Option<&'static [u8]> {
        let v = self.view();
        let name = v.super_name()?;
        if v.link.super_hash() == OBJECT_HASH && name == c::java_lang_Object.as_bytes() {
            return None;
        }
        Some(name)
    }

    /// [`class_link::name_hash`] of the superclass name; 0 when the class
    /// has none. Object's own hash for a class that extends Object — the
    /// walks compare against [`Self::super_class_name`]'s `None` instead.
    #[inline]
    pub fn super_hash(&self) -> u32 {
        self.link().super_hash()
    }

    /// Returns the field name bytes for the field at position `pos` in this class's own
    /// field table (0-based, does not include inherited fields).
    pub fn field_name(&self, pos: usize) -> Option<&'static [u8]> {
        self.view().field_name(self.fields().get(pos)?)
    }

    /// Resolves a CONSTANT_Fieldref CP entry to (class_name_utf8, field_name_utf8, descriptor_utf8).
    #[cfg_attr(feature = "hot-in-ram", link_section = ".data.hot")]
    #[cfg_attr(feature = "hot-in-ram", inline(never))]
    pub fn cp_fieldref(&self, index: u16) -> Option<super::MemberRef<'static>> {
        self.view().cp_fieldref(index as usize)
    }

    /// Returns true if this class file declares an interface (ACC_INTERFACE).
    pub fn is_interface(&self) -> bool {
        self.access_flags() & 0x0200 != 0
    }

    /// Returns true if this class file is abstract (ACC_ABSTRACT).
    pub fn is_abstract(&self) -> bool {
        self.access_flags() & 0x0400 != 0
    }

    /// Resolves a CONSTANT_Integer CP entry to an i32.
    pub fn cp_integer(&self, index: u16) -> Option<i32> {
        self.view().cp_integer(index as usize)
    }

    /// Resolves a CONSTANT_Float CP entry to an f32.
    pub fn cp_float(&self, index: u16) -> Option<f32> {
        self.view().cp_float(index as usize)
    }

    /// Resolves a CONSTANT_Long CP entry to an i64.
    pub fn cp_long(&self, index: u16) -> Option<i64> {
        self.view().cp_long(index as usize)
    }

    /// Resolves a CONSTANT_Double CP entry to an f64.
    pub fn cp_double(&self, index: u16) -> Option<f64> {
        self.view().cp_double(index as usize)
    }

    /// Resolves a CONSTANT_MethodHandle CP entry to (reference_kind, reference_index).
    pub fn cp_method_handle(&self, index: u16) -> Option<(u8, u16)> {
        self.view().cp_method_handle(index as usize)
    }

    /// Resolves a CONSTANT_InvokeDynamic CP entry to
    /// (bootstrap entry, name_utf8, descriptor_utf8).
    pub fn cp_invoke_dynamic(&self, index: u16) -> Option<super::DynamicRef<'static>> {
        self.view().cp_invoke_dynamic(index as usize)
    }

    /// Whether CP entry `index` is a `Class` entry.
    #[inline]
    pub fn cp_is_class(&self, index: u16) -> bool {
        self.link().cp_tag(index as usize) == Some(TAG_CLASS)
    }

    /// The class's `SourceFile` attribute (`Main.java`), when it carries one.
    #[cfg(feature = "line-numbers")]
    pub fn source_file(&self) -> Option<&'static [u8]> {
        self.view().source_file()
    }

    /// Maps a bytecode PC to its source line number via a linear scan of the
    /// Flash-backed LineNumberTable. Returns `None` if no LNT was recorded
    /// (native method, compiled without `-g:lines`, or a stripped class).
    #[cfg(feature = "line-numbers")]
    pub fn pc_to_line(&self, m: &MethodInfo, pc: usize) -> Option<u16> {
        let mut best = None;
        for e in self.view().line_table(m) {
            // Entries are sorted ascending by start_pc per JVMS §4.7.12.
            if u16::from_be_bytes([e[0], e[1]]) as usize > pc {
                break;
            }
            best = Some(u16::from_be_bytes([e[2], e[3]]));
        }
        best
    }
}
