//! A `Map` or `Set` works with the methods of another context of its runtime.
//!
//! Every context has its own hash seed, and a built-in function runs in the context it was made in.

use rquickjs_core::{CatchResultExt, Context, Object, Persistent, Runtime};

/// Runs `body` in one context, with the collections of another as `foreign`.
fn with_foreign(body: &str) {
    let runtime = Runtime::new().unwrap();
    let owner = Context::full(&runtime).unwrap();
    let caller = Context::full(&runtime).unwrap();
    let foreign = owner.with(|ctx| {
        let object: Object = ctx
            .eval(
                r#"
                globalThis.families = {
                    string: i => "key" + i,
                    long: i => "x".repeat(5000) + i + "y".repeat(5000),
                    integer: i => i,
                    // evenly spaced keys that the plain hashes put in few buckets
                    spaced: i => 1.7e9 + i * 8225,
                    fraction: i => i + 0.5,
                    bigint: i => BigInt(i),
                    hugeBigint: i => (1n << 80n) + BigInt(i),
                    object: i => ({ i }),
                    symbol: i => Symbol(i),
                    single: i => [null, undefined, true, false][i],
                };
                globalThis.cases = [];
                for (const name in families) {
                    for (const size of name === "single" ? [4] : [1, 4, 5, 100, 1000]) {
                        const keys = Array.from({ length: size }, (_, i) => families[name](i));
                        const more = name === "single" ? [] :
                            Array.from({ length: size * 3 }, (_, i) => families[name](size + i));
                        const weak = name === "object" || name === "symbol";
                        cases.push({
                            name: name + " " + size,
                            keys,
                            more,
                            map: new Map(keys.map((key, i) => [key, i])),
                            set: new Set(keys),
                            weakMap: weak ? new WeakMap(keys.map((key, i) => [key, i])) : null,
                            weakSet: weak ? new WeakSet(keys) : null,
                        });
                    }
                }
                ({
                    cases,
                    // the same questions, asked by the methods of the owner
                    get: (map, key) => map.get(key),
                    has: (set, key) => set.has(key),
                })
                "#,
            )
            .catch(&ctx)
            .unwrap_or_else(|error| panic!("{error}"));
        Persistent::save(&ctx, object)
    });
    caller.with(|ctx| {
        let foreign = foreign.restore(&ctx).unwrap();
        ctx.globals().set("foreign", foreign).unwrap();
        let source = format!(
            r#"
            const check = (ok, what) => {{ if (!ok) throw new Error(what); }};
            const call = (type, method, self, ...args) =>
                type.prototype[method].call(self, ...args);
            for (const c of foreign.cases) {{
                check(!(c.map instanceof Map), "the collections are of this context");
                {body}
            }}
            "#
        );
        ctx.eval::<(), _>(source)
            .catch(&ctx)
            .unwrap_or_else(|error| panic!("{error}"));
    });
}

#[test]
fn foreign_methods_find_the_keys() {
    with_foreign(
        r#"
        c.keys.forEach((key, i) => {
            check(call(Map, "get", c.map, key) === i, `Map.get: ${c.name}`);
            check(call(Map, "has", c.map, key), `Map.has: ${c.name}`);
            check(call(Map, "getOrInsert", c.map, key, -1) === i, `Map.getOrInsert: ${c.name}`);
            check(call(Set, "has", c.set, key), `Set.has: ${c.name}`);
        });
        "#,
    );
}

#[test]
fn foreign_methods_add_no_duplicates() {
    with_foreign(
        r#"
        c.keys.forEach((key, i) => {
            call(Map, "set", c.map, key, -i);
            call(Set, "add", c.set, key);
        });
        check(c.map.size === c.keys.length, `Map.set: ${c.name}`);
        check(c.set.size === c.keys.length, `Set.add: ${c.name}`);
        c.keys.forEach((key, i) =>
            check(foreign.get(c.map, key) === -i, `the owner reads: ${c.name}`));
        "#,
    );
}

/// Every record moves to a new bucket when the table grows.
#[test]
fn the_owner_finds_the_keys_after_a_foreign_growth() {
    with_foreign(
        r#"
        c.more.forEach((key, i) => {
            call(Map, "set", c.map, key, c.keys.length + i);
            call(Set, "add", c.set, key);
        });
        [...c.keys, ...c.more].forEach((key, i) => {
            check(foreign.get(c.map, key) === i, `Map: ${c.name}`);
            check(foreign.has(c.set, key), `Set: ${c.name}`);
        });
        "#,
    );
}

#[test]
fn foreign_methods_delete_the_keys() {
    with_foreign(
        r#"
        for (const key of c.keys) {
            check(call(Map, "delete", c.map, key), `Map.delete: ${c.name}`);
            check(call(Set, "delete", c.set, key), `Set.delete: ${c.name}`);
            check(!foreign.has(c.map, key) && !foreign.has(c.set, key), `deleted: ${c.name}`);
        }
        check(c.map.size === 0 && c.set.size === 0, `empty: ${c.name}`);
        "#,
    );
}

#[test]
fn set_operations_take_foreign_sets() {
    with_foreign(
        r#"
        const own = new Set(c.keys), size = c.keys.length;
        for (const [a, b] of [[own, c.set], [c.set, own], [c.set, c.set]]) {
            check(call(Set, "union", a, b).size === size, `union: ${c.name}`);
            check(call(Set, "intersection", a, b).size === size, `intersection: ${c.name}`);
            check(call(Set, "difference", a, b).size === 0, `difference: ${c.name}`);
            check(call(Set, "symmetricDifference", a, b).size === 0,
                `symmetricDifference: ${c.name}`);
            check(call(Set, "isSubsetOf", a, b), `isSubsetOf: ${c.name}`);
            check(call(Set, "isSupersetOf", a, b), `isSupersetOf: ${c.name}`);
            check(!call(Set, "isDisjointFrom", a, b), `isDisjointFrom: ${c.name}`);
        }
        // the smaller set is walked, and its keys are looked up in the larger one
        const last = new Set([c.keys[size - 1]]);
        for (const [a, b] of [[last, c.set], [c.set, last]]) {
            check(call(Set, "intersection", a, b).size === 1, `intersection with 1: ${c.name}`);
            check(!call(Set, "isDisjointFrom", a, b), `isDisjointFrom 1: ${c.name}`);
            check(call(Set, "difference", a, b).size === (a === last ? 0 : size - 1),
                `difference with 1: ${c.name}`);
        }
        "#,
    );
}

#[test]
fn foreign_methods_work_on_weak_collections() {
    with_foreign(
        r#"
        if (!c.weakMap) continue;
        c.keys.forEach((key, i) => {
            check(call(WeakMap, "get", c.weakMap, key) === i, `WeakMap.get: ${c.name}`);
            check(call(WeakSet, "has", c.weakSet, key), `WeakSet.has: ${c.name}`);
        });
        c.more.forEach((key, i) => {
            call(WeakMap, "set", c.weakMap, key, c.keys.length + i);
            call(WeakSet, "add", c.weakSet, key);
        });
        [...c.keys, ...c.more].forEach((key, i) => {
            check(foreign.get(c.weakMap, key) === i, `the owner reads: ${c.name}`);
            check(foreign.has(c.weakSet, key), `the owner reads: ${c.name}`);
        });
        for (const key of c.keys) {
            check(call(WeakMap, "delete", c.weakMap, key), `WeakMap.delete: ${c.name}`);
            check(call(WeakSet, "delete", c.weakSet, key), `WeakSet.delete: ${c.name}`);
            check(!foreign.has(c.weakMap, key), `deleted: ${c.name}`);
        }
        "#,
    );
}
