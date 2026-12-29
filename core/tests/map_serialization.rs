//! `JS_WriteObject` and `JS_ReadObject` round trips of a `Map` or `Set` with deleted entries.
//!
//! An iterator keeps the record it stands on after the entry is deleted. The writer must leave such
//! records out, as the entry count in front of them does (sys patch `0069`).

use rquickjs_core::{qjs, CatchResultExt, Context, Ctx, Runtime, Value};

/// Serializes `value` with the given write flags and reads it back with the matching read flags.
fn round_trip<'js>(ctx: &Ctx<'js>, value: &Value<'js>, write: u32, read: u32) -> Value<'js> {
    unsafe {
        let mut len = 0;
        let bytes =
            qjs::JS_WriteObject(ctx.as_raw().as_ptr(), &mut len, value.as_raw(), write as _);
        assert!(!bytes.is_null(), "write failed: {:?}", ctx.catch());
        let copy = qjs::JS_ReadObject(ctx.as_raw().as_ptr(), bytes, len, read as _);
        qjs::js_free(ctx.as_raw().as_ptr(), bytes.cast());
        assert!(!qjs::JS_IsException(copy), "read failed: {:?}", ctx.catch());
        Value::from_raw(ctx.clone(), copy)
    }
}

/// Evaluates `setup`, which must assign `value`, and checks that a copy of `value` shows the same
/// entries. The value sits in an array in front of a marker, which is lost when the reader stops at
/// the wrong place.
fn check(setup: &str, expected: &str) {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        let value: Value = ctx
            .eval(format!("var value; {setup}; [value, 'end']"))
            .catch(&ctx)
            .unwrap();
        for (write, read) in [
            (0, 0),
            (qjs::JS_WRITE_OBJ_REFERENCE, qjs::JS_READ_OBJ_REFERENCE),
        ] {
            let copy = round_trip(&ctx, &value, write, read);
            ctx.globals().set("copy", copy).unwrap();
            let shown: String = ctx
                .eval("JSON.stringify([copy[0].size, [...copy[0]], copy.slice(1)])")
                .catch(&ctx)
                .unwrap();
            assert_eq!(shown, expected, "{setup} (write flags {write})");
        }
    });
}

#[test]
fn map_with_the_iterated_entry_deleted() {
    check(
        "value = new Map([['a', 1], ['b', 2], ['c', 3]]);
         var iterator = value.entries(); iterator.next(); value.delete('a')",
        r#"[2,[["b",2],["c",3]],["end"]]"#,
    );
}

#[test]
fn set_with_the_iterated_entry_deleted() {
    check(
        "value = new Set(['a', 'b', 'c']);
         var iterator = value.values(); iterator.next(); value.delete('a')",
        r#"[2,["b","c"],["end"]]"#,
    );
}

#[test]
fn several_iterators_on_deleted_entries() {
    let iterators = "var iterators = [1, 2, 3].map(n => {
             const iterator = value.keys();
             while (n--) iterator.next();
             return iterator;
         });
         value.delete('a'); value.delete('c')";
    check(
        &format!("value = new Map([['a', 1], ['b', 2], ['c', 3]]); {iterators}"),
        r#"[1,[["b",2]],["end"]]"#,
    );
    check(
        &format!("value = new Set(['a', 'b', 'c']); {iterators}"),
        r#"[1,["b"],["end"]]"#,
    );
}

#[test]
fn cleared_while_iterated() {
    check(
        "value = new Map([['a', 1], ['b', 2]]);
         var iterator = value.keys(); iterator.next(); value.clear(); value.set('c', 3)",
        r#"[1,[["c",3]],["end"]]"#,
    );
    check(
        "value = new Set(['a', 'b']);
         var iterator = value.keys(); iterator.next(); value.clear()",
        r#"[0,[],["end"]]"#,
    );
}

/// A key or value that is really `undefined` is not a deleted entry.
#[test]
fn undefined_entries_are_kept() {
    check(
        "value = new Map([['a', 1], [undefined, undefined], ['b', undefined]]);
         var iterator = value.keys(); iterator.next(); value.delete('a')",
        r#"[2,[[null,null],["b",null]],["end"]]"#,
    );
    check(
        "value = new Set(['a', undefined]);
         var iterator = value.keys(); iterator.next(); value.delete('a')",
        r#"[1,[null],["end"]]"#,
    );
}
