//! The engine functions which run JS, for calls from Rust.
//!
//! With `parallel` the runtime may have moved to another thread since the last call, so the stack
//! top has to be updated first. The `JS_Host*` functions do that for the outermost call only: a
//! nested call (JS calling Rust calling JS) runs further down the same stack, and moving the stack
//! top there would let the stack grow past the limit set with `set_max_stack_size`.

#[cfg(not(feature = "parallel"))]
pub(crate) use crate::qjs::{
    JS_Call, JS_CallConstructor, JS_CallConstructor2, JS_Eval, JS_EvalFunction,
    JS_ExecutePendingJob,
};
#[cfg(feature = "parallel")]
pub(crate) use crate::qjs::{
    JS_HostCall as JS_Call, JS_HostCallConstructor as JS_CallConstructor2, JS_HostEval as JS_Eval,
    JS_HostEvalFunction as JS_EvalFunction, JS_HostExecutePendingJob as JS_ExecutePendingJob,
};

#[cfg(feature = "parallel")]
#[allow(non_snake_case)]
#[inline]
pub(crate) unsafe fn JS_CallConstructor(
    ctx: *mut crate::qjs::JSContext,
    func_obj: crate::qjs::JSValue,
    argc: crate::qjs::c_int,
    argv: *mut crate::qjs::JSValue,
) -> crate::qjs::JSValue {
    // `new` without a `new.target` of its own has the constructor there.
    JS_CallConstructor2(ctx, func_obj, func_obj, argc, argv)
}
