//! `JS_WriteObject` of values that run script while they are written.
//!
//! The writer reads array elements, so a hole can call a getter of `Array.prototype`, and an
//! element can be a getter itself. Such a getter can change what is being written. The copy must
//! then be one the reader understands, or the write must throw (sys patch `0067`).

use rquickjs_core::{qjs, CatchResultExt, Context, Ctx, Runtime, Value};

/// Names a getter for hole 0 of every array, and a helper that makes many new values.
const PRELUDE: &str = "
    var value, copy;
    function onHole(get) {
        Object.defineProperty(Array.prototype, 0, { get, configurable: true });
    }
    function churn() {
        globalThis.junk = {};
        for (let i = 0; i < 200; i++) junk['j' + i] = [{ ['junk' + i]: 'text' + i }, new Map([[i, [i]]])];
    }
";

/// Runs `setup`, which must assign `value`, writes and reads `value`, and returns
/// `JSON.stringify(show)` or the message of the error.
fn copy(ctx: &Ctx<'_>, setup: &str, show: &str, write: u32, read: u32) -> String {
    ctx.eval::<(), _>(format!("{PRELUDE} {setup}; undefined"))
        .catch(ctx)
        .unwrap();
    let value: Value = ctx.globals().get("value").unwrap();
    unsafe {
        let mut len = 0;
        let bytes =
            qjs::JS_WriteObject(ctx.as_raw().as_ptr(), &mut len, value.as_raw(), write as _);
        drop(value);
        ctx.eval::<(), _>("delete Array.prototype[0]; Error.prepareStackTrace = undefined")
            .unwrap_or(());
        if bytes.is_null() {
            let error = ctx.catch();
            return error
                .as_exception()
                .and_then(|error| error.message())
                .unwrap_or_default();
        }
        let copy = qjs::JS_ReadObject(ctx.as_raw().as_ptr(), bytes, len, read as _);
        qjs::js_free(ctx.as_raw().as_ptr(), bytes.cast());
        assert!(!qjs::JS_IsException(copy), "read failed: {:?}", ctx.catch());
        ctx.globals()
            .set("copy", Value::from_raw(ctx.clone(), copy))
            .unwrap();
    }
    ctx.eval(format!("JSON.stringify({show})"))
        .catch(ctx)
        .unwrap()
}

fn with_context(test: impl FnOnce(Ctx<'_>)) {
    let runtime = Runtime::new().unwrap();
    Context::full(&runtime).unwrap().with(test);
}

/// Checks `setup` without and with object references.
fn check(setup: &str, show: &str, expected: &str) {
    for (write, read) in [
        (0, 0),
        (qjs::JS_WRITE_OBJ_REFERENCE, qjs::JS_READ_OBJ_REFERENCE),
    ] {
        with_context(|ctx| {
            let shown = copy(&ctx, setup, show, write, read);
            assert_eq!(shown, expected, "{setup} (write flags {write})");
        });
    }
}

const MAP_CHANGED: &str = "Map changed while it was written";
const SET_CHANGED: &str = "Set changed while it was written";
const OBJECT_CHANGED: &str = "object changed while it was written";

#[test]
fn holes_and_getters_are_read() {
    check(
        "value = { a: [, 1, , 2], b: [,], c: 3 }; delete value.b; value.d = [[, 4]]",
        "copy",
        r#"{"a":[null,1,null,2],"c":3,"d":[[null,4]]}"#,
    );
    check(
        "value = { a: [, 1], b: 2 }; onHole(() => 'hole')",
        "copy",
        r#"{"a":["hole",1],"b":2}"#,
    );
    check(
        "value = [1, 2]; Object.defineProperty(value, 1, { get() { return this[0] + 1 } })",
        "copy",
        "[1,2]",
    );
    check(
        "value = [, 1]; Object.setPrototypeOf(value, new Proxy([], { get: (_, key) => 'p' + key }))",
        "copy",
        r#"["p0",1]"#,
    );
    check(
        "value = [, 1]; Object.setPrototypeOf(value, ['inherited'])",
        "copy",
        r#"["inherited",1]"#,
    );
}

/// The entry being written is complete in the copy even if it is deleted meanwhile.
#[test]
fn map_entry_deleted_while_its_value_is_written() {
    check(
        "value = new Map([['a', [, 1]], ['b', 2]]);
         onHole(() => { value.delete('a'); churn(); return 0 })",
        "[...copy]",
        r#"[["a",[0,1]],["b",2]]"#,
    );
    check(
        "value = new Map([['a', [, 1]], ['b', 2]]);
         onHole(() => { value.set('a', 'other'); churn(); return 0 })",
        "[...copy]",
        r#"[["a",[0,1]],["b",2]]"#,
    );
}

#[test]
fn map_changed_while_it_is_written() {
    for change in [
        "value.set('c', 3)",
        "value.delete('b')",
        "value.clear()",
        "value.delete('a'); value.set('c', 3)",
        // Never ends if the writer follows the new entries.
        "value.set({}, [, 1])",
    ] {
        check(
            &format!(
                "value = new Map([['a', [, 1]], ['b', 2]]);
                 onHole(() => {{ {change}; churn(); return 0 }})"
            ),
            "[...copy]",
            MAP_CHANGED,
        );
    }
    check(
        "var key = [, 1]; value = new Map([[key, 'value'], ['b', 2]]);
         onHole(() => { value.delete(key); key = null; churn(); return 0 })",
        "[...copy]",
        MAP_CHANGED,
    );
}

#[test]
fn set_changed_while_it_is_written() {
    check(
        "var entry = [, 1]; value = new Set([entry, 'b']);
         onHole(() => { value.delete(entry); entry = null; churn(); return 0 })",
        "[...copy]",
        r#"[[0,1],"b"]"#,
    );
    for change in ["value.add('c')", "value.delete('b')", "value.clear()"] {
        check(
            &format!(
                "value = new Set([[, 1], 'b']); onHole(() => {{ {change}; churn(); return 0 }})"
            ),
            "[...copy]",
            SET_CHANGED,
        );
    }
}

#[test]
fn object_changed_while_it_is_written() {
    // `delete value.gone` gives the object a shape of its own, which changes in place.
    for own_shape in ["", "delete value.gone;"] {
        let object = format!("value = {{ gone: 0, a: [, 1], b: 2, c: 3 }}; {own_shape}");
        for change in [
            "delete value.a",
            "delete value.b",
            "value.d = 4",
            "delete value.b; value.d = 4",
            "delete value.a; for (let i = 0; i < 50; i++) value['k' + i] = i",
            "for (const key of Object.keys(value)) delete value[key]",
            // As many properties as before, after the deleted ones were removed.
            "for (let i = 0; i < 9; i++) value['k' + i] = i;
             for (let i = 0; i < 9; i++) delete value['k' + i];
             delete value.b; value.d = 4",
            // As many deleted ones as before, too.
            "for (let i = 0; i < 8; i++) value['k' + i] = i;
             for (let i = 0; i < 7; i++) delete value['k' + i];
             delete value.b",
            "Object.defineProperty(value, 'c', { get() { return 5 } })",
        ] {
            check(
                &format!("{object} onHole(() => {{ {change}; churn(); return 0 }})"),
                "copy",
                OBJECT_CHANGED,
            );
        }
        check(
            &format!(
                "{object} delete value.gone;
                 onHole(() => {{ value.a = 'other'; value.c = 'new'; churn(); return 0 }})"
            ),
            "copy",
            r#"{"a":[0,1],"b":2,"c":"new"}"#,
        );
    }
}

#[test]
fn object_frozen_while_it_is_written() {
    for own_shape in ["", "delete value.gone;"] {
        check(
            &format!(
                "value = {{ a: [, 1], b: 2, gone: 0 }}; {own_shape} value.gone = 3;
                 onHole(() => {{ Object.freeze(value); churn(); return 0 }})"
            ),
            "copy",
            r#"{"a":[0,1],"b":2,"gone":3}"#,
        );
    }
}

/// Many properties that each run a getter: a change is found wherever it is, also in an object
/// with a shape of its own.
#[test]
fn many_properties_that_run_script() {
    for own_shape in ["", "delete value.gone;"] {
        let object = format!(
            "value = {{ gone: 0 }}; for (let i = 0; i < 2000; i++) value['k' + i] = [, i];
             {own_shape} delete value.gone; var n = 0;"
        );
        check(
            &format!("{object} onHole(() => n++)"),
            "[Object.keys(copy).length, copy.k0, copy.k1999]",
            "[2000,[0,0],[1999,1999]]",
        );
        // The writer is done with this one.
        check(
            &format!(
                "{object} onHole(() => {{
                     if (n == 1000) Object.defineProperty(value, 'k0', {{ enumerable: false }});
                     return n++;
                 }})"
            ),
            "[Object.keys(copy).length, copy.k0, copy.k1999]",
            "[2000,[0,0],[1999,1999]]",
        );
        // Found where the writer comes to it, or at the end.
        for change in [
            "delete value.k0",
            "delete value.k1999",
            "value.late = 1",
            "Object.defineProperty(value, 'k1999', { enumerable: false })",
            "Object.defineProperty(value, 'k1999', { get() { return 1 } })",
        ] {
            check(
                &format!("{object} onHole(() => {{ if (n++ == 1000) {{ {change} }} return 0 }})"),
                "copy",
                OBJECT_CHANGED,
            );
        }
    }
}

/// The writer stops, although each getter adds another property that runs one.
#[test]
fn getter_that_always_adds_a_property() {
    for own_shape in ["", "delete value.gone;"] {
        check(
            &format!(
                "value = {{ gone: 0, a: [, 1] }}; {own_shape} var n = 0;
                 onHole(() => {{ value['k' + n++] = [, 1]; return 0 }})"
            ),
            "copy",
            OBJECT_CHANGED,
        );
    }
}

/// Objects that only the writer and a getter knew are freed as soon as they are written.
#[test]
fn objects_from_getters_are_freed_while_writing() {
    with_context(|ctx| {
        let shown = copy(
            &ctx,
            "value = []; var refs = {};
             for (let i = 0; i < 100; i++) Object.defineProperty(value, i, { get() {
                 const row = { a: [, i] };
                 refs['row' + i] = new WeakRef(row);
                 return row;
             } });
             onHole(() => 0)",
            "[copy.length, copy[99], Object.values(refs).filter(ref => ref.deref()).length]",
            0,
            0,
        );
        assert_eq!(shown, r#"[100,{"a":[0,99]},0]"#);
    });
}

/// A getter that removes itself is still the one that was called.
#[test]
fn getter_that_removes_itself() {
    check(
        "value = [[, 1], [, 2]];
         onHole(function () { delete Array.prototype[0]; churn(); return this.length })",
        "copy",
        "[[2,1],[null,2]]",
    );
    check(
        "value = [, 1]; Object.defineProperty(Array.prototype, 0, { set() {}, configurable: true })",
        "copy",
        "[null,1]",
    );
}

/// Every object around the getter is kept, not only the innermost.
#[test]
fn outer_objects_dropped_while_an_inner_one_is_written() {
    check(
        "value = [{ m: new Map([['k', { s: new Set([[[, 1]]]), t: 'u' }]]), n: 1 }, 'end'];
         onHole(() => { value[0] = null; churn(); return 0 })",
        "[copy[0].m.get('k').t, [...copy[0].m.get('k').s], copy[0].n, copy[1]]",
        r#"["u",[[[0,1]]],1,"end"]"#,
    );
    check(
        "value = { inner: { x: { y: [, 1] } }, z: 1 };
         onHole(() => { delete value.inner.x; churn(); return 0 })",
        "copy",
        OBJECT_CHANGED,
    );
    check(
        "value = [[[, 1]], 2, 3]; onHole(() => { value.length = 0; churn(); return 0 })",
        "copy",
        "[[[0,1]],null,null]",
    );
}

/// Property names already written stay the ones they were.
#[test]
fn names_freed_while_writing() {
    check(
        "value = [{ ['first' + 1]: 1 }, [, 1], { ['last' + 1]: 2 }];
         onHole(() => {
             value[0] = null; churn();
             value[2] = { ['late' + 1]: 3, ['late' + 2]: 4 };
             return 0;
         })",
        "copy",
        r#"[{"first1":1},[0,1],{"late1":3,"late2":4}]"#,
    );
}

/// Different objects from a getter are not references to each other because they had the same
/// address one after the other.
#[test]
fn new_objects_from_a_getter_are_different() {
    check(
        "var n = 0; value = [];
         for (let i = 0; i < 8; i++) Object.defineProperty(value, i, { get: () => ({ n: n++ }) })",
        "copy.map(o => o.n)",
        "[0,1,2,3,4,5,6,7]",
    );
}

/// A failed write runs script too when it makes the stack trace.
#[test]
fn error_whose_stack_trace_drops_the_value() {
    check(
        "value = [{ a: new Map([['k', [() => 1]]]) }];
         Error.prepareStackTrace = () => { value[0] = null; churn(); return '' }",
        "copy",
        "unsupported object class",
    );
}

/// Bytecode has a `raw` for arrays that cannot be extended.
#[test]
fn raw_of_a_frozen_array_is_a_getter() {
    with_context(|ctx| {
        let shown = copy(
            &ctx,
            "value = { a: Object.freeze([1]), b: 2 };
             Object.defineProperty(Object.prototype, 'raw', {
                 get() { delete value.a; churn(); return 0 }, configurable: true,
             })",
            "copy",
            qjs::JS_WRITE_OBJ_BYTECODE,
            qjs::JS_READ_OBJ_BYTECODE,
        );
        assert_eq!(shown, OBJECT_CHANGED);
    });
}

#[test]
fn shared_array_buffer_dropped_while_writing() {
    let (write, read) = (qjs::JS_WRITE_OBJ_SAB, qjs::JS_READ_OBJ_SAB);
    with_context(|ctx| {
        let shown = copy(
            &ctx,
            "value = [new SharedArrayBuffer(8), [, 1]];
             onHole(() => { value[0] = null; churn(); return 0 })",
            "copy",
            write,
            read,
        );
        assert_eq!(shown, "SharedArrayBuffer freed while it was written");
    });
}

/// A refused buffer can be written later.
#[test]
fn refused_shared_array_buffer_is_not_marked() {
    with_context(|ctx| {
        for _ in 0..2 {
            let shown = copy(
                &ctx,
                "globalThis.shared ??= new SharedArrayBuffer(8); value = shared",
                "copy",
                0,
                0,
            );
            assert!(shown.starts_with("unsupported tag"), "{shown}");
        }
    });
}

/// The write fails with an error when its buffer cannot grow.
#[test]
fn out_of_memory_is_an_error() {
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        ctx.eval::<(), _>("var text = 'x'.repeat(1 << 20), value = [text, text]")
            .unwrap()
    });
    let used = runtime.memory_usage().malloc_size as usize;
    runtime.set_memory_limit(used + (1 << 19));
    let failed = context.with(|ctx| {
        let value: Value = ctx.globals().get("value").unwrap();
        let mut len = 0;
        let bytes =
            unsafe { qjs::JS_WriteObject(ctx.as_raw().as_ptr(), &mut len, value.as_raw(), 0) };
        bytes.is_null() && ctx.catch().is_error()
    });
    runtime.set_memory_limit(0);
    assert!(failed);
}
