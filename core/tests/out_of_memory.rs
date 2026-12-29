//! Running out of memory while a prototype changes, or while a built-in is
//! made on first use, throws and leaks nothing (sys patch
//! `0064-out-of-memory-leaks`): the engine aborts when an object is left as its
//! runtime is freed.

use rquickjs_core::{Context, Function, Runtime};

/// Runs `body` with 0, 8, 16, … bytes left until it succeeds, each time in a
/// runtime of its own. What `setup` makes, and the built-in functions it calls,
/// are made before the limit, so that `body` itself is what runs out.
fn runs_out_of_memory_cleanly(setup: &str, body: &str) {
    for room in (0..).step_by(8) {
        let runtime = Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            ctx.eval::<(), _>(format!("{setup}; globalThis.run = () => {{ {body} }};"))
                .unwrap()
        });
        runtime.set_memory_limit(runtime.memory_usage().malloc_size as usize + room);
        let done = context.with(|ctx| {
            let run: Function = ctx.globals().get("run").unwrap();
            let done = run.call::<_, ()>(()).is_ok();
            ctx.catch();
            done
        });
        runtime.set_memory_limit(0);
        // Aborts when something leaked.
        drop(context);
        drop(runtime);
        if done {
            assert!(room > 0, "never ran out of memory");
            return;
        }
    }
}

#[test]
fn changing_a_prototype() {
    runs_out_of_memory_cleanly(
        // Two objects share the shape, so that the change clones it.
        "const proto = {}, a = { a: 1, b: 2 }, b = { a: 1, b: 2 };
         Object.setPrototypeOf({}, proto)",
        "Object.setPrototypeOf(a, proto)",
    );
}

/// `Math.abs` is made when it is first looked up, here by the assignment.
#[test]
fn assigning_what_a_prototype_makes_on_first_use() {
    runs_out_of_memory_cleanly("const o = Object.create(Math), v = {}", "o.abs = v");
}

/// These are made from bytecode when they are first looked up.
#[test]
fn making_a_built_in_from_bytecode() {
    for function in ["Array.fromAsync", "Iterator.zip", "Iterator.zipKeyed"] {
        runs_out_of_memory_cleanly("", function);
    }
}
