//! Substrings longer than 1024 bytes are slices that point into their parent string. Used as a
//! property name, a slice becomes the atom itself (`sys` patch `0065`) and keeps its parent alive
//! until the atom goes.

use rquickjs_core::{CatchResultExt, Context, Runtime};

/// Runs `body` in a function many times over and checks that nothing it made is left.
fn check(name: &str, body: &str) {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    let left_after = |runs: usize| {
        context.with(|ctx| {
            ctx.eval::<(), _>(format!(
                "for (let run = 0; run < {runs}; run++) (() => {{
                     // Not the same characters in each run: nothing is found from the run before.
                     const text = `run${{run}}-` + 'abcdefghij'.repeat(1000);
                     const assert = ok => {{ if (!ok) throw new Error('wrong result') }};
                     {body}
                 }})()"
            ))
            .catch(&ctx)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        });
        runtime.run_gc();
        let usage = runtime.memory_usage();
        (usage.malloc_count, usage.malloc_size)
    };
    left_after(4);
    let few = left_after(4);
    let many = left_after(64);
    assert_eq!(few.0, many.0, "{name}: blocks left behind");
    assert!(
        many.1 < few.1 + 8192,
        "{name}: a parent string was left behind, {few:?} {many:?}"
    );
}

#[test]
fn slice_atoms_release_their_parent() {
    check(
        "property name",
        "const o = {}; const k = text.slice(1, 5000); o[k] = 1;
         assert(o[k] === 1 && o[text.slice(1, 5000)] === 1 && Object.keys(o)[0] === k);",
    );
    check(
        "deleted property",
        "const o = {}; o[text.slice(1, 5000)] = 1; o[text.slice(2, 5000)] = 2;
         delete o[text.slice(1, 5000)];
         assert(Object.keys(o).length === 1 && o[text.slice(2, 5000)] === 2);",
    );
    check(
        "failed lookup",
        "assert(!(text.slice(1, 5000) in {})); assert({}[text.slice(3, 5000)] === undefined);",
    );
    check(
        "symbols",
        "const k = text.slice(1, 5000);
         assert(Symbol(k).description === k);
         assert(Symbol.keyFor(Symbol.for(k)) === k);
         const o = { [k]: 1, [Symbol(k)]: 2 }; assert(o[k] === 1);",
    );
    check(
        "wide characters",
        "const wide = '\u{431}' + text; const k = wide.slice(0, 5000); const o = { [k]: 1 };
         assert(o[k] === 1 && Object.keys(o)[0] === k && o[wide.slice(0, 5000)] === 1);",
    );
}

/// The parent may be an atom as well, and either of them may go first.
#[test]
fn slice_atoms_of_an_atom() {
    check(
        "slice first",
        "const o = { [text]: 0 }; const s = {}; s[text.slice(1, 5000)] = 1;
         delete s[text.slice(1, 5000)]; assert(o[text] === 0);",
    );
    check(
        "parent first",
        "const o = { [text]: 0 }; const s = {}; s[text.slice(1, 5000)] = 1;
         delete o[text]; assert(s[text.slice(1, 5000)] === 1);",
    );
    check(
        "slice of a slice",
        "const outer = text.slice(1, 8000); const o = { [outer]: 0 };
         const s = { [outer.slice(1, 5000)]: 1 };
         assert(s[text.slice(2, 5001)] === 1 && o[text.slice(1, 8000)] === 0);",
    );
}

/// Only the atom keeps the parent, whose other references are gone.
#[test]
fn slice_atoms_outlive_the_variables() {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        ctx.eval::<(), _>(
            "globalThis.o = {};
             for (let i = 0; i < 20; i++) o[(i + 'pqr'.repeat(2000)).slice(0, 3000)] = i;",
        )
        .unwrap();
    });
    runtime.run_gc();
    context.with(|ctx| {
        let ok: bool = ctx
            .eval(
                "let ok = Object.keys(o).length === 20;
                 for (const [k, v] of Object.entries(o))
                     ok &&= k === (v + 'pqr'.repeat(2000)).slice(0, 3000) && k.length === 3000
                         && parseInt(k) === v && JSON.parse(JSON.stringify({ [k]: v }))[k] === v;
                 ok",
            )
            .catch(&ctx)
            .unwrap();
        assert!(ok);
    });
}

/// Many long names from one text share its characters, and stay found.
#[test]
fn slice_atoms_are_not_copies() {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    let size = || runtime.memory_usage().malloc_size;
    let eval = |source: &str| {
        assert!(context.with(|ctx| ctx.eval::<bool, _>(source).catch(&ctx).unwrap()));
    };
    eval("globalThis.text = 'abcdefghij'.repeat(10000); globalThis.o = {}; true");
    let before = size();
    eval("for (let i = 0; i < 100; i++) o[text.slice(i, 50000 + 2 * i)] = i; true");
    let grown = size() - before;
    assert!(grown < 100 * 1000, "100 names of 50 KB took {grown} bytes");
    eval("Object.keys(o).every((k, i) => o[text.slice(i, 50000 + 2 * i)] === i && k.length === 50000 + i)");
}
