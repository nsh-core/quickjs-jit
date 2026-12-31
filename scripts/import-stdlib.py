#!/usr/bin/env python3
"""Vendor the LLRT modules quickjs-jit hosts use into the `quickjs-jit-stdlib` crate.

Usage: python3 scripts/import-stdlib.py /path/to/llrt

The checkout must be at REVISION with clean `libs/` and `modules/`; the script never
downloads code. The package has one Cargo feature per module in PUBLIC (`buffer`,
`crypto`, `path`, `url`, `zlib`, plus `zlib-zstd`), each with LLRT's pure-Rust
backends. Only the LLRT crates those features reach are vendored (the modules and the
libraries they depend on), each as one module of the package (`llrt_url` ->
`quickjs_jit_stdlib::url`). LLRT's per-crate features are resolved here: a vendored
crate's code is compiled when a public feature that needs it is enabled, and its
backend `cfg`s are those of the public features, so the package's features stay the
public ones. External dependencies are declared once, optional, without default
features; each public feature enables what its LLRT crates asked for.
"""
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

if sys.version_info < (3, 11):
    raise SystemExit("Python 3.11 or newer is required")
import tomllib

REVISION = "d9fd873e793c6551c5d92b2e31480f3279e3cd8d"
VERSION = "0.15.5"
# `llrt_build` is replaced by this package's `[lints]` (it only declares `rust_nightly`).
SKIP = {"llrt_build"}
# The test helpers are compiled into the package's own unit tests only, when a
# vendored crate's tests use them.
TEST_HELPERS = {"llrt_test", "llrt_test_tls"}
# Default backends where LLRT's default is a C library and a Rust one exists.
DEFAULTS = {
    "llrt_compression": ["brotli-rust", "flate2-rust"],
    "llrt_zlib": ["compression-rust"],
}
# The package's features: the modules hosts use, and zstd (the C library) for zlib.
PUBLIC = ["buffer", "crypto", "path", "url", "zlib", "zlib-zstd"]
# Facade defaults: what the old facade re-exported.
PACKAGE_DEFAULT = ["buffer", "crypto", "path", "url", "zlib"]

root = Path(sys.argv[1]).resolve()
head = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()
if head != REVISION:
    raise SystemExit("LLRT checkout must be at " + REVISION)
subprocess.run(["git", "-C", str(root), "diff", "--exit-code", "HEAD", "--", "libs", "modules"],
               check=True, stdout=subprocess.DEVNULL)
dest = Path(__file__).resolve().parents[1] / "stdlib"

crates = {}
for p in sorted(root.glob("*/*/Cargo.toml")):
    if p.parent.parent.name not in ("libs", "modules"):
        continue
    data = tomllib.loads(p.read_text())
    name = data["package"]["name"]
    if name not in SKIP:
        crates[name] = (p.parent, data)


def short(name):
    return {"llrt_test": "test_support", "llrt_test_tls": "test_tls_support"}.get(
        name, name.removeprefix("llrt_"))


# --- Local patches, applied to the parsed manifests and the sources ---------------
# zstd has no Rust implementation (LLRT's `zstd-rust` is the C library too): keep it
# behind zlib's own `zstd` feature so the default build is C-free.
zlib = crates["llrt_zlib"][1]["features"]
zlib["compression-rust"] = [f for f in zlib["compression-rust"] if "zstd" not in f]
zlib["compression-c"].append("zstd")
zlib["zstd"] = ["llrt_compression/zstd-rust"]
# rsa 0.10.0-rc.19 is affected by RUSTSEC-2023-0071 (Marvin attack): use 0.10.0 as
# LLRT does since awslabs/llrt#1899 (`sha2` is always on there, PKCS#1 v1.5 is a feature).
rsa = crates["llrt_crypto"][1]["dependencies"]["rsa"]
rsa["version"] = "0.10.0"
rsa["features"] = ["std", "encoding", "pkcs1v15"]

SOURCE_PATCHES = {
    # (file, old, new): every `old` must occur exactly once.
    # rsa 0.10.0 deprecates the `Rsa*Key` aliases.
    "modules/llrt_crypto/src/provider/rust/mod.rs": [
        ("Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,",
         "Pkcs1v15Sign, PrivateKey as RsaPrivateKey, PublicKey as RsaPublicKey,"),
    ],
    "modules/llrt_zlib/src/lib.rs": [
        ("mod zstd;", '#[cfg(feature = "zstd")]\nmod zstd;'),
        ("use self::zstd::", '#[cfg(feature = "zstd")]\nuse self::zstd::'),
        ('        declare.declare("zstdCompress")?;\n        declare.declare("zstdCompressSync")?;\n\n'
         '        declare.declare("zstdDecompress")?;\n        declare.declare("zstdDecompressSync")?;\n',
         '        #[cfg(feature = "zstd")]\n        {\n'
         '            declare.declare("zstdCompress")?;\n            declare.declare("zstdCompressSync")?;\n'
         '            declare.declare("zstdDecompress")?;\n            declare.declare("zstdDecompressSync")?;\n'
         '        }\n'),
        ('            default.set("zstdCompress", Func::from(zstd_comp))?;\n'
         '            default.set("zstdCompressSync", Func::from(zstd_comp_sync))?;\n\n'
         '            default.set("zstdDecompress", Func::from(zstd_decomp))?;\n'
         '            default.set("zstdDecompressSync", Func::from(zstd_decomp_sync))?;\n',
         '            #[cfg(feature = "zstd")]\n            {\n'
         '                default.set("zstdCompress", Func::from(zstd_comp))?;\n'
         '                default.set("zstdCompressSync", Func::from(zstd_comp_sync))?;\n'
         '                default.set("zstdDecompress", Func::from(zstd_decomp))?;\n'
         '                default.set("zstdDecompressSync", Func::from(zstd_decomp_sync))?;\n'
         '            }\n'),
    ],
    # Buffer storage counts against the runtime's memory limit: QuickJS allocates it
    # (JS_NewArrayBufferCopy) instead of Rust's global allocator, and Buffer.alloc*
    # fill it in place instead of building a Rust Vec of the full size first.
    "modules/llrt_buffer/src/buffer.rs": [
        ("use std::{mem::MaybeUninit, slice};", "use std::{ptr, slice};"),
        ("impl<'js> IntoJs<'js> for Buffer {\n    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {\n"
         "        let array_buffer = ArrayBuffer::new(ctx.clone(), self.0)?;\n",
         "/// A new `ArrayBuffer` of `length` bytes that QuickJS allocates, so it counts against\n"
         "/// the runtime's memory limit (an out-of-memory exception past it), zeroed and then\n"
         "/// filled by `fill`.\n"
         "pub fn new_array_buffer<'js>(\n    ctx: &Ctx<'js>,\n    length: usize,\n"
         "    fill: impl FnOnce(&mut [u8]),\n) -> Result<ArrayBuffer<'js>> {\n"
         "    // SAFETY: a null source makes QuickJS allocate `length` zeroed bytes itself.\n"
         "    let value = unsafe {\n"
         "        let raw = rquickjs::qjs::JS_NewArrayBufferCopy(ctx.as_raw().as_ptr(), ptr::null(), length as _);\n"
         "        if rquickjs::qjs::JS_IsException(raw) {\n            return Err(rquickjs::Error::Exception);\n        }\n"
         "        Value::from_raw(ctx.clone(), raw)\n    };\n"
         "    let array_buffer = ArrayBuffer::from_value(value).or_throw(ctx)?;\n"
         "    if length > 0 {\n"
         "        let mut raw = array_buffer.as_raw().or_throw_msg(ctx, ERROR_MSG_ARRAY_BUFFER_DETACHED)?;\n"
         "        // SAFETY: the buffer is new, so nothing else can observe it while `fill` runs.\n"
         "        fill(unsafe { raw.as_mut() });\n    }\n"
         "    Ok(array_buffer)\n}\n\n"
         "impl<'js> IntoJs<'js> for Buffer {\n    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {\n"
         "        let array_buffer = new_array_buffer(ctx, self.0.len(), |bytes| bytes.copy_from_slice(&self.0))?;\n"),
        ("        if let Some(value) = value.as_int() {\n            let bytes = vec![value as u8; length];\n"
         "            return Buffer(bytes).into_js(&ctx);\n        }\n",
         "        if let Some(value) = value.as_int() {\n"
         "            let array_buffer = new_array_buffer(&ctx, length, |bytes| bytes.fill(value as u8))?;\n"
         "            return Buffer::from_array_buffer(&ctx, array_buffer);\n        }\n"),
        # `Buffer.from`: a getter of "meta" may detach the buffer, so it runs before the
        # bytes are borrowed.
        ("            let bytes = ab_bytes.as_bytes(&ctx)?;\n"
         "            let (start, end) = get_start_end_indexes(bytes.len(), length.0, offset);\n\n"
         "            //buffers from buffer should be copied\n            if obj\n"
         "                .get::<_, Option<String>>(PredefinedAtom::Meta)?\n"
         "                .as_deref()\n                == Some(stringify!(Buffer))\n"
         "                || encoding.is_some()\n            {\n",
         "            // Before the bytes are borrowed: a getter may detach the buffer.\n"
         "            let is_buffer = obj\n"
         "                .get::<_, Option<String>>(PredefinedAtom::Meta)?\n"
         "                .as_deref()\n                == Some(stringify!(Buffer));\n"
         "            let bytes = ab_bytes.as_bytes(&ctx)?;\n"
         "            let (start, end) = get_start_end_indexes(bytes.len(), length.0, offset);\n\n"
         "            //buffers from buffer should be copied\n"
         "            if is_buffer || encoding.is_some() {\n"),
        # `buffer.copy`: so may a getter of the target's "length" or "byteOffset".
        ("    let source_bytes = source_bytes.as_bytes(&ctx)?;\n",
         "    // Before the bytes are borrowed: a getter may detach the buffer.\n"
         "    let target = target.get_array_buffer()?;\n"
         "    let source_bytes = source_bytes.as_bytes(&ctx)?;\n"),
        ("    if let Some((array_buffer, target_byte_length, target_byte_offset)) =\n"
         "        target.get_array_buffer()?\n    {\n        let target_bytes =\n"
         "            resolve_view_bytes(&ctx, array_buffer, target_byte_length, target_byte_offset)?;\n\n"
         "        if target_start",
         "    if let Some((array_buffer, target_byte_length, target_byte_offset)) = target {\n"
         "        let target_bytes =\n"
         "            resolve_view_bytes(&ctx, array_buffer, target_byte_length, target_byte_offset)?;\n\n"
         "        if target_start"),
        # Writes find the bytes without the lookups for strings, arrays and each view, which
        # a write that throws would pay for as well.
        ("fn write<'js>(\n",
         "/// The bytes of a typed array or an `ArrayBuffer`, or `None` for any other object. It asks QuickJS\n"
         "/// for the kind of object first, as looking for the bytes of another kind throws. No JS may run\n"
         "/// while the bytes are borrowed.\n"
         "fn writable_bytes<'js>(ctx: &Ctx<'js>, object: &Object<'js>) -> Option<Result<&'js mut [u8]>> {\n"
         "    let value = object.as_raw();\n"
         "    // SAFETY: both read the class of the value only.\n"
         "    let raw = if unsafe { rquickjs::qjs::JS_GetTypedArrayType(value) } >= 0 {\n"
         "        // SAFETY: it is a typed array, and `as_raw` gives the bytes of one of any type.\n"
         "        unsafe { object.ref_typed_array::<u8>() }.as_raw()\n"
         "    } else if unsafe { rquickjs::qjs::JS_IsArrayBuffer(value) } {\n"
         "        // SAFETY: it is an `ArrayBuffer`.\n"
         "        unsafe { object.ref_array_buffer() }.as_raw()\n"
         "    } else {\n"
         "        return None;\n"
         "    };\n"
         "    Some(match raw {\n"
         "        // SAFETY: QuickJS gave the range, which is that of the array.\n"
         "        Some(mut bytes) => Ok(unsafe { bytes.as_mut() }),\n"
         "        // QuickJS has thrown: the buffer is detached, or no longer reaches the array.\n"
         "        None if ctx.has_exception() => Err(rquickjs::Error::Exception),\n"
         "        None => Err(Exception::throw_type(ctx, ERROR_MSG_ARRAY_BUFFER_DETACHED)),\n"
         "    })\n"
         "}\n"
         "\n"
         "fn write<'js>(\n"),
        # A buffer's length is its bytes: `Object::len` lists the object's own properties,
        # one per byte plus those a script added.
        ("    let source_end = args_iter.next().unwrap_or_else(|| this.0.len());\n",
         "    let source_end = args_iter.next();\n"),
        ("    let source_end = source_end.min(source_bytes.len());\n",
         "    let source_end = source_end.map_or(source_bytes.len(), |end| end.min(source_bytes.len()));\n"),
        ("    let (offset, length, encoding) = get_write_parameters(&ctx, &args, this.0.len())?;\n"
         "\n"
         "    let target = ObjectBytes::from(&ctx, this.0.as_inner())?;\n"
         "\n"
         "    let mut writable_length = 0;\n"
         "\n"
         "    if let Some((array_buffer, target_byte_length, target_byte_offset)) =\n"
         "        target.get_array_buffer()?\n"
         "    {\n"
         "        let target_bytes =\n"
         "            resolve_view_bytes(&ctx, array_buffer, target_byte_length, target_byte_offset)?;\n"
         "\n"
         "        let encoder = Encoder::from_str(&encoding).or_throw(&ctx)?;\n"
         "\n"
         "        if encoder.as_label() == \"utf-8\" {\n"
         "            let (source_slice, valid_length) = safe_byte_slice(&string, length.min(string.len()));\n"
         "            writable_length = valid_length;\n"
         "            target_bytes[offset..offset + writable_length].copy_from_slice(source_slice);\n"
         "        } else {\n"
         "            let decode_bytes = encoder.decode_from_string(string).or_throw(&ctx)?;\n"
         "            writable_length = length.min(decode_bytes.len());\n"
         "            target_bytes[offset..offset + writable_length]\n"
         "                .copy_from_slice(&decode_bytes[..writable_length]);\n"
         "        };\n"
         "    }\n"
         "\n"
         "    Ok(writable_length)\n"
         "}\n",
         "    let Some(target_bytes) = writable_bytes(&ctx, &this.0) else {\n"
         "        // Nothing is written to another object, or it throws.\n"
         "        get_write_parameters(&ctx, &args, this.0.len())?;\n"
         "        ObjectBytes::from(&ctx, this.0.as_inner())?;\n"
         "        return Ok(0);\n"
         "    };\n"
         "    let target_bytes = target_bytes?;\n"
         "\n"
         "    let (offset, length, encoding) = get_write_parameters(&ctx, &args, target_bytes.len())?;\n"
         "    let encoder = Encoder::from_str(&encoding).or_throw(&ctx)?;\n"
         "\n"
         "    let decode_bytes;\n"
         "    let source = if encoder.as_label() == \"utf-8\" {\n"
         "        safe_byte_slice(&string, length.min(string.len())).0\n"
         "    } else {\n"
         "        decode_bytes = encoder.decode_from_string(string).or_throw(&ctx)?;\n"
         "        &decode_bytes[..length.min(decode_bytes.len())]\n"
         "    };\n"
         "    target_bytes[offset..offset + source.len()].copy_from_slice(source);\n"
         "\n"
         "    Ok(source.len())\n"
         "}\n"),
        ("    if offset >= this.0.len() || offset + byte_count > this.0.len() {\n"
         "        return Err(Exception::throw_range(\n            ctx,\n"
         "            \"The specified offset is out of range\",\n        ));\n    }\n\n"
         "    let target = ObjectBytes::from(ctx, this.0.as_inner())?;\n    let mut writable_length = 0;\n\n"
         "    if let Some((array_buffer, target_byte_length, target_byte_offset)) =\n"
         "        target.get_array_buffer()?\n    {\n        let target_bytes =\n"
         "            resolve_view_bytes(ctx, array_buffer, target_byte_length, target_byte_offset)?;\n\n"
         "        writable_length = offset + bytes.len();\n"
         "        target_bytes[offset..writable_length].copy_from_slice(&bytes);\n    }\n\n"
         "    Ok(writable_length)\n",
         "    let Some(target_bytes) = writable_bytes(ctx, &this.0) else {\n"
         "        // Nothing is written to another object, or it throws.\n"
         "        if offset.saturating_add(byte_count) > this.0.len() {\n"
         "            return Err(Exception::throw_range(\n"
         "                ctx,\n"
         "                \"The specified offset is out of range\",\n"
         "            ));\n"
         "        }\n"
         "        ObjectBytes::from(ctx, this.0.as_inner())?;\n"
         "        return Ok(0);\n"
         "    };\n"
         "    let target_bytes = target_bytes?;\n\n"
         "    let end = offset.saturating_add(byte_count);\n"
         "    let Some(target_bytes) = target_bytes.get_mut(offset..end) else {\n"
         "        return Err(Exception::throw_range(\n            ctx,\n"
         "            \"The specified offset is out of range\",\n        ));\n    };\n"
         "    target_bytes.copy_from_slice(&bytes);\n\n    Ok(end)\n"),
        # `buffer.copy`: the target may be the same buffer.
        ("            target_bytes[target_start..target_start + copyable_length]\n"
         "                .copy_from_slice(&source_bytes[source_start..source_start + copyable_length]);\n",
         "            // SAFETY: both ranges are in bounds and no JS runs here. They may overlap, as the\n"
         "            // target may view the same buffer.\n"
         "            unsafe {\n                ptr::copy(\n"
         "                    source_bytes.as_ptr().add(source_start),\n"
         "                    target_bytes.as_mut_ptr().add(target_start),\n"
         "                    copyable_length,\n                );\n            }\n"),
        # `Buffer.writeFloat*` and `writeDouble*`: QuickJS keeps whole numbers as integers.
        ("            let Some(float_val) = value.as_float() else {\n",
         "            let Some(float_val) = value.as_number() else {\n", 2),
        # `Buffer.read*`: the offset plus the width may wrap.
        ("    let end = start + (kind.bits() / 8) as usize;\n    if end > target_bytes.len() {\n"
         "        return Err(Exception::throw_range(\n            ctx,\n"
         "            \"The value of \\\"offset\\\" is out of range\",\n        ));\n    }\n\n"
         "    let bytes = &target_bytes[start..end];\n",
         "    let Some(bytes) = start\n        .checked_add((kind.bits() / 8) as usize)\n"
         "        .and_then(|end| target_bytes.get(start..end))\n    else {\n"
         "        return Err(Exception::throw_range(\n            ctx,\n"
         "            \"The value of \\\"offset\\\" is out of range\",\n        ));\n    };\n"),
        ("    Buffer(vec![0; length]).into_js(&ctx)\n}\n",
         "    Buffer::from_array_buffer(&ctx, new_array_buffer(&ctx, length, |_| {})?)\n}\n"),
        ("    let mut bytes = vec![0; length];\n    let byte_ref_length = byte_ref.len();\n"
         "    for i in 0..length {\n        bytes[i] = byte_ref[i % byte_ref_length];\n    }\n"
         "    Buffer(bytes).into_js(ctx)\n",
         "    let byte_ref_length = byte_ref.len();\n"
         "    let array_buffer = new_array_buffer(ctx, length, |bytes| {\n"
         "        for (i, byte) in bytes.iter_mut().enumerate() {\n"
         "            *byte = byte_ref[i % byte_ref_length];\n        }\n    })?;\n"
         "    Buffer::from_array_buffer(ctx, array_buffer)\n"),
        # QuickJS zeroes what it allocates: allocUnsafe is alloc without the fill.
        ("    let mut bytes: Vec<MaybeUninit<u8>> = Vec::with_capacity(size);\n    unsafe {\n"
         "        bytes.set_len(size);\n    }\n\n    Buffer(maybeuninit_to_u8(bytes)).into_js(&ctx)\n",
         "    Buffer::from_array_buffer(&ctx, new_array_buffer(&ctx, size, |_| {})?)\n"),
        ("fn maybeuninit_to_u8(vec: Vec<MaybeUninit<u8>>) -> Vec<u8> {", "#[cfg(any())]\nfn maybeuninit_to_u8(vec: Vec<std::mem::MaybeUninit<u8>>) -> Vec<u8> {"),
        ("    let layout = std::alloc::Layout::array::<u8>(size).or_throw(&ctx)?;\n\n    let bytes = unsafe {\n"
         "        let ptr = std::alloc::alloc(layout);\n        if ptr.is_null() {\n"
         "            return Err(Exception::throw_internal(&ctx, \"Memory allocation failed\"));\n        }\n"
         "        Vec::from_raw_parts(ptr, size, size)\n    };\n    Buffer(bytes).into_js(&ctx)\n",
         "    Buffer::from_array_buffer(&ctx, new_array_buffer(&ctx, size, |_| {})?)\n"),
    ],
    # The compressors borrow the input's bytes after they read the options: a getter of
    # the options may detach the input.
    **{f"modules/llrt_zlib/src/{name}.rs": [
        ("    let src = bytes.as_bytes(&ctx)?;\n" + after, ""),
        ("    let limit = max_output_length(&options)?;\n",
         "    let limit = max_output_length(&options)?;\n"
         "    // After the options: a getter of theirs may detach the input.\n"
         "    let src = bytes.as_bytes(&ctx)?;\n"),
    ] for name, after in (("brotli", ""), ("zlib", "\n"), ("zstd", "\n"))},
    "modules/llrt_crypto/src/subtle/key_algorithm.rs": [
        # Importing a key made for another algorithm or hash is a DataError (LLRT throws a
        # TypeMismatchError).
        ("use super::{algorithm_mismatch_error, util::DataError};\n", "use super::util::DataError;\n"),
        ("pub fn hash_mismatch_error<T>(ctx: &Ctx<'_>, hash: &HashAlgorithm) -> Result<T> {\n"
         "    Err(DOMException::type_mismatch_error(\n",
         "fn algorithm_mismatch_error<T>(ctx: &Ctx<'_>, expected_algorithm: &str) -> Result<T> {\n"
         "    Err(DOMException::data_error(\n        ctx,\n"
         "        [\"Key algorithm must be \", expected_algorithm].concat(),\n    ))\n}\n\n"
         "#[cfg(feature = \"_subtle-full\")]\n"
         "pub fn hash_mismatch_error<T>(ctx: &Ctx<'_>, hash: &HashAlgorithm) -> Result<T> {\n"
         "    Err(DOMException::data_error(\n"),
        # A symmetric JWK's `alg` is optional, and one that is there has to be the key's own (LLRT
        # requires it, and takes any that ends like the algorithm's name). An AES key of another
        # length is a DataError.
        ("    _hash: Option<&HashAlgorithm>,\n"
         ") -> Result<usize> {\n"
         "    *kind = KeyKind::Secret;\n"
         "\n"
         "    match format {\n"
         "        #[cfg(feature = \"_subtle-full\")]\n"
         "        KeyFormatData::Jwk(object) => {\n"
         "            validate_jwk_kty(ctx, &object, \"oct\")?;\n"
         "\n"
         "            let k: String = get_jwk_required_string(ctx, &object, \"k\")?;\n"
         "            let alg: String = get_jwk_required_string(ctx, &object, \"alg\")?;\n"
         "\n"
         "            let prefix = &alg[..1];\n"
         "\n"
         "            match (prefix, _hash) {\n"
         "                //HMAC - HS256, HS512 etc\n"
         "                (\"H\", Some(hash)) => {\n"
         "                    if &alg[2..] != hash.as_numeric_str() {\n"
         "                        return hash_mismatch_error(ctx, hash);\n"
         "                    }\n"
         "                },\n"
         "                //AES - A256KW, A256GCM, A256CRT, A512CBC etc\n"
         "                (\"A\", None) => {\n"
         "                    //extract AES-{suffix}\n"
         "                    let aes_variant = &alg[4..];\n"
         "\n"
         "                    if !algorithm_name.ends_with(aes_variant) {\n"
         "                        return algorithm_mismatch_error(ctx, algorithm_name);\n"
         "                    }\n"
         "                },\n"
         "                _ => return algorithm_mismatch_error(ctx, algorithm_name),\n"
         "            }\n"
         "\n"
         "            *data = bytes_from_b64_url_safe(k.as_bytes()).or_throw(ctx)?;\n"
         "            Ok(data.len() * 8)\n"
         "        },\n"
         "        KeyFormatData::Raw(object_bytes) | KeyFormatData::RawSecret(object_bytes) => {\n"
         "            let bytes = object_bytes.into_bytes(ctx)?;\n"
         "\n"
         "            *data = bytes;\n"
         "            Ok(data.len() * 8)\n"
         "        },\n"
         "        format => key_format_not_supported_error(ctx, algorithm_name, format.as_str()),\n"
         "    }\n"
         "}\n"
         "\n",
         "    hash: Option<&HashAlgorithm>,\n"
         ") -> Result<usize> {\n"
         "    *kind = KeyKind::Secret;\n"
         "\n"
         "    let (bytes, alg): (_, Option<String>) = match format {\n"
         "        #[cfg(feature = \"_subtle-full\")]\n"
         "        KeyFormatData::Jwk(object) => {\n"
         "            validate_jwk_kty(ctx, &object, \"oct\")?;\n"
         "            let k = get_jwk_required_string(ctx, &object, \"k\")?;\n"
         "            let alg = get_jwk_optional_string(ctx, &object, \"alg\")?;\n"
         "            if let (Some(alg), Some(hash)) = (&alg, hash) {\n"
         "                validate_symmetric_alg(ctx, alg, \"HS\", hash.as_numeric_str())?;\n"
         "            }\n"
         "            (\n"
         "                bytes_from_b64_url_safe(k.as_bytes()).or_throw_data_error(ctx)?,\n"
         "                alg,\n"
         "            )\n"
         "        },\n"
         "        KeyFormatData::Raw(object_bytes) | KeyFormatData::RawSecret(object_bytes) => {\n"
         "            (object_bytes.into_bytes(ctx)?, None)\n"
         "        },\n"
         "        format => return key_format_not_supported_error(ctx, algorithm_name, format.as_str()),\n"
         "    };\n"
         "    let length = bytes.len() * 8;\n"
         "\n"
         "    // Without a hash the algorithm is an AES one, whose `alg` has the key's length.\n"
         "    if hash.is_none() {\n"
         "        let prefix = match length {\n"
         "            128 => \"A128\",\n"
         "            192 => \"A192\",\n"
         "            256 => \"A256\",\n"
         "            _ => {\n"
         "                return Err(DOMException::data_error(\n"
         "                    ctx,\n"
         "                    format!(\"AES keys must be 128, 192 or 256 bits, not {length}\"),\n"
         "                ))\n"
         "            }\n"
         "        };\n"
         "        if let Some(alg) = alg {\n"
         "            validate_symmetric_alg(ctx, &alg, prefix, &algorithm_name[\"AES-\".len()..])?;\n"
         "        }\n"
         "    }\n"
         "\n"
         "    *data = bytes;\n"
         "    Ok(length)\n"
         "}\n"
         "\n"
         "/// A JWK's `alg` has to be the key's own.\n"
         "fn validate_symmetric_alg(ctx: &Ctx<'_>, alg: &str, prefix: &str, suffix: &str) -> Result<()> {\n"
         "    if alg.strip_prefix(prefix) == Some(suffix) {\n"
         "        return Ok(());\n"
         "    }\n"
         "    Err(DOMException::data_error(\n"
         "        ctx,\n"
         "        [\"JWK 'alg' parameter must be '\", prefix, suffix, \"'\"].concat(),\n"
         "    ))\n"
         "}\n"
         "\n"),
        # RSA-OAEP with SHA-1 is "RSA-OAEP" in a JWK. LLRT exported "RSA-OAEP-1", still accepted.
        ("                    \"RSA-OAEP\" => alg.strip_prefix(\"RSA-OAEP-\"),\n",
         "                    \"RSA-OAEP\" if alg == \"RSA-OAEP\" => Some(\"1\"),\n"
         "                    \"RSA-OAEP\" => alg.strip_prefix(\"RSA-OAEP-\"),\n"),
        # The error of a missing JWK field names it, and the error of a field's getter stays.
        ("fn get_jwk_required_string<'js>(\n",
         "fn get_jwk_optional_string<'js>(\n    ctx: &Ctx<'js>,\n    object: &Object<'js>,\n    name: &str,\n"
         ") -> Result<Option<String>> {\n"
         "    object.get_optional(name).map_err(|error| {\n"
         "        if error.is_exception() {\n            return error;\n        }\n"
         "        DOMException::data_error(ctx, [\"JWK '\", name, \"' parameter must be a string\"].concat())\n"
         "    })\n}\n\n"
         "#[cfg(feature = \"_subtle-full\")]\nfn get_jwk_required_string<'js>(\n"),
        ("    object\n        .get_required(name, \"keyData\")\n        .or_throw_data_error(ctx)\n",
         "    get_jwk_optional_string(ctx, object, name)?.ok_or_else(|| {\n"
         "        DOMException::data_error(ctx, [\"JWK '\", name, \"' parameter is required\"].concat())\n"
         "    })\n"),
        # Bytes that are not a key are a DataError, as they are for the other algorithms.
        ("PrivateKeyInfoRef::from_der(object_bytes.as_bytes(ctx)?).or_throw(ctx)?;",
         "PrivateKeyInfoRef::from_der(object_bytes.as_bytes(ctx)?).or_throw_data_error(ctx)?;"),
        ("            let pk_info = spki::SubjectPublicKeyInfoRef::try_from(object_bytes.as_bytes(ctx)?)\n"
         "                .or_throw(ctx)?;\n",
         "            let pk_info = spki::SubjectPublicKeyInfoRef::try_from(object_bytes.as_bytes(ctx)?)\n"
         "                .or_throw_data_error(ctx)?;\n"),
        ("OctetString::from_der(pkcs8.private_key.as_bytes())\n                    .or_throw(ctx)?\n",
         "OctetString::from_der(pkcs8.private_key.as_bytes())\n                    .or_throw_data_error(ctx)?\n"),
    ],
    "modules/llrt_crypto/src/subtle/export_key.rs": [
        ("            obj.set(\"alg\", [alg_prefix, alg_suffix].concat())?;\n",
         "            let alg = [alg_prefix, alg_suffix].concat();\n"
         "            // RSA-OAEP with SHA-1 has no suffix.\n"
         "            obj.set(\"alg\", alg.strip_suffix(\"-1\").unwrap_or(&alg))?;\n"),
    ],
    # PBKDF2 runs synchronously on the JS thread, where the VM's interrupt budget
    # cannot stop it: cap its work (iterations x output hash blocks) at 10,000,000,
    # about 16 times OWASP's 600,000 SHA-256 iterations for one block.
    "modules/llrt_crypto/src/subtle/derive_bits.rs": [
        ("            let out_length = (length / 8).try_into().or_throw(ctx)?;\n"
         "            CRYPTO_PROVIDER\n                .pbkdf2_derive_key(",
         "            let out_length: usize = (length / 8).try_into().or_throw(ctx)?;\n"
         "            let blocks = out_length.div_ceil(hash.digest_len().max(1)) as u64;\n"
         "            if u64::from(*iterations).saturating_mul(blocks) > PBKDF2_MAX_WORK {\n"
         "                return Err(DOMException::operation_error(\n"
         "                    ctx,\n"
         "                    \"PBKDF2 iterations times output blocks exceeds 10000000\",\n"
         "                ));\n            }\n"
         "            CRYPTO_PROVIDER\n                .pbkdf2_derive_key("),
        ("fn truncate_derived_bits(",
         "/// The most PBKDF2 work (iterations times output hash blocks) one call may do.\n"
         "pub const PBKDF2_MAX_WORK: u64 = 10_000_000;\n\nfn truncate_derived_bits("),
    ],
    # A host without LLRT's DOMException (one with its own, or none) gets its own, or an
    # Error with the same name; and a failed creation throws its error instead of a panic
    # across the JS boundary.
    "modules/llrt_exceptions/src/lib.rs": [
        ("        let primordials = ExceptionPrimordials::get(ctx)?;\n        let ctor = match name {\n",
         "        let Some(primordials) = ctx.userdata::<ExceptionPrimordials>() else {\n"
         "            return Self::create_for_host(ctx, name.as_str(), message.into());\n        };\n"
         "        let ctor = match name {\n"),
        ("    fn throw_value(ctx: &Ctx<'js>, value: Value<'js>) -> Error {\n",
         "    /// The error where the host has not called `init`: its own `DOMException`, or else an\n"
         "    /// `Error` of that name.\n"
         "    fn create_for_host(ctx: &Ctx<'js>, name: &str, message: String) -> Result<Value<'js>> {\n"
         "        // The error may replace one pending, which must not be while the host's JS runs.\n"
         "        ctx.catch();\n"
         "        // Read here and not in advance: a host may define its globals later, or lazily.\n"
         "        let global: Value = ctx.globals().get(Self::NAME)?;\n"
         "        if let Some(constructor) = global.as_constructor() {\n"
         "            return constructor.construct((message, name));\n        }\n"
         "        BasePrimordials::init(ctx)?;\n"
         "        let error: Object = BasePrimordials::get(ctx)?\n"
         "            .constructor_error\n            .construct((message,))?;\n"
         "        error.prop(PredefinedAtom::Name, Property::from(name).writable().configurable())?;\n"
         "        Ok(error.into_value())\n    }\n\n"
         "    fn throw_value(ctx: &Ctx<'js>, value: Value<'js>) -> Error {\n"),
        ('        let value = Self::create(ctx, name, message).expect("failed to create DOMException");\n'
         '        Self::throw_value(ctx, value)\n',
         '        match Self::create(ctx, name, message) {\n'
         '            Ok(value) => Self::throw_value(ctx, value),\n'
         '            Err(error) => error,\n        }\n'),
    ],
    # One crate's tests see every dev-dependency: serde_json's `PartialEq<Value> for usize`
    # makes `vec![]` ambiguous.
    "libs/llrt_utils/src/reuse_list.rs": [
        ("assert_eq!(list.slots, vec![]);", "assert_eq!(list.slots, Vec::<usize>::new());", 5),
    ],
    # The signal helpers define OS implementations for Unix and Windows only.
    "libs/llrt_utils/src/signals.rs": [
        ("pub fn kill(ctx: &Ctx<'_>",
         "// Other targets (WebAssembly) cannot send operating-system signals.\n"
         "#[cfg(not(any(unix, windows)))]\n"
         "pub fn kill_process_raw(_pid: u32, _signal: i32) -> io::Result<()> {\n"
         "    Err(io::Error::new(\n        io::ErrorKind::Unsupported,\n"
         "        \"process signals require a native host\",\n    ))\n}\n\n"
         "pub fn kill(ctx: &Ctx<'_>"),
        ("            #[cfg(windows)]\n            let is_not_found = true;",
         "            #[cfg(not(any(unix, windows)))]\n            let is_not_found = false;\n\n"
         "            #[cfg(windows)]\n            let is_not_found = true;"),
    ],
}


# --- Features ---------------------------------------------------------------------
def deps_of(data, kind="dependencies"):
    out = [(None, k, v) for k, v in data.get(kind, {}).items()]
    for target, section in data.get("target", {}).items():
        out += [(target, k, v) for k, v in section.get(kind, {}).items()]
    return [(t, k, {"version": v} if isinstance(v, str) else dict(v)) for t, k, v in out]


def feature_name(crate, feat):
    s = short(crate)
    return feat if feat.startswith(s + "-") else f"{s}-{feat}"


def implicit_features(data):
    """Optional dependencies without `dep:` anywhere are features named after them."""
    listed = {e[4:] for fs in data.get("features", {}).values() for e in fs if e.startswith("dep:")}
    return {k for _, k, v in deps_of(data) if v.get("optional") and k not in listed}


def enable_dep(crate, dep, spec):
    """Cargo feature entries that enable dependency `dep` of `crate` as LLRT declared it."""
    if dep in crates:
        entries = [short(dep) if spec.get("default-features", True) else "_" + short(dep)]
        entries += [feature_name(dep, f) for f in spec.get("features", [])]
        return entries
    if dep == "rquickjs":
        return [f"rquickjs/{f}" for f in spec.get("features", [])]
    entries = [f"dep:{dep}"]
    if spec.get("default-features", True) and not defaults_always(dep) and dep not in NO_DEFAULT:
        entries.append(f"{dep}/default")
    entries += [f"{dep}/{f}" for f in spec.get("features", [])]
    return entries


# Dependencies without a `default` feature, which some LLRT crates still disable.
NO_DEFAULT = {"itoa"}


def defaults_always(dep):
    """Whether every LLRT crate keeps `dep`'s default features (then the package does too)."""
    return all(spec.get("default-features", True)
               for c in crates for _, d, spec in deps_of(crates[c][1]) if d == dep)


def translate(crate, entry):
    data = crates[crate][1]
    specs = {k: v for _, k, v in deps_of(data)}
    if entry.startswith("dep:"):
        return enable_dep(crate, entry[4:], specs[entry[4:]])
    if "/" in entry:
        dep, feat = entry.split("/", 1)
        weak = dep.endswith("?")
        dep = dep.rstrip("?")
        if dep in SKIP or dep in TEST_HELPERS:
            return []
        if dep in crates:
            # Weak or not, a sibling module's feature enables that module.
            return [feature_name(dep, feat)]
        if dep == "rquickjs":
            return [f"rquickjs/{feat}"]
        return ([] if weak else enable_dep(crate, dep, specs[dep])) + [f"{dep}{'?' if weak else ''}/{feat}"]
    if entry in data.get("features", {}):
        return [feature_name(crate, entry)]
    if entry in implicit_features(data):
        return enable_dep(crate, entry, specs[entry])
    raise SystemExit(f"{crate}: unknown feature entry {entry}")


runtime = [c for c in crates if c not in TEST_HELPERS]
features = {}
local_features = {}  # crate -> {LLRT feature: package feature}
for crate in runtime:
    data = crates[crate][1]
    s = short(crate)
    base = []
    for _, dep, spec in deps_of(data):
        if not spec.get("optional"):
            base += enable_dep(crate, dep, spec)
    features["_" + s] = sorted(set(base))
    names = {}
    for feat, entries in data.get("features", {}).items():
        if feat == "default":
            continue
        names[feat] = feature_name(crate, feat)
        out = ["_" + s]
        for e in entries:
            out += translate(crate, e)
        features[names[feat]] = sorted(set(out) - {names[feat]})
    for dep in implicit_features(data):
        names[dep] = feature_name(crate, dep)
        features[names[dep]] = sorted({"_" + s, *enable_dep(crate, dep, {k: v for _, k, v in deps_of(data)}[dep])})
    local_features[crate] = names
    defaults = DEFAULTS.get(crate, data.get("features", {}).get("default", []))
    features[s] = sorted({"_" + s, *(names[f] for f in defaults)})
if len(features) != len(set(features)):
    raise SystemExit("feature names collide")
features["zlib-zstd"].append("zlib")


# --- Public features ------------------------------------------------------------------
def reach(feature):
    """Every feature `feature` enables, itself included."""
    seen, todo = set(), [feature]
    while todo:
        f = todo.pop()
        if f in seen:
            continue
        seen.add(f)
        todo += [e for e in features[f] if e in features]
    return seen


reaches = {p: reach(p) for p in PUBLIC}
used = set().union(*reaches.values())
runtime = [c for c in runtime if "_" + short(c) in used]
TEST_ONLY = {h for h in TEST_HELPERS
             if any(h in crates[c][1].get("dev-dependencies", {}) for c in runtime)}
vendored = runtime + sorted(TEST_ONLY)


def holders(feature):
    """The public features that enable `feature`, without those that enable another."""
    found = [p for p in PUBLIC if feature in reaches[p]]
    return [p for p in found if not any(q != p and q in reaches[p] for q in found)]


def predicate(feature):
    """The `cfg` predicate that holds when `feature` would be enabled."""
    found = holders(feature)
    if not found:
        return "any()"
    if len(found) == 1:
        return f'feature = "{found[0]}"'
    return "any(" + ", ".join(f'feature = "{p}"' for p in found) + ")"


public_features = {}
for p in PUBLIC:
    implied = [q for q in PUBLIC if q != p and q in reaches[p]]
    implied = [q for q in implied if not any(r != q and q in reaches[r] for r in implied)]
    provided = set().union(*(reaches[q] for q in implied)) if implied else set()
    entries = {e for f in reaches[p] - provided for e in features[f] if e not in features}
    entries -= {e for q in implied for f in reaches[q] for e in features[f]}
    public_features[p] = sorted(implied) + sorted(entries)
referenced = {e.split("/")[0].removeprefix("dep:").rstrip("?")
              for es in public_features.values() for e in es if e not in PUBLIC}

# --- External dependencies ----------------------------------------------------------
merged = {}
for crate in runtime:
    for target, dep, spec in deps_of(crates[crate][1]):
        if dep in crates or dep in SKIP or dep == "rquickjs":
            continue
        if dep not in referenced:
            continue
        decl = {k: v for k, v in spec.items() if k in ("version", "package")}
        key = (target, dep)
        if key in merged:
            prior = merged[key]
            if prior.get("package") != decl.get("package"):
                raise SystemExit(f"incompatible declarations of {dep}: {prior} / {decl} ({crate})")
            # Crates asking for different versions get all of their requirements at once.
            reqs = {r.strip() for r in (prior["version"] + "," + decl["version"]).split(",")}
            prior["version"] = ", ".join(sorted(reqs))
        else:
            merged[key] = decl
# Development dependencies: the runtime crates' own, and what the test helpers use
# (with the features of their defaults, which are the ring backend for TLS).
dev = {}
uses = [(d, s) for c in runtime for t, d, s in deps_of(crates[c][1], "dev-dependencies") if t is None]
uses += [(d, s) for c in TEST_ONLY for t, d, s in deps_of(crates[c][1]) if t is None and not s.get("optional")]
uses += [(d, {"version": crates[c][1]["dependencies"][d]["version"], "features": ["ring"], "default-features": False})
         for c in TEST_ONLY for d in ("rustls",) if d in crates[c][1].get("dependencies", {})]
for dep, spec in uses:
    if dep in crates or dep in SKIP or dep == "rquickjs":
        continue
    spec = {k: v for k, v in spec.items() if k in ("version", "package", "features", "default-features")}
    if dep in dev:
        dev[dep]["features"] = sorted(set(dev[dep].get("features", [])) | set(spec.get("features", [])))
        dev[dep]["default-features"] = dev[dep].get("default-features", True) or spec.get("default-features", True)
    else:
        dev[dep] = spec
rquickjs_features = sorted({"std", "loader"} | {
    f for c in runtime for _, d, s in deps_of(crates[c][1]) if d == "rquickjs" and not s.get("optional")
    for f in s.get("features", [])})

def fold_constant_cfgs(text):
    """Folds cfg predicates made only of `all()` / `any()` (the frozen backend features)."""
    leaf = re.compile(r"\b(all|any|not)\(\s*((?:(?:all|any)\(\)\s*,?\s*)*)\)")

    def fold(m):
        values = [v == "all" for v in re.findall(r"(all|any)\(\)", m[2])]
        result = {"all": all(values), "any": any(values), "not": not (values and values[0])}[m[1]]
        return "all()" if result else "any()"

    while True:
        folded = leaf.sub(lambda m: m[0] if m[0] in ("all()", "any()") else fold(m), text)
        if folded == text:
            break
        text = folded
    return re.sub(r"[ \t]*#\[cfg\(all\(\)\)\]\n", "", text)


# --- Sources ------------------------------------------------------------------------
vendor = dest / "src" / "llrt"
if vendor.exists():
    shutil.rmtree(vendor)
vendor.mkdir(parents=True)
provenance = {"repository": "https://github.com/awslabs/llrt", "revision": REVISION,
              "crates": vendored, "features": public_features,
              "patches": sorted(SOURCE_PATCHES), "files": {}}
rewritten = set()
macro_names = {}
for crate in vendored:
    for p in (crates[crate][0] / "src").rglob("*.rs"):
        macro_names.setdefault(crate, []).extend(
            re.findall(r"#\[macro_export\]\s*macro_rules!\s+(\w+)", p.read_text()))
all_macros = [m for ms in macro_names.values() for m in ms]
if len(all_macros) != len(set(all_macros)):
    raise SystemExit(f"exported macros collide: {sorted(all_macros)}")
names_by_len = sorted(vendored, key=len, reverse=True)
for crate in TEST_ONLY:
    if (crates[crate][0] / "data").is_dir():
        shutil.copytree(crates[crate][0] / "data", vendor / crate / "data")
applied = set()
for crate in vendored:
    path, data = crates[crate]
    src = path / "src"
    s = short(crate)
    for p in sorted(src.rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root)
        out = vendor / crate / p.relative_to(src)
        out.parent.mkdir(parents=True, exist_ok=True)
        raw = p.read_bytes()
        provenance["files"][str(rel)] = hashlib.sha256(raw).hexdigest()
        if p.suffix != ".rs":
            out.write_bytes(raw)
            continue
        text = raw.decode()
        for old, new, *count in SOURCE_PATCHES.get(str(rel), []):
            if text.count(old) != (count[0] if count else 1):
                raise SystemExit(f"patch of {rel} does not apply: {old[:40]!r}")
            text = text.replace(old, new)
            applied.add(str(rel))
        # Every byte array handed to JS counts against the runtime's memory limit:
        # QuickJS copies it into its own allocation (`ArrayBuffer::new` would keep
        # Rust's allocation, outside the limit).
        text, accounted = re.subn(r"\bArrayBuffer::new\(", "ArrayBuffer::new_copy(", text)
        if accounted:
            rewritten.add(str(rel))
        text = text.replace('env!("CARGO_PKG_VERSION")', json.dumps(data["package"]["version"]))
        # Crate-relative paths (also `$crate::` in exported macros) now start at the module.
        text = re.sub(r"\bcrate::", f"crate::{s}::", text)
        for other in names_by_len:
            text = re.sub(r"(?<![\w:$])" + other + r"\b", f"crate::{short(other)}", text)
        text = text.replace('env!("CARGO_MANIFEST_DIR")', f'concat!(env!("CARGO_MANIFEST_DIR"), "/src/llrt/{crate}")')
        # `use crate::x::{self}` written as `use crate::x;` is fine; `extern crate` is not used.
        local = local_features.get(crate, {})

        defaults = data.get("features", {}).get("default", [])

        def cfg(m):
            f = m[1]
            if crate in TEST_ONLY:
                return "all()" if f in defaults else "any()"
            return predicate(local[f]) if f in local else "any()"

        text = re.sub(r'feature\s*=\s*"([^"]+)"', cfg, text)
        if crate in TEST_ONLY:
            text = fold_constant_cfgs(text)
        if p.name == "lib.rs" and p.parent == src and macro_names.get(crate):
            text += "\n// Exported macros live at the package root.\n"
            text += "#[allow(unused_imports)]\npub use crate::{" + ", ".join(macro_names[crate]) + "};\n"
        header = "// Vendored from LLRT " + REVISION[:12] + " (" + str(rel) + "); module paths and\n"
        header += "// feature names adapted by scripts/import-stdlib.py"
        header += ", with local patches.\n" if str(rel) in SOURCE_PATCHES or str(rel) in rewritten else ".\n"
        out.write_text(header + text)

if applied != set(SOURCE_PATCHES):
    raise SystemExit(f"patches of files not vendored: {sorted(set(SOURCE_PATCHES) - applied)}")
shutil.copy2(root / "LICENSE", dest / "LICENSE-APACHE")
notice = (root / "NOTICE").read_text().rstrip() + "\n"
(dest / "NOTICE").write_text(
    "quickjs-jit-stdlib\n\nThis package redistributes source code of LLRT (https://github.com/awslabs/llrt),\n"
    f"revision {REVISION}, under the Apache License 2.0, with modifications\n"
    "(module paths, feature names, and the patches listed in UPSTREAM.json).\n\n"
    "The NOTICE file of LLRT follows.\n\n" + notice)
provenance["accounted_array_buffers"] = sorted(rewritten)
(dest / "UPSTREAM.json").write_text(json.dumps(provenance, indent=2, sort_keys=True) + "\n")


# --- Manifest -----------------------------------------------------------------------
def value(v):
    if isinstance(v, bool):
        return str(v).lower()
    if isinstance(v, list):
        return "[" + ", ".join(value(x) for x in v) + "]"
    return json.dumps(v)


def entry(name, spec):
    return f"{name} = {{ " + ", ".join(f"{k} = {value(v)}" for k, v in spec.items()) + " }"


def quoted(name):
    return name if re.fullmatch(r"[A-Za-z0-9_-]+", name) else json.dumps(name)


lines = [
    "# Generated by scripts/import-stdlib.py; edit the script, not this file.",
    "[package]", 'name = "quickjs-jit-stdlib"', f'version = "{VERSION}"', 'edition = "2021"',
    'rust-version = "1.89"', 'license = "Apache-2.0"',
    'description = "LLRT\'s standard modules for quickjs-jit, vendored into one crate"',
    'repository = "https://github.com/longbridge/quickjs-jit"', 'readme = "README.md"',
    'include = ["src/**", "tests/**", "README.md", "LICENSE-APACHE", "NOTICE", "UPSTREAM.json", "Cargo.toml"]',
    "", "[package.metadata.docs.rs]", "all-features = false", f"features = {value(PACKAGE_DEFAULT)}",
    "", "[features]", f"default = {value(PACKAGE_DEFAULT)}", 'parallel = ["rquickjs/parallel"]',
]
for name in PUBLIC:
    lines.append(f"{quoted(name)} = {value(public_features[name])}")
lines += ["", "[dependencies]",
          entry("rquickjs", {"package": "quickjs-jit", "version": f"={VERSION}", "path": "..",
                             "default-features": False, "features": rquickjs_features})]
for (target, name), spec in sorted(merged.items(), key=lambda x: (str(x[0][0]), x[0][1])):
    if target is None:
        lines.append(entry(name, {**spec, "default-features": defaults_always(name), "optional": True}))
for target in sorted({t for t, _ in merged if t is not None}):
    lines += ["", f"[target.'{target}'.dependencies]"]
    lines += [entry(n, {**s, "default-features": defaults_always(n), "optional": True})
              for (t, n), s in sorted(merged.items(), key=lambda x: x[0][1]) if t == target]
lines += ["", "[dev-dependencies]"]
lines += [entry(n, s) for n, s in sorted(dev.items()) if n not in ("rquickjs",)]
# The integration tests use the facade, which needs the default modules (workspace
# runs with `--no-default-features` build the package without them).
lines += ["", "[[test]]", 'name = "modules"', f"required-features = {value(PACKAGE_DEFAULT)}"]
lines += ["", "[lints.rust]", 'unexpected_cfgs = { level = "warn", check-cfg = ["cfg(rust_nightly)"] }']
(dest / "Cargo.toml").write_text("\n".join(lines) + "\n")

modules = []
for crate in sorted(runtime, key=short):
    modules += [f'#[cfg({predicate("_" + short(crate))})]',
                "#[allow(dead_code, unused_imports, unused_unsafe, unused_variables, private_interfaces, clippy::all)]",
                f'#[path = "llrt/{crate}/lib.rs"]', f"pub mod {short(crate)};"]
for crate in sorted(TEST_ONLY):
    modules += ["#[cfg(test)]", "#[allow(dead_code, unused_imports, clippy::all)]", f'#[path = "llrt/{crate}/lib.rs"]',
                f"mod {short(crate)};"]
lib = dest / "src" / "lib.rs"
text = lib.read_text()
start, end = "// BEGIN IMPORTED MODULES", "// END IMPORTED MODULES"
prefix, tail = text.split(start, 1)
_, suffix = tail.split(end, 1)
lib.write_text(prefix + start + "\n" + "\n".join(modules) + "\n" + end + suffix)
# The workspace formats every member (CI runs `cargo fmt --all -- --check`).
subprocess.run(["cargo", "fmt", "-p", "quickjs-jit-stdlib"], cwd=dest.parent, check=True)
print(f"Vendored {len(runtime)} LLRT crates and {len(TEST_ONLY)} test helpers into {dest}")
