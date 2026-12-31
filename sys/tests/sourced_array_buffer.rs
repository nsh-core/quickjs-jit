//! `JS_NewSourcedArrayBuffer`: arrays over bytes that are not in memory act
//! like ordinary ones.

use rquickjs_sys as qjs;
use std::{
    ffi::{c_int, c_void, CString},
    ptr,
};

struct Bytes {
    bytes: Vec<u8>,
    fail: bool,
    freed: *mut bool,
}

unsafe extern "C" fn read(
    ctx: *mut qjs::JSContext,
    opaque: *mut c_void,
    offset: usize,
    out: *mut u8,
    len: usize,
) -> c_int {
    let b = unsafe { &*opaque.cast::<Bytes>() };
    if b.fail {
        unsafe { qjs::JS_ThrowTypeError(ctx, c"the file changed".as_ptr()) };
        return -1;
    }
    unsafe { ptr::copy_nonoverlapping(b.bytes[offset..offset + len].as_ptr(), out, len) };
    0
}

unsafe extern "C" fn write(
    _: *mut qjs::JSContext,
    opaque: *mut c_void,
    offset: usize,
    bytes: *const u8,
    len: usize,
) -> c_int {
    let b = unsafe { &mut *opaque.cast::<Bytes>() };
    unsafe {
        ptr::copy_nonoverlapping(bytes, b.bytes[offset..offset + len].as_mut_ptr(), len);
    }
    0
}

unsafe extern "C" fn release(_: *mut qjs::JSRuntime, opaque: *mut c_void) {
    unsafe {
        let b = Box::from_raw(opaque.cast::<Bytes>());
        assert!(!*b.freed, "freed twice");
        *b.freed = true;
    }
}

static SOURCE: qjs::JSArrayBufferSource = qjs::JSArrayBufferSource {
    read,
    write,
    release,
};

/// Evaluates `code` with `a`, a `Uint8Array` of 4096 bytes, sourced or not.
fn eval(code: &str, sourced: bool, fail: bool) -> String {
    let mut freed = false;
    let out;
    unsafe {
        let rt = qjs::JS_NewRuntime();
        let ctx = qjs::JS_NewContext(rt);
        let global = qjs::JS_GetGlobalObject(ctx);
        let bytes: Vec<u8> = (0..4096u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let buffer = if sourced {
            let b = Box::into_raw(Box::new(Bytes {
                bytes,
                fail,
                freed: &mut freed,
            }));
            let v = qjs::JS_NewSourcedArrayBuffer(ctx, 4096, &SOURCE, b.cast());
            assert_eq!(qjs::JS_GetArrayBufferSource(v, &SOURCE), b.cast());
            v
        } else {
            let v = qjs::JS_NewArrayBufferCopy(ctx, bytes.as_ptr(), 4096);
            assert!(qjs::JS_GetArrayBufferSource(v, &SOURCE).is_null());
            v
        };
        qjs::JS_SetPropertyStr(ctx, global, c"buffer".as_ptr(), buffer);
        let code = CString::new(format!(
            "const a = new Uint8Array(buffer); let r;
             try {{ r = (() => {{ {code} }})(); }} catch (e) {{ r = 'threw ' + e.message; }}
             typeof r === 'string' ? r : JSON.stringify(r) ?? 'undefined'"
        ))
        .unwrap();
        let v = qjs::JS_Eval(
            ctx,
            code.as_ptr(),
            code.as_bytes().len() as _,
            c"t".as_ptr(),
            0,
        );
        let p = qjs::JS_ToCString(ctx, v);
        assert!(!p.is_null(), "{code:?}");
        out = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
        qjs::JS_FreeCString(ctx, p);
        qjs::JS_FreeValue(ctx, v);
        qjs::JS_FreeValue(ctx, global);
        qjs::JS_FreeContext(ctx);
        qjs::JS_FreeRuntime(rt);
    }
    assert_eq!(freed, sourced);
    out
}

#[test]
fn a_sourced_array_acts_like_an_ordinary_one() {
    for code in [
        "return [a.length, a.byteLength, a.byteOffset, a[0], a[1], a[4095], a[4096], a[-1], a['7'], a['1.5']]",
        "let s = 0; for (let i = 0; i < a.length; i++) s = (s * 31 + a[i]) | 0; return s",
        "let s = 0; for (const b of a) s = (s * 31 + b) | 0; return s",
        "a[5] = 300; a[6] = -1; a['7'] = 9; a[9999] = 1; return [...a.subarray(3, 10), a[9999]]",
        "'use strict'; a[5] = 7; return a[5]",
        "return [5 in a, 4096 in a, a.hasOwnProperty(3), Object.keys(a).length, Object.getOwnPropertyDescriptor(a, 3)]",
        "Object.defineProperty(a, 3, { value: 8 }); return [a[3], Reflect.set(a, 4, 9), a[4], delete a[9999]]",
        "'use strict'; delete a[3]",
        "let n = 0; for (const k in a.subarray(0, 20)) n += +k; return n",
        "return [a.at(0), a.at(-1), a.at(5000)]",
        "return [...a.slice(10, 20), ...a.subarray(100, 200).slice(-5), a.slice(5, 5).length]",
        "const s = a.subarray(100, 200); s[0] = 77; return [s.length, s.byteOffset, a[100], s.subarray(5).byteOffset, s.buffer === a.buffer]",
        "return [a.indexOf(200), a.lastIndexOf(200), a.includes(3), a.indexOf(999), a.indexOf('3'), a.includes(NaN), a.indexOf(3, 500), a.lastIndexOf(3, -9), a.includes(3n), a.includes(undefined)]",
        "a.fill(4, 10, 2000); return [a[9], a[10], a[1999], a[2000], a.fill(9).every((x) => x === 9)]",
        "return [a.subarray(0, 9).join('-'), String(a.subarray(0, 4)), a.subarray(0, 3).toLocaleString()]",
        "return [a.find((x) => x > 250), a.findLastIndex((x) => x === 3), a.reduce((x, y) => x + y), a.some((x) => x === 1), a.map((x) => x + 1).length, a.filter((x) => x > 250).length]",
        "const o = new Uint8Array(5000); o.set(a, 900); return [o[899], o[900], o[4995], o[4996]]",
        "const o = new Uint16Array(4096); o.set(a); return [o[3], o[4095]]",
        "a.set([1, 2, 3], 7); a.set(new Uint8Array([4, 5]), 4094); a.set(new Uint16Array([6]), 0); return [a[0], a[7], a[9], a[4094], a[4095]]",
        "a.set(a.subarray(0, 9).slice(), 100); return [...a.subarray(98, 111)]",
        "a.set([1], 4096)",
        "const c = new Uint8Array(a); c[0] = 9; return [c.length, c[4000], a[0], new Uint8Array(a.subarray(5, 9)).length, new Float32Array(a)[9]]",
        "return [...a.subarray(0, 9).with(2, 5), ...a.subarray(0, 9).toReversed(), ...a.subarray(0, 9).toSorted()]",
        "const v = new DataView(a.buffer, 3); v.setFloat64(8, 1.5); v.setInt16(1, -2, true); v.setBigInt64(20, 5n); return [v.byteLength, v.getUint32(0), v.getUint32(0, true), v.getFloat64(8), v.getInt16(1, true), v.getInt8(4), String(v.getBigUint64(20)), a[4]]",
        "return new DataView(a.buffer).getInt32(4093)",
        "const out = []; for (const T of [Int8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array, Float16Array]) { const t = new T(a.buffer, 16, 8); const n = T.name.startsWith('Big') ? 300n : 300.7; const was = String(t[2]); t[2] = n; t.fill(n, 5, 6); out.push(T.name, was, String(t[2]), String(t[5]), String(t[0]), t.length, t.indexOf(t[5])); } return out",
        "return [...new Uint8Array(a.buffer.slice(5, 12)), a.buffer.slice(9999).byteLength, a.buffer.byteLength]",
        "return [ArrayBuffer.isView(a), a instanceof Uint8Array, Object.prototype.toString.call(a)]",
        "return [Array.from(a).length, [...a].length, Array.prototype.slice.call(a, 1, 4), Math.max.apply(null, a.subarray(0, 50))]",
        "const [x, y] = a; return [x, y, Reflect.ownKeys(a.subarray(0, 3))]",
        "return new a.constructor(a.buffer, 5000)",
        "const b = a.subarray(8, 16); return [b.entries().next().value, [...b.keys()], [...b.values()]]",
        "return Object.isFrozen(a) || Object.isSealed(a)",
        "return Array.prototype.concat.call([], a.subarray(0, 2)).length",
    ] {
        assert_eq!(eval(code, true, false), eval(code, false, false), "{code}");
    }
}

#[test]
fn what_needs_memory_throws() {
    for code in [
        "a.sort()",
        "a.reverse()",
        "a.copyWithin(0, 5)",
        "a.buffer.transfer()",
        "a.toBase64()",
        "a.setFromHex('00')",
        "Atomics.load(a, 0)",
    ] {
        let out = eval(code, true, false);
        assert!(out.contains("not in memory"), "{code}: {out}");
    }
}

#[test]
fn a_failed_read_throws_wherever_the_bytes_are_used() {
    for code in [
        "return a[0]",
        "a['0']",
        "for (const b of a) return b",
        "a.at(-1)",
        "a.slice(0, 2)",
        "new Uint8Array(a)",
        "new Uint8Array(4096).set(a)",
        "a.indexOf(3)",
        "a.includes(3)",
        "a.join()",
        "a.with(0, 1)",
        "a.toSorted()",
        "a.map((x) => x)",
        "[...a]",
        "a.buffer.slice(0, 1)",
        "new DataView(a.buffer).getInt8(0)",
        "Object.getOwnPropertyDescriptor(a, 0)",
        "new Uint16Array(a)",
    ] {
        assert_eq!(eval(code, true, true), "threw the file changed", "{code}");
    }
}
