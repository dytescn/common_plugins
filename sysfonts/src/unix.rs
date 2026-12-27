//! Unix 实现：Linux 安装到 `/usr/share/fonts`，macOS 安装到 `/Library/Fonts`。

use std::path::{Path, PathBuf};

use super::{InstalledFont, display_name, is_supported_font};

fn system_fonts_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/Fonts")
    }
    #[cfg(not(target_os = "macos"))]
    {
        PathBuf::from("/usr/share/fonts")
    }
}

#[cfg(target_os = "macos")]
fn macos_asset_font_dirs() -> Vec<PathBuf> {
    let root = Path::new("/System/Library/AssetsV2");
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|file_type| file_type.is_dir())
                && entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("com_apple_MobileAsset_Font")
        })
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/Library/Fonts"));
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/System/Library/Fonts/Supplemental"));
        dirs.extend(macos_asset_font_dirs());
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local/share/fonts"));
            dirs.push(home.join(".fonts"));
        }
    }
    dirs
}

fn same_file(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}

fn copy_error_message(error: std::io::Error, dest: &Path) -> String {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "复制字体到系统字体目录需要管理员权限（root / sudo）: {}",
            dest.display()
        )
    } else {
        format!("复制字体到 {} 失败: {error}", dest.display())
    }
}

pub fn install(source: &Path) -> Result<InstalledFont, String> {
    let file_name = source
        .file_name()
        .ok_or_else(|| "源字体路径缺少文件名".to_string())?;
    let dest_dir = system_fonts_dir();
    let dest = dest_dir.join(file_name);

    if !same_file(source, &dest) {
        let already_installed = match (std::fs::metadata(source), std::fs::metadata(&dest)) {
            (Ok(src), Ok(dst)) => src.len() == dst.len(),
            _ => false,
        };
        if !already_installed {
            if let Err(error) = std::fs::copy(source, &dest) {
                return Err(copy_error_message(error, &dest));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644));
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("fc-cache").arg("-f").status();
    }

    Ok(InstalledFont {
        path: dest,
        name: display_name(source),
    })
}

fn collect_fonts(dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // 跟随字体文件符号链接（macOS 的 /Library/Fonts 中常见），但不递归符号链接目录。
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            if !file_type.is_symlink() {
                collect_fonts(&path, out);
            }
        } else if metadata.is_file() && is_supported_font(&path) {
            if let Some(stem) = path.file_stem().and_then(|value| value.to_str()) {
                out.push(stem.to_string());
            }
        }
    }
}

pub fn system_fonts() -> Vec<String> {
    let mut names = Vec::new();
    for dir in font_dirs() {
        collect_fonts(&dir, &mut names);
    }
    names.sort();
    names.dedup();
    names
}

fn find_installed(raw: &str) -> Option<PathBuf> {
    let target = raw.to_lowercase();
    for dir in font_dirs() {
        if let Some(found) = find_in_dir(&dir, &target) {
            return Some(found);
        }
    }
    None
}

fn find_in_dir(dir: &Path, target: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            if !file_type.is_symlink() {
                if let Some(found) = find_in_dir(&path, target) {
                    return Some(found);
                }
            }
            continue;
        }
        if !metadata.is_file() || !is_supported_font(&path) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "sysfonts-{tag}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn collects_and_finds_symlinked_font_files() {
        let dir = temp_dir("symlink");
        let real = dir.join("Real.ttf");
        std::fs::write(&real, b"font").unwrap();
        let link = dir.join("Linked.otf");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("Sub.ttc"), b"font").unwrap();

        // 目录符号链接不应递归，避免循环
        let loop_link = dir.join("loop");
        std::os::unix::fs::symlink(&dir, &loop_link).unwrap();

        let mut names = Vec::new();
        collect_fonts(&dir, &mut names);
        assert!(names.contains(&"Real".to_string()));
        assert!(names.contains(&"Linked".to_string()));
        assert!(names.contains(&"Sub".to_string()));

        assert_eq!(
            find_in_dir(&dir, "linked.otf").as_deref(),
            Some(link.as_path())
        );
        assert_eq!(
            find_in_dir(&dir, "sub").as_deref(),
            Some(sub.join("Sub.ttc").as_path())
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
