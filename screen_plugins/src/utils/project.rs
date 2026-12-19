//! screen 项目源码操作：
//! - `screen_read_source`：读取 screen 对应 web 项目的源文件；
//! - `screen_edit`：按对话指令修改源码，并同步到 `<work-dir>/web/<project>` 触发热刷新；
//! - `screen_publish`：升级版本、重新打包并执行 `dytes publish`。

use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::utils::cjson::clip_text;
use crate::utils::screen;
use crate::utils::workspace;

#[derive(Debug, Clone)]
pub struct ScreenProject {
    pub entry: screen::ScreenEntry,
    pub project: String,
    pub source_dir: PathBuf,
    pub deploy_dir: PathBuf,
}

fn field_str<'a>(req: &'a Value, key: &str) -> Option<&'a str> {
    req.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn field_bool(req: &Value, key: &str) -> bool {
    req.get(key)
        .map(|value| {
            value
                .as_bool()
                .unwrap_or_else(|| matches!(value.as_str(), Some("true" | "1" | "yes" | "on")))
        })
        .unwrap_or(false)
}

fn config_str(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("创建目录失败 {}: {err}", parent.display()))?;
    }
    fs::write(path, content).map_err(|err| format!("写入文件失败 {}: {err}", path.display()))?;
    Ok(true)
}

fn skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "target" | "node_modules" | ".dytes" | "dist" | "build" | ".reasonix"
    )
}

fn find_in_root(root: &Path, project: &str, depth: usize) -> Option<PathBuf> {
    if depth > 2 || !root.is_dir() {
        return None;
    }
    if let Some(manifest) = read_json(&root.join("dytes.json")) {
        if let Some(name) = manifest.get("name").and_then(Value::as_str) {
            if name.eq_ignore_ascii_case(project) {
                return Some(root.to_path_buf());
            }
        }
    }
    let dashed = root.join(project.replace('_', "-"));
    if dashed.is_dir() && dashed.join("dytes.json").is_file() {
        return Some(dashed);
    }
    let underscored = root.join(project);
    if underscored.is_dir() && underscored.join("dytes.json").is_file() {
        return Some(underscored);
    }
    let Ok(entries) = fs::read_dir(root) else {
        return None;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let name = dir
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default();
        if skip_dir(&name) {
            continue;
        }
        if let Some(found) = find_in_root(&dir, project, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn project_roots(entry: &screen::ScreenEntry) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    // 1. screen.json 显式配置优先（project_dir / source_dir / project_path）
    for key in ["project_dir", "source_dir", "project_path", "source"] {
        if let Some(dir) = config_str(&entry.config, key) {
            roots.push(PathBuf::from(dir));
        }
    }
    // 2. 环境变量 SCREEN_PROJECT_ROOTS（多个用 ; 分隔）
    if let Ok(value) = env::var("SCREEN_PROJECT_ROOTS") {
        for part in value.split(';').map(str::trim).filter(|part| !part.is_empty()) {
            roots.push(PathBuf::from(part));
        }
    }
    // 3. 工作目录上级与当前目录（源码与 screen 工作目录相邻的常见布局）
    if let Some(parent) = entry.work_dir.parent() {
        roots.push(parent.to_path_buf());
    }
    if let Ok(cwd) = env::current_dir() {
        roots.push(cwd);
    }
    // 4. 默认源码根目录
    roots.push(PathBuf::from(r"D:\codes\github\funxdata"));
    roots.push(PathBuf::from(r"D:\codes\github\dytescn"));
    let mut seen = Vec::new();
    roots.retain(|root| {
        let key = root.to_string_lossy().to_string();
        if seen.contains(&key) || !root.is_dir() {
            return false;
        }
        seen.push(key);
        true
    });
    roots
}

pub fn find_project_source(entry: &screen::ScreenEntry, project: &str) -> Option<PathBuf> {
    for root in project_roots(entry) {
        if let Some(found) = find_in_root(&root, project, 0) {
            return Some(found);
        }
    }
    None
}

pub fn resolve_project(req: &Value) -> Result<ScreenProject, (i32, String)> {
    let app_dir = screen::resolve_app_dir(field_str(req, "app_dir"));
    let prompt = field_str(req, "prompt")
        .or_else(|| field_str(req, "input"))
        .unwrap_or("");
    let entry = match screen::resolve_target(req, &app_dir) {
        Ok(entry) => entry,
        Err((400103, _)) => screen::find_target_in_text(&app_dir, prompt).ok_or_else(|| {
            (
                400103,
                "缺少目标参数：请提供 work_dir / name / uuid / project / port 之一".to_string(),
            )
        })?,
        Err(err) => return Err(err),
    };
    let project = field_str(req, "project_name")
        .map(str::to_string)
        .or_else(|| config_str(&entry.config, "project"))
        .ok_or_else(|| {
            (
                400103,
                format!(
                    "screen.json 未配置 project 字段：{}",
                    entry.work_dir.display()
                ),
            )
        })?;
    let deploy_dir = entry.work_dir.join("web").join(&project);
    let source_dir = if let Some(dir) = field_str(req, "project_dir")
        .or_else(|| field_str(req, "source_dir"))
        .or_else(|| field_str(req, "source"))
    {
        PathBuf::from(dir)
    } else {
        find_project_source(&entry, &project).ok_or_else(|| {
            (
                404100,
                format!(
                    "未找到项目 {project} 的源码目录（可设置 SCREEN_PROJECT_ROOTS 或传 project_dir）"
                ),
            )
        })?
    };
    Ok(ScreenProject {
        entry,
        project,
        source_dir,
        deploy_dir,
    })
}

fn normalize_file(file: &str) -> String {
    let trimmed = file.trim().trim_start_matches("./").replace('\\', "/");
    match trimmed.to_ascii_lowercase().as_str() {
        "css" | "base" | "base.css" | "base css" => "assets/css/base.css".to_string(),
        "ts" | "app" | "app.ts" | "js" | "app.js" => "src/app.ts".to_string(),
        "videoplayer" | "videoplayer.ts" | "player" => "src/videoplayer.ts".to_string(),
        "html" | "index" | "index.html" | "index.htm" => "index.html".to_string(),
        "manifest" | "dytes" | "dytes.json" => "dytes.json".to_string(),
        "deno" | "deno.json" => "deno.json".to_string(),
        _ => trimmed,
    }
}

/// 安全的相对路径校验：禁止绝对路径与 `..` 越界。
fn safe_rel(rel: &str) -> Option<String> {
    let normalized = rel.trim().replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains(':')
        || normalized
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(normalized)
}

/// 已打包资产名判定：`<anything>_<kind>_<version>.<ext>`。
fn is_packed_asset(name: &str, kind: &str, ext: &str) -> bool {
    name.ends_with(ext) && name.contains(&format!("_{kind}_"))
}

/// 源码文件对应的 screen 部署文件名（screen 只按扁平文件名挂载 js/css）。
fn deployed_rel_for(project: &ScreenProject, source_rel: &str) -> Option<String> {
    let name = Path::new(source_rel)
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let name_lower = name.to_ascii_lowercase();
    if source_rel == "assets/css/base.css" || is_packed_asset(&name, "base", ".css") {
        return Some("base.css".to_string());
    }
    if source_rel == "src/app.ts" || is_packed_asset(&name, "app", ".js") {
        return Some("app.js".to_string());
    }
    if is_packed_asset(&name, "videoplayer", ".js") {
        return Some(name);
    }
    if name_lower == "videoplayer.json" {
        return Some(name);
    }
    if name_lower == "index.html" {
        return Some(name);
    }
    // 其它静态资源按导出映射（dytes.json exports）决定部署名。
    let manifest = read_json(&project.source_dir.join("dytes.json"))?;
    manifest
        .get("exports")
        .and_then(Value::as_object)
        .and_then(|exports| {
            exports.iter().find_map(|(key, value)| {
                if key.trim_start_matches("./") == source_rel {
                    Some(target_of(value))
                } else {
                    None
                }
            })
        })
}

fn target_of(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            value
                .get("file")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn packed_asset_files(source_dir: &Path, extension: &str, marker: &str) -> Vec<PathBuf> {
    let assets = source_dir.join("assets");
    let Ok(entries) = fs::read_dir(&assets) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_default();
            path.is_file() && name.ends_with(extension) && name.contains(marker)
        })
        .collect();
    files.sort();
    files
}

/// 项目是否提供统一构建脚本（scripts/build.ts 或 deno.json 的 build/sync 任务）。
pub(crate) fn project_has_build(project: &ScreenProject) -> bool {
    let dir = &project.source_dir;
    if dir.join("scripts/build.ts").is_file() {
        return true;
    }
    read_json(&dir.join("deno.json"))
        .and_then(|deno| {
            deno.get("tasks")
                .and_then(Value::as_object)
                .map(|tasks| tasks.contains_key("sync") || tasks.contains_key("build"))
        })
        .unwrap_or(false)
}

fn run_deno(project: &ScreenProject, args: &[String]) -> Result<Value, String> {
    let deno = find_deno();
    let output = Command::new(&deno)
        .args(args)
        .current_dir(&project.source_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("执行 deno {} 失败: {err}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok(json!({
        "command": format!("deno {}", args.join(" ")),
        "exit_code": output.status.code(),
        "success": output.status.success(),
        "stdout": clip_text(stdout.trim(), 3000),
        "stderr": clip_text(stderr.trim(), 1500),
    }))
}

/// 更新 screen 工作目录 `<work_dir>/dytes.json` 的 `dependencies-web[project]`。
///
/// screen 运行时读取工作目录 `dytes.json` 的 `dependencies-web` 定位项目，并扫描
/// `web/<project>/` 下的 `.js`/`.css` 资产生成 `web/index.html`（不读 dytes.lock）。
fn sync_work_manifest(project: &ScreenProject, version: &str) -> Result<PathBuf, String> {
    let path = project.entry.work_dir.join("dytes.json");
    let mut manifest = read_json(&path).unwrap_or_else(|| {
        json!({
            "name": project.entry.name.trim_end_matches(".screen"),
            "type": "app",
            "version": "0.1.0",
            "description": format!("{}（screen 工作目录）", project.entry.name),
        })
    });
    let Some(object) = manifest.as_object_mut() else {
        return Err(format!("{} 不是 JSON 对象", path.display()));
    };
    let deps = object
        .entry("dependencies-web".to_string())
        .or_insert_with(|| json!({}));
    if !deps.is_object() {
        *deps = json!({});
    }
    if deps.get(&project.project).and_then(Value::as_str) == Some(version) {
        return Ok(path);
    }
    deps[project.project.as_str()] = json!(version);
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&manifest).unwrap_or_default()
    );
    write_if_changed(&path, &text)?;
    Ok(path)
}

/// 读取源码项目 dytes.json 的版本号。
fn source_version(project: &ScreenProject) -> String {
    read_json(&project.source_dir.join("dytes.json"))
        .and_then(|manifest| {
            manifest
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "0.0.0".to_string())
}

/// 旧项目（无统一构建脚本）的同步：按 dytes.json exports 复制到部署目录并更新 dytes.lock。
fn legacy_sync(project: &ScreenProject) -> Result<Value, String> {
    let manifest = read_json(&project.source_dir.join("dytes.json"))
        .ok_or_else(|| format!("读取 {} 失败", project.source_dir.join("dytes.json").display()))?;
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0.0.0")
        .to_string();
    let exports = manifest
        .get("exports")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    fs::create_dir_all(&project.deploy_dir)
        .map_err(|err| format!("创建部署目录失败 {}: {err}", project.deploy_dir.display()))?;
    let mut synced: Vec<String> = Vec::new();
    let mut loader: Vec<Value> = Vec::new();
    for (key, value) in &exports {
        let source_rel = key.trim_start_matches("./").to_string();
        let target = target_of(value);
        if target.is_empty() {
            continue;
        }
        loader.push(json!([key, target]));
        let source = project.source_dir.join(&source_rel);
        if !source.is_file() {
            continue;
        }
        let dest = project.deploy_dir.join(&target);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("创建目录失败 {}: {err}", parent.display()))?;
        }
        fs::copy(&source, &dest)
            .map_err(|err| format!("复制 {} 失败: {err}", dest.display()))?;
        synced.push(dest.to_string_lossy().to_string());
    }

    // 更新 <work_dir>/dytes.lock 中当前项目的 loader/version（dytes 安装器/兼容保留）
    let lock_path = project.entry.work_dir.join("dytes.lock");
    let mut lock = read_json(&lock_path).unwrap_or_else(|| json!({"package": []}));
    if !lock.get("package").map(Value::is_array).unwrap_or(false) {
        lock["package"] = json!([]);
    }
    let uuid = manifest.get("uuid").cloned().unwrap_or(Value::Null);
    let package = json!({
        "name": project.project,
        "uuid": uuid,
        "version": version,
        "declared": version,
        "type": "web",
        "loader": loader,
    });
    let mut replaced = false;
    if let Some(items) = lock.get_mut("package").and_then(Value::as_array_mut) {
        for item in items.iter_mut() {
            if item.get("name").and_then(Value::as_str) == Some(project.project.as_str()) {
                *item = package.clone();
                replaced = true;
                break;
            }
        }
        if !replaced {
            items.push(package);
        }
    }
    write_if_changed(&lock_path, &format!("{}\n", serde_json::to_string_pretty(&lock).unwrap_or_default()))
        .map_err(|err| format!("写入 {} 失败: {err}", lock_path.display()))?;
    let manifest_path = sync_work_manifest(project, &version)?;

    Ok(json!({
        "mode": "legacy-copy",
        "success": true,
        "version": version,
        "synced_files": synced,
        "lock": lock_path.to_string_lossy(),
        "work_manifest": manifest_path.to_string_lossy(),
    }))
}

/// 快速同步：优先调用项目统一构建脚本（`scripts/build.ts --sync` / `deno task sync`），
/// 没有构建脚本时退回按 exports 直接复制部署文件。
pub(crate) fn project_sync(project: &ScreenProject, skip_pack: bool) -> Result<Value, String> {
    let work_dir = project.entry.work_dir.to_string_lossy().to_string();
    let build_script = project.source_dir.join("scripts/build.ts");
    let result: Value = if build_script.is_file() {
        let mut args: Vec<String> = vec![
            "run".to_string(),
            "-A".to_string(),
            "scripts/build.ts".to_string(),
        ];
        if skip_pack {
            args.push("--skip-pack".to_string());
        }
        args.push("--sync".to_string());
        args.push("--work-dir".to_string());
        args.push(work_dir);
        let mut info = run_deno(project, &args)?;
        info["mode"] = json!("build-script");
        info
    } else {
        let tasks = read_json(&project.source_dir.join("deno.json"))
            .and_then(|deno| deno.get("tasks").cloned())
            .and_then(|tasks| tasks.as_object().cloned())
            .unwrap_or_default();
        if tasks.contains_key("sync") {
            let args = vec![
                "task".to_string(),
                "sync".to_string(),
                "--work-dir".to_string(),
                work_dir,
            ];
            let mut info = run_deno(project, &args)?;
            info["mode"] = json!("deno-task-sync");
            info
        } else if tasks.contains_key("build") && !skip_pack {
            let args = vec!["task".to_string(), "build".to_string()];
            run_deno(project, &args)?;
            let mut info = legacy_sync(project)?;
            info["mode"] = json!("deno-task-build+legacy-copy");
            info
        } else {
            legacy_sync(project)?
        }
    };
    if result.get("success").and_then(Value::as_bool) == Some(false) {
        let stderr = result
            .get("stderr")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        return Err(format!(
            "同步失败（{}）: {}",
            result
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("sync"),
            clip_text(stderr.trim(), 400)
        ));
    }
    // 兜底：旧项目/自定义任务可能不更新工作目录 dytes.json，这里确保 dependencies-web 同步到当前版本
    let version = source_version(project);
    if let Ok(manifest_path) = sync_work_manifest(project, &version) {
        if result.get("work_manifest").is_none() {
            let mut patched = result.clone();
            patched["work_manifest"] = json!(manifest_path.to_string_lossy());
            return Ok(patched);
        }
    }
    Ok(result)
}

/// `screen_sync`：把源码打包并快速同步到 screen 部署目录（更新工作目录 dytes.json 的 dependencies-web 与 dytes.lock）。
pub fn screen_sync(req: &Value) -> Result<Value, (i32, String)> {
    let project = resolve_project(req)?;
    let skip_pack = field_bool(req, "skip_pack");
    let sync = project_sync(&project, skip_pack).map_err(|err| (500100, err))?;
    let workspace = workspace::notify_upgrade(&project, "sync", None, None);
    Ok(json!({
        "screen": project.entry.name,
        "work_dir": project.entry.work_dir.to_string_lossy(),
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "deploy_dir": project.deploy_dir.to_string_lossy(),
        "build_script": project_has_build(&project),
        "sync": sync,
        "workspace": workspace,
        "live_reload": "部署文件写入后 screen 的 web_watch 会自动刷新页面",
    }))
}

/// 读取 screen 对应 web 项目的源文件（默认 `assets/css/base.css`）。
pub fn screen_read_source(req: &Value) -> Result<Value, (i32, String)> {
    let project = resolve_project(req)?;
    let mut files = Vec::new();
    for rel in [
        "assets/css/base.css",
        "src/app.ts",
        "src/videoplayer.ts",
        "index.html",
        "dytes.json",
        "deno.json",
    ] {
        if project.source_dir.join(rel).is_file() {
            files.push(rel.to_string());
        }
    }
    for path in packed_asset_files(&project.source_dir, ".css", "_base_")
        .into_iter()
        .chain(packed_asset_files(&project.source_dir, ".js", "_app_"))
        .chain(packed_asset_files(
            &project.source_dir,
            ".js",
            "_videoplayer_",
        ))
    {
        if let Some(name) = path.file_name() {
            let rel = format!("assets/{}", name.to_string_lossy());
            if !files.contains(&rel) {
                files.push(rel);
            }
        }
    }

    let selected = field_str(req, "file")
        .map(normalize_file)
        .unwrap_or_else(|| "assets/css/base.css".to_string());
    let max_chars = req
        .get("max_chars")
        .and_then(Value::as_u64)
        .unwrap_or(12_000)
        .clamp(500, 60_000) as usize;
    let source_path = project.source_dir.join(&selected);
    let deploy_rel = deployed_rel_for(&project, &selected);
    let deploy_path = deploy_rel.as_ref().map(|rel| project.deploy_dir.join(rel));

    let source_content = fs::read_to_string(&source_path).ok();
    let deploy_content = deploy_path
        .as_ref()
        .and_then(|path| fs::read_to_string(path).ok());

    Ok(json!({
        "screen": project.entry.name,
        "work_dir": project.entry.work_dir.to_string_lossy(),
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "deploy_dir": project.deploy_dir.to_string_lossy(),
        "files": files,
        "file": selected,
        "source_exists": source_content.is_some(),
        "content": source_content
            .map(|content| clip_text(&content, max_chars))
            .unwrap_or_default(),
        "deployed_path": deploy_path.as_ref().map(|path| path.to_string_lossy().to_string()),
        "deployed_exists": deploy_content.is_some(),
        "deployed_content": deploy_content
            .map(|content| clip_text(&content, max_chars))
            .unwrap_or_default(),
    }))
}

fn upsert_block(content: &str, key: &str, body: &str) -> String {
    let begin = format!("/* screen_plugins:begin {key} */");
    let end = format!("/* screen_plugins:end {key} */");
    let block = format!("{begin}\n{}\n{end}", body.trim());
    if let (Some(start), Some(end_index)) = (content.find(&begin), content.find(&end)) {
        if end_index > start {
            let mut out = String::new();
            out.push_str(&content[..start]);
            out.push_str(&block);
            out.push_str(&content[end_index + end.len()..]);
            return out;
        }
    }
    let mut out = content.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&block);
    out.push('\n');
    out
}

fn apply_css_block(
    project: &ScreenProject,
    key: &str,
    css: &str,
    changed_files: &mut Vec<String>,
) -> Result<(), (i32, String)> {
    let source_css = project.source_dir.join("assets/css/base.css");
    let existing = fs::read_to_string(&source_css).unwrap_or_default();
    let updated = upsert_block(&existing, key, css);
    if write_if_changed(&source_css, &updated).map_err(|err| (500100, err))? {
        changed_files.push(source_css.to_string_lossy().to_string());
    }

    // 有统一构建脚本时只改源码，由 build/sync 重新打包并同步部署目录；
    // 旧项目没有构建脚本时才退回到直接改写打包产物与部署文件。
    if !project_has_build(project) {
        let mut targets: Vec<PathBuf> = packed_asset_files(&project.source_dir, ".css", "_base_");
        targets.push(project.deploy_dir.join("base.css"));
        for path in targets {
            if !path.is_file() {
                continue;
            }
            let old = fs::read_to_string(&path).unwrap_or_default();
            let updated = upsert_block(&old, key, css);
            if write_if_changed(&path, &updated).map_err(|err| (500100, err))? {
                changed_files.push(path.to_string_lossy().to_string());
            }
        }
    }
    Ok(())
}

fn replace_in_file(path: &Path, old: &str, new: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let content =
        fs::read_to_string(path).map_err(|err| format!("读取 {} 失败: {err}", path.display()))?;
    if !content.contains(old) {
        return Ok(false);
    }
    let updated = content.replace(old, new);
    write_if_changed(path, &updated)
}

fn apply_title(
    project: &ScreenProject,
    old_value: &str,
    new_value: &str,
) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    let mut targets = vec![project.source_dir.join("src/app.ts")];
    if !project_has_build(project) {
        targets.push(project.deploy_dir.join("app.js"));
        targets.extend(packed_asset_files(&project.source_dir, ".js", "_app_"));
        targets.extend(packed_asset_files(
            &project.source_dir,
            ".js",
            "_videoplayer_",
        ));
    }
    for path in targets {
        if replace_in_file(&path, old_value, new_value)? {
            changed.push(path.to_string_lossy().to_string());
        }
    }
    Ok(changed)
}

fn apply_text_replace(
    project: &ScreenProject,
    file: Option<&str>,
    old: &str,
    new: &str,
) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    let mut targets: Vec<PathBuf> = Vec::new();
    let has_build = project_has_build(project);
    if let Some(file) = file {
        let rel = normalize_file(file);
        let source_path = project.source_dir.join(&rel);
        targets.push(source_path.clone());
        if !has_build {
            if let Some(deploy_rel) = deployed_rel_for(project, &rel) {
                targets.push(project.deploy_dir.join(deploy_rel));
            }
            if rel == "assets/css/base.css" {
                targets.extend(packed_asset_files(&project.source_dir, ".css", "_base_"));
            } else if rel == "src/app.ts" {
                targets.extend(packed_asset_files(&project.source_dir, ".js", "_app_"));
            }
        }
    } else {
        targets.push(project.source_dir.join("src/app.ts"));
        targets.push(project.source_dir.join("assets/css/base.css"));
        targets.push(project.source_dir.join("index.html"));
        if !has_build {
            targets.extend([
                project.deploy_dir.join("app.js"),
                project.deploy_dir.join("base.css"),
            ]);
            targets.extend(packed_asset_files(&project.source_dir, ".js", "_app_"));
            targets.extend(packed_asset_files(&project.source_dir, ".css", "_base_"));
        }
    }
    for path in targets {
        if replace_in_file(&path, old, new)? {
            let name = path.to_string_lossy().to_string();
            if !changed.contains(&name) {
                changed.push(name);
            }
        }
    }
    Ok(changed)
}

fn normalize_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let color = match lower.as_str() {
        "黑" | "黑色" | "black" => "#000000",
        "白" | "白色" | "white" => "#ffffff",
        "蓝" | "蓝色" | "深蓝" | "深蓝色" | "blue" => "#07111f",
        "浅蓝" | "浅蓝色" | "淡蓝" => "#123b6b",
        "红" | "红色" | "中国红" | "red" => "#4a0b0b",
        "深红" | "深红色" => "#2a0808",
        "绿" | "绿色" | "green" => "#0a2a1a",
        "紫" | "紫色" | "purple" => "#24103a",
        "灰" | "灰色" | "深灰" | "gray" | "grey" => "#1a1a1a",
        "金" | "金色" | "黄" | "黄色" | "gold" | "yellow" => "#3a2a08",
        "暖色调" | "暖色" | "暖橙" | "主题色" | "logo主题色" | "logo 主题色"
        | "logo的颜色" | "logo 的颜色" | "橙色" | "橙" => "#FF8C42",
        _ => trimmed,
    };
    let valid = color.starts_with('#')
        || color.starts_with("rgb(")
        || color.starts_with("rgba(")
        || color.starts_with("hsl(");
    if !valid || color.len() > 64 || color.contains([';', '{', '}']) {
        return None;
    }
    Some(color.to_string())
}

pub(crate) fn apply_css_ops(
    project: &ScreenProject,
    ops: &[Value],
    req: &Value,
    changed_files: &mut Vec<String>,
) -> Result<Vec<String>, (i32, String)> {
    let mut applied = Vec::new();
    for op in ops {
        let kind = op
            .get("kind")
            .or_else(|| op.get("op"))
            .or_else(|| op.get("preset"))
            .and_then(Value::as_str)
            .or_else(|| op.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if kind.is_empty() {
            continue;
        }
        match kind.as_str() {
            "remove_borders" | "borderless" | "去掉边框" | "去除边框" | "去边框" | "去背景边框" =>
            {
                let css = r#"
.stage-panel,
.list-panel {
  background: transparent;
  border: none;
  border-radius: 0;
  box-shadow: none;
  padding: 0;
}
.video-stage {
  border: none;
  border-radius: 10px;
}
"#;
                apply_css_block(project, "remove_borders", css, changed_files)?;
                applied.push("remove_borders".to_string());
            }
            "minimal_layout" | "minimal" | "only_video_list" | "精简布局" | "只保留视频和列表" =>
            {
                let css = r#"
.content {
  grid-template-columns: minmax(0, 1fr) var(--screen-list-width, 260px);
  gap: 14px;
  padding: 14px;
  min-height: 100vh;
}
.stage-panel,
.list-panel {
  background: transparent;
  border: none;
  border-radius: 0;
  box-shadow: none;
}
.stage-panel {
  padding: 0;
}
.panel-head,
.video-status {
  display: none;
}
.video-stage {
  border: none;
  border-radius: 10px;
  min-height: 0;
  height: 100%;
}
.list-panel {
  padding: 0 4px 0 0;
}
.list-panel h2 {
  margin-bottom: 8px;
  font-size: 13px;
}
.video-list {
  gap: 8px;
}
.video-item {
  padding: 10px;
  gap: 8px;
}
.video-no {
  width: 28px;
  height: 28px;
  font-size: 12px;
}
"#;
                apply_css_block(project, "minimal_layout", css, changed_files)?;
                applied.push("minimal_layout".to_string());
            }
            "narrow_list" | "list_width" | "列表变窄" | "列表宽度" => {
                let width = op
                    .get("width")
                    .and_then(Value::as_u64)
                    .or_else(|| req.get("width").and_then(Value::as_u64))
                    .or_else(|| {
                        op.get("width")
                            .and_then(Value::as_str)
                            .and_then(|value| value.parse().ok())
                    })
                    .unwrap_or(260)
                    .clamp(120, 800);
                let css = format!(
                    ":root {{ --screen-list-width: {width}px; }}\n.content {{ grid-template-columns: minmax(0, 1fr) var(--screen-list-width, {width}px); }}"
                );
                apply_css_block(project, "list_width", &css, changed_files)?;
                applied.push(format!("list_width:{width}"));
            }
            "hide_header" | "隐藏标题栏" | "隐藏头部" | "去掉标题栏" => {
                let css = ".panel-head, .video-status { display: none; }";
                apply_css_block(project, "hide_header", css, changed_files)?;
                applied.push("hide_header".to_string());
            }
            "show_header" | "显示标题栏" | "显示头部" => {
                let css = ".panel-head { display: flex; } .video-status { display: block; }";
                apply_css_block(project, "show_header", css, changed_files)?;
                applied.push("show_header".to_string());
            }
            "background_color" | "set_background" | "背景颜色" | "修改背景色" => {
                let raw = op
                    .get("color")
                    .and_then(Value::as_str)
                    .or_else(|| req.get("color").and_then(Value::as_str))
                    .unwrap_or("");
                let Some(color) = normalize_color(raw) else {
                    return Err((400103, format!("无法识别的背景颜色: {raw}")));
                };
                let css = format!(
                    ":root {{ --bg: {color}; }}\nbody {{ background: radial-gradient(1100px 560px at 8% -12%, rgba(255, 255, 255, 0.16), transparent 62%), radial-gradient(900px 520px at 100% 0%, rgba(255, 255, 255, 0.10), transparent 58%), {color}; }}"
                );
                apply_css_block(project, "background_color", &css, changed_files)?;
                applied.push(format!("background_color:{color}"));
            }
            "set_title" | "标题" => {
                let value = op
                    .get("value")
                    .and_then(Value::as_str)
                    .or_else(|| req.get("value").and_then(Value::as_str))
                    .unwrap_or("");
                if value.trim().is_empty() {
                    return Err((400103, "set_title 需要 value".to_string()));
                }
                let changed =
                    apply_title(project, "工艺演示视频", value).map_err(|err| (500100, err))?;
                changed_files.extend(changed);
                applied.push(format!("set_title:{value}"));
            }
            "set_list_title" | "列表标题" => {
                let value = op
                    .get("value")
                    .and_then(Value::as_str)
                    .or_else(|| req.get("value").and_then(Value::as_str))
                    .unwrap_or("");
                if value.trim().is_empty() {
                    return Err((400103, "set_list_title 需要 value".to_string()));
                }
                let changed =
                    apply_title(project, "播放列表", value).map_err(|err| (500100, err))?;
                changed_files.extend(changed);
                applied.push(format!("set_list_title:{value}"));
            }
            "replace_text" | "replace" => {
                let file = op
                    .get("file")
                    .and_then(Value::as_str)
                    .or_else(|| field_str(req, "file"));
                let old = op
                    .get("old")
                    .and_then(Value::as_str)
                    .or_else(|| field_str(req, "old"));
                let new = op
                    .get("new")
                    .and_then(Value::as_str)
                    .or_else(|| field_str(req, "new"));
                let (Some(old), Some(new)) = (old, new) else {
                    return Err((400103, "replace_text 需要 old 与 new".to_string()));
                };
                let changed =
                    apply_text_replace(project, file, old, new).map_err(|err| (500100, err))?;
                changed_files.extend(changed);
                applied.push("replace_text".to_string());
            }
            "write_file" | "set_content" | "save_file" | "写文件" | "写入文件" => {
                let file = op
                    .get("file")
                    .and_then(Value::as_str)
                    .or_else(|| field_str(req, "file"))
                    .ok_or_else(|| (400103, "write_file 需要 file".to_string()))?;
                let content = op
                    .get("content")
                    .and_then(Value::as_str)
                    .or_else(|| op.get("value").and_then(Value::as_str))
                    .or_else(|| field_str(req, "content"))
                    .or_else(|| field_str(req, "value"))
                    .ok_or_else(|| (400103, "write_file 需要 content".to_string()))?;
                let rel = safe_rel(&normalize_file(file))
                    .ok_or_else(|| (400103, format!("非法文件路径: {file}")))?;
                let path = project.source_dir.join(&rel);
                if write_if_changed(&path, content).map_err(|err| (500100, err))? {
                    changed_files.push(path.to_string_lossy().to_string());
                }
                if !project_has_build(project) {
                    if let Some(deploy_rel) = deployed_rel_for(project, &rel) {
                        let deploy_path = project.deploy_dir.join(deploy_rel);
                        if write_if_changed(&deploy_path, content).map_err(|err| (500100, err))? {
                            changed_files.push(deploy_path.to_string_lossy().to_string());
                        }
                    } else if is_packed_asset(
                        Path::new(&rel)
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_default()
                            .as_str(),
                        "base",
                        ".css",
                    ) {
                        let deploy_path = project.deploy_dir.join("base.css");
                        if write_if_changed(&deploy_path, content).map_err(|err| (500100, err))?
                        {
                            changed_files.push(deploy_path.to_string_lossy().to_string());
                        }
                    }
                }
                applied.push(format!("write_file:{rel}"));
            }
            other => {
                return Err((400103, format!("不支持的修改操作: {other}")));
            }
        }
    }
    Ok(applied)
}

/// `screen_edit`：按预设或替换操作修改源码，并同步部署文件触发 screen 自动刷新。
pub fn screen_edit(req: &Value) -> Result<Value, (i32, String)> {
    let project = resolve_project(req)?;
    let mut ops: Vec<Value> = Vec::new();
    if let Some(array) = req.get("ops").and_then(Value::as_array) {
        ops.extend(array.iter().cloned());
    }
    if ops.is_empty() {
        if let Some(value) = req
            .get("preset")
            .or_else(|| req.get("op"))
            .or_else(|| req.get("kind"))
        {
            let mut op = json!({});
            match value {
                Value::String(name) => op["kind"] = json!(name),
                Value::Object(_) => op = value.clone(),
                _ => {}
            }
            if let Some(width) = req.get("width") {
                op["width"] = width.clone();
            }
            if let Some(color) = req.get("color") {
                op["color"] = color.clone();
            }
            if let Some(value) = req.get("value") {
                op["value"] = value.clone();
            }
            if ops.is_empty() && op.get("kind").is_some() {
                ops.push(op);
            }
        }
    }
    if ops.is_empty() && field_str(req, "old").is_some() {
        ops.push(json!({
            "kind": "replace_text",
            "file": req.get("file").cloned().unwrap_or(Value::Null),
            "old": req.get("old").cloned().unwrap_or(Value::Null),
            "new": req.get("new").cloned().unwrap_or(Value::Null),
        }));
    }
    if ops.is_empty() {
        return Err((
            400103,
            "缺少修改操作：请提供 ops / preset，或 old+new".to_string(),
        ));
    }
    let mut changed_files = Vec::new();
    let applied = apply_css_ops(&project, &ops, req, &mut changed_files)?;
    let has_build = project_has_build(&project);
    let mut sync_info = Value::Null;
    if has_build && !field_bool(req, "skip_sync") {
        let skip_pack = field_bool(req, "skip_pack");
        sync_info = project_sync(&project, skip_pack).map_err(|err| {
            (
                500100,
                format!("源码已修改，但构建同步失败：{err}"),
            )
        })?;
    }
    let workspace = workspace::notify_upgrade(&project, "edit", None, None);
    Ok(json!({
        "screen": project.entry.name,
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "deploy_dir": project.deploy_dir.to_string_lossy(),
        "applied": applied,
        "changed_files": changed_files,
        "build_script": has_build,
        "sync": sync_info,
        "workspace": workspace,
        "live_reload": if has_build {
            "已通过项目构建脚本重新打包并同步部署目录，screen 监听 web 变动会自动刷新页面"
        } else {
            "screen 监听 <work-dir>/web 下代码文件变动，部署文件写入后会自动刷新页面"
        },
    }))
}

fn find_executable(name: &str, env_key: &str, extra: &[&str]) -> PathBuf {
    if let Ok(value) = env::var(env_key) {
        let path = PathBuf::from(value.trim());
        if path.is_file() {
            return path;
        }
    }
    if let Ok(value) = env::var("PATH") {
        for part in env::split_paths(&value) {
            for candidate in [name.to_string(), format!("{name}.exe")] {
                let path = part.join(&candidate);
                if path.is_file() {
                    return path;
                }
            }
        }
    }
    for candidate in extra {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from(name)
}

fn find_deno() -> PathBuf {
    let home = env::var("USERPROFILE").unwrap_or_default();
    let extra = [
        format!(r"{home}\.deno\bin\deno.exe"),
        format!(r"{home}\.deno\bin\deno"),
    ];
    let refs: Vec<&str> = extra.iter().map(String::as_str).collect();
    find_executable("deno", "DENO_EXE", &refs)
}

fn find_dytes() -> PathBuf {
    let local = env::var("LOCALAPPDATA").unwrap_or_default();
    let extra = [format!(r"{local}\dytes\bin\dytes.exe")];
    let refs: Vec<&str> = extra.iter().map(String::as_str).collect();
    find_executable("dytes", "DYTES_EXE", &refs)
}

fn bump_version(version: &str, bump: &str) -> Result<String, String> {
    let parts: Vec<u64> = version
        .trim()
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect();
    if parts.is_empty() {
        return Err(format!("版本号不合法: {version}"));
    }
    let mut major = parts[0];
    let mut minor = parts.get(1).copied().unwrap_or(0);
    let mut patch = parts.get(2).copied().unwrap_or(0);
    match bump.to_ascii_lowercase().as_str() {
        "major" => {
            major += 1;
            minor = 0;
            patch = 0;
        }
        "minor" => {
            minor += 1;
            patch = 0;
        }
        _ => patch += 1,
    }
    Ok(format!("{major}.{minor}.{patch}"))
}

fn replace_version_text(path: &Path, replacements: &[(&str, &str)]) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let text =
        fs::read_to_string(path).map_err(|err| format!("读取 {} 失败: {err}", path.display()))?;
    let mut out = text;
    for (old, new) in replacements {
        out = out.replace(old, new);
    }
    if out == fs::read_to_string(path).unwrap_or_default() {
        return Ok(false);
    }
    write_if_changed(path, &out)
}

/// 更新 JSON 文件中的 version 字段（保留其它内容）。
fn update_manifest_version(path: &Path, new_version: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let mut value = read_json(path).ok_or_else(|| format!("解析 {} 失败", path.display()))?;
    let Some(object) = value.as_object_mut() else {
        return Ok(false);
    };
    if object.get("version").and_then(Value::as_str) == Some(new_version) {
        return Ok(false);
    }
    object.insert("version".to_string(), json!(new_version));
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&value).unwrap_or_default()
    );
    write_if_changed(path, &text)
}

/// `screen_publish`：升级版本、重新打包并执行 `dytes publish`。
///
/// 有统一构建脚本（`scripts/build.ts` / `deno task build`）的项目由脚本维护导出与哈希，
/// 这里只改版本号后调用构建；旧项目退回逐个 `deno task pack` 并做版本文本替换。
pub fn screen_publish(req: &Value) -> Result<Value, (i32, String)> {
    let project = resolve_project(req)?;
    let manifest_path = project.source_dir.join("dytes.json");
    let deno_json_path = project.source_dir.join("deno.json");
    let manifest = read_json(&manifest_path)
        .ok_or_else(|| (500100, format!("读取 {} 失败", manifest_path.display())))?;
    let old_version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0.0.0")
        .to_string();
    let new_version = field_str(req, "version")
        .map(str::to_string)
        .unwrap_or_else(|| {
            bump_version(&old_version, field_str(req, "bump").unwrap_or("patch"))
                .unwrap_or_else(|_| old_version.clone())
        });
    let old_us = old_version.replace('.', "_");
    let new_us = new_version.replace('.', "_");
    let dry_run = field_bool(req, "dry_run");
    let has_build = project_has_build(&project);
    let mut changed_files: Vec<String> = Vec::new();

    if !dry_run {
        for path in [&manifest_path, &deno_json_path] {
            if update_manifest_version(path, &new_version).map_err(|err| (500100, err))? {
                changed_files.push(path.to_string_lossy().to_string());
            }
        }
        if !has_build {
            // 旧项目：源码/配置里硬编码的版本串一起替换
            let pairs: [(&str, &str); 1] = [(&format!("_{old_us}"), &format!("_{new_us}"))];
            let replace_pairs = [
                (
                    format!("videoplayer_{old_us}.js"),
                    format!("videoplayer_{new_us}.js"),
                ),
                (
                    format!("let version = \"{old_us}\";"),
                    format!("let version = \"{new_us}\";"),
                ),
            ];
            let refs: Vec<(&str, &str)> = replace_pairs
                .iter()
                .map(|(old, new)| (old.as_str(), new.as_str()))
                .collect();
            for path in [
                project.source_dir.join("assets/videoplayer.json"),
                project.source_dir.join("src/app.ts"),
                project.source_dir.join("dev_server.ts"),
            ] {
                let mut changed = false;
                if let Ok(true) = replace_version_text(&path, &pairs) {
                    changed = true;
                }
                if let Ok(true) = replace_version_text(&path, &refs) {
                    changed = true;
                }
                if changed {
                    let name = path.to_string_lossy().to_string();
                    if !changed_files.contains(&name) {
                        changed_files.push(name);
                    }
                }
            }
        }
    }

    let deno = find_deno();
    let mut pack_outputs = Vec::new();
    if !dry_run {
        if has_build {
            let args: Vec<String> = vec!["task".to_string(), "build".to_string()];
            let info = run_deno(&project, &args).map_err(|err| (500100, err))?;
            let success = info
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            pack_outputs.push(json!({
                "entry": "deno task build",
                "exit_code": info.get("exit_code").cloned().unwrap_or(Value::Null),
                "success": success,
                "stdout": info.get("stdout").cloned().unwrap_or(Value::Null),
                "stderr": info.get("stderr").cloned().unwrap_or(Value::Null),
            }));
            if !success {
                let stderr = info
                    .get("stderr")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                return Err((
                    500100,
                    format!("deno task build 失败: {}", clip_text(stderr.trim(), 500)),
                ));
            }
        } else {
            for entry in ["src/videoplayer.ts", "src/app.ts", "assets/css/base.css"] {
                let output = Command::new(&deno)
                    .args(["task", "pack", entry])
                    .current_dir(&project.source_dir)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()
                    .map_err(|err| (500100, format!("执行 deno task pack {entry} 失败: {err}")))?;
                let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                pack_outputs.push(json!({
                    "entry": entry,
                    "exit_code": output.status.code(),
                    "success": output.status.success(),
                    "stdout": clip_text(stdout.trim(), 2000),
                    "stderr": clip_text(stderr.trim(), 2000),
                }));
                if !output.status.success() {
                    return Err((
                        500100,
                        format!(
                            "deno task pack {entry} 失败: {}",
                            clip_text(stderr.trim(), 500)
                        ),
                    ));
                }
            }
        }
    }

    let dytes = find_dytes();
    let mut args: Vec<String> = vec![
        "publish".to_string(),
        "--dir".to_string(),
        project.source_dir.to_string_lossy().to_string(),
    ];
    if dry_run {
        args.push("--dry-run".to_string());
    }
    if field_bool(req, "force") {
        args.push("--force".to_string());
    }
    let output = Command::new(&dytes)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| (500100, format!("执行 dytes publish 失败: {err}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    // 发布成功后把新产物同步到当前 screen 部署目录并更新 dytes.lock（触发热刷新）。
    let mut synced: Vec<String> = Vec::new();
    let mut sync_info = Value::Null;
    if !dry_run && output.status.success() {
        match project_sync(&project, true) {
            Ok(info) => {
                if let Some(list) = info.get("synced_files").and_then(Value::as_array) {
                    synced = list
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                }
                if synced.is_empty() {
                    for rel in [
                        "base.css".to_string(),
                        "app.js".to_string(),
                        format!("videoplayer_{new_us}.js"),
                    ] {
                        let deploy = project.deploy_dir.join(&rel);
                        if deploy.is_file() {
                            synced.push(deploy.to_string_lossy().to_string());
                        }
                    }
                }
                sync_info = info;
            }
            Err(err) => {
                // 发布已成功，同步失败不回滚，只记录信息。
                sync_info = json!({"success": false, "error": err});
            }
        }
    }

    let workspace = if !dry_run && output.status.success() {
        workspace::notify_upgrade(
            &project,
            "publish",
            Some(new_version.as_str()),
            Some(&format!(
                "发布 screen 项目 {} 版本 {}",
                project.project, new_version
            )),
        )
    } else {
        Value::Null
    };

    Ok(json!({
        "screen": project.entry.name,
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "deploy_dir": project.deploy_dir.to_string_lossy(),
        "dry_run": dry_run,
        "old_version": old_version,
        "new_version": new_version,
        "changed_files": changed_files,
        "build_script": has_build,
        "pack": pack_outputs,
        "publish": {
            "exit_code": output.status.code(),
            "success": output.status.success(),
            "stdout": clip_text(stdout.trim(), 6000),
            "stderr": clip_text(stderr.trim(), 2000),
        },
        "sync": sync_info,
        "synced_deploy_files": synced,
        "workspace": workspace,
    }))
}
