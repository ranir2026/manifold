//! The part of cmux for Windows that does not need a window: state, terminals, the API and the pipe.

pub mod agents;
pub mod config;
pub mod core;
pub mod hooks;
pub mod layout;
pub mod meta;
pub mod model;
pub mod pty;
mod rpc;
pub mod server;
pub mod session;
pub mod sessions;
pub mod shell;
pub mod term;

pub use crate::core::{Core, Host, RpcError, RpcResult};
