// SPDX-License-Identifier: GPL-3.0-only
use crate::{
    heap::StringTable,
    object_heap::{iter_store::IterSource, iter_store::IteratorState, ObjectHeap},
    types::{JvmError, Value},
};

use super::NativeContext;
use super::INIT;
use crate::names::{c, d, mh};

/// Extract the list buffer index stored in field 0 of an ArrayList receiver.
fn get_list_buf(objects: &ObjectHeap, args: &[Value]) -> Result<u16, JvmError> {
    let Value::ObjectRef(obj_idx) = args.first().copied().unwrap_or(Value::Null) else {
        return Err(JvmError::InvalidReference);
    };
    match objects.get_field(obj_idx, 0) {
        Some(Value::Int(n)) => Ok(n as u16),
        _ => Err(JvmError::InvalidReference),
    }
}

/// Java's ArrayList throws IndexOutOfBoundsException (catchable) for a bad
/// index — `i as usize` on a negative index simply misses the buffer.
fn index_out_of_bounds(ctx: &mut NativeContext<'_>) -> JvmError {
    super::throw_named(ctx, c::java_lang_IndexOutOfBoundsException)
}

/// Value equality for ArrayList.contains — uses value-based equality for
/// autoboxed wrapper objects so that `contains(42)` finds `Integer(42)` even
/// when the two `ObjectRef` indices differ (i.e., different heap slots).
fn values_eq(a: Value, b: Value, objects: &ObjectHeap, strings: &StringTable) -> bool {
    crate::object_heap::key_eq(a, b, objects, strings)
}

/// `new ArrayList<>(source)`: append what `source` iterates to the empty list
/// `dst`. The builtin collections are read in place; anything else — an entry
/// view, whose elements are made as they are iterated, or an app's own
/// `Collection` — is refused rather than copied as empty.
fn copy_from(ctx: &mut NativeContext<'_>, dst: u16) -> Result<(), JvmError> {
    let source = match ctx.args.get(1).copied() {
        Some(Value::ObjectRef(s)) => s,
        _ => return Err(super::throw_named(ctx, c::java_lang_NullPointerException)),
    };
    let buf = match ctx.objects.get_field(source, 0) {
        Some(Value::Int(n)) => n as u16,
        _ => 0,
    };
    let source = match ctx.objects.class_name(source) {
        Some(c::java_util_ArrayList) => IterSource::List(buf),
        Some(c::java_util_HashSet | c::java_util_LinkedHashSet | c::java_util_HashMap_KeySet) => {
            IterSource::MapKeys(buf)
        }
        Some(c::java_util_HashMap_Values) => IterSource::MapValues(buf),
        _ => {
            return Err(super::throw_named(
                ctx,
                c::java_lang_UnsupportedOperationException,
            ))
        }
    };
    let mut i = 0;
    loop {
        let next = match source {
            IterSource::List(b) => ctx.objects.list_get(b, i),
            IterSource::MapValues(b) => ctx.objects.map_entry_at(b, i).map(|e| e.1),
            IterSource::MapKeys(b) | IterSource::MapEntries(b) => {
                ctx.objects.map_entry_at(b, i).map(|e| e.0)
            }
        };
        let Some(v) = next else { return Ok(()) };
        if ctx.objects.list_add(dst, v).is_err() {
            return Err(super::throw_named(ctx, c::java_lang_OutOfMemoryError));
        }
        i += 1;
    }
}

pub(crate) fn dispatch(
    method: u32,
    ctx: &mut NativeContext<'_>,
) -> Option<Result<Option<Value>, JvmError>> {
    match method {
        INIT => {
            // <init>(), <init>(int initialCapacity) — the hint is ignored — or
            // <init>(Collection).
            let Value::ObjectRef(obj_idx) = ctx.args.first().copied().unwrap_or(Value::Null) else {
                return Some(Err(JvmError::InvalidReference));
            };
            let buf_idx = match ctx.objects.list_alloc() {
                Some(i) => i,
                None => return Some(Err(JvmError::StackOverflow)),
            };
            if ctx
                .objects
                .set_field(obj_idx, 0, Value::Int(buf_idx as i32))
                .is_none()
            {
                return Some(Err(JvmError::StackOverflow));
            }
            if ctx.descriptor == d::Collection__V {
                if let Err(e) = copy_from(ctx, buf_idx) {
                    return Some(Err(e));
                }
            }
            Some(Ok(None))
        }
        mh::add => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            if ctx.descriptor.starts_with("(I") {
                // add(int index, Object element) → void
                let Value::Int(i) = ctx.args.get(1).copied().unwrap_or(Value::Null) else {
                    return Some(Err(JvmError::InvalidReference));
                };
                let v = ctx.args.get(2).copied().unwrap_or(Value::Null);
                if i < 0 || i as usize > ctx.objects.list_len(buf_idx) {
                    return Some(Err(index_out_of_bounds(ctx)));
                }
                if ctx.objects.list_insert(buf_idx, i as usize, v).is_err() {
                    return Some(Err(super::throw_named(ctx, c::java_lang_OutOfMemoryError)));
                }
                Some(Ok(None))
            } else {
                // add(Object element) → boolean (always true)
                let v = ctx.args.get(1).copied().unwrap_or(Value::Null);
                if ctx.objects.list_add(buf_idx, v).is_err() {
                    return Some(Err(super::throw_named(ctx, c::java_lang_OutOfMemoryError)));
                }
                Some(Ok(Some(Value::Int(1))))
            }
        }
        mh::get => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            let Value::Int(i) = ctx.args.get(1).copied().unwrap_or(Value::Null) else {
                return Some(Err(JvmError::InvalidReference));
            };
            match ctx.objects.list_get(buf_idx, i as usize) {
                Some(v) => Some(Ok(Some(v))),
                None => Some(Err(index_out_of_bounds(ctx))),
            }
        }
        mh::size => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            Some(Ok(Some(Value::Int(ctx.objects.list_len(buf_idx) as i32))))
        }
        mh::isEmpty => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            Some(Ok(Some(Value::Int(
                (ctx.objects.list_len(buf_idx) == 0) as i32,
            ))))
        }
        mh::set => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            let Value::Int(i) = ctx.args.get(1).copied().unwrap_or(Value::Null) else {
                return Some(Err(JvmError::InvalidReference));
            };
            let v = ctx.args.get(2).copied().unwrap_or(Value::Null);
            match usize::try_from(i)
                .ok()
                .and_then(|i| ctx.objects.list_set(buf_idx, i, v))
            {
                Some(old) => Some(Ok(Some(old))),
                None => Some(Err(index_out_of_bounds(ctx))),
            }
        }
        mh::remove => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            if !ctx.descriptor.starts_with("(I") {
                // remove(Object) -> boolean: drop the first equal element.
                let needle = ctx.args.get(1).copied().unwrap_or(Value::Null);
                let len = ctx.objects.list_len(buf_idx);
                let pos = (0..len).find(|&i| {
                    let elem = ctx.objects.list_get(buf_idx, i).unwrap_or(Value::Null);
                    values_eq(elem, needle, ctx.objects, ctx.strings)
                });
                if let Some(i) = pos {
                    ctx.objects.list_remove(buf_idx, i);
                }
                return Some(Ok(Some(Value::Int(pos.is_some() as i32))));
            }
            let Value::Int(i) = ctx.args.get(1).copied().unwrap_or(Value::Null) else {
                return Some(Err(JvmError::InvalidReference));
            };
            match ctx.objects.list_remove(buf_idx, i as usize) {
                Some(v) => Some(Ok(Some(v))),
                None => Some(Err(index_out_of_bounds(ctx))),
            }
        }
        mh::clear => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            ctx.objects.list_clear(buf_idx);
            Some(Ok(None))
        }
        mh::iterator => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            let Some(Value::ObjectRef(owner)) = ctx.args.first().copied() else {
                return Some(Err(JvmError::InvalidReference));
            };
            let iter_obj = match ctx.objects.alloc(c::java_util_Iterator) {
                Some(idx) => idx,
                None => return Some(Err(JvmError::StackOverflow)),
            };
            if ctx
                .objects
                .iter_register(
                    iter_obj,
                    IteratorState {
                        source: IterSource::List(buf_idx),
                        position: 0,
                        owner,
                        expected_mods: ctx.objects.list_mod_count(buf_idx),
                        last_returned: None,
                    },
                )
                .is_err()
            {
                return Some(Err(JvmError::StackOverflow));
            }
            Some(Ok(Some(Value::ObjectRef(iter_obj))))
        }
        // toArray() / toArray(T[]): always a fresh Object[] of exactly the
        // list's length — the array argument is neither filled nor returned
        // (documented divergence; Kotlin's `toTypedArray()` passes an empty
        // one and reads the result).
        mh::toArray => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            let len = ctx.objects.list_len(buf_idx);
            let arr = match ctx.arrays.alloc(crate::array_heap::ATYPE_REF, len as u16) {
                Some(a) => a,
                None => return Some(Err(JvmError::StackOverflow)),
            };
            for i in 0..len {
                let v = ctx.objects.list_get(buf_idx, i).unwrap_or(Value::Null);
                let Some(raw) = crate::array_heap::encode_ref(v) else {
                    return Some(Err(JvmError::InvalidReference));
                };
                ctx.arrays.store(arr, i, raw);
            }
            Some(Ok(Some(Value::ArrayRef(arr))))
        }
        mh::contains => {
            let buf_idx = match get_list_buf(ctx.objects, ctx.args) {
                Ok(i) => i,
                Err(e) => return Some(Err(e)),
            };
            let needle = ctx.args.get(1).copied().unwrap_or(Value::Null);
            let len = ctx.objects.list_len(buf_idx);
            let mut found = false;
            for i in 0..len {
                let elem = ctx.objects.list_get(buf_idx, i).unwrap_or(Value::Null);
                if values_eq(elem, needle, ctx.objects, ctx.strings) {
                    found = true;
                    break;
                }
            }
            Some(Ok(Some(Value::Int(found as i32))))
        }
        _ => None,
    }
}
