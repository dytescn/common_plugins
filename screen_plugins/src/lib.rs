//! screen_plugins：在 AI 对话与插件调用中操作 `screen` 数字大屏。
//!
//! - `ffi`：cyctron / chatllm 能力库导出函数（`post_screen_*`、`post_chat`）；
//! - `utils`：JSON 协议、screen 工作目录/进程/日志操作与对话意图解析。

pub mod ffi;
pub mod utils;

pub use ffi::*;
