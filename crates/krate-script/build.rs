//! Compiles the platform layer to bytecode of the script engine, which the
//! crate has the source of too. Every document starts with it, and compiling
//! took a third of the time an empty page needed to start.

use rquickjs::{qjs, Context, Runtime};
use std::ffi::{CStr, CString};

include!("src/prelude.rs");

fn main() {
    println!("cargo:rerun-if-changed=src/js");
    println!("cargo:rerun-if-changed=src/prelude.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let runtime = Runtime::new().expect("a script engine");
    // Deep enough for the parser on every host.
    runtime.set_max_stack_size(0);
    let context = Context::full(&runtime).expect("a context");
    let bytes = context.with(|ctx| compile(ctx.as_raw().as_ptr()));
    std::fs::write(format!("{out}/prelude.bin"), bytes).expect("writing the bytecode");
    #[allow(unsafe_code)]
    // SAFETY: a constant string.
    let version = unsafe { CStr::from_ptr(qjs::JS_GetVersion()) };
    let version = version.to_str().expect("a version");
    println!("cargo:rustc-env=KRATE_PRELUDE_ENGINE={version}");
}

/// The script compiled and not run. It keeps the lines for stack traces and
/// leaves the source out.
#[allow(unsafe_code)]
fn compile(ctx: *mut qjs::JSContext) -> Vec<u8> {
    let source = CString::new(prelude_source()).expect("no zero in the source");
    let name = CString::new(PRELUDE_NAME).expect("a name");
    let flags = qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY;
    let write = qjs::JS_WRITE_OBJ_BYTECODE | qjs::JS_WRITE_OBJ_STRIP_SOURCE;
    // SAFETY: the context lives through the call, the strings end in a zero, and
    // what the engine allocates is given back to it.
    unsafe {
        let script = qjs::JS_Eval(
            ctx,
            source.as_ptr(),
            source.as_bytes().len() as _,
            name.as_ptr(),
            flags as _,
        );
        assert!(!qjs::JS_IsException(script), "the platform layer does not compile");
        let mut len = 0;
        let bytes = qjs::JS_WriteObject(ctx, &mut len, script, write as _);
        assert!(!bytes.is_null(), "the platform layer cannot be written");
        let out = std::slice::from_raw_parts(bytes, len as usize).to_vec();
        qjs::js_free(ctx, bytes.cast());
        qjs::JS_FreeValue(ctx, script);
        out
    }
}
