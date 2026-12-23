//! Guarded optimizations for counted loops and own data properties.
use super::*;
use crate::heap::buffer::ElementKind;
use Opcode::*;
unsafe extern "C" {
    fn native_poll() -> i32;
}

#[repr(C)]
pub(super) struct Access(*const Value, *mut Value);
pub(super) extern "C" fn own(st: &mut State, args: u64) -> Access {
    let miss = Access(core::ptr::null(), core::ptr::null_mut());
    let heap = &mut *st.cx.heap;
    let base = top_frame(&heap.vm.frames).base as usize;
    let regs = window(&mut heap.vm.registers, base);
    if st.image.inline {st.regs=regs.as_mut_ptr();}
    let Some(obj) = regs[(args >> 8) as u8 as usize].as_object() else {
        return miss;
    };
    let site=st.unit.active_ic_base() + (args >> 16) as u8 as usize;
    let mut entry=heap.ics.entries[site];
    let h=heap.objects.get(obj.index());
    if h.shape.0!=entry.w0 {
        let Some(row)=heap.ics.poly_row(site) else{return miss};
        let Some(&hit)=row.iter().find(|e|e.w0==h.shape.0) else{return miss};
        entry=hit;
    }
    if entry.w1!=NONE || entry.w0==ic::EMPTY_TAG {return miss}
    heap.vm.jit.count[4] += 1;
    Access(
        heap.values.slot_ptr(h.slots_start + entry.w2),
        unsafe{regs.as_mut_ptr().add(args as u8 as usize)},
    )
}


pub(super) extern "C" fn fixed(st:&mut State,args:u64)->Access {
    let heap=&mut *st.cx.heap;
    let base=top_frame(&heap.vm.frames).base as usize;
    let regs=window(&mut heap.vm.registers,base);
    st.regs=regs.as_mut_ptr();
    let Some(id)=regs[(args>>8) as u8 as usize].as_object() else{return Access(core::ptr::null(),core::ptr::null_mut())};
    let h=heap.objects.get(id.index());
    let w=st.image.wide.as_ref().unwrap();
    let index=(args>>16) as u8 as usize;
    // Reuse the canonical IC on a miss. The native plan only borrows
    // data validated by the current shape and generation.
    let e=heap.ics.entries[st.unit.active_ic_base()+index];
    if e.w1!=NONE || e.w0==ic::EMPTY_TAG || e.w0!=h.shape.0{
        return Access(core::ptr::null(),core::ptr::null_mut())
    }
    let offset=e.w2;
    if w.level>=12 {
        w.access[index].data.set([FIELD_EPOCH.load(core::sync::atomic::Ordering::Relaxed),
            heap.objects.jit_base(),heap.values.jit_base(),h.shape.0 as u64|((offset as u64)<<32)]);
    }
    Access(heap.values.slot_ptr(h.slots_start+offset),unsafe{regs.as_mut_ptr().add(args as u8 as usize)})
}
struct Code(Vec<u32>);
impl Code {
    fn finish(mut w: Vec<u32>, head: usize, counter: u32, tail: &[u32]) -> Self {
        w.push(0xf1000400 | counter << 5 | counter); // subs xn,xn,1
        w.push(0x54000001 | (((head as i32 - w.len() as i32) as u32 & 0x7ffff) << 5));
        w.extend_from_slice(tail);
        w.push(0xd65f03c0);
        unsafe { publish_code(w.as_ptr(), w.len() * 4) }
        Self(w)
    }
}
struct Float {
    slots: Vec<u8>,
    inputs: u8,
    dst: usize,
    code: Code,
}
impl Float {
    // Map up to seven numeric values to d0..d6. d7 is the immediate temporary.
    fn build(body: &[Insn], idx: u8, bound: u8, ret: u8) -> Option<Self> {
        let mut slots = Vec::new();
        let mut reg = |r: u8| -> Option<u32> {
            if r == idx {
                return None;
            }
            if let Some(i) = slots.iter().position(|&x| x == r) {
                return Some(i as u32);
            }
            if slots.len() == 7 {
                return None;
            }
            slots.push(r);
            Some(slots.len() as u32 - 1)
        };
        let mut ops = vec![];
        let (mut inputs, mut written) = (0u8, 0u8);
        for i in body {
            let op = match i.op {
                Add | AddI => 0x1e602800,
                Sub | SubI => 0x1e603800,
                Mul | MulI => 0x1e600800,
                Div => 0x1e601800,
                _ => return None,
            };
            if i.a == bound {
                return None;
            }
            let b = reg(i.b)?;
            inputs |= (1 << b) & !written;
            let c = if i.op.format() == Format::ABInt {
                ops.push(0x52800009 | ((i.imm & 65535) << 5));
                if i.imm >> 16 != 0 {
                    ops.push(0x72a00009 | ((i.imm >> 16) << 5))
                }
                ops.push(0x1e620127);
                7 // scvtf d7,w9
            } else {
                let c = reg(i.c)?;
                inputs |= (1 << c) & !written;
                c
            };
            let a = reg(i.a)?;
            written |= 1 << a;
            ops.push(op | a | b << 5 | c << 16);
        }
        let dst = slots.iter().position(|&r| r == ret)?;
        if written & (1 << dst) == 0 {
            return None;
        }
        let mut w = vec![];
        for j in 0..slots.len() as u32 {
            if inputs & (1 << j) != 0 {
                w.push(0xfd400000 | j | j << 10)
            }
        }
        let head = w.len();
        w.extend(ops);
        let tail: Vec<_> = (0..slots.len() as u32)
            .filter(|j| written & (1 << j) != 0)
            .map(|j| 0xfd000000 | j | j << 10)
            .collect();
        Some(Self {
            slots,
            inputs,
            dst,
            code: Code::finish(w, head, 1, &tail),
        })
    }
    fn run(&self, regs: &mut [Value], mut n: usize) -> Result<bool, ()> {
        let mut frame = [0.0f64; 7];
        for (j, &r) in self.slots.iter().enumerate() {
            if self.inputs & (1 << j) != 0 {
                let Some(x) = regs[r as usize].as_f64() else {
                    return Ok(false);
                };
                frame[j] = x;
            }
        }
        type F = unsafe extern "C" fn(*mut f64, usize);
        let f: F = unsafe { core::mem::transmute(self.code.0.as_ptr()) };
        while n > 0 {
            let size = n.min(256);
            unsafe { f(frame.as_mut_ptr(), size) }
            n -= size;
            if n > 0 && unsafe { native_poll() } != 0 {
                return Err(());
            }
        }
        regs[self.slots[self.dst] as usize] = Value::number(frame[self.dst]);
        Ok(true)
    }
}

struct Pair {
    batch:Option<Code>,
    scalar: Code,
    vector: Code,
}
impl Pair {
    fn build(op: Opcode, double: bool, batch:bool) -> Option<Self> {
        let (scalar, vector) = match (double, op) {
            (false, Add) => (0x0b050084, 0x4ea58484),
            (false, Sub) => (0x4b050084, 0x6ea58484),
            (false, BitXor) => (0x4a050084, 0x6e251c84),
            (false, BitAnd) => (0x0a050084, 0x4e251c84),
            (false, BitOr) => (0x2a050084, 0x4ea51c84),
            (true, Add) => (0x1e652884, 0x4e65d484),
            (true, Sub) => (0x1e653884, 0x4ee5d484),
            (true, Mul) => (0x1e650884, 0x6e65dc84),
            _ => return None,
        };
        let lower = |wide: bool| {
            let mut w = vec![];
            // Replicate the NaN box boundary and canonical NaN into both lanes.
            if double {
                w.extend([0x4e080c86, 0x4e080ca7])
            }
            let head = w.len();
            let (loads, store) = if wide {
                ([0x3cc10424, 0x3cc10445], 0x3c810404)
            } else if double {
                ([0xfc408424, 0xfc408445], 0xfc008404)
            } else {
                ([0xb8404424, 0xb8404445], 0xb8004404)
            };
            w.extend(loads);
            // Same canonicalization as Value::number for both loads and result.
            let fix = [0x6ee63c80, 0x6ea01ce4];
            if double {
                w.extend(fix);
                w.extend([0x6ee63ca0, 0x6ea01ce5])
            }
            w.push(if wide { vector } else { scalar });
            if double {
                w.extend(fix)
            }
            w.push(store);
            Code::finish(w, head, 3, &[])
        };
        Some(Self {
            scalar: lower(false),
            batch:batch.then(||batch_code(vector,double)),
            vector: lower(true),
        })
    }
}
// A view's object identity and its internal slots are stable until sweep.
// Neither IDs nor pointers are rooted. After a collection all entries miss.
// Only fixed stores qualify. Re-borrow slices and check spans on every use.
#[derive(Clone,Copy)]
struct Proof {
    epoch:u64,
    keys:[u64;3],
    limit:usize,
    views:[(crate::heap::buffer::View,crate::value::ObjectId);3],
}

// Four simultaneous vector pairs. Allocate consecutive caller-saved SIMD
// registers for each LD1 list. Reuse the left input for the result once dead.
// v0 is the NaN mask, v6/v7 hold constants for the f64 specialization.
fn batch_code(op:u32,double:bool)->Code {
    let mut w=vec![];
    if double {w.extend([0x4e080c86,0x4e080ca7]);}
    let head=w.len();
    w.extend([0x4cdf2030,0x4cdf2054]); // v16..19 from x1, v20..23 from x2
    let fix=|r:u32|[0x6ee63c00|(r<<5),0x6ea01ce0|r];
    for i in 0..4 {
        let lhs=16+i;
        let rhs=20+i;
        if double {w.extend(fix(lhs)); w.extend(fix(rhs));}
        w.push((op & !0x001f03ff)|(rhs<<16)|(lhs<<5)|lhs);
        if double {w.extend(fix(lhs));}
    }
    w.push(0x4c9f2010); // st1 {v16..v19}, [x0], #64
    Code::finish(w,head,3,&[])
}

struct Array {
    proof:Option<alloc::boxed::Box<core::cell::Cell<Option<Proof>>>>,
    regs: [u8; 3],
    int: Option<Pair>,
    float: Option<Pair>,
}
impl Array {
    fn build(body: &[Insn], idx: u8, bound: u8, ret: u8,hints:[u8;8]) -> Option<Self> {
        let [x, y, op, z] = body else { return None };
        if x.op != GetElem
            || y.op != GetElem
            || z.op != SetElem
            || x.c != idx
            || y.c != idx
            || z.b != idx
            || x.a == y.a
            || op.b != x.a
            || op.c != y.a
            || op.a != z.c
        {
            return None;
        }
        let regs = [z.a, x.b, y.b];
        for r in [idx, bound, ret, z.a, x.b, y.b] {
            if [x.a, y.a, op.a].contains(&r) {
                return None;
            }
        }
        if regs.contains(&idx) || ret == idx {
            return None;
        }
        let kinds=regs.map(|r|hints.get(r as usize).copied().unwrap_or(0));
        let mode=kinds[0]>>2;
        let kinds=if kinds.iter().all(|k| *k>>2==mode){kinds.map(|k|k&3)}else{[0;3]};
        let k=if kinds==[1;3]{1}else if kinds==[2;3]{2}else{0};
        if k!=0{super::log(alloc::format!("specialized {} {:?}",k,regs));}
        let int = if k==1{None}else{Pair::build(op.op, false,k!=0 && mode==3)};
        let float = if k==2{None}else{Pair::build(op.op, true,k!=0 && mode==3)};
        (int.is_some() || float.is_some()).then_some(Self { regs, int, float, proof:(mode>=2 && k!=0).then(Default::default) })
    }
    fn run(
        &self,
        cx: &mut Cx,
        base: usize,
        first: usize,
        last: usize,
        wide: bool,
    ) -> Option<Result<bool, ()>> {
        let validate = ||{
        let view = |r: u8| {
            let id = cx.heap.vm.registers[base + r as usize].as_object()?;
            if cx.heap.object_kind(id) != ObjectKind::TypedArray
                || typed::length(cx.heap, id)? < last
            {
                return None;
            }
            Some(typed::view(cx.heap, id))
        };
        let (d, di) = view(self.regs[0])?;
        let (a, ai) = view(self.regs[1])?;
        let (b, bi) = view(self.regs[2])?;
        if di == ai || di == bi || d.kind != a.kind || a.kind != b.kind {
            return None;
        }
        Some([(d,di),(a,ai),(b,bi)])
        };
        let [(d,di),(a,ai),(b,bi)] = if let Some(slot)=&self.proof {
            let keys=self.regs.map(|r|cx.heap.vm.registers[base+r as usize].bits());
            let epoch=cx.heap.gc.stats.collections;
            if let Some(old)=slot.get().filter(|p|p.epoch==epoch && p.keys==keys && last<=p.limit) {
                // A fixed buffer may still be transferred between calls.
                if old.views.iter().any(|&(_,id)|typed::buffer(cx.heap,id).detached){return None}
                cx.heap.vm.jit.proof[0]+=1;
                old.views
            }else{
                let views=validate()?;
                if views.iter().all(|&(_,id)|typed::buffer(cx.heap,id).max.is_none()){
                    slot.set(Some(Proof{epoch,keys,limit:last,views}));
                }
                cx.heap.vm.jit.proof[1]+=1;
                views
            }
        }else{validate()?};
        let pair = match d.kind {
            ElementKind::Int32 | ElementKind::Uint32 => self.int.as_ref()?,
            ElementKind::Float64 => self.float.as_ref()?,
            _ => return None,
        };
        let stride = d.kind.size();
        let span = |offset: usize| offset + first * stride..offset + last * stride;
        // Separate output backing, no JS re-entry, no shared/atomic or borrowed writes.
        let dst = typed::buffer_mut(cx.heap, di)
            .owned_slice_mut()?
            .get_mut(span(d.byte_offset))?
            .as_mut_ptr();
        let lhs = typed::buffer(cx.heap, ai)
            .owned_slice()?
            .get(span(a.byte_offset))?
            .as_ptr();
        let rhs = typed::buffer(cx.heap, bi)
            .owned_slice()?
            .get(span(b.byte_offset))?
            .as_ptr();
        type F = unsafe extern "C" fn(*mut u8, *const u8, *const u8, usize, u64, u64);
        let mut at = 0;
        let lanes = 16 / stride;
        let mut vectorized = false;
        while at < last - first {
            let left = (last - first - at).min(256);
            let (kernel, width) = if let Some(code)=pair.batch.as_ref().filter(|_|wide && left>=4*lanes) {
                vectorized=true;
                cx.heap.vm.jit.proof[2]+=1;
                (code,4*lanes)
            }else if wide && left >= lanes {
                vectorized = true;
                (&pair.vector, lanes)
            } else {
                (&pair.scalar, 1)
            };
            let offset = at * stride;
            // All loads/stores are covered by the checked spans. Post-increment
            // addresses are discarded before polling, and the tail uses scalar code.
            unsafe {
                let f: F = core::mem::transmute(kernel.0.as_ptr());
                f(
                    dst.add(offset),
                    lhs.add(offset),
                    rhs.add(offset),
                    left / width,
                    Value::int32(0).bits(),
                    0x7ff8000000000000,
                );
            }
            at += left / width * width;
            if at < last - first && unsafe { native_poll() } != 0 {
                return Some(Err(()));
            }
        }
        Some(Ok(vectorized))
    }
}

enum Kind {
    Fp(Float),
    Buffer(Array),
    Sum { get: Insn, acc: u8, code: Code },
}
// A single invariant own data read in an otherwise pure i32 reduction.
// Reject any write to the receiver, loop bound, index or accumulator input.
fn sum(seq: &[Insn], idx: u8, bound: u8, ret: u8) -> Option<Kind> {
    if seq
        .iter()
        .any(|i| i.op == CheckInit && i.a != idx && i.a != ret)
    {
        return None;
    }
    let ops: Vec<_> = seq.iter().filter(|i| i.op != CheckInit).collect();
    let [_, get, add, or, inc] = ops.as_slice() else {
        return None;
    };
    if get.op != GetField
        || get.c == FIELD_NO_SITE
        || add.op != Add
        || add.b != ret
        || add.c != get.a
        || or.op != BitOrI
        || or.imm != 0
        || or.a != ret
        || or.b != add.a
        || inc.op != Inc
        || inc.a != idx
        || inc.b != idx
        || get.a == ret
        || [idx, bound, get.b]
            .iter()
            .any(|r| [get.a, add.a, ret].contains(r))
        || get.b == idx
    {
        return None;
    }
    // add w0,w0,w1; subs x2,x2,1; b.ne; ret
    Some(Kind::Sum {
        get: **get,
        acc: ret,
        code: Code::finish(vec![0x0b010000], 0, 2, &[]),
    })
}
pub(super) struct Plan {
    pub start: usize,
    pub end: usize,
    idx: u8,
    bound: u8,
    kind: Kind,
}
impl Plan {
    pub fn enabled(&self, mask: u8) -> bool {
        match self.kind {
            Kind::Fp(_) => mask & 2 != 0,
            Kind::Buffer(_) => mask & 4 != 0,
            Kind::Sum { .. } => mask & 48 == 48,
        }
    }
    pub fn bytes(&self) -> usize {
        4 * match &self.kind {
            Kind::Fp(p) => p.code.0.len(),
            Kind::Sum { code, .. } => code.0.len(),
            Kind::Buffer(p) => p
                .int
                .iter()
                .chain(p.float.iter())
                .map(|v| v.scalar.0.len()+v.vector.0.len()+v.batch.as_ref().map_or(0,|c|c.0.len()))
                .sum(),
        }
    }
}
pub(super) fn plans(u: &CodeUnit,hints:[u8;8]) -> Vec<Plan> {
    let mut out = vec![];
    if !u.handlers().is_empty() || u.spill_slots != 0 {
        return out;
    }
    for (end, back) in u.code.iter().enumerate() {
        if back.op != JmpBack {
            continue;
        }
        let start = back.imm as usize;
        if start >= end || end - start > 64 {
            continue;
        }
        let Some(ret) = u.code.get(end + 1) else {
            continue;
        };
        let ret = if ret.op == CheckInit
            && u.code
                .get(end + 2)
                .is_some_and(|i| i.op == Return && i.a == ret.a)
        {
            &u.code[end + 2]
        } else {
            ret
        };
        if ret.op != Return {
            continue;
        }
        let seq = &u.code[start..end];
        let Some(test) = seq.iter().find(|i| i.op != CheckInit) else {
            continue;
        };
        let (idx, bound) = (test.a, test.b);
        if test.op != JNlt || test.imm as usize != end + 1 || idx == bound {
            continue;
        }
        if let Some(kind) = sum(seq, idx, bound, ret.a) {
            out.push(Plan {
                start,
                end: end + 1,
                idx,
                bound,
                kind,
            });
            continue;
        }
        if seq.iter().any(|i| i.op == CheckInit && i.a != idx) {
            continue;
        }
        let ops: Vec<_> = seq.iter().copied().filter(|i| i.op != CheckInit).collect();
        let [_, body @ .., inc] = ops.as_slice() else {
            continue;
        };
        if inc.op != Inc || inc.a != idx || inc.b != idx {
            continue;
        }
        let kind = if let Some(p) = Array::build(body, idx, bound, ret.a,hints) {
            Kind::Buffer(p)
        } else if let Some(p) = Float::build(body, idx, bound, ret.a) {
            Kind::Fp(p)
        } else {
            continue;
        };
        out.push(Plan {
            start,
            end: end + 1,
            idx,
            bound,
            kind,
        });
    }
    out
}
pub(super) extern "C" fn execute(st:&mut State,pc:usize,id:u64)->u32{
    let result=execute_inner(st,pc,id);
    if result<2 {st.refresh()}
    result
}
fn execute_inner(st: &mut State, pc: usize, id: u64) -> u32 {
    let p = &st.image.plans[id as usize];
    let cx = &mut *st.cx;
    let mask = cx.heap.vm.jit.mask;
    let base = top_frame(&cx.heap.vm.frames).base as usize;
    let regs = window(&mut cx.heap.vm.registers, base);
    let (Some(i), Some(n)) = (
        regs[p.idx as usize].as_int32(),
        regs[p.bound as usize].as_int32(),
    ) else {
        return 0;
    };
    if i < 0 || i >= n {
        return 0;
    }
    let outcome = match &p.kind {
        Kind::Sum { get, acc, code } => {
            let Some(mut x) = regs[*acc as usize].as_int32() else {
                return 0;
            };
            let Some(obj) = regs[get.b as usize].as_object() else {
                return 0;
            };
            let h = cx.heap.objects.get(obj.index());
            let entry = cx.heap.ics.entries[st.unit.active_ic_base() + get.c as usize];
            if entry.w1 != NONE || entry.w0 == ic::EMPTY_TAG || h.shape.0 != entry.w0 {
                return 0;
            }
            let Some(v) = cx.heap.values.get_at(h.slots_start + entry.w2).as_int32() else {
                return 0;
            };
            type F = unsafe extern "C" fn(i32, i32, usize) -> i32;
            let f: F = unsafe { core::mem::transmute(code.0.as_ptr()) };
            let mut left = (n - i) as usize;
            while left > 0 {
                let chunk = left.min(256);
                x = unsafe { f(x, v, chunk) };
                left -= chunk;
                if left > 0 && unsafe { native_poll() } != 0 {
                    break;
                }
            }
            if left > 0 {
                Err(())
            } else {
                regs[*acc as usize] = Value::int32(x);
                cx.heap.vm.jit.count[4] += 1;
                Ok(1)
            }
        }
        Kind::Fp(f) if mask & 2 != 0 => f.run(regs, (n - i) as usize).map(|ok| {
            if ok {
                cx.heap.vm.jit.count[1] += 1;
                1
            } else {
                0
            }
        }),
        Kind::Buffer(a) if mask & 4 != 0 => {
            let Some(result) = a.run(cx, base, i as usize, n as usize, mask & 8 != 0) else {
                cx.heap.vm.jit.proof[3]+=1;
                return 0;
            };
            result.map(|wide| {
                cx.heap.vm.jit.count[2] += 1;
                if wide {
                    cx.heap.vm.jit.count[3] += 1
                }
                1
            })
        }
        _ => return 0,
    };
    match outcome {
        Ok(status) => status,
        Err(()) => {
            cx.heap.vm.interrupted = true;
            let super::Throw(thrown) = error::poll_interrupts(cx).unwrap_err();
            st.flow = fault(cx, &st.unit, pc, thrown);
            2
        }
    }
}
