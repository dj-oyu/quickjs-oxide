//! Scalar replacement for one fresh literal in a small, acyclic function.
//! Read-only fields borrow stable input registers. The analysis commits
//! only after checking every reachable path, including both arms of jumps.
use super::{CodeUnit, Insn, Opcode};
use crate::bytecode::flags;
use alloc::{vec, vec::Vec};

#[derive(Clone, Copy)]
struct Aliases {
    may: u64,
    must: u64,
}
fn merge(dst: &mut Option<Aliases>, src: Aliases) {
    *dst = Some(match *dst {
        None => src,
        Some(a) => Aliases {
            may: a.may | src.may,
            must: a.must & src.must,
        },
    });
}
pub(super) fn rewrite(u: &CodeUnit, cross: bool) -> Option<Vec<Insn>> {
    use Opcode::*;
    let code = &u.code[..];
    if code.len() > 96
        || u.register_count > 64
        || !u.handlers().is_empty()
        || u.flags
            & (flags::SCRIPT
                | flags::MODULE
                | flags::EVAL
                | flags::ASYNC
                | flags::GENERATOR
                | flags::ARGUMENTS
                | flags::CLASS_CONSTRUCTOR
                | flags::DERIVED)
            != 0
    {
        return None;
    }
    let bit = |r: u8| 1u64.checked_shl(r as u32);
    let start = code.iter().position(|i| !matches!(i.op, LoadEmpty | Nop))?;
    let obj = code[start];
    if obj.op != NewObjectLit || !(2..=8).contains(&obj.imm) {
        return None;
    }
    let end = start + 1 + obj.imm as usize;
    let fields = code.get(start + 1..end)?;
    let finish = code.get(end)?;
    if finish.op != FinishObjectLit || finish.imm as usize != start || finish.a != obj.a {
        return None;
    }
    let mut sources = 0;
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
        sources |= bit(f.b)?;
    }
    let mut out = code.to_vec();
    let nop = Insn::new(Nop, 0, 0, 0, 0);
    out[start..=end].fill(nop);
    let mut states = vec![None; code.len() + 1];
    let init = bit(obj.a)?;
    states[end + 1] = Some(Aliases {
        may: init,
        must: init,
    });
    let mut reads = 0;
    for pc in end + 1..code.len() {
        let Some(mut live) = states[pc] else { continue };
        let i = code[pc];
        let dst = bit(i.a)?;
        let mut alias = false;
        match i.op {
            Mov => {
                let src = bit(i.b)?;
                if live.may & src != 0 {
                    if live.must & src == 0 {
                        return None;
                    }
                    alias = true;
                    out[pc] = nop;
                }
            }
            GetField if live.must & bit(i.b)? != 0 => {
                let field = fields
                    .iter()
                    .find(|f| u.resolve(**f).key() == u.resolve(i).key())?;
                out[pc] = Insn::new(Mov, i.a, field.b, 0, 0);
                reads += 1;
            }
            CheckInit => {
                if live.must & dst != 0 {
                    out[pc] = nop
                } else if live.may & dst != 0 {
                    return None;
                }
                merge(&mut states[pc + 1], live);
                continue;
            }
            Jmp | JTrue | JFalse if cross => {
                let to = i.imm as usize;
                if to <= pc || to >= code.len() || (i.op != Jmp && live.may & dst != 0) {
                    return None;
                }
                merge(&mut states[to], live);
                if i.op != Jmp {
                    merge(&mut states[pc + 1], live)
                }
                continue;
            }
            Return if live.may & dst == 0 => continue,
            LoadInt | LoadUndefined | LoadNull | LoadTrue | LoadFalse => {}
            Add | Sub | Mul | BitOr | BitAnd | BitXor
                if live.may & (bit(i.b)? | bit(i.c)?) == 0 => {}
            AddI | BitOrI if live.may & bit(i.b)? == 0 => {}
            _ => return None,
        }
        if sources & dst != 0 {
            return None;
        }
        live.may &= !dst;
        live.must &= !dst;
        if alias {
            live.may |= dst;
            live.must |= dst
        }
        merge(&mut states[pc + 1], live);
    }
    (reads != 0 && states[code.len()].is_none()).then_some(out)
}
