//! Shared compiler data, grouped by stage-independent responsibility.

pub(super) mod bindings;
pub(super) mod scope;

use alloc::{vec::Vec,string::{String,ToString},boxed::Box,borrow::ToOwned};
