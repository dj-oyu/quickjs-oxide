//! A real object is required at the escaping call. On a cached literal
//! shape, batch only its non-throwing stores. Ordinary code handles misses.
use super::{Insn, Opcode, State, cell, top_frame};

pub(super) fn span(code: &[Insn]) -> Option<(usize, u32)> {
    let obj = code.first()?.a;
    let mut fields = 0u32;
    let mut end = 0;
    for (n, i) in code.iter().take(16).enumerate() {
        match i.op {
            Opcode::InitField if i.a == obj && i.c as u32 == fields => {
                fields += 1;
                end = n + 1;
            }
            Opcode::LoadCell if i.a != obj => {}
            _ => break,
        }
    }
    (fields >= 3).then_some((end, fields))
}

pub(super) extern "C" fn run(st: &mut State, pc: usize, info: u64) -> u32 {
    let len = info as u32 as usize;
    let code = &st.unit.code[pc..pc + len];
    let h = &mut *st.cx.heap;
    let base = top_frame(&h.vm.frames).base as usize;
    let Some(obj) = h.vm.registers[base + code[0].a as usize].as_object() else {
        return 0;
    };
    if h.shape(h.shape_of(obj)).width < (info >> 32) as u32 {
        return 0;
    }
    // The same slot guard as InitField, checked once. No JS call,
    // allocation or shape transition between this guard and the stores.
    for i in code {
        let v = h.vm.registers[base + i.b as usize];
        if i.op == Opcode::LoadCell {
            let slots = h.objects.get(cell(v).index()).slots();
            h.vm.registers[base + i.a as usize] = h.values.get(slots, 0);
        } else {
            h.set_slot(obj, i.c as u32, v);
        }
    }
    st.refresh();
    1
}
