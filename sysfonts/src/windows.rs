//! Windows 实现：全系统安装到 `%SystemRoot%\Fonts` 并写入 HKLM 注册表。

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::{InstalledFont, display_name, strip_font_name_suffix};

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CopyFileW(existing: *const u16, new: *const u16, fail_if_exists: i32) -> i32;
    fn GetLastError() -> u32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        hkey: usize,
        subkey: *const u16,
        reserved: u32,
        class: *mut u16,
        options: u32,
        sam: u32,
        security: *mut c_void,
        result: *mut usize,
        disposition: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        hkey: usize,
        value_name: *const u16,
        reserved: u32,
        data_type: u32,
        data: *const u8,
        data_len: u32,
    ) -> i32;
    fn RegOpenKeyExW(
        hkey: usize,
        subkey: *const u16,
        options: u32,
        sam: u32,
        result: *mut usize,
    ) -> i32;
    fn RegEnumValueW(
        hkey: usize,
        index: u32,
        value_name: *mut u16,
        value_name_len: *mut u32,
        reserved: *mut u32,
        data_type: *mut u32,
        data: *mut u8,
        data_len: *mut u32,
    ) -> i32;
    fn RegCloseKey(hkey: usize) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn AddFontResourceExW(filename: *const u16, flags: u32, reserved: *mut c_void) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SendMessageTimeoutW(
        hwnd: usize,
        message: u32,
        wparam: usize,
        lparam: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
}

const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
const KEY_QUERY_VALUE: u32 = 0x0001;
const KEY_SET_VALUE: u32 = 0x0002;
const KEY_ENUMERATE_SUB_KEYS: u32 = 0x0008;
const KEY_WOW64_64KEY: u32 = 0x0100;
const REG_SZ: u32 = 1;
const ERROR_SUCCESS: i32 = 0;
const HWND_BROADCAST: usize = 0xFFFF;
const WM_FONTCHANGE: u32 = 0x001D;
const SMTO_ABORTIFHUNG: u32 = 0x0002;

const FONTS_REGISTRY_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";

fn system_fonts_dir() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("Fonts")
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase(),
    }
}

fn copy_error_message(code: u32, dest: &Path) -> String {
    match code {
        5 => format!(
            "复制字体到系统字体目录需要管理员权限（拒绝访问）: {}",
            dest.display()
        ),
        32 => format!("字体文件正在被占用，无法覆盖: {}", dest.display()),
        _ => format!("复制字体到 {} 失败（错误码 {}）", dest.display(), code),
    }
}

fn register_font(value_name: &str, file_name: &str) -> Result<(), String> {
    let subkey = wide(FONTS_REGISTRY_KEY);
    let mut hkey: usize = 0;
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            std::ptr::null_mut(),
            0,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            std::ptr::null_mut(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(format!(
            "打开字体注册表失败（错误码 {}），安装到 HKLM 需要管理员权限",
            status
        ));
    }

    let name_w = wide(value_name);
    let data_w: Vec<u16> = OsStr::new(file_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let data_bytes =
        unsafe { std::slice::from_raw_parts(data_w.as_ptr() as *const u8, data_w.len() * 2) };
    let result = unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            data_bytes.as_ptr(),
            data_bytes.len() as u32,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if result != 0 {
        return Err(format!(
            "写入字体注册表失败（错误码 {}），安装到 HKLM 需要管理员权限",
            result
        ));
    }
    Ok(())
}

fn broadcast_font_change() {
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_FONTCHANGE,
            0,
            0,
            SMTO_ABORTIFHUNG,
            1000,
            std::ptr::null_mut(),
        );
    }
}

pub fn install(source: &Path) -> Result<InstalledFont, String> {
    let file_name_os = source
        .file_name()
        .ok_or_else(|| "源字体路径缺少文件名".to_string())?;
    let file_name = file_name_os.to_string_lossy().to_string();
    let dest_dir = system_fonts_dir();
    let dest = dest_dir.join(file_name_os);

    if !same_file(source, &dest) {
        let already_installed = match (std::fs::metadata(source), std::fs::metadata(&dest)) {
            (Ok(src), Ok(dst)) => src.len() == dst.len(),
            _ => false,
        };
        if !already_installed {
            let src_w = wide(&source.to_string_lossy());
            let dst_w = wide(&dest.to_string_lossy());
            let ok = unsafe { CopyFileW(src_w.as_ptr(), dst_w.as_ptr(), 0) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(copy_error_message(code, &dest));
            }
        }
    }

    let full_name = display_name(source);
    let kind = if source
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("otf"))
    {
        "OpenType"
    } else {
        "TrueType"
    };
    let value_name = format!("{full_name} ({kind})");
    register_font(&value_name, &file_name)?;

    let dest_w = wide(&dest.to_string_lossy());
    let added = unsafe { AddFontResourceExW(dest_w.as_ptr(), 0, std::ptr::null_mut()) };
    if added == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "字体已复制到 {}，但加载字体失败（错误码 {}）",
            dest.display(),
            code
        ));
    }
    broadcast_font_change();

    Ok(InstalledFont {
        path: dest,
        name: full_name,
    })
}

pub fn system_fonts() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let subkey = wide(FONTS_REGISTRY_KEY);
    let mut hkey: usize = 0;
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS | KEY_WOW64_64KEY,
            &mut hkey,
        )
    };
    if status != 0 {
        return names;
    }

    let mut index = 0u32;
    loop {
        let mut buffer = vec![0u16; 1024];
        let mut length = buffer.len() as u32;
        let result = unsafe {
            RegEnumValueW(
                hkey,
                index,
                buffer.as_mut_ptr(),
                &mut length,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if result != ERROR_SUCCESS {
            break;
        }
        let name = String::from_utf16_lossy(&buffer[..length as usize]);
        names.push(strip_font_name_suffix(&name));
        index += 1;
    }
    unsafe {
        RegCloseKey(hkey);
    }

    names.sort();
    names.dedup();
    names
}

fn find_installed(raw: &str) -> Option<PathBuf> {
    let direct = system_fonts_dir().join(raw);
    if direct.is_file() {
        return Some(direct);
    }

    let target = raw.to_lowercase();
    let entries = std::fs::read_dir(system_fonts_dir()).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_lowercase();
        let stem = path
            .file_stem()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if file_name == target || stem == target {
            return Some(path);
        }
    }
    None
}

pub fn export(raw: &str) -> Result<PathBuf, String> {
    let source = match std::path::absolute(Path::new(raw)) {
        Ok(path) if path.is_file() => path,
        _ => find_installed(raw).ok_or_else(|| format!("未找到字体: {raw}"))?,
    };
    let cwd = std::env::current_dir().map_err(|error| format!("读取当前目录失败: {error}"))?;
    let file_name = source
        .file_name()
        .ok_or_else(|| "源字体路径缺少文件名".to_string())?;
    let dest = cwd.join(file_name);
    if !same_file(&source, &dest) {
        std::fs::copy(&source, &dest).map_err(|error| format!("导出字体失败: {error}"))?;
    }
    Ok(dest)
}
