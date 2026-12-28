// SPDX-License-Identifier: GPL-3.0-only
//! `java/io/*` native methods — File / FileInputStream / FileOutputStream
//! over the `HalFs` seam (LittleFS on the device and in the simulator,
//! `TestHal`'s in-memory map under test), behind the storage sandbox: every
//! path an app names is mapped under its own directory first
//! (`crate::storage::sandbox`).
//!
//! Failures on the read side fold into the Java return value the way
//! `java.io.File`'s predicates report them — `false`, `0`, `-1`. Failures on
//! the write side — a refused path, a full volume, a rejected write — throw
//! `IOException`, as `java.io` does, so an app can catch them.
use crate::shrink_names::{c, ch, mh};
use pico_jvm::NativeKey;

// The LittleFS body that used to live here is this family's `HalFs` impl
// in `glue.rs`. Routing through the seam means these natives carry no
// `crate::fs` — a future family supplies storage by implementing one trait
// rather than editing this file — and the test build reaches the in-memory
// `TestHal` through the same seam.
use crate::hal::fs as backend;
use crate::storage::quota::{self, Refused};
use crate::storage::sandbox::{self, BUF};
use alloc::vec::Vec;
use pico_jvm::{
    array_heap::{encode_ref, ArrayHeap, ATYPE_BYTE, ATYPE_REF},
    heap::StringTable,
    object_heap::ObjectHeap,
    types::{JvmError, Value},
    NativeContext,
};

// ── field slot layouts (must match Java field declaration order; checked by
// `native_field_tables_tests`) ────────────────────────────────────────────
pub(crate) mod fields {
    pub mod file {
        pub const PATH: usize = 0;
    }
    pub mod fis {
        pub const PATH: usize = 0;
        pub const POS: usize = 1;
    }
    pub mod fos {
        pub const PATH: usize = 0;
        pub const POS: usize = 1;
    }
}

pub fn dispatch(
    key: NativeKey,
    ctx: &mut NativeContext<'_>,
) -> Option<Result<Option<Value>, JvmError>> {
    match (key.class, key.method) {
        (ch::java_io_File, mh::exists) => Some(file_bool(ctx, backend::exists)),
        (ch::java_io_File, mh::isFile) => Some(file_bool(ctx, backend::is_file)),
        (ch::java_io_File, mh::isDirectory) => Some(file_bool(ctx, backend::is_dir)),
        (ch::java_io_File, mh::length) => Some(file_length(ctx)),
        (ch::java_io_File, mh::createNewFile) => Some(file_create_new(ctx)),
        (ch::java_io_File, mh::delete) => Some(file_delete(ctx)),
        (ch::java_io_File, mh::mkdir) => Some(file_mkdir(ctx)),
        (ch::java_io_File, mh::renameTo) => Some(file_rename_to(ctx)),
        (ch::java_io_File, mh::list) => Some(file_list(ctx)),
        (ch::java_io_FileInputStream, mh::read) => Some(fis_read(ctx)),
        (ch::java_io_FileInputStream, mh::available) => Some(fis_available(ctx)),
        (ch::java_io_FileOutputStream, mh::initStream) => Some(fos_init_stream(ctx)),
        (ch::java_io_FileOutputStream, mh::write) => Some(fos_write(ctx)),
        (ch::java_io_FileOutputStream, mh::flush) => Some(Ok(None)),
        _ => None,
    }
}

// ── the sandbox at the seam ────────────────────────────────────────────────

/// The volume path for the app path `path`, built in `buf`; `None` when the
/// sandbox refuses it.
fn mapped<'b>(path: &str, buf: &'b mut [u8; BUF]) -> Option<&'b str> {
    sandbox::resolve(crate::packages::running(), path, buf).ok()
}

/// What a refused growth tells the app.
fn refusal(refused: Refused) -> &'static str {
    match refused {
        Refused::Cap => "storage cap reached",
        Refused::Reserve => "no space left on device",
    }
}

/// `IOException` carrying `msg`. Local rather than `super::throw_exception`
/// because the test build reaches this module through a `#[path]` shim at
/// the crate root, where `super` is not `native_handler`.
fn throw_io(ctx: &mut NativeContext<'_>, msg: &str) -> JvmError {
    match ctx.objects.alloc(c::java_io_IOException) {
        Some(idx) => {
            if let Some(midx) = ctx.strings.intern_dyn(msg.as_bytes()) {
                let _ = ctx.objects.register_exception_message(idx, midx);
            }
            JvmError::Exception(idx)
        }
        None => JvmError::StackOverflow,
    }
}

// ── File helpers ───────────────────────────────────────────────────────────

fn file_bool(
    ctx: &mut NativeContext<'_>,
    op: impl FnOnce(&str) -> bool,
) -> Result<Option<Value>, JvmError> {
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let mut buf = [0u8; BUF];
    let ok = mapped(path, &mut buf).is_some_and(op);
    Ok(Some(Value::Int(ok as i32)))
}

/// `File.mkdir()`: the package directory first, then the directory's pair
/// charged to the quota before it exists — a refused charge is Android's
/// `false` — and credited back when the `mkdir` itself fails.
fn file_mkdir(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let mut buf = [0u8; BUF];
    let ok = match mapped(path, &mut buf) {
        Some(volume) => {
            sandbox::ensure_package_dir();
            let pair = quota::DIR_BYTES as i64;
            if quota::charge(pair).is_err() {
                false
            } else {
                let made = backend::mkdir(volume);
                if !made {
                    let _ = quota::charge(-pair);
                }
                made
            }
        }
        None => false,
    };
    Ok(Some(Value::Int(ok as i32)))
}

/// `File.delete()`: what the entry occupied is credited back once it is gone.
fn file_delete(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let mut buf = [0u8; BUF];
    let ok = match mapped(path, &mut buf) {
        Some(volume) => {
            let held = if backend::is_dir(volume) {
                quota::DIR_BYTES
            } else {
                quota::file_bytes(backend::length(volume).max(0) as u64)
            };
            let gone = backend::delete(volume);
            if gone {
                let _ = quota::charge(-(held as i64));
            }
            gone
        }
        None => false,
    };
    Ok(Some(Value::Int(ok as i32)))
}

fn file_length(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let mut buf = [0u8; BUF];
    let len = mapped(path, &mut buf).map_or(0, backend::length);
    Ok(Some(Value::Long(len)))
}

/// `File.createNewFile()`: an empty write creates the file (`HalFs::write_at`
/// opens with CREATE); a path that is already there gives Android's
/// `false`, and one that cannot be created throws.
fn file_create_new(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let mut buf = [0u8; BUF];
    let Some(volume) = mapped(path, &mut buf) else {
        let msg = alloc::format!("path refused: {path}");
        return Err(throw_io(ctx, &msg));
    };
    if backend::exists(volume) {
        return Ok(Some(Value::Int(0)));
    }
    sandbox::ensure_package_dir();
    match backend::write_at(volume, 0, &[]) {
        // The open's per-file cache could not be allocated: OutOfMemoryError,
        // not IOException (the RP2040 reset here before the cache was
        // reserved fallibly, QA 2026-09-13).
        -2 => return Err(JvmError::StackOverflow),
        n if n < 0 => {
            let msg = alloc::format!("cannot create {path}");
            return Err(throw_io(ctx, &msg));
        }
        _ => {}
    }
    Ok(Some(Value::Int(1)))
}

fn file_rename_to(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let from = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let dest = as_obj(ctx.args.get(1))?;
    let dest_ref = ctx
        .objects
        .get_field(dest, fields::file::PATH)
        .ok_or(JvmError::InvalidReference)?;
    let dest_idx = as_string_ref(&dest_ref)?;
    let to = ctx
        .strings
        .resolve(dest_idx)
        .ok_or(JvmError::InvalidReference)?;
    let mut from_buf = [0u8; BUF];
    let mut to_buf = [0u8; BUF];
    let ok = match (mapped(from, &mut from_buf), mapped(to, &mut to_buf)) {
        (Some(from), Some(to)) => {
            sandbox::ensure_package_dir();
            backend::rename(from, to)
        }
        _ => false,
    };
    Ok(Some(Value::Int(ok as i32)))
}

/// `File.list()`: the directory's entry names as a `String[]`, or `null`
/// when the path is not a directory the app can read.
fn file_list(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::file::PATH)?;
    let mut buf = [0u8; BUF];
    let Some(volume) = mapped(path, &mut buf) else {
        return Ok(Some(Value::Null));
    };
    let mut entries = Vec::new();
    if !backend::list_dir(volume, &mut entries) {
        return Ok(Some(Value::Null));
    }
    let count = entries.len().min(u16::MAX as usize);
    let array = ctx
        .arrays
        .alloc(ATYPE_REF, count as u16)
        .ok_or(JvmError::StackOverflow)?;
    for (i, entry) in entries.iter().take(count).enumerate() {
        let name = ctx
            .strings
            .intern_dyn(entry.name.as_bytes())
            .ok_or(JvmError::StackOverflow)?;
        let slot = encode_ref(Value::Reference(name)).ok_or(JvmError::InvalidReference)?;
        ctx.arrays
            .store(array, i, slot)
            .ok_or(JvmError::InvalidReference)?;
    }
    Ok(Some(Value::ArrayRef(array)))
}

// ── FileInputStream.read(byte[], int, int) ─────────────────────────────────

fn fis_read(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let this = as_obj(ctx.args.first())?;
    let arr_idx = as_array(ctx.args.get(1))?;
    let (off, len) = checked_range(
        ctx,
        arr_idx,
        as_int(ctx.args.get(2))?,
        as_int(ctx.args.get(3))?,
    )?;
    if len == 0 {
        return Ok(Some(Value::Int(0)));
    }

    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::fis::PATH)?;
    let pos = get_long_field(ctx.objects, this, fields::fis::POS);
    let mut path_buf = [0u8; BUF];
    let Some(volume) = mapped(path, &mut path_buf) else {
        return Ok(Some(Value::Int(-1)));
    };

    let mut buf: Vec<u8> = Vec::new();
    let n = backend::read_at(volume, pos as u64, &mut buf, len);
    if n == -2 {
        // The read buffer could not be allocated: the heap is full, which
        // is an OutOfMemoryError for the app rather than an I/O failure.
        return Err(JvmError::StackOverflow);
    }
    if n <= 0 {
        // 0 = EOF returns -1 per InputStream contract; -1 from backend = error.
        return Ok(Some(Value::Int(-1)));
    }
    let written = store_bytes_into_array(ctx.arrays, arr_idx, off, &buf[..n as usize])?;
    ctx.objects
        .set_field(this, fields::fis::POS, Value::Long(pos + written as i64))
        .ok_or(JvmError::InvalidReference)?;
    Ok(Some(Value::Int(written as i32)))
}

fn fis_available(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let this = as_obj(ctx.args.first())?;
    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::fis::PATH)?;
    let pos = get_long_field(ctx.objects, this, fields::fis::POS);
    let mut buf = [0u8; BUF];
    let size = mapped(path, &mut buf).map_or(0, backend::length);
    let remaining = (size - pos).max(0);
    Ok(Some(Value::Int(remaining.min(i32::MAX as i64) as i32)))
}

// ── FileOutputStream.initStream(String, boolean) — static ──────────────────

/// Creates or truncates the file (appending: creates or measures it) and
/// returns where writing starts, or -1 when it cannot be opened: a refused
/// path, a directory, a missing parent, a full volume. The constructor turns
/// that into `FileNotFoundException`.
fn fos_init_stream(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let path_idx = as_string_ref(ctx.args.first().ok_or(JvmError::InvalidReference)?)?;
    let path = ctx
        .strings
        .resolve(path_idx)
        .ok_or(JvmError::InvalidReference)?;
    let append = as_int(ctx.args.get(1))? != 0;
    let mut buf = [0u8; BUF];
    const REFUSED: Result<Option<Value>, JvmError> = Ok(Some(Value::Long(-1)));
    let Some(volume) = mapped(path, &mut buf) else {
        return REFUSED;
    };
    if backend::is_dir(volume) {
        return REFUSED;
    }
    sandbox::ensure_package_dir();
    if !backend::is_file(volume) {
        // As `createNewFile`: an empty write creates it.
        return match backend::write_at(volume, 0, &[]) {
            -2 => Err(JvmError::StackOverflow),
            n if n < 0 => REFUSED,
            _ => Ok(Some(Value::Long(0))),
        };
    }
    if append {
        return Ok(Some(Value::Long(backend::length(volume))));
    }
    let held = quota::file_bytes(backend::length(volume).max(0) as u64);
    backend::truncate(volume);
    let _ = quota::charge(-(held as i64));
    Ok(Some(Value::Long(0)))
}

// ── FileOutputStream.write(byte[], int, int) ───────────────────────────────

fn fos_write(ctx: &mut NativeContext<'_>) -> Result<Option<Value>, JvmError> {
    let this = as_obj(ctx.args.first())?;
    let arr_idx = as_array(ctx.args.get(1))?;
    let (off, len) = checked_range(
        ctx,
        arr_idx,
        as_int(ctx.args.get(2))?,
        as_int(ctx.args.get(3))?,
    )?;

    let path = resolve_path_field(ctx.args, ctx.objects, ctx.strings, fields::fos::PATH)?;
    let pos = get_long_field(ctx.objects, this, fields::fos::POS);
    let mut path_buf = [0u8; BUF];
    let Some(volume) = mapped(path, &mut path_buf) else {
        let msg = alloc::format!("path refused: {path}");
        return Err(throw_io(ctx, &msg));
    };

    sandbox::ensure_package_dir();
    // The quota sees the growth before the bytes land, so a refused write
    // leaves the file as it was.
    let before = backend::length(volume).max(0) as u64;
    let after = before.max(pos as u64 + len as u64);
    let growth = (quota::file_bytes(after) - quota::file_bytes(before)) as i64;
    if let Err(refused) = quota::charge(growth) {
        let msg = alloc::format!("{}: {path}", refusal(refused));
        return Err(throw_io(ctx, &msg));
    }
    // The window goes out in 256-byte chunks that the backend asks for
    // one at a time, inside a single open of the file: a heap copy of the
    // whole array window (20 KB for a 20 KB write) was an infallible
    // allocation the RP2040 could not honour (QA 2026-09-13), and one
    // `write_at` per chunk was a LittleFS metadata commit and a tail-block
    // copy per 256 bytes (quotademo's 63 blobs on the touch kit, 2026-09-27).
    let arrays = &*ctx.arrays;
    let mut load_error: Option<JvmError> = None;
    let mut done = 0usize;
    let wrote =
        backend::write_from(
            volume,
            pos as u64,
            len,
            &mut |chunk: &mut [u8]| match load_bytes_into(arrays, arr_idx, off + done, chunk) {
                Ok(()) => {
                    done += chunk.len();
                    true
                }
                Err(e) => {
                    load_error = Some(e);
                    false
                }
            },
        );
    if let Some(e) = load_error {
        return Err(e);
    }
    let landed = if wrote < 0 { 0 } else { wrote as usize };
    if wrote < 0 || landed < len {
        // Charge only what actually landed.
        let landed_end = before.max(pos as u64 + landed as u64);
        let landed_growth = (quota::file_bytes(landed_end) - quota::file_bytes(before)) as i64;
        let _ = quota::charge(landed_growth - growth);
        if wrote == -2 {
            // The open's per-file cache could not be allocated: the
            // heap is full, an OutOfMemoryError rather than an I/O
            // failure (see fis_read).
            return Err(JvmError::StackOverflow);
        }
        let msg = alloc::format!("cannot write {path}");
        return Err(throw_io(ctx, &msg));
    }
    ctx.objects
        .set_field(this, fields::fos::POS, Value::Long(pos + landed as i64))
        .ok_or(JvmError::InvalidReference)?;
    Ok(None)
}

/// Validate a `(byte[], off, len)` triple the way `java.io` does: negative
/// values or a window past the array end throw IndexOutOfBoundsException.
/// Without this a negative `len` went through `as usize` straight into a
/// `vec![0u8; len]` in the backend.
fn checked_range(
    ctx: &mut NativeContext<'_>,
    arr_idx: u16,
    off: i32,
    len: i32,
) -> Result<(usize, usize), JvmError> {
    let arr_len = ctx
        .arrays
        .length(arr_idx)
        .ok_or(JvmError::InvalidReference)? as usize;
    let ok = off >= 0 && len >= 0 && (off as usize).saturating_add(len as usize) <= arr_len;
    if !ok {
        return Err(
            match ctx.objects.alloc(c::java_lang_IndexOutOfBoundsException) {
                Some(idx) => JvmError::Exception(idx),
                None => JvmError::StackOverflow,
            },
        );
    }
    Ok((off as usize, len as usize))
}

// ── arg / field extraction ─────────────────────────────────────────────────

fn as_obj(v: Option<&Value>) -> Result<u16, JvmError> {
    match v {
        Some(Value::ObjectRef(i)) => Ok(*i),
        _ => Err(JvmError::InvalidReference),
    }
}

fn as_array(v: Option<&Value>) -> Result<u16, JvmError> {
    match v {
        Some(Value::ArrayRef(i)) => Ok(*i),
        _ => Err(JvmError::InvalidReference),
    }
}

fn as_int(v: Option<&Value>) -> Result<i32, JvmError> {
    match v {
        Some(Value::Int(i)) => Ok(*i),
        _ => Err(JvmError::InvalidReference),
    }
}

fn as_string_ref(v: &Value) -> Result<u16, JvmError> {
    match v {
        Value::Reference(i) => Ok(*i),
        _ => Err(JvmError::InvalidReference),
    }
}

fn get_long_field(objects: &ObjectHeap, this: u16, slot: usize) -> i64 {
    match objects.get_field(this, slot) {
        Some(Value::Long(v)) => v,
        _ => 0,
    }
}

fn resolve_path_field<'a>(
    args: &[Value],
    objects: &ObjectHeap,
    strings: &'a StringTable,
    slot: usize,
) -> Result<&'a str, JvmError> {
    let this = as_obj(args.first())?;
    let v = objects
        .get_field(this, slot)
        .ok_or(JvmError::InvalidReference)?;
    let idx = as_string_ref(&v)?;
    strings.resolve(idx).ok_or(JvmError::InvalidReference)
}

/// Copy `dst.len()` bytes of the `byte[]` at `idx` from `off` into `dst`.
fn load_bytes_into(
    arrays: &ArrayHeap,
    idx: u16,
    off: usize,
    dst: &mut [u8],
) -> Result<(), JvmError> {
    let n = arrays.length(idx).ok_or(JvmError::InvalidReference)? as usize;
    if off.saturating_add(dst.len()) > n {
        return Err(JvmError::InvalidReference);
    }
    for (i, b) in dst.iter_mut().enumerate() {
        let raw = arrays
            .load(idx, off + i)
            .ok_or(JvmError::InvalidReference)?;
        *b = raw as i8 as u8;
    }
    Ok(())
}

fn store_bytes_into_array(
    arrays: &mut ArrayHeap,
    idx: u16,
    off: usize,
    bytes: &[u8],
) -> Result<usize, JvmError> {
    let atype = arrays.atype(idx).ok_or(JvmError::InvalidReference)?;
    if atype != ATYPE_BYTE {
        return Err(JvmError::InvalidReference);
    }
    let n = arrays.length(idx).ok_or(JvmError::InvalidReference)? as usize;
    if off.saturating_add(bytes.len()) > n {
        return Err(JvmError::InvalidReference);
    }
    for (i, b) in bytes.iter().enumerate() {
        arrays
            .store(idx, off + i, *b as i8 as i32)
            .ok_or(JvmError::InvalidReference)?;
    }
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shrink_names::m;
    use pico_jvm::array_heap::decode_ref;
    use pico_jvm::class_file::Classes;
    use pico_jvm::NativeKey;

    /// A File / FileInputStream / FileOutputStream object over `path` (the
    /// three share the field layout: the path first, then the stream's
    /// position).
    fn object_over(
        objects: &mut ObjectHeap,
        strings: &mut StringTable,
        class: &'static str,
        path: &'static str,
    ) -> u16 {
        let this = objects.alloc(class).unwrap();
        let p = strings.intern(path.as_bytes()).unwrap();
        objects.set_field(this, fields::fis::PATH, Value::Reference(p));
        if class != c::java_io_File {
            objects.set_field(this, fields::fis::POS, Value::Long(0));
        }
        this
    }

    /// A stream object over `path` with the in-memory backend holding
    /// `content` at that very path (no sandbox: no package runs).
    fn stream_over(
        objects: &mut ObjectHeap,
        strings: &mut StringTable,
        class: &'static str,
        path: &'static str,
        content: &[u8],
    ) -> u16 {
        backend::truncate(path);
        backend::write_at(path, 0, content);
        object_over(objects, strings, class, path)
    }

    fn call(
        class: &str,
        method: &str,
        args: &[Value],
        objects: &mut ObjectHeap,
        strings: &mut StringTable,
        arrays: &mut ArrayHeap,
    ) -> Result<Option<Value>, JvmError> {
        let mut ctx = NativeContext {
            classes: Classes::linear(&[]),
            descriptor: "([BII)I",
            args,
            strings,
            objects,
            arrays,
            upcall: None,
        };
        dispatch(NativeKey::of(class, method), &mut ctx).expect("io method handled")
    }

    #[test]
    fn read_and_write_reject_bad_offsets_with_index_out_of_bounds() {
        // The directory is a process-wide static: hold it so no other test's
        // running package maps these raw paths somewhere else.
        let _g = crate::packages::test_support::lock();
        crate::packages::set_running(None);
        // A negative len went through `as usize` into `vec![0u8; len]` — a
        // capacity-overflow panic on the host, an allocation failure on
        // device. Android's InputStream.read throws IndexOutOfBoundsException.
        let mut objects = ObjectHeap::new();
        let mut strings = StringTable::new();
        let mut arrays = ArrayHeap::new();
        let fis = stream_over(
            &mut objects,
            &mut strings,
            c::java_io_FileInputStream,
            "/bugbash-f6-in",
            b"hello",
        );
        let fos = stream_over(
            &mut objects,
            &mut strings,
            c::java_io_FileOutputStream,
            "/bugbash-f6-out",
            b"",
        );
        let buf = arrays.alloc(ATYPE_BYTE, 4).unwrap();
        for (class, this, m) in [
            (c::java_io_FileInputStream, fis, m::read),
            (c::java_io_FileOutputStream, fos, m::write),
        ] {
            for (off, len) in [(0, -1), (-1, 2), (3, 2), (0, 5), (i32::MAX, 1)] {
                let r = call(
                    class,
                    m,
                    &[
                        Value::ObjectRef(this),
                        Value::ArrayRef(buf),
                        Value::Int(off),
                        Value::Int(len),
                    ],
                    &mut objects,
                    &mut strings,
                    &mut arrays,
                );
                let Err(JvmError::Exception(idx)) = r else {
                    panic!("{m}(off={off}, len={len}) = {r:?}");
                };
                assert_eq!(
                    objects.class_name(idx),
                    Some(c::java_lang_IndexOutOfBoundsException),
                    "{m}(off={off}, len={len})"
                );
            }
        }
        // A well-formed read still works: 4 bytes of "hello" into the buffer.
        let r = call(
            c::java_io_FileInputStream,
            m::read,
            &[
                Value::ObjectRef(fis),
                Value::ArrayRef(buf),
                Value::Int(0),
                Value::Int(4),
            ],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(r, Ok(Some(Value::Int(4))));
        assert_eq!(arrays.load(buf, 0), Some(b'h' as i32));
        // len == 0 reads nothing and returns 0 (InputStream contract).
        let r = call(
            c::java_io_FileInputStream,
            m::read,
            &[
                Value::ObjectRef(fis),
                Value::ArrayRef(buf),
                Value::Int(0),
                Value::Int(0),
            ],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(r, Ok(Some(Value::Int(0))));
    }

    // J-fix 46ec6d76: both stream arms move the window through a 256-byte
    // stack buffer instead of a heap copy of the whole window (a 20 KB
    // `vec!` reset testbench_rp2040). The chunk loop is what needs the
    // behavioural check: the window must round-trip byte for byte across
    // the boundaries, at every offset, including a partial last chunk.
    #[test]
    fn a_window_larger_than_one_chunk_round_trips_byte_for_byte() {
        let _g = crate::packages::test_support::lock();
        crate::packages::set_running(None);
        let mut objects = ObjectHeap::new();
        let mut strings = StringTable::new();
        let mut arrays = ArrayHeap::new();

        // Sizes either side of the 256-byte chunk, and one that is not a
        // multiple of it (the partial tail).
        for len in [255usize, 256, 257, 512, 1000] {
            let fos = stream_over(
                &mut objects,
                &mut strings,
                c::java_io_FileOutputStream,
                "/qa-chunk-out",
                b"",
            );
            let src = arrays.alloc(ATYPE_BYTE, len as u16).unwrap();
            for i in 0..len {
                // A pattern that differs per index, so a chunk written at
                // the wrong offset shows up.
                arrays.store(src, i, (i % 251) as i8 as i32).unwrap();
            }
            let r = call(
                c::java_io_FileOutputStream,
                m::write,
                &[
                    Value::ObjectRef(fos),
                    Value::ArrayRef(src),
                    Value::Int(0),
                    Value::Int(len as i32),
                ],
                &mut objects,
                &mut strings,
                &mut arrays,
            );
            assert_eq!(r, Ok(None), "write of {len} bytes");

            let fis = object_over(
                &mut objects,
                &mut strings,
                c::java_io_FileInputStream,
                "/qa-chunk-out",
            );
            let dst = arrays.alloc(ATYPE_BYTE, len as u16).unwrap();
            let r = call(
                c::java_io_FileInputStream,
                m::read,
                &[
                    Value::ObjectRef(fis),
                    Value::ArrayRef(dst),
                    Value::Int(0),
                    Value::Int(len as i32),
                ],
                &mut objects,
                &mut strings,
                &mut arrays,
            );
            assert_eq!(r, Ok(Some(Value::Int(len as i32))), "read of {len} bytes");
            for i in 0..len {
                assert_eq!(
                    arrays.load(dst, i),
                    arrays.load(src, i),
                    "byte {i} of a {len}-byte window"
                );
            }
        }
    }

    // The same, written from an offset inside the array: the chunk loop
    // reads `off + done`, so an offset dropped on the second chunk lands
    // the wrong bytes on the device and nowhere else.
    #[test]
    fn a_window_written_from_an_offset_keeps_its_alignment() {
        let _g = crate::packages::test_support::lock();
        crate::packages::set_running(None);
        let mut objects = ObjectHeap::new();
        let mut strings = StringTable::new();
        let mut arrays = ArrayHeap::new();
        let fos = stream_over(
            &mut objects,
            &mut strings,
            c::java_io_FileOutputStream,
            "/qa-chunk-off",
            b"",
        );
        let (off, len) = (300usize, 600usize);
        let src = arrays.alloc(ATYPE_BYTE, (off + len) as u16).unwrap();
        for i in 0..off + len {
            arrays.store(src, i, (i % 251) as i8 as i32).unwrap();
        }
        let r = call(
            c::java_io_FileOutputStream,
            m::write,
            &[
                Value::ObjectRef(fos),
                Value::ArrayRef(src),
                Value::Int(off as i32),
                Value::Int(len as i32),
            ],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(r, Ok(None));

        let fis = object_over(
            &mut objects,
            &mut strings,
            c::java_io_FileInputStream,
            "/qa-chunk-off",
        );
        let dst = arrays.alloc(ATYPE_BYTE, len as u16).unwrap();
        let r = call(
            c::java_io_FileInputStream,
            m::read,
            &[
                Value::ObjectRef(fis),
                Value::ArrayRef(dst),
                Value::Int(0),
                Value::Int(len as i32),
            ],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(r, Ok(Some(Value::Int(len as i32))));
        for i in 0..len {
            assert_eq!(
                arrays.load(dst, i),
                arrays.load(src, off + i),
                "byte {i} of the window starting at {off}"
            );
        }
    }

    /// With a package running, every app path lands under `/data/<package>`,
    /// a climb is refused (`false` on the read side, `IOException` on the
    /// write side), and `File.list()` reads the mapped directory back.
    #[test]
    fn app_paths_land_under_the_running_package() {
        let _g = crate::packages::test_support::lock();
        crate::packages::set_running(Some("com.sandbox"));
        let mut objects = ObjectHeap::new();
        let mut strings = StringTable::new();
        let mut arrays = ArrayHeap::new();

        // FileOutputStream("/note") → the volume's /data/com.sandbox/note.
        let fos = object_over(
            &mut objects,
            &mut strings,
            c::java_io_FileOutputStream,
            "/note",
        );
        let payload = arrays.alloc(ATYPE_BYTE, 2).unwrap();
        arrays.store(payload, 0, b'h' as i32);
        arrays.store(payload, 1, b'i' as i32);
        let r = call(
            c::java_io_FileOutputStream,
            m::write,
            &[
                Value::ObjectRef(fos),
                Value::ArrayRef(payload),
                Value::Int(0),
                Value::Int(2),
            ],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(r, Ok(None));
        assert!(backend::exists("/data/com.sandbox/note"));
        assert!(!backend::exists("/note"));

        // File("/note").exists() and length() see it through the mapping.
        let file = object_over(&mut objects, &mut strings, c::java_io_File, "/note");
        let exists = call(
            c::java_io_File,
            m::exists,
            &[Value::ObjectRef(file)],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(exists, Ok(Some(Value::Int(1))));
        let length = call(
            c::java_io_File,
            m::length,
            &[Value::ObjectRef(file)],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(length, Ok(Some(Value::Long(2))));

        // File("/").list() names it.
        let root = object_over(&mut objects, &mut strings, c::java_io_File, "/");
        let listed = call(
            c::java_io_File,
            m::list,
            &[Value::ObjectRef(root)],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        let Ok(Some(Value::ArrayRef(names))) = listed else {
            panic!("list() = {listed:?}");
        };
        assert_eq!(arrays.length(names), Some(1));
        let Value::Reference(name) = decode_ref(arrays.load(names, 0).unwrap()) else {
            panic!("not a string");
        };
        assert_eq!(strings.resolve(name), Some("note"));

        // A climb: false from a predicate, IOException from a write.
        let climb = object_over(&mut objects, &mut strings, c::java_io_File, "/../x");
        let exists = call(
            c::java_io_File,
            m::exists,
            &[Value::ObjectRef(climb)],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        assert_eq!(exists, Ok(Some(Value::Int(0))));
        let created = call(
            c::java_io_File,
            m::createNewFile,
            &[Value::ObjectRef(climb)],
            &mut objects,
            &mut strings,
            &mut arrays,
        );
        let Err(JvmError::Exception(idx)) = created else {
            panic!("createNewFile past the root = {created:?}");
        };
        assert_eq!(objects.class_name(idx), Some(c::java_io_IOException));

        crate::packages::set_running(None);
    }
}
