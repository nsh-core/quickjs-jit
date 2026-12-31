//! Calls from Rust into JS keep the stack limit where it was: recursion
//! through a native function that calls back throws, whatever its depth.
use rquickjs_core::{
    function::{Args, Constructor},
    Context, Ctx, Function, Module, Object, Result, Runtime,
};

/// Every way from Rust into JS that can start a nested call.
const WAYS: [&str; 6] = ["call", "eval", "construct", "derive", "module", "job"];

fn call<'js>(callback: Function<'js>) -> Result<()> {
    callback.call(())
}

fn eval<'js>(ctx: Ctx<'js>, callback: Function<'js>) -> Result<()> {
    ctx.globals().set("callback", callback)?;
    ctx.eval("callback(); 0")
}

fn construct<'js>(callback: Constructor<'js>) -> Result<()> {
    callback.construct::<_, Object>(()).map(drop)
}

/// Constructs with another `new.target`, like `super()` in a derived class.
fn derive<'js>(ctx: Ctx<'js>, callback: Constructor<'js>) -> Result<()> {
    let mut args = Args::new(ctx.clone(), 0);
    args.this(ctx.globals().get::<_, Constructor>("Object")?)?;
    callback.construct_args::<Object>(args).map(drop)
}

fn module<'js>(ctx: Ctx<'js>, callback: Function<'js>) -> Result<()> {
    ctx.globals().set("callback", callback)?;
    let (_, promise) = Module::declare(ctx, "callback", "callback();")?.eval()?;
    promise.finish()
}

/// Runs the callback in a job, and that job from here.
fn job<'js>(ctx: Ctx<'js>, callback: Function<'js>) -> Result<()> {
    callback.defer(())?;
    while ctx.execute_pending_job() {}
    Ok(())
}

/// Where wasm runs, there are no threads, and the only stack is small.
const LIMIT: usize = if cfg!(target_arch = "wasm32") {
    128 << 10
} else {
    1 << 20
};

/// The stack of a test thread. It has room for many times the limit, so running
/// past the limit fails the assertion on the depth instead of ending the
/// process. The tests run side by side, and a 32-bit address space has no room
/// for that many such stacks. They are smaller there, and running past the limit
/// may end the process.
const STACK: usize = if cfg!(target_pointer_width = "32") {
    64 << 20
} else {
    1 << 30
};

/// Runs `test` in a context that has the functions above, on a thread of its own.
fn with_ways(test: impl FnOnce(&Runtime, &Context) + Send + 'static) {
    let run = move || {
        let (runtime, context) = context_with_ways();
        test(&runtime, &context);
    };
    if cfg!(target_arch = "wasm32") {
        return run();
    }
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn context_with_ways() -> (Runtime, Context) {
    let runtime = Runtime::new().unwrap();
    runtime.set_max_stack_size(LIMIT);
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        let ways = Object::new(ctx.clone()).unwrap();
        ways.set("call", Function::new(ctx.clone(), call).unwrap())
            .unwrap();
        ways.set("eval", Function::new(ctx.clone(), eval).unwrap())
            .unwrap();
        ways.set("construct", Function::new(ctx.clone(), construct).unwrap())
            .unwrap();
        ways.set("derive", Function::new(ctx.clone(), derive).unwrap())
            .unwrap();
        ways.set("module", Function::new(ctx.clone(), module).unwrap())
            .unwrap();
        ways.set("job", Function::new(ctx.clone(), job).unwrap())
            .unwrap();
        ctx.globals().set("ways", ways).unwrap();
        // A job reports what its callback throws to nobody, so the name of the
        // first error is kept beside the depth.
        ctx.eval::<(), _>(
            "function thrown(step) {
                let depth = 0, name = 'nothing thrown';
                const f = function () {
                    if (depth === 6000) name = 'past the limit';
                    if (name !== 'nothing thrown') return;
                    depth++;
                    try { step(f); } catch (e) {
                        if (name === 'nothing thrown') name = e.name;
                    }
                };
                f();
                return name;
            }",
        )
        .unwrap();
    });
    (runtime, context)
}

fn eval_string(context: &Context, source: &str) -> String {
    context.with(|ctx| ctx.eval(source).unwrap())
}

/// Recursion in JS, with a finished call back into JS at every level.
fn beside(way: &str) -> String {
    format!("thrown(f => {{ ways.{way}(function () {{}}); f(); }})")
}

/// Recursion through the native function.
fn through(way: &str) -> String {
    format!("thrown(f => ways.{way}(f))")
}

#[test]
fn recursion_beside_calls_back_into_js_throws() {
    with_ways(|_, context| {
        for way in WAYS {
            assert_eq!(eval_string(context, &beside(way)), "RangeError", "{way}");
        }
    });
}

#[test]
fn recursion_through_calls_back_into_js_throws() {
    with_ways(|_, context| {
        // The error of a job is gone by the time the caller goes on, so only
        // the depth tells there.
        for way in WAYS.into_iter().filter(|way| *way != "job") {
            // Leaving by an exception does not change what the next call has.
            for _ in 0..2 {
                assert_eq!(eval_string(context, &through(way)), "RangeError", "{way}");
            }
        }
        assert_ne!(eval_string(context, &through("job")), "past the limit");
    });
}

/// Calls of one kind nest in calls of every other kind, and only the outermost
/// one ends the whole: a call in an eval, an eval in a call, and so on.
#[test]
fn recursion_through_mixed_calls_throws() {
    with_ways(|_, context| {
        for outer in WAYS {
            for inner in WAYS {
                let beside = format!(
                    "thrown(f => {{
                        ways.{outer}(function () {{ ways.{inner}(function () {{}}); }});
                        f();
                    }})"
                );
                let through =
                    format!("thrown(f => ways.{outer}(function () {{ ways.{inner}(f); }}))");
                for (source, throws) in [
                    (beside, true),
                    // The error of a job does not reach the caller.
                    (through, outer != "job" && inner != "job"),
                ] {
                    let check = |result: String, outermost: &str| {
                        if throws {
                            assert_eq!(result, "RangeError", "{outermost}: {source}");
                        } else {
                            assert_ne!(result, "past the limit", "{outermost}: {source}");
                        }
                    };
                    check(eval_string(context, &source), "eval");
                    let called = context.with(|ctx| {
                        let f: Function = ctx.eval(format!("() => {source}")).unwrap();
                        f.call(()).unwrap()
                    });
                    check(called, "call");
                }
            }
        }
    });
}

#[test]
fn recursion_in_a_job_throws() {
    // The job runs a call of every kind, another job included.
    let cases = [false, true].map(|in_context| WAYS.map(|way| (in_context, way)));
    for (in_context, way) in cases.into_iter().flatten() {
        with_ways(move |runtime, context| {
            context.with(|ctx| {
                ctx.eval::<(), _>(format!(
                    "globalThis.result = 'not run';
                    Promise.resolve().then(() => {{ globalThis.result = {}; }});",
                    beside(way)
                ))
                .unwrap();
                if in_context {
                    while ctx.execute_pending_job() {}
                }
            });
            while runtime.is_job_pending() {
                runtime.execute_pending_job().unwrap();
            }
            assert_eq!(eval_string(context, "result"), "RangeError", "{way}");
        });
    }
}

/// The outermost call finds the top of the stack where it starts, not where an
/// earlier call did. Without `parallel` a runtime stays on the stack it was
/// made on, and nothing moves the top.
#[cfg(feature = "parallel")]
mod outermost {
    use super::*;
    use rquickjs_core::{CatchResultExt, CaughtError};
    use std::{
        cell::Cell,
        panic::{catch_unwind, AssertUnwindSafe},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };

    /// Calls `f` with more of the native stack in use than the limit allows
    /// below the current top.
    fn far_down<R>(f: impl FnOnce() -> R) -> R {
        #[inline(never)]
        fn descend<R>(levels: usize, f: impl FnOnce() -> R) -> R {
            let pad = std::hint::black_box([0u8; 64 << 10]);
            let result = if levels == 0 {
                f()
            } else {
                descend(levels - 1, f)
            };
            std::hint::black_box(&pad);
            result
        }
        descend(64, f)
    }

    /// Fails if an earlier call into the engine was not ended.
    fn assert_no_call_left(ctx: &Ctx<'_>) {
        let f: Function = ctx.eval("() => 1").unwrap();
        assert_eq!(far_down(|| f.call::<_, i32>(())).catch(ctx).unwrap(), 1);
    }

    #[test]
    fn every_outermost_call_has_the_whole_limit() {
        with_ways(|_, context| {
            context.with(|ctx| {
                let f: Function = ctx.eval("() => 1").unwrap();
                let class: Constructor = ctx.eval("(class {})").unwrap();
                far_down(|| f.call::<_, i32>(())).catch(&ctx).unwrap();

                ctx.eval::<(), _>("0").unwrap();
                far_down(|| ctx.eval::<i32, _>("1")).catch(&ctx).unwrap();

                ctx.eval::<(), _>("0").unwrap();
                far_down(|| construct(class.clone())).catch(&ctx).unwrap();

                ctx.eval::<(), _>("0").unwrap();
                far_down(|| derive(ctx.clone(), class.clone()))
                    .catch(&ctx)
                    .unwrap();

                let module = Module::declare(ctx.clone(), "m", "globalThis.ran = 'module';");
                let module = module.unwrap();
                let (_, promise) = far_down(|| module.eval()).catch(&ctx).unwrap();
                promise.finish::<()>().catch(&ctx).unwrap();
                assert_eq!(ctx.eval::<String, _>("ran").unwrap(), "module");

                ctx.eval::<(), _>("Promise.resolve().then(() => { ran = 'job'; }); 0")
                    .unwrap();
                far_down(|| while ctx.execute_pending_job() {});
                assert_eq!(ctx.eval::<String, _>("ran").unwrap(), "job");
            });
        });
    }

    #[test]
    fn every_outermost_call_ends() {
        with_ways(|_, context| {
            context.with(|ctx| {
                // Both a normal return and an exception.
                for body in ["", "throw new Error('x');"] {
                    let f: Constructor = ctx.eval(format!("(function () {{ {body} }})")).unwrap();
                    let calls: [(&str, &dyn Fn() -> Result<()>); 6] = [
                        ("call", &|| f.call(())),
                        ("eval", &|| ctx.eval(format!("{body} 0"))),
                        ("construct", &|| construct(f.clone())),
                        ("derive", &|| derive(ctx.clone(), f.clone())),
                        ("module", &|| {
                            let (_, promise) = Module::declare(ctx.clone(), "m", body)?.eval()?;
                            promise.finish()
                        }),
                        ("job", &|| {
                            f.defer(())?;
                            while ctx.execute_pending_job() {}
                            Ok(())
                        }),
                    ];
                    for (way, call) in calls {
                        let result = call().catch(&ctx).map_err(drop);
                        // Nobody gets the error of a job.
                        let throws = way != "job" && !body.is_empty();
                        assert_eq!(result.is_err(), throws, "{way}: {body}");
                        assert_no_call_left(&ctx);
                    }
                }
            });
        });
    }

    /// A panic of a Rust function in an outermost call of the host, without
    /// another call between them.
    #[test]
    fn a_panic_ends_the_outermost_call() {
        with_ways(|_, context| {
            context.with(|ctx| {
                let panics = Function::new(ctx.clone(), || -> () { panic!("on purpose") });
                ctx.globals().set("panics", panics.unwrap()).unwrap();
                let eval = || ctx.eval::<(), _>("panics()");
                assert!(catch_unwind(AssertUnwindSafe(eval)).is_err());
                ctx.catch();
                assert_no_call_left(&ctx);
            });
        });
    }

    /// `JS_HostExecutePendingJob` looks for a job itself. Without one it has to
    /// answer like `JS_ExecutePendingJob`, and is not a call that has to end.
    #[test]
    fn no_pending_job_is_reported_as_by_the_engine() {
        use rquickjs_core::qjs;
        with_ways(|_, context| {
            context.with(|ctx| {
                for execute in [qjs::JS_ExecutePendingJob, qjs::JS_HostExecutePendingJob] {
                    let mut job_context = ctx.as_raw().as_ptr();
                    // SAFETY: the lock of the runtime is held.
                    let result = unsafe {
                        execute(qjs::JS_GetRuntime(ctx.as_raw().as_ptr()), &mut job_context)
                    };
                    assert_eq!(result, 0);
                    assert!(job_context.is_null());
                    assert_no_call_left(&ctx);
                }
            });
        });
    }

    #[test]
    fn nested_calls_that_return_or_throw_end() {
        with_ways(|_, context| {
            for way in WAYS {
                for source in [beside(way), through(way)] {
                    context.with(|ctx| {
                        ctx.eval::<String, _>(source).unwrap();
                        assert_no_call_left(&ctx);
                    });
                }
                context.with(|ctx| {
                    let throws = format!("ways.{way}(function () {{ throw new Error('x'); }})");
                    let _ = ctx.eval::<(), _>(throws).catch(&ctx);
                    assert_no_call_left(&ctx);
                });
            }
        });
    }

    #[test]
    fn a_panic_ends_every_call_it_unwinds() {
        with_ways(|_, context| {
            context.with(|ctx| {
                let panics = Function::new(ctx.clone(), || -> () { panic!("on purpose") });
                ctx.globals().set("panics", panics.unwrap()).unwrap();
                for way in WAYS {
                    let source = format!("ways.{way}(function () {{ panics(); }})");
                    let result = catch_unwind(AssertUnwindSafe(|| ctx.eval::<(), _>(source)));
                    // A job keeps the panic until something else finds it.
                    if way != "job" {
                        assert!(result.is_err(), "{way}");
                    }
                    ctx.catch();
                    assert_no_call_left(&ctx);
                }
            });
        });
    }

    #[test]
    fn an_interrupt_ends_every_call() {
        with_ways(|runtime, context| {
            let interrupt = Arc::new(AtomicBool::new(false));
            let flag = interrupt.clone();
            runtime.set_interrupt_handler(Some(Box::new(move || flag.load(Ordering::Relaxed))));
            for way in WAYS {
                context.with(|ctx| {
                    let source = format!("ways.{way}(function () {{ for (;;); }})");
                    interrupt.store(true, Ordering::Relaxed);
                    let result = ctx.eval::<(), _>(source).catch(&ctx).map_err(drop);
                    interrupt.store(false, Ordering::Relaxed);
                    if way != "job" {
                        assert!(result.is_err(), "{way}");
                    }
                    assert_no_call_left(&ctx);
                });
            }
        });
    }

    thread_local! {
        static CONTEXTS: Cell<[Option<std::ptr::NonNull<rquickjs_core::qjs::JSContext>>; 2]> =
            const { Cell::new([None; 2]) };
    }

    /// Calls the global `f` of the other runtime, and throws what it throws.
    fn other<'js>(ctx: Ctx<'js>) -> Result<()> {
        let contexts = CONTEXTS.get().map(Option::unwrap);
        let other = contexts[usize::from(ctx.as_raw() == contexts[0])];
        // SAFETY: the test holds the locks of both runtimes, and nothing of the
        // other one leaves this function.
        let other = unsafe { Ctx::from_raw(other) };
        let f: Function = other.globals().get("f").unwrap();
        let result = f.call::<_, ()>(()).catch(&other);
        match result {
            Ok(()) => Ok(()),
            Err(CaughtError::Exception(e)) => Err(rquickjs_core::Exception::throw_range(
                &ctx,
                &e.message().unwrap_or_default(),
            )),
            Err(e) => panic!("{e}"),
        }
    }

    fn define_f(ctx: &Ctx<'_>) {
        let other = Function::new(ctx.clone(), other).unwrap();
        ctx.globals().set("other", other).unwrap();
        ctx.eval::<(), _>(
            "var depth = 0;
            function f() {
                if (++depth > 6000) throw new Error('past the limit');
                other();
            }",
        )
        .unwrap();
    }

    /// Lets `ctx` start the recursion, so either runtime can be the outer one.
    fn start_with(ctx: &Ctx<'_>, other: &Ctx<'_>) {
        let source = "try { f(); 'nothing thrown' }
            catch (e) { `${e.name} ${depth <= 6000}` }";
        assert_eq!(ctx.eval::<String, _>(source).unwrap(), "RangeError true");
        assert_no_call_left(ctx);
        assert_no_call_left(other);
        ctx.eval::<(), _>("depth = 0; 0").unwrap();
        other.eval::<(), _>("depth = 0; 0").unwrap();
    }

    #[test]
    fn two_runtimes_calling_each_other_keep_their_limits() {
        with_ways(|_, first| {
            let (_runtime, second) = context_with_ways();
            first.with(|a| {
                second.with(|b| {
                    CONTEXTS.set([Some(a.as_raw()), Some(b.as_raw())]);
                    define_f(&a);
                    define_f(&b);
                    start_with(&a, &b);
                    start_with(&b, &a);
                });
            });
        });
    }

    #[test]
    fn a_runtime_works_on_the_thread_it_moved_to() {
        with_ways(|_, context| {
            assert_eq!(eval_string(context, &through("call")), "RangeError");
            // The first thread lives on, so the others have another stack.
            for _ in 0..2 {
                let context = context.clone();
                std::thread::Builder::new()
                    .stack_size(STACK)
                    .spawn(move || {
                        context.with(|ctx| assert_no_call_left(&ctx));
                        assert_eq!(eval_string(&context, &through("call")), "RangeError");
                    })
                    .unwrap()
                    .join()
                    .unwrap();
            }
        });
    }
}
