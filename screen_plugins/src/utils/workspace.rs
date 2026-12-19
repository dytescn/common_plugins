//! 将 screen 项目的同步 / 编辑 / 发布记录为 workspace 设计文件升级。
//!
//! 通过 `./libary/workspace_lib.*` 的 `post_upgrade_screen_design` 写入
//! `design_versions` / `design_version_objects` / `design_file_logs`，
//! 并更新 `design_files.latest_version_*`；workspace_lib 不可用时只返回说明，不阻断主流程。

use libloading::Library;
use serde_json::{json, Value};
use std::ffi::{c_char, c_int, CStr, CString};
use std::sync::OnceLock;

use crate::utils::project::ScreenProject;

const OUT_BUF_SIZE: usize = 1024 * 1024;

#[cfg(windows)]
const WORKSPACE_LIB: &str = "./libary/workspace_lib.dll";
#[cfg(target_os = "linux")]
const WORKSPACE_LIB: &str = "./libary/workspace_lib.so";
#[cfg(target_os = "macos")]
const WORKSPACE_LIB: &str = "./libary/workspace_lib.dylib";

type FfiFn = unsafe extern "C" fn(*const c_char, *mut c_char) -> c_int;

static LIB: OnceLock<Library> = OnceLock::new();

fn call_upgrade(body: &Value) -> Result<Value, String> {
    let lib = match LIB.get() {
        Some(lib) => lib,
        None => {
            let loaded = unsafe { Library::new(WORKSPACE_LIB) }
                .map_err(|err| format!("加载 {WORKSPACE_LIB} 失败: {err}"))?;
            let _ = LIB.set(loaded);
            LIB.get()
                .ok_or_else(|| "workspace_lib 初始化失败".to_string())?
        }
    };
    let func: libloading::Symbol<'_, FfiFn> = unsafe {
        lib.get(b"post_upgrade_screen_design")
            .map_err(|err| format!("dlsym post_upgrade_screen_design 失败: {err}"))?
    };
    let request =
        CString::new(body.to_string()).map_err(|_| "workspace 请求 JSON 含 \\0".to_string())?;
    let mut out = vec![0u8; OUT_BUF_SIZE];
    let ret = unsafe { func(request.as_ptr(), out.as_mut_ptr() as *mut c_char) };
    let text = unsafe { CStr::from_ptr(out.as_ptr() as *const c_char) }
        .to_str()
        .map_err(|err| format!("workspace_lib 响应非 UTF-8: {err}"))?;
    if text.is_empty() {
        return Err(format!("workspace_lib 返回空 (ret={ret})"));
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|err| format!("workspace_lib 响应解析失败: {err}"))?;
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 200 && code != 0 {
        let message = value
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("unknown workspace_lib error");
        return Err(message.to_string());
    }
    Ok(value.get("data").cloned().unwrap_or(Value::Null))
}

fn source_dir_version(project: &ScreenProject) -> Option<String> {
    let text = std::fs::read_to_string(project.source_dir.join("dytes.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(str::to_string)
}

/// 记录一次 screen 设计文件升级；失败只返回说明，不影响 screen 操作本身。
pub fn notify_upgrade(
    project: &ScreenProject,
    source: &str,
    version: Option<&str>,
    logs: Option<&str>,
) -> Value {
    let config = &project.entry.config;
    let mut body = json!({
        "work_dir": project.entry.work_dir.to_string_lossy(),
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "action": source,
        "soft_ver": "screen",
    });
    if let Some(value) = config
        .get("file_uuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        body["file_uuid"] = json!(value);
    }
    if let Some(value) = config
        .get("file_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        body["name"] = json!(value);
    }
    let resolved_version = version
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| source_dir_version(project));
    if let Some(value) = resolved_version {
        body["version"] = json!(value);
    }
    if let Some(value) = logs
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
    {
        body["logs"] = json!(value);
    }
    match call_upgrade(&body) {
        Ok(data) => json!({ "ok": true, "upgrade": data }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}
