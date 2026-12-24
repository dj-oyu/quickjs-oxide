//! `JSON`: `parse` with a reviver and the JSON.parse source text access
//! proposal's `context.source`, `stringify`, and `rawJSON`/`isRawJSON`. The
//! parser reports QuickJS's messages; the serializer is the spec's
//! `SerializeJSONProperty` over the internal methods, so proxies, getters and
//! `toJSON` are observed in spec order.

use crate::heap::atom::KeyKind;
use crate::heap::string::StringRepr;
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Native, define, methods, to_string_tag};
use crate::ErrorKind;
use crate::PropertyKey;
use crate::heap::object::{InternalTag, ObjectKind};
use crate::heap::{Heap, HeapError};
use crate::runtime::{Intrinsic, Names};
use crate::shape::PropertyFlags;
use crate::value::{Kind, ObjectId, Value};
use crate::value::{ShapeId, StringId};
use crate::vm::native::CallSite;
use crate::vm::object as internal;
use crate::vm::{Cx, Throw, error, number, ops, property};

/// QuickJS's nesting limit for `JSON.parse`.
const MAX_DEPTH: usize = 10_891;
const INITIAL_SLOTS: u32 = 4;

pub(super) fn install(cx: &mut Cx<'_>) -> Result<(), HeapError> {
    let object_prototype = cx.realm.intrinsic(Intrinsic::ObjectPrototype);
    let json = super::plain_object(cx, Some(object_prototype), 6)?;
    methods(
        cx,
        json,
        &[
            Native::JsonIsRawJson,
            Native::JsonParse,
            Native::JsonRawJson,
            Native::JsonStringify,
        ],
    )?;
    to_string_tag(cx, json, "JSON")?;
    let global = cx.realm.global();
    define(cx, global, "JSON", Value::object(json), super::hidden())
}

// ---- parse ----

/// What a parse records for the reviver: each value with its source span
/// (primitives) or its children (containers).
enum Record {
    Primitive {
        value: Value,
        start: usize,
        end: usize,
    },
    Array {
        value: Value,
        elements: Vec<Record>,
    },
    Object {
        value: Value,
        entries: Vec<(PropertyKey, Record)>,
    },
}

impl Record {
    fn value(&self) -> Value {
        match self {
            Record::Primitive { value, .. }
            | Record::Array { value, .. }
            | Record::Object { value, .. } => *value,
        }
    }

    fn entry(&self, key: PropertyKey) -> Option<&Record> {
        let Record::Object { entries, .. } = self else {
            return None;
        };
        // Of duplicate names the last one's record, whose value the object
        // keeps (QuickJS finds the first one's in records of up to eight
        // members).
        entries
            .iter()
            .rev()
            .find(|(name, _)| *name == key)
            .map(|(_, record)| record)
    }
}

enum Failure {
    /// A syntax error at a unit index.
    Syntax(String, usize),
    Throw(Throw),
}

impl From<Throw> for Failure {
    fn from(throw: Throw) -> Self {
        Failure::Throw(throw)
    }
}

type Parsed<T> = Result<T, Failure>;

// Only the rooted ID survives an allocation. A view borrows the heap for a
// single scan; the borrow ends before inserting an atom or allocating a value.
#[derive(Clone, Copy)]
enum Source<'a> {
    Js(StringId),
    Module(&'a [u16]),
}

#[derive(Clone, Copy)]
enum Input<'a> {
    Latin(&'a [u8]),
    Wide(&'a [u16]),
}

impl<'a> Source<'a> {
    fn view(self, heap: &'a Heap) -> Input<'a> {
        match self {
            Self::Module(s) => Input::Wide(s),
            Self::Js(id) => match heap.string(id).repr() {
                StringRepr::OneByte(bytes) => Input::Latin(bytes),
                StringRepr::TwoByte(units) => Input::Wide(units),
            },
        }
    }
}

impl<'a> Input<'a> {
    fn len(self) -> usize {
        match self {
            Self::Latin(s) => s.len(),
            Self::Wide(s) => s.len(),
        }
    }

    fn get(self, i: usize) -> Option<u16> {
        match self {
            Self::Latin(s) => s.get(i).copied().map(u16::from),
            Self::Wide(s) => s.get(i).copied(),
        }
    }

    fn slice(self, start: usize, end: usize) -> Self {
        match self {
            Self::Latin(s) => Self::Latin(&s[start..end]),
            Self::Wide(s) => Self::Wide(&s[start..end]),
        }
    }

    fn to_vec(self) -> Vec<u16> {
        match self {
            Self::Latin(s) => s.iter().copied().map(u16::from).collect(),
            Self::Wide(s) => s.to_vec(),
        }
    }

    fn starts(self, at: usize, word: &str) -> bool {
        word.bytes()
            .enumerate()
            .all(|(i, b)| self.get(at + i) == Some(u16::from(b)))
    }

    fn number(self) -> Value {
        number::number(match self {
            // The number scanner only consumes ASCII digits, signs, point and exponent.
            Self::Latin(s) => number::parse_trimmed(core::str::from_utf8(s).expect("JSON number")),
            Self::Wide(s) => number::parse(s),
        })
    }
}

enum Token<'a> {
    Plain(Input<'a>),
    Escaped(Vec<u16>),
}

impl Token<'_> {
    fn repr(self) -> StringRepr {
        match self {
            Self::Plain(Input::Latin(s)) => StringRepr::OneByte(s.into()),
            Self::Plain(Input::Wide(s)) => StringRepr::from_units(s),
            Self::Escaped(s) => StringRepr::from_units(&s),
        }
    }
}

/// A recursive-descent parser over the text's UTF-16 units. Every value it
/// makes is left on the root stack; a container's children are popped once
/// defined unless the reviver needs their records.
struct Parser<'a> {
    source: Source<'a>,
    cursor: usize,
    records: bool,
    /// QuickJS's extended JSON (`type: "json5"` modules): comments, single
    /// quotes, identifier keys, trailing commas, `+`, `.5`, hexadecimal,
    /// octal and binary numbers, `NaN` and `Infinity`.
    extended: bool,
    /// Units standing for invalid UTF-8 of a module's bytes, sorted.
    invalid: &'a [u32],
    /// Units QuickJS's byte columns do not count, sorted: among the
    /// invalid ones, the stray continuation bytes.
    no_column: &'a [u32],
}

fn heap_failure(cx: &mut Cx<'_>, error: HeapError) -> Failure {
    Failure::Throw(error::heap_error(cx, error))
}

// The array keeps the sibling and all parent shapes alive even if parsing
// the next element triggers GC. Only plain named fields occupy these slots.
fn sibling_layout(heap: &Heap, value: Value, chain: &mut [ShapeId], used: usize) -> usize {
    let Some(id) = value.as_object() else {
        return 0;
    };
    let mut next = heap.shape_of(id);
    if used != 0 && chain[used - 1] == next {
        return used;
    }
    let leaf = heap.shape(next);
    let count = leaf.count as usize;
    if leaf.kind != ObjectKind::Ordinary || count > chain.len() {
        return 0;
    }
    for slot in chain[..count].iter_mut().rev() {
        let shape = heap.shape(next);
        let Some(parent) = shape.parent else { return 0 };
        let KeyKind::String(id) = shape.key.kind() else {
            return 0;
        };
        let StringRepr::OneByte(key) = heap.string(id).repr() else {
            return 0;
        };
        // Exact byte matching may bypass string() only for unescaped keys.
        if shape.flags != PropertyFlags::DEFAULT
            || key.iter().any(|&b| b < 0x20 || b == b'"' || b == b'\\')
        {
            return 0;
        }
        *slot = next;
        next = parent;
    }
    count
}

impl Parser<'_> {
    fn peek(&self, src: Input<'_>) -> Option<u16> {
        src.get(self.cursor)
    }

    fn eat(&mut self, src: Input<'_>, byte: u8) -> bool {
        if self.peek(src) == Some(u16::from(byte)) {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    fn peek_at(&self, src: Input<'_>, offset: usize) -> Option<u16> {
        src.get(self.cursor + offset)
    }

    /// Skips whitespace and, in extended mode, comments; an unterminated
    /// block comment is an error.
    fn skip_space(&mut self, src: Input<'_>) -> Parsed<()> {
        loop {
            while self.peek(src).is_some_and(|unit| {
                matches!(unit, 0x09 | 0x0a | 0x0d | 0x20)
                    || (self.extended && matches!(unit, 0x0b | 0x0c))
            }) {
                self.cursor += 1;
            }
            if !self.extended || self.peek(src) != Some(0x2f) {
                return Ok(());
            }
            match self.peek_at(src, 1) {
                Some(0x2f) => {
                    self.cursor += 2;
                    while self
                        .peek(src)
                        .is_some_and(|unit| !matches!(unit, 0x0a | 0x0d | 0x2028 | 0x2029))
                    {
                        self.cursor += 1;
                    }
                    if matches!(self.peek(src), Some(0x2028 | 0x2029)) {
                        self.cursor += 1;
                    }
                }
                Some(0x2a) => {
                    let start = self.cursor;
                    self.cursor += 2;
                    loop {
                        let Some(unit) = self.peek(src) else {
                            return Err(Failure::Syntax(
                                "unexpected end of comment".to_owned(),
                                start,
                            ));
                        };
                        if unit == 0x2a && self.peek_at(src, 1) == Some(0x2f) {
                            self.cursor += 2;
                            break;
                        }
                        self.cursor += 1;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// Whether `unit` starts a number here.
    fn starts_number(&self, src: Input<'_>, unit: u16) -> bool {
        matches!(unit, 0x2d | 0x30..=0x39)
            || (self.extended
                && (unit == 0x2b || (unit == 0x2e && self.peek_at(src, 1).is_some_and(is_digit))))
    }

    fn is_invalid(&self, at: usize) -> bool {
        !self.invalid.is_empty() && self.invalid.binary_search(&(at as u32)).is_ok()
    }

    /// Whether the unit at `at` stands for a stray continuation byte.
    fn is_continuation(&self, at: usize) -> bool {
        self.is_invalid(at) && self.no_column.binary_search(&(at as u32)).is_ok()
    }

    /// QuickJS's `Unexpected token '%c'` of the first byte at `at` (or the
    /// end), read back by `JS_NewString`: a NUL ends the text, any other
    /// non-ASCII byte is U+FFFD, and a stray continuation byte swallows the
    /// closing quote.
    fn unexpected_token<T>(&self, src: Input<'_>, at: usize) -> Parsed<T> {
        let message = match src.get(at) {
            None | Some(0) => "Unexpected token '".to_owned(),
            Some(_) if self.is_continuation(at) => "Unexpected token '\u{fffd}".to_owned(),
            Some(unit) if unit < 0x80 && !self.is_invalid(at) => {
                format!("Unexpected token '{}'", unit as u8 as char)
            }
            Some(_) => "Unexpected token '\u{fffd}'".to_owned(),
        };
        Err(Failure::Syntax(message, self.cursor))
    }

    /// An error at unit `at` rather than at the cursor.
    fn syntax_at<T>(&self, message: &str, at: usize) -> Parsed<T> {
        Err(Failure::Syntax(message.to_owned(), at))
    }

    /// QuickJS's byte-level parser meets invalid UTF-8 here.
    fn bad_utf8<T>(&self, at: usize) -> Parsed<T> {
        Err(Failure::Syntax("Bad UTF-8 sequence".to_owned(), at))
    }

    fn syntax<T>(&self, message: &str) -> Parsed<T> {
        Err(Failure::Syntax(message.to_owned(), self.cursor))
    }

    fn document(&mut self, cx: &mut Cx<'_>) -> Parsed<(Value, Option<Record>)> {
        let parsed = self.value(cx, 0, &[])?;
        let src = self.source.view(cx.heap);
        self.skip_space(src)?;
        if self.cursor != src.len() {
            return self.syntax("unexpected data at the end");
        }
        Ok(parsed)
    }

    fn value(
        &mut self,
        cx: &mut Cx<'_>,
        depth: usize,
        layout: &[ShapeId],
    ) -> Parsed<(Value, Option<Record>)> {
        let src = self.source.view(cx.heap);
        self.skip_space(src)?;
        let Some(unit) = self.peek(src) else {
            return self.syntax("Unexpected end of JSON input");
        };
        let start = self.cursor;
        // `json_next_token` rejects any byte past ASCII in token context.
        if self.is_invalid(start) {
            return self.syntax("unexpected character");
        }
        // QuickJS's budget runs out at a value nested this deep, a leaf
        // included (an empty innermost container is one value shallower).
        if depth > MAX_DEPTH {
            return self.syntax("stack overflow");
        }
        let value = match unit {
            0x7b | 0x5b => {
                if !cx.heap.vm.enter_native() {
                    return self.syntax("stack overflow");
                }
                let result = if unit == 0x7b {
                    self.object(cx, depth, layout)
                } else {
                    self.array(cx, depth)
                };
                cx.heap.vm.leave_native();
                return result;
            }
            0x22 | 0x27 if unit == 0x22 || self.extended => {
                let repr = self.string(src)?.repr();
                cx.heap
                    .alloc_string_repr(repr)
                    .map(Value::string)
                    .map_err(|e| heap_failure(cx, e))?
            }
            _ if self.starts_number(src, unit) => self.number(src)?,
            _ if is_identifier_start(unit) => {
                while self.peek(src).is_some_and(is_identifier_continue) {
                    self.cursor += 1;
                }
                match src.slice(start, self.cursor) {
                    word if ascii_eq(word, "true") => Value::TRUE,
                    word if ascii_eq(word, "false") => Value::FALSE,
                    word if ascii_eq(word, "null") => Value::NULL,
                    word if self.extended && ascii_eq(word, "NaN") => Value::number(f64::NAN),
                    word if self.extended && ascii_eq(word, "Infinity") => {
                        Value::number(f64::INFINITY)
                    }
                    word => {
                        let word = String::from_utf16_lossy(&word.to_vec());
                        return self.syntax(&format!("unexpected token: '{word}'"));
                    }
                }
            }
            _ if unit >= 0x80 => return self.syntax("unexpected character"),
            0 => return self.syntax("unexpected token: ''"),
            _ => {
                let unit = char::from(unit as u8);
                return self.syntax(&format!("unexpected token: '{unit}'"));
            }
        };
        cx.heap.roots().push(value);
        let record = self.records.then_some(Record::Primitive {
            value,
            start,
            end: self.cursor,
        });
        Ok((value, record))
    }

    fn object(
        &mut self,
        cx: &mut Cx<'_>,
        depth: usize,
        mut layout: &[ShapeId],
    ) -> Parsed<(Value, Option<Record>)> {
        self.cursor += 1;
        let prototype = cx.realm.intrinsic(Intrinsic::ObjectPrototype);
        let object = cx
            .heap
            .alloc_object(ObjectKind::Ordinary, Some(prototype), INITIAL_SLOTS)
            .map_err(|error| heap_failure(cx, error))?;
        cx.heap.roots().push(Value::object(object));
        let mark = cx.heap.roots().mark();
        let mut entries = Vec::new();
        let src = self.source.view(cx.heap);
        self.skip_space(src)?;
        if !self.eat(src, b'}') {
            loop {
                let src = self.source.view(cx.heap);
                self.skip_space(src)?;
                if self.is_invalid(self.cursor) {
                    return self.syntax("unexpected character");
                }
                // Advance only on exact matches so a different key, duplicate
                // or shortened row never needs rollback.
                let predicted = layout.first().copied().filter(|&next| {
                    let Input::Latin(bytes) = src else {
                        return false;
                    };
                    let KeyKind::String(id) = cx.heap.shape(next).key.kind() else {
                        return false;
                    };
                    let StringRepr::OneByte(key) = cx.heap.string(id).repr() else {
                        return false;
                    };
                    let pos = self.cursor;
                    let end = pos + key.len() + 1;
                    if bytes.get(end) != Some(&b'"')
                        || bytes[pos] != b'"'
                        || bytes[pos + 1..end] != **key
                    {
                        return false;
                    }
                    self.cursor = end + 1;
                    true
                });
                let key = if let Some(next) = predicted {
                    cx.heap.shape(next).key
                } else {
                    layout = &[];
                    let name = match self.peek(src) {
                        Some(0x22) => self.string(src)?,
                        Some(0x27) if self.extended => self.string(src)?,
                        Some(unit) if self.extended && is_identifier_start(unit) => {
                            let start = self.cursor;
                            while self.peek(src).is_some_and(is_identifier_continue) {
                                self.cursor += 1;
                            }
                            Token::Plain(src.slice(start, self.cursor))
                        }
                        Some(unit) if unit >= 0x80 => return self.syntax("unexpected character"),
                        None => return self.syntax("expecting property name"),
                        _ => return self.syntax("expecting property name"),
                    };
                    let lookup = match name {
                        Token::Plain(Input::Latin(bytes)) => cx.heap.lookup_latin1(bytes),
                        Token::Plain(Input::Wide(units)) => cx.heap.lookup_units(units),
                        Token::Escaped(units) => cx.heap.lookup_units(&units),
                    };
                    let key = cx
                        .heap
                        .finish_key(lookup)
                        .map_err(|error| heap_failure(cx, error))?;
                    // Parsing the value allocates; the entry keeps the key too.
                    if let Some(key) = key.heap_value() {
                        cx.heap.roots().push(key);
                    }
                    key
                };
                let src = self.source.view(cx.heap);
                self.skip_space(src)?;
                if !self.eat(src, b':') {
                    return self.syntax("expecting ':'");
                }
                let (value, record) = self.value(cx, depth + 1, &[])?;
                if let Some(next) = predicted {
                    let slot = cx.heap.shape(next).slot;
                    if slot < cx.heap.header(object).slots().len {
                        cx.heap.set_raw_slot(object, slot, value);
                        cx.heap.objects.get_mut(object.index()).shape = next;
                    } else {
                        // An exact prefix proves absence. Grow through the same
                        // allocation and GC accounting as an unpredicted row.
                        cx.heap
                            .add_property(object, key, PropertyFlags::DEFAULT, value)
                            .map_err(|error| heap_failure(cx, error))?;
                    }
                    layout = &layout[1..];
                } else if !cx.heap.try_init_named(object, key, value) {
                    internal::create_data_property(cx, object, key, value)?;
                }
                match record {
                    Some(record) => entries.push((key, record)),
                    None => cx.heap.roots().truncate(mark),
                }
                let src = self.source.view(cx.heap);
                self.skip_space(src)?;
                if self.eat(src, b',') {
                    self.skip_space(src)?;
                    if self.extended && self.eat(src, b'}') {
                        break;
                    }
                    continue;
                }
                if !self.eat(src, b'}') {
                    return self.syntax("expecting '}'");
                }
                break;
            }
        }
        let value = Value::object(object);
        let record = self.records.then_some(Record::Object { value, entries });
        Ok((value, record))
    }

    fn array(&mut self, cx: &mut Cx<'_>, depth: usize) -> Parsed<(Value, Option<Record>)> {
        self.cursor += 1;
        let array = internal::array_create(cx, 0)?;
        cx.heap.roots().push(Value::object(array));
        let mark = cx.heap.roots().mark();
        let mut elements = Vec::new();
        // Bound speculative capacity and stack cost per nested array.
        let mut predict = matches!(self.source.view(cx.heap), Input::Latin(_));
        let mut chain = [ShapeId(0); 8];
        let mut count = 0;
        let src = self.source.view(cx.heap);
        self.skip_space(src)?;
        if !self.eat(src, b']') {
            loop {
                let (value, record) = self.value(cx, depth + 1, &chain[..count])?;
                cx.heap
                    .push_element(array, value)
                    .map_err(|error| heap_failure(cx, error))?;
                match record {
                    Some(record) => elements.push(record),
                    None => cx.heap.roots().truncate(mark),
                }
                let src = self.source.view(cx.heap);
                self.skip_space(src)?;
                if self.eat(src, b',') {
                    self.skip_space(src)?;
                    if self.extended && self.eat(src, b']') {
                        break;
                    }
                    if predict {
                        count = sibling_layout(cx.heap, value, &mut chain, count);
                        predict = count != 0;
                    }
                    continue;
                }
                if !self.eat(src, b']') {
                    return self.syntax("expecting ']'");
                }
                break;
            }
        }
        let value = Value::object(array);
        let record = self.records.then_some(Record::Array { value, elements });
        Ok((value, record))
    }

    fn string<'s>(&mut self, src: Input<'s>) -> Parsed<Token<'s>> {
        let separator = self.peek(src).unwrap_or(0x22);
        self.cursor += 1;
        // Borrow the unescaped span. On the first escape, continue with
        // the existing decoder, retaining source offsets for the reviver.
        let start = self.cursor;
        // Module input may have invalid byte markers or single-quoted strings.
        #[cfg(not(feature = "stock"))]
        if separator == 0x22 && self.invalid.is_empty() && src.len() - start >= 16 {
            self.cursor += match src {
                Input::Latin(bytes) => crate::neon::json_latin1(&bytes[start..]),
                Input::Wide(units) => crate::neon::plain_json(&units[start..]),
            };
        }
        while let Some(unit) = self.peek(src) {
            if self.is_invalid(self.cursor) || unit < 0x20 || unit == 0x5c {
                break;
            }
            self.cursor += 1;
            if unit == separator {
                return Ok(Token::Plain(src.slice(start, self.cursor - 1)));
            }
        }
        match src {
            Input::Latin(bytes) => self.decode(bytes, start, separator),
            Input::Wide(units) => self.decode(units, start, separator),
        }
        .map(Token::Escaped)
    }

    // Dispatch once per escaped string, including the cold error paths.
    fn decode<T: Copy + Into<u16>>(
        &mut self,
        units: &[T],
        start: usize,
        separator: u16,
    ) -> Parsed<Vec<u16>> {
        let mut output = Vec::new();
        let mut span = start;
        loop {
            let Some(unit) = units.get(self.cursor).copied().map(Into::into) else {
                return self.syntax("Unexpected end of JSON input");
            };
            if self.is_invalid(self.cursor) {
                return self.bad_utf8(self.cursor);
            }
            self.cursor += 1;
            match unit {
                _ if unit == separator => {
                    output.extend(units[span..self.cursor - 1].iter().copied().map(Into::into));
                    return Ok(output);
                }
                0x00..=0x1f => {
                    return self
                        .syntax_at("Bad control character in string literal", self.cursor - 1);
                }
                0x5c => {
                    output.extend(units[span..self.cursor - 1].iter().copied().map(Into::into));
                    let Some(escaped) = units.get(self.cursor).copied().map(Into::into) else {
                        return self.syntax("Unexpected end of JSON input");
                    };
                    self.cursor += 1;
                    output.push(match escaped {
                        0x5c | 0x2f => escaped,
                        _ if escaped == separator => escaped,
                        0x76 if self.extended => 0x0b,
                        0x0a if self.extended => {
                            span = self.cursor;
                            continue;
                        }
                        0x62 => 0x08,
                        0x66 => 0x0c,
                        0x6e => 0x0a,
                        0x72 => 0x0d,
                        0x74 => 0x09,
                        0x75 => {
                            let mut value = 0u16;
                            for _ in 0..4 {
                                let Some(digit) = units
                                    .get(self.cursor)
                                    .copied()
                                    .map(Into::into)
                                    .and_then(hex_value)
                                else {
                                    return self.syntax("Bad Unicode escape");
                                };
                                self.cursor += 1;
                                value = value << 4 | u16::from(digit);
                            }
                            value
                        }
                        _ => return self.syntax_at("Bad escaped character", self.cursor - 1),
                    });
                    span = self.cursor;
                }
                _ => {}
            }
        }
    }

    fn digits(&mut self, src: Input<'_>) {
        while self.peek(src).is_some_and(is_digit) {
            self.cursor += 1;
        }
    }

    fn number(&mut self, src: Input<'_>) -> Parsed<Value> {
        let start = self.cursor;
        let negative = self.eat(src, b'-');
        if !negative && self.extended {
            self.eat(src, b'+');
        }
        if self.extended {
            let sign = if negative { -1.0 } else { 1.0 };
            if src.starts(self.cursor, "Infinity") {
                self.cursor += "Infinity".len();
                return Ok(Value::number(sign * f64::INFINITY));
            }
            if src.starts(self.cursor, "NaN") {
                self.cursor += "NaN".len();
                return Ok(Value::number(f64::NAN));
            }
            let radix = match (self.peek(src), self.peek_at(src, 1)) {
                (Some(0x30), Some(0x78 | 0x58)) => Some(16),
                (Some(0x30), Some(0x6f | 0x4f)) => Some(8),
                (Some(0x30), Some(0x62 | 0x42)) => Some(2),
                _ => None,
            };
            if let Some(radix) = radix {
                self.cursor += 2;
                let digit = |unit: u16| hex_value(unit).filter(|&d| u32::from(d) < radix);
                if self.peek(src).and_then(digit).is_none() {
                    return self.unexpected_token(src, self.cursor);
                }
                let mut value = 0.0f64;
                while let Some(d) = self.peek(src).and_then(digit) {
                    value = value * f64::from(radix) + f64::from(d);
                    self.cursor += 1;
                }
                return Ok(number::number(if negative { -value } else { value }));
            }
            if self.peek(src) == Some(0x2e) {
                self.digits_after_point(src)?;
                return Ok(src.slice(start, self.cursor).number());
            }
        }
        match self.peek(src) {
            None => return self.syntax("Unexpected token '"),
            Some(0x30) => {
                self.cursor += 1;
                if self.peek(src).is_some_and(is_digit) {
                    return self.syntax("Unexpected number");
                }
            }
            Some(0x31..=0x39) => self.digits(src),
            Some(_) => return self.unexpected_token(src, self.cursor),
        }
        if self.peek(src) == Some(0x2e) {
            self.digits_after_point(src)?;
            return Ok(src.slice(start, self.cursor).number());
        }
        let end = self.cursor;
        self.exponent(src)?;
        // Small integers need no decimal/exponent conversion. Keep -0 signed.
        if self.cursor == end
            && !negative
            && !self.extended
            && let Some(n) = crate::heap::string::array_index(
                end - start,
                (start..end).map(|i| src.get(i).unwrap()),
            )
        {
            return Ok(number::number(f64::from(n)));
        }
        Ok(src.slice(start, self.cursor).number())
    }

    /// A fraction from its point, then an exponent.
    fn digits_after_point(&mut self, src: Input<'_>) -> Parsed<()> {
        self.cursor += 1;
        if !self.peek(src).is_some_and(is_digit) {
            return self.syntax("Unterminated fractional number");
        }
        self.digits(src);
        self.exponent(src)
    }

    fn exponent(&mut self, src: Input<'_>) -> Parsed<()> {
        if matches!(self.peek(src), Some(0x65 | 0x45)) {
            self.cursor += 1;
            if matches!(self.peek(src), Some(0x2b | 0x2d)) {
                self.cursor += 1;
            }
            if !self.peek(src).is_some_and(is_digit) {
                return self.syntax("Exponent part is missing a number");
            }
            self.digits(src);
        }
        Ok(())
    }
}

fn is_digit(unit: u16) -> bool {
    (0x30..=0x39).contains(&unit)
}

fn is_identifier_start(unit: u16) -> bool {
    matches!(unit, 0x41..=0x5a | 0x61..=0x7a | 0x24 | 0x5f)
}

fn is_identifier_continue(unit: u16) -> bool {
    is_identifier_start(unit) || is_digit(unit)
}

fn hex_value(unit: u16) -> Option<u8> {
    char::from_u32(u32::from(unit))?
        .to_digit(16)
        .map(|digit| digit as u8)
}

fn ascii_eq(units: Input<'_>, text: &str) -> bool {
    units.len() == text.len() && units.starts(0, text)
}

fn parse_text(
    cx: &mut Cx<'_>,
    id: StringId,
    records: bool,
) -> Result<(Value, Option<Record>), Throw> {
    let mut parser = Parser {
        source: Source::Js(id),
        cursor: 0,
        records,
        extended: false,
        invalid: &[],
        no_column: &[],
    };
    match parser.document(cx) {
        Ok(parsed) => Ok(parsed),
        Err(Failure::Syntax(message, at)) => {
            let (line, column) = position(parser.source.view(cx.heap), at);
            Err(error::throw_located(
                cx,
                ErrorKind::Syntax,
                &message,
                "<input>",
                line,
                column,
            ))
        }
        Err(Failure::Throw(throw)) => Err(throw),
    }
}

/// The one-based line and column of unit `at`: LF ends a line.
fn position(src: Input<'_>, at: usize) -> (u32, u32) {
    let (mut line, mut column) = (1, 1);
    for i in 0..at.min(src.len()) {
        if src.get(i) == Some(0x0a) {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

/// The value of a JSON module `file` (`extended`: a JSON5 module, QuickJS's
/// extended JSON); `invalid` marks the units of invalid UTF-8.
pub(crate) fn json_module_text(
    cx: &mut Cx<'_>,
    text: &crate::vm::module::JsonText,
    file: &str,
    extended: bool,
) -> Result<Value, Throw> {
    let mut parser = Parser {
        source: Source::Module(&text.units),
        cursor: 0,
        records: false,
        extended,
        invalid: &text.invalid,
        no_column: &text.no_column,
    };
    match parser.document(cx) {
        Ok((value, _)) => Ok(value),
        Err(Failure::Syntax(message, at)) => {
            let (line, column) = position_skipping(&text.units, at, &text.no_column);
            Err(error::throw_at(
                cx,
                ErrorKind::Syntax,
                &message,
                file,
                line,
                column,
            ))
        }
        Err(Failure::Throw(throw)) => Err(throw),
    }
}

/// [`position`] where the units of `no_column` add no column.
fn position_skipping(units: &[u16], at: usize, no_column: &[u32]) -> (u32, u32) {
    let (line, column) = position(Input::Wide(units), at);
    let line_start = at + 1 - column as usize;
    let skipped = no_column
        .iter()
        .filter(|&&index| (line_start..at).contains(&(index as usize)))
        .count();
    (line, column - skipped as u32)
}

/// `JSON.parse(text, reviver)`.
pub(super) fn parse(cx: &mut Cx<'_>, site: CallSite) -> Result<Value, Throw> {
    let text = site.arg(cx, 0);
    let text = ops::to_string(cx, text)?;
    cx.heap.roots().push(text);
    let id = text.as_string().unwrap();
    let reviver = site.arg(cx, 1);
    let revive = ops::is_callable(cx.heap, reviver);
    let (value, record) = parse_text(cx, id, revive)?;
    if !revive {
        return Ok(value);
    }
    let prototype = cx.realm.intrinsic(Intrinsic::ObjectPrototype);
    let root = cx
        .heap
        .alloc_object(ObjectKind::Ordinary, Some(prototype), 1)
        .map_err(|error| error::heap_error(cx, error))?;
    cx.heap.roots().push(Value::object(root));
    let empty = Names::key(cx.realm.names.empty);
    internal::create_data_property(cx, root, empty, value)?;
    let mut reviving = Reviving {
        source: id,
        reviver,
        depth: 0,
    };
    reviving.internalize(cx, root, empty, record.as_ref())
}

struct Reviving {
    source: StringId,
    reviver: Value,
    /// Nested `InternalizeJSONProperty` calls.
    depth: usize,
}

/// The most nested `InternalizeJSONProperty` calls: the holder's, then one
/// per value, as deep as QuickJS 2026-06-04's `internalize_json_property`
/// recursion reaches within its stack budget (3,630 nested arrays).
const MAX_REVIVER_DEPTH: usize = 3_631;

impl Reviving {
    /// `InternalizeJSONProperty(holder, name, reviver)` with the parse
    /// record of the value as parsed, which applies while the value is
    /// unchanged.
    fn internalize(
        &mut self,
        cx: &mut Cx<'_>,
        holder: ObjectId,
        name: PropertyKey,
        record: Option<&Record>,
    ) -> Result<Value, Throw> {
        if self.depth >= MAX_REVIVER_DEPTH || !cx.heap.vm.enter_native() {
            return Err(error::stack_overflow(cx));
        }
        self.depth += 1;
        let mark = cx.heap.roots().mark();
        let result = self.internalize_rooted(cx, holder, name, record);
        cx.heap.roots().truncate(mark);
        cx.heap.vm.leave_native();
        self.depth -= 1;
        result
    }

    fn internalize_rooted(
        &mut self,
        cx: &mut Cx<'_>,
        holder: ObjectId,
        name: PropertyKey,
        record: Option<&Record>,
    ) -> Result<Value, Throw> {
        let value = internal::get(cx, holder, name, Value::object(holder))?;
        cx.heap.roots().push(value);
        let prototype = cx.realm.intrinsic(Intrinsic::ObjectPrototype);
        let context = cx
            .heap
            .alloc_object(ObjectKind::Ordinary, Some(prototype), 1)
            .map_err(|error| error::heap_error(cx, error))?;
        cx.heap.roots().push(Value::object(context));
        let record = record.filter(|record| internal::same_value(cx, record.value(), value));
        if let Some(Record::Primitive { start, end, .. }) = record
            && value.as_object().is_none()
        {
            let source = super::string::substring_value(cx, self.source, *start, *end)?;
            let key = cx
                .heap
                .property_key("source")
                .map_err(|error| error::heap_error(cx, error))?;
            internal::create_data_property(cx, context, key, source)?;
        }
        if let Some(object) = value.as_object() {
            if internal::is_array(cx, value)? {
                let length = internal::length_of_array_like(cx, object)?;
                let mut index = 0u64;
                while index < length {
                    let key = internal::number_key(cx, index as f64)?;
                    let child = match record {
                        Some(Record::Array { elements, .. }) => elements.get(index as usize),
                        _ => None,
                    };
                    self.revise(cx, object, key, child)?;
                    index += 1;
                }
            } else {
                let keys = internal::enumerable_own_keys(cx, object)?;
                for key in keys {
                    let child = record.and_then(|record| record.entry(key));
                    self.revise(cx, object, key, child)?;
                }
            }
        }
        let name = super::object::key_string(cx, name)?;
        cx.heap.roots().push(name);
        crate::vm::call(
            cx,
            self.reviver,
            Value::object(holder),
            &[name, value, Value::object(context)],
        )
    }

    /// Replaces or deletes `key` of `object` with the reviver's result.
    fn revise(
        &mut self,
        cx: &mut Cx<'_>,
        object: ObjectId,
        key: PropertyKey,
        record: Option<&Record>,
    ) -> Result<(), Throw> {
        let element = self.internalize(cx, object, key, record)?;
        if element.is_undefined() {
            internal::delete(cx, object, key)?;
        } else {
            cx.heap.roots().push(element);
            internal::create_data_property(cx, object, key, element)?;
        }
        Ok(())
    }
}

// ---- rawJSON ----

/// `JSON.rawJSON(text)`: a frozen null-prototype object whose `rawJSON` is
/// the text of a JSON primitive, serialized verbatim.
pub(super) fn raw_json(cx: &mut Cx<'_>, site: CallSite) -> Result<Value, Throw> {
    let text = site.arg(cx, 0);
    let text = ops::to_string(cx, text)?;
    cx.heap.roots().push(text);
    let id = text.as_string().unwrap();
    let units = Source::Js(id).view(cx.heap);
    let boundary = |unit: u16| matches!(unit, 0x61..=0x7a | 0x30..=0x39 | 0x2d | 0x22);
    let valid = units.get(0).is_some_and(boundary)
        && units.get(units.len() - 1).is_some_and(boundary)
        && parse_text(cx, id, false).is_ok();
    if !valid {
        return Err(error::throw(
            cx,
            ErrorKind::Syntax,
            "invalid rawJSON string",
        ));
    }
    let object = cx
        .heap
        .alloc_internal(
            ObjectKind::Builtin,
            InternalTag::RawJson,
            None,
            1,
            &[],
            Default::default(),
            0,
        )
        .map_err(|error| error::heap_error(cx, error))?;
    cx.heap.roots().push(Value::object(object));
    let key = cx
        .heap
        .property_key("rawJSON")
        .map_err(|error| error::heap_error(cx, error))?;
    cx.heap
        .add_property(object, key, PropertyFlags::data(false, true, false), text)
        .map_err(|error| error::heap_error(cx, error))?;
    internal::prevent_extensions(cx, object)?;
    Ok(Value::object(object))
}

fn is_raw_json_object(cx: &Cx<'_>, value: Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| cx.heap.internal_tag(object) == InternalTag::RawJson)
}

pub(super) fn is_raw_json(cx: &mut Cx<'_>, site: CallSite) -> Result<Value, Throw> {
    let value = site.arg(cx, 0);
    Ok(Value::bool(is_raw_json_object(cx, value)))
}

// ---- stringify ----

struct Serializer {
    replacer: Option<Value>,
    keys: Option<Vec<PropertyKey>>,
    // Reuse storage across siblings, never cache unrooted keys or shape IDs.
    spare_keys: Vec<PropertyKey>,
    gap: Vec<u16>,
    indent: Vec<u16>,
    /// The containers being serialized, for the cycle check.
    stack: crate::heap::hash::FxHashSet<ObjectId>,
    out: Vec<u16>,
}

/// What `SerializeJSONProperty` found before serializing a value.
enum Prepared {
    /// Written out (`true`), or not serializable (`false`).
    Done(bool),
    /// An object or array, still to write; the root stack keeps it from
    /// the mark.
    Container(ObjectId, bool),
}

/// A container being written: its members are serialized one at a time
/// on this explicit stack, so deep nesting uses no host stack.
struct Level {
    object: ObjectId,
    /// The keys of an object; `None` for an array.
    keys: Option<Vec<PropertyKey>>,
    /// An array's length.
    length: u64,
    next: u64,
    any: bool,
    stepback: usize,
    mark: crate::RootMark,
}

/// `JSON.stringify(value, replacer, space)`.
pub(super) fn stringify(cx: &mut Cx<'_>, site: CallSite) -> Result<Value, Throw> {
    let value = site.arg(cx, 0);
    let replacer = site.arg(cx, 1);
    let mut serializer = Serializer {
        replacer: None,
        keys: None,
        spare_keys: Vec::new(),
        gap: Vec::new(),
        indent: Vec::new(),
        stack: Default::default(),
        out: Vec::new(),
    };
    if ops::is_callable(cx.heap, replacer) {
        serializer.replacer = Some(replacer);
    } else if internal::is_array(cx, replacer)? {
        serializer.keys = Some(property_list(cx, replacer.as_object().unwrap())?);
    }
    let space = site.arg(cx, 2);
    serializer.gap = gap(cx, space)?;
    let prototype = cx.realm.intrinsic(Intrinsic::ObjectPrototype);
    let wrapper = cx
        .heap
        .alloc_object(ObjectKind::Ordinary, Some(prototype), 1)
        .map_err(|error| error::heap_error(cx, error))?;
    cx.heap.roots().push(Value::object(wrapper));
    let empty = Names::key(cx.realm.names.empty);
    internal::create_data_property(cx, wrapper, empty, value)?;
    if !serializer.property(cx, wrapper, empty)? {
        return Ok(Value::UNDEFINED);
    }
    ops::alloc_units(cx, &serializer.out)
}

/// The keys a replacer array selects, deduplicated, in order.
fn property_list(cx: &mut Cx<'_>, replacer: ObjectId) -> Result<Vec<PropertyKey>, Throw> {
    let length = internal::length_of_array_like(cx, replacer)?;
    let mut keys = Vec::new();
    let mut index = 0u64;
    while index < length {
        let key = internal::number_key(cx, index as f64)?;
        let value = internal::get(cx, replacer, key, Value::object(replacer))?;
        index += 1;
        let item = match value.kind() {
            Kind::String => value,
            Kind::Int32 | Kind::Number => ops::to_string(cx, value)?,
            Kind::Object
                if matches!(
                    cx.heap.object_kind(value.as_object().unwrap()),
                    ObjectKind::StringWrapper | ObjectKind::NumberWrapper
                ) =>
            {
                ops::to_string(cx, value)?
            }
            _ => continue,
        };
        let units = ops::units(cx.heap, item.as_string().unwrap());
        let key = cx
            .heap
            .property_key_units(&units)
            .map_err(|error| error::heap_error(cx, error))?;
        if !keys.contains(&key) {
            // Rooted until the native returns, for the whole serialization.
            if let Some(key) = key.heap_value() {
                cx.heap.roots().push(key);
            }
            keys.push(key);
        }
    }
    Ok(keys)
}

/// The indentation `space` asks for: up to ten spaces or ten units.
fn gap(cx: &mut Cx<'_>, space: Value) -> Result<Vec<u16>, Throw> {
    let mut space = space;
    if let Some(object) = space.as_object() {
        match cx.heap.object_kind(object) {
            ObjectKind::NumberWrapper => space = Value::number(ops::to_number(cx, space)?),
            ObjectKind::StringWrapper => space = ops::to_string(cx, space)?,
            _ => {}
        }
    }
    if let Some(number) = space.as_f64() {
        let count = internal::to_integer_or_infinity(cx, Value::number(number))?.clamp(0.0, 10.0);
        return Ok(vec![0x20; count as usize]);
    }
    if let Some(string) = space.as_string() {
        let mut units = ops::units(cx.heap, string);
        units.truncate(10);
        return Ok(units);
    }
    Ok(Vec::new())
}

impl core::fmt::Write for Serializer {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.text(text);
        Ok(())
    }
}

impl Serializer {
    fn text(&mut self, text: &str) {
        self.out.extend(text.encode_utf16());
    }

    /// `SerializeJSONProperty(key, holder)`; false when the value is not
    /// serializable (undefined, a symbol, a function). Nested containers are
    /// walked on an explicit stack of [`Level`]s.
    fn property(
        &mut self,
        cx: &mut Cx<'_>,
        holder: ObjectId,
        key: PropertyKey,
    ) -> Result<bool, Throw> {
        let mark = cx.heap.roots().mark();
        let result = self.serialize(cx, holder, key, mark);
        cx.heap.roots().truncate(mark);
        self.stack.clear();
        result
    }

    fn serialize(
        &mut self,
        cx: &mut Cx<'_>,
        holder: ObjectId,
        key: PropertyKey,
        mark: crate::RootMark,
    ) -> Result<bool, Throw> {
        let mut levels: Vec<Level> = Vec::new();
        match self.prepare(cx, holder, key)? {
            Prepared::Done(serialized) => return Ok(serialized),
            Prepared::Container(object, is_array) => {
                levels.push(self.open(cx, object, is_array, mark)?);
            }
        }
        while let Some(level) = levels.last_mut() {
            let object = level.object;
            let member = match &level.keys {
                Some(keys) => keys.get(level.next as usize).copied(),
                None if level.next < level.length => {
                    Some(internal::number_key(cx, level.next as f64)?)
                }
                None => None,
            };
            let Some(member) = member else {
                let level = levels.pop().expect("a level");
                self.close(cx, &level);
                if let Some(mut keys) = level.keys
                    && keys.capacity() > self.spare_keys.capacity()
                {
                    keys.clear();
                    self.spare_keys = keys;
                }
                continue;
            };
            let level = levels.last_mut().expect("a level");
            let is_object = level.keys.is_some();
            let rollback = self.out.len();
            if is_object {
                if level.any {
                    self.out.push(0x2c);
                }
            } else if level.next > 0 {
                self.out.push(0x2c);
            }
            level.next += 1;
            self.separator();
            if is_object {
                let name = super::object::key_string(cx, member)?;
                quote(
                    &mut self.out,
                    cx.heap.string(name.as_string().unwrap()).repr(),
                );
                self.out.push(0x3a);
                if !self.gap.is_empty() {
                    self.out.push(0x20);
                }
            }
            let child_mark = cx.heap.roots().mark();
            match self.prepare(cx, object, member)? {
                Prepared::Done(serialized) => {
                    cx.heap.roots().truncate(child_mark);
                    let level = levels.last_mut().expect("a level");
                    if is_object {
                        if serialized {
                            level.any = true;
                        } else {
                            self.out.truncate(rollback);
                        }
                    } else if !serialized {
                        self.text("null");
                    }
                }
                Prepared::Container(child, is_array) => {
                    levels.last_mut().expect("a level").any = true;
                    let level = self.open(cx, child, is_array, child_mark)?;
                    levels.push(level);
                }
            }
        }
        Ok(true)
    }

    /// The part of `SerializeJSONProperty` before a container's members:
    /// `toJSON`, the replacer, unwrapping and primitives.
    fn prepare(
        &mut self,
        cx: &mut Cx<'_>,
        holder: ObjectId,
        key: PropertyKey,
    ) -> Result<Prepared, Throw> {
        let mut value = internal::get(cx, holder, key, Value::object(holder))?;
        cx.heap.roots().push(value);
        if matches!(value.kind(), Kind::Object | Kind::BigInt) {
            let to_json = Names::key(cx.realm.names.to_json);
            let method = property::get(cx, value, to_json)?;
            if ops::is_callable(cx.heap, method) {
                let name = super::object::key_string(cx, key)?;
                cx.heap.roots().push(name);
                value = crate::vm::call(cx, method, value, &[name])?;
                cx.heap.roots().push(value);
            }
        }
        if let Some(replacer) = self.replacer {
            let name = super::object::key_string(cx, key)?;
            cx.heap.roots().push(name);
            value = crate::vm::call(cx, replacer, Value::object(holder), &[name, value])?;
            cx.heap.roots().push(value);
        }
        if let Some(object) = value.as_object() {
            match cx.heap.object_kind(object) {
                ObjectKind::NumberWrapper => value = Value::number(ops::to_number(cx, value)?),
                ObjectKind::StringWrapper => value = ops::to_string(cx, value)?,
                ObjectKind::BooleanWrapper | ObjectKind::BigIntWrapper => {
                    value = cx.heap.internal_slot(object, 0);
                }
                _ if is_raw_json_object(cx, value) => {
                    let key = cx
                        .heap
                        .property_key("rawJSON")
                        .map_err(|error| error::heap_error(cx, error))?;
                    let raw = internal::get(cx, object, key, value)?;
                    let raw = ops::to_string(cx, raw)?;
                    self.out
                        .extend(cx.heap.string(raw.as_string().unwrap()).repr().units());
                    return Ok(Prepared::Done(true));
                }
                _ => {}
            }
            cx.heap.roots().push(value);
        }
        match value.kind() {
            Kind::Null => self.text("null"),
            Kind::Bool => self.text(if value == Value::TRUE {
                "true"
            } else {
                "false"
            }),
            Kind::String => {
                quote(
                    &mut self.out,
                    cx.heap.string(value.as_string().unwrap()).repr(),
                );
            }
            Kind::Int32 | Kind::Number => {
                let number = value.as_f64().unwrap();
                if let Some(integer) = number::safe_integer(number) {
                    use core::fmt::Write;
                    write!(self, "{integer}").unwrap();
                } else if number.is_finite() {
                    let text = number::to_string(number);
                    self.text(&text);
                } else {
                    self.text("null");
                }
            }
            Kind::BigInt => {
                return Err(error::type_error(
                    cx,
                    "Do not know how to serialize a BigInt",
                ));
            }
            Kind::Object if !ops::is_callable(cx.heap, value) => {
                let object = value.as_object().unwrap();
                if self.stack.contains(&object) {
                    return Err(error::type_error(cx, "circular reference"));
                }
                let is_array = internal::is_array(cx, value)?;
                return Ok(Prepared::Container(object, is_array));
            }
            _ => return Ok(Prepared::Done(false)),
        }
        Ok(Prepared::Done(true))
    }

    /// Starts writing a container: its opening bracket, keys or length.
    fn open(
        &mut self,
        cx: &mut Cx<'_>,
        object: ObjectId,
        is_array: bool,
        mark: crate::RootMark,
    ) -> Result<Level, Throw> {
        self.stack.insert(object);
        let stepback = self.indent.len();
        self.indent.extend_from_slice(&self.gap.clone());
        let (keys, length) = if is_array {
            (None, internal::length_of_array_like(cx, object)?)
        } else {
            let keys = match &self.keys {
                Some(keys) => keys.clone(),
                None if cx.heap.plain_enumerable_keys(object, &mut self.spare_keys) => {
                    internal::root_keys(cx, &self.spare_keys);
                    core::mem::take(&mut self.spare_keys)
                }
                None => internal::enumerable_own_keys(cx, object)?,
            };
            (Some(keys), 0)
        };
        self.out.push(if is_array { 0x5b } else { 0x7b });
        Ok(Level {
            object,
            keys,
            length,
            next: 0,
            any: false,
            stepback,
            mark,
        })
    }

    /// Ends a container: the closing bracket after its last member.
    fn close(&mut self, cx: &mut Cx<'_>, level: &Level) {
        self.indent.truncate(level.stepback);
        let is_array = level.keys.is_none();
        if (is_array && level.length > 0) || (!is_array && level.any) {
            self.separator();
        }
        self.out.push(if is_array { 0x5d } else { 0x7d });
        self.stack.remove(&level.object);
        cx.heap.roots().truncate(level.mark);
    }

    /// The line break and indentation before a member, with a gap.
    fn separator(&mut self) {
        if !self.gap.is_empty() {
            self.out.push(0x0a);
            self.out.extend_from_slice(&self.indent);
        }
    }
}

/// `QuoteJSONString`: lone surrogates and control characters escaped.
fn quote(out: &mut Vec<u16>, units: &StringRepr) {
    out.push(0x22);
    let mut index = 0;
    while index < units.len() {
        #[cfg(not(feature = "stock"))]
        if let StringRepr::TwoByte(wide) = units
            && wide.len() - index >= 8
        {
            let count = crate::neon::plain_json(&wide[index..]);
            if count != 0 {
                out.extend_from_slice(&wide[index..index + count]);
                index += count;
                continue;
            }
        }
        let unit = units.unit(index);
        index += 1;
        let escape = match unit {
            0x08 => "\\b",
            0x09 => "\\t",
            0x0a => "\\n",
            0x0c => "\\f",
            0x0d => "\\r",
            0x22 => "\\\"",
            0x5c => "\\\\",
            0xd800..=0xdbff
                if index < units.len() && (0xdc00..=0xdfff).contains(&units.unit(index)) =>
            {
                out.push(unit);
                out.push(units.unit(index));
                index += 1;
                continue;
            }
            0x00..=0x1f | 0xd800..=0xdfff => {
                out.extend("\\u".encode_utf16());
                for shift in [12, 8, 4, 0] {
                    out.push(u16::from(
                        b"0123456789abcdef"[usize::from((unit >> shift) & 15)],
                    ));
                }
                continue;
            }
            _ => {
                out.push(unit);
                continue;
            }
        };
        out.extend(escape.encode_utf16());
    }
    out.push(0x22);
}
