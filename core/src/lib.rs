//! # High-level bindings to QuickJS
//!
//! The `rquickjs` crate provides safe high-level bindings to the [QuickJS](https://bellard.org/quickjs/) JavaScript engine.
//! This crate is heavily inspired by the [rlua](https://crates.io/crates/rlua) crate.

#![allow(unknown_lints)]
#![allow(clippy::needless_lifetimes)]
#![allow(clippy::uninlined_format_args)]
#![allow(mismatched_lifetime_syntaxes)]
#![cfg_attr(feature = "doc-cfg", feature(doc_cfg))]
#![allow(clippy::doc_lazy_continuation)]
#![cfg_attr(not(test), no_std)]

#[doc(hidden)]
pub extern crate alloc;

#[cfg(any(feature = "std", test))]
extern crate std;

pub(crate) use alloc::string::String as StdString;
pub(crate) use core::result::Result as StdResult;

mod js_lifetime;
pub mod markers;
mod persistent;
mod result;
mod safe_ref;
mod util;
mod value;
pub(crate) use safe_ref::*;
pub mod runtime;
pub use runtime::Runtime;
pub mod context;
pub use context::{Context, Ctx};
pub mod class;
pub use class::Class;
pub use js_lifetime::JsLifetime;
pub use persistent::Persistent;
pub use result::{CatchResultExt, CaughtError, CaughtResult, Error, Result, ThrowResultExt};
pub use value::{
    array, atom, convert, function, module, object, promise, proxy, Array, Atom, BigInt, CString,
    Coerced, Constructor, Exception, Filter, FromAtom, FromIteratorJs, FromJs, Function, IntoAtom,
    IntoJs, IteratorJs, Module, Null, Object, Promise, Proxy, String, Symbol, Type, Undefined,
    Value, WriteOptions, WriteOptionsEndianness,
};

pub mod allocator;
#[cfg(feature = "loader")]
#[cfg_attr(feature = "doc-cfg", doc(cfg(feature = "loader")))]
pub mod loader;

#[cfg(feature = "futures")]
#[cfg_attr(feature = "doc-cfg", doc(cfg(feature = "futures")))]
pub use context::AsyncContext;
#[cfg(feature = "multi-ctx")]
pub use context::MultiWith;
#[cfg(feature = "futures")]
#[cfg_attr(feature = "doc-cfg", doc(cfg(feature = "futures")))]
pub use runtime::AsyncRuntime;
pub use value::{
    ArrayBuffer, ArrayBufferSource, Iterable, IterableFn, JsIterator, TypedArray, U8Clamped,
};

//#[doc(hidden)]
pub mod qjs {
    //! Native low-level bindings
    pub use rquickjs_sys::*;
}

#[cfg(feature = "phf")]
#[doc(hidden)]
pub mod phf {
    pub use phf::*;
}

pub mod prelude {
    //! A group of often used types.
    #[cfg(feature = "multi-ctx")]
    pub use crate::context::MultiWith;
    pub use crate::{
        context::Ctx,
        convert::{Coerced, FromAtom, FromIteratorJs, FromJs, IntoAtom, IntoJs, IteratorJs, List},
        function::{
            Exhaustive, Flat, Func, FuncArg, IntoArg, IntoArgs, MutFn, OnceFn, Opt, Rest, This,
        },
        result::{CatchResultExt, ThrowResultExt},
        JsLifetime,
    };
    #[cfg(feature = "futures")]
    #[cfg_attr(feature = "doc-cfg", doc(cfg(feature = "futures")))]
    pub use crate::{
        function::Async,
        promise::{Promise, Promised},
    };
}

#[cfg(test)]
pub(crate) fn test_with<F, R>(func: F) -> R
where
    F: FnOnce(Ctx) -> R,
{
    let rt = Runtime::new().unwrap();
    let ctx = Context::full(&rt).unwrap();
    ctx.with(func)
}

mod deprecated_features {
    #[cfg(feature = "properties")]
    #[allow(unused_imports)]
    use properties as _;
    #[cfg(feature = "properties")]
    #[deprecated(
        note = "The rquickjs crate feature `properties` is deprecated, the functionality it provided is now enabled by default.
To remove this warning remove the use of the feature when specifying the dependency."
    )]
    mod properties {}

    #[cfg(feature = "array-buffer")]
    #[allow(unused_imports)]
    use array_buffer as _;
    #[cfg(feature = "array-buffer")]
    #[deprecated(
        note = "The rquickjs crate feature `array-buffer` is deprecated, the functionality it provided is now enabled by default.
To remove this warning remove the use of the feature when specifying the dependency."
    )]
    mod array_buffer {}

    #[cfg(feature = "classes")]
    #[allow(unused_imports)]
    use classes as _;
    #[cfg(feature = "classes")]
    #[deprecated(
        note = "The rquickjs crate feature `classes` is deprecated, the functionality it provided is now enabled by default.
To remove this warning remove the use of the feature when specifying the dependency."
    )]
    mod classes {}

    #[cfg(feature = "allocator")]
    #[allow(unused_imports)]
    use allocator as _;
    #[cfg(feature = "allocator")]
    #[deprecated(
        note = "The rquickjs crate feature `allocator` is deprecated, the functionality it provided is now enabled by default.
To remove this warning remove the use of the feature when specifying the dependency."
    )]
    mod allocator {}
}

#[cfg(test)]
mod map_keys {
    use crate::test_with;

    // The bucket of a key depends on its type and on the size of the table.
    // Every key family must be found at every size, equal keys must meet, and
    // deletes must unlink the right record.
    #[test]
    fn every_key_family_is_found_at_every_table_size() {
        test_with(|ctx| {
            let ok: bool = ctx
                .eval(
                    r#"
                    const check = (what, cond) => { if (!cond) throw new Error(what); };
                    const n = 5000;
                    const ints = new Map();
                    for (let i = 0; i < n; i++) ints.set(i, i);
                    for (let i = 0; i < n; i++) check("int " + i, ints.get(i) === i);
                    check("-0", ints.get(-0) === 0);
                    check("1.0", ints.get(1.0) === 1);
                    ints.set(NaN, "nan");
                    check("NaN", ints.get(0 / 0) === "nan");
                    check("size", ints.size === n + 1);
                    for (let i = 0; i < n; i += 2) ints.delete(i);
                    for (let i = 0; i < n; i++) check("deleted " + i, ints.has(i) === (i % 2 === 1));

                    // An integer meets itself computed as a double.
                    const asDouble = new Float64Array(1);
                    for (const base of [0, 5000, 300000, 2 ** 20, 2 ** 16 - n / 2, -(2 ** 16) - n / 2, 2 ** 31 - n, -n]) {
                        const m = new Map();
                        for (let i = base; i < base + n; i++) m.set(i, i);
                        for (let i = base; i < base + n; i++) {
                            asDouble[0] = i;
                            check("as double " + i, m.get(asDouble[0]) === i && m.get(i / 4 * 4) === i);
                        }
                        check("absent", !m.has(base - 1) && !m.has(base + n) && !m.has(base + 0.25));
                        const doubles = new Set();
                        for (let i = base; i < base + n; i++) {
                            asDouble[0] = i;
                            doubles.add(asDouble[0]);
                            check("as int " + i, doubles.has(i) && doubles.add(i).size === i - base + 1);
                        }
                    }

                    // All earlier keys are still found each time the table grows.
                    // The hash of small integers, objects and symbols changes at 16
                    // buckets. The family around 2 ** 16 has integers on both sides
                    // of the limit for small ones, and so has the negative one.
                    const pool = Array.from({ length: 300 }, (_, i) => i % 2 ? { i } : Symbol(i));
                    const families = [
                        i => i, i => i + 0.5, i => 1.79e12 + i, i => BigInt(i), i => pool[i],
                        i => 2 ** 53 + 2 * i, i => 1.7e12 + i * 86400000, i => "k" + i,
                        i => 1790000000000000000n + BigInt(i) * 4194304n, i => i % 2 ? i : i + 0.5,
                        i => 2 ** 16 - 150 + i, i => 150 - 2 ** 16 - i, i => 65500 + i / 4, i => i * 38, i => 1.7e9 + i * 41, i => i % 3 ? i * 38 : pool[i],
                        i => i % 2 ? i : "k" + i, i => [i, i + 0.5, "k" + i, BigInt(i), pool[i]][i % 5],
                    ];
                    for (const key of families) {
                        const m = new Map();
                        for (let i = 0; i < 300; i++) {
                            m.set(key(i), i);
                            for (let j = 0; j <= i; j++) check("growing " + i + " " + j, m.get(key(j)) === j);
                        }
                        check("growing size", m.size === 300);
                    }

                    // A map that was emptied keeps its table. Every family follows every other one, after clear()
                    // and after deletes, also while an iterator holds a record.
                    for (const before of families) {
                        const m = new Map();
                        for (const after of families) {
                            for (const empty of [() => m.clear(), () => { for (const k of m.keys()) m.delete(k); }]) {
                                for (let i = 0; i < 70; i++) m.set(before(i), -1);
                                const held = m.keys();
                                held.next();
                                empty();
                                check("emptied", m.size === 0 && !m.has(before(0)) && !m.has(after(1)));
                                for (let i = 0; i < 70; i++) {
                                    m.set(after(i), i);
                                    check("refill " + i, m.get(after(0)) === 0 && m.get(after(i)) === i);
                                }
                                for (let i = 0; i < 70; i++) check("refilled " + i, m.get(after(i)) === i);
                                check("refilled size", m.size === 70 && [...m.values()].every((v, i) => v === i));
                                check("held iterator", held.next().value === after(0));
                                empty();
                            }
                        }
                    }

                    const doubles = new Set();
                    for (let i = 0; i < n; i++) doubles.add(i + 0.5);
                    for (let i = 0; i < n; i++) check("double " + i, doubles.has(i + 0.5));
                    // Fractions that share buckets unevenly in a large table, and
                    // whole numbers between them.
                    for (const [start, step] of [[1083.375, 0.1], [0.25, 1.5], [450600, 0.25]]) {
                        const m = new Map();
                        for (let i = 0; i < 9000; i++) m.set(start + i * step, i);
                        for (let i = 0; i < 9000; i++) check("fraction " + i, m.get(start + i * step) === i);
                        check("no fraction", m.size === 9000 && !m.has(start - step) && !m.has(start + step / 2));
                    }
                    check("big", new Map([[2 ** 53 + 2, 1]]).get(2 ** 53 + 2) === 1);
                    check("bigint", new Map([[10n ** 30n, 1]]).get(10n ** 30n) === 1);

                    // A few keys that share a bucket in a small table.
                    const plain = [null, undefined, true, false, 0, "", NaN];
                    const few = new Map();
                    for (const [i, key] of plain.entries()) {
                        check("not there yet " + i, !few.has(key));
                        few.set(key, i);
                    }
                    for (const [i, key] of plain.entries()) check("plain " + i, few.get(key) === i);

                    // A string still in pieces is the same key as the flat one.
                    for (const [l, r] of [["a", "b"], ["a", "键"]]) {
                        const rope = l.repeat(9000) + r.repeat(9000);
                        const flat = [l.repeat(9000), r.repeat(9000)].join("");
                        // Other keys, so that there is more than one bucket.
                        const others = Array.from({ length: 500 }, (_, i) => ["k" + i, 0]);
                        const m = new Map([...others, [rope, 1]]);
                        check("rope found by flat", m.get(flat) === 1);
                        check("one entry", m.set(flat, 2).size === 501);
                        const n = new Map([...others, [flat, 1]]);
                        check("flat found by rope", n.has(l.repeat(9000) + r.repeat(9000)));
                    }

                    const objects = [];
                    const byObject = new Map();
                    const weak = new WeakMap();
                    for (let i = 0; i < n; i++) {
                        const o = { i };
                        objects.push(o);
                        byObject.set(o, i);
                        weak.set(o, i);
                    }
                    for (let i = 0; i < n; i++) {
                        check("object " + i, byObject.get(objects[i]) === i);
                        check("weak " + i, weak.get(objects[i]) === i);
                    }
                    check("fresh object", !byObject.has({ i: 0 }));
                    for (let i = 0; i < n; i += 3) byObject.delete(objects[i]);
                    for (let i = 0; i < n; i++) check("object deleted " + i, byObject.has(objects[i]) === (i % 3 !== 0));

                    // A bucket notes the kinds of its keys. Unlinking a record from its
                    // start, middle or end must not lose the others.
                    const mixed = i => [objects[i], i, "k" + i, i + 0.5, BigInt(i), 1.7e12 + i * 86400000][i % 6];
                    for (let gone = 0; gone < 6; gone++) {
                        for (const backwards of [false, true]) {
                            const m = new Map();
                            for (let i = 0; i < 3000; i++) m.set(mixed(i), i);
                            for (let j = 0; j < 3000; j++) {
                                const i = backwards ? 2999 - j : j;
                                if (i % 6 === gone) check("delete mixed " + i, m.delete(mixed(i)));
                            }
                            for (let i = 0; i < 3000; i++)
                                check("mixed " + gone + " " + i, m.get(mixed(i)) === (i % 6 === gone ? undefined : i));
                            for (let i = gone; i < 3000; i += 6) m.set(mixed(i), i);
                            for (let i = 0; i < 3000; i++) check("mixed again " + i, m.get(mixed(i)) === i);
                        }
                    }

                    const symbols = [];
                    const bySymbol = new Map();
                    for (let i = 0; i < n; i++) {
                        const s = Symbol(i);
                        symbols.push(s);
                        bySymbol.set(s, i);
                    }
                    for (let i = 0; i < n; i++) check("symbol " + i, bySymbol.get(symbols[i]) === i);
                    check("registered symbol", new Map([[Symbol.for("k"), 1]]).get(Symbol.for("k")) === 1);

                    const order = [...new Map([[3, 0], [1, 0], [2, 0]]).keys()].join();
                    check("insertion order", order === "3,1,2");
                    true
                    "#,
                )
                .unwrap();
            assert!(ok);
        });
    }
}
