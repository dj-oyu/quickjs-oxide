//! Run with the interpreter only: `cargo test -p frontend --features oxide-core/stock`.
use frontend::engine::api::core::compile::{Parsed, ParsedKind};
use frontend::engine::api::image::{DebugInfoMode, publish_script};

// What the kernel gives the machine-code side, which `stock` never enters.
#[unsafe(no_mangle)]
extern "C" fn native_poll() -> i32 {
    0
}
#[unsafe(no_mangle)]
extern "C" fn publish_code(_: *const u32, _: usize) {}
#[unsafe(no_mangle)]
extern "C" fn report(_: *const u8) {}

fn texts(mode: DebugInfoMode, source: &[u8]) -> Vec<Option<Vec<u8>>> {
    let mut rt = oxide_core::Runtime::new(oxide_core::RuntimeOptions::default()).unwrap();
    publish_script(&mut rt, source, "a.js", mode).unwrap();
    rt.units().all().map(|(_, unit)| unit.source().map(<[u8]>::to_vec)).collect()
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

/// The code image of a script, compiled in two passes or by way of [`Parsed`].
fn image(source: &[u8], ahead: bool) -> Result<Vec<u8>, String> {
    let mut rt = oxide_core::Runtime::new(oxide_core::RuntimeOptions::default()).unwrap();
    let mode = DebugInfoMode::SharedSource;
    let function = if ahead {
        let mut parsed = Parsed::new(ParsedKind::Script, "a.js", source, mode)
            .map_err(|error| error.to_string())?;
        parsed.script(&mut rt.compiler())?
    } else {
        publish_script(&mut rt, source, "a.js", mode)?
    };
    oxide_core::bytecode::image::encode_script(&rt, function).map_err(|e| e.to_string())
}

#[test]
fn a_text_parsed_ahead_gives_the_same_code() {
    for source in [
        "var a = 1; function f(x = a, [y, ...z] = [], {w} = {}) { try { return () => arguments[0] + w; } finally { a++; } }",
        "class A extends B { #p = 1; static q = () => this; constructor(o) { super(...o); this.#p ||= 2; } static { this.r = new.target; } get [a.b]() { return super.b; } }",
        "async function* g() { for await (const [x] of y) { if (x) break; yield* x; } } label: for (let i = 0; i < 3; i++) { for (const k in o) { if (k) continue label; (() => i)(); } }",
        "[{a: [b]}, {c} = {}] = d; f(({a}) => a, async (b) => { await b; }, /x[/]/g, `a${`b${c}`}`); switch (a) { case 1: let z; default: z = () => z; }",
        "'use strict'; (function () { return typeof q === 'undefined' ? this : eval; })() ?? a?.b?.[c]?.(d);",
    ] {
        assert_eq!(image(source.as_bytes(), true), image(source.as_bytes(), false), "{source}");
    }
    // More files, if there are any at hand. The two paths may number the
    // captures of a function in another order (and the image has a checksum).
    let names = option_env!("OXIDE_SCRIPTS").unwrap_or("");
    for name in names.split(':').filter(|name| !name.is_empty()) {
        let source = std::fs::read(name).unwrap();
        match (image(&source, true), image(&source, false)) {
            (Ok(ahead), Ok(streamed)) => {
                assert_eq!(ahead.len(), streamed.len(), "{name}");
                let other = ahead.iter().zip(&streamed).filter(|(a, b)| a != b).count();
                assert!(other <= 8 + ahead.len() / 500, "{name}: {other}");
            }
            (ahead, streamed) => assert_eq!(ahead, streamed, "{name}"),
        }
    }
}

#[test]
fn nested_brackets_are_patterns_or_literals() {
    for good in [
        "[{a: [b]}, {c}, [d]];",
        "[{a: [b]}, {c} = {}, [d] = []] = [];",
        "[{a: [b] = [{}]} = {}, ...[c]] = [];",
        "({a: {b: {c}}} = {a: {b: {c: 1}}});",
        "f(({a: [b]}) => b, ({a}, [b] = []) => ({a}), {a: ({b}) => [b]});",
        "f(async ({a}) => [a], async([a]));",
        "x = {a: [b, {c: (d) => d}], e: ([f]) => f};",
        "function* g() { [(yield)] ; ({a: [yield]}); }",
        "[a, b] = [b, a]; [[a]] = [[b]];",
        "for ({a: [b]} of c); for ([{a}] of c);",
    ] {
        let code = image(good.as_bytes(), true);
        assert!(code.is_ok() && code == image(good.as_bytes(), false), "{good}");
    }
    for bad in [
        "[{a: [b]}, {c}, [1]] = [];",
        "({a: {b: 1}} = 1);",
        "[{a: 1} = {}];",
        "f(({a: [b]})\n=> b);",
        "({a = 1});",
        "[{a = 1}];",
        "f((a, {b}) = 1);",
    ] {
        let error = image(bad.as_bytes(), true);
        assert!(error.is_err() && error == image(bad.as_bytes(), false), "{bad}");
    }
}

#[test]
fn leaving_a_for_await_awaits_return() {
    let source = b"var log = []; function it() { let i = 0; return { [Symbol.asyncIterator]() { return this; },
          next() { return Promise.resolve({ value: i++, done: i > 3 }); },
          return() { log.push('r'); return new Promise((ok) => Promise.resolve().then(() => { log.push('s'); ok({}); })); } }; }
        async function a() { for await (const x of it()) { if (x == 1) break; } log.push('a'); }
        async function b() { for await (const x of it()) return log.push('v'); }
        async function c() { o: for (;;) for await (const x of it()) break o; log.push('c'); }
        async function d() { for await (const x of it()); log.push('d'); }
        async function f() { try { for await (const x of { [Symbol.asyncIterator]() { return { next() { return { value: 1 }; }, return() { return 1; } }; } }) break; } catch (e) { log.push(e.name); } }
        a().then(b).then(() => log.push('b')).then(c).then(d).then(f);";
    for ahead in [false, true] {
        let mut rt = oxide_core::Runtime::new(oxide_core::RuntimeOptions::default()).unwrap();
        rt.backend_mode(2);
        let run = |rt: &mut oxide_core::Runtime, source: &[u8]| {
            let mode = DebugInfoMode::Full;
            let f = if ahead {
                Parsed::new(ParsedKind::Script, "a.js", source, mode).unwrap().script(&mut rt.compiler())
            } else {
                publish_script(rt, source, "a.js", mode)
            }
            .unwrap();
            rt.run_script(f).ok().unwrap()
        };
        run(&mut rt, source);
        rt.run_jobs().ok().unwrap();
        let log = run(&mut rt, b"log.join()");
        assert_eq!(rt.display(log).unwrap(), "r,s,a,v,r,s,b,r,s,c,d,TypeError");
    }
}

#[test]
fn a_chain_ends_with_its_expression() {
    let source = |text: &str| image(text.as_bytes(), false).is_ok();
    for text in [
        "a?.r();a=1", "a?.r;a++", "a?.r;++a", "a?.b;for(a in o);", "a?.b;[a]=o", "[a?.b].c=1",
        "f(a?.b).c=1", "o[a?.b]=1", "(a?.b).c=1", "a?.b.c;({a}=o)", "a?.b[c?.d]", "c?a?.b:d=1",
        "`${a?.b}`.c=1", "(()=>a?.b).c=1", "a?.b(c=1)", "for(o[a?.b] of x);", "[o[a?.b]]=x",
    ] {
        assert!(source(text), "{text}");
    }
    for text in [
        "a?.b=1", "(a?.b)=1", "a?.b.c+=1", "a?.b++", "++(a?.b)", "for(a?.b of x);", "[a?.b]=x",
        "a?.b()=1",
    ] {
        assert!(!source(text), "{text}");
    }
}
