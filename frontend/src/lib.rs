#![no_std]
#![allow(dead_code, unused_imports, unexpected_cfgs)]
#[macro_use] extern crate alloc;
pub mod engine;
pub mod source;

static FLOOR: core::sync::atomic::AtomicUsize=core::sync::atomic::AtomicUsize::new(0);
pub fn set_floor(n:usize){FLOOR.store(n,core::sync::atomic::Ordering::Relaxed)}
fn floor()->usize{FLOOR.load(core::sync::atomic::Ordering::Relaxed)}
