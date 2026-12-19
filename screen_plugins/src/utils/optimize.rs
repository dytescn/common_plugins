//! screen 首次加载优化：隐藏对话 + 代码结构摘要 + AI 结果应用 + 改动日志。
//!
//! 流程（由 screen 生成的入口页面首次加载时触发）：
//! 1. `screen_first_load`：按 screen.json 的 `file_uuid` 作为隐藏对话 id，检查
//!    chatllm 对话索引；首次时生成压缩的代码结构摘要与优化提示词；
//! 2. 调用方按 chatllm 规范 `/chatllm` `message`（`skip_plugins: true`）创建
//!    隐藏对话（show_status = 2），得到 AI 返回的代码结果；
//! 3. `screen_first_load_apply`：解析代码结果（JSON ops），应用到源码/部署文件
//!    并写入改动日志（`<work_dir>/logs/optimize-*.log` 与 `logs/screen.log`）。

use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::utils::cjson::clip_text;
use crate::utils::dialogue;
use crate::utils::project::{
    apply_css_ops, project_has_build, project_sync, resolve_project, ScreenProject,
};

fn field_str<'a>(req: &'a Value, key: &str) -> Option<&'a str> {
    req.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn utc_parts(secs: u64) -> (i64, u32, u32, u64, u64, u64) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn utc_iso(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = utc_parts(secs);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn utc_compact(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = utc_parts(secs);
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}Z")
}

fn is_uuid_like(raw: &str) -> bool {
    let value = raw.trim();
    if value.len() != 36 {
        return false;
    }
    value.bytes().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_hexdigit(),
    })
}

fn deterministic_uuid(seed: &str) -> String {
    fn fnv1a(bytes: &[u8], offset: u64) -> u64 {
        let mut hash = offset;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let a = fnv1a(seed.as_bytes(), 0xcbf2_9ce4_8422_2325);
    let b = fnv1a(seed.as_bytes(), 0x8422_2325_cbf2_9ce4);
    let mut bytes = [0u8; 16];
    for (i, slot) in bytes.iter_mut().enumerate() {
        *slot = if i < 8 {
            ((a >> (8 * i)) & 0xff) as u8
        } else {
            ((b >> (8 * (i - 8))) & 0xff) as u8
        };
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// 隐藏对话 id：优先 screen.json 的 `file_uuid`（合法 UUID），否则由项目名派生。
fn hidden_dialogue(project: &ScreenProject) -> (String, Option<i64>) {
    let file_uuid = project
        .entry
        .config
        .get("file_uuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let id = if is_uuid_like(file_uuid) {
        file_uuid.to_string()
    } else {
        deterministic_uuid(&project.project)
    };
    let count = dialogue::dialogue_message_count(&id);
    (id, count)
}

fn strip_css_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn collapse_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn css_block_at(input: &str, open: usize) -> Option<(usize, String)> {
    let mut depth = 0usize;
    for (offset, ch) in input[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let end = open + offset + 1;
                    return Some((end, input[open..end].to_string()));
                }
            }
            _ => {}
        }
    }
    None
}

fn css_summary(base_css: &str) -> String {
    let clean = strip_css_comments(base_css);
    let mut out: Vec<String> = Vec::new();

    // :root 变量（最多两个块）
    let mut cursor = 0usize;
    let mut roots = 0usize;
    while let Some(pos) = clean[cursor..].find(":root") {
        let start = cursor + pos;
        let Some(open_rel) = clean[start..].find('{') else {
            break;
        };
        let open = start + open_rel;
        if let Some((end, block)) = css_block_at(&clean, open) {
            out.push(collapse_ws(&block));
            cursor = end;
            roots += 1;
            if roots >= 2 {
                break;
            }
        } else {
            break;
        }
    }

    // 关键选择器规则
    let selectors = [
        "html",
        "body",
        ".shell",
        ".content",
        ".panel-head",
        ".stage-panel",
        ".list-panel",
        ".video-stage",
        ".video-list",
        ".video-item",
        ".brand-logo",
        ".chip",
        ".clock",
        ".sound-btn",
        ".stage-title",
    ];
    for selector in selectors {
        let mut cursor = 0usize;
        let mut found = 0usize;
        while let Some(pos) = clean[cursor..].find(selector) {
            let start = cursor + pos;
            let after = start + selector.len();
            let prev_ok = start == 0
                || clean[..start]
                    .chars()
                    .next_back()
                    .map(|c| c.is_whitespace() || c == '}' || c == ',' || c == ';' || c == '{')
                    .unwrap_or(true);
            let next_ok = clean[after..]
                .chars()
                .next()
                .map(|c| c.is_whitespace() || c == '{' || c == ',' || c == ':' || c == '.')
                .unwrap_or(true);
            if !prev_ok || !next_ok {
                cursor = after;
                continue;
            }
            let tail = &clean[after..];
            let Some(rest) = tail.find('{') else {
                break;
            };
            let between = &tail[..rest];
            if between.contains('}') || between.len() > 48 {
                cursor = after;
                continue;
            }
            let open = after + rest;
            if let Some((end, block)) = css_block_at(&clean, open) {
                let rule = format!("{selector} {}", collapse_ws(&block));
                let rule: String = rule.chars().take(420).collect();
                if !out.contains(&rule) {
                    out.push(rule);
                }
                found += 1;
                cursor = end;
                if found >= 2 {
                    break;
                }
            } else {
                cursor = after;
            }
        }
    }

    // screen_plugins 注入块
    let mut rest = base_css;
    while let Some(begin) = rest.find("/* screen_plugins:begin ") {
        let after = &rest[begin + "/* screen_plugins:begin ".len()..];
        let Some(key_end) = after.find(" */") else {
            break;
        };
        let key = after[..key_end].trim().to_string();
        let Some(end_pos) = rest[begin..].find("/* screen_plugins:end ") else {
            break;
        };
        let body_end = begin + end_pos;
        let body_start = rest[begin..]
            .find("*/")
            .map(|p| begin + p + 2)
            .unwrap_or(begin);
        if body_start <= body_end {
            let body = collapse_ws(&rest[body_start..body_end]);
            if !body.is_empty() {
                let body: String = body.chars().take(420).collect();
                out.push(format!("screen_plugins[{key}] {body}"));
            }
        }
        let tail = &rest[body_end..];
        let Some(end_close) = tail.find("*/") else {
            break;
        };
        rest = &tail[end_close + 2..];
    }

    out.join("\n")
}

fn js_summary(source: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for raw in source.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("//")
            || line.starts_with("/*")
            || line.starts_with('*')
        {
            continue;
        }
        let keep = [
            "import ",
            "export ",
            "async function ",
            "function ",
            "const ",
            "let ",
            "var ",
            "interface ",
            "type ",
            "class ",
            "enum ",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix));
        if keep {
            let text: String = line.chars().take(180).collect();
            out.push(text);
        }
    }
    out.join("\n")
}

fn html_summary(html: &str) -> String {
    let mut out = Vec::new();
    for raw in html.lines() {
        let line = raw.trim();
        if line.contains("<title")
            || line.contains("<link")
            || line.contains("<script")
            || line.contains("<div id=")
            || line.contains("<body")
            || line.contains("<head")
        {
            out.push(line.chars().take(160).collect::<String>());
        }
    }
    out.join("\n")
}

fn file_list(dir: &Path, limit: usize) -> String {
    let Ok(entries) = fs::read_dir(dir) else {
        return String::new();
    };
    let mut items: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = path.file_name()?.to_string_lossy().to_string();
            Some(format!("{name}({}B)", meta.len()))
        })
        .collect();
    items.sort();
    items.truncate(limit);
    items.join(", ")
}

/// 生成压缩后的代码结构摘要（非完整源码）。
fn code_summary(project: &ScreenProject) -> (String, usize) {
    let mut sections: Vec<String> = Vec::new();

    let manifest = read_json(&project.source_dir.join("dytes.json")).unwrap_or(Value::Null);
    let deno = read_json(&project.source_dir.join("deno.json")).unwrap_or(Value::Null);
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&project.project);
    let version = manifest.get("version").and_then(Value::as_str).unwrap_or("?");
    let mut export_targets: Vec<String> = manifest
        .get("exports")
        .and_then(Value::as_object)
        .map(|map| {
            map.values()
                .filter_map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .or_else(|| v.get("file").and_then(Value::as_str).map(str::to_string))
                })
                .collect()
        })
        .unwrap_or_default();
    export_targets.sort();
    let deps: Vec<String> = manifest
        .get("dependencies-web")
        .and_then(Value::as_object)
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    sections.push(format!(
        "[项目]\nscreen={} project={} manifest.name={} version={} web={} deno.version={} exports={} dependencies-web={}",
        project.entry.name,
        project.project,
        name,
        version,
        deno.get("version").and_then(Value::as_str).unwrap_or("?"),
        deno.get("name").and_then(Value::as_str).unwrap_or("-"),
        export_targets.join(","),
        deps.join(","),
    ));

    let source_files = [
        "assets/css/base.css",
        "src/app.ts",
        "src/videoplayer.ts",
        "index.html",
        "dytes.json",
        "deno.json",
    ];
    let source_list: Vec<String> = source_files
        .iter()
        .filter_map(|rel| {
            let meta = fs::metadata(project.source_dir.join(rel)).ok()?;
            Some(format!("{rel}({}B)", meta.len()))
        })
        .collect();
    sections.push(format!(
        "[文件]\n源码: {}\n打包: {}\n部署: {}",
        source_list.join(", "),
        file_list(&project.source_dir.join("assets"), 16),
        file_list(&project.deploy_dir, 16),
    ));

    if let Ok(css) = fs::read_to_string(project.source_dir.join("assets/css/base.css")) {
        sections.push(format!("[CSS 结构和变量]\n{}", css_summary(&css)));
    }
    for rel in ["src/app.ts", "src/videoplayer.ts"] {
        if let Ok(js) = fs::read_to_string(project.source_dir.join(rel)) {
            let summary = js_summary(&js);
            if !summary.is_empty() {
                sections.push(format!("[JS 结构 {rel}]\n{}", clip_text(&summary, 2200)));
            }
        }
    }
    if let Ok(html) = fs::read_to_string(project.source_dir.join("index.html")) {
        sections.push(format!("[HTML 结构]\n{}", html_summary(&html)));
    }

    let mut text = sections.join("\n\n");
    let compressed: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    text = compressed.join("\n");
    let max_chars = 6000usize;
    if text.chars().count() > max_chars {
        text = text.chars().take(max_chars).collect::<String>();
        text.push_str("\n...[摘要已截断]");
    }
    let chars = text.chars().count();
    (text, chars)
}

fn build_first_load_prompt(project: &ScreenProject, summary: &str) -> String {
    format!(
        "[screen 首次加载优化 · {}]\n\
以下是由 screen_plugins 从项目源码压缩生成的代码结构摘要（不是完整源码）。请基于摘要判断是否有高价值、低风险的优化项。\n\n\
{}\n\n\
[输出要求]\n\
只输出一个 JSON 代码块（```json ... ```），格式为：\n\
{{\"summary\": \"一句话优化说明\", \"ops\": [ ... ]}}\n\
可用 ops（按需选取 0~3 个，保持现有功能与结构，不做破坏性改动）：\n\
- {{\"kind\":\"background_color\",\"color\":\"#RRGGBB\"}}\n\
- {{\"kind\":\"remove_borders\"}} / {{\"kind\":\"minimal_layout\"}} / {{\"kind\":\"narrow_list\",\"width\":220}}\n\
- {{\"kind\":\"hide_header\"}} / {{\"kind\":\"show_header\"}}\n\
- {{\"kind\":\"set_title\",\"value\":\"...\"}} / {{\"kind\":\"set_list_title\",\"value\":\"...\"}}\n\
- {{\"kind\":\"replace_text\",\"old\":\"...\",\"new\":\"...\",\"file\":\"assets/css/base.css\"}}\n\
- {{\"kind\":\"write_file\",\"file\":\"index.html\",\"content\":\"...\"}}（写整个文件，慎用）\n\
[重要约束]\n\
项目通常已有既定视觉风格（摘要中的 screen_plugins[...] 是已有定制，必须保留）。\n\
不要覆盖已有背景色/主题色，不要使用 minimal_layout / remove_borders / hide_header 做破坏性布局精简，除非摘要明确显示对应样式存在明显缺陷。\n\
优先只做小型安全优化（如标题/文案修正）；没有把握或没有明显优化项时返回 {{\"summary\":\"无需改动\",\"ops\":[]}}。",
        project.project, summary
    )
}

fn allowed_op_kind(kind: &str) -> Option<&'static str> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "remove_borders" | "borderless" => Some("remove_borders"),
        "minimal_layout" | "minimal" | "only_video_list" => Some("minimal_layout"),
        "narrow_list" | "list_width" => Some("narrow_list"),
        "hide_header" => Some("hide_header"),
        "show_header" => Some("show_header"),
        "background_color" | "set_background" => Some("background_color"),
        "set_title" => Some("set_title"),
        "set_list_title" => Some("set_list_title"),
        "replace_text" | "replace" => Some("replace_text"),
        "write_file" | "set_content" | "save_file" => Some("write_file"),
        _ => None,
    }
}

fn parse_ai_result(content: &str) -> (String, Vec<Value>) {
    let trimmed = content.trim();
    let mut candidates: Vec<String> = Vec::new();
    let mut rest = trimmed;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let fence_end = after.find('\n').map(|p| p + 1).unwrap_or(0);
        let body_start = &after[fence_end..];
        let Some(end) = body_start.find("```") else {
            break;
        };
        candidates.push(body_start[..end].trim().to_string());
        rest = &body_start[end + 3..];
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        candidates.push(trimmed.to_string());
    }
    for candidate in candidates {
        let Ok(value) = serde_json::from_str::<Value>(&candidate) else {
            continue;
        };
        let (summary, raw_ops) = match &value {
            Value::Array(items) => (String::new(), items.clone()),
            Value::Object(map) => {
                let summary = map
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let ops = map
                    .get("ops")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                (summary, ops)
            }
            _ => continue,
        };
        let mut ops = Vec::new();
        for item in raw_ops {
            let mut op = match item {
                Value::String(kind) => json!({ "kind": kind }),
                Value::Object(_) => item,
                _ => continue,
            };
            let kind_raw = op
                .get("kind")
                .or_else(|| op.get("op"))
                .or_else(|| op.get("preset"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let Some(kind) = allowed_op_kind(&kind_raw) else {
                continue;
            };
            op["kind"] = json!(kind);
            ops.push(op);
        }
        return (summary, ops);
    }
    (String::new(), Vec::new())
}

fn apply_ops(
    project: &ScreenProject,
    ops: &[Value],
    req: &Value,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut applied = Vec::new();
    let mut errors = Vec::new();
    let mut changed = Vec::new();
    for op in ops {
        let mut changed_one = Vec::new();
        match apply_css_ops(project, &[op.clone()], req, &mut changed_one) {
            Ok(mut ok) => {
                applied.append(&mut ok);
                changed.append(&mut changed_one);
            }
            Err((code, message)) => errors.push(format!("{code}: {message}")),
        }
    }
    (applied, errors, changed)
}

fn sanitize_log_part(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn write_change_log(
    project: &ScreenProject,
    dialogue_id: &str,
    content: &str,
    summary: &str,
    ops: &[Value],
    applied: &[String],
    errors: &[String],
    changed: &[String],
    status: &str,
) -> Result<String, (i32, String)> {
    let logs_dir = project.entry.work_dir.join("logs");
    fs::create_dir_all(&logs_dir)
        .map_err(|err| (500100, format!("创建日志目录失败 {}: {err}", logs_dir.display())))?;
    let secs = now_unix();
    let iso = utc_iso(secs);
    let compact = utc_compact(secs);
    let safe_project = sanitize_log_part(&project.project);
    let mut filename = format!("optimize-{compact}-{safe_project}.log");
    let mut path = logs_dir.join(&filename);
    let mut index = 1usize;
    while path.exists() && index < 100 {
        filename = format!("optimize-{compact}-{safe_project}-{index}.log");
        path = logs_dir.join(&filename);
        index += 1;
    }

    let changed_text = if changed.is_empty() {
        "（无）".to_string()
    } else {
        changed
            .iter()
            .map(|item| format!("- {item}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let body = format!(
        "time: {iso}\nproject: {}\nscreen: {}\nsource_dir: {}\ndeploy_dir: {}\ndialogue_id: {dialogue_id}\nstatus: {status}\nsummary: {summary}\nops: {}\napplied: {}\nerrors: {}\nchanged_files:\n{changed_text}\n\n[ai_response]\n{}\n",
        project.project,
        project.entry.name,
        project.source_dir.display(),
        project.deploy_dir.display(),
        serde_json::to_string(ops).unwrap_or_else(|_| "[]".to_string()),
        applied.join(", "),
        errors.join(" | "),
        clip_text(content.trim(), 12000),
    );
    fs::write(&path, body)
        .map_err(|err| (500100, format!("写改动日志失败 {}: {err}", path.display())))?;

    let log_line = format!(
        "{iso} [INFO] [first_load] project={} dialogue={dialogue_id} status={status} ops={} applied={} files={} log=logs/{filename}\n",
        project.project,
        ops.len(),
        applied.len(),
        changed.len()
    );
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs_dir.join("screen.log"))
    {
        let _ = file.write_all(log_line.as_bytes());
    }
    Ok(path.to_string_lossy().to_string())
}

/// `screen_first_load`：生成隐藏对话 id、压缩代码摘要与优化提示词（不调用 AI）。
pub fn first_load(req: &Value) -> Result<Value, (i32, String)> {
    let project = resolve_project(req)?;
    let (dialogue_id, count) = hidden_dialogue(&project);
    let force = req.get("force").and_then(Value::as_bool).unwrap_or(false);
    let title = format!("screen 首次加载优化·{}", project.project);
    if !force {
        if let Some(count) = count {
            if count >= 2 {
            return Ok(json!({
                "first": false,
                "dialogue_id": dialogue_id,
                "title": title,
                "screen": project.entry.name,
                "project": project.project,
                "message_count": count,
                "reason": "隐藏对话已存在，已完成首次加载优化",
            }));
        }
        }
    }
    let (summary, summary_chars) = code_summary(&project);
    let prompt = build_first_load_prompt(&project, &summary);
    let prompt_chars = prompt.chars().count();
    let _ = env::var("SCREEN_APP_DIR");
    Ok(json!({
        "first": true,
        "dialogue_id": dialogue_id,
        "title": title,
        "screen": project.entry.name,
        "project": project.project,
        "work_dir": project.entry.work_dir.to_string_lossy(),
        "source_dir": project.source_dir.to_string_lossy(),
        "deploy_dir": project.deploy_dir.to_string_lossy(),
        "summary": summary,
        "summary_chars": summary_chars,
        "prompt": prompt,
        "prompt_chars": prompt_chars,
        "existing_message_count": count,
    }))
}

/// `screen_first_load_apply`：解析隐藏对话 AI 返回的代码结果，应用到目录并写改动日志。
pub fn first_load_apply(req: &Value) -> Result<Value, (i32, String)> {
    let project = resolve_project(req)?;
    let content = field_str(req, "content")
        .or_else(|| field_str(req, "response"))
        .or_else(|| field_str(req, "ai_content"))
        .unwrap_or("");
    if content.trim().is_empty() {
        return Err((400103, "缺少 content（AI 返回内容）".to_string()));
    }
    let (default_id, _) = hidden_dialogue(&project);
    let dialogue_id = field_str(req, "dialogue_id")
        .map(str::to_string)
        .unwrap_or(default_id);
    let (summary_text, ops) = parse_ai_result(content);
    let (applied, mut errors, mut changed_files) = if ops.is_empty() {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        apply_ops(&project, &ops, req)
    };
    // 有统一构建脚本的项目：改动写入源码后重新构建并同步部署目录，保证页面刷新即可见。
    let mut sync_info = Value::Null;
    if !applied.is_empty() && project_has_build(&project) {
        match project_sync(&project, false) {
            Ok(info) => {
                if let Some(list) = info.get("synced_files").and_then(Value::as_array) {
                    for item in list.iter().filter_map(Value::as_str) {
                        let text = item.to_string();
                        if !changed_files.contains(&text) {
                            changed_files.push(text);
                        }
                    }
                }
                sync_info = info;
            }
            Err(err) => {
                errors.push(err);
            }
        }
    }
    let status = if !errors.is_empty() && applied.is_empty() {
        "error"
    } else if applied.is_empty() {
        "no_change"
    } else if errors.is_empty() {
        "applied"
    } else {
        "partial"
    };
    let log_path = write_change_log(
        &project,
        &dialogue_id,
        content,
        &summary_text,
        &ops,
        &applied,
        &errors,
        &changed_files,
        status,
    )?;
    let workspace = if applied.is_empty() {
        Value::Null
    } else {
        crate::utils::workspace::notify_upgrade(
            &project,
            "optimize",
            None,
            Some("screen 首次加载优化"),
        )
    };
    Ok(json!({
        "screen": project.entry.name,
        "project": project.project,
        "dialogue_id": dialogue_id,
        "status": status,
        "summary": summary_text,
        "ops": ops,
        "applied": applied,
        "errors": errors,
        "changed_files": changed_files,
        "sync": sync_info,
        "log": log_path,
        "workspace": workspace,
        "live_reload": "screen 监听 <work-dir>/web 下代码文件变动，部署文件写入后会自动刷新页面",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ai_ops_json_block() {
        let content = "说明\n```json\n{\"summary\":\"暖色背景\",\"ops\":[{\"kind\":\"background_color\",\"color\":\"#FF8C42\"},{\"kind\":\"unknown\"}]}\n```";
        let (summary, ops) = parse_ai_result(content);
        assert_eq!(summary, "暖色背景");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["kind"], "background_color");
    }

    #[test]
    fn uuid_and_timestamp_helpers() {
        assert!(is_uuid_like("7bb8ddb2-e6a1-4f12-a581-3eb22a894eb3"));
        assert!(!is_uuid_like("yumen98_screen_web"));
        let derived = deterministic_uuid("yumen98_screen_web");
        assert!(is_uuid_like(&derived));
        assert_eq!(utc_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_compact(0), "19700101-000000Z");
    }

    #[test]
    fn summarizes_css_structure() {
        let summary = css_summary(":root{--bg:#111;--text:#fff}/* hidden */body{margin:0;background:#111}.content{display:grid}");
        assert!(summary.contains("--bg:#111"));
        assert!(summary.contains("body"));
        assert!(!summary.contains("hidden"));
    }
}
