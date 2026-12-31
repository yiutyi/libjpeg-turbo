//! TurboView 库目标：把 SIMD 解码服务暴露给主程序和基准测试工具。
//!
//! 跨平台模块（archive / dirtree / scheduler / task / logging）可在任意主机上
//! 运行 `cargo test --lib`；Windows 专用模块仅在 Windows 目标下编译。

pub mod animation;
pub mod archive;
pub mod dirtree;
pub mod limits;
pub mod logging;
pub mod metadata;
pub mod natural;
pub mod scheduler;
pub mod task;
pub mod viewport;

#[cfg(target_os = "windows")]
pub mod scanner;
#[cfg(target_os = "windows")]
pub mod turbo;
#[cfg(target_os = "windows")]
pub mod win32;

#[cfg(all(target_os = "windows", feature = "webp-native"))]
pub mod webp_native;
