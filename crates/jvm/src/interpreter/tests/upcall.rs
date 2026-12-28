// SPDX-License-Identifier: GPL-3.0-only
//! The synchronous native→Java upcall: `ArrayList.sort(Comparator)` runs a
//! native insertion sort that calls back into interpreted `compare` for every
//! comparison.
//!
//! `ArrayList` is classfile-less, so — unlike `Collections.sort`, which is
//! ordinary Java over `Arrays` — there is no bytecode body this could live in.
//! The sort resolves at a pre-dispatch seam in `dispatch_native`, where the
//! whole `Executor` is still in hand, and re-enters the interpreter through
//! `Executor::invoke_java`.
use super::asm::{Asm, Method};
use super::*;
use crate::array_heap::ArrayHeap;
use crate::class_file::Classes;
use crate::class_objects::ClassObjectCache;
use crate::names::spelled;
use crate::names::{c, d, m};
use alloc::vec;

const OBJ: &str = c::java_lang_Object;
const CMP_IFACE: &str = c::java_util_Comparator;
const CMP_DESC: &str = d::Object_Object__I;
const LMF_DESC: &str =
    d::MethodHandles_Lookup_String_MethodType_MethodType_MethodHandle_MethodType__CallSite;

fn hi(i: u16) -> u8 {
    (i >> 8) as u8
}
fn lo(i: u16) -> u8 {
    i as u8
}

/// A heap plus class set kept alive across `execute`, so a test can seed the
/// heap by hand and inspect it afterwards. `run_multi` builds and drops its
/// own heap internally, which is no use when the assertion is about heap
/// contents rather than a return value.
struct Harness {
    classes: Vec<ClassFile>,
    strings: StringTable,
    objects: ObjectHeap,
    arrays: ArrayHeap,
    statics: StaticFieldStore,
    gc_state: GcState,
    class_objects: ClassObjectCache,
}

impl Harness {
    fn new(classes_data: &[&'static [u8]]) -> Self {
        let mut classes: Vec<ClassFile> = Vec::new();
        for &data in classes_data {
            classes.push(ClassFile::parse(spelled(data)).expect("parse failed"));
        }
        Self {
            classes,
            strings: StringTable::new(),
            objects: ObjectHeap::new(),
            arrays: ArrayHeap::new(),
            statics: StaticFieldStore::new(),
            gc_state: GcState::new(),
            class_objects: ClassObjectCache::new(),
        }
    }

    /// Allocate a builtin `ArrayList` the way its native `<init>` does —
    /// a plain object whose field 0 holds a `list_store` buffer index.
    fn new_list(&mut self, items: &[i32]) -> (Value, u16) {
        let obj = self.objects.alloc(c::java_util_ArrayList).expect("alloc");
        let buf = self.objects.list_alloc().expect("list_alloc");
        self.objects.set_field(obj, 0, Value::Int(buf as i32));
        for &i in items {
            let boxed =
                helpers::box_primitive(&mut self.objects, b'I', Value::Int(i)).expect("box");
            let _ = self.objects.list_add(buf, boxed);
        }
        (Value::ObjectRef(obj), buf)
    }

    /// Read a list back as plain ints, unboxing each `Integer` by hand.
    fn list_ints(&self, buf: u16) -> Vec<i32> {
        (0..self.objects.list_len(buf))
            .map(|i| match self.objects.list_get(buf, i) {
                Some(Value::ObjectRef(idx)) => match self.objects.get_field(idx, 0) {
                    Some(Value::Int(v)) => v,
                    other => panic!("element {i} is not a boxed int: {other:?}"),
                },
                other => panic!("element {i} is not an object: {other:?}"),
            })
            .collect()
    }

    fn execute(&mut self, class_idx: usize, args: &[Value]) -> Result<Option<Value>, JvmError> {
        let mut handler = NoopHandler;
        execute(
            &self.classes,
            &mut self.strings,
            &mut self.objects,
            &mut self.arrays,
            &mut self.statics,
            &mut self.gc_state,
            &mut self.class_objects,
            &mut handler,
            class_idx,
            0,
            args,
        )
    }
}

/// `void m(List, Comparator)` — the whole body is `arg0.sort(arg1)`.
///
/// Emitted as method 0 so `Harness::execute` reaches it, on a class that also
/// carries whatever the individual test needs.
fn sort_caller(extra: &[Method<'_>], iface_of: Option<&str>) -> &'static [u8] {
    let mut a = Asm::new();
    let this = a.class("Caller");
    let obj = a.class(OBJ);
    let list = a.class(c::java_util_List);
    let sort = a.methodref(0x0B, list, m::sort, d::Comparator__V);
    let ifaces: Vec<u16> = iface_of.map(|n| a.class(n)).into_iter().collect();
    let code = vec![
        0x2A, // aload_0 — the list
        0x2B, // aload_1 — the comparator
        0xB9,
        hi(sort),
        lo(sort),
        2,
        0,    // invokeinterface List.sort, 2 stack slots
        0xB1, // return
    ];
    let mut methods = vec![Method {
        access: 0x0009, // public static
        name: "m",
        desc: d::List_Comparator__V,
        max_stack: 2,
        max_locals: 2,
        code: &code,
        exc: &[],
    }];
    methods.extend(extra.iter().map(|m| Method { ..*m }));
    a.finish_methods(0x0001, this, obj, &ifaces, &methods)
}

/// `compare(a, b)` = `a.intValue() - b.intValue()` — ascending order.
fn ascending_compare(a: &mut Asm) -> Vec<u8> {
    let integer = a.class(c::java_lang_Integer);
    let int_value = a.methodref(0x0A, integer, m::intValue, "()I");
    vec![
        0x2B, // aload_1 — a
        0xB6,
        hi(int_value),
        lo(int_value),
        0x2C, // aload_2 — b
        0xB6,
        hi(int_value),
        lo(int_value),
        0x64, // isub
        0xAC, // ireturn
    ]
}

/// The ascending comparator as a standalone `Cmp` class.
fn ascending_comparator_class() -> &'static [u8] {
    let mut a = Asm::new();
    let this = a.class("Cmp");
    let obj = a.class(OBJ);
    let iface = a.class(CMP_IFACE);
    let body = ascending_compare(&mut a);
    a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0001,
            name: m::compare,
            desc: CMP_DESC,
            max_stack: 2,
            max_locals: 3,
            code: &body,
            exc: &[],
        }],
    )
}

// ── 1. Baseline: a bytecode class implementing Comparator ────────────────

#[test]
fn upcall_invokes_java_comparator() {
    let mut h = Harness::new(&[sort_caller(&[], None), ascending_comparator_class()]);
    let (list, buf) = h.new_list(&[5, 3, 4, 1, 2]);
    let cmp = Value::ObjectRef(h.objects.alloc("Cmp").expect("alloc"));

    h.execute(0, &[list, cmp]).expect("sort failed");
    assert_eq!(h.list_ints(buf), vec![1, 2, 3, 4, 5]);
}

#[test]
fn upcall_sorts_already_sorted_and_reversed() {
    for (input, want) in [
        (vec![1, 2, 3], vec![1, 2, 3]),
        (vec![3, 2, 1], vec![1, 2, 3]),
        (vec![7], vec![7]),
        (vec![], vec![]),
        (vec![2, 2, 1], vec![1, 2, 2]),
    ] {
        let mut h = Harness::new(&[sort_caller(&[], None), ascending_comparator_class()]);
        let (list, buf) = h.new_list(&input);
        let cmp = Value::ObjectRef(h.objects.alloc("Cmp").expect("alloc"));
        h.execute(0, &[list, cmp]).expect("sort failed");
        assert_eq!(h.list_ints(buf), want, "input {input:?}");
    }
}

// ── 2. The critical one: a lambda proxy as the comparator ────────────────

/// `Caller` with an `invokedynamic` that builds a `Comparator` lambda over a
/// static body, stores it, and sorts `arg0` with it. Exercises the path that
/// silently no-ops if `invoke_java` skips its `get_lambda` check: the nominal
/// `Comparator.compare` has no bytecode, so a name-only lookup finds an empty
/// method and the list comes back unsorted rather than erroring.
fn lambda_sort_caller(
    body_desc: &str,
    body_locals: u16,
    // Built against *this* class's constant pool: a body assembled elsewhere
    // would carry indices into a different pool.
    build_body: impl FnOnce(&mut Asm) -> Vec<u8>,
) -> &'static [u8] {
    let mut a = Asm::new();
    let this = a.class("Caller");
    let obj = a.class(OBJ);
    let lmf = a.class(c::java_lang_invoke_LambdaMetafactory);
    let lmf_ref = a.methodref(0x0A, lmf, "metafactory", LMF_DESC);
    let bsm = a.method_handle(6, lmf_ref);
    let body_ref = a.methodref(0x0A, this, "lam", body_desc);
    let body_handle = a.method_handle(6, body_ref);
    let sam_type = a.method_type(CMP_DESC);
    let inst_type = a.method_type(CMP_DESC);
    let indy = a.invoke_dynamic(0, m::compare, d::__Comparator);
    let list = a.class(c::java_util_List);
    let sort = a.methodref(0x0B, list, m::sort, d::Comparator__V);
    let body_code = build_body(&mut a);

    let code = vec![
        0x2A, // aload_0 — the list
        0xBA,
        hi(indy),
        lo(indy),
        0,
        0, // invokedynamic → Comparator
        0xB9,
        hi(sort),
        lo(sort),
        2,
        0,
        0xB1, // return
    ];
    a.finish_full(
        0x0001,
        this,
        obj,
        &[],
        &[
            Method {
                access: 0x0009,
                name: "m",
                desc: d::List__V,
                max_stack: 3,
                max_locals: 1,
                code: &code,
                exc: &[],
            },
            Method {
                access: 0x000A, // private static
                name: "lam",
                desc: body_desc,
                max_stack: 4,
                max_locals: body_locals,
                code: &body_code,
                exc: &[],
            },
        ],
        &[(bsm, &[sam_type, body_handle, inst_type])],
    )
}

#[test]
fn upcall_invokes_lambda_comparator() {
    // Erased body: `(Object, Object)I`, unboxing both sides itself — the
    // javac shape, where the lambda body does its own conversions.
    let caller = lambda_sort_caller(CMP_DESC, 2, |a| {
        let integer = a.class(c::java_lang_Integer);
        let int_value = a.methodref(0x0A, integer, m::intValue, "()I");
        vec![
            0x2A, // aload_0 — a (static body: no `this`)
            0xB6,
            hi(int_value),
            lo(int_value),
            0x2B, // aload_1 — b
            0xB6,
            hi(int_value),
            lo(int_value),
            0x64, // isub
            0xAC, // ireturn
        ]
    });

    let mut h = Harness::new(&[caller]);
    let (list, buf) = h.new_list(&[5, 3, 4, 1, 2]);
    h.execute(0, &[list]).expect("sort failed");
    assert_eq!(
        h.list_ints(buf),
        vec![1, 2, 3, 4, 5],
        "an unsorted list here means invoke_java resolved Comparator.compare \
         by name and found the abstract interface method instead of the \
         lambda's target body"
    );
}

// ── 3. Exceptions thrown inside an upcall ────────────────────────────────

/// A comparator whose `compare` throws. Used to prove the exception surfaces
/// at the `sort` call site rather than unwinding through the native arm.
fn throwing_comparator_class() -> &'static [u8] {
    let mut a = Asm::new();
    let this = a.class("Cmp");
    let obj = a.class(OBJ);
    let iface = a.class(CMP_IFACE);
    let exc = a.class(c::java_lang_IllegalStateException);
    let ctor = a.methodref(0x0A, exc, "<init>", "()V");
    let body = vec![
        0xBB,
        hi(exc),
        lo(exc), // new IllegalStateException
        0x59,    // dup
        0xB7,
        hi(ctor),
        lo(ctor), // invokespecial <init>
        0xBF,     // athrow
    ];
    a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0001,
            name: m::compare,
            desc: CMP_DESC,
            max_stack: 3,
            max_locals: 3,
            code: &body,
            exc: &[],
        }],
    )
}

#[test]
fn upcall_exception_propagates_to_outer_catch() {
    // `m(list, cmp)`: try { list.sort(cmp) } catch (Throwable) { return }
    // — the handler lives in the frame that called sort, i.e. *below* the
    // upcall. Without `handle_exception`'s floor this would either unwind
    // past the native arm or fail to find the handler at all.
    let mut a = Asm::new();
    let this = a.class("Caller");
    let obj = a.class(OBJ);
    let list = a.class(c::java_util_List);
    let sort = a.methodref(0x0B, list, m::sort, d::Comparator__V);
    let thr = a.class(c::java_lang_Throwable);
    let code = vec![
        0x2A, // 0: aload_0
        0x2B, // 1: aload_1
        0xB9,
        hi(sort),
        lo(sort),
        2,
        0,    // 2: invokeinterface sort
        0x04, // 7: iconst_1  (not reached — sort throws)
        0xAC, // 8: ireturn
        0x57, // 9: pop  (handler: drop the exception)
        0x05, // 10: iconst_2
        0xAC, // 11: ireturn
    ];
    let caller = a.finish_methods(
        0x0001,
        this,
        obj,
        &[],
        &[Method {
            access: 0x0009,
            name: "m",
            desc: d::List_Comparator__I,
            max_stack: 3,
            max_locals: 2,
            code: &code,
            // Covers the invoke at pc 2..7, handler at pc 9.
            exc: &[[0, 7, 9, thr]],
        }],
    );

    let mut h = Harness::new(&[caller, throwing_comparator_class()]);
    let (list, _buf) = h.new_list(&[2, 1]);
    let cmp = Value::ObjectRef(h.objects.alloc("Cmp").expect("alloc"));

    let r = h.execute(0, &[list, cmp]).expect("should have been caught");
    assert_eq!(
        r,
        Some(Value::Int(2)),
        "the comparator's exception should reach the catch around sort"
    );
}

#[test]
fn upcall_uncaught_exception_propagates_out() {
    // Same throwing comparator, no handler anywhere: the error must surface
    // as an uncaught exception rather than being swallowed by the sort.
    let mut h = Harness::new(&[sort_caller(&[], None), throwing_comparator_class()]);
    let (list, _buf) = h.new_list(&[2, 1]);
    let cmp = Value::ObjectRef(h.objects.alloc("Cmp").expect("alloc"));

    match h.execute(0, &[list, cmp]) {
        Err(JvmError::UncaughtException {
            exception_class, ..
        }) => assert_eq!(exception_class, c::java_lang_IllegalStateException),
        other => panic!("expected an uncaught IllegalStateException, got {other:?}"),
    }
}

// ── 4. Recursion depth ───────────────────────────────────────────────────

#[test]
fn upcall_depth_capped() {
    // A comparator whose `compare` sorts its own first argument with itself,
    // so each comparison opens a fresh upcall. Fed a self-referential list
    // (one whose elements are the list itself) that recurses without bound.
    // Without the cap it runs until the Rust stack is gone — which on target
    // is silent corruption, not a fault.
    let mut a = Asm::new();
    let this = a.class("Cmp");
    let obj = a.class(OBJ);
    let iface = a.class(CMP_IFACE);
    let list_c = a.class(c::java_util_List);
    let sort = a.methodref(0x0B, list_c, m::sort, d::Comparator__V);
    let body = vec![
        0x2B, // aload_1 — the first element, itself a list
        0x2A, // aload_0 — this, as the comparator
        0xB9,
        hi(sort),
        lo(sort),
        2,
        0,    // recurse
        0x03, // iconst_0
        0xAC, // ireturn
    ];
    let cmp_class = a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0001,
            name: m::compare,
            desc: CMP_DESC,
            max_stack: 3,
            max_locals: 3,
            code: &body,
            exc: &[],
        }],
    );

    let mut h = Harness::new(&[sort_caller(&[], None), cmp_class]);
    // A list containing itself twice: sorting it compares the list with the
    // list, and the comparator sorts that — forever.
    let (list, buf) = h.new_list(&[]);
    let _ = h.objects.list_add(buf, list);
    let _ = h.objects.list_add(buf, list);
    let cmp_obj = h.objects.alloc("Cmp").expect("alloc");

    match h.execute(0, &[list, Value::ObjectRef(cmp_obj)]) {
        Err(JvmError::UncaughtException {
            exception_class, ..
        }) => assert_eq!(exception_class, c::java_lang_StackOverflowError),
        other => panic!("expected StackOverflowError from the depth cap, got {other:?}"),
    }
}

// ── 5. Native dispatch keeps working during an upcall ────────────────────

/// Handler that serves one method, so a test can prove the embedder's
/// handler is still reachable from inside an upcall. A design that took the
/// handler out of the executor for the upcall's duration (`Option::take`)
/// would fail this — and would silently stop visiting the embedder's GC
/// roots at the same time.
struct CountingHandler {
    calls: u32,
}

impl NativeMethodHandler for CountingHandler {
    fn dispatch(
        &mut self,
        class_name: &str,
        method_name: &str,
        _ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        if class_name == "Probe" && method_name == "tick" {
            self.calls += 1;
            return Some(Ok(Some(Value::Int(0))));
        }
        None
    }
}

#[test]
fn native_dispatch_works_during_upcall() {
    // `compare` calls a handler-served static AND a builtin (`Integer.intValue`,
    // via the ascending body), so both dispatch routes are exercised from
    // inside the nested run.
    let mut a = Asm::new();
    let this = a.class("Cmp");
    let obj = a.class(OBJ);
    let iface = a.class(CMP_IFACE);
    let probe = a.class("Probe");
    let tick = a.methodref(0x0A, probe, "tick", "()I");
    let integer = a.class(c::java_lang_Integer);
    let int_value = a.methodref(0x0A, integer, m::intValue, "()I");
    let body = vec![
        0xB8,
        hi(tick),
        lo(tick), // invokestatic Probe.tick — handler-served
        0x57,     // pop
        0x2B,     // aload_1
        0xB6,
        hi(int_value),
        lo(int_value), // builtin
        0x2C,          // aload_2
        0xB6,
        hi(int_value),
        lo(int_value),
        0x64, // isub
        0xAC, // ireturn
    ];
    let cmp_class = a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0001,
            name: m::compare,
            desc: CMP_DESC,
            max_stack: 3,
            max_locals: 3,
            code: &body,
            exc: &[],
        }],
    );

    let mut h = Harness::new(&[sort_caller(&[], None), cmp_class]);
    let (list, buf) = h.new_list(&[3, 1, 2]);
    let cmp = Value::ObjectRef(h.objects.alloc("Cmp").expect("alloc"));

    let mut handler = CountingHandler { calls: 0 };
    let r = execute(
        &h.classes,
        &mut h.strings,
        &mut h.objects,
        &mut h.arrays,
        &mut h.statics,
        &mut h.gc_state,
        &mut h.class_objects,
        &mut handler,
        0,
        0,
        &[list, cmp],
    );
    r.expect("sort failed");
    assert_eq!(h.list_ints(buf), vec![1, 2, 3]);
    assert!(
        handler.calls >= 2,
        "the embedder's handler must stay reachable from inside an upcall, \
         got {} calls",
        handler.calls
    );
}

// ── 6. GC during an upcall ───────────────────────────────────────────────

/// `void m(List, Comparator)` that pushes both arguments, then **nulls both
/// locals** before calling `sort`.
///
/// This is what makes the GC test mean anything. With the arguments left in
/// locals the list is rooted by GC phase 1 (frame locals) no matter what the
/// native arm does, so the test passes whether or not shadow roots exist.
/// Cleared, and with `op_invoke` having truncated the operand stack before
/// dispatching, the list and comparator are reachable from nothing but the
/// arm's Rust locals — exactly the window `shadow_roots` covers.
fn sort_caller_clearing_locals() -> &'static [u8] {
    let mut a = Asm::new();
    let this = a.class("Caller");
    let obj = a.class(OBJ);
    let list = a.class(c::java_util_List);
    let sort = a.methodref(0x0B, list, m::sort, d::Comparator__V);
    let code = vec![
        0x2A, // aload_0 — list onto the stack
        0x2B, // aload_1 — comparator onto the stack
        0x01,
        0x4B, // aconst_null; astore_0
        0x01,
        0x4C, // aconst_null; astore_1
        0xB9,
        hi(sort),
        lo(sort),
        2,
        0,
        0xB1, // return
    ];
    a.finish_methods(
        0x0001,
        this,
        obj,
        &[],
        &[Method {
            access: 0x0009,
            name: "m",
            desc: d::List_Comparator__V,
            max_stack: 2,
            max_locals: 2,
            code: &code,
            exc: &[],
        }],
    )
}

/// Counts collections, so the GC test can prove one actually fired *inside*
/// the sort rather than passing because none ever ran.
struct GcCountingHandler {
    collections: u32,
}

impl NativeMethodHandler for GcCountingHandler {
    fn dispatch(
        &mut self,
        _class_name: &str,
        _method_name: &str,
        _ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        None
    }

    fn report_gc(&mut self, _time_ns: u64, _freed: usize, _pre_gc_used: usize) {
        self.collections += 1;
    }
}

#[test]
fn upcall_survives_gc() {
    // The list is passed in as an argument and then popped off the operand
    // stack by `op_invoke` before the sort arm runs, so for the duration of
    // the sort it lives *only* in the arm's Rust locals — no frame, no field,
    // no static. `shadow_roots` is the only thing keeping it alive; without
    // it the sweep frees the backing buffer mid-sort.
    //
    // The comparator allocates hard enough to cross GC_THRESHOLD several
    // times over the course of the sort, so collections land *between*
    // comparisons. Deliberately not pre-arming `alloc_count`: that fires a
    // collection on the first opcode of the caller, before the sort begins,
    // which would leave the shadow roots untested.
    let mut a = Asm::new();
    let this = a.class("Cmp");
    let obj = a.class(OBJ);
    let iface = a.class(CMP_IFACE);
    let integer = a.class(c::java_lang_Integer);
    let int_value = a.methodref(0x0A, integer, m::intValue, "()I");
    let junk = a.class(OBJ);
    let junk_ctor = a.methodref(0x0A, junk, "<init>", "()V");
    let mut body = vec![];
    for _ in 0..32 {
        body.extend_from_slice(&[
            0xBB,
            hi(junk),
            lo(junk), // new Object
            0x59,     // dup
            0xB7,
            hi(junk_ctor),
            lo(junk_ctor), // invokespecial <init>
            0x57,          // pop — immediately garbage
        ]);
    }
    body.extend_from_slice(&[
        0x2B,
        0xB6,
        hi(int_value),
        lo(int_value),
        0x2C,
        0xB6,
        hi(int_value),
        lo(int_value),
        0x64,
        0xAC,
    ]);
    let cmp_class = a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0001,
            name: m::compare,
            desc: CMP_DESC,
            max_stack: 4,
            max_locals: 3,
            code: &body,
            exc: &[],
        }],
    );

    let mut h = Harness::new(&[sort_caller_clearing_locals(), cmp_class]);
    let (list, buf) = h.new_list(&[9, 4, 7, 1, 8, 3, 6, 2, 5]);
    let cmp = Value::ObjectRef(h.objects.alloc("Cmp").expect("alloc"));

    let mut handler = GcCountingHandler { collections: 0 };
    execute(
        &h.classes,
        &mut h.strings,
        &mut h.objects,
        &mut h.arrays,
        &mut h.statics,
        &mut h.gc_state,
        &mut h.class_objects,
        &mut handler,
        0,
        0,
        &[list, cmp],
    )
    .expect("sort failed");

    assert!(
        handler.collections > 0,
        "no GC ran, so this proves nothing about shadow roots"
    );
    assert_eq!(
        h.list_ints(buf),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9],
        "a wrong or short result here means the list or its elements were \
         swept while the native sort held them"
    );
}

// ── 7. Argument validation ───────────────────────────────────────────────

#[test]
fn upcall_null_comparator_sorts_by_natural_order() {
    // `list.sort(null)` is natural ordering, as the JDK reads it (QA
    // 2026-09-13: it used to throw NullPointerException).
    let mut h = Harness::new(&[sort_caller(&[], None), ascending_comparator_class()]);
    let (list, buf) = h.new_list(&[2, 1, 3]);

    h.execute(0, &[list, Value::Null]).expect("sort(null)");
    assert_eq!(h.list_ints(buf), [1, 2, 3]);
}

// ── 8. The embedder-facing path: a handler arm that upcalls ──────────────

/// Serves `Probe.twice(Func, int)` by calling the Java `Func.apply(int)`
/// twice and returning the result — an *embedder-shaped* arm, reaching Java
/// through `NativeMethodHandler::invoke_java` rather than the builtin seam.
///
/// That this compiles at all is the point: `invoke_java` takes `&mut self`
/// while the arm already holds `&mut self`, so the handler reborrows itself
/// into the nested executor. A design that put the handler inside
/// `UpcallEnv` would hand out a second `&mut H` here.
struct TwiceHandler;

impl NativeMethodHandler for TwiceHandler {
    fn dispatch(
        &mut self,
        class_name: &str,
        method_name: &str,
        ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        if class_name != "Probe" || method_name != "twice" {
            return None;
        }
        let f = ctx.args[0];
        let x = ctx.args[1];
        let once = match self.invoke_java(ctx, f, m::apply, "(I)I", &[x]) {
            Ok(Some(v)) => v,
            Ok(None) => return Some(Err(JvmError::InvalidReference)),
            Err(e) => return Some(Err(e)),
        };
        match self.invoke_java(ctx, f, m::apply, "(I)I", &[once]) {
            Ok(Some(v)) => Some(Ok(Some(v))),
            Ok(None) => Some(Err(JvmError::InvalidReference)),
            Err(e) => Some(Err(e)),
        }
    }
}

/// `Fn` interface with `int apply(int)`, and `F implements Fn` returning
/// `x * 3`, plus a caller `m(F)I` = `Probe.twice(f, 2)`.
fn twice_classes() -> (&'static [u8], &'static [u8]) {
    let mut a = Asm::new();
    let this = a.class("F");
    let obj = a.class(OBJ);
    let iface = a.class("Fn");
    let body = vec![
        0x1B, // iload_1
        0x06, // iconst_3
        0x68, // imul
        0xAC, // ireturn
    ];
    let f = a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0001,
            name: m::apply,
            desc: "(I)I",
            max_stack: 2,
            max_locals: 2,
            code: &body,
            exc: &[],
        }],
    );

    let mut b = Asm::new();
    let cthis = b.class("Caller");
    let cobj = b.class(OBJ);
    let probe = b.class("Probe");
    let twice = b.methodref(0x0A, probe, "twice", "(LFn;I)I");
    let code = vec![
        0x2A, // aload_0 — the Fn
        0x05, // iconst_2
        0xB8,
        hi(twice),
        lo(twice), // invokestatic Probe.twice — no bytecode, hits the handler
        0xAC,      // ireturn
    ];
    let caller = b.finish_methods(
        0x0001,
        cthis,
        cobj,
        &[],
        &[Method {
            access: 0x0009,
            name: "m",
            desc: "(LFn;)I",
            max_stack: 3,
            max_locals: 1,
            code: &code,
            exc: &[],
        }],
    );
    (caller, f)
}

#[test]
fn embedder_arm_upcalls_into_java() {
    let (caller, f_class) = twice_classes();
    let mut h = Harness::new(&[caller, f_class]);
    let f = Value::ObjectRef(h.objects.alloc("F").expect("alloc"));

    let mut handler = TwiceHandler;
    let r = execute(
        &h.classes,
        &mut h.strings,
        &mut h.objects,
        &mut h.arrays,
        &mut h.statics,
        &mut h.gc_state,
        &mut h.class_objects,
        &mut handler,
        0,
        0,
        &[f],
    );
    // 2 * 3 = 6, then 6 * 3 = 18.
    assert_eq!(r.expect("upcall failed"), Some(Value::Int(18)));
    // M8: the handler's upcall had no constant-pool site, so it resolved
    // under a hashed key on F's heap class id — and the second `apply`
    // found it there (the entry names F.apply, which the hit check
    // accepts).
    use crate::resolve_cache::SiteKey;
    let Value::ObjectRef(fi) = f else {
        unreachable!()
    };
    let key = SiteKey::hashed(m::apply, "(I)I")
        .with_recv(SiteKey::recv_object(h.objects.class_id(fi).unwrap()));
    let hit = h
        .class_objects
        .resolve
        .method(key)
        .expect("upcall site cached");
    assert_eq!(hit.java(), Some((1, 0)), "F.apply");
}

#[test]
fn embedder_upcall_without_interpreter_fails_cleanly() {
    // A handler driven directly, with no interpreter behind it: `ctx.upcall`
    // is `None`, and `invoke_java` must say so rather than assume a frame
    // stack exists.
    let mut strings = StringTable::new();
    let mut objects = ObjectHeap::new();
    let mut arrays = ArrayHeap::new();
    let args = [Value::Null, Value::Int(1)];
    let mut ctx = NativeContext {
        descriptor: "(LFn;I)I",
        args: &args,
        strings: &mut strings,
        objects: &mut objects,
        arrays: &mut arrays,
        classes: Classes::linear(&[]),
        upcall: None,
    };
    let mut handler = TwiceHandler;
    match handler.dispatch("Probe", "twice", &mut ctx) {
        Some(Err(JvmError::NoSuchMethod)) => {}
        other => panic!("expected NoSuchMethod without an interpreter, got {other:?}"),
    }
}

/// M8: a native call carries its resolution site to the handler through
/// the upcall env, with the superclass re-walk step beside it — what a
/// handler's per-site memo keys on. `Probe.twice` has no class file: the
/// handler is asked under `Probe` at depth 0, then under `java/lang/Object`
/// at depth 1 when it declines, both for the same site.
#[test]
fn a_native_call_hands_the_handler_its_site_and_rewalk_depth() {
    use crate::resolve_cache::SiteKey;
    struct SiteRecorder(Vec<(Option<(SiteKey, u8)>, &'static str)>);
    impl NativeMethodHandler for SiteRecorder {
        fn dispatch(
            &mut self,
            class_name: &str,
            _method_name: &str,
            ctx: &mut NativeContext<'_>,
        ) -> Option<Result<Option<Value>, JvmError>> {
            let class: &'static str = if class_name == "Probe" {
                "Probe"
            } else if class_name == OBJ {
                OBJ
            } else {
                "?"
            };
            self.0.push((ctx.dispatch_site(), class));
            None
        }
    }
    let mut b = Asm::new();
    let cthis = b.class("Caller");
    let cobj = b.class(OBJ);
    let probe = b.class("Probe");
    let twice = b.methodref(0x0A, probe, "twice", "(I)I");
    let code = vec![0x05, 0xB8, hi(twice), lo(twice), 0xAC]; // iconst_2; invokestatic; ireturn
    let caller = b.finish(0x0001, cthis, cobj, &[], Some((1, &code, &[])));
    let mut h = Harness::new(&[caller]);
    let mut handler = SiteRecorder(Vec::new());
    let r = execute(
        &h.classes,
        &mut h.strings,
        &mut h.objects,
        &mut h.arrays,
        &mut h.statics,
        &mut h.gc_state,
        &mut h.class_objects,
        &mut handler,
        0,
        0,
        &[],
    );
    assert!(matches!(r, Err(JvmError::NoSuchMethod)));
    let site = SiteKey::cp(0, 1); // the only constant the linked code names
    assert_eq!(
        handler.0,
        vec![(Some((site, 0)), "Probe"), (Some((site, 1)), OBJ)]
    );
}

/// Step 6 of docs/designs/class-link-2026-09.md: a native claimed up the
/// receiver's chain leaves a claim hint on the site — the next call asks
/// that superclass first, at that depth, and never re-walks from the class
/// itself. When the hinted class declines, the full walk runs as before.
#[test]
fn a_claim_up_the_chain_is_remembered_and_taken_first() {
    use crate::resolve_cache::{SiteKey, Target};
    struct Claimer {
        seen: Vec<(Option<(SiteKey, u8)>, &'static str)>,
        claim: bool,
    }
    impl NativeMethodHandler for Claimer {
        fn dispatch(
            &mut self,
            class_name: &str,
            _method_name: &str,
            ctx: &mut NativeContext<'_>,
        ) -> Option<Result<Option<Value>, JvmError>> {
            let class: &'static str = if class_name == "Probe" {
                "Probe"
            } else if class_name == OBJ {
                OBJ
            } else {
                "?"
            };
            self.seen.push((ctx.dispatch_site(), class));
            (self.claim && class_name == OBJ).then(|| Ok(Some(Value::Int(7))))
        }
    }
    let mut b = Asm::new();
    let cthis = b.class("Caller");
    let cobj = b.class(OBJ);
    let probe = b.class("Probe");
    let twice = b.methodref(0x0A, probe, "twice", "(I)I");
    let code = vec![0x05, 0xB8, hi(twice), lo(twice), 0xAC]; // iconst_2; invokestatic; ireturn
    let caller = b.finish(0x0001, cthis, cobj, &[], Some((1, &code, &[])));
    let mut h = Harness::new(&[caller]);
    let mut handler = Claimer {
        seen: Vec::new(),
        claim: true,
    };
    let site = SiteKey::cp(0, 1); // the only constant the linked code names
    let call = |h: &mut Harness, handler: &mut Claimer| {
        handler.seen.clear();
        execute(
            &h.classes,
            &mut h.strings,
            &mut h.objects,
            &mut h.arrays,
            &mut h.statics,
            &mut h.gc_state,
            &mut h.class_objects,
            handler,
            0,
            0,
            &[],
        )
    };
    // Call 1: the class itself, then its superclass, which claims.
    assert_eq!(call(&mut h, &mut handler), Ok(Some(Value::Int(7))));
    assert_eq!(
        handler.seen,
        vec![(Some((site, 0)), "Probe"), (Some((site, 1)), OBJ)]
    );
    let hint = match h.class_objects.resolve.method(site).map(|m| m.target) {
        Some(Target::Native { hint }) => hint,
        other => panic!("expected a native entry, got {other:?}"),
    };
    assert_eq!(hint.map(|(_, depth)| depth), Some(1), "claimed one step up");
    // Call 2: straight to the superclass, at its depth.
    assert_eq!(call(&mut h, &mut handler), Ok(Some(Value::Int(7))));
    assert_eq!(handler.seen, vec![(Some((site, 1)), OBJ)]);
    // The hinted class declines: the walk from the class itself follows.
    handler.claim = false;
    assert!(matches!(
        call(&mut h, &mut handler),
        Err(JvmError::NoSuchMethod)
    ));
    assert_eq!(
        handler.seen,
        vec![
            (Some((site, 1)), OBJ),
            (Some((site, 0)), "Probe"),
            (Some((site, 1)), OBJ),
        ]
    );
}

/// A handler driven outside the interpreter has no site to memoise on.
#[test]
fn dispatch_site_is_none_without_an_upcall_env() {
    let mut strings = StringTable::new();
    let mut objects = ObjectHeap::new();
    let mut arrays = ArrayHeap::new();
    let ctx = NativeContext {
        descriptor: "()V",
        args: &[],
        strings: &mut strings,
        objects: &mut objects,
        arrays: &mut arrays,
        classes: Classes::linear(&[]),
        upcall: None,
    };
    assert_eq!(ctx.dispatch_site(), None);
}

// ── 5. A synchronized target reached through the upcall holds its monitor ─

/// Counts `monitor_enter`/`monitor_exit` and the keys they named.
struct MonitorCounter {
    enters: Vec<crate::types::MonitorKey>,
    exits: Vec<crate::types::MonitorKey>,
}

impl NativeMethodHandler for MonitorCounter {
    fn dispatch(
        &mut self,
        _class_name: &str,
        _method_name: &str,
        _ctx: &mut NativeContext<'_>,
    ) -> Option<Result<Option<Value>, JvmError>> {
        None
    }
    fn monitor_enter(&mut self, key: crate::types::MonitorKey) -> Result<(), JvmError> {
        self.enters.push(key);
        Ok(())
    }
    fn monitor_exit(&mut self, key: crate::types::MonitorKey) -> Result<(), JvmError> {
        self.exits.push(key);
        Ok(())
    }
}

/// The ascending comparator with `compare` declared `synchronized`.
fn synchronized_comparator_class() -> &'static [u8] {
    let mut a = Asm::new();
    let this = a.class("SyncCmp");
    let obj = a.class(OBJ);
    let iface = a.class(CMP_IFACE);
    let body = ascending_compare(&mut a);
    a.finish_methods(
        0x0001,
        this,
        obj,
        &[iface],
        &[Method {
            access: 0x0021, // public synchronized
            name: m::compare,
            desc: CMP_DESC,
            max_stack: 2,
            max_locals: 3,
            code: &body,
            exc: &[],
        }],
    )
}

/// `ArrayList.sort` calls back into a `synchronized compare`: every
/// comparison takes the comparator's monitor on entry and releases it on
/// return, exactly as a bytecode invoke of the method would. The upcall
/// used to push the frame without `enter_synchronized`, so the method ran
/// unlocked.
#[test]
fn upcall_into_a_synchronized_method_takes_and_releases_its_monitor() {
    let mut h = Harness::new(&[sort_caller(&[], None), synchronized_comparator_class()]);
    let (list, buf) = h.new_list(&[3, 1, 2]);
    let cmp_obj = h.objects.alloc("SyncCmp").expect("alloc");
    let cmp = Value::ObjectRef(cmp_obj);
    let mut handler = MonitorCounter {
        enters: Vec::new(),
        exits: Vec::new(),
    };
    execute(
        &h.classes,
        &mut h.strings,
        &mut h.objects,
        &mut h.arrays,
        &mut h.statics,
        &mut h.gc_state,
        &mut h.class_objects,
        &mut handler,
        0,
        0,
        &[list, cmp],
    )
    .expect("sort failed");
    assert_eq!(h.list_ints(buf), vec![1, 2, 3]);
    assert!(
        !handler.enters.is_empty(),
        "a synchronized compare reached through the upcall must take its monitor"
    );
    assert_eq!(
        handler.enters, handler.exits,
        "every entry is matched by an exit"
    );
    assert!(
        handler
            .enters
            .iter()
            .all(|k| *k == crate::types::MonitorKey::Object(cmp_obj)),
        "the monitor is the receiver's: {:?}",
        handler.enters
    );
}
