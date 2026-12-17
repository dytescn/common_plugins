//! `screen` 数字大屏操作：工作目录发现、状态查询、启动/停止、clis 命令与日志读取。
//!
//! 目录约定与 `workspace_lib` 保持一致：
//! - 工作目录位于 `<app_dir>/screen/*.screen`，`screen.json` 记录 `port` / `project` / `file_uuid`；
//! - 可执行文件优先来自 `SCREEN_EXE`，其次 `<app_dir>/apps/screen/screen.exe`；
//! - 运行时文件位于工作目录：`run.pid`、`logs/screen.log`、`screen.json`。

use serde_json::{json, Value};
use std::env;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 一个 `*.screen` 工作目录及其配置。
#[derive(Debug, Clone)]
pub struct ScreenEntry {
    pub name: String,
    pub work_dir: PathBuf,
    pub config: Value,
    pub description: String,
}

/// 解析应用根目录（`<app_dir>/screen` 的上一级）。
pub fn resolve_app_dir(explicit: Option<&str>) -> PathBuf {
    if let Some(text) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return PathBuf::from(text);
    }
    if let Ok(text) = env::var("SCREEN_APP_DIR") {
        let text = text.trim();
        if !text.is_empty() {
            return PathBuf::from(text);
        }
    }

    let mut candidates = Vec::new();
    if let Ok(dir) = env::current_dir() {
        candidates.push(dir);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.to_path_buf());
        }
    }
    for candidate in &candidates {
        if looks_like_app_dir(candidate) {
            return candidate.clone();
        }
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("."))
}

fn looks_like_app_dir(dir: &Path) -> bool {
    dir.join("screen").is_dir()
        || dir.join("apps").join("screen").is_dir()
        || dir
            .join("apps")
            .join("screen")
            .join(screen_exe_name())
            .is_file()
        || dir.join(screen_exe_name()).is_file()
}

fn screen_exe_name() -> &'static str {
    if cfg!(windows) {
        "screen.exe"
    } else {
        "screen"
    }
}

/// `<app_dir>/screen`：所有 `*.screen` 工作目录的父目录。
pub fn screen_root(app_dir: &Path) -> PathBuf {
    app_dir.join("screen")
}

/// 在应用根目录与可执行文件目录中查找 `screen` 可执行文件。
pub fn find_screen_exe(app_dir: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(value) = env::var("SCREEN_EXE") {
        let value = value.trim();
        if !value.is_empty() {
            candidates.push(PathBuf::from(value));
        }
    }
    let names: &[&str] = if cfg!(windows) {
        &["screen.exe", "screen"]
    } else {
        &["screen", "screen.exe"]
    };
    for base in [app_dir.join("apps").join("screen"), app_dir.to_path_buf()] {
        for name in names {
            candidates.push(base.join(name));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn read_screen_config(work_dir: &Path) -> Value {
    read_json(&work_dir.join("screen.json")).unwrap_or_else(|| json!({}))
}

fn read_description(work_dir: &Path) -> String {
    read_json(&work_dir.join("dytes.json"))
        .and_then(|value| {
            value
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn field_str<'a>(req: &'a Value, key: &str) -> Option<&'a str> {
    req.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn param_u64(req: &Value, key: &str) -> Option<u64> {
    req.get(key).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

fn config_str(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn config_port(config: &Value) -> Option<u64> {
    config.get("port").and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

/// 读取 `run.pid`，返回其中的 PID。
pub fn read_pid(work_dir: &Path) -> Option<u32> {
    let text = fs::read_to_string(work_dir.join("run.pid")).ok()?;
    text.trim().parse::<u32>().ok().filter(|pid| *pid > 0)
}

/// 当前仍在运行的 PID（`run.pid` 存在且进程存活）。
pub fn running_pid(work_dir: &Path) -> Option<u32> {
    let pid = read_pid(work_dir)?;
    if pid_alive(pid) {
        Some(pid)
    } else {
        None
    }
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut core::ffi::c_void;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(0x1000, 0, pid);
        if !handle.is_null() {
            CloseHandle(handle);
            return true;
        }
        // ERROR_ACCESS_DENIED：进程存在但无权限查询。
        GetLastError() == 5
    }
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if pid == 0 {
        return false;
    }
    unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(not(any(windows, unix)))]
fn pid_alive(_pid: u32) -> bool {
    false
}

/// 扫描 `<app_dir>/screen` 下的所有 screen 工作目录，按名称排序。
pub fn list_entries(app_dir: &Path) -> Vec<ScreenEntry> {
    let root = screen_root(app_dir);
    let mut entries = Vec::new();
    let Ok(read_dir) = fs::read_dir(&root) else {
        return entries;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let has_config = path.join("screen.json").is_file();
        if !has_config && !name.ends_with(".screen") {
            continue;
        }
        entries.push(ScreenEntry {
            name,
            config: read_screen_config(&path),
            description: read_description(&path),
            work_dir: path,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// 单个工作目录的状态 JSON（列表项 / status 共用）。
pub fn entry_json(entry: &ScreenEntry) -> Value {
    let pid = read_pid(&entry.work_dir);
    let alive = pid.is_some_and(pid_alive);
    let port = config_port(&entry.config);
    let url = port.map(|value| format!("http://127.0.0.1:{value}/"));
    json!({
        "name": entry.name,
        "work_dir": entry.work_dir.to_string_lossy(),
        "file_uuid": config_str(&entry.config, "file_uuid"),
        "file_name": config_str(&entry.config, "file_name"),
        "project": config_str(&entry.config, "project"),
        "port": port,
        "url": url,
        "running": alive,
        "pid": if alive { pid } else { None },
        "stale_pid": if !alive { pid } else { None },
        "description": if entry.description.is_empty() { None } else { Some(entry.description.clone()) },
    })
}

fn name_matches(entry: &ScreenEntry, name: &str) -> bool {
    let raw = name.trim();
    if raw.is_empty() {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    let dir_name = entry.name.to_ascii_lowercase();
    let stem = entry
        .name
        .strip_suffix(".screen")
        .unwrap_or(&entry.name)
        .to_ascii_lowercase();
    if lower == dir_name || lower == stem {
        return true;
    }
    if let Some(project) = config_str(&entry.config, "project") {
        if project.eq_ignore_ascii_case(raw) {
            return true;
        }
    }
    if let Some(file_name) = config_str(&entry.config, "file_name") {
        if file_name.eq_ignore_ascii_case(raw) {
            return true;
        }
    }
    if let Some(file_uuid) = config_str(&entry.config, "file_uuid") {
        if file_uuid.eq_ignore_ascii_case(raw) {
            return true;
        }
    }
    let stripped = lower.replace("_screen", "");
    if !stripped.is_empty() && (stripped == stem || format!("{stripped}.screen") == dir_name) {
        return true;
    }
    if !entry.description.is_empty() {
        if let Some(first) = entry.description.split_whitespace().next() {
            if first.chars().count() >= 2 && raw.contains(first) {
                return true;
            }
        }
    }
    false
}

/// 按 `work_dir` / `name` / `uuid` / `project` / `port` 查找目标工作目录。
pub fn resolve_target(req: &Value, app_dir: &Path) -> Result<ScreenEntry, (i32, String)> {
    if let Some(raw) = field_str(req, "work_dir")
        .or_else(|| field_str(req, "dir"))
        .or_else(|| field_str(req, "path"))
    {
        let path = PathBuf::from(raw);
        let mut candidates = Vec::new();
        if path.is_absolute() {
            candidates.push(path.clone());
        } else {
            candidates.push(app_dir.join(&path));
            candidates.push(screen_root(app_dir).join(&path));
            candidates.push(path.clone());
        }
        for candidate in candidates {
            if candidate.is_dir() {
                let name = candidate
                    .file_name()
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_else(|| raw.to_string());
                return Ok(ScreenEntry {
                    name,
                    config: read_screen_config(&candidate),
                    description: read_description(&candidate),
                    work_dir: candidate,
                });
            }
        }
        return Err((404100, format!("screen 工作目录不存在: {raw}")));
    }

    let entries = list_entries(app_dir);
    if let Some(target) = field_str(req, "target") {
        if let Some(entry) = entries.iter().find(|entry| name_matches(entry, target)) {
            return Ok(entry.clone());
        }
    }
    let uuid = field_str(req, "uuid").or_else(|| field_str(req, "file_uuid"));
    let name = field_str(req, "name").or_else(|| field_str(req, "file_name"));
    let project = field_str(req, "project");
    let port = param_u64(req, "port");

    for entry in &entries {
        if let Some(uuid) = uuid {
            if config_str(&entry.config, "file_uuid").as_deref() == Some(uuid)
                || config_str(&entry.config, "file_name").as_deref() == Some(uuid)
            {
                return Ok(entry.clone());
            }
        }
        if let Some(name) = name {
            if name_matches(entry, name) {
                return Ok(entry.clone());
            }
        }
        if let Some(project) = project {
            if config_str(&entry.config, "project").as_deref() == Some(project) {
                return Ok(entry.clone());
            }
        }
        if let Some(port) = port {
            if config_port(&entry.config) == Some(port) {
                return Ok(entry.clone());
            }
        }
    }

    let provided =
        uuid.or(name).or(project).is_some() || port.is_some() || field_str(req, "target").is_some();
    if provided {
        let detail = uuid
            .map(|value| format!("uuid={value}"))
            .or_else(|| name.map(|value| format!("name={value}")))
            .or_else(|| project.map(|value| format!("project={value}")))
            .or_else(|| port.map(|value| format!("port={value}")))
            .or_else(|| field_str(req, "target").map(|value| format!("target={value}")))
            .unwrap_or_default();
        Err((404100, format!("未找到匹配的 screen 工作目录（{detail}）")))
    } else {
        Err((
            400103,
            "缺少目标参数：请提供 work_dir / name / uuid / project / port 之一".to_string(),
        ))
    }
}

/// 从自然语言文本中匹配一个 screen 工作目录（长别名优先）。
pub fn find_target_in_text(app_dir: &Path, text: &str) -> Option<ScreenEntry> {
    if text.trim().is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    let entries = list_entries(app_dir);
    let mut best: Option<(usize, ScreenEntry)> = None;
    for entry in &entries {
        let mut aliases: Vec<String> = Vec::new();
        aliases.push(entry.name.clone());
        if let Some(stem) = entry.name.strip_suffix(".screen") {
            aliases.push(stem.to_string());
            // yumen98 → 也接受 screen 宿主/用户常用的 yumen_screen98 写法。
            let stem_lower = stem.to_lowercase();
            if let Some(index) = stem_lower.find(|ch: char| ch.is_ascii_digit()) {
                let (prefix, digits) = stem_lower.split_at(index);
                if !prefix.is_empty()
                    && !digits.is_empty()
                    && digits.chars().all(|ch| ch.is_ascii_digit())
                {
                    aliases.push(format!("{prefix}_screen{digits}"));
                }
            }
        }
        aliases.push(entry.work_dir.to_string_lossy().to_string());
        if let Some(project) = config_str(&entry.config, "project") {
            aliases.push(project);
        }
        if let Some(file_name) = config_str(&entry.config, "file_name") {
            aliases.push(file_name);
        }
        if let Some(file_uuid) = config_str(&entry.config, "file_uuid") {
            aliases.push(file_uuid);
        }
        if !entry.description.is_empty() {
            if let Some(first) = entry.description.split_whitespace().next() {
                if first.chars().count() >= 2 {
                    aliases.push(first.to_string());
                }
            }
        }
        let mut matched_len = 0usize;
        for alias in aliases {
            let alias_lower = alias.trim().to_lowercase();
            if alias_lower.chars().count() < 2 {
                continue;
            }
            if matches!(
                alias_lower.as_str(),
                "screen" | "大屏" | "数字大屏" | "screen 工作目录"
            ) {
                continue;
            }
            if lower.contains(&alias_lower) {
                matched_len = matched_len.max(alias_lower.chars().count());
            }
        }
        if matched_len > 0 {
            let replace = match &best {
                Some((len, _)) => matched_len > *len,
                None => true,
            };
            if replace {
                best = Some((matched_len, entry.clone()));
            }
        }
    }
    best.map(|(_, entry)| entry).or_else(|| {
        if entries.len() == 1 {
            return entries.into_iter().next();
        }
        // 对话里没有明确点名大屏时，如果只有一个正在运行的大屏，默认操作它。
        let running: Vec<ScreenEntry> = entries
            .iter()
            .filter(|entry| running_pid(&entry.work_dir).is_some())
            .cloned()
            .collect();
        if running.len() == 1 {
            return running.into_iter().next();
        }
        None
    })
}

/// 读取工作目录日志末尾内容。
pub fn log_tail(work_dir: &Path, lines: usize, max_bytes: usize) -> Value {
    let path = work_dir.join("logs").join("screen.log");
    let lines = lines.clamp(1, 200);
    let max_bytes = max_bytes.clamp(256, 65_536);
    let Ok(meta) = fs::metadata(&path) else {
        return json!({
            "path": path.to_string_lossy(),
            "exists": false,
            "size": 0,
            "lines": [],
            "tail": "",
            "truncated": false,
        });
    };
    if !meta.is_file() {
        return json!({
            "path": path.to_string_lossy(),
            "exists": false,
            "size": 0,
            "lines": [],
            "tail": "",
            "truncated": false,
        });
    }
    let size = meta.len();
    let read_len = size.min(max_bytes as u64) as usize;
    let mut buffer = vec![0u8; read_len];
    let read_result = (|| -> std::io::Result<usize> {
        let mut file = File::open(&path)?;
        if size > read_len as u64 {
            file.seek(SeekFrom::Start(size - read_len as u64))?;
        }
        let mut got = 0usize;
        while got < read_len {
            let count = file.read(&mut buffer[got..])?;
            if count == 0 {
                break;
            }
            got += count;
        }
        Ok(got)
    })();
    let got = match read_result {
        Ok(got) => got,
        Err(_) => {
            return json!({
                "path": path.to_string_lossy(),
                "exists": false,
                "size": size,
                "lines": [],
                "tail": "",
                "truncated": false,
            });
        }
    };
    buffer.truncate(got);
    let text = String::from_utf8_lossy(&buffer).into_owned();
    let all_lines: Vec<&str> = text.lines().collect();
    let start = all_lines.len().saturating_sub(lines);
    let tail_lines: Vec<String> = all_lines[start..]
        .iter()
        .map(|line| (*line).to_string())
        .collect();
    json!({
        "path": path.to_string_lossy(),
        "exists": true,
        "size": size,
        "lines": tail_lines,
        "tail": tail_lines.join("\n"),
        "truncated": size > read_len as u64 || start > 0,
    })
}

fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn run_screen(exe: &Path, args: &[String]) -> Result<Output, (i32, String)> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut command);
    command
        .output()
        .map_err(|err| (500301, format!("执行 screen 失败: {err}")))
}

fn output_json(output: &Output) -> Value {
    use crate::utils::cjson::clip_text;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    json!({
        "exit_code": output.status.code(),
        "success": output.status.success(),
        "stdout": clip_text(stdout.trim(), 16_000),
        "stderr": clip_text(stderr.trim(), 16_000),
    })
}

fn valid_size(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return false;
    }
    let sep = trimmed
        .char_indices()
        .find(|(_, ch)| matches!(ch, 'x' | 'X' | '*' | '×'))
        .map(|(index, _)| index);
    let Some(index) = sep else {
        return false;
    };
    let (width_raw, rest) = trimmed.split_at(index);
    let sep_len = rest.chars().next().map_or(1, char::len_utf8);
    let height_raw = &rest[sep_len..];
    if height_raw.contains(['x', 'X', '*', '×']) {
        return false;
    }
    matches!(
        (
            width_raw.trim().parse::<u32>(),
            height_raw.trim().parse::<u32>()
        ),
        (Ok(width), Ok(height)) if width > 0 && height > 0
    )
}

fn wait_port(port: u16, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(120));
    }
}

/// `screen_list`：列出所有 screen 工作目录及运行状态。
pub fn screen_list(req: &Value) -> Result<Value, (i32, String)> {
    let app_dir = resolve_app_dir(field_str(req, "app_dir"));
    let entries = list_entries(&app_dir);
    let screens: Vec<Value> = entries.iter().map(entry_json).collect();
    Ok(json!({
        "app_dir": app_dir.to_string_lossy(),
        "screen_root": screen_root(&app_dir).to_string_lossy(),
        "screen_exe": find_screen_exe(&app_dir).map(|path| path.to_string_lossy().to_string()),
        "count": screens.len(),
        "screens": screens,
    }))
}

/// `screen_status`：查询目标工作目录配置、运行状态与最近日志。
pub fn screen_status(req: &Value) -> Result<Value, (i32, String)> {
    let app_dir = resolve_app_dir(field_str(req, "app_dir"));
    let entry = resolve_target(req, &app_dir)?;
    let lines = param_u64(req, "lines").unwrap_or(20).clamp(1, 200) as usize;
    let max_bytes = param_u64(req, "max_bytes")
        .unwrap_or(8192)
        .clamp(256, 65_536) as usize;
    let mut data = entry_json(&entry);
    data["config"] = entry.config.clone();
    data["log"] = log_tail(&entry.work_dir, lines, max_bytes);
    data["screen_exe"] =
        json!(find_screen_exe(&app_dir).map(|path| path.to_string_lossy().to_string()));
    Ok(data)
}

/// `screen_start`：启动（或先停止旧实例后启动）screen 大屏。
pub fn screen_start(req: &Value) -> Result<Value, (i32, String)> {
    let app_dir = resolve_app_dir(field_str(req, "app_dir"));
    let entry = resolve_target(req, &app_dir)?;
    let exe = find_screen_exe(&app_dir).ok_or_else(|| {
        (
            500300,
            format!(
                "未找到 screen 可执行文件（app_dir={}；可放在 apps/screen/screen.exe 或设置 SCREEN_EXE）",
                app_dir.display()
            ),
        )
    })?;
    let mode = field_str(req, "mode")
        .unwrap_or("start")
        .trim()
        .to_ascii_lowercase();
    if mode != "start" && mode != "debug" {
        return Err((400103, "mode 仅支持 start 或 debug".to_string()));
    }
    let size = field_str(req, "size")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(size) = &size {
        if !valid_size(size) {
            return Err((
                400103,
                format!("size 格式应为 宽x高（例如 1280x800）: {size}"),
            ));
        }
    }
    let watch = req.get("watch").and_then(Value::as_bool).unwrap_or(false);
    let work_dir = entry.work_dir.to_string_lossy().to_string();
    let previous_pid = running_pid(&entry.work_dir);
    if previous_pid.is_some() {
        let _ = run_screen(
            &exe,
            &[
                "stop".to_string(),
                "--work-dir".to_string(),
                work_dir.clone(),
            ],
        );
        sleep(Duration::from_millis(300));
    }

    let mut args: Vec<String> = vec![mode.clone(), "--work-dir".to_string(), work_dir.clone()];
    if let Some(size) = size.clone() {
        args.push("--size".to_string());
        args.push(size);
    }
    if watch {
        args.push("--watch".to_string());
    }

    let mut command = Command::new(&exe);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console(&mut command);
    let child = command
        .spawn()
        .map_err(|err| (500300, format!("启动 screen 失败: {err}")))?;
    let pid = child.id();
    let port = config_port(&entry.config);
    let wait_ms = param_u64(req, "wait_ms").unwrap_or(1500).min(15_000);
    let ready = match (port, wait_ms) {
        (Some(port), wait_ms) if wait_ms > 0 => wait_port(port as u16, wait_ms),
        _ => false,
    };
    let url = port.map(|value| format!("http://127.0.0.1:{value}/"));
    Ok(json!({
        "name": entry.name,
        "work_dir": work_dir,
        "mode": mode,
        "pid": pid,
        "port": port,
        "url": url,
        "ready": ready,
        "restarted": previous_pid.is_some(),
        "previous_pid": previous_pid,
        "screen_exe": exe.to_string_lossy(),
        "size": size,
    }))
}

/// `screen_stop`：停止目标工作目录正在运行的大屏实例。
pub fn screen_stop(req: &Value) -> Result<Value, (i32, String)> {
    let app_dir = resolve_app_dir(field_str(req, "app_dir"));
    let entry = resolve_target(req, &app_dir)?;
    let exe = find_screen_exe(&app_dir).ok_or_else(|| {
        (
            500300,
            format!("未找到 screen 可执行文件（app_dir={}）", app_dir.display()),
        )
    })?;
    let work_dir = entry.work_dir.to_string_lossy().to_string();
    let output = run_screen(
        &exe,
        &[
            "stop".to_string(),
            "--work-dir".to_string(),
            work_dir.clone(),
        ],
    )?;
    let mut data = output_json(&output);
    data["name"] = json!(entry.name);
    data["work_dir"] = json!(work_dir);
    let after_pid = running_pid(&entry.work_dir);
    data["running"] = json!(after_pid.is_some());
    data["pid"] = json!(after_pid);
    Ok(data)
}

/// `screen_clis`：向运行中的 screen 实例发送 clis 调试命令。
pub fn screen_clis(req: &Value) -> Result<Value, (i32, String)> {
    let app_dir = resolve_app_dir(field_str(req, "app_dir"));
    let command = field_str(req, "command")
        .ok_or_else(|| {
            (
                400103,
                "缺少 command 参数（可选: reload / devtools / size / eval / fullscreen / windowed / quit）"
                    .to_string(),
            )
        })?
        .to_ascii_lowercase();
    let allowed = [
        "reload",
        "devtools",
        "size",
        "eval",
        "fullscreen",
        "windowed",
        "quit",
    ];
    if !allowed.contains(&command.as_str()) {
        return Err((
            400103,
            format!(
                "不支持的 clis 命令: {command}（可选: {}）",
                allowed.join(" / ")
            ),
        ));
    }
    let entry = resolve_target(req, &app_dir)?;
    let exe = find_screen_exe(&app_dir).ok_or_else(|| {
        (
            500300,
            format!("未找到 screen 可执行文件（app_dir={}）", app_dir.display()),
        )
    })?;
    let work_dir = entry.work_dir.to_string_lossy().to_string();
    let mut args: Vec<String> = vec!["clis".to_string(), command.clone()];
    match command.as_str() {
        "size" => {
            let size = field_str(req, "size")
                .map(|value| value.trim().to_string())
                .ok_or_else(|| {
                    (
                        400103,
                        "size 命令缺少 size 参数（例如 1280x800）".to_string(),
                    )
                })?;
            if !valid_size(&size) {
                return Err((
                    400103,
                    format!("size 格式应为 宽x高（例如 1280x800）: {size}"),
                ));
            }
            args.push(size);
        }
        "windowed" => {
            if let Some(size) = field_str(req, "size")
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                if !valid_size(size) {
                    return Err((
                        400103,
                        format!("size 格式应为 宽x高（例如 1280x800）: {size}"),
                    ));
                }
                args.push(size.to_string());
            }
        }
        "eval" => {
            let script = field_str(req, "script")
                .or_else(|| field_str(req, "js"))
                .map(str::to_string)
                .ok_or_else(|| (400103, "eval 命令缺少 script 参数".to_string()))?;
            if script.trim().is_empty() {
                return Err((400103, "eval 脚本不能为空".to_string()));
            }
            args.push(script);
        }
        _ => {}
    }
    args.push("--work-dir".to_string());
    args.push(work_dir.clone());
    let output = run_screen(&exe, &args)?;
    let mut data = output_json(&output);
    data["name"] = json!(entry.name);
    data["work_dir"] = json!(work_dir);
    data["command"] = json!(command);
    data["sent"] = json!(output.status.success());
    Ok(data)
}

/// `screen_logs`：读取目标工作目录的 screen 运行日志末尾。
pub fn screen_logs(req: &Value) -> Result<Value, (i32, String)> {
    let app_dir = resolve_app_dir(field_str(req, "app_dir"));
    let entry = resolve_target(req, &app_dir)?;
    let lines = param_u64(req, "lines").unwrap_or(40).clamp(1, 200) as usize;
    let max_bytes = param_u64(req, "max_bytes")
        .unwrap_or(8192)
        .clamp(256, 65_536) as usize;
    let mut data = log_tail(&entry.work_dir, lines, max_bytes);
    data["name"] = json!(entry.name);
    data["work_dir"] = json!(entry.work_dir.to_string_lossy());
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_window_sizes() {
        assert!(valid_size("1280x800"));
        assert!(valid_size("1024X600"));
        assert!(valid_size("960*540"));
        assert!(valid_size("800×600"));
        assert!(!valid_size(""));
        assert!(!valid_size("1280"));
        assert!(!valid_size("0x800"));
        assert!(!valid_size("abcx800"));
        assert!(!valid_size("100x100x100"));
    }

    #[test]
    fn name_matches_strips_screen_suffix() {
        let entry = ScreenEntry {
            name: "yumen98.screen".to_string(),
            work_dir: PathBuf::from("/tmp/yumen98.screen"),
            config: json!({ "file_uuid": "uid-1", "project": "yumen98_screen_web" }),
            description: "玉门98 数字大屏（screen 工作目录）".to_string(),
        };
        assert!(name_matches(&entry, "yumen98"));
        assert!(name_matches(&entry, "yumen98.screen"));
        assert!(name_matches(&entry, "yumen_screen98"));
        assert!(name_matches(&entry, "uid-1"));
        assert!(name_matches(&entry, "玉门98大屏"));
        assert!(!name_matches(&entry, "yumen65"));
    }
}
