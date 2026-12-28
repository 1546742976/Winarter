#[cfg(windows)]
pub mod app_proxy;
pub mod broker;
#[cfg(windows)]
mod direct;
pub mod discovery;
#[cfg(windows)]
pub mod edge_sync;
pub mod engine;
pub mod games;
#[cfg(windows)]
mod gateway;
pub mod guard;
pub mod http;
pub mod mcp;
pub mod mcp_install;
pub mod platform;
mod region;
pub mod rules;
#[cfg(any(target_os = "macos", test))]
mod safari;
#[cfg(windows)]
mod sockets;
pub mod storage;
pub mod verge;
