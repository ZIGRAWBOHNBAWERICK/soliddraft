//! The program's records as plain C functions. A record runs at every statement, and calling a
//! function rquickjs makes of a closure takes four times as long.
#![allow(unsafe_code)] // The engine's C interface is all this calls.

use std::cell::RefCell;
use std::ffi::c_int;
use std::rc::Rc;

use rquickjs::{Ctx, Error, Function, Value, qjs};

/// Which record a function makes.
pub(crate) const AT: u8 = 0;
pub(crate) const ENTER: u8 = 1;
pub(crate) const LEAVE: u8 = 2;
pub(crate) const SUSPEND: u8 = 3;
pub(crate) const RESUME: u8 = 4;
pub(crate) const THREW: u8 = 5;
pub(crate) const TURNING: u8 = 6;
pub(crate) const TURNED: u8 = 7;

/// Whoever keeps the records of a run. It runs none of the program.
pub(crate) trait Records {
    /// What the record `kind` does with `value`, and its answer. `None` stops the program.
    fn record(&self, kind: u8, value: u32) -> Option<u32>;
}

thread_local! {
    /// Whose records the program running on this thread makes.
    static RUNNING: RefCell<Option<Rc<dyn Records>>> = const { RefCell::new(None) };
}

/// The records go to one keeper until this is dropped.
#[must_use]
pub(crate) struct Recording;

impl Drop for Recording {
    fn drop(&mut self) {
        RUNNING.with(|running| running.borrow_mut().take());
    }
}

pub(crate) fn start(records: Rc<dyn Records>) -> Recording {
    RUNNING.with(|running| *running.borrow_mut() = Some(records));
    Recording
}

/// The function that makes the record `KIND` of its first argument.
unsafe extern "C" fn call<const KIND: u8>(
    ctx: *mut qjs::JSContext,
    _: qjs::JSValue,
    argc: c_int,
    argv: *mut qjs::JSValue,
) -> qjs::JSValue {
    let mut value = 0;
    // SAFETY: the engine passes `argc` values at `argv`.
    if argc > 0 && unsafe { qjs::JS_ToInt32(ctx, &raw mut value, *argv) } < 0 {
        return qjs::JS_EXCEPTION;
    }
    let answer = RUNNING.with(|running| running.borrow().as_ref().map(|r| r.record(KIND, value.cast_unsigned())));
    match answer {
        Some(Some(answer)) => qjs::JS_MKVAL(qjs::JS_TAG_INT, answer.cast_signed()),
        // SAFETY: `ctx` is the engine's own, and the text has nothing to format.
        Some(None) => unsafe { qjs::JS_ThrowInternalError(ctx, c"The script was stopped.".as_ptr()) },
        None => qjs::JS_UNDEFINED,
    }
}

/// A function of the program's context that makes the record `kind`.
pub(crate) fn function<'js>(ctx: &Ctx<'js>, kind: u8) -> rquickjs::Result<Function<'js>> {
    let call = match kind {
        AT => call::<AT>,
        ENTER => call::<ENTER>,
        LEAVE => call::<LEAVE>,
        SUSPEND => call::<SUSPEND>,
        RESUME => call::<RESUME>,
        THREW => call::<THREW>,
        TURNING => call::<TURNING>,
        _ => call::<TURNED>,
    };
    let generic = qjs::JSCFunctionEnum_JS_CFUNC_generic;
    // SAFETY: a new value of this context, which the `Value` made of it then owns.
    let value = unsafe {
        let made = qjs::JS_NewCFunction2(ctx.as_raw().as_ptr(), Some(call), c"record".as_ptr(), 1, generic, 0);
        Value::from_raw(ctx.clone(), made)
    };
    value.into_function().ok_or(Error::Unknown)
}
