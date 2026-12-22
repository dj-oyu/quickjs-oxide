//! Backward live sets over the verified integer CFG. Bits name virtual slots.
use super::*;
pub(super) fn allocate(code: &mut [Insn], count: usize, outputs: u16) -> Option<(u16, Vec<u8>)> {
    let n = code.len();
    let mut live = vec![0u16; n + 1];
    live[n] = outputs;
    let mut interference = [0u16; 16];
    loop {
        let mut changed = false;
        for (pc, i) in code.iter().enumerate().rev() {
            let mut after = if matches!(i.op, Jmp | JmpBack) {
                0
            } else {
                live[pc + 1]
            };
            if is_jump(i.op) {
                after |= live[i.imm as usize]
            }
            let bit = |r: u8| 1u16 << r;
            let mut before = after;
            match i.op {
                Nop | Jmp | JmpBack => (),
                CheckInit | JTrue | JFalse => before |= bit(i.a),
                op if cond(op).is_some() => {
                    before |= bit(i.a);
                    if op.format() == Format::ABJump {
                        before |= bit(i.b)
                    }
                }
                _ => {
                    // A definition clobbers its destination even if the value is dead.
                    interference[i.a as usize] |= after & !bit(i.a);
                    before &= !bit(i.a);
                    if i.op != LoadInt {
                        before |= bit(i.b)
                    }
                    if i.op.format() == Format::ABC {
                        before |= bit(i.c)
                    }
                }
            }
            if live[pc] != before {
                live[pc] = before;
                changed = true
            }
        }
        if !changed {
            break;
        }
    }
    for i in 0..count {
        for &set in &live {
            if set & (1 << i) != 0 {
                interference[i] |= set & !(1 << i)
            }
        }
        for j in 0..count {
            if interference[j] & (1 << i) != 0 {
                interference[i] |= 1 << j
            }
        }
    }
    let mut order: Vec<_> = (0..count).collect();
    order.sort_unstable_by_key(|&i| core::cmp::Reverse(interference[i].count_ones()));
    let mut color = vec![u8::MAX; count];
    for i in order {
        color[i] = (0u8..8)
            .find(|&c| !(0..count).any(|j| interference[i] & (1 << j) != 0 && color[j] == c))?;
    }
    for i in code {
        match i.op.format() {
            Format::None | Format::Jump => continue,
            Format::ABC => {
                i.b = color[i.b as usize];
                i.c = color[i.c as usize]
            }
            Format::AB | Format::ABInt | Format::ABJump => i.b = color[i.b as usize],
            _ => (),
        }
        i.a = color[i.a as usize];
    }
    Some((live[0], color))
}
