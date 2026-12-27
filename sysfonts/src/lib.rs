//! sysfonts：系统字体插件。
//!
//! FFI 协议遵循 dytes / cyctron 约定：输入 JSON 字符串，输出
//! `{ "code": 200, "data": {...}, "msg": "success" }`；`code != 200` 表示失败。
//!
//! 工具：
//! - `install_font`：把指定字体文件安装到系统字体目录（全系统安装）。
//! - `system_fonts`：列出当前系统已安装字体。
//! - `export_font`：把指定字体文件导出（复制）到当前工作目录。
//!
//! 同时导出 `post_*` 与无前缀符号，兼容 dytes 的 `FFI-Symbol` 调用与
//! cyctron 的 `<method>_<symbol>` 约定。

use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// 与 dytes 的 FFI 输出缓冲区约定一致（64 KiB）。
const OUT_BUF_SIZE: usize = 65_536;

pub struct InstalledFont {
    pub path: PathBuf,
    pub name: String,
}

/// 解析请求 JSON；兼容直接传字体路径字符串。
fn read_request(json_in: *const c_char) -> Result<Value, String> {
    if json_in.is_null() {
        return Err("请求为空".to_string());
    }
    let text = unsafe { CStr::from_ptr(json_in) }
        .to_str()
        .map_err(|_| "请求不是合法的 UTF-8 字符串".to_string())?
        .trim();
    if text.is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(value) => Ok(value),
        Err(_) => Ok(json!({ "font_path": text })),
    }
}

fn request_path(value: &Value) -> Result<&str, String> {
    value
        .get("font_path")
        .or_else(|| value.get("path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "请求缺少 font_path".to_string())
}

fn ok_response(data: Value) -> String {
    json!({ "code": 200, "data": data, "msg": "success" }).to_string()
}

fn err_response(code: i64, message: &str) -> String {
    json!({ "code": code, "data": {}, "msg": message }).to_string()
}

fn write_json_out(json_out: *mut c_char, text: &str) -> i32 {
    if json_out.is_null() {
        return 1;
    }
    let bytes = text.as_bytes();
    if bytes.len() + 1 > OUT_BUF_SIZE {
        return 2;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), json_out as *mut u8, bytes.len());
        *json_out.add(bytes.len()) = 0;
    }
    0
}

fn is_supported_font(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "ttf" | "otf" | "ttc" | "otc"
    )
}

fn resolve_source(raw: &str) -> Result<PathBuf, String> {
    let source = std::path::absolute(Path::new(raw))
        .map_err(|error| format!("解析字体路径失败: {error}"))?;
    if !source.is_file() {
        return Err(format!("字体文件不存在: {}", source.display()));
    }
    if !is_supported_font(&source) {
        return Err(format!(
            "不支持的字体格式（仅支持 ttf / otf / ttc / otc）: {}",
            source.display()
        ));
    }
    Ok(source)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn strip_font_name_suffix(name: &str) -> String {
    if name.ends_with(')') {
        if let Some(index) = name.rfind(" (") {
            return name[..index].to_string();
        }
    }
    name.to_string()
}

/// 读取字体 name 表里的 full name（nameID = 4），读取失败时返回 None。
pub(crate) fn read_font_full_name(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    read_font_full_name_from_bytes(&bytes)
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_font_full_name_from_bytes(bytes: &[u8]) -> Option<String> {
    let num_tables = read_u16(bytes, 4)? as usize;
    let mut name_offset = None;
    let mut name_length = None;
    for index in 0..num_tables {
        let record = 12 + index * 16;
        let tag = bytes.get(record..record + 4)?;
        if tag == b"name" {
            name_offset = Some(read_u32(bytes, record + 8)? as usize);
            name_length = Some(read_u32(bytes, record + 12)? as usize);
            break;
        }
    }
    let table = name_offset?;
    let table_end = table.checked_add(name_length?)?;
    if table_end > bytes.len() || table + 6 > bytes.len() {
        return None;
    }
    let count = read_u16(bytes, table + 2)? as usize;
    let string_offset = table + read_u16(bytes, table + 4)? as usize;

    let mut fallback: Option<String> = None;
    for index in 0..count {
        let record = table + 6 + index * 12;
        if record + 12 > bytes.len() {
            break;
        }
        let platform = read_u16(bytes, record)?;
        let encoding = read_u16(bytes, record + 2)?;
        let language = read_u16(bytes, record + 4)?;
        let name_id = read_u16(bytes, record + 6)?;
        if name_id != 4 && name_id != 1 {
            continue;
        }
        let length = read_u16(bytes, record + 8)? as usize;
        let offset = read_u16(bytes, record + 10)? as usize;
        let start = string_offset.checked_add(offset)?;
        let end = start.checked_add(length)?;
        if end > bytes.len() {
            continue;
        }
        let raw = &bytes[start..end];
        let decoded = match (platform, encoding) {
            (3, _) | (0, _) => decode_utf16_be(raw),
            (1, 0) => Some(String::from_utf8_lossy(raw).to_string()),
            _ => None,
        };
        let Some(text) = decoded.map(|value| value.trim().to_string()) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        if name_id == 4 && platform == 3 && (language == 0x0409 || language == 0) {
            return Some(text);
        }
        if name_id == 4 && fallback.is_none() {
            fallback = Some(text);
        } else if name_id == 1 && fallback.is_none() && platform == 3 {
            fallback = Some(text);
        }
    }
    fallback
}

fn decode_utf16_be(raw: &[u8]) -> Option<String> {
    if raw.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

fn display_name(source: &Path) -> String {
    read_font_full_name(source)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            source
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or("font")
                .to_string()
        })
}

fn handle_install(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    let response = match read_request(json_in).and_then(|request| {
        let raw = request_path(&request)?;
        let source = resolve_source(raw)?;
        let installed = platform_install(&source)?;
        Ok(ok_response(json!({
            "installed": true,
            "name": installed.name,
            "path": installed.path.to_string_lossy(),
        })))
    }) {
        Ok(text) => text,
        Err(message) => err_response(500, &message),
    };
    write_json_out(json_out, &response)
}

fn handle_system_fonts(_json_in: *const c_char, json_out: *mut c_char) -> i32 {
    let fonts = platform_system_fonts();
    let response = ok_response(json!({ "fonts": fonts }));
    write_json_out(json_out, &response)
}

fn handle_export_font(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    let response = match read_request(json_in).and_then(|request| {
        let raw = request_path(&request)?;
        let exported = platform_export(raw)?;
        Ok(ok_response(json!({
            "exported": true,
            "path": exported.to_string_lossy(),
        })))
    }) {
        Ok(text) => text,
        Err(message) => err_response(500, &message),
    };
    write_json_out(json_out, &response)
}

#[cfg(windows)]
fn platform_install(source: &Path) -> Result<InstalledFont, String> {
    windows::install(source)
}

#[cfg(windows)]
fn platform_system_fonts() -> Vec<String> {
    windows::system_fonts()
}

#[cfg(windows)]
fn platform_export(raw: &str) -> Result<PathBuf, String> {
    windows::export(raw)
}

#[cfg(unix)]
fn platform_install(source: &Path) -> Result<InstalledFont, String> {
    unix::install(source)
}

#[cfg(unix)]
fn platform_system_fonts() -> Vec<String> {
    unix::system_fonts()
}

#[cfg(unix)]
fn platform_export(raw: &str) -> Result<PathBuf, String> {
    unix::export(raw)
}

// ---- FFI 导出：无前缀（cyctron / dytes 原名）与 post_ 前缀（POST FFI-Symbol） ----

#[unsafe(no_mangle)]
pub extern "C" fn install_font(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    handle_install(json_in, json_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn post_install_font(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    handle_install(json_in, json_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn system_fonts(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    handle_system_fonts(json_in, json_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn post_system_fonts(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    handle_system_fonts(json_in, json_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn export_font(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    handle_export_font(json_in, json_out)
}

#[unsafe(no_mangle)]
pub extern "C" fn post_export_font(json_in: *const c_char, json_out: *mut c_char) -> i32 {
    handle_export_font(json_in, json_out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_registry_suffix() {
        assert_eq!(
            strip_font_name_suffix("LXGW WenKai (TrueType)"),
            "LXGW WenKai"
        );
        assert_eq!(strip_font_name_suffix("Arial"), "Arial");
    }

    #[test]
    fn rejects_non_font_extension() {
        assert!(!is_supported_font(Path::new("a.txt")));
        assert!(is_supported_font(Path::new("a.TTF")));
        assert!(is_supported_font(Path::new("a.otf")));
    }
}
