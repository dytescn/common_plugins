//! screen 操作 FFI 入口：`post_screen_*` 与对话入口 `post_chat`。

use std::ffi::c_char;

use serde_json::Value;

use crate::utils::chat;
use crate::utils::cjson::{parse_json_input, write_error, write_success};
use crate::utils::optimize;
use crate::utils::project;
use crate::utils::screen as ops;

fn finish(json_out: *mut c_char, result: Result<Value, (i32, String)>) -> i32 {
    match result {
        Ok(data) => write_success(json_out, data),
        Err((code, message)) => write_error(json_out, code, &message),
    }
}

fn parse_in(json_in: *const c_char) -> Result<Value, (i32, String)> {
    parse_json_input(json_in)
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_list(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| ops::screen_list(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_status(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| ops::screen_status(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_start(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| ops::screen_start(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_stop(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| ops::screen_stop(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_clis(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| ops::screen_clis(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_logs(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| ops::screen_logs(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_read_source(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| project::screen_read_source(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_edit(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| project::screen_edit(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_publish(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| project::screen_publish(&req)),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn post_screen_sync(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| project::screen_sync(&req)),
    )
}


/// 首次加载：生成隐藏对话 id、压缩代码摘要与优化提示词（不调用 AI）。
#[unsafe(no_mangle)]
pub extern "C" fn post_screen_first_load(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| optimize::first_load(&req)),
    )
}

/// 首次加载结果应用：解析 AI 返回的代码结果，应用到目录并写改动日志。
#[unsafe(no_mangle)]
pub extern "C" fn post_screen_first_load_apply(
    json_in: *const c_char,
    json_out: *mut c_char,
) -> i32 {
    finish(
        json_out,
        parse_in(json_in).and_then(|req| optimize::first_load_apply(&req)),
    )
}

/// 对话入口：按自然语言或显式 `action` 操作 screen；始终返回成功包络，便于对话展示。
#[unsafe(no_mangle)]
pub extern "C" fn post_chat(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    let req = match parse_in(json_in) {
        Ok(req) => req,
        Err((code, message)) => return write_error(json_out, code, &message),
    };
    let data = chat::handle_chat(&req);
    write_success(json_out, data)
}
