//! Baseline AArch64 backend. Guest-specific executable heap, trusted code only.
#![allow(
    unused_variables,
    unused_assignments,
    unused_labels,
    unused_macros,
    unused_mut,
    unreachable_code,
    non_snake_case,
    dead_code
)]
use super::*;
use crate::bytecode::Format;
use alloc::rc::Weak;
use core::cell::RefCell;
mod batch;
pub(super) mod ctor;
pub(crate) use ctor::{inline_fields, resolve_field};
mod flow;
mod integer;
mod ipa;
mod opt;
mod scalar;

unsafe extern "C" {
    fn publish_code(p: *const u32, n: usize);
    fn report(s: *const u8);
}
fn log(s: String) {
    unsafe { report(format!("{s}\0").as_ptr()) }
}

enum Flow {
    Next(usize),
    Restore(Resume),
    End(Result<Value, Throw>),
}
#[repr(C)]
struct State<'s, 'a> {
    regs: *mut Value, // AArch64 offset zero, only valid within a register window
    leaf: usize,      // offset 8: 0 generic, 1 linked typed, >=2 returned register
    tick: *mut u32,
    depth: usize,
    saved: &'s mut Links<'a>,
    cx: &'s mut Cx<'a>,
    unit: UnitRef<'a>,
    image: Rc<Image>,
    flow: Flow,
}
type Helper = extern "C" fn(&mut State, usize, u64) -> u32;

fn fault(cx: &mut Cx, unit: &CodeUnit, pc: usize, thrown: Value) -> Flow {
    error::place_frame(cx, thrown, unit, pc as u32);
    if cx.heap.vm.interrupted {
        return Flow::End(Err(unwind_uncatchable(cx, thrown)));
    }
    match unwind_catchable(cx, thrown, pc) {
        Ok(r) => Flow::Restore(r),
        Err(e) => Flow::End(Err(e)),
    }
}

// Fuse a complete three-element binding. Until all guards pass, leave the
// iterator record untouched so the original IterStart can run exactly once.
extern "C" fn unpack3(st: &mut State, pc: usize, _: u64) -> u32 {
    let code = &st.unit.code[pc + 1..pc + 7];
    let base = top_frame(&st.cx.heap.vm.frames).base as usize;
    let value = st.cx.heap.vm.registers[base + st.unit.code[pc].b as usize];
    if !super::super::iter::is_pristine_array(st.cx, value) {
        return 0;
    }
    let h = &mut *st.cx.heap;
    let header = h.header(value.as_object().unwrap());
    if header.payload < 3 {
        return 0;
    }
    let Some(values) = h.values.slice(header.elements()).get(..3) else {
        return 0;
    };
    if values.iter().any(|x| x.is_empty()) {
        return 0;
    }
    h.ics.count_iteration(true);
    let regs = &mut h.vm.registers;
    let r = base + code[0].b as usize;
    regs[r..r + 3].copy_from_slice(&[value, Value::EMPTY, Value::int32(3)]);
    for j in 0..3 {
        regs[base + code[j * 2].a as usize] = values[j];
        regs[base + code[j * 2].c as usize] = Value::FALSE;
        regs[base + code[j * 2 + 1].a as usize] = values[j];
    }
    st.refresh();
    1
}

// Generated from the upstream arms; each helper has a fixed opcode.
include!("handlers.rs");

// Value is repr(transparent) over u64. Reacquire the window after any
// operation that could grow the register file. No call between LDR and STR.
extern "C" fn registers(st: &mut State) -> *mut Value {
    let base = top_frame(&st.cx.heap.vm.frames).base as usize;
    window(&mut st.cx.heap.vm.registers, base).as_mut_ptr()
}

extern "C" fn region(st: &mut State, pc: usize, id: u64) -> u32 {
    let result = region_inner(st, pc, id);
    if result < 2 {
        st.refresh()
    }
    result
}
extern "C" fn region_inner(st: &mut State, pc: usize, id: u64) -> u32 {
    if !st.cx.heap.vm.jit.fast {
        return 0;
    }
    let mut r = st.image.regions[id as usize].borrow_mut();
    if r.reused() && st.cx.heap.vm.jit.mask & 1 == 0 {
        return 0;
    }
    if r.disabled {
        return 0;
    }
    let base = top_frame(&st.cx.heap.vm.frames).base as usize;
    match r.run(window(&mut st.cx.heap.vm.registers, base)) {
        integer::Exit::Resume(_) => {
            if r.reused() {
                st.cx.heap.vm.jit.count[0] += 1;
            }
            st.cx.heap.vm.jit.loops += 1;
            1
        }
        integer::Exit::Retry => 0,
        integer::Exit::Stop => {
            st.cx.heap.vm.interrupted = true;
            let Throw(thrown) = error::poll_interrupts(st.cx).unwrap_err();
            st.flow = fault(st.cx, &st.unit, pc, thrown);
            2
        }
    }
}

// A native edge is taken only after the ordinary JS call machinery has
// resolved the actual function and published its frame. Hold both code
// owners while LR points into the suspended caller.
struct Saved<'a> {
    unit: UnitRef<'a>,
    image: Rc<Image>,
    depth: usize,
    pc: u32,
    dst: u32,
}
// Small bounded stack local to this VM invocation. A full stack returns
// through the outer dispatch loop without consuming another native frame.
struct Links<'a> {
    slots: [Option<Saved<'a>>; 8],
    len: usize,
}
impl<'a> Links<'a> {
    fn push(&mut self, s: Saved<'a>) {
        self.slots[self.len] = Some(s);
        self.len += 1;
    }
    fn pop(&mut self) -> Saved<'a> {
        self.len -= 1;
        self.slots[self.len].take().unwrap()
    }
}
#[repr(C)]
struct Edge {
    entry: usize,
    body: usize,
}

extern "C" fn link<'a>(st: &mut State<'_, 'a>) -> Edge {
    let miss = Edge { entry: 0, body: 0 };
    st.leaf = 0;
    if !matches!(st.flow, Flow::Next(0)) || st.saved.len >= st.saved.slots.len() {
        return miss;
    }
    let frame = top_frame(&st.cx.heap.vm.frames);
    let depth = st.cx.heap.vm.frames.len();
    if depth != st.depth + 1
        || frame.flags & (frame_flags::ENTRY | frame_flags::CONSTRUCT | frame_flags::TAIL) != 0
    {
        return miss;
    }
    let unit = st.cx.unit(frame.unit);
    let img = st.cx.heap.vm.jit.get(frame.unit, &unit);
    for r in &img.regions {
        r.borrow_mut().disabled = false;
    }
    if let Some(w) = &st.image.wide {
        if frame.return_pc > 0
            && st.unit.code[frame.return_pc as usize - 1].op == Opcode::CallMethod
        {
            w.learn(&unit, &frame, &img, &st.image);
        }
    }
    let target = Edge {
        entry: img.words.as_ptr() as usize,
        body: img.words[img.labels[0]].get() as usize,
    };
    st.cx.heap.vm.jit.direct[0] += 1;
    if img.typed {
        st.cx.heap.vm.jit.direct[1] += 1;
        st.leaf = 1;
    }
    st.saved.push(Saved {
        unit: core::mem::replace(&mut st.unit, unit),
        image: core::mem::replace(&mut st.image, img),
        depth: st.depth,
        pc: frame.return_pc,
        dst: frame.return_dst,
    });
    st.depth = depth;
    st.refresh();
    target
}
extern "C" fn resume_native(st: &mut State) -> u32 {
    let saved = st.saved.pop();
    let slot = core::mem::take(&mut st.leaf);
    if slot >= 2 {
        // Only a linked, ordinary (non-constructor, non-tail) frame may
        // reach this return convention. No allocation before rooting.
        let vm = &mut st.cx.heap.vm;
        let frame = vm.frames.pop().unwrap();
        let value = vm.registers[frame.base as usize + slot - 2];
        st.flow = Flow::Restore(Resume {
            pc: frame.return_pc,
            dst: frame.return_dst,
            value,
        });
        vm.jit.leaf_returns += 1;
        if vm.jit.mode >= 7 && slot == 3 {
            bind(st, &saved, &frame)
        }
    }
    st.unit = saved.unit;
    st.image = saved.image;
    st.depth = saved.depth;
    // Exceptions, discontinuous transfers and excess nesting leave the
    // trampoline with flow intact for the ordinary VM unwind/dispatch.
    let Flow::Restore(ref r) = st.flow else {
        return 0;
    };
    if st.cx.heap.vm.frames.len() != saved.depth || r.pc != saved.pc || r.dst != saved.dst {
        return 0;
    }
    let frame = top_frame(&st.cx.heap.vm.frames);
    raise_top(st.cx, frame_end(&frame, &st.unit));
    st.cx.heap.vm.registers[r.dst as usize] = r.value;
    st.cx.heap.vm.jit.direct[2] += 1;
    st.refresh();
    1
}
impl State<'_, '_> {
    #[inline(always)]
    fn refresh(&mut self) {
        if self.image.inline {
            self.regs = registers(self);
        }
    }
}
impl Asm {
    #[inline(never)]
    fn helper(&mut self, f: usize) {
        self.words.push(0xaa1303e0);
        self.imm(16, f as u64);
        self.words.push(0xd63f0200);
    }
    fn linked(&mut self, helper: Helper, pc: usize, args: u64) {
        self.imm(1, pc as u64);
        self.imm(2, args);
        self.helper(helper as usize);
        self.words.push(0x35000040); // cbnz w0,try_link
        self.branch(pc + 1); // built-in or immediate result
        self.helper(link as *const () as usize);
        self.words.push(0xb5000040); // cbnz x0,invoke
        self.branch(self.exit);
        // x0=entry x1=body. Direct generated caller -> generated callee.
        self.words.extend([0xaa0003f0, 0xaa1303e0, 0xd63f0200]);
        self.helper(resume_native as *const () as usize);
        self.words.push(0x35000040);
        self.branch(self.exit);
    }
    fn compare(&mut self, v: Value) {
        self.imm(10, v.bits());
        self.words.push(0xeb0a013f); // cmp x9,x10
    }
    fn fast(&mut self, i: &Insn, pc: usize) -> bool {
        use Opcode::*;
        if i.op == JmpBack {
            // Debit the same VM counter as the interpreter. Leave 1 untouched
            // for the original helper, including its exception and poll path.
            const _: () = assert!(core::mem::offset_of!(State<'_, '_>, tick) == 16);
            self.words.extend([
                0xf9400a69, // ldr x9,[x19,#16]
                0xb940012a, // ldr w10,[x9]
                0x7100054a, // subs w10,w10,#1
                0x54000069, // b.ls slow (+12)
                0xb900012a, // str w10,[x9]
            ]);
            self.branch(i.imm as usize);
            return false;
        }
        if i.op != CheckInit
            && !(matches!(i.op, JTrue | JFalse | JUndefinedOrNull) && i.imm as usize > pc)
        {
            return false;
        }
        self.words
            .extend([0xf9400260, 0xf9400009 | ((i.a as u32) << 10)]);
        match i.op {
            CheckInit => {
                self.compare(Value::EMPTY);
                self.words.push(0x54000040); // b.eq slow: retain TDZ exceptions
                self.branch(pc + 1);
            }
            JUndefinedOrNull => {
                self.compare(Value::UNDEFINED);
                self.words.push(0x54000041);
                self.branch(i.imm as usize);
                self.compare(Value::NULL);
                self.words.push(0x54000041);
                self.branch(i.imm as usize);
                return true;
            }
            _ => {
                for v in [true, false] {
                    self.compare(Value::bool(v));
                    self.words.push(0x54000041);
                    self.branch(if v == (i.op == JTrue) {
                        i.imm as usize
                    } else {
                        pc + 1
                    });
                }
            }
        }
        false
    }
}

use crate::heap::buffer::{ElementKind, Store};
use crate::heap::epoch::{BUFFER_EPOCH, FIELD_EPOCH, ID_EPOCH};
use alloc::boxed::Box;
use core::cell::Cell;

// Epoch 0 is permanently cold. The cache is per call instruction, VM and image.
// Guard the exact function object (not its name), n and all three view objects.
// An image can survive a GC, but an object number cannot be trusted across one.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Site {
    epoch: u64,
    keys: [u64; 5],
    data: [usize; 3],
    stride: usize,
    hits: u64,
}
const _: () = assert!(core::mem::size_of::<Site>() == 88);
struct Binding {
    pc: usize,
    slot: Box<Cell<Site>>,
    fragment: usize,
}

fn shared_leaf() -> Rc<Vec<u32>> {
    let words: Vec<u32> = include_bytes!(concat!(env!("OUT_DIR"), "/leaf.bin"))
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    unsafe { publish_code(words.as_ptr(), 4 * words.len()) }
    Rc::new(words)
}
impl Binding {
    fn relocate(&self, words: &mut [u32], target: *const u32) {
        // Relocate only after the caller Vec is final. AArch64 BL uses
        // a signed word displacement from the branch itself.
        let size = include_bytes!(concat!(env!("OUT_DIR"), "/abi.bin")).len() / 4;
        let at = self.fragment + size - 4;
        assert_eq!(words[at] >> 26, 0b100101);
        let delta = (target as i64 - words.as_ptr() as i64) / 4 - at as i64;
        if (-(1 << 25)..(1 << 25)).contains(&delta) {
            words[at] = 0x94000000 | (delta as u32 & 0x03ff_ffff);
        } else {
            // No reachable callee. Jump straight to the ordinary call.
            words[self.fragment] = 0x14000000 | (size as u32 - 2);
        }
    }
}

fn eligible(u: &CodeUnit, h: [u8; 8]) -> u8 {
    use Opcode::*;
    let c = &u.code;
    if u.parameter_count != 4
        || c.len() != 13
        || !u.handlers().is_empty()
        || u.spill_slots != 0
        || h[2] == 0
        || h[2] != h[3]
        || h[3] != h[4]
    {
        return 0;
    }
    // Only a zero-based, unit-step array sum returning its count. Check the
    // complete code, including TDZ guards, operand flow and both jumps.
    let shape = [
        (LoadEmpty, 5, 0, 0),
        (LoadEmpty, 5, 0, 0),
        (LoadInt, 5, 0, 0),
        (CheckInit, 5, 0, 0),
        (JNlt, 5, 1, 0),
        (CheckInit, 5, 0, 0),
        (GetElem, 8, 3, 5),
        (GetElem, 9, 4, 5),
        (Add, 8, 8, 9),
        (SetElem, 2, 5, 8),
        (Inc, 5, 5, 0),
        (JmpBack, 0, 0, 0),
        (Return, 1, 0, 0),
    ];
    if c.iter().zip(shape).any(|(i, t)| (i.op, i.a, i.b, i.c) != t)
        || c[2].int() != 0
        || c[4].imm != 12
        || c[11].imm != 3
    {
        return 0;
    }
    h[2] & 3
}

fn bind(st: &mut State, saved: &Saved, frame: &Frame) {
    let family = st.image.family;
    if family == 0
        || frame.argc != 4
        || frame.return_pc != saved.pc
        || frame.return_dst != saved.dst
    {
        return;
    }
    let Some(b) = saved
        .image
        .bindings
        .iter()
        .find(|b| b.pc + 1 == saved.pc as usize)
    else {
        return;
    };
    let heap = &mut *st.cx.heap;
    let base = frame.base as usize;
    let args = &heap.vm.registers[base + 1..base + 5];
    let Some(n) = args[0].as_int32().filter(|n| *n > 0) else {
        return;
    };
    let n = n as usize;
    let keys = [
        Value::object(frame.function).bits(),
        args[0].bits(),
        args[1].bits(),
        args[2].bits(),
        args[3].bits(),
    ];
    let view = |i: usize| {
        let id = args[i].as_object()?;
        if heap.object_kind(id) != ObjectKind::TypedArray || typed::length(heap, id)? < n {
            return None;
        }
        let (v, store) = typed::view(heap, id);
        let buf = typed::buffer(heap, store);
        if buf.max.is_some() || !matches!(buf.store, Store::Owned(_)) {
            return None;
        }
        Some((v, store))
    };
    let (Some((d, di)), Some((a, ai)), Some((c, ci))) = (view(1), view(2), view(3)) else {
        return;
    };
    if di == ai || di == ci || d.kind != a.kind || d.kind != c.kind {
        return;
    }
    let stride = match (family, d.kind) {
        (1, ElementKind::Float64) => 8,
        (2, ElementKind::Int32 | ElementKind::Uint32) => 4,
        _ => return,
    };
    let span = |off: usize| off..off + stride * n;
    let Some(dst) = typed::buffer_mut(heap, di)
        .owned_slice_mut()
        .and_then(|s| s.get_mut(span(d.byte_offset)))
    else {
        return;
    };
    let dest = dst.as_mut_ptr() as usize;
    let Some(lhs) = typed::buffer(heap, ai)
        .owned_slice()
        .and_then(|s| s.get(span(a.byte_offset)))
    else {
        return;
    };
    let Some(rhs) = typed::buffer(heap, ci)
        .owned_slice()
        .and_then(|s| s.get(span(c.byte_offset)))
    else {
        return;
    };
    let data = [dest, lhs.as_ptr() as usize, rhs.as_ptr() as usize];
    let epoch = BUFFER_EPOCH.load(core::sync::atomic::Ordering::Relaxed);
    b.slot.set(Site {
        epoch,
        keys,
        data,
        stride,
        hits: b.slot.get().hits,
    });
    heap.vm.jit.binds += 1;
}

unsafe extern "C" {
    fn native_poll() -> i32;
}
extern "C" fn cancel_abi(st: &mut State, pc: usize, _: u64) -> u32 {
    st.cx.heap.vm.interrupted = true;
    let Throw(thrown) = error::poll_interrupts(st.cx).unwrap_err();
    st.flow = fault(st.cx, &st.unit, pc, thrown);
    2
}

impl Asm {
    fn native_site(&mut self, pc: usize, i: &Insn, site: &Cell<Site>) -> usize {
        // x10 points to [callee,n,d,a,b]; x9 holds the stable Cell address.
        self.imm(9, site.as_ptr() as usize as u64);
        self.words
            .extend([0xf940026a, 0x9100014a | ((i.b as u32 * 8) << 10)]);
        self.imm(11, core::ptr::addr_of!(BUFFER_EPOCH) as u64);
        self.imm(4, native_poll as *const () as usize as u64);
        let fragment = self.words.len();
        for bytes in include_bytes!(concat!(env!("OUT_DIR"), "/abi.bin")).chunks_exact(4) {
            self.words
                .push(u32::from_le_bytes(bytes.try_into().unwrap()));
        }
        let miss = self.words.len();
        self.words.push(0); // cbz x0,ordinary_call
        let ok = self.words.len();
        self.words.push(0); // tbz x0,63,success
        self.call(cancel_abi, pc, 0, None);
        self.words[ok] = 0xb6f80000 | (((self.words.len() - ok) as u32) << 5);
        self.imm(9, Value::int32(0).bits());
        self.words
            .extend([0xaa090000, 0xf940026a, 0xf9000140 | ((i.a as u32) << 10)]);
        self.branch(pc + 1);
        self.words[miss] = 0xb4000000 | (((self.words.len() - miss) as u32) << 5);
        fragment
    }
}

use core::cell::UnsafeCell;
#[derive(Default, Clone, Copy)]
struct Facts {
    original: u32,
    ops: u8,
    fields: u8,
    method: u32,
}
impl Facts {
    fn note(&mut self, s: &str) {
        if s.starts_with("field.") {
            self.fields = self.fields.saturating_add(1)
        }
        self.ops |= match s {
            "op.add.number" => 1,
            "op.xor.number" => 2,
            "op.or.number" => 4,
            "op.sub.number" => 8,
            _ => 0,
        };
    }
    fn supports(self, op: Opcode) -> bool {
        use Opcode::*;
        let k = match op {
            Add | AddI => 1,
            BitXorI => 2,
            BitOrI => 4,
            Sub | SubI => 8,
            _ => 0,
        };
        self.ops & k != 0
    }
}
// Fast entry trained by opt::fixed. Reallocation or collection invalidates
// the base pair before the next generated access. Never cache a field value.
#[derive(Default)]
struct AccessPlan {
    // generation, objects base, values base, shape | offset<<32
    data: Cell<[u64; 4]>,
}
impl Asm {
    // x0=window, x8=value; no calls or safepoints between validation and load.
    fn read_slot(&mut self, i: &Insn, w: &Wide, fail: &mut Vec<usize>) {
        use crate::heap::object::ObjectHeader as H;
        let shape = core::mem::offset_of!(H, shape);
        let start = core::mem::offset_of!(H, slots_start);
        assert!(shape % 4 == 0 && start % 4 == 0);
        self.words
            .extend([0xf9400260, 0xf9400009 | ((i.b as u32) << 10)]);
        self.imm(11, Value::object(crate::ObjectId(0)).bits() >> 48);
        self.int_guard(9, fail);
        self.imm(13, w.access[i.c as usize].data.as_ptr() as u64);
        self.imm(10, core::ptr::addr_of!(FIELD_EPOCH) as u64);
        self.words
            .extend([0xf940014a, 0xa94035ac & !0x7c00 | (14 << 10), 0xeb0a019f]); // ldp x12,x14,[x13]
        self.cond(fail, 1);
        self.imm(10, core::mem::size_of::<H>() as u64);
        self.words.extend([
            0x9baa3929, // umaddl x9,w9,w10,x14
            0xa94131aa, // ldp x10,x12,[x13,#16]
            0xb940012b | ((shape as u32 / 4) << 10),
            0x6b0c017f,
        ]);
        self.cond(fail, 1);
        self.words.extend([
            0xb940012b | ((start as u32 / 4) << 10),
            0x8b4c816b, // add x11,x11,x12,lsr #32
            0xf86b7948,
        ]); // ldr x8,[x10,x11,lsl #3]
    }
    fn slot_fast(&mut self, i: &Insn, pc: usize, w: &Wide) {
        let mut fail = vec![];
        self.read_slot(i, w, &mut fail);
        self.words.push(0xf9000008 | ((i.a as u32) << 10));
        self.branch(pc + 1);
        self.fix_conds(fail);
    }
    // Version a complete counted reduction. Match data flow, never source
    // names or literal constants. No calls, stores, getters or poll crossings.
    fn invariant(&mut self, u: &CodeUnit, pc: usize, w: &Wide) {
        use Opcode::*;
        let c = &u.code[pc..];
        if c.len() < 10
            || !u.handlers().is_empty()
            || !w.facts.supports(c[4].op)
            || c[0].op != CheckInit
            || c[1].op != JNlt
            || c[2].op != CheckInit
            || c[3].op != GetField
            || c[3].c == FIELD_NO_SITE
            || !matches!(c[4].op, Add | Sub)
        {
            return;
        }
        let end = c[1].imm as usize;
        if end <= pc + 8 || end + 2 != u.code.len() {
            return;
        }
        let n = end - pc;
        let (idx, limit, acc, obj, temp, out) = (c[1].a, c[1].b, c[2].a, c[3].b, c[3].a, c[4].a);
        let regs = [idx, limit, acc, obj, temp, out];
        if regs.iter().enumerate().any(|(k, r)| regs[..k].contains(r))
            || c[0].a != idx
            || c[4].b != acc
            || c[4].c != temp
            || c[n - 3].op != CheckInit
            || c[n - 3].a != idx
            || c[n - 2].op != Inc
            || c[n - 2].a != idx
            || c[n - 2].b != idx
            || c[n - 1].op != JmpBack
            || c[n - 1].imm as usize != pc
            || c[n].op != CheckInit
            || c[n].a != acc
            || c[n + 1].op != Return
            || c[n + 1].a != acc
        {
            return;
        }
        for j in 5..n - 3 {
            let t = &c[j];
            if !immediate(t.op)
                || !w.facts.supports(t.op)
                || t.b != out
                || t.a != if j == n - 4 { acc } else { out }
            {
                return;
            }
        }
        let mut fail = vec![];
        self.read_slot(&c[3], w, &mut fail);
        self.imm(11, Value::int32(0).bits() >> 48);
        self.int_guard(8, &mut fail);
        for (r, v) in [(9, acc), (6, idx), (7, limit)] {
            self.words.push(0xf9400000 | r | ((v as u32) << 10));
            self.int_guard(r, &mut fail);
        }
        self.words.extend([0x6b0600e5]); // subs w5,w7,w6
        self.cond(&mut fail, 13); // le
        self.cond(&mut fail, 6); // overflow
        self.words.extend([0xf9400a63, 0xb9400064, 0x6b050084]); // subs w4,w4,w5
        self.cond(&mut fail, 9);
        let head = self.words.len();
        self.words.push(0x2a0803ea);
        self.ints(c[4].op, &mut fail);
        for t in &c[5..n - 3] {
            self.imm(10, t.int() as u32 as u64);
            self.ints(t.op, &mut fail);
        }
        self.words.push(0x710004a5);
        let back = (head as i32 - self.words.len() as i32) as u32;
        self.words.push(0x54000001 | ((back & 0x7ffff) << 5));
        self.box9();
        self.words.extend([
            0xb9000064,
            0xf9000009 | ((acc as u32) << 10),
            0xf9000007 | ((idx as u32) << 10),
        ]);
        self.branch(end);
        self.fix_conds(fail);
    }
}

struct Wide {
    access: Vec<AccessPlan>,
    facts: Facts,
    level: u8,
    method: Option<Box<Method>>,
}
struct Method {
    key: Cell<[u64; 2]>,
    body: UnsafeCell<[u32; 128]>,
    patch: Cell<usize>,
}
impl Wide {
    fn new(u: &CodeUnit, f: Facts, level: u8) -> Option<Box<Self>> {
        if level < 8 || (f.ops == 0 && f.fields == 0 && f.method == 0) {
            return None;
        }
        let n = if level >= 9 && f.fields > 0 {
            u.code
                .iter()
                .filter(|i| i.op == Opcode::GetField && i.c != FIELD_NO_SITE)
                .map(|i| i.c as usize + 1)
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let method = (level >= 10
            && f.method > 0
            && u.code.iter().filter(|i| i.op == Opcode::CallMethod).count() == 1)
            .then(|| {
                Box::new(Method {
                    key: Cell::new([0; 2]),
                    body: UnsafeCell::new([0; 128]),
                    patch: Cell::new(0),
                })
            });
        Some(Box::new(Self {
            access: (0..if level >= 12 { n } else { 0 })
                .map(|_| AccessPlan::default())
                .collect(),
            facts: f,
            level,
            method,
        }))
    }
    fn relocate(&self, words: &mut [u32]) {
        let Some(m) = &self.method else { return };
        let at = m.patch.get();
        if at == 0 || self.level >= 13 {
            return;
        }
        let disp = (m.body.get() as i64 - words.as_ptr() as i64) / 4 - at as i64;
        if (-(1 << 25)..(1 << 25)).contains(&disp) {
            words[at] = 0x94000000 | (disp as u32 & 0x03ffffff);
        } else {
            m.patch.set(0);
        }
    }
    // Learn only the exact, dynamically resolved method object, after a
    // successful frame entry. The JS property read and its getter remain live.
    fn learn(&self, u: &CodeUnit, frame: &Frame, callee: &Image, caller: &Image) {
        let Some(m) = &self.method else { return };
        if m.patch.get() == 0
            || callee.wide.as_ref().map(|w| w.facts.original) != Some(self.facts.method)
            || frame.argc != 2
            || u.parameter_count != 2
            || !u.handlers().is_empty()
            || u.spill_slots != 0
        {
            return;
        }
        let Some(w) = &callee.wide else { return };
        let key = [
            ID_EPOCH.load(core::sync::atomic::Ordering::Relaxed),
            Value::object(frame.function).bits(),
        ];
        if m.key.get() == key {
            return;
        }
        let c = &u.code;
        if !(3..=10).contains(&c.len())
            || c[0].b != 1
            || c[0].c != 2
            || !matches!(c[0].op, Opcode::Add | Opcode::Sub)
            || c[c.len() - 1].op != Opcode::Return
            || c[c.len() - 1].a != c[0].a
            || c[0].a <= 2
        {
            return;
        }
        let mut a = Asm {
            words: vec![],
            patches: vec![],
            exit: 0,
        };
        let mut fail = vec![];
        // Caller verified both int32 tags. The leaf is pure, and can bail on
        // overflow before publishing any result. x0=0 is the miss sentinel.
        a.words.push(0xaa0103e9);
        for (j, i) in c[..c.len() - 1].iter().enumerate() {
            if !w.facts.supports(i.op)
                || i.a != c[0].a
                || (j != 0 && (i.b != i.a || !immediate(i.op)))
            {
                return;
            }
            if j != 0 && self.level < 11 {
                a.int_guard(9, &mut fail)
            }
            if j == 0 {
                a.words.push(0xaa0203ea)
            } else {
                a.imm(10, i.int() as u32 as u64)
            }
            a.ints(i.op, &mut fail);
            if self.level < 11 {
                a.box9();
            }
        }
        if self.level >= 11 {
            a.box9();
        }
        if self.level >= 13 {
            // x0 receives the result. On overflow return the usual miss sentinel.
            a.words.push(0xaa0903e0);
            if a.words.len() > 61 {
                return;
            }
            a.words.push(0x14000000 | (64 - a.words.len() as u32));
            a.fix_conds(fail);
            a.words.push(0xd2800000);
            a.words.push(0x14000000 | (64 - a.words.len() as u32));
            m.key.set([0; 2]);
            let at = m.patch.get();
            let dst = caller.words[at..at + 64][0].get();
            unsafe {
                core::ptr::copy_nonoverlapping(a.words.as_ptr(), dst, a.words.len());
                publish_code(dst, a.words.len() * 4);
            }
            m.key.set(key);
            return;
        }
        a.words.extend([0xaa0903e0, 0xd65f03c0]);
        a.fix_conds(fail);
        a.words.extend([0xd2800000, 0xd65f03c0]);
        if a.words.len() > 128 {
            return;
        }
        m.key.set([0; 2]);
        // Single owning VM; the leaf has no calls or safepoints and cannot
        // be on stack during compilation. Publish before enabling its guard.
        unsafe {
            core::ptr::copy_nonoverlapping(
                a.words.as_ptr(),
                m.body.get().cast::<u32>(),
                a.words.len(),
            );
            publish_code(m.body.get().cast::<u32>(), a.words.len() * 4);
        }
        m.key.set(key);
    }
}
fn immediate(op: Opcode) -> bool {
    matches!(
        op,
        Opcode::AddI | Opcode::SubI | Opcode::BitXorI | Opcode::BitOrI
    )
}
impl Asm {
    fn cond(&mut self, v: &mut Vec<usize>, cc: u32) {
        v.push(self.words.len());
        self.words.push(0x54000000 | cc);
    }
    fn fix_conds(&mut self, v: Vec<usize>) {
        for j in v {
            let d = self.words.len() - j;
            assert!(d < 0x40000);
            self.words[j] |= (d as u32) << 5;
        }
    }
    fn int_guard(&mut self, r: u32, fail: &mut Vec<usize>) {
        self.words.extend([0xd370fc0c | (r << 5), 0xeb0b019f]); // lsr x12,xr,48; cmp x12,x11
        self.cond(fail, 1);
    }
    fn ints(&mut self, op: Opcode, fail: &mut Vec<usize>) {
        use Opcode::*;
        match op {
            Add | AddI => {
                self.words.push(0x2b0a0129);
                self.cond(fail, 6)
            }
            Sub | SubI => {
                self.words.push(0x6b0a0129);
                self.cond(fail, 6)
            }
            BitXorI => self.words.push(0x4a0a0129),
            BitOrI => self.words.push(0x2a0a0129),
            _ => unreachable!(),
        }
    }
    fn box9(&mut self) {
        self.words.push(0xaa0bc129)
    } // orr x9,x9,x11,lsl #48
    fn specialize(&mut self, pc: usize, u: &CodeUnit, w: &Wide) {
        let i = &u.code[pc];
        if !w.facts.supports(i.op) {
            return;
        }
        let mut fail = vec![];
        self.words.push(0xf9400260); // VM register base
        self.imm(11, Value::int32(0).bits() >> 48);
        self.words.push(0xf9400009 | ((i.b as u32) << 10));
        self.int_guard(9, &mut fail);
        if immediate(i.op) {
            self.imm(10, i.int() as u32 as u64)
        } else {
            self.words.push(0xf940000a | ((i.c as u32) << 10));
            self.int_guard(10, &mut fail);
        }
        self.ints(i.op, &mut fail);
        let mut end = pc + 1;
        // Only a straight dependency chain with the same destination.
        // Slow paths and branches into the middle keep the original labels.
        if w.level >= 11 && !immediate(i.op) {
            while let Some(next) = u.code.get(end) {
                if end - pc >= 12
                    || next.a != i.a
                    || next.b != i.a
                    || !immediate(next.op)
                    || !w.facts.supports(next.op)
                {
                    break;
                }
                self.imm(10, next.int() as u32 as u64);
                self.ints(next.op, &mut fail);
                end += 1;
            }
        }
        self.box9();
        self.words.push(0xf9000009 | ((i.a as u32) << 10));
        self.branch(end);
        self.fix_conds(fail);
    }
    fn method_call(&mut self, pc: usize, i: &Insn, w: &Wide) {
        let Some(m) = &w.method else { return };
        if i.c != 2 || i.b > 252 {
            return;
        }
        let mut fail = vec![];
        self.imm(9, m.key.as_ptr() as usize as u64);
        self.imm(10, core::ptr::addr_of!(ID_EPOCH) as u64);
        self.words.extend([0xa940352c, 0xf940014a, 0xeb0a019f]); // ldp x12,x13,[x9]; cmp epoch
        self.cond(&mut fail, 1);
        self.words.push(0xf940026e); // ldr x14,[x19]
        self.words.push(0x910001ce | ((i.b as u32 * 8) << 10));
        self.words.extend([0xa94029c0, 0xeb0a01bf]); // ldp x0,x10,[x14]; cmp x13,x10
        self.cond(&mut fail, 1);
        self.words.push(0xa94109c1); // ldp x1,x2,[x14,16]
        self.imm(11, Value::int32(0).bits() >> 48);
        self.int_guard(1, &mut fail);
        self.int_guard(2, &mut fail);
        self.words.extend([0xf9400a6c, 0xb940018d, 0x710005bf]); // VM poll
        self.cond(&mut fail, 9);
        self.words.extend([0x510005ad, 0xb900018d]);
        m.patch.set(self.words.len());
        if w.level >= 13 {
            self.words.resize(self.words.len() + 64, 0xd503201f)
        } else {
            self.words.push(0x94000000);
        }
        self.words.push(0xf100001f); // cmp x0,0
        self.cond(&mut fail, 0);
        self.words
            .extend([0xf940026e, 0xf90001c0 | ((i.a as u32) << 10)]);
        self.branch(pc + 1);
        self.fix_conds(fail);
    }
}

struct Image {
    // At most one terminal field group. Cache only immutable bytecode facts.
    lazy_tail: Cell<Option<bool>>,
    wide: Option<Box<Wide>>,
    family: u8,
    bindings: Vec<Binding>,
    inline: bool,
    typed: bool,
    plans: Vec<opt::Plan>,
    words: Vec<UnsafeCell<u32>>,
    labels: Vec<usize>,
    regions: Vec<RefCell<integer::Region>>,
}
struct Asm {
    words: Vec<u32>,
    patches: Vec<(usize, usize)>,
    exit: usize,
}
impl Asm {
    fn transfer(&mut self, i: &Insn, inline: bool) -> bool {
        let constant = match i.op {
            Opcode::LoadInt => Some(Value::int32(i.int())),
            Opcode::LoadUndefined => Some(Value::UNDEFINED),
            Opcode::LoadTrue => Some(Value::TRUE),
            Opcode::LoadFalse => Some(Value::FALSE),
            Opcode::LoadNull => Some(Value::NULL),
            Opcode::LoadEmpty => Some(Value::EMPTY),
            Opcode::Mov | Opcode::Swap => None,
            _ => return false,
        };
        if inline {
            self.words.push(0xf9400260);
        } else {
            self.helper(registers as *const () as usize);
        }
        let a = (i.a as u32) << 10;
        let b = (i.b as u32) << 10;
        if let Some(value) = constant {
            self.imm(9, value.bits());
        } else {
            self.words.push(0xf9400009 | b);
            if i.op == Opcode::Swap {
                self.words.extend([0xf940000a | a, 0xf900000a | b]);
            }
        }
        self.words.push(0xf9000009 | a);
        true
    }
    #[inline(never)]
    fn imm(&mut self, r: u32, n: u64) {
        // MOVZ clears every other halfword. Start at the first nonzero one.
        let mut op = 0xd2800000 | r;
        for i in 0..4 {
            let part = (n >> (16 * i)) as u32 & 65535;
            if part != 0 || (i == 0 && n == 0) {
                self.words.push(op | i << 21 | part << 5);
                op = 0xf2800000 | r; // MOVK
            }
        }
    }
    #[inline(never)]
    fn branch(&mut self, pc: usize) {
        self.patches.push((self.words.len(), pc));
        self.words.push(0);
    }
    // x19 holds State, w0 returns fall-through / taken / frame transfer.
    // Long jumps use B, keeping conditional offsets local.
    fn call(&mut self, helper: Helper, pc: usize, args: u64, target: Option<usize>) {
        self.imm(1, pc as u64);
        self.imm(2, args);
        self.helper(helper as usize);
        if let Some(to) = target {
            self.words.extend([0x7100041f, 0x54000041]); // cmp w0,1; b.ne +8
            self.branch(to);
        }
        // Reuse a nearby B exit. CBNZ reaches back at most 2^18 words.
        if let Some(&(at, target)) = self.patches.last()
            && target == self.exit
            && self.words.len() - at <= 1 << 18
        {
            let offset = at.wrapping_sub(self.words.len()) as u32 & 0x7ffff;
            self.words.push(0x35000000 | offset << 5);
        } else {
            self.words.push(0x34000040); // cbz w0,+8
            self.branch(self.exit);
        }
    }
}
impl Image {
    fn build(
        unit: &CodeUnit,
        mask: u8,
        hints: [u8; 8],
        mode: u8,
        shared: Option<&Rc<Vec<u32>>>,
        facts: Facts,
        sites: &[(u32, u32, u32)],
        trim_code: bool,
    ) -> Self {
        // No hint lookup on the execution path. Both native consumers
        // must agree on the very same GetField, even for repeated keys.
        let hinted = |pc: usize| {
            unit.position(pc as u32).is_some_and(|(row, col)| {
                sites.binary_search(&(facts.original, row, col)).is_ok()
            })
        };
        let wide = Wide::new(unit, facts, mode);
        let inline = matches!(mode, 4 | 6 | 7..=15);
        let direct = matches!(mode, 5 | 6 | 7..=15);
        let mut plans = opt::plans(unit, hints);
        plans.retain(|p| p.enabled(mask));
        let n = unit.code.len();
        let mut regions: Vec<_> = integer::Region::find(unit, &unit.code)
            .into_iter()
            .filter(|r| !r.reused() || mask & 1 != 0)
            .map(RefCell::new)
            .collect();
        let mut a = Asm {
            // stp x19,lr,[sp,#-16]!; mov x19,x0; br x1
            words: vec![0xa9bf7bf3, 0xaa0003f3, 0xd61f0020],
            patches: Vec::new(),
            exit: n,
        };
        let mut bindings = Vec::new();
        let mut labels = Vec::with_capacity(n + 1);
        // Preserve PCs and the original bytecode for exception locations.
        let scalar = if inline && regions.is_empty() && plans.is_empty() {
            scalar::rewrite(unit, true).or_else(|| flow::rewrite(unit, 4))
        } else {
            None
        };
        if let Some(body) = scalar.as_deref() {
            regions = integer::Region::find(unit, body)
                .into_iter()
                .filter(|r| !r.reused() || mask & 1 != 0)
                .map(RefCell::new)
                .collect();
        }
        let emitted = scalar.as_deref().unwrap_or(&unit.code[..]);
        for (pc, i) in emitted.iter().enumerate() {
            labels.push(a.words.len());

            if inline
                && i.op == Opcode::MakeClosure
                && let Some(end) = ctor::group(unit, pc)
            {
                a.call(ctor::lazy, pc, end as u64, Some(end));
            }
            if inline
                && i.op == Opcode::NewObjectLit
                && scalar.is_none()
                && let Some(end) = ipa::span(unit, pc)
            {
                a.call(ipa::run::<12>, pc, end as u64, Some(end + 1));
            }
            if inline
                && i.op == Opcode::InitField
                && i.c == 0
                && let Some((len, n)) = batch::span(&emitted[pc..])
            {
                a.call(
                    batch::run,
                    pc,
                    (n as u64) << 32 | len as u64,
                    Some(pc + len),
                );
            }
            // Scalar replace a fresh single-property literal whose only use
            // reads its own data property and overwrites the object register.
            // No call, alias, observable access, or interior branch on this path.
            if inline
                && i.op == Opcode::NewObject
                && i.imm == 1
                && let Some([def, get]) = unit.code.get(pc + 1..pc + 3)
                && def.op == Opcode::DefineField
                && def.a == i.a
                && def.b != i.a
                && get.op == Opcode::GetField
                && get.b == i.a
                && get.a == i.a
                && unit.resolve(*def).key() == unit.resolve(*get).key()
            {
                a.transfer(&Insn::new(Opcode::Mov, i.a, def.b, 0, 0), true);
                a.branch(pc + 3);
                continue;
            }
            if inline
                && i.op == Opcode::IterStart && i.imm == 0
                && let Some(close) = unit.code.get(pc + 7)
                && close.op == Opcode::IterClose && close.a == i.a
                && unit.code[pc + 1..pc + 7].chunks_exact(2).all(|pair| {
                    let (step, mv) = (pair[0], pair[1]);
                    step.op == Opcode::IterNext
                        && step.b == i.a
                        && step.a != step.c
                        && mv.op == Opcode::Mov
                        && mv.b == step.a
                        && [step.a, step.c, mv.a]
                            .iter()
                            .all(|&x| x < i.a || x - i.a > 2)
                })
            {
                a.call(unpack3, pc, 0, Some(pc + 8));
            }
            for (id, plan) in plans.iter().enumerate() {
                if pc == plan.start {
                    a.call(opt::execute, pc, id as u64, Some(plan.end));
                }
            }
            for (id, r) in regions.iter().enumerate() {
                if r.borrow().start == pc {
                    a.call(region, pc, id as u64, Some(r.borrow().end));
                }
            }
            if let Some(w) = &wide {
                if scalar.is_none() && mode >= 14 && !w.access.is_empty()
                    && unit.code.get(pc + 3).is_some_and(|i| i.op == Opcode::GetField)
                    && hinted(pc + 3)
                {
                    a.invariant(unit, pc, w)
                }
                a.specialize(pc, unit, w);
                if i.op == Opcode::CallMethod {
                    a.method_call(pc, i, w)
                }
            }
            if i.op == Opcode::Nop || a.transfer(i, inline) || (inline && a.fast(i, pc)) {
                continue;
            }
            if i.op == Opcode::Jmp && i.imm as usize > pc {
                a.branch(i.imm as usize);
                continue;
            }
            let target = matches!(
                i.op.format(),
                Format::Jump | Format::AJump | Format::ABJump | Format::AShortJump
            )
            .then_some(i.imm as usize);
            let operands =
                i.a as u64 | (i.b as u64) << 8 | (i.c as u64) << 16 | (i.imm as u64) << 32;
            if mask & 16 != 0 && i.op == Opcode::GetField && i.c != FIELD_NO_SITE {
                let callee = wide.as_ref().is_some_and(|w| w.method.is_some())
                    && unit.code[pc + 1..]
                        .iter()
                        .find(|k| k.op == Opcode::CallMethod)
                        .is_some_and(|k| k.b.checked_add(1) == Some(i.a));
                let fixed = !callee && wide.as_ref().is_some_and(|w| !w.access.is_empty()) && hinted(pc);
                if fixed {
                    a.slot_fast(i, pc, wide.as_ref().unwrap());
                    // Only fixed sites need a second helper to populate the guard.
                    // Other loads go straight to GetField's existing inline cache.
                    a.imm(1, operands);
                    a.helper(opt::fixed as *const () as usize);
                    a.words.extend([0xb4000080, 0xf9400009, 0xf9000029]);
                    a.branch(pc + 1);
                }
            }
            if direct && hints.iter().any(|&k| k != 0) && i.op == Opcode::Return {
                // Return the register index to the suspended generated caller.
                // The value itself stays rooted in the published frame.
                a.words.extend([0xf9400669, 0xb4000089]); // ldr x9,[x19,8]; cbz x9,slow
                a.imm(10, i.a as u64 + 2);
                a.words.push(0xf900066a);
                a.branch(a.exit);
            }
            let linkable = match i.op {
                Opcode::Call => i.c == 4 && i.b <= 251,
                Opcode::CallMethod => wide.as_ref().is_some_and(|w| w.method.is_some()),
                _ => false,
            };
            if direct && linkable {
                if mode >= 7 && i.op == Opcode::Call && i.c == 4 && i.b <= 251 {
                    let slot = Box::new(Cell::new(Site::default()));
                    let fragment = a.native_site(pc, i, &slot);
                    bindings.push(Binding { pc, slot, fragment });
                }
                a.linked(select(i.op), pc, operands);
            } else {
                a.call(select(i.op), pc, operands, target);
            }
        }
        labels.push(a.words.len());
        a.words.extend([0xa8c17bf3, 0xd65f03c0]); // ldp x19,lr,[sp],16; ret
        for (at, pc) in a.patches {
            let diff = labels[pc] as i64 - at as i64;
            assert!((-(1 << 25)..1 << 25).contains(&diff));
            a.words[at] = 0x14000000 | (diff as u32 & 0x03ffffff);
        }
        // Release assembler growth slack before computing relative addresses.
        if trim_code {
            a.words.shrink_to_fit();
        }
        if let Some(w) = &wide {
            w.relocate(&mut a.words);
        }
        for b in &bindings {
            b.relocate(&mut a.words, shared.unwrap().as_ptr())
        }
        unsafe { publish_code(a.words.as_ptr(), a.words.len() * 4) }
        Image {
            lazy_tail: Cell::new(None),
            wide,
            family: if mode >= 7 { eligible(unit, hints) } else { 0 },
            bindings,
            inline,
            typed: hints.iter().any(|&k| k != 0),
            plans,
            words: unsafe { core::mem::transmute::<Vec<u32>, Vec<UnsafeCell<u32>>>(a.words) },
            labels,
            regions,
        }
    }
    #[cfg_attr(feature = "pmu", inline(always))]
    fn enter<'a>(
        self: Rc<Self>,
        cx: &mut Cx<'a>,
        unit: UnitRef<'a>,
        pc: usize,
        saved: &mut Links<'a>,
    ) -> Flow {
        if pc == 0 {
            for r in &self.regions {
                r.borrow_mut().disabled = false
            }
        }
        let mut state = State {
            regs: core::ptr::null_mut(),
            leaf: 0,
            tick: core::ptr::addr_of_mut!(cx.heap.vm.poll),
            depth: cx.heap.vm.frames.len(),
            saved,
            cx,
            unit,
            image: self,
            flow: Flow::Next(usize::MAX),
        };
        state.refresh();
        type Entry = unsafe extern "C" fn(&mut State, *const u32);
        // Both pointers refer to the pinned, published Vec held by the current Rc.
        // Only the thunk keeps a state pointer, never a borrowed register window.
        unsafe {
            let entry: Entry = core::mem::transmute(state.image.words.as_ptr());
            let body = state.image.words.as_ptr().add(state.image.labels[pc]);
            entry(&mut state, body.cast());
        }
        state.flow
    }
}

// Keep only the compact fields used by this JIT. Argument and result
// descriptions remain in CZC, and never serve as proof of object identity.
#[derive(Clone, Copy)]
struct CallHint {
    site: (u32, u32, u32),
    target: u32,
    property: bool,
    number: bool,
}

impl CallHint {
    fn parse(owner: u32, rest: &str) -> Option<Self> {
        let mut parts = rest.splitn(4, '.');
        let (row, col) = parts.next()?.split_once(':')?;
        let site = (owner, row.parse().ok()?, col.parse().ok()?);
        let form = parts.next()?;
        let target = parts.next()?.parse().ok()?;
        let (result, args) = parts.next()?.split_once('\t')?;
        let number = result == "number";
        if site.1 == 0 || site.2 == 0 || !args.starts_with('[')
            || !matches!(form, "new" | "property" | "function" | "element")
        {
            return None;
        }
        Some(Self { site, target, property: form == "property", number })
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    summaries: Vec<Option<Rc<ipa::Summary>>>,
    coords: Vec<((u32, u32), u32)>,
    origins: Vec<(u32, bool)>,

    // (function row in the bundle, line and column in executable JS).
    field_sites: Vec<(u32, u32, u32)>,
    call_sites: Vec<CallHint>,
    facts: Vec<(u32, String, Facts)>,
    hints: Vec<(u32, String, [u8; 8])>,
    shared: Option<Rc<Vec<u32>>>,
    binds: usize,
    mode: u8,
    direct: [usize; 3],
    leaf_returns: usize,
    pub(crate) proof: [usize; 4],
    pub(crate) mask: u8,
    pub(crate) count: [usize; 5],
    images: crate::heap::hash::FxHashMap<(u32, u8), (Option<Weak<CodeUnit>>, Rc<Image>)>,
    pub(crate) fast: bool,
    #[cfg(feature = "oracle")]
    pub(crate) oracle: bool,
    built: usize,
    hono: usize,
    hits: usize,
    bytes: usize,
    loops: usize,
    seen: [u64; 4],
}
// The outer reader checked the CZC checksum and dependency manifest.
// Keep the executable sections borrowed until the compiler has consumed them.
fn take<'a>(s: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (v, tail) = s.split_at_checked(n)?;
    *s = tail;
    Some(v)
}
fn word(s: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(take(s, 4)?.try_into().ok()?))
}
fn text<'a>(s: &mut &'a [u8]) -> Option<&'a str> {
    let n = u16::from_le_bytes(take(s, 2)?.try_into().ok()?);
    core::str::from_utf8(take(s, n as usize)?).ok()
}
impl Cache {
    fn record_hint(&mut self, line: u32, name: &str, slot: usize, kind: &str) {
        if kind.starts_with("source.") {
            if slot == 255 && name == "origin" {
                self.origins.push((line, kind == "source.sdk"));
            }
            return;
        }
        if slot == 0 && self.mode >= 8 {
            if let Some(rest) = kind.strip_prefix("call.") {
                if let Some(site) = CallHint::parse(line, rest) {
                    self.call_sites.push(site);
                }
                return;
            }
            if let Some(rest) = kind.strip_prefix("field.") {
                // Older function-wide hints have no site. Use the ordinary IC.
                let Some((pos, _)) = rest.split_once('.') else { return };
                let Some((row, col)) = pos.split_once(':') else { return };
                let (Ok(row), Ok(col)) = (row.parse::<u32>(), col.parse::<u32>()) else { return };
                if row == 0 || col == 0 { return; }
                self.field_sites.push((line, row, col));
            }
            if let Some(e) = self.facts.iter_mut().find(|e| e.0 == line && e.1 == name) {
                e.2.note(kind);
            } else {
                let mut facts = Facts::default();
                facts.note(kind);
                self.facts.push((line, String::from(name), facts));
            }
            return;
        }
        if !(1..8).contains(&slot) {
            return;
        }
        let tag = match kind {
            "Float64Array" => 1,
            "Uint32Array" | "Int32Array" => 2,
            _ => return,
        };
        let k = tag | (self.mode.min(3) << 2);
        if let Some(h) = self.hints.iter_mut().find(|h| h.0 == line && h.1 == name) {
            h.2[slot] = k;
        } else {
            let mut a = [0; 8];
            a[slot] = k;
            self.hints.push((line, String::from(name), a));
        }
    }
    pub(crate) fn load_czc<'a>(&mut self, mut bytes: &'a [u8], mode: u8) -> Option<&'a str> {
        if take(&mut bytes, 4)? != b"CZC1" || word(&mut bytes)? != 1 {
            return None;
        }
        let mut lengths = [0usize; 5];
        for n in &mut lengths {
            *n = word(&mut bytes)? as usize
        }
        if word(&mut bytes)? != 0 {
            return None;
        }
        take(&mut bytes, 32)?;
        take(&mut bytes, lengths[0])?;
        let js = core::str::from_utf8(take(&mut bytes, lengths[1])?).ok()?;
        let mut hints = take(&mut bytes, lengths[2])?;
        // Embedded diagnostics bypass the SD cache reader. Require the same
        // final policy marker before accepting any coordinates or hints.
        hints = hints.strip_suffix(b"\x01\0\0\0\xff\x03\0czc\x08\0graph-v4")?;
        take(&mut bytes, lengths[3])?;
        let mut coords = take(&mut bytes, lengths[4])?;
        if !bytes.is_empty() || js.is_empty() {
            return None;
        }
        self.mode = mode;
        let mut prev = (0, 0);
        while !coords.is_empty() {
            let key = (word(&mut coords)?, word(&mut coords)?);
            let orig = word(&mut coords)?;
            if key <= prev || key.0 == 0 || key.1 == 0 || orig == 0 {
                return None;
            }
            prev = key;
            self.coords.push((key, orig));
        }
        while !hints.is_empty() {
            let line = word(&mut hints)?;
            let slot = take(&mut hints, 1)?[0] as usize;
            let name = text(&mut hints)?;
            let kind = text(&mut hints)?;
            if line == 0 || name.is_empty() || kind.is_empty() {
                return None;
            }
            self.record_hint(line, name, slot, kind);
        }
        self.field_sites.sort_unstable();
        self.call_sites.sort_unstable_by_key(|h| h.site);
        Some(js)
    }
    fn call_hint(&self, owner: u32, u: &CodeUnit, pc: usize) -> Option<CallHint> {
        let (row, col) = u.position(pc as u32)?;
        let key = (owner, row, col);
        let i = self.call_sites.partition_point(|h| h.site < key);
        let h = *self.call_sites.get(i)?;
        if h.site != key || self.call_sites.get(i + 1).is_some_and(|next| next.site == key) {
            return None;
        }
        Some(h)
    }

    pub(crate) fn sdk_function(&self, pos: Option<(u32, u32)>) -> bool {
        if self.origins.is_empty() { return false; }
        let row = self.mapped_row(pos);
        let n = self.origins.partition_point(|&(start, _)| start <= row);
        n > 0 && self.origins[n-1].1
    }

    fn mapped_row(&self, pos: Option<(u32, u32)>) -> u32 {
        let Some(p) = pos else { return 0 };
        if self.coords.is_empty() {
            return p.0;
        }
        let i = self.coords.partition_point(|(xy, _)| *xy <= p);
        if i > 0 && self.coords[i - 1].0.0 == p.0 {
            self.coords[i - 1].1
        } else {
            0
        }
    }
}

impl Cache {
    #[inline]
    fn get(&mut self, id: CodeUnitId, u: &UnitRef) -> Rc<Image> {
        let key = (id.index(), self.mask);
        if let Some((weak, img)) = self.images.get(&key)
            && weak
                .as_ref()
                .is_none_or(|w| core::ptr::eq(w.as_ptr(), &**u))
        {
            self.hits += 1;
            return img.clone();
        }
        self.build_image(key, u)
    }

    #[cold]
    fn build_image(&mut self, key: (u32, u8), u: &UnitRef) -> Rc<Image> {
        let guard = match u {
            UnitRef::Dynamic(rc) => Some(Rc::downgrade(rc)),
            UnitRef::Static(_) => None,
        };
        if guard.is_some() {
            self.images
                .retain(|_, (w, _)| w.as_ref().is_none_or(|rc| rc.strong_count() > 0));
        }
        let line = self.mapped_row(u.definition());
        let h = self
            .hints
            .iter()
            .find(|h| h.0 == line && h.1.as_str() == &*u.debug_name)
            .map(|h| h.2)
            .unwrap_or_default();
        if self.mode >= 7
            && self.shared.is_none()
            && u.code.iter().any(|i| i.op == Opcode::Call && i.c == 4)
        {
            let code = shared_leaf();
            self.bytes += code.len() * 4;
            self.shared = Some(code);
        }
        let mut facts = self
            .facts
            .iter()
            .find(|e| e.0 == line && (u.debug_name.is_empty() || e.1.as_str() == &*u.debug_name))
            .map(|e| e.2)
            .unwrap_or_default();
        // The arithmetic stub still has a single patch slot per function.
        // Choose by exact PC, then keep all runtime guards in Wide::learn.
        if self.mode >= 10 && !self.call_sites.is_empty() {
            let mut sites = u.code.iter().enumerate().filter(|(_, i)| i.op == Opcode::CallMethod);
            if let Some((pc, _)) = sites.next()
                && sites.next().is_none()
                && let Some(h) = self.call_hint(line, u, pc)
                && h.property && h.number && h.target != 0
            {
                facts.method = h.target;
            }
        }
        facts.original = line;
        let img = Rc::new(Image::build(
            u,
            self.mask,
            h,
            self.mode,
            self.shared.as_ref(),
            facts,
            &self.field_sites,
            self.mode == 15 && !self.call_sites.is_empty(),
        ));
        if img.wide.as_ref().is_some_and(|w| w.method.is_some()) {
            self.bytes += 512;
        }
        if u.filename() == Some("opt.js") {
            for r in &img.regions {
                let r = r.borrow();
                if r.reused() {
                    log(format!(
                        "allocation {} {} {}",
                        u.debug_name,
                        r.colors.len(),
                        1 + r.colors.iter().max().unwrap()
                    ))
                }
            }
        }
        self.built += 1;
        self.bytes += img.plans.iter().map(|p| p.bytes()).sum::<usize>()
            + img.words.len() * 4
            + img
                .regions
                .iter()
                .map(|r| r.borrow().code.words().len() * 4)
                .sum::<usize>();
        if u.filename() == Some("hono.js") {
            self.hono += 1
        }
        for i in u.code.iter() {
            let k = i.op as usize;
            self.seen[k / 64] |= 1 << (k % 64)
        }
        self.images.insert(key, (guard, img.clone()));
        img
    }
    pub(crate) fn report(&self) {
        let hits: u64 = self
            .images
            .values()
            .flat_map(|(_, img)| img.bindings.iter())
            .map(|b| b.slot.get().hits)
            .sum();
        log(format!("ABI binds={} bl={}", self.binds, hits));
        log(format!("LEAF returns {}", self.leaf_returns));
        log(format!("LINK total/typed/resumed {:?}", self.direct));
        log(format!("PROOF hit/miss/batch/fallback {:?}", self.proof));
        log(format!("OPT counts {:?}", self.count));
        let count: u32 = self.seen.iter().map(|v| v.count_ones()).sum();
        log(format!(
            "JIT built={} hono={} hits={} bytes={} loops={} lowered={}/{}",
            self.built,
            self.hono,
            self.hits,
            self.bytes,
            self.loops,
            count,
            Opcode::ALL.len()
        ))
    }
}

// Only transfers between frames, handler entries and dynamic subroutine returns
// come back here. Ordinary branches never re-enter Rust to select the next op.
macro_rules! run_variant {
 ($(#[$attr:meta])* $name:ident, $slots:expr) => {
 $(#[$attr])*
 pub(super) fn $name(cx: &mut Cx, start: usize) -> Result<Value, Throw> {
    // Explicit None values let the bare-metal backend initialize only
    // the tags, without copying eight Saved payloads through a temporary.
    let mut saved=Links{slots:$slots,len:0};
    let mut pc = start;
    loop {
        let frame = top_frame(&cx.heap.vm.frames);
        let u = cx.unit(frame.unit);
        let image = cx.heap.vm.jit.get(frame.unit, &u);
        match image.enter(cx, u, pc,&mut saved) {
            Flow::End(r) => return r,
            Flow::Next(next) => pc = next,
            Flow::Restore(r) => {
                let frame = top_frame(&cx.heap.vm.frames);
                let caller = cx.unit(frame.unit);
                raise_top(cx, frame_end(&frame, &caller));
                cx.heap.vm.registers[r.dst as usize] = r.value;
                pc = r.pc as usize;
            }
        }
    }
}

 };
}
#[cfg(not(feature = "pmu"))]
run_variant!(run, [None, None, None, None, None, None, None, None]);
#[cfg(feature = "pmu")]
run_variant!(
    #[inline(never)]
    #[unsafe(link_section = ".czbench0")]
    baseline,
    [const { None }; 8]
);
#[cfg(feature = "pmu")]
run_variant!(
    #[inline(never)]
    #[unsafe(link_section = ".czbench1")]
    array,
    const { [const { None }; 8] }
);
#[cfg(feature = "pmu")]
run_variant!(
    #[inline(never)]
    #[unsafe(link_section = ".czbench2")]
    direct,
    [None, None, None, None, None, None, None, None]
);
#[cfg(feature = "pmu")]
pub(super) fn run(cx: &mut Cx, start: usize) -> Result<Value, Throw> {
    unsafe extern "C" {
        fn board_mode() -> usize;
    }
    let entries: [fn(&mut Cx, usize) -> Result<Value, Throw>; 3] = [baseline, array, direct];
    entries[unsafe { board_mode() }](cx, start)
}
