use quickjs_jit_stdlib as stdlib;
use rquickjs::{CatchResultExt, Context, Ctx, Exception, Function, Module, Runtime};

fn evaluate(source: &str) {
    let runtime = Runtime::new().unwrap();
    runtime.set_loader(stdlib::resolver(), stdlib::loader());
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        stdlib::init(&ctx).unwrap();
        Module::evaluate(ctx.clone(), "consumer", source)
            .unwrap()
            .finish::<()>()
            .catch(&ctx)
            .unwrap();
    });
}

#[test]
fn modules_share_buffer_url_and_quickjs_types() {
    evaluate(
        r#"
        import { Buffer as ImportedBuffer } from 'buffer';
        import path from 'path';
        import { URL as ImportedURL } from 'url';
        if (ImportedBuffer !== Buffer || ImportedURL !== URL) throw Error('different globals');
        if (Buffer.from('hello').toString('base64') !== 'aGVsbG8=') throw Error('buffer');
        if (path.normalize('./file') !== 'file') throw Error('path');
        if (new URL('/child?q=1', 'https://example.com/base').hostname !== 'example.com') throw Error('url');
    "#,
    );
}

#[test]
fn crypto_hash_and_compression_roundtrip() {
    evaluate(
        r#"
        import { createHash } from 'crypto';
        import { gzipSync, gunzipSync } from 'zlib';
        const digest = createHash('sha256').update('abc').digest('hex');
        if (digest !== 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad') throw Error(digest);
        const input = Buffer.from('external standard library');
        if (gunzipSync(gzipSync(input)).toString() !== input.toString()) throw Error('compression');
    "#,
    );
}

#[test]
fn module_definitions_can_be_composed_by_a_host() {
    let _: rquickjs::loader::ModuleLoader = rquickjs::loader::ModuleLoader::default()
        .with_module("buffer", stdlib::buffer::BufferModule)
        .with_module("crypto", stdlib::crypto::CryptoModule)
        .with_module("path", stdlib::path::PathModule)
        .with_module("url", stdlib::url::UrlModule)
        .with_module("zlib", stdlib::zlib::ZlibModule);
}

#[tokio::test]
async fn async_blob_crypto_and_compression_use_the_host_executor() {
    let runtime = rquickjs::AsyncRuntime::new().unwrap();
    runtime
        .set_loader(stdlib::resolver(), stdlib::loader())
        .await;
    let context = rquickjs::AsyncContext::full(&runtime).await.unwrap();
    context.async_with(async |ctx| {
        stdlib::init(&ctx).unwrap();
        Module::evaluate(ctx.clone(), "async-consumer", r#"
            import { gzip, gunzip } from 'zlib';
            const text = 'async standard modules';
            if (await new Blob([text]).text() !== text) throw Error('Blob.text');
            const digest = await crypto.subtle.digest('SHA-256', Buffer.from('abc'));
            if (Buffer.from(digest).toString('hex') !== 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad') throw Error('subtle.digest');
            const compressed = await new Promise((resolve, reject) => gzip(Buffer.from(text), (error, value) => error ? reject(error) : resolve(value)));
            const plain = await new Promise((resolve, reject) => gunzip(compressed, (error, value) => error ? reject(error) : resolve(value)));
            if (plain.toString() !== text) throw Error('async gzip');
        "#).unwrap().into_future::<()>().await.catch(&ctx).unwrap();
    }).await;
}

/// A host without an executor has the same functions: their work never waits, so it runs in the
/// jobs the host pumps anyway.
#[test]
fn async_blob_crypto_and_compression_run_without_an_executor() {
    let runtime = Runtime::new().unwrap();
    runtime.set_loader(stdlib::resolver(), stdlib::loader());
    let context = Context::full(&runtime).unwrap();
    let evaluated = context.with(|ctx| {
        stdlib::init(&ctx).unwrap();
        let promise = Module::evaluate(ctx.clone(), "sync-host", r#"
            import { randomFill } from 'crypto';
            import { gzip, gunzip } from 'zlib';
            const call = (f, ...args) => new Promise((resolve, reject) => f(...args, (error, value) => error ? reject(error) : resolve(value)));
            const text = 'async standard modules';
            if (await new Blob([text]).text() !== text) throw Error('Blob.text');
            const digest = await crypto.subtle.digest('SHA-256', Buffer.from('abc'));
            if (Buffer.from(digest).toString('hex') !== 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad') throw Error('subtle.digest');
            const compressed = await call(gzip, Buffer.from(text));
            if ((await call(gunzip, compressed)).toString() !== text) throw Error('gunzip');
            const error = await call(gunzip, compressed, { maxOutputLength: 4 }).catch((error) => error);
            if (!(error instanceof RangeError)) throw Error(`gunzip past its limit: ${error}`);
            const filled = new Uint8Array(32);
            await call(randomFill, filled);
            if (filled.every((byte) => byte === 0)) throw Error('randomFill');
        "#).unwrap();
        rquickjs::Persistent::save(&ctx, promise)
    });
    while runtime.is_job_pending() {
        runtime.execute_pending_job().unwrap();
    }
    context.with(|ctx| {
        let promise = evaluated.restore(&ctx).unwrap();
        promise.finish::<()>().catch(&ctx).unwrap();
    });
}

/// Buffer bytes come from QuickJS's allocator, so the runtime's memory limit
/// bounds them: a Buffer larger than the limit throws instead of growing the
/// process.
#[test]
fn buffers_count_against_the_memory_limit() {
    let runtime = Runtime::new().unwrap();
    runtime.set_loader(stdlib::resolver(), stdlib::loader());
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| stdlib::init(&ctx).unwrap());
    runtime.set_memory_limit(64 << 20);
    let before = runtime.memory_usage().malloc_size;
    context.with(|ctx| {
        ctx.eval::<(), _>("globalThis.kept = [Buffer.alloc(8 << 20, 1), Buffer.allocUnsafe(8 << 20), Buffer.from(new Uint8Array(8 << 20))];")
            .catch(&ctx)
            .unwrap();
    });
    let grown = runtime.memory_usage().malloc_size - before;
    assert!(
        grown >= 24 << 20,
        "Buffer storage is not counted: {grown} bytes"
    );
    context.with(|ctx| {
        for source in [
            "Buffer.alloc(256 << 20, 1)",
            "Buffer.alloc(256 << 20)",
            "Buffer.allocUnsafe(256 << 20)",
            "Buffer.allocUnsafeSlow(256 << 20)",
            "Buffer.alloc(256 << 20, 'ab')",
            "Buffer.concat([Buffer.alloc(30 << 20), Buffer.alloc(30 << 20)])",
        ] {
            let result = ctx.eval::<(), _>(source).catch(&ctx);
            assert!(result.is_err(), "{source} exceeded the memory limit");
            ctx.run_gc();
        }
        ctx.eval::<(), _>("if (kept[0][0] !== 1 || kept[0].length !== 8 << 20 || kept[1][5] !== 0) throw Error('contents');")
            .catch(&ctx)
            .unwrap();
    });
}

/// zlib's results are Buffers, so the memory limit bounds them too.
#[test]
fn zlib_output_counts_against_the_memory_limit() {
    let runtime = Runtime::new().unwrap();
    runtime.set_loader(stdlib::resolver(), stdlib::loader());
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| stdlib::init(&ctx).unwrap());
    runtime.set_memory_limit(64 << 20);
    let before = runtime.memory_usage().malloc_size;
    context.with(|ctx| {
        Module::evaluate(
            ctx.clone(),
            "inflate",
            "import { gzipSync, gunzipSync } from 'zlib';
            globalThis.kept = gunzipSync(gzipSync(Buffer.alloc(16 << 20)));",
        )
        .unwrap()
        .finish::<()>()
        .catch(&ctx)
        .unwrap();
    });
    let grown = runtime.memory_usage().malloc_size - before;
    assert!(
        grown >= 16 << 20,
        "zlib output is not counted: {grown} bytes"
    );
    context.with(|ctx| {
        let result = Module::evaluate(
            ctx.clone(),
            "inflate-too-much",
            "import { gzipSync, gunzipSync } from 'zlib';
            gunzipSync(gzipSync(Buffer.alloc(64 << 20)));",
        )
        .and_then(|module| module.finish::<()>())
        .catch(&ctx);
        assert!(result.is_err(), "zlib output exceeded the memory limit");
    });
}

/// PBKDF2 runs on the JS thread; its work is capped so a script cannot hold it.
#[tokio::test]
async fn pbkdf2_work_is_capped() {
    let runtime = rquickjs::AsyncRuntime::new().unwrap();
    runtime
        .set_loader(stdlib::resolver(), stdlib::loader())
        .await;
    let context = rquickjs::AsyncContext::full(&runtime).await.unwrap();
    context
        .async_with(async |ctx| {
            stdlib::init(&ctx).unwrap();
            // WebCrypto's errors are DOMExceptions.
            stdlib::exceptions::init(&ctx).unwrap();
            Module::evaluate(
                ctx.clone(),
                "pbkdf2",
                r#"
                const key = await crypto.subtle.importKey('raw', Buffer.from('password'), 'PBKDF2', false, ['deriveBits']);
                const derive = (iterations, length) => crypto.subtle.deriveBits(
                    { name: 'PBKDF2', hash: 'SHA-256', salt: Buffer.from('salt'), iterations }, key, length);
                if ((await derive(1000, 256)).byteLength !== 32) throw Error('PBKDF2');
                for (const [iterations, length] of [[2 ** 32 - 1, 256], [10_000_001, 256], [5_000_001, 512]]) {
                    let failed = false;
                    try { await derive(iterations, length); } catch { failed = true; }
                    if (!failed) throw Error(`PBKDF2 ${iterations} x ${length} bits was not capped`);
                }
            "#,
            )
            .unwrap()
            .into_future::<()>()
            .await
            .catch(&ctx)
            .unwrap();
        })
        .await;
}

/// A write touches the bytes it writes: listing the buffer's own properties, one per
/// byte, would need far more than the memory left here, and time in proportion.
#[test]
fn writes_do_not_depend_on_the_buffer_size() {
    let runtime = Runtime::new().unwrap();
    runtime.set_memory_limit(64 << 20);
    runtime.set_loader(stdlib::resolver(), stdlib::loader());
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        stdlib::init(&ctx).unwrap();
        Module::evaluate(
            ctx.clone(),
            "large",
            r#"
            const buffer = Buffer.alloc(16 << 20);
            const failed = [];
            const same = (what, run, expected) => {
                let got;
                try { got = run(); } catch (error) { got = error; }
                if (got !== expected) failed.push(`${what}: ${got}, not ${expected}`);
            };
            const names = Object.getOwnPropertyNames(Buffer.prototype).filter((name) => /^write./.test(name));
            if (names.length < 20) throw Error(`only ${names}`);
            for (const name of names) {
                if (name.startsWith('writeBigU')) continue;
                const width = name.includes('Big') || name.includes('Double') ? 8
                    : name.includes('Float') ? 4 : parseInt(name.match(/\d+/)[0]) / 8;
                same(name, () => buffer[name](name.includes('Big') ? 1n : 1.5, 16), 16 + width);
            }
            same('write', () => buffer.write('abc'), 3);
            same('write hex', () => buffer.write('616263', buffer.length - 2, 'hex'), 2);
            same('copy', () => buffer.copy(new Uint8Array(4)), 4);
            if (failed.length) throw Error(failed.join('\n'));
        "#,
        )
        .unwrap()
        .finish::<()>()
        .catch(&ctx)
        .unwrap();
    });
}

/// Properties a script adds to a buffer are not bytes of it.
#[test]
fn writes_end_at_the_last_byte() {
    evaluate(
        r#"
        const thrown = (f) => { try { return `returned ${f()}`; } catch (e) { return String(e.name); } };
        const same = (what, got, expected) => {
            if (got !== expected) throw Error(`${what}: ${got}, not ${expected}`);
        };
        const named = (bytes) => Object.assign(bytes, { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8 });

        const buffer = named(Buffer.alloc(4));
        for (const [name, value] of [['UInt8', 1], ['UInt16LE', 1], ['Int32BE', 1], ['FloatLE', 1.5], ['DoubleBE', 1.5], ['BigInt64LE', 1n]]) {
            for (const offset of [4, 5, 2 ** 53, 2 ** 64]) {
                same(`write${name} at ${offset}`, thrown(() => buffer[`write${name}`](value, offset)), 'RangeError');
            }
        }
        same('writeUInt16LE across the end', thrown(() => buffer.writeUInt16LE(1, 3)), 'RangeError');
        same('write past the end', thrown(() => buffer.write('ab', 5)), 'RangeError');
        same('write at the end', buffer.write('ab', 4), 0);
        same('write across the end', buffer.write('abc', 2), 2);
        same('writeUInt8', buffer.writeUInt8(1, 3), 4);
        same('bytes', buffer.toString('hex'), '00006101');

        // A view ends where it ends, not where its ArrayBuffer does.
        const view = Buffer.from(new ArrayBuffer(8), 2, 4);
        same('view', view.writeUInt32BE(0x01020304), 4);
        same('past the view', thrown(() => view.writeUInt32BE(1, 1)), 'RangeError');
        same('around the view', Buffer.from(view.buffer).toString('hex'), '0000010203040000');

        const detached = Object.defineProperty(Buffer.alloc(4), 'length', { value: 'none' });
        detached.buffer.transfer();
        for (const f of [() => detached.writeUInt8(1), () => detached.writeUInt8(1, 4), () => detached.write('a')]) {
            same('detached', thrown(f), 'TypeError');
        }
        for (const bytes of [new Uint16Array(new ArrayBuffer(8), 2, 2), new Uint8ClampedArray(new ArrayBuffer(8), 2, 4)]) {
            same('another array', Buffer.prototype.writeUInt32BE.call(bytes, 0x01020304), 4);
            same('past another array', thrown(() => Buffer.prototype.writeUInt32BE.call(bytes, 1, 1)), 'RangeError');
            same('around another array', Buffer.from(bytes.buffer).toString('hex'), '0000010203040000');
        }
        const arrayBuffer = new ArrayBuffer(4);
        same('an ArrayBuffer', Buffer.prototype.writeUInt16BE.call(arrayBuffer, 0x0102, 2), 4);
        same('text', Buffer.prototype.write.call(arrayBuffer, 'ab', 1), 2);
        same('its bytes', new Uint8Array(arrayBuffer).join(), '0,97,98,2');
        for (const object of [{}, new DataView(arrayBuffer)]) {
            same('no bytes', thrown(() => Buffer.prototype.writeUInt8.call(object, 1)), 'RangeError');
        }
        same('a number to no bytes', Buffer.prototype.writeUInt8.call([1, 2], 1), 0);
        same('a number past no bytes', thrown(() => Buffer.prototype.writeUInt8.call([1, 2], 1, 2)), 'RangeError');
        same('text to no bytes', Buffer.prototype.write.call({}, 'ab'), 0);
        same('text past no bytes', thrown(() => Buffer.prototype.write.call({}, 'ab', 1)), 'RangeError');
    "#,
    );
}

/// QuickJS keeps whole numbers as integers: they are numbers all the same.
#[test]
fn float_writes_take_whole_numbers() {
    evaluate(
        r#"
        const same = (what, got, expected) => {
            if (got !== expected) throw Error(`${what}: ${got}, not ${expected}`);
        };
        const buffer = Buffer.alloc(8);
        for (const value of [1, 0, -2, 2 ** 24, -(2 ** 31), 1.5, -0, Infinity]) {
            for (const [name, width] of [['FloatLE', 4], ['FloatBE', 4], ['DoubleLE', 8], ['DoubleBE', 8]]) {
                same(`write${name}(${value})`, buffer[`write${name}`](value), width);
                if (!Object.is(buffer[`read${name}`](0), value)) throw Error(`${name} ${value}: ${buffer[`read${name}`](0)}`);
            }
        }
        buffer.writeDoubleBE(1);
        same('DoubleBE', buffer.toString('hex'), '3ff0000000000000');
        buffer.writeFloatLE(2);
        same('FloatLE', buffer.toString('hex', 0, 4), '00000040');
        for (const value of ['1', 1n, null, undefined]) {
            let name;
            try { buffer.writeDoubleBE(value); } catch (error) { name = error.name; }
            same(`writeDoubleBE(${typeof value})`, name, 'TypeError');
        }
    "#,
    );
}

/// WebCrypto's errors have their DOMException name whether the host has LLRT's
/// `DOMException`, one of its own, or none.
#[tokio::test]
async fn crypto_errors_have_their_names() {
    for host in ["none", "its own", "LLRT's", "not a constructor"] {
        let runtime = rquickjs::AsyncRuntime::new().unwrap();
        runtime
            .set_loader(stdlib::resolver(), stdlib::loader())
            .await;
        let context = rquickjs::AsyncContext::full(&runtime).await.unwrap();
        context
            .async_with(async |ctx| {
                stdlib::init(&ctx).unwrap();
                ctx.globals().set("host", host).unwrap();
                if host == "LLRT's" {
                    stdlib::exceptions::init(&ctx).unwrap();
                }
                // After the modules' initialization, as a host may define its globals lazily.
                ctx.eval::<(), _>(
                    r#"
                    if (host === 'its own') globalThis.DOMException = class DOMException extends Error {
                        #name;
                        constructor(message, name) { super(message); this.#name = name; }
                        get name() { return this.#name; }
                    };
                    if (host === 'not a constructor') globalThis.DOMException = () => {};
                "#,
                )
                .unwrap();
                Module::evaluate(
                    ctx.clone(),
                    "errors",
                    r#"
                    const same = (what, got, expected) => {
                        if (got !== expected) throw Error(`${host}: ${what}: ${got}, not ${expected}`);
                    };
                    const jwk = (alg) => crypto.subtle.importKey('jwk',
                        { kty: 'oct', k: 'AAAAAAAAAAAAAAAAAAAAAA', alg }, { name: 'HMAC', hash: 'SHA-256' }, true, ['sign']);
                    const error = await jwk('HS512').then(() => 'imported', (error) => error);
                    same('name', error.name, 'DataError');
                    if (/Userdata|Primordials/.test(error.message) || !error.message) throw Error(error.message);
                    same('text', String(error), `DataError: ${error.message}`);
                    same('an Error', error instanceof Error, true);
                    same('stack', typeof error.stack, 'string');
                    for (const alg of ['', 'A128GCM', 'RS256']) {
                        same(`alg ${alg}`, await jwk(alg).then(() => 'imported', (error) => error.name), 'DataError');
                    }
                    same('AES', await crypto.subtle.importKey('jwk', { kty: 'oct', k: 'AAAAAAAAAAAAAAAAAAAAAA', alg: 'A256GCM' },
                        { name: 'AES-CBC' }, true, ['encrypt']).then(() => 'imported', (error) => error.name), 'DataError');
                    for (const alg of ['RS512', 'PS256']) {
                        same(`RSA ${alg}`, await crypto.subtle.importKey('jwk', { kty: 'RSA', n: 'AQAB', e: 'AQAB', alg },
                            { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' }, true, ['verify']).then(() => 'imported', (error) => error.name), 'DataError');
                    }
                    const { publicKey } = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']);
                    const spki = await crypto.subtle.exportKey('spki', publicKey);
                    same('a key of another algorithm', await crypto.subtle.importKey('spki', spki, { name: 'Ed25519' }, true, ['verify'])
                        .then(() => 'imported', (error) => error.name), 'DataError');
                    if (host === 'its own' || host === "LLRT's") same('class', error instanceof DOMException, true);
                    same('keys', Object.keys(error).join(), '');

                    let quota;
                    try { crypto.getRandomValues(new Uint8Array(65537)); } catch (error) { quota = error; }
                    same('quota', quota?.name, 'QuotaExceededError');
                "#,
                )
                .unwrap()
                .into_future::<()>()
                .await
                .catch(&ctx)
                .unwrap();
            })
            .await;
    }
}

/// An error may replace one pending: the host's `DOMException` is called with none.
#[tokio::test]
async fn host_dom_exceptions_are_made_with_no_exception_pending() {
    let runtime = rquickjs::AsyncRuntime::new().unwrap();
    runtime
        .set_loader(stdlib::resolver(), stdlib::loader())
        .await;
    let context = rquickjs::AsyncContext::full(&runtime).await.unwrap();
    context
        .async_with(async |ctx| {
            stdlib::init(&ctx).unwrap();
            let pending = Function::new(ctx.clone(), |ctx: Ctx<'_>| ctx.has_exception()).unwrap();
            ctx.globals().set("pending", pending).unwrap();
            let replace = Function::new(ctx.clone(), |ctx: Ctx<'_>| -> rquickjs::Result<()> {
                let _ = Exception::throw_message(&ctx, "replaced");
                Err(stdlib::exceptions::DOMException::data_error(&ctx, "new"))
            });
            ctx.globals().set("replace", replace.unwrap()).unwrap();
            Module::evaluate(
                ctx.clone(),
                "pending",
                r#"
                const seen = [];
                globalThis.DOMException = class extends Error {
                    constructor(message, name) { seen.push(pending()); super(message); this.name = name; }
                };
                let error;
                try { replace(); } catch (thrown) { error = thrown; }
                if (error?.name !== 'DataError' || String(seen) !== 'false') throw Error(`${error}, pending: ${seen}`);
            "#,
            )
            .unwrap()
            .into_future::<()>()
            .await
            .catch(&ctx)
            .unwrap();
        })
        .await;
}

/// JS that runs while a function reads its arguments may detach the bytes it
/// works on, and numbers and names from outside may be any: an exception, not
/// freed memory or a panic.
#[tokio::test]
async fn hostile_arguments_throw() {
    let runtime = rquickjs::AsyncRuntime::new().unwrap();
    runtime
        .set_loader(stdlib::resolver(), stdlib::loader())
        .await;
    let context = rquickjs::AsyncContext::full(&runtime).await.unwrap();
    context.async_with(async |ctx| {
        stdlib::init(&ctx).unwrap();
        Module::evaluate(ctx.clone(), "hostile", r#"
            import * as zlib from 'zlib';
            const thrown = (f) => { try { return `returned ${f()}`; } catch (e) { return String(e.name); } };
            const same = (what, got, expected) => {
                if (got !== expected) throw Error(`${what}: ${got}, not ${expected}`);
            };
            const filled = () => { const ab = new ArrayBuffer(4096); new Uint8Array(ab).fill(65); return ab; };

            const ab = filled();
            Object.defineProperty(ab, 'meta', { get() { ab.transfer(); return 'Buffer'; } });
            same('Buffer.from', thrown(() => Buffer.from(ab)), 'Error');
            same('Buffer.from a Buffer', Buffer.from(Buffer.from('abc')).toString(), 'abc');
            same('Buffer.from a range', Buffer.from(new Uint8Array([1, 2, 3]).buffer, 1, 1).join(), '2');

            const source = Buffer.from('abcd'), target = new Uint8Array(4);
            Object.defineProperty(target, 'byteOffset', { get() { source.buffer.transfer(); return 0; } });
            same('copy', thrown(() => source.copy(target)), 'Error');
            same('copied', String(target), '0,0,0,0');
            same('copy of bytes', [Buffer.from('abcd').copy(new Uint8Array(3), 1), Buffer.from('ab').copy([])].join(), '2,0');

            for (const name of Object.keys(zlib.default).filter((name) => /ompress|flate|zip/.test(name))) {
                if (!name.endsWith('Sync')) continue;
                for (const option of ['level', 'maxOutputLength']) {
                    if (option === 'level' && name.startsWith('brotli')) continue;
                    const input = filled();
                    const options = { get [option]() { input.transfer(); return 1; } };
                    same(`${name} ${option}`, thrown(() => zlib[name](input, options)), 'Error');
                    const message = await new Promise((resolve) => {
                        const input = filled();
                        const options = { get [option]() { input.transfer(); return 1; } };
                        zlib[name.slice(0, -4)](input, options, (error) => resolve(error?.name));
                    });
                    same(`${name.slice(0, -4)} ${option}`, message, 'Error');
                }
            }

            for (const width of ['UInt8', 'UInt16LE', 'UInt32BE', 'FloatLE', 'DoubleBE', 'BigInt64LE']) {
                for (const offset of [2 ** 64, 2 ** 53, 8]) {
                    same(`read${width} at ${offset}`, thrown(() => Buffer.alloc(8)[`read${width}`](offset)), 'RangeError');
                }
            }
            same('readUInt8', Buffer.from([1, 2]).readUInt8(1), 2);

            const imported = (algorithm, alg, usage) => crypto.subtle
                .importKey('jwk', { kty: 'oct', k: 'AAAAAAAAAAAAAAAAAAAAAA', alg }, algorithm, true, [usage])
                .then((key) => key.type, (error) => (error instanceof Error ? 'error' : typeof error));
            const hmac = { name: 'HMAC', hash: 'SHA-256' };
            for (const alg of ['', 'é', 'A', 'A12', 'A12é', 'HS256']) {
                same(`AES ${alg}`, await imported({ name: 'AES-GCM' }, alg, 'encrypt'), 'error');
            }
            for (const alg of ['', 'H', 'Hé', 'HS', 'HS512', 'A128GCM']) {
                same(`HMAC ${alg}`, await imported(hmac, alg, 'sign'), 'error');
            }
            same('AES', await imported({ name: 'AES-GCM' }, 'A128GCM', 'encrypt'), 'secret');
            same('HMAC', await imported(hmac, 'HS256', 'sign'), 'secret');
        "#).unwrap().into_future::<()>().await.catch(&ctx).unwrap();
    }).await;
}

/// `importKey` accepts what WebCrypto does and refuses the rest with a `DataError` that says why.
#[tokio::test]
async fn keys_are_imported_as_webcrypto_has_it() {
    let runtime = rquickjs::AsyncRuntime::new().unwrap();
    runtime
        .set_loader(stdlib::resolver(), stdlib::loader())
        .await;
    let context = rquickjs::AsyncContext::full(&runtime).await.unwrap();
    context.async_with(async |ctx| {
        stdlib::init(&ctx).unwrap();
        Module::evaluate(ctx.clone(), "imports", r#"
            const failures = [];
            const same = (what, got, expected) => {
                if (got !== expected) failures.push(`${what}: ${got}, not ${expected}`);
            };
            const result = (format, data, algorithm, usage) => crypto.subtle.importKey(format, data, algorithm, true, [usage])
                .then((key) => key.type, (error) => `${error.name}: ${error.message}`);
            const refused = async (what, text, ...args) => {
                const got = await result(...args);
                if (!got.startsWith('DataError: ') || !got.includes(text)) failures.push(`${what}: ${got}, not a DataError with ${text}`);
            };
            const encoded = (length) => Buffer.alloc(length, 7).toString('base64').replaceAll('=', '');
            const oct = (length, alg) => ({ kty: 'oct', k: encoded(length), alg });

            // `alg` is optional; a wrong one is refused.
            for (const [name, usage] of [['CBC', 'encrypt'], ['CTR', 'encrypt'], ['GCM', 'encrypt'], ['KW', 'wrapKey']]) {
                const algorithm = { name: `AES-${name}` };
                for (const length of [16, 24, 32]) {
                    const alg = `A${length * 8}${name}`;
                    same(`${alg} without alg`, await result('jwk', { kty: 'oct', k: encoded(length) }, algorithm, usage), 'secret');
                    same(alg, await result('jwk', oct(length, alg), algorithm, usage), 'secret');
                    await refused(`${alg} for another length`, alg, 'jwk', oct(length, `A${length === 16 ? 256 : 128}${name}`), algorithm, usage);
                    await refused(`${alg} without its mode`, alg, 'jwk', oct(length, `A${length * 8}`), algorithm, usage);
                }
            }
            for (const [hash, alg] of [['SHA-1', 'HS1'], ['SHA-256', 'HS256'], ['SHA-384', 'HS384'], ['SHA-512', 'HS512']]) {
                const algorithm = { name: 'HMAC', hash };
                same(`${alg} without alg`, await result('jwk', { kty: 'oct', k: encoded(5) }, algorithm, 'sign'), 'secret');
                same(alg, await result('jwk', oct(5, alg), algorithm, 'sign'), 'secret');
                await refused(`${alg} for another hash`, alg, 'jwk', oct(5, alg === 'HS1' ? 'HS256' : 'HS1'), algorithm, 'sign');
            }

            // RSA-OAEP's name with SHA-1 has no suffix; earlier versions exported one.
            const oaep = (alg, hash) => crypto.subtle.importKey('jwk', { kty: 'RSA', n: encoded(256), e: 'AQAB', alg },
                { name: 'RSA-OAEP', hash }, true, ['encrypt']);
            for (const [alg, hash, exported] of [['RSA-OAEP', 'SHA-1'], ['RSA-OAEP-1', 'SHA-1', 'RSA-OAEP'], ['RSA-OAEP-256', 'SHA-256']]) {
                const got = await oaep(alg, hash).then((key) => crypto.subtle.exportKey('jwk', key)).then((jwk) => jwk.alg, String);
                same(`${alg} with ${hash}`, got, exported ?? alg);
            }
            same('RSA-OAEP with SHA-256', await oaep('RSA-OAEP', 'SHA-256').catch((error) => error.name), 'DataError');

            // An AES key has 16, 24 or 32 bytes: not 8208, whose bits are 128 modulo 65536.
            for (const length of [0, 15, 33, 8208]) {
                await refused(`AES raw ${length}`, '128, 192 or 256', 'raw', Buffer.alloc(length), { name: 'AES-GCM' }, 'encrypt');
                await refused(`AES jwk ${length}`, '128, 192 or 256', 'jwk', oct(length), { name: 'AES-GCM' }, 'encrypt');
            }

            // The text names the field.
            const ec = { name: 'ECDSA', namedCurve: 'P-256' }, rsa = { name: 'RSA-PSS', hash: 'SHA-256' };
            const missing = (field, data, algorithm, usage) =>
                refused(`${algorithm.name} without ${field}`, `'${field}'`, 'jwk', data, algorithm, usage);
            await missing('k', { kty: 'oct' }, { name: 'AES-GCM' }, 'encrypt');
            await missing('kty', { k: encoded(16) }, { name: 'HMAC', hash: 'SHA-256' }, 'sign');
            await missing('crv', { kty: 'EC' }, ec, 'verify');
            await missing('y', { kty: 'EC', crv: 'P-256', x: encoded(32) }, ec, 'verify');
            await missing('e', { kty: 'RSA', n: encoded(256) }, rsa, 'verify');
            await missing('x', { kty: 'OKP', crv: 'Ed25519' }, { name: 'Ed25519' }, 'verify');
            for (const field of ['k', 'alg']) {
                await refused(`${field} that is not a string`, `'${field}' parameter must be a string`,
                    'jwk', { ...oct(16, 'A128GCM'), [field]: 5 }, { name: 'AES-GCM' }, 'encrypt');
            }
            await refused('k that is not base64url', '', 'jwk', { kty: 'oct', k: '*' }, { name: 'AES-GCM' }, 'encrypt');
            // The ML algorithms need `alg`: `kty` is AKP for all of them.
            await missing('alg', { kty: 'AKP', pub: encoded(1312) }, { name: 'ML-DSA-44' }, 'verify');
            await missing('alg', { kty: 'AKP', pub: encoded(800) }, { name: 'ML-KEM-512' }, 'encapsulateKey');
            // A getter's own error stays.
            same('getter', await result('jwk', { kty: 'oct', get k() { throw RangeError('mine'); } }, { name: 'AES-GCM' }, 'encrypt'), 'RangeError: mine');

            // Bytes that are not a key.
            const x25519 = Buffer.from('302e020100300506032b656e04220421' + '07'.repeat(32), 'hex');
            await refused('X25519 pkcs8', '', 'pkcs8', x25519, { name: 'X25519' }, 'deriveBits');
            for (const bytes of [Buffer.alloc(0), Buffer.from([1, 2, 3]), Buffer.alloc(300, 0x30)]) {
                for (const name of ['RSASSA-PKCS1-v1_5', 'RSA-PSS', 'RSA-OAEP']) {
                    const algorithm = { name, hash: 'SHA-256' }, oaep = name === 'RSA-OAEP';
                    await refused(`${name} pkcs8`, '', 'pkcs8', bytes, algorithm, oaep ? 'decrypt' : 'sign');
                    await refused(`${name} spki`, '', 'spki', bytes, algorithm, oaep ? 'encrypt' : 'verify');
                }
            }

            if (failures.length) throw Error(`\n${failures.join('\n')}`);
        "#).unwrap().into_future::<()>().await.catch(&ctx).unwrap();
    }).await;
}

/// `buffer.copy` within one buffer moves the bytes as if through a copy of them.
#[test]
fn copies_may_overlap() {
    evaluate(
        r#"
        import { Buffer } from 'buffer';
        for (const size of [8, 64, 4096]) {
            const bytes = Array.from({ length: size }, (_, i) => i * 31 & 255);
            for (const [to, from] of [[0, 1], [1, 0], [0, size / 2], [size / 2 - 1, 0], [0, 0]]) {
                const buffer = Buffer.from(bytes);
                const expected = new Uint8Array(bytes);
                const count = Math.min(size - to, size - from);
                expected.set(bytes.slice(from, from + count), to);
                const copied = buffer.copy(buffer, to, from);
                if (copied !== count || buffer.join() !== expected.join())
                    throw Error(`${size}: ${from} to ${to}, ${copied}`);
            }
        }
    "#,
    );
}
