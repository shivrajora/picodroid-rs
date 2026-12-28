// SPDX-License-Identifier: GPL-3.0-only

/// Why a class could not be linked, or a table or section failed
/// validation. Every variant is a refusal: the packer stops, the firmware
/// build panics, an install is rejected. Indices are constant-pool indices
/// (`cp`), table word indices (`word`) or class indices in a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    /// The class bytes end before a structure they declare.
    Truncated,
    /// Not `0xCAFEBABE`.
    BadMagic,
    /// A class file over 65,535 bytes: every offset here is a `u16`.
    ClassTooLarge,
    /// A constant-pool tag this crate does not know (JVMS §4.4 names 1–20).
    UnknownTag { cp: u16, tag: u8 },
    /// `this_class` is not a `Class` entry naming a `Utf8`.
    BadThisClass,
    /// `super_class` is neither 0 nor a `Class` entry naming a `Utf8`.
    BadSuperClass,
    /// An `interfaces[]` entry is not a `Class` entry naming a `Utf8`.
    BadInterface { index: u16 },
    /// A field or method whose name or descriptor is not a `Utf8` entry.
    BadMember { index: u16 },
    /// A `Methodref` or `Fieldref` whose class is not a `Class` or whose
    /// name-and-type is not a `NameAndType`.
    BadMemberRef { cp: u16 },
    /// An `InvokeDynamic`, `Dynamic`, `MethodHandle` or `MethodType` whose
    /// parts are the wrong kind or are not there.
    BadDynamic { cp: u16 },
    /// A `String` entry that does not name a `Utf8`.
    BadString { cp: u16 },
    /// A method descriptor that does not parse, or has over 255 parameters.
    BadDescriptor { cp: u16 },
    /// A `BootstrapMethods` attribute whose entries overrun its length.
    BadBootstrapMethods,
    /// A class, member or descriptor name that is not valid UTF-8. The
    /// runtime reads these without re-checking, so the builder refuses them.
    /// `papk-pack` re-encodes a class file's modified UTF-8 (a supplementary
    /// character, the two-byte NUL) before it gets here, so this is a
    /// malformed name, not merely a non-ASCII one.
    BadUtf8 { cp: u16 },
    /// The table's header is not a link table of this version, or its
    /// length words disagree with the bytes it was read from.
    BadHeader,
    /// A table word is not what the rest of the table, the body or the pool
    /// says it must be.
    WordMismatch { word: u16 },
    /// A table word points outside the table, the body or the pool.
    BadOffset { word: u16 },
    /// A section header, directory or index that does not fit its bytes.
    BadSection,
    /// A table or index at an address its records cannot be read from.
    Misaligned,
    /// The class index is not sorted by `(hash, idx)`, or names a class
    /// the section does not hold, or names one twice.
    BadIndex,
    /// A class whose own name is not the one it was handed over under (a
    /// packer names classes by path; the path and the bytes disagree).
    NameMismatch { idx: u16 },
    /// Two classes in one set spell the same name.
    DuplicateClass { a: u16, b: u16 },
    /// Two different names in one set hash alike; the set cannot be
    /// searched by hash alone. Rename one (a `--shrink` map rolls a new
    /// spelling) rather than weaken the lookup.
    HashCollision { a: u16, b: u16 },
    /// More classes than a section can index.
    TooManyClasses,
    /// The literal pool does not fit its bytes, a row's bytes, hash or
    /// flags are not what its string derives to, or a class names a row
    /// that holds another string.
    BadLiteral,
    /// A class whose `super_idx` is not where the section holds its
    /// superclass (or names one when the section holds none).
    BadSuperIndex { idx: u16 },
    /// More distinct string constants than a pool can number.
    TooManyLiterals,
    /// The set's distinct `Utf8` constants overflow what a `u16` ref of
    /// 4-byte units reaches (`section::MAX_POOL_BYTES`). Split the set, or
    /// shrink its names.
    PoolTooLarge,
    /// A section's `Utf8` pool is not where a table says, or does not
    /// start with the empty string.
    BadPool,
    /// A method's bytecode fails the static constraints the interpreter
    /// relies on: an operand or a branch target outside the code, a
    /// malformed switch table, an opcode no class file may hold
    /// (`crate::bytecode`). `pc` is the offending instruction.
    BadBytecode { pc: u16 },
    /// An instruction whose constant-pool operand names no entry, or one of
    /// a kind it cannot use. `pc` is the instruction.
    BadConstant { pc: u16 },
    /// An exception table entry that leaves the code or catches something
    /// that is not a `Class`.
    BadExceptionTable { method: u16 },
    /// A class's superclass chain never reaches a class outside the set:
    /// `A extends A`, or a longer loop. The runtime walks the chain
    /// unbounded.
    SuperCycle { idx: u16 },
    /// The builder's one allocation was refused.
    OutOfMemory,
    /// A builder invariant failed: a bug, not an input problem.
    Internal,
}

impl LinkError {
    /// A short, fixed description — what a panic message or an install
    /// refusal prints.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Truncated => "class file truncated",
            Self::BadMagic => "not a class file (bad magic)",
            Self::ClassTooLarge => "class file over 65535 bytes",
            Self::UnknownTag { .. } => "unknown constant-pool tag",
            Self::BadThisClass => "bad this_class",
            Self::BadSuperClass => "bad super_class",
            Self::BadInterface { .. } => "bad interface entry",
            Self::BadMember { .. } => "field or method name/descriptor is not Utf8",
            Self::BadMemberRef { .. } => "malformed Methodref or Fieldref",
            Self::BadDynamic { .. } => "malformed dynamic constant or method handle",
            Self::BadString { .. } => "String constant does not name a Utf8",
            Self::BadDescriptor { .. } => "malformed method descriptor",
            Self::BadBootstrapMethods => "malformed BootstrapMethods attribute",
            Self::BadUtf8 { .. } => "name is not valid UTF-8",
            Self::BadHeader => "not a link table (bad header)",
            Self::WordMismatch { .. } => "link table inconsistent",
            Self::BadOffset { .. } => "link table offset out of range",
            Self::BadSection => "class section header, directory or index out of bounds",
            Self::Misaligned => "class section is not 4-byte aligned",
            Self::BadIndex => "class index unsorted or inconsistent",
            Self::NameMismatch { .. } => "class name differs from the name it was given",
            Self::DuplicateClass { .. } => "two classes spell the same name",
            Self::HashCollision { .. } => "two class names hash alike",
            Self::TooManyClasses => "too many classes for one section",
            Self::BadLiteral => "string literal pool inconsistent",
            Self::BadSuperIndex { .. } => "superclass index does not name the superclass",
            Self::TooManyLiterals => "too many distinct string constants for one section",
            Self::PoolTooLarge => "Utf8 pool too large for one section",
            Self::BadPool => "Utf8 pool missing or misplaced",
            Self::BadBytecode { .. } => "malformed bytecode (operand, branch or switch table)",
            Self::BadConstant { .. } => "bytecode names a constant of the wrong kind",
            Self::BadExceptionTable { .. } => "malformed exception table",
            Self::SuperCycle { .. } => "superclass chain loops",
            Self::OutOfMemory => "out of memory",
            Self::Internal => "internal linker error",
        }
    }
}

impl core::fmt::Display for LinkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())?;
        match self {
            Self::UnknownTag { cp, tag } => write!(f, " (cp #{cp}, tag {tag})"),
            Self::BadInterface { index } => write!(f, " (interface {index})"),
            Self::BadMember { index } => write!(f, " (member {index})"),
            Self::BadMemberRef { cp }
            | Self::BadDynamic { cp }
            | Self::BadString { cp }
            | Self::BadDescriptor { cp }
            | Self::BadUtf8 { cp } => {
                write!(f, " (cp #{cp})")
            }
            Self::WordMismatch { word } | Self::BadOffset { word } => write!(f, " (word {word})"),
            Self::NameMismatch { idx } | Self::BadSuperIndex { idx } | Self::SuperCycle { idx } => {
                write!(f, " (class {idx})")
            }
            Self::BadBytecode { pc } | Self::BadConstant { pc } => write!(f, " (pc {pc})"),
            Self::BadExceptionTable { method } => write!(f, " (method {method})"),
            Self::DuplicateClass { a, b } | Self::HashCollision { a, b } => {
                write!(f, " (classes {a} and {b})")
            }
            _ => Ok(()),
        }
    }
}
