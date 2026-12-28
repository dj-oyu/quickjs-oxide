//! The front end and the lowering as the core's compile host:
//! scripts, `eval` code and modules are compiled by the
//! shared front end and lowered to register code in the running runtime.

use oxide_core::vm::compile::{CompileError, CompileKind, CompileRequest, Compiler};
use oxide_core::vm::module::ModuleSource;

use crate::engine::api::error::{Error, ErrorKind};
use crate::engine::code::debug::DebugInfoMode;
use crate::engine::compiler::register::{LowerError, LoweredScript, lower_owned_script_into, lower_script_into};
use crate::engine::compiler::{
    EvalCompileContext, compile_unlinked_eval_source_with_filename,
    compile_unlinked_script_bytes_with_filename, compile_unlinked_script_source_with_filename,
};
use crate::source::SourceText;

/// The core's error kind for a front-end error.
pub(crate) fn core_error_kind(error: &Error) -> oxide_core::ErrorKind {
    match error.kind() {
        ErrorKind::Syntax => oxide_core::ErrorKind::Syntax,
        ErrorKind::Range => oxide_core::ErrorKind::Range,
        ErrorKind::Reference => oxide_core::ErrorKind::Reference,
        ErrorKind::Type => oxide_core::ErrorKind::Type,
        _ => oxide_core::ErrorKind::Internal,
    }
}

/// The one-based line and column of a syntax error in `source`, as QuickJS
/// reports them; `None` for other errors.
pub(crate) fn syntax_location(error: &Error, source: &[u8]) -> Option<(u32, u32)> {
    if error.kind() != ErrorKind::Syntax {
        return None;
    }
    let span = error.span()?;
    crate::source::coordinates::QuickJsSourceLocator::from_bytes(source)
        .locate_byte_offset(span.start.byte_offset)
        .ok()?
        .one_based()
}

/// A front-end error as the error the core throws, located at its position
/// in `source` (named `filename`).
pub fn front_compile_error(error: &Error, source: &[u8], filename: &str) -> CompileError {
    let failure = CompileError::new(core_error_kind(error), error.message().to_owned());
    match syntax_location(error, source) {
        Some((line, column)) => failure.at(filename, line, column),
        None => failure,
    }
}

/// A lowering failure as the error the core throws.
fn lower_compile_error(compiler: &Compiler<'_>, error: LowerError) -> CompileError {
    match error {
        LowerError::Heap(oxide_core::HeapError::OutOfMemory) => {
            let oom = compiler.intrinsic(oxide_core::Intrinsic::OutOfMemoryError);
            CompileError::thrown(oxide_core::Value::object(oom))
        }
        LowerError::Syntax(message) => CompileError::new(oxide_core::ErrorKind::Syntax, message),
        other => CompileError::new(oxide_core::ErrorKind::Internal, other.to_string()),
    }
}

/// Why a script did not compile.
#[derive(Debug)]
pub(crate) enum ScriptCompileError {
    /// The front end's error, with its position.
    Front(Error),
    /// The lowering declined a construct or failed.
    Lower(LowerError),
}

/// Compiles and lowers the script `source` into `compiler`.
pub(crate) fn compile_script(
    compiler: &mut Compiler<'_>,
    source: &[u8],
    filename: &str,
    debug_info: DebugInfoMode,
) -> Result<LoweredScript, ScriptCompileError> {
    let script = compile_unlinked_script_bytes_with_filename(source, filename, debug_info)
        .map_err(ScriptCompileError::Front)?;
    if debug_info == DebugInfoMode::SharedSource {
        return lower_script_into(compiler, &script, Some(source)).map_err(ScriptCompileError::Lower);
    }
    lower_owned_script_into(compiler, script).map_err(ScriptCompileError::Lower)
}

/// The debug-information mode `eval` code compiles with: the running API
/// runtime's, else full.
fn eval_debug_info() -> DebugInfoMode {
    DebugInfoMode::Full
}

/// The core's compile host: `eval` code, the `Function` constructors'
/// source and `$262.evalScript`.
pub(crate) fn compile_for_core(
    compiler: &mut Compiler<'_>,
    request: &CompileRequest<'_>,
) -> Result<oxide_core::ObjectId, CompileError> {
    let source = SourceText::try_from_utf16(request.source.iter().copied())
        .map_err(|error| CompileError::new(oxide_core::ErrorKind::Range, error.to_string()))?;
    let debug_info = eval_debug_info();
    let compiled = match request.kind {
        CompileKind::Script => {
            compile_unlinked_script_source_with_filename(&source, request.filename, debug_info)
        }
        CompileKind::IndirectEval => compile_unlinked_eval_source_with_filename(
            &source,
            request.filename,
            debug_info,
            EvalCompileContext::indirect(),
        ),
    };
    let script = compiled
        .map_err(|error| front_compile_error(&error, source.raw_bytes(), request.filename))?;
    let lowered = lower_owned_script_into(compiler, script)
        .map_err(|error| lower_compile_error(compiler, error))?;
    Ok(lowered.function)
}

/// QuickJS's `js_module_normalize_name`: a specifier starting with `.`
/// resolves against the referrer's directory; any other is a name as is.
pub fn normalize_module_name(referrer: &str, specifier: &str) -> String {
    if !specifier.starts_with('.') {
        return specifier.to_owned();
    }
    let mut directory = match referrer.rfind('/') {
        Some(slash) => referrer[..slash].to_owned(),
        None => String::new(),
    };
    let mut rest = specifier;
    loop {
        if let Some(next) = rest.strip_prefix("./") {
            rest = next;
        } else if let Some(next) = rest.strip_prefix("../") {
            if directory.is_empty() {
                break;
            }
            let last = directory.rfind('/').map_or(0, |slash| slash + 1);
            let component = &directory[last..];
            if component == "." || component == ".." {
                break;
            }
            directory.truncate(last.saturating_sub(1));
            rest = next;
        } else {
            break;
        }
    }
    if directory.is_empty() {
        rest.to_owned()
    } else {
        format!("{directory}/{rest}")
    }
}

/// Why a module did not compile: the front end's error, with its position,
/// or the lowering's.
pub enum ModuleCompileError {
    Front(Error),
    Core(CompileError),
}

/// Compiles and lowers the module `name` from `source`; also returns its
/// root unit.
pub fn compile_module(
    compiler: &mut Compiler<'_>,
    name: &str,
    source: &[u8],
    debug_info: DebugInfoMode,
) -> Result<(ModuleSource, oxide_core::CodeUnitId), ModuleCompileError> {
    let failure = |kind: oxide_core::ErrorKind, message: String| {
        ModuleCompileError::Core(CompileError::new(kind, message))
    };
    let module_name = crate::engine::value::JsString::try_from_utf8(name)
        .map_err(|error| failure(oxide_core::ErrorKind::Internal, error.to_string()))?;
    let module = crate::engine::compiler::compile_unlinked_module_bytes_with_name(
        source,
        module_name,
        debug_info,
    )
    .map_err(ModuleCompileError::Front)?;
    crate::engine::compiler::register::lower_module_tree_into(compiler, &module, (debug_info == DebugInfoMode::SharedSource).then_some(source))
        .map_err(|error| ModuleCompileError::Core(lower_compile_error(compiler, error)))
}

/// What a [`Parsed`] text is.
pub enum ParsedKind {
    Script,
    Module,
}

enum Tree {
    Script(crate::engine::code::function::UnlinkedFunction),
    Module(crate::engine::code::module::UnlinkedModule),
}

/// A script or module after the front end. Making it touches no runtime, so
/// a host may do that on another core or thread, with an allocator of its
/// own there. Lowering it only copies out of it. It is made on one core and
/// then used on one other, after the first is done with it: it is not
/// `Send`, as its parts share text by `Rc`.
pub struct Parsed(Tree);

impl Parsed {
    pub fn new(kind: ParsedKind, name: &str, source: &[u8], debug_info: DebugInfoMode) -> Result<Self, Error> {
        Ok(Self(match kind {
            ParsedKind::Script => Tree::Script(compile_unlinked_script_bytes_with_filename(source, name, debug_info)?),
            ParsedKind::Module => {
                let name = crate::engine::value::JsString::try_from_utf8(name)?;
                Tree::Module(crate::engine::compiler::compile_unlinked_module_bytes_with_name(source, name, debug_info)?)
            }
        }))
    }

    /// The rest of [`compile_module`]. `text`: the source again if it was
    /// parsed with `SharedSource`, else `None`.
    pub fn module(&self, compiler: &mut Compiler<'_>, text: Option<&[u8]>) -> Result<(ModuleSource, oxide_core::CodeUnitId), ModuleCompileError> {
        let Tree::Module(module) = &self.0 else {
            let error = CompileError::new(oxide_core::ErrorKind::Internal, "not a module".to_owned());
            return Err(ModuleCompileError::Core(error));
        };
        crate::engine::compiler::register::lower_module_tree_into(compiler, module, text)
            .map_err(|error| ModuleCompileError::Core(lower_compile_error(compiler, error)))
    }

    /// The rest of `publish_script`: the function to run.
    pub fn script(&self, compiler: &mut Compiler<'_>, text: Option<&[u8]>) -> Result<oxide_core::ObjectId, String> {
        let Tree::Script(script) = &self.0 else {
            return Err("not a script".to_owned());
        };
        crate::engine::compiler::register::lower_script_into(compiler, script, text)
            .map(|script| script.function)
            .map_err(|error| error.to_string())
    }
}

/// `$262.agent.start`'s runner: an agent's script and then its jobs.
#[cfg(feature = "test262-host")]
pub(crate) fn run_agent_script(
    runtime: &mut oxide_core::Runtime,
    source: &str,
) -> Result<(), String> {
    let lowered = compile_script(
        &mut runtime.compiler(),
        source.as_bytes(),
        "<agent>",
        DebugInfoMode::Full,
    )
    .map_err(|error| match error {
        ScriptCompileError::Front(error) => error.to_string(),
        ScriptCompileError::Lower(error) => error.to_string(),
    })?;
    let function = oxide_core::Value::object(lowered.function);
    let handle = runtime.hold(function);
    let mut result = runtime.run_script(lowered.function);
    runtime.release(handle);
    if result.is_ok() {
        result = runtime.run_jobs().map(|()| oxide_core::Value::UNDEFINED);
    }
    result.map(drop).map_err(|thrown| {
        runtime
            .display(thrown.0)
            .unwrap_or_else(|_| "exception while printing the exception".into())
    })
}

use alloc::{vec::Vec,string::{String,ToString},boxed::Box,borrow::ToOwned};

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(mode: DebugInfoMode, source: &[u8]) -> Vec<Option<Vec<u8>>> {
        let mut rt = oxide_core::Runtime::new(oxide_core::RuntimeOptions::default()).unwrap();
        let mut compiler = rt.compiler();
        let script = compile_script(&mut compiler, source, "a.js", mode).unwrap();
        let units = compiler.units().tree(script.root);
        units.iter().map(|&id| compiler.units().get(id).source().map(<[u8]>::to_vec)).collect()
    }

    #[test]
    fn functions_that_share_a_text_have_the_same_source_as_copies() {
        let source = "/* \u{3042} \u{1f600} */ var o = { m(a) { return () => a; }, get g() { return 1; }, async *n() {} };
            class C { static s = 1; #p() {} k() { return function inner(x, y) { return x + y; } } }
            [function () { return '\u{3044}'; }, (a, b) => a]";
        let full = texts(DebugInfoMode::Full, source.as_bytes());
        let has = |text: &str| full.iter().flatten().any(|s| s == text.as_bytes());
        assert!(has("function inner(x, y) { return x + y; }") && has("function () { return '\u{3044}'; }"));
        assert_eq!(texts(DebugInfoMode::SharedSource, source.as_bytes()), full);
        assert!(texts(DebugInfoMode::StripSource, source.as_bytes()).iter().all(Option::is_none));
        // Bytes that are no UTF-8: ranges count the bytes of the text.
        let raw = b"/* \x80\xff */ function f() { return 1; /* \xe3\x81 */ } function g() {}";
        assert_eq!(texts(DebugInfoMode::SharedSource, raw), texts(DebugInfoMode::Full, raw));
    }
}
