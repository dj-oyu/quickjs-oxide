use super::*;
use crate::bytecode::flags;

// Distinct callable shells are required for reflection and ===. Defer each
// arrow's private capture vector until its first call. The shared recipe
// roots the lexical receiver cell and the enclosing scope via normal GC edges.
const RECIPE: u8 = 1 << 7; // Scope only, never an array or a Function
pub(super) fn group(u: &CodeUnit, pc: usize) -> Option<usize> {
    use Opcode::*;
    let [a, b] = u.code.get(..2)? else {
        return None;
    };
    if a.op != NewCell
        || b.op != StoreCell
        || b.a != a.a
        || b.b != 0
        || pc < 2
        || u.code[pc - 1].op == DefineField && u.code[pc - 2].op == MakeClosure
    {
        return None;
    }
    let mut end = pc;
    for pair in u.code[pc..].chunks_exact(2) {
        if pair[0].op != MakeClosure
            || pair[1].op != DefineField
            || pair[1].a != 0
            || pair[1].b != pair[0].a
            || pair[0].a == a.a
        {
            break;
        }
        end += 2;
    }
    (end >= pc + 6).then_some(end)
}
// Only a contiguous MakeClosure/DefineField run can enter this helper.
// A cached transition proves that each key is absent and the new slot
// is a default data property. No prototype mutation or user code here.
fn reserve_fields(st: &mut State, pc: usize, end: usize) -> Option<(ObjectId,u32)> {
    let h = &mut *st.cx.heap;
    let base = top_frame(&h.vm.frames).base as usize;
    let target = h.vm.registers[base].as_object()?;
    reserve_pairs(h, target, &st.unit, &st.unit.code[pc..end])
}

fn reserve_pairs(h: &mut Heap, target: ObjectId, unit: &CodeUnit, pairs: &[Insn]) -> Option<(ObjectId,u32)> {
    use crate::heap::object::flags as obj;
    use crate::heap::atom::KeyKind;
    let header = *h.header(target);
    let count = (pairs.len()/2) as u32;
    if header.kind!=ObjectKind::Ordinary || !header.has(obj::EXTENSIBLE)
        || header.flags & (obj::DICTIONARY|obj::USED_AS_PROTOTYPE)!=0 {return None}
    let mut shape=header.shape;
    let first=h.shape(shape).width;
    if first+count>header.slots().len {return None}
    for pair in pairs.chunks_exact(2) {
        if pair[0].a==0 {return None}
        let key=unit.resolve(pair[1]).key();
        if matches!(key.kind(),KeyKind::Index(_)){return None}
        shape=h.shape(shape).transitions.find(key,PropertyFlags::DEFAULT)?;
    }
    // The receiver roots this shape and all its parents across allocations.
    // Free slots may contain stale values. Clear before exposing them to GC.
    for j in 0..count {h.set_slot(target,first+j,Value::UNDEFINED)}
    h.objects.get_mut(target.index()).shape=shape;
    Some((target,first))
}

// Inline only an entire straight-line initializer with immediate values.
// Validate the complete body and shape chain before changing the receiver.
// No allocation, calls or safepoints between publishing the shape and stores.
pub(crate) fn inline_fields(cx: &mut Cx, u: &CodeUnit, receiver: Value) -> bool {
    use Opcode::*;
    if cx.heap.vm.jit.mode != 15 || u.has(flags::BRAND | flags::ASYNC | flags::GENERATOR)
        || !u.handlers().is_empty() || u.spill_slots != 0
        || cx.heap.vm.poll <= 1 || cx.heap.vm.frameless_native
        || cx.heap.vm.top as usize + u.register_count as usize + SPAN > cx.heap.vm.registers.len()
    {
        return false;
    }
    let Some(target) = receiver.as_object() else { return false };
    let pairs = match &u.code[..] {
        [pairs @ .., ret] if ret.op == ReturnUndefined => pairs,
        [pairs @ .., load, ret] if load.op == LoadUndefined && ret.op == Return && ret.a == load.a => pairs,
        _ => return false,
    };
    if pairs.is_empty() || pairs.len() % 2 != 0 {
        return false;
    }
    for pair in pairs.chunks_exact(2) {
        let (load, set) = (pair[0], pair[1]);
        if !matches!(load.op, LoadUndefined | LoadNull | LoadTrue | LoadFalse | LoadInt)
            || load.a == 0 || set.op != DefineField || set.a != 0 || set.b != load.a
        {
            return false;
        }
    }
    if !cx.heap.vm.enter_native() {
        return false;
    }
    cx.heap.vm.leave_native();
    let Some((_, first)) = reserve_pairs(cx.heap, target, u, pairs) else { return false };
    cx.heap.vm.poll -= 1;
    for (j, pair) in pairs.chunks_exact(2).enumerate() {
        let value = match pair[0].op {
            LoadNull => Value::NULL,
            LoadTrue => Value::TRUE,
            LoadFalse => Value::FALSE,
            LoadInt => Value::int32(pair[0].int()),
            _ => Value::UNDEFINED,
        };
        cx.heap.set_slot(target, first + j as u32, value);
    }
    true
}

fn make(st:&mut State,pc:usize,end:usize)->Result<u32,(usize,Throw)>{
    let slots=reserve_fields(st,pc,end);
    let result=populate(st,pc,end,slots);
    // Preserve precisely the already-defined prefix on allocation failure.
    if let (Some((o,_)), Err((at,_)))=(slots,&result){
        let h=&mut *st.cx.heap;
        let mut shape=h.shape_of(o);
        for _ in (*at..end).step_by(2){shape=h.shape(shape).parent.expect("reserved field")}
        h.objects.get_mut(o.index()).shape=shape;
    }
    result
}

fn populate(st: &mut State, pc: usize, end: usize, slots: Option<(ObjectId,u32)>) -> Result<u32, (usize, Throw)> {
    let frame = top_frame(&st.cx.heap.vm.frames);
    let reg = st.unit.code[0].a;
    let base = frame.base as usize;
    let mut recipe = None;
    for k in (pc..end).step_by(2) {
        let i = st.unit.code[k];
        let cx = &mut *st.cx;
        let child = cx.unit(st.unit.children[i.imm as usize]);
        let eligible = !child.has(flags::CONSTRUCTOR | flags::GENERATOR | flags::ASYNC)
            && !child.captures.is_empty()
            && child.captures.iter().all(|c| match *c {
                Capture::Register(r) => r as usize == reg as usize,
                Capture::Outer(_) | Capture::None => true,
                _ => false,
            });
        if eligible {
            let scope = if let Some(s) = recipe {
                s
            } else {
                let parent = cx.heap.function_scope(frame.function);
                let s = cx
                    .heap
                    .alloc_scope(parent, 1)
                    .map_err(|e| (k, error::heap_error(cx, e)))?;
                let v = cx.heap.vm.registers[base + reg as usize];
                cx.heap.scope_set(s, 0, 0, v);
                cx.heap.set_object_flag(s.object(), RECIPE);
                cx.heap.roots().push(Value::object(s.object()));
                recipe = Some(s);
                s
            };
            let bytecode = cx.heap.bytecode_child(frame.bytecode, i.imm);
            let mark = cx.heap.roots().mark();
            let res = closure_function(cx, bytecode, &child, Some(scope));
            cx.heap.roots().truncate(mark);
            cx.heap.vm.registers[base + i.a as usize] = Value::object(res.map_err(|e| (k, e))?);
        } else {
            let v=make_closure(cx,&frame,&st.unit,i.imm).map_err(|e|(k,e))?;
            cx.heap.vm.registers[base+i.a as usize]=v;
        }
        if let Some((o,first))=slots{
            let h=&mut *st.cx.heap;
            let v=h.vm.registers[base+i.a as usize];
            h.set_slot(o,first+((k-pc)/2) as u32,v);
            continue;
        }
        let d = st.unit.resolve(st.unit.code[k + 1]);
        let h = &st.cx.heap;
        let o = h.vm.registers[base].as_object().expect("field receiver");
        let value = h.vm.registers[base + d.b as usize];
        property::define(st.cx, o, d.key(), value).map_err(|e| (k + 1, e))?;
    }
    Ok(1)
}
pub(super) extern "C" fn lazy(st: &mut State, pc: usize, end: u64) -> u32 {
    let mark = st.cx.heap.roots().mark();
    let result = make(st, pc, end as usize);
    st.cx.heap.roots().truncate(mark);
    match result {
        Ok(rc) => {
            if rc == 1 {
                st.refresh()
            }
            rc
        }
        Err((k, Throw(t))) => {
            st.flow = fault(st.cx, &st.unit, k, t);
            2
        }
    }
}
pub(in crate::vm::interp) fn hydrate(cx: &mut Cx, u: &CodeUnit, f: ObjectId) -> Result<(), Throw> {
    let Some(recipe) = cx.heap.function_scope(f) else {
        return Ok(());
    };
    if !cx.heap.header(recipe.object()).has(RECIPE) {
        return Ok(());
    }
    let actual = cx
        .heap
        .alloc_scope(None, u.captures.len() as u32)
        .map_err(|e| error::heap_error(cx, e))?;
    for (j, c) in u.captures.iter().enumerate() {
        let v = match *c {
            Capture::Register(_) => cx.heap.scope_get(recipe, 0, 0),
            Capture::Outer(r) => cx.heap.scope_get(recipe, 1, r as u32),
            Capture::None => Value::UNDEFINED,
            _ => unreachable!(),
        };
        cx.heap.scope_set(actual, 0, j as u32, v);
    }
    cx.heap.set_function_scope(f, actual);
    Ok(())
}
