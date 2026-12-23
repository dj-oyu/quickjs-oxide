//! Generations for JIT assumptions. These are invalidation signals, not
//! synchronization: the owning VM runs guards and loads without a safepoint.
use core::sync::atomic::{AtomicU64, Ordering};

// Native field plans cache numeric bases, not lengths or Rust references.
// Compare before and after each individual resize (A -> B -> A must revoke
// twice). The allocator cannot re-enter JS. GC revokes separately before
// recycling IDs, even if both arrays stay in place.
pub(crate) static FIELD_EPOCH: AtomicU64 = AtomicU64::new(1);
// A typed loop borrows owned backing bytes, never the arena record itself.
pub(crate) static BUFFER_EPOCH: AtomicU64 = AtomicU64::new(1);
// A method guard compares a function ID, not a raw pointer.
pub(crate) static ID_EPOCH: AtomicU64 = AtomicU64::new(1);

#[inline]
pub(crate) fn invalidate_fields() {
    FIELD_EPOCH.fetch_add(1, Ordering::Relaxed);
}

#[inline]
pub(crate) fn invalidate_buffers() {
    BUFFER_EPOCH.fetch_add(1, Ordering::Relaxed);
}

// Revoke before sweep can free storage or recycle object or shape IDs.
pub(crate) fn before_collection() {
    invalidate_fields();
    invalidate_buffers();
    ID_EPOCH.fetch_add(1, Ordering::Relaxed);
}
