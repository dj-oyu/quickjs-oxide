//! Scalar replacement with loop joins. A field lives in its original
//! register: mutation is legal only while the old JS binding is unobserved.
use super::{CodeUnit, Format, Insn, Opcode};
use crate::bytecode::flags;
use alloc::{vec, vec::Vec};

#[derive(Clone, Copy, Default, PartialEq)]
struct State {
    may: u64,   // may denote the virtual object
    must: u64,  // always denotes it
    dirty: u64, // backing register may no longer equal its original binding
}
fn bit(r: u8) -> Option<u64> {
    1u64.checked_shl(r as u32)
}
fn edge(states: &mut [Option<State>], todo: &mut u128, to: usize, src: State) -> Option<()> {
    let dst = states.get_mut(to)?;
    let merged = match *dst {
        None => src,
        Some(old) => State {
            may: old.may | src.may,
            must: old.must & src.must,
            dirty: old.dirty | src.dirty,
        },
    };
    if *dst != Some(merged) {
        *dst = Some(merged);
        *todo |= 1u128 << to
    }
    Some(())
}

pub(super) fn rewrite(u: &CodeUnit, level: u8) -> Option<Vec<Insn>> {
    use Opcode::*;
    let code = &u.code[..];
    if code.len() > 96
        || u.register_count > 64
        || !u.handlers().is_empty()
        || !u.direct_eval_sites().is_empty()
        || u.spill_slots != 0
        || u.flags
            & (flags::SCRIPT
                | flags::MODULE
                | flags::EVAL
                | flags::ARGUMENTS
                | flags::GENERATOR
                | flags::ASYNC
                | flags::CLASS_CONSTRUCTOR
                | flags::DERIVED)
            != 0
    {
        return None;
    }
    let start = code.iter().position(|i| i.op == NewObjectLit)?;
    let obj = code[start];
    if !(2..=8).contains(&obj.imm) {
        return None;
    }
    let end = start + obj.imm as usize + 1;
    let finish = code.get(end)?;
    if finish.op != FinishObjectLit || finish.a != obj.a || finish.imm as usize != start {
        return None;
    }
    let fields = &code[start + 1..end];
    let mut sources = 0;
    let mut shared = 0;
    for (j, f) in fields.iter().enumerate() {
        if f.op != InitField
            || f.a != obj.a
            || f.b == obj.a
            || f.c as usize != j
            || fields[..j]
                .iter()
                .any(|p| u.resolve(*p).key() == u.resolve(*f).key())
        {
            return None;
        }
        shared |= sources & bit(f.b)?;
        sources |= bit(f.b)?;
    }
    let slot = |i: Insn| {
        fields
            .iter()
            .find(|f| u.resolve(**f).key() == u.resolve(i).key())
            .map(|f| f.b)
    };
    // A jump may enter the allocation, never the middle of the initializer.
    if code
        .iter()
        .any(|i| i.has_target() && (start + 1..=end).contains(&(i.imm as usize)))
    {
        return None;
    }
    let mut states = vec![None; code.len()];
    let mut todo = 0;
    edge(&mut states, &mut todo, 0, State::default())?;
    let mut out = code.to_vec();
    let nop = Insn::new(Nop, 0, 0, 0, 0);
    let mut read = false;
    while todo != 0 {
        let pc = todo.trailing_zeros() as usize;
        todo &= todo - 1;
        let mut live = states[pc]?;
        let i = code[pc];
        let dst = bit(i.a)?;
        let invalid = live.may | live.dirty;
        let mut kill = 0;
        out[pc] = i;
        match i.op {
            NewObjectLit if pc == start => {
                // No alias or modified backing slot from a previous iteration
                // can survive a new allocation of this literal.
                if live.may & !dst != 0 || live.dirty != 0 {
                    return None;
                }
                live.may = dst;
                live.must = dst;
                out[start..=end].fill(nop);
                edge(&mut states, &mut todo, end + 1, live)?;
                continue;
            }
            Mov => {
                let src = bit(i.b)?;
                if src & live.dirty != 0 || dst & sources != 0 {
                    return None;
                }
                if live.must & src != 0 {
                    live.may |= dst;
                    live.must |= dst;
                    out[pc] = nop;
                } else if live.may & src != 0 {
                    return None;
                } else {
                    kill = dst
                }
            }
            GetField if live.must & bit(i.b)? != 0 => {
                out[pc] = Insn::new(Mov, i.a, slot(i)?, 0, 0);
                kill = dst;
                read = true
            }
            SetField if level >= 2 && live.must & dst != 0 => {
                let r = slot(i)?;
                if r == 0
                    || r as u16 > u.parameter_count
                    || shared & bit(r)? != 0
                    || invalid & bit(i.b)? != 0
                {
                    return None;
                }
                out[pc] = Insn::new(Mov, r, i.b, 0, 0);
                live.dirty |= bit(r)?;
            }
            CheckInit => {
                if live.must & dst != 0 {
                    out[pc] = nop
                } else if invalid & dst != 0 {
                    return None;
                }
            }
            Call | CallMethod if level >= 3 => {
                // Includes function, receiver, arguments, and all registers
                // temporarily used by the callee. Only lower slots survive.
                let clobber = u64::MAX.checked_shl(i.b as u32)?;
                if clobber & (live.may | sources) != 0 {
                    return None;
                }
                kill = dst;
            }
            Return if invalid & dst == 0 => continue,
            Nop => {}
            LoadInt | LoadEmpty | LoadUndefined | LoadTrue | LoadFalse | LoadNull => kill = dst,
            Inc | Dec | Neg | BitNot | AddI | SubI | MulI | BitOrI | BitAndI | BitXorI
                if invalid & bit(i.b)? == 0 =>
            {
                kill = dst
            }
            Add | Sub | Mul | BitAnd | BitOr | BitXor if invalid & (bit(i.b)? | bit(i.c)?) == 0 => {
                kill = dst
            }
            Jmp | JmpBack => {
                edge(&mut states, &mut todo, i.imm as usize, live)?;
                continue;
            }
            JTrue | JFalse | JLt | JLte | JGt | JGte | JNlt | JNlte | JNgt | JNgte | JStrictEq
            | JStrictNeq => {
                if invalid & dst != 0
                    || (i.op.format() == Format::ABJump && invalid & bit(i.b)? != 0)
                {
                    return None;
                }
                edge(&mut states, &mut todo, i.imm as usize, live)?;
            }
            _ => return None,
        }
        if kill & sources != 0 {
            return None;
        }
        live.may &= !kill;
        live.must &= !kill;
        edge(&mut states, &mut todo, pc + 1, live)?;
    }
    // A lexical reset directly before the literal is dead only if the
    // following move creates a proven alias. Never drop a TDZ check on
    // an initializer input. This lets the numeric loop verifier run again.
    if level >= 4 && start > 0 {
        let reset = code[start - 1];
        if reset.op == LoadEmpty
            && let Some(m) = code.get(end + 1)
            && m.op == Mov
            && m.a == reset.a
            && m.b == obj.a
            && out[end + 1].op == Nop
            && sources & bit(reset.a)? == 0
        {
            out[start - 1] = nop;
        }
    }
    read.then_some(out)
}
