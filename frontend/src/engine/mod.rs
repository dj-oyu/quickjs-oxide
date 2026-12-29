//! The front end, the Register HIR compiler/backend and the embedding API over `quickjs-oxide-core`.
pub mod api;
pub(crate) mod compiler;
pub(crate) mod value;

use alloc::{vec::Vec,string::{String,ToString},boxed::Box,borrow::ToOwned};
