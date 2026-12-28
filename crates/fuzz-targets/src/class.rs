// SPDX-License-Identifier: GPL-3.0-only
//! Class sections and the class linker: the tables the JVM reads through
//! `Link::from_raw` once the deep check has passed.

use class_link::build::{build_section, link_class as link, simple_class, unlinked};
use class_link::bytecode::{check_code, walk_code};
use class_link::{name_hash, ClassSection, Link, LinkError, Linked};
use papk_format::AlignedBuf;

/// Any bytes as a class section (the CLSS section of a PAPK).
pub fn class_section(data: &[u8]) {
    // Sections are read in place and must be 4-aligned; flash is.
    let buf = AlignedBuf::new(data);
    let Ok(s) = ClassSection::parse(&buf) else {
        return;
    };
    if s.validate().is_ok() {
        read_validated(&s);
    } else {
        read_unvalidated(&s);
    }
}

/// What the JVM assumes of a section that passed `validate`, checked: every
/// class is readable, its table re-derived through the unchecked
/// `Link::from_raw` is the table the checked path hands out, every name is
/// where the index says, and every method's bytecode lies inside its class
/// and passes the checker the linker ran.
pub fn read_validated(s: &ClassSection<'_>) {
    for i in 0..s.len() {
        let c = s
            .class(i)
            .unwrap_or_else(|| panic!("class {i} of a validated section is unreadable"));
        same_table_through_from_raw(&c);
        let name = c.name().expect("a validated class has a name");
        assert_eq!(s.find_class(name), Some(i), "the index misplaces class {i}");
        for f in c.link.fields().iter().chain(c.link.static_fields()) {
            assert!(c.field_name(f).is_some() && c.field_descriptor(f).is_some());
        }
        for m in c.link.methods() {
            assert!(c.method_name(m).is_some() && c.method_descriptor(m).is_some());
            if m.has_code() {
                // `method_max_stack` and friends read at −6, −4 and −2.
                assert!(m.code_offset >= 6, "code at {}", m.code_offset);
                let code = c.method_code(m);
                assert_eq!(code.len(), c.method_code_len(m), "bytecode past the class");
                constants_resolve(&c, code);
                for e in c.exception_table(m) {
                    let catch = u16::from_be_bytes([e[6], e[7]]) as usize;
                    assert!(catch == 0 || c.cp_class_name(catch).is_some());
                }
            }
        }
        read_class(&c);
    }
    for e in s.index() {
        let c = s.class(e.idx as usize).expect("the index names a class");
        assert_eq!(name_hash(c.name().unwrap()), e.hash, "index hash");
    }
    read_literals(s);
}

/// Every constant an instruction names is there and reads as what the
/// instruction uses it for.
fn constants_resolve(c: &Linked<'_>, code: &[u8]) {
    let walked = walk_code(code, &mut |pc, op, index| {
        let i = index as usize;
        let there = match op {
            0x12 | 0x13 => {
                c.cp_integer(i).is_some()
                    || c.cp_float(i).is_some()
                    || c.cp_class_name(i).is_some()
                    || c.cp_string_utf8(i).is_some()
                    || c.cp_method_handle(i).is_some()
                    || c.cp_method_type(i).is_some()
                    || c.cp_dynamic(i).is_some()
            }
            0x14 => c.cp_long(i).is_some() || c.cp_double(i).is_some() || c.cp_dynamic(i).is_some(),
            0xb2..=0xb5 => c.cp_fieldref(i).is_some(),
            0xb6..=0xb9 => c.cp_methodref(i).is_some(),
            0xba => c
                .cp_invoke_dynamic(i)
                .is_some_and(|(b, _, _)| c.bootstrap(b).is_some()),
            _ => c.cp_class_name(i).is_some(),
        };
        assert!(there, "opcode {op:#x} at {pc} names no constant {i}");
        Ok(())
    });
    assert_eq!(walked, Ok(()), "linked bytecode the checker refuses");
}

/// The same reads with nothing assumed: an unvalidated section must refuse
/// or answer, never panic.
pub fn read_unvalidated(s: &ClassSection<'_>) {
    for c in s.classes() {
        same_table_through_from_raw(&c);
        if let Some(name) = c.name() {
            let _ = s.find_class(name);
        }
        for m in c.link.methods() {
            let _ = (
                c.method_code(m),
                c.method_max_stack(m),
                c.method_max_locals(m),
            );
        }
        read_class(&c);
    }
    for e in s.index() {
        let _ = s.class(e.idx as usize);
    }
    read_literals(s);
}

/// `ClassSection::class` is the whole of `Link::from_raw`'s contract: a
/// table it handed out, read back from its first word alone, must be the
/// same words over the same pool. This is the `unsafe` the JVM leans on;
/// run under ASan (and Miri over the regression set) it is checked for
/// real.
fn same_table_through_from_raw(c: &Linked<'_>) {
    // SAFETY: `c` came from `ClassSection::class`, which checked the
    // table's pool words against the section.
    let raw = unsafe { Link::from_raw(c.link.as_ptr()) };
    assert_eq!(raw.words(), c.link.words());
    assert_eq!(raw.pool().as_ptr(), c.link.pool().as_ptr());
    assert_eq!(raw.pool().len(), c.link.pool().len());
}

/// Every safe accessor of one class and its table.
fn read_class(c: &Linked<'_>) {
    let l = &c.link;
    let _ = (c.name(), c.super_name(), l.super_idx(), l.access_flags());
    let _ = (
        l.name_hash(),
        l.super_hash(),
        l.own_slots(),
        c.source_file(),
    );
    for f in l.interfaces() {
        let _ = (c.interface_name(f), f.hash());
    }
    for f in l.fields().iter().chain(l.static_fields()) {
        let _ = (c.field_name(f), c.field_descriptor(f), f.slot(), f.kind());
    }
    for m in l.methods() {
        let _ = (c.method_name(m), c.method_descriptor(m), l.method_index(m));
        let _ = (c.exception_table(m), c.line_table(m));
        let _ = (
            c.method_max_stack(m),
            c.method_max_locals(m),
            c.method_code(m),
        );
    }
    for i in 0..l.cp_count() {
        let _ = (l.cp_tag(i), l.cp_word(i), l.string_desc(i));
        let _ = (l.methodref_desc(i), l.fieldref_desc(i));
        let _ = (c.cp_class_name(i), c.cp_methodref(i), c.cp_fieldref(i));
        let _ = (c.cp_string_utf8(i), c.cp_integer(i), c.cp_float(i));
        let _ = (c.cp_long(i), c.cp_double(i), c.cp_method_type(i));
        let _ = (c.cp_method_handle(i), c.cp_invoke_dynamic(i));
        let _ = c.cp_dynamic(i);
    }
    for i in 0..c.bootstraps().min(1024) as u16 {
        let Some(b) = c.bootstrap(i) else { break };
        let _ = (0..b.num_args as usize).all(|k| c.bootstrap_arg(&b, k).is_some());
    }
}

fn read_literals(s: &ClassSection<'_>) {
    let lits = s.literals();
    for i in 0..lits.len() {
        let _ = (lits.row(i), lits.bytes(i));
    }
}

/// Any bytes as a `.class` file, through the linker papk-pack runs. What
/// links must build a section the deep check accepts — the builder and the
/// validator held to one rule — and must unlink to a class file that links
/// to the same bytes, which is what `papk-pack --repack` relies on.
pub fn link_class(data: &[u8]) {
    let Ok(section) = link(data) else {
        return;
    };
    let buf = AlignedBuf::new(&section);
    let s = ClassSection::parse(&buf).expect("the linker's own section parses");
    if let Err(e) = s.validate() {
        panic!("the linker built a section the deep check refuses: {e:?}");
    }
    read_validated(&s);
    let c = s.class(0).expect("one class");
    match unlinked(&c) {
        Ok(file) => assert_eq!(
            link(&file).as_deref(),
            Ok(&section[..]),
            "the unlinked class is not the one that was linked"
        ),
        // Only a class at the size limit has no room for the names'
        // entries written out again.
        Err(e) => assert!(
            e == LinkError::ClassTooLarge && data.len() > 32 * 1024,
            "a linked class does not unlink: {e:?}"
        ),
    }
}

/// The pack-time bytecode checker, on its own and inside a class: any code
/// it accepts must link, and any it refuses must not. Input: the method's
/// bytecode.
pub fn bytecode_check(data: &[u8]) {
    // A class is at most 64 KB; longer code fails to link for that reason
    // alone, which is not the disagreement this target looks for.
    let data = &data[..data.len().min(4096)];
    let alone = check_code(data);
    let class = simple_class(b"F", b"java/lang/Object", Some(data));
    let linked = build_section(&[&class]);
    match (&alone, &linked) {
        // `simple_class`'s constants are few, and none a member reference.
        (Ok(()), Err(LinkError::BadConstant { .. })) => {}
        (Ok(()), Err(e)) => panic!("checked code that does not link: {e:?}"),
        (Err(e), Ok(_)) => panic!("linked code the checker refuses: {e:?}"),
        _ => {}
    }
    if let Ok(section) = linked {
        let buf = AlignedBuf::new(&section);
        read_validated(&ClassSection::parse(&buf).expect("parses"));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_trivial_method_links() {
        // iconst_0, ireturn
        super::bytecode_check(&[0x03, 0xAC]);
    }
}
