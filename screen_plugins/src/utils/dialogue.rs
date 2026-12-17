//! 读取 chatllm 对话索引（`database/dialogue.db` 的 `dialogue` 表）。
//!
//! 用于判断 screen 项目的隐藏对话（id = screen.json 的 `file_uuid`，
//! `show_status = 2`）是否已创建/已完成首次加载优化。

use libloading::Library;
use serde_json::Value;
use std::ffi::{c_char, c_int, CStr, CString};
use std::sync::OnceLock;

/// database 库名（`database/dialogue.db`）。
const DIALOGUE_DB: &str = "dialogue";
const OUT_BUF_SIZE: usize = 1024 * 1024;

#[cfg(windows)]
const DATABASE_LIB: &str = "./libary/database.dll";
#[cfg(target_os = "linux")]
const DATABASE_LIB: &str = "./libary/database.so";
#[cfg(target_os = "macos")]
const DATABASE_LIB: &str = "./libary/database.dylib";

type FfiFn = unsafe extern "C" fn(*const c_char, *mut c_char) -> c_int;

static LIB: OnceLock<Library> = OnceLock::new();

fn query(sql: &str) -> Result<Vec<Value>, String> {
    let lib = match LIB.get() {
        Some(lib) => lib,
        None => {
            let lib = unsafe { Library::new(DATABASE_LIB) }
                .map_err(|e| format!("加载 {DATABASE_LIB} 失败: {e}"))?;
            let _ = LIB.set(lib);
            LIB.get().expect("database library initialized")
        }
    };
    let func: libloading::Symbol<'_, FfiFn> = unsafe {
        lib.get(b"db_query")
            .map_err(|e| format!("dlsym db_query 失败: {e}"))?
    };
    let body = serde_json::json!({ "path": DIALOGUE_DB, "sql": sql });
    let req = CString::new(body.to_string()).map_err(|_| "请求 JSON 含 \\0".to_string())?;
    let mut out = vec![0u8; OUT_BUF_SIZE];
    let ret = unsafe { func(req.as_ptr(), out.as_mut_ptr() as *mut c_char) };

    let text = unsafe { CStr::from_ptr(out.as_ptr() as *const c_char) }
        .to_str()
        .map_err(|e| format!("database 响应非 UTF-8: {e}"))?;
    if text.is_empty() {
        return Err(format!("database 返回空 (ret={ret})"));
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|e| format!("database 响应解析失败: {e} ({text})"))?;
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 200 && code != 0 {
        let msg = value
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("unknown database error");
        return Err(msg.to_string());
    }
    Ok(value
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// 查询对话的 `message_count`；对话不存在或查询失败返回 `None`。
pub fn dialogue_message_count(id: &str) -> Option<i64> {
    let escaped = id.replace('\'', "''");
    let sql = format!(
        "SELECT message_count FROM dialogue WHERE id = '{escaped}' LIMIT 1"
    );
    let rows = query(&sql).ok()?;
    rows.first()
        .and_then(|row| row.get("message_count"))
        .and_then(Value::as_i64)
}
