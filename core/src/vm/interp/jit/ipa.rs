//! Interprocedural scalar replacement for a fresh, sole call argument.
//! A successful summary proves no retention, writes, or identity observation.
//! Never invoke user code or change VM registers before all guards succeed.
use super::*;
use crate::bytecode::flags;

#[derive(Clone, Copy)]
enum Effect {
    Read(u32),
    SumI32(u32, u32),
}
pub(super) struct Summary {
    id: CodeUnitId,
    weak: Option<Weak<CodeUnit>>,
    via: Option<(usize, Rc<Summary>)>,
    result: Effect,
    depth: u8,
}
const LIMIT: u8 = 12;
const SLOTS: usize = 64;

fn target(cx: &Cx, v: Value) -> Option<CodeUnitId> {
    let obj = v.as_object()?;
    let h = &cx.heap;
    if h.object_kind(obj) != crate::ObjectKind::Function {
        return None;
    }
    Some(h.bytecode_unit(h.function_bytecode(obj)?))
}

// Share the interpreter's global generation check. Never probe a getter.
fn follow(cx: &Cx, site: usize) -> Option<CodeUnitId> {
    let h = &cx.heap;
    let e = h.ics.entries.get(site)?;
    if e.w0 != h.global_generation {
        return None;
    }
    let start = h.objects.get(e.w3).slots_start;
    target(cx, h.values.get_at(start + e.w1))
}

impl Summary {
    fn valid(&self, cx: &Cx, mut id: CodeUnitId) -> bool {
        let mut s = self;
        loop {
            if id.index() != s.id.index() {
                return false;
            }
            if let Some(w) = &s.weak {
                if !id.is_dynamic()
                    || !cx
                        .heap
                        .code
                        .lookup(id)
                        .is_some_and(|u| core::ptr::eq(w.as_ptr(), u))
                {
                    return false;
                }
            } else if id.is_dynamic() {
                return false;
            }
            let Some((site, next)) = &s.via else {
                return true;
            };
            let Some(child) = follow(cx, *site) else {
                return false;
            };
            id = child;
            s = next;
        }
    }
}

// A bounded per-VM cache. A collision only evicts an analysis result.
// Resolve the entire path iteratively, then propagate the leaf effect back.
fn analyze(cx: &mut Cx, mut id: CodeUnitId, max: u8) -> Option<Rc<Summary>> {
    use Opcode::*;
    let mut path = Vec::new();
    let mut result = loop {
        let idx = id.index() as usize % SLOTS;
        if let Some(Some(s)) = cx.heap.vm.jit.summaries.get(idx)
            && s.depth as usize + path.len() <= max as usize
            && s.valid(cx, id)
        {
            break s.clone();
        }
        if path.len() >= max as usize
            || path
                .iter()
                .any(|(p, _, _): &(CodeUnitId, _, _)| p.index() == id.index())
        {
            return None;
        }
        let unit = cx.unit(id);
        let u = &*unit;
        if u.parameter_count != 1
            || !u.handlers().is_empty()
            || u.spill_slots != 0
            || !u.direct_eval_sites().is_empty()
            || u.flags & !(flags::STRICT | flags::CONSTRUCTOR | flags::ARROW | flags::PROTOTYPE)
                != 0
        {
            return None;
        }
        let weak = match &unit {
            UnitRef::Dynamic(rc) => Some(Rc::downgrade(rc)),
            UnitRef::Static(_) => None,
        };
        let get = |i: &Insn| i.op == GetField && i.b == 1 && i.a > 1;
        let effect = match &u.code[..] {
            [a, r] if get(a) && r.op == Return && r.a == a.a => Effect::Read(u.resolve(*a).imm),
            [a, b, c, d, r]
                if get(a)
                    && get(b)
                    && a.a != b.a
                    && c.op == Add
                    && c.b == a.a
                    && c.c == b.a
                    && d.op == BitOrI
                    && d.b == c.a
                    && d.int() == 0
                    && r.op == Return
                    && r.a == d.a =>
            {
                Effect::SumI32(u.resolve(*a).imm, u.resolve(*b).imm)
            }
            [g, m, c, r]
                if path.len() + 1 < max as usize
                    && g.op == GetGlobal
                    && g.a > 1
                    && g.site() != Some(GLOBAL_NO_SITE)
                    && m.op == Mov
                    && m.b == 1
                    && g.a.checked_add(1) == Some(m.a)
                    && c.op == Call
                    && c.b == g.a
                    && c.c == 1
                    && r.op == Return
                    && r.a == c.a =>
            {
                let site = u.ic_base()? as usize + global_site(*g);
                path.push((id, weak, site));
                id = follow(cx, site)?;
                continue;
            }
            _ => return None,
        };
        let s = Rc::new(Summary {
            id,
            weak,
            via: None,
            result: effect,
            depth: 1,
        });
        let table = &mut cx.heap.vm.jit.summaries;
        if table.is_empty() {
            table.resize(SLOTS, None)
        }
        table[idx] = Some(s.clone());
        break s;
    };
    for (id, weak, site) in path.into_iter().rev() {
        result = Rc::new(Summary {
            id,
            weak,
            result: result.result,
            depth: result.depth + 1,
            via: Some((site, result)),
        });
        cx.heap.vm.jit.summaries[id.index() as usize % SLOTS] = Some(result.clone());
    }
    Some(result)
}

pub(super) fn span(u: &CodeUnit, pc: usize) -> Option<usize> {
    use Opcode::*;
    let obj = u.code[pc];
    if !(2..=8).contains(&obj.imm) || obj.a == 0 || !u.handlers().is_empty() {
        return None;
    }
    let mut n = 0;
    for (j, i) in u.code[pc + 1..].iter().take(17).enumerate() {
        match i.op {
            CheckInit if i.a != obj.a => {}
            InitField if i.a == obj.a && i.b != obj.a && i.c as u32 == n => {
                if u.code[pc + 1..pc + j + 1]
                    .iter()
                    .any(|k| k.op == InitField && u.resolve(*k).key() == u.resolve(*i).key())
                {
                    return None;
                }
                n += 1
            }
            FinishObjectLit if n == obj.imm && i.a == obj.a && i.imm as usize == pc => {
                let end = pc + j + 2;
                let c = u.code.get(end)?;
                // The literal occupies the first argument temporary. The
                // ordinary Call kills that window on return.
                return (c.op == Call
                    && c.c == 1
                    && c.b + 1 == obj.a
                    && c.a == c.b
                    && !u
                        .code
                        .iter()
                        .any(|k| k.has_target() && (pc + 1..=end).contains(&(k.imm as usize))))
                .then_some(end);
            }
            _ => return None,
        }
    }
    None
}
fn evaluate(st: &mut State, pc: usize, end: usize, max: u8) -> Option<(Value, u8)> {
    let cx = &mut *st.cx;
    let u = &*st.unit;
    let base = top_frame(&cx.heap.vm.frames).base as usize;
    let id = target(cx, cx.heap.vm.registers[base + u.code[end].b as usize])?;
    let s = analyze(cx, id, max)?;
    let fields = &u.code[pc + 1..end - 1];
    let reg = |r: u8| cx.heap.vm.registers[base + r as usize];
    if fields
        .iter()
        .any(|i| i.op == Opcode::CheckInit && reg(i.a).is_empty())
    {
        return None;
    }
    let read = |key| {
        fields
            .iter()
            .find(|i| i.op == Opcode::InitField && u.resolve(**i).imm == key)
            .map(|i| reg(i.b))
            .filter(|v| !v.is_empty())
    };
    let value = match s.result {
        Effect::Read(k) => read(k)?,
        Effect::SumI32(a, b) => {
            Value::int32(read(a)?.as_int32()?.wrapping_add(read(b)?.as_int32()?))
        }
    };
    Some((value, s.depth))
}
pub(super) extern "C" fn run<const MAX: u8>(st: &mut State, pc: usize, end: u64) -> u32 {
    let end = end as usize;
    let Some((value, depth)) = evaluate(st, pc, end, MAX.min(LIMIT)) else {
        return 0;
    };
    let h = &mut *st.cx.heap;
    let base = top_frame(&h.vm.frames).base as usize;
    h.vm.registers[base + st.unit.code[end].a as usize] = value;
    st.refresh();
    1
}
