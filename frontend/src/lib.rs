#![no_std]
#![allow(dead_code, unused_imports, unexpected_cfgs)]
#[macro_use] extern crate alloc;
pub mod engine;
pub mod source;

#[cfg(not(feature = "thread-stack"))]
mod stack {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static FLOOR: AtomicUsize = AtomicUsize::new(0);
    pub fn set_floor(n: usize) { FLOOR.store(n, Ordering::Relaxed) }
    pub fn floor() -> usize { FLOOR.load(Ordering::Relaxed) }
}

#[cfg(feature = "thread-stack")]
mod stack {
    unsafe extern "C" {
        fn oxide_stack_floor() -> *mut usize;
    }
    pub fn set_floor(n: usize) { unsafe { *oxide_stack_floor() = n } }
    pub fn floor() -> usize { unsafe { *oxide_stack_floor() } }
}

pub use stack::set_floor;
use stack::floor;
