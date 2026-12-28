// SPDX-License-Identifier: GPL-3.0-only
//! The embedded framework class set as the JVM loads it.
//!
//! Every class arrives with the link table `build.rs` built for it, in one
//! class section shared with the PAPK format (docs/designs/class-link-2026-09.md).
//! These pin, over the whole corpus rather than a fixture: that the section
//! and every table validate against the bytes rustc embedded; that
//! registering the set costs the class table alone — 12 B a class on the
//! device, no parsed record, nothing on the heap per class; and that every
//! class is found by name through the section's index, with the answer the
//! JVM's own lookup gives.

use pico_jvm::class_file::{find_class, ClassFile, Classes, CLASS_FILE_DELTA};
use pico_jvm::Jvm;

use crate::framework_classes::{class_files, framework_section, FRAMEWORK_CLASS_COUNT};

fn framework_classes() -> Vec<ClassFile> {
    let classes = class_files();
    assert!(
        !classes.is_empty(),
        "FRAMEWORK_CLSS is empty — run via scripts/test.sh, which sets PICODROID_APK_PATH"
    );
    classes
}

/// Every class validates, and re-linking the section's classes on the host
/// gives it byte for byte: the embedded section is what the builder
/// produces, not a stale or hand-edited blob. The class files come from the
/// section itself (`unlinked`), so this also pins that round trip over the
/// whole corpus.
#[test]
fn framework_section_relinks_byte_for_byte() {
    let section = framework_section();
    section
        .validate()
        .expect("framework class section validates");
    let class_files: Vec<Vec<u8>> = section
        .classes()
        .map(|l| class_link::build::unlinked(&l).expect("unlink"))
        .collect();
    assert_eq!(class_files.len(), FRAMEWORK_CLASS_COUNT);
    let refs: Vec<&[u8]> = class_files.iter().map(|c| c.as_slice()).collect();
    let rebuilt = class_link::build::build_section(&refs).expect("relink");
    assert!(
        rebuilt.as_slice() == section.as_bytes(),
        "embedded section differs from a fresh link ({} vs {} bytes)",
        section.as_bytes().len(),
        rebuilt.len()
    );
    for (l, file) in section.classes().zip(&class_files) {
        assert_eq!(&file[..4], &[0xCA, 0xFE, 0xBA, 0xBE]);
        assert!(l.body.len() < file.len());
    }
}

/// The pool holds each name once, none of a class file's own (`Code`,
/// `LineNumberTable`, …), and is well inside what a ref reaches.
#[test]
fn the_name_pool_holds_no_class_file_framing() {
    let pool = framework_section().pool();
    let mut seen = std::collections::HashSet::new();
    let mut at = 0;
    while at < pool.len() {
        let e = class_link::classfile::utf8_at(pool, at).expect("the pool's entries tile it");
        assert!(seen.insert(e), "{:?} twice", core::str::from_utf8(e));
        at = (at + 2 + e.len()).next_multiple_of(class_link::classfile::POOL_ALIGN);
    }
    for name in ["Code", "LineNumberTable", "BootstrapMethods", "SourceFile"] {
        assert!(!seen.contains(name.as_bytes()), "{name} is in the pool");
    }
    assert!(pool.len() <= class_link::section::MAX_POOL_BYTES / 2);
}

/// The framework's string constants are pooled once each: fewer rows than
/// `String` entries, and few enough to leave the app's pool and the
/// runtime's own strings the rest of a `u16` of references.
#[test]
fn framework_string_constants_are_pooled() {
    let literals = framework_section().literals();
    let entries: usize = framework_classes()
        .iter()
        .map(|cf| cf.link().strs_len())
        .sum();
    assert!(!literals.is_empty());
    assert!(literals.len() < entries, "{} rows", literals.len());
    assert!(literals.len() < class_link::MAX_LITERALS / 4);
    eprintln!(
        "framework literals: {} rows for {} String entries",
        literals.len(),
        entries
    );
}

/// Registration costs the class table and nothing else, on both targets:
/// two pointers and the name hash a class.
#[test]
fn a_registered_class_costs_two_pointers_and_a_hash() {
    let mut jvm = Jvm::with_capacity(FRAMEWORK_CLASS_COUNT);
    jvm.load_framework(framework_section())
        .expect("load framework");
    assert_eq!(jvm.class_count(), FRAMEWORK_CLASS_COUNT);
    let (host, dev) = jvm.class_table_bytes();
    assert_eq!(dev, 12 + FRAMEWORK_CLASS_COUNT * 16);
    assert_eq!(
        host - dev,
        FRAMEWORK_CLASS_COUNT * CLASS_FILE_DELTA + (core::mem::size_of::<Vec<ClassFile>>() - 12)
    );
}

/// The section's index and the JVM's lookup agree on every class, and a
/// name the set does not hold is found by neither.
#[test]
fn every_framework_class_is_found_by_name() {
    let section = framework_section();
    let classes = framework_classes();
    for (i, cf) in classes.iter().enumerate() {
        let name = cf.class_name().unwrap();
        assert_eq!(section.find_class(name), Some(i));
        assert_eq!(find_class(Classes::linear(&classes), name), Some(i));
        assert_eq!(cf.name_hash(), class_link::name_hash(name));
    }
    assert_eq!(section.find_class(b"no/such/Class"), None);
    assert_eq!(
        find_class(Classes::linear(&classes), b"no/such/Class"),
        None
    );
}

/// Every method's signature hash and every interface hash in the tables are
/// the hashes of the names the class bytes spell.
#[test]
fn table_hashes_match_the_names() {
    for cf in framework_classes() {
        for m in cf.methods() {
            let n = cf.method_name(m).unwrap();
            let d = cf.method_descriptor(m).unwrap();
            assert_eq!(m.sig_hash(), class_link::sig_hash(n, d));
        }
        for f in cf.interfaces() {
            assert_eq!(f.hash(), class_link::name_hash(cf.iface_name(f).unwrap()));
        }
        if let Some(sup) = cf.view().super_name() {
            assert_eq!(cf.super_hash(), class_link::name_hash(sup));
        }
    }
}

/// No two methods of one framework class share a signature hash, so the
/// hash compare in the resolution walk names the method on its own and the
/// confirming read is one per hit — for every class of the corpus, the
/// deep `View`/`TextView` hierarchies included.
#[test]
fn signature_hashes_are_unique_within_every_framework_class() {
    for cf in framework_classes() {
        let mut seen = std::collections::HashSet::new();
        for m in cf.methods() {
            assert!(
                seen.insert(m.sig_hash()),
                "{}: two methods hash alike ({} {})",
                String::from_utf8_lossy(cf.class_name().unwrap()),
                String::from_utf8_lossy(cf.method_name(m).unwrap()),
                String::from_utf8_lossy(cf.method_descriptor(m).unwrap())
            );
        }
    }
}

/// Where the section's bytes go. The numbers are printed for the design
/// record; what is asserted is that a class costs its records and little
/// else: over the corpus, bytecode is the largest single part and the table
/// is no bigger than twice it.
#[test]
fn framework_section_breakdown() {
    let section = framework_section();
    let (mut classes, mut methods, mut with_code) = (0usize, 0usize, 0usize);
    let (mut code, mut side, mut other) = (0usize, 0usize, 0usize);
    let (mut constants, mut cp, mut members, mut refs) = (0usize, 0usize, 0usize, 0usize);
    for l in section.classes() {
        classes += 1;
        let t = &l.link;
        let (mut c, mut s) = (0, 0);
        for m in t.methods() {
            methods += 1;
            with_code += m.has_code() as usize;
            c += l.method_code(m).len();
            s += 8 * l.exception_table(m).len() + 4 * l.line_table(m).len();
        }
        code += c;
        side += s;
        other += l.body.len() - c - s;
        constants += t.cp_count() - 1;
        cp += 2 * (t.cp_count() + t.cp_count().div_ceil(2));
        members += 6 * (t.fields_len() + t.statics_len() + t.ifaces_len()) + 12 * t.methods_len();
        refs += 8 * t.mrefs_len() + 6 * t.frefs_len() + 4 * t.strs_len();
    }
    let tables = 2 * class_link::HEADER_WORDS * classes + cp + members + refs;
    println!(
        "framework section {} B: {classes} classes, {methods} methods ({with_code} with code), \
         {constants} constants; code {code} B, exception and line tables {side} B, preambles \
         and constants {other} B; tables {tables} B (constant words {cp}, members {members}, \
         references {refs}); pool {} B",
        section.as_bytes().len(),
        section.pool().len(),
    );
    assert!(with_code > 0 && code > 0);
    assert!(tables < 2 * code, "tables {tables} B for {code} B of code");
}
