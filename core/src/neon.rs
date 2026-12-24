//! Contiguous, non-shared data only. No live pointers across JS calls.
use crate::heap::buffer::ElementKind;
use crate::value::{ObjectId, Value};
use crate::vm::{Cx, typed};
use core::arch::aarch64::*;
use core::arch::asm;

// The bare-metal target splits unaligned intrinsics into byte accesses.
// CardputerOS enables unaligned access to normal RAM (SCTLR_EL1.A = 0).
// Callers supply a full 16-byte block, never device or shared memory.
#[inline(always)]
unsafe fn load(p: *const u8) -> uint8x16_t {
    let v;
    unsafe {
        asm!("ldr {v:q}, [{p}]",v=out(vreg) v,p=in(reg) p,options(nostack,readonly,preserves_flags))
    }
    v
}

// AArch64 little endian. Read the same encoded bytes the generic store uses.
#[inline(never)]
pub(crate) fn fill(dst: &mut [u8], pattern: &[u8]) {
    let mut block = [0u8; 16];
    for lane in block.chunks_exact_mut(pattern.len()) {
        lane.copy_from_slice(pattern)
    }
    let mut chunks = dst.chunks_exact_mut(16);
    // SAFETY: local array and each complete destination chunk contain 16 bytes.
    unsafe {
        let v = load(block.as_ptr());
        for chunk in &mut chunks {
            asm!("str {v:q}, [{p}]",v=in(vreg) v,p=in(reg) chunk.as_mut_ptr(),options(nostack,preserves_flags))
        }
    }
    let rest = chunks.into_remainder();
    rest.copy_from_slice(&block[..rest.len()]);
}

// None means that the caller must use the full JS semantics. Conversion of
// fromIndex may have detached/resized the view, so revalidate before borrowing.
pub(crate) fn search(
    cx: &Cx,
    object: ObjectId,
    length: usize,
    target: Value,
    start: f64,
    mode: u8,
) -> Option<Value> {
    let (view, id) = typed::view(cx.heap, object);
    if typed::length(cx.heap, object)? != length || start < 0.0 || start >= length as f64 {
        return None;
    }
    let x = target.as_f64()?;
    let byte = match view.kind {
        ElementKind::Uint8 | ElementKind::Uint8Clamped if (x as u8) as f64 == x => x as u8,
        ElementKind::Int8 if (x as i8) as f64 == x => x as i8 as u8,
        _ => return None,
    };
    let bytes = typed::buffer(cx.heap, id)
        .owned_slice()?
        .get(view.byte_offset..)?
        .get(..length)?;
    let start = start as usize;
    let pos = if mode == 2 {
        find_byte(&bytes[..=start], byte, true)
    } else {
        find_byte(&bytes[start..], byte, false).map(|i| i + start)
    };
    Some(if mode == 0 {
        Value::bool(pos.is_some())
    } else {
        pos.map_or(Value::int32(-1), |i| Value::number(i as f64))
    })
}

#[inline(never)]
fn find_byte(data: &[u8], needle: u8, reverse: bool) -> Option<usize> {
    let mut lo = 0;
    let mut hi = data.len();
    while hi - lo >= 16 {
        let p = if reverse {
            hi -= 16;
            hi
        } else {
            let p = lo;
            lo += 16;
            p
        };
        let chunk = &data[p..p + 16];
        // SAFETY: all 16 bytes are inside the current view.
        if unsafe { vmaxvq_u8(vceqq_u8(load(chunk.as_ptr()), vdupq_n_u8(needle))) != 0 } {
            let i = if reverse {
                chunk.iter().rposition(|&x| x == needle)
            } else {
                chunk.iter().position(|&x| x == needle)
            };
            return i.map(|i| p + i);
        }
    }
    let tail = &data[lo..hi];
    let i = if reverse {
        tail.iter().rposition(|&x| x == needle)
    } else {
        tail.iter().position(|&x| x == needle)
    };
    i.map(|i| lo + i)
}

// Test the first and last UTF-16 units of eight candidate positions at once.
// Only a complete slice equality can establish a match.
#[inline(never)]
pub(crate) fn text(
    h: &[u16],
    n: &[u16],
    mut lo: usize,
    mut hi: usize,
    reverse: bool,
) -> Option<usize> {
    let d = n.len() - 1;
    let matches = |i: usize| h[i] == n[0] && (d == 0 || h[i..i + n.len()] == *n);
    while hi.saturating_sub(lo) >= 8 {
        let p = if reverse {
            hi -= 8;
            hi
        } else {
            let p = lo;
            lo += 8;
            p
        };
        let first = &h[p..p + 8];
        let last = &h[p + d..p + d + 8];
        // SAFETY: both input slices are eight units long, even at the final candidate.
        let possible = unsafe {
            let a = vceqq_u16(
                vreinterpretq_u16_u8(load(first.as_ptr().cast())),
                vdupq_n_u16(n[0]),
            );
            let b = if d == 0 {
                a
            } else {
                vceqq_u16(
                    vreinterpretq_u16_u8(load(last.as_ptr().cast())),
                    vdupq_n_u16(n[d]),
                )
            };
            vmaxvq_u16(vandq_u16(a, b)) != 0
        };
        if possible {
            let mut candidates = p..p + 8;
            let at = if reverse {
                candidates.rfind(|&i| matches(i))
            } else {
                candidates.find(|&i| matches(i))
            };
            if at.is_some() {
                return at;
            }
        }
    }
    if reverse {
        (lo..hi).rfind(|&i| matches(i))
    } else {
        (lo..hi).find(|&i| matches(i))
    }
}

/// Reuse the Node JSON scanner. Latin-1 accepts bytes above 0x7f.
pub(crate) fn json_latin1(bytes: &[u8]) -> usize {
    unsafe extern "C" {
        fn cz_json_run(p: *const u8, n: usize, ascii: bool) -> usize;
    }
    // SAFETY: the synchronous scanner reads at most bytes.len() bytes,
    // does not allocate or call the VM, and retains no pointer.
    unsafe { cz_json_run(bytes.as_ptr(), bytes.len(), false) }
}

// Leave quotes, backslashes, controls and all surrogate handling to quote().
#[inline(never)]
pub(crate) fn plain_json(s: &[u16]) -> usize {
    let mut count = 0;
    for block in s.chunks_exact(8) {
        // SAFETY: one full 128-bit UTF-16 block.
        let special = unsafe {
            let v = vreinterpretq_u16_u8(load(block.as_ptr().cast()));
            let symbols = vorrq_u16(vceqq_u16(v, vdupq_n_u16(34)), vceqq_u16(v, vdupq_n_u16(92)));
            let surrogate = vceqq_u16(vandq_u16(v, vdupq_n_u16(0xf800)), vdupq_n_u16(0xd800));
            vmaxvq_u16(vorrq_u16(
                symbols,
                vorrq_u16(surrogate, vcltq_u16(v, vdupq_n_u16(32))),
            )) != 0
        };
        if special {
            break;
        }
        count += 8;
    }
    count
}
