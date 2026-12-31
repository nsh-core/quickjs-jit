# quickjs-jit-stdlib

LLRT's `buffer`, `crypto`, `path`, `url` and `zlib` modules for quickjs-jit, vendored as
source into one crate (no Git dependencies). The sources are LLRT revision
`d9fd873e793c6551c5d92b2e31480f3279e3cd8d`, imported by `scripts/import-stdlib.py`
(provenance and file hashes in `UPSTREAM.json`). Only those modules and the LLRT
libraries they depend on are vendored; each LLRT crate `llrt_<name>` is the module
`quickjs_jit_stdlib::<name>`.

Features, one per module, with LLRT's pure-Rust backends (RustCrypto for `crypto`,
Rust brotli / flate2 for `zlib`):

| Feature | Module |
|---|---|
| `buffer` | `Buffer`, `Blob`, `File` (and the libraries it needs) |
| `crypto` | `crypto`, `crypto.subtle` |
| `path` | `path` |
| `url` | `url` |
| `zlib` | `zlib` without zstd |
| `zlib-zstd` | `zlib`'s `zstd*` functions (the zstd C library: there is no Rust implementation) |

The default features are `buffer`, `crypto`, `path`, `url` and `zlib`, which also give
`init`, `loader` and `resolver`:

```rust
use quickjs_jit_stdlib as stdlib;
use rquickjs::{Context, Module, Runtime};

let runtime = Runtime::new()?;
runtime.set_loader(stdlib::resolver(), stdlib::loader());
let context = Context::full(&runtime)?;
context.with(|ctx| {
    stdlib::init(&ctx)?;
    Module::evaluate(ctx, "app", "import { Buffer } from 'buffer';")?
        .finish::<()>()
})?;
# Ok::<(), rquickjs::Error>(())
```

The host owns Tokio execution and QuickJS job polling for asynchronous APIs. On a plain
`Runtime` it only has to run the pending jobs: `crypto.subtle`, `crypto.randomFill`, `Blob`
and the callback forms of `zlib` never wait. Timers do, and need an `AsyncRuntime`. Rust
1.89 or newer is required. The `parallel` feature forwards to `rquickjs`.

Local patches (listed in `UPSTREAM.json`):

- Buffer storage, zlib output and every other byte array the modules hand to JS are
  allocated by QuickJS, so the runtime's memory limit bounds them (LLRT keeps Rust
  allocations, outside the limit).
- PBKDF2 (`crypto.subtle.deriveBits` / `deriveKey`) runs synchronously on the JS thread,
  where the interrupt budget cannot stop it: its work, iterations times output hash
  blocks, is capped at 10,000,000. HKDF is bounded by its 255-block maximum.
- A host that has not installed LLRT's `DOMException` (`exceptions::init`) gets the errors of
  `crypto` as its own `DOMException`, or without one as an `Error` with the same `name`.
- `crypto.subtle.importKey` rejects a key made for another algorithm or hash with a `DataError`,
  as WebCrypto has it (LLRT: `TypeMismatchError`).
- `crypto.subtle.importKey` accepts an AES or HMAC JWK without `alg`, and otherwise the `alg` of the key's own
  length or hash only. Data that is not a key is a `DataError`, which names a missing JWK field. A JWK
  of RSA-OAEP with SHA-1 has the `alg` `RSA-OAEP` (LLRT: `RSA-OAEP-1`, still imported).
- `Buffer.write*` and `buffer.copy` take the buffer's length in bytes, not from a list of its
  properties: a write takes the same time in a buffer of any size, and a number written past the
  end throws. `writeFloat*` and `writeDouble*` accept whole numbers.
- `Buffer.from`, `buffer.copy` and the zlib functions borrow their input's bytes only after they have run the
  getters they read, `Buffer.read*` rejects every offset past the end, and `buffer.copy` moves
  bytes within one buffer.
- zstd is optional; signals have a fallback off Unix and Windows (WebAssembly).

The LLRT code is licensed under the Apache License 2.0 (`LICENSE-APACHE`, `NOTICE`).
