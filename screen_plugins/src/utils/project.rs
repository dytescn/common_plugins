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

fn project_roots() -> Vec<PathBuf> {
    if let Ok(value) = env::var("SCREEN_PROJECT_ROOTS") {
        let roots: Vec<PathBuf> = value
            .split(';')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(PathBuf::from)
            .collect();
        if !roots.is_empty() {
            return roots;
        }
    }
    vec![
        PathBuf::from(r"D:\codes\github\funxdata"),
        PathBuf::from(r"D:\codes\github\dytescn"),
    ]
}

pub fn find_project_source(entry: &screen::ScreenEntry, project: &str) -> Option<PathBuf> {
    for root in project_roots() {
        if let Some(found) = find_in_root(&root, project, 0) {
            return Some(found);
        }
    }
    // 兼容工作目录相邻的源码目录。
    if let Some(parent) = entry.work_dir.parent() {
        if let Some(found) = find_in_root(parent, project, 0) {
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
        "css" | "base" | "base.css" => "assets/css/base.css".to_string(),
        "ts" | "app" | "app.ts" => "src/app.ts".to_string(),
        "html" | "index" | "index.html" => "index.html".to_string(),
        "manifest" | "dytes" | "dytes.json" => "dytes.json".to_string(),
        "deno" | "deno.json" => "deno.json".to_string(),
        _ => trimmed,
    }
}

fn deployed_rel_for(source_rel: &str) -> Option<String> {
    let name = Path::new(source_rel)
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    if source_rel == "assets/css/base.css"
        || (name.starts_with("yumen") && name.ends_with(".css") && name.contains("_base_"))
        || name.ends_with("_base_0_0_0.css")
    {
        return Some("base.css".to_string());
    }
    if source_rel == "src/app.ts" || (name.contains("_app_") && name.ends_with(".js")) {
        return Some("app.js".to_string());
    }
    if name == "videoplayer.json" {
        return Some("videoplayer.json".to_string());
    }
    if name.contains("_videoplayer_") && name.ends_with(".js") {
        return Some(name);
    }
    None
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
    let deploy_rel = deployed_rel_for(&selected);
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
    let existing = fs::read_to_string(&source_css)
        .map_err(|err| (500100, format!("读取 {} 失败: {err}", source_css.display())))?;
    let updated = upsert_block(&existing, key, css);
    if write_if_changed(&source_css, &updated).map_err(|err| (500100, err))? {
        changed_files.push(source_css.to_string_lossy().to_string());
    }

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
    let mut targets = vec![
        project.source_dir.join("src/app.ts"),
        project.deploy_dir.join("app.js"),
    ];
    targets.extend(packed_asset_files(&project.source_dir, ".js", "_app_"));
    targets.extend(packed_asset_files(
        &project.source_dir,
        ".js",
        "_videoplayer_",
    ));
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
    if let Some(file) = file {
        let rel = normalize_file(file);
        let source_path = project.source_dir.join(&rel);
        targets.push(source_path);
        if let Some(deploy_rel) = deployed_rel_for(&rel) {
            targets.push(project.deploy_dir.join(deploy_rel));
        }
        if rel == "assets/css/base.css" {
            targets.extend(packed_asset_files(&project.source_dir, ".css", "_base_"));
        } else if rel == "src/app.ts" {
            targets.extend(packed_asset_files(&project.source_dir, ".js", "_app_"));
        }
    } else {
        targets.extend([
            project.source_dir.join("src/app.ts"),
            project.deploy_dir.join("app.js"),
        ]);
        targets.extend(packed_asset_files(&project.source_dir, ".js", "_app_"));
        targets.extend([
            project.source_dir.join("assets/css/base.css"),
            project.deploy_dir.join("base.css"),
        ]);
        targets.extend(packed_asset_files(&project.source_dir, ".css", "_base_"));
    }
    for path in targets {
        if replace_in_file(&path, old, new)? {
            changed.push(path.to_string_lossy().to_string());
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
    Ok(json!({
        "screen": project.entry.name,
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "deploy_dir": project.deploy_dir.to_string_lossy(),
        "applied": applied,
        "changed_files": changed_files,
        "live_reload": "screen 监听 <work-dir>/web 下代码文件变动，部署文件写入后会自动刷新页面",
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

/// `screen_publish`：升级版本、重新打包并执行 `dytes publish`。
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

    if !dry_run {
        let pairs: [(&str, &str); 2] = [
            (
                &format!("\"version\": \"{old_version}\""),
                &format!("\"version\": \"{new_version}\""),
            ),
            (&format!("_{old_us}"), &format!("_{new_us}")),
        ];
        let mut changed_files = Vec::new();
        for path in [
            &manifest_path,
            &deno_json_path,
            &project.source_dir.join("assets/videoplayer.json"),
            &project.source_dir.join("src/app.ts"),
            &project.source_dir.join("dev_server.ts"),
        ] {
            match replace_version_text(path, &pairs) {
                Ok(true) => changed_files.push(path.to_string_lossy().to_string()),
                Ok(false) => {}
                Err(err) => return Err((500100, err)),
            }
        }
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
            if let Ok(true) = replace_version_text(&path, &refs) {
                let name = path.to_string_lossy().to_string();
                if !changed_files.contains(&name) {
                    changed_files.push(name);
                }
            }
        }
        let _ = changed_files;
    }

    let deno = find_deno();
    let mut pack_outputs = Vec::new();
    if !dry_run {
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

    // 发布成功后把新打包的样式/脚本同步到当前 screen 部署目录（保持旧文件名，触发热刷新）。
    let mut synced = Vec::new();
    if !dry_run && output.status.success() {
        let sources = [
            (
                project
                    .source_dir
                    .join(format!("assets/{}_base_{new_us}.css", project.project)),
                project.deploy_dir.join("base.css"),
            ),
            (
                project
                    .source_dir
                    .join(format!("assets/{}_app_{new_us}.js", project.project)),
                project.deploy_dir.join("app.js"),
            ),
        ];
        for (source, deploy) in sources {
            if source.is_file() && project.deploy_dir.is_dir() {
                if let Ok(bytes) = fs::read(&source) {
                    if fs::write(&deploy, bytes).is_ok() {
                        synced.push(deploy.to_string_lossy().to_string());
                    }
                }
            }
        }
    }

    Ok(json!({
        "screen": project.entry.name,
        "project": project.project,
        "source_dir": project.source_dir.to_string_lossy(),
        "dry_run": dry_run,
        "old_version": old_version,
        "new_version": new_version,
        "pack": pack_outputs,
        "publish": {
            "exit_code": output.status.code(),
            "success": output.status.success(),
            "stdout": clip_text(stdout.trim(), 6000),
            "stderr": clip_text(stderr.trim(), 2000),
        },
        "synced_deploy_files": synced,
    }))
}
