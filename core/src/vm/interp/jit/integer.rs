//! Pure integer functions. x19..26 = signed exact integers, x27 = poll, x28 = budget.
use Opcode::*;
use alloc::{vec, vec::Vec};
use crate::{
    Value,
    bytecode::{CodeUnit, Format, Insn, Opcode, flags},
};
pub const RETRY: i64 = 1 << 62;
pub const STOP: i64 = i64::MIN;
const AL: u32 = 14;
unsafe extern "C" {
    fn publish_code(p: *const u32, n: usize);
    fn native_poll() -> i32;
}
pub struct Native(Vec<u32>);
impl Native {
    pub fn words(&self) -> &[u32] {
        &self.0
    }
    pub fn call(&self, a: i32, b: i32) -> i64 {
        type Entry = unsafe extern "C" fn(i32, i32, unsafe extern "C" fn() -> i32) -> i64;
        unsafe {
            let f: Entry = core::mem::transmute(self.0.as_ptr());
            f(a, b, native_poll)
        }
    }
}
struct Emitter {
    region: bool,
    w: Vec<u32>,
    labels: Vec<usize>,
    patch: Vec<(usize, usize, u32)>,
    retry: usize,
    stop: usize,
    done: usize,
}
fn rr(base: u32, d: u32, x: u32, y: u32) -> u32 {
    base | d | x << 5 | y << 16
}
fn mov(d: u32, s: u32) -> u32 {
    rr(0xaa000000, d, 31, s)
}
fn sx(d: u32, s: u32) -> u32 {
    0x93407c00 | d | s << 5
}
impl Emitter {
    fn emit(&mut self, w: u32) {
        self.w.push(w)
    }
    fn imm(&mut self, d: u32, v: i32) {
        let u = v as u32;
        self.emit(0x52800000 | (u & 65535) << 5 | d);
        if u >> 16 != 0 {
            self.emit(0x72a00000 | (u >> 16) << 5 | d)
        }
        if v < 0 {
            self.emit(sx(d, d))
        }
    }
    fn branch(&mut self, to: usize, c: u32) {
        self.patch.push((self.w.len(), to, c));
        self.emit(0);
    }
    fn jump(&mut self, pc: usize, to: usize, c: u32) {
        if to > pc {
            self.branch(to, c);
            return;
        }
        if c != AL {
            self.branch(pc + 1, c ^ 1)
        }
        if self.region {
            self.emit(0x910005ad);
        } // add x13,x13,#1 (taken back-edge)
        self.emit(0x7100079c); // subs w28,w28,#1
        self.branch(to, 1);
        if self.region {
            self.emit(0xa9bf37ec);
            self.emit(0xa9bf7fee);
        } // save counters and pointer
        self.emit(0xd63f0360); // blr x27
        if self.region {
            self.emit(0xa8c17fee);
            self.emit(0xa8c137ec);
        }
        self.emit(0x7100001f); // cmp w0,#0
        self.branch(self.stop, 1);
        self.imm(28, 256);
        self.branch(to, AL);
    }
    fn exact(&mut self, d: u32) {
        // Bits 63..53 equal => in [-2^53,2^53), exact in JS Number.
        self.emit(0x9375fc09 | d << 5); // asr x9,xd,#53
        self.emit(rr(0xeb80fc00, 31, 9, d)); // cmp x9,xd,asr #63
        self.branch(self.retry, 1);
    }
    fn finish(mut self) -> Option<Native> {
        self.labels[self.retry] = self.w.len();
        self.emit(0xd2e80000); // x0 = 1<<62
        self.branch(self.done, AL);
        self.labels[self.stop] = self.w.len();
        self.emit(0xd2f00000); // x0 = 1<<63
        self.labels[self.done] = self.w.len();
        for r in [29, 27, 25, 23, 21, 19] {
            self.emit(0xa8c10000 | (r + 1) << 10 | 31 << 5 | r); // ldp post +16
        }
        self.emit(0xd65f03c0);
        if self.w.len() > 4096 {
            return None;
        }
        for (at, label, c) in self.patch {
            let delta = (*self.labels.get(label)? as i32 - at as i32) as u32;
            self.w[at] = if c == AL {
                0x14000000 | (delta & 0x3ffffff)
            } else {
                0x54000000 | (delta & 0x7ffff) << 5 | c
            };
        }
        unsafe { publish_code(self.w.as_ptr(), self.w.len() * 4) }
        Some(Native(self.w))
    }
}
pub(crate) fn cond(op: Opcode) -> Option<u32> {
    Some(match op {
        JLt | JLtI | JNgte | JNgteI => 11,
        JGt | JGtI | JNlte | JNlteI => 12,
        JLte | JLteI | JNgt | JNgtI => 13,
        JGte | JGteI | JNlt | JNltI => 10,
        JEq | JEqI | JStrictEq | JStrictEqI => 0,
        JNeq | JNeqI | JStrictNeq | JStrictNeqI => 1,
        _ => return None,
    })
}
// Forward must-analysis: only keep definitely initialized registers at joins.
fn verify(code: &[Insn], registers: u16, initial: Option<u16>) -> Option<u16> {
    let n = code.len();
    let region = initial.is_none();
    let mut inputs = 0;
    let mut states = vec![None; n + usize::from(region)];
    states[0] = Some(initial.unwrap_or(0));
    loop {
        let mut changed = false;
        for (pc, i) in code.iter().enumerate() {
            let Some(mut state) = states[pc] else {
                continue;
            };
            let bit = |r: u8| {
                if u16::from(r) < registers {
                    Some(1u16 << r)
                } else {
                    None
                }
            };
            let mut read = |r| {
                let mask = bit(r)?;
                if state & mask == 0 {
                    if !region {
                        return None;
                    }
                    inputs |= mask;
                }
                Some(())
            };
            let mut edge = |to: usize, s: u16| -> Option<()> {
                let old = states.get_mut(to)?;
                let new = Some(old.unwrap_or(s) & s);
                if *old != new {
                    *old = new;
                    changed = true
                }
                Some(())
            };
            match i.op {
                Nop => (),
                LoadEmpty if !region => state &= !bit(i.a)?,
                LoadInt => state |= bit(i.a)?,
                CheckInit => read(i.a)?,
                Return if !region => {
                    read(i.a)?;
                    continue;
                }
                Jmp | JmpBack => {
                    edge(i.imm as usize, state)?;
                    continue;
                }
                JTrue | JFalse => {
                    read(i.a)?;
                    edge(i.imm as usize, state)?
                }
                op if cond(op).is_some() => {
                    read(i.a)?;
                    if op.format() == Format::ABJump {
                        read(i.b)?
                    }
                    edge(i.imm as usize, state)?
                }
                Mov | Plus | ToNumeric | Inc | Dec | BitNot | Neg | Add | AddI | Sub | SubI
                | Mul | MulI | BitAnd | BitOr | BitXor | BitAndI | BitOrI | BitXorI | Shl
                | ShlI | Shr | ShrI | Sar | SarI => {
                    read(i.b)?;
                    if i.op.format() == Format::ABC {
                        read(i.c)?
                    }
                    state |= bit(i.a)?;
                }
                _ => return None,
            }
            edge(pc + 1, state)?;
        }
        if !changed {
            return states[..n].iter().all(Option::is_some).then_some(inputs);
        }
    }
}
pub fn compile(u: &CodeUnit) -> Option<Native> {
    if u.code.is_empty()
        || u.code.len() > 512
        || u.register_count > 8
        || u.parameter_count > 2
        || !u.handlers().is_empty()
        || !u.captures.is_empty()
        || u.spill_slots != 0
        || u.flags & !(flags::STRICT | flags::CONSTRUCTOR | flags::PROTOTYPE | flags::ARROW) != 0
    {
        return None;
    }
    verify(
        &u.code,
        u.register_count,
        Some((2u16 << u.parameter_count) - 2),
    )?;
    lower(&u.code, false)
}
fn lower(code: &[Insn], region: bool) -> Option<Native> {
    let n = code.len();
    let extra = usize::from(region);
    let mut e = Emitter {
        region,
        w: Vec::new(),
        labels: vec![0; n + 3 + extra],
        patch: Vec::new(),
        retry: n + extra,
        stop: n + 1 + extra,
        done: n + 2 + extra,
    };
    for r in (19..=29).step_by(2) {
        e.emit(0xa9bf0000 | (r + 1) << 10 | 31 << 5 | r); // stp pre -16
    }
    let mut heads = vec![false; n + 1];
    if region {
        e.emit(mov(14, 0)); // x14 = private [i64;10], not the VM register file
        for r in 0..8 {
            e.emit(0xf9400000 | r << 10 | 14 << 5 | (19 + r));
        }
        e.imm(12, 0);
        e.imm(13, 0);
        heads[0] = true;
        heads[n] = true;
        for (pc, i) in code.iter().enumerate() {
            if is_jump(i.op) {
                heads[i.imm as usize] = true;
                heads[pc + 1] = true;
            }
        }
    } else {
        e.emit(sx(20, 0));
        e.emit(sx(21, 1));
    }
    e.emit(mov(27, 2));
    e.imm(28, 256);
    for (pc, i) in code.iter().enumerate() {
        e.labels[pc] = e.w.len();
        if heads[pc] {
            let len = 1 + heads[pc + 1..].iter().position(|&v| v)?;
            e.emit(0x9100018c | (len as u32) << 10); // add x12,x12,#block_len
        }
        let d = 19 + i.a as u32;
        let x = 19 + i.b as u32;
        let y = if i.op.format() == Format::ABInt {
            e.imm(8, i.int());
            8
        } else {
            19 + i.c as u32
        };
        match i.op {
            Nop | CheckInit | LoadEmpty => (),
            LoadInt => e.imm(d, i.int()),
            Mov | Plus | ToNumeric => e.emit(mov(d, x)),
            Inc | Dec => {
                e.emit((if i.op == Inc { 0x91000400 } else { 0xd1000400 }) | x << 5 | d);
                e.exact(d)
            }
            Neg => {
                e.emit(0xf100001f | x << 5);
                e.branch(e.retry, 0); // -0
                e.emit(rr(0xcb000000, d, 31, x));
                e.exact(d)
            }
            Add | AddI | Sub | SubI => {
                let base = if matches!(i.op, Add | AddI) {
                    0x8b000000
                } else {
                    0xcb000000
                };
                e.emit(rr(base, d, x, y));
                e.exact(d)
            }
            Mul | MulI => {
                e.emit(rr(0xca000000, 10, x, y)); // save sign before overwriting
                e.emit(rr(0x9b407c00, 11, x, y)); // smulh
                e.emit(rr(0x9b007c00, d, x, y));
                e.emit(rr(0xeb80fc00, 31, 11, d));
                e.branch(e.retry, 1);
                e.exact(d);
                e.emit(0xf100001f | d << 5); // cmp xd,#0
                e.emit(0xfa400940); // ccmp x10,#0,#0,eq
                e.branch(e.retry, 4); // negative zero
            }
            BitNot => {
                e.emit(rr(0x2a200000, d, 31, x));
                e.emit(sx(d, d))
            }
            BitAnd | BitAndI | BitOr | BitOrI | BitXor | BitXorI | Shl | ShlI | Sar | SarI
            | Shr | ShrI => {
                let op = match i.op {
                    BitAnd | BitAndI => 0x0a000000,
                    BitOr | BitOrI => 0x2a000000,
                    BitXor | BitXorI => 0x4a000000,
                    Shl | ShlI => 0x1ac02000,
                    Sar | SarI => 0x1ac02800,
                    _ => 0x1ac02400,
                };
                e.emit(rr(op, d, x, y));
                if !matches!(i.op, Shr | ShrI) {
                    e.emit(sx(d, d))
                }
            }
            Jmp | JmpBack => e.jump(pc, i.imm as usize, AL),
            JTrue | JFalse => {
                e.emit(0xf100001f | d << 5);
                e.jump(pc, i.imm as usize, if i.op == JTrue { 1 } else { 0 })
            }
            Return => {
                e.emit(mov(0, d));
                e.branch(e.done, AL)
            }
            op => {
                let c = cond(op)?;
                let rhs = if op.format() == Format::AShortJump {
                    e.imm(8, i.short() as i32);
                    8
                } else {
                    x
                };
                e.emit(rr(0xeb000000, 31, d, rhs));
                e.jump(pc, i.imm as usize, c);
            }
        }
    }
    if region {
        e.labels[n] = e.w.len();
        for r in 0..8 {
            e.emit(0xf9000000 | r << 10 | 14 << 5 | (19 + r));
        }
        e.emit(0xf90021cc);
        e.emit(0xf90025cd); // executed instructions and back-edges
        e.imm(0, 0);
        e.branch(e.done, AL);
    }
    e.finish()
}
fn is_jump(op: Opcode) -> bool {
    matches!(op, JTrue | JFalse | Jmp | JmpBack) || cond(op).is_some()
}

mod color;
pub struct Region {
    pub start: usize,
    pub end: usize,
    slots: Vec<u8>,
    pub colors: Vec<u8>,
    outputs: u16,
    inputs: u16,
    pub code: Native,
    pub entries: u64,
    pub completed: u64,
    pub retries: u64,
    pub edges: u64,
    pub ops: u64,
    pub disabled: bool,
}
pub enum Exit {
    Resume(usize),
    Retry,
    Stop,
}
impl Region {
    pub fn reused(&self) -> bool {
        self.outputs != u16::MAX
    }
    fn build(u: &CodeUnit, body:&[Insn], start: usize, end: usize) -> Option<Self> {
        let mut code = body[start..end].to_vec();
        // Drop lexical resets only when the first access is an unconditional
        // numeric definition and no control transfer or read can intervene.
        let mut cleaned = false;
        for pos in 0..code.len() {
            if code[pos].op != LoadEmpty {
                continue;
            }
            let r = code[pos].a;
            let mut overwritten = false;
            for j in &code[pos + 1..] {
                if j.op == LoadEmpty || j.op == Nop {
                    continue;
                }
                if is_jump(j.op) || j.op == CheckInit && j.a == r {
                    break;
                }
                if j.op == CheckInit {
                    continue;
                }
                if j.b == r || j.c == r {
                    break;
                }
                if j.a == r {
                    overwritten = true;
                    break;
                }
            }
            if !overwritten {
                return None;
            }
            code[pos] = Insn::new(Nop, 0, 0, 0, 0);
            cleaned = true;
        }
        let mut slots = Vec::new();
        let mut map = |r: &mut u8| -> Option<()> {
            if *r as u16 >= u.register_count {
                return None;
            }
            if let Some(i) = slots.iter().position(|&v| v == *r) {
                *r = i as u8;
            } else {
                if slots.len() == 16 {
                    return None;
                }
                slots.push(*r);
                *r = (slots.len() - 1) as u8;
            }
            Some(())
        };
        for i in &mut code {
            if is_jump(i.op) {
                if !(start..=end).contains(&(i.imm as usize)) {
                    return None;
                }
                i.imm -= start as u32;
            }
            match i.op.format() {
                Format::None | Format::Jump => (),
                Format::AInt | Format::AKey | Format::AJump | Format::AShortJump => map(&mut i.a)?,
                Format::AB | Format::ABInt | Format::ABJump => {
                    map(&mut i.a)?;
                    map(&mut i.b)?
                }
                Format::ABC => {
                    map(&mut i.a)?;
                    map(&mut i.b)?;
                    map(&mut i.c)?
                }
                _ => return None,
            }
        }
        let inputs = verify(&code, slots.len() as u16, None)?;
        let (inputs, colors, outputs) = if slots.len() > 8 || cleaned {
            // The immediate return makes the full live-out set explicit.
            let ret = body.get(end)?;
            if ret.op != Return {
                return None;
            }
            let outputs = 1u16 << slots.iter().position(|&x| x == ret.a)?;
            let (live, colors) = color::allocate(&mut code, slots.len(), outputs)?;
            if inputs & !live != 0 {
                return None;
            }
            (live, colors, outputs)
        } else {
            (inputs, (0..slots.len() as u8).collect(), u16::MAX)
        };
        Some(Self {
            start,
            end,
            slots,
            colors,
            outputs,
            inputs,
            code: lower(&code, true)?,
            entries: 0,
            completed: 0,
            retries: 0,
            edges: 0,
            ops: 0,
            disabled: false,
        })
    }
    pub fn find(u: &CodeUnit, body:&[Insn]) -> Vec<Self> {
        let mut loops = Vec::new();
        if body.len() > 2048 || !u.handlers().is_empty() || u.spill_slots != 0 {
            return loops;
        }
        // Prefer outer loops. Intervals with calls, escaping jumps or heap operations fail verification.
        for (pc, i) in body.iter().enumerate().rev() {
            let start = i.imm as usize;
            if !is_jump(i.op) || start > pc || pc - start >= 512 || loops.len() >= 8 {
                continue;
            }
            if loops
                .iter()
                .any(|r: &Region| r.start <= pc && r.end > start)
            {
                continue;
            }
            if let Some(r) = Self::build(u, body, start, pc + 1) {
                loops.push(r)
            }
        }
        loops
    }
    pub fn run(&mut self, regs: &mut [Value]) -> Exit {
        self.entries += 1;
        let mut frame = [RETRY; 10];
        for (i, &r) in self.slots.iter().enumerate() {
            if self.inputs & (1 << i) != 0 {
                let Some(x) = regs[r as usize].as_int32() else {
                    return self.retry();
                };
                frame[self.colors[i] as usize] = i64::from(x);
            }
        }
        type Entry = unsafe extern "C" fn(*mut i64, usize, unsafe extern "C" fn() -> i32) -> i64;
        // Code and frame remain live across yield. No VM call or heap mutation inside the region.
        let status = unsafe {
            let f: Entry = core::mem::transmute(self.code.0.as_ptr());
            f(frame.as_mut_ptr(), 0, native_poll)
        };
        if status == STOP {
            return Exit::Stop;
        }
        if status != 0 {
            return self.retry();
        }
        for (i, &r) in self.slots.iter().enumerate() {
            if self.outputs & (1 << i) == 0 {
                continue;
            }
            let n = frame[self.colors[i] as usize];
            // Unwritten temporaries keep their original (possibly nonnumeric) value.
            if n != RETRY {
                regs[r as usize] = if let Ok(x) = i32::try_from(n) {
                    Value::int32(x)
                } else {
                    Value::number(n as f64)
                };
            }
        }
        self.completed += 1;
        self.ops += frame[8] as u64;
        self.edges += frame[9] as u64;
        Exit::Resume(self.end)
    }
    fn retry(&mut self) -> Exit {
        // Do not replay a late guard failure on every remaining iteration.
        self.disabled = true;
        self.retries += 1;
        Exit::Retry
    }
}
