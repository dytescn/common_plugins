//! `post_chat`：把 AI 对话中的自然语言指令解析为 screen 操作并返回用户可读结果。

use serde_json::{json, Value};
use std::sync::Mutex;

use crate::utils::cjson::clip_text;
use crate::utils::project;
use crate::utils::screen;

/// 最近一次在对话里编辑/操作过的大屏（工作目录名），供后续不带目标的口语指令复用。
static LAST_TARGET: Mutex<Option<String>> = Mutex::new(None);

fn remember_target(name: &str) {
    if let Ok(mut guard) = LAST_TARGET.lock() {
        *guard = Some(name.to_string());
    }
}

fn last_target() -> Option<String> {
    LAST_TARGET.lock().ok().and_then(|guard| guard.clone())
}

#[derive(Debug, Default, Clone)]
struct ChatAction {
    /// list / status / logs / start / stop / clis / help / read_source / edit / publish
    action: String,
    mode: Option<String>,
    clis: Option<String>,
    size: Option<String>,
    script: Option<String>,
    /// read_source 要读取的源文件
    file: Option<String>,
    /// publish 的版本升级方式（patch / minor / major）
    bump: Option<String>,
    /// publish 的目标版本
    version: Option<String>,
    /// publish 是否只做预览（dry-run）
    dry_run: bool,
    from_text: bool,
}

fn field_str<'a>(req: &'a Value, key: &str) -> Option<&'a str> {
    req.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn contains_any(lower: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|keyword| lower.contains(keyword))
}

fn find_size(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        if !chars[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let width_start = index;
        while index < chars.len() && chars[index].is_ascii_digit() {
            index += 1;
        }
        if index < chars.len() && matches!(chars[index], 'x' | 'X' | '*' | '×') {
            let sep = index;
            let mut cursor = sep + 1;
            let height_start = cursor;
            while cursor < chars.len() && chars[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor > height_start {
                let width: String = chars[width_start..sep].iter().collect();
                let height: String = chars[height_start..cursor].iter().collect();
                let width_ok = width.parse::<u32>().map(|v| v > 0).unwrap_or(false);
                let height_ok = height.parse::<u32>().map(|v| v > 0).unwrap_or(false);
                if width_ok && height_ok {
                    return Some(format!("{width}x{height}"));
                }
            }
            index = cursor;
            continue;
        }
    }
    None
}

fn extract_script(text: &str) -> Option<String> {
    // 1. 反引号包裹的内容优先
    if let Some(start) = text.find('`') {
        if let Some(rel) = text[start + 1..].find('`') {
            let inner = text[start + 1..start + 1 + rel].trim();
            if !inner.is_empty() {
                return Some(inner.to_string());
            }
        }
    }
    // 2. 冒号后的内容（例如：执行脚本：document.title）
    for sep in ['：', ':'] {
        if let Some(index) = text.rfind(sep) {
            let rest = text[index + sep.len_utf8()..].trim();
            let rest = rest.trim_matches('"').trim_matches('\'').trim();
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    // 3. 关键词后的内容
    let lower = text.to_lowercase();
    for keyword in [
        "eval",
        "执行脚本",
        "运行脚本",
        "执行js",
        "执行 javascript",
        "javascript",
    ] {
        if let Some(index) = lower.find(keyword) {
            let rest = text[index + keyword.len()..]
                .trim_start_matches(|ch: char| ch.is_whitespace() || ch == ':' || ch == '：')
                .trim();
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

fn find_number(text: &str) -> Option<u64> {
    let mut digits = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
            continue;
        }
        if !digits.is_empty() {
            if let Ok(value) = digits.parse::<u64>() {
                if (120..=800).contains(&value) {
                    return Some(value);
                }
            }
            digits.clear();
        }
    }
    if !digits.is_empty() {
        if let Ok(value) = digits.parse::<u64>() {
            if (120..=800).contains(&value) {
                return Some(value);
            }
        }
    }
    None
}

/// 从文本里提取颜色（#hex / rgb(...) / 中文颜色词）；返回原始值，由 project 归一化。
fn parse_color(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    for word in [
        "暖色调",
        "暖色",
        "暖橙",
        "主题色",
        "logo 主题色",
        "logo主题色",
        "logo 的颜色",
        "logo的颜色",
        "橙色",
        "橙",
    ] {
        if lower.contains(word) {
            return Some("#FF8C42".to_string());
        }
    }
    if let Some(index) = lower.find('#') {
        let hex: String = lower[index + 1..]
            .chars()
            .take_while(|ch| ch.is_ascii_hexdigit())
            .collect();
        if hex.len() == 3 || hex.len() == 6 {
            return Some(format!("#{hex}"));
        }
    }
    if let Some(index) = lower.find("rgba(").or_else(|| lower.find("rgb(")) {
        if let Some(close) = text[index..].find(')') {
            return Some(text[index..=index + close].to_string());
        }
    }
    for word in [
        "深蓝色",
        "浅蓝色",
        "深蓝",
        "浅蓝",
        "淡蓝",
        "蓝色",
        "黑色",
        "白色",
        "红色",
        "深红",
        "绿色",
        "紫色",
        "深灰",
        "灰色",
        "金色",
        "黄色",
        "中国红",
        "蓝",
        "黑",
        "白",
        "红",
        "绿",
        "紫",
        "灰",
        "金",
        "黄",
    ] {
        if text.contains(word) {
            return Some(word.to_string());
        }
    }
    None
}

/// 取关键词之后的一段文本作为参数（去掉常见包裹符号）。
fn extract_after(text: &str, keywords: &[&str]) -> Option<String> {
    for keyword in keywords {
        if let Some(index) = text.find(keyword) {
            let rest = text[index + keyword.len()..].trim();
            let rest = rest
                .trim_start_matches([':', '：', ' ', '=', '“', '「', '"', '\''])
                .trim_end_matches(['。', '.', '”', '」', '"', '\'', '，', ',', '！', '!'])
                .trim();
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

fn trim_quotes(text: &str) -> String {
    text.trim()
        .trim_matches(['“', '”', '「', '」', '"', '\''])
        .trim()
        .to_string()
}

/// 把自然语言里的修改要求解析为 `screen_edit` 的 ops 数组。
fn parse_edit_ops(text: &str) -> Vec<Value> {
    let lower = text.to_lowercase();
    let mut ops: Vec<Value> = Vec::new();

    let has_border = lower.contains("边框");
    if has_border
        && (contains_any(
            &lower,
            &[
                "去掉",
                "去除",
                "移除",
                "不要",
                "取消",
                "隐藏",
                "没边框",
                "无边框",
            ],
        ) || contains_any(&lower, &["去边框", "去背景边框", "borderless"]))
    {
        ops.push(json!({"kind": "remove_borders"}));
    }

    if contains_any(
        &lower,
        &[
            "精简",
            "只保留视频",
            "只留下视频",
            "只留视频",
            "视频播放区域和视频列表区域",
            "视频播放区域和视频列表",
            "只有视频播放",
            "最小布局",
            "minimal",
        ],
    ) {
        ops.push(json!({"kind": "minimal_layout"}));
    }

    if contains_any(
        &lower,
        &[
            "变窄",
            "窄一些",
            "窄一点",
            "窄点",
            "列表宽度",
            "列表变窄",
            "列表再窄",
        ],
    ) {
        let width = find_number(text).unwrap_or(220);
        ops.push(json!({"kind": "narrow_list", "width": width}));
    }

    if contains_any(
        &lower,
        &["隐藏标题栏", "隐藏头部", "去掉标题栏", "隐藏标题"],
    ) {
        ops.push(json!({"kind": "hide_header"}));
    } else if contains_any(&lower, &["显示标题栏", "显示头部", "显示标题"]) {
        ops.push(json!({"kind": "show_header"}));
    }

    let is_list_title = lower.contains("列表标题") || lower.contains("播放列表标题");
    if is_list_title {
        if let Some(value) = extract_after(
            text,
            &[
                "列表标题改成",
                "列表标题改为",
                "列表标题设为",
                "列表标题设置为",
                "列表标题换成",
                "列表标题变成",
                "播放列表标题改成",
                "播放列表标题改为",
            ],
        ) {
            ops.push(json!({"kind": "set_list_title", "value": value}));
        }
    } else if lower.contains("标题")
        && contains_any(
            &lower,
            &["改成", "改为", "设为", "设置为", "换成", "变成", "修改为"],
        )
    {
        if let Some(value) = extract_after(
            text,
            &[
                "标题改成",
                "标题改为",
                "标题设为",
                "标题设置为",
                "标题换成",
                "标题变成",
                "标题修改为",
                "大屏标题",
            ],
        ) {
            ops.push(json!({"kind": "set_title", "value": value}));
        }
    }

    let color_intent = lower.contains("背景")
        || lower.contains("主题色")
        || lower.contains("暖色")
        || contains_any(
            &lower,
            &[
                "这种颜色",
                "这个颜色",
                "颜色就行",
                "就用这个颜色",
                "用这个颜色",
            ],
        );
    if color_intent {
        if let Some(color) = parse_color(text) {
            ops.push(json!({"kind": "background_color", "color": color}));
        } else if lower.contains("背景")
            && (lower.contains("颜色")
                || lower.contains("背景色")
                || contains_any(
                    &lower,
                    &["改成", "改为", "换成", "修改", "设置", "变成"],
                ))
        {
            // 「将背景颜色修改了」：未说颜色时用默认深蓝背景
            ops.push(json!({"kind": "background_color", "color": "#07111f"}));
        }
    }

    // 文本替换：把 A 替换为 B / 将 A 替换成 B / 把 A 改成 B
    for verb in ["替换为", "替换成", "替换", "改为", "改成", "换成"] {
        if let Some(index) = text.find(verb) {
            let before = text[..index].trim();
            let after = text[index + verb.len()..].trim();
            if before.is_empty() || after.is_empty() {
                continue;
            }
            if before.contains("标题") || lower.contains("背景") || lower.contains("边框") {
                break;
            }
            let old = trim_quotes(before.trim_start_matches(['把', '将']).trim());
            let new = trim_quotes(
                after
                    .trim_end_matches(['。', '.', '，', ',', '！', '!'])
                    .trim_start_matches(['为', '成']),
            );
            if !old.is_empty() && !new.is_empty() {
                ops.push(json!({"kind": "replace_text", "old": old, "new": new}));
            }
            break;
        }
    }

    ops
}

fn detect_publish_action(text: &str, lower: &str) -> Option<ChatAction> {
    if !contains_any(
        lower,
        &["发布", "publish", "发版", "上线版本", "更新发布"],
    ) {
        return None;
    }
    let mut action = ChatAction {
        action: "publish".to_string(),
        from_text: true,
        dry_run: contains_any(
            lower,
            &["预览发布", "dry-run", "dryrun", "只预览", "不发布"],
        ),
        ..Default::default()
    };
    if contains_any(lower, &["大版本", "major"]) {
        action.bump = Some("major".to_string());
    } else if contains_any(lower, &["次版本", "minor"]) {
        action.bump = Some("minor".to_string());
    } else {
        action.bump = Some("patch".to_string());
    }
    // 显式版本号，例如「发布 0.2.2 版本」
    for (idx, _) in text.char_indices() {
        let rest = &text[idx..];
        let candidate: String = rest
            .chars()
            .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
            .collect();
        let parts: Vec<&str> = candidate.split('.').collect();
        if parts.len() == 3 && parts.iter().all(|part| !part.is_empty() && part.len() <= 4) {
            action.version = Some(candidate);
            break;
        }
    }
    Some(action)
}

fn detect_text_action(prompt: &str) -> ChatAction {
    let text = prompt.trim();
    let lower = text.to_lowercase();
    let mut result = ChatAction {
        from_text: true,
        ..Default::default()
    };
    if text.is_empty() {
        result.action = "help".to_string();
        return result;
    }

    if let Some(publish) = detect_publish_action(text, &lower) {
        return publish;
    }

    // screen 宿主打开文件时会发「开始编辑 <项目> 文件了」：进入对应 screen 的编辑上下文并返回源码。
    if contains_any(&lower, &["开始编辑", "进入编辑", "编辑文件", "开始修改"]) {
        result.action = "read_source".to_string();
        return result;
    }

    if contains_any(
        &lower,
        &[
            "同步大屏",
            "同步部署",
            "同步预览",
            "快速同步",
            "预览效果",
            "sync screen",
            "screen sync",
        ],
    ) {
        result.action = "sync".to_string();
        return result;
    }

    if contains_any(
        &lower,
        &[
            "读取源码",
            "读取源文件",
            "读取一次",
            "读取源文件",
            "查看源码",
            "查看源文件",
            "看源码",
            "读源码",
            "source",
        ],
    ) {
        result.action = "read_source".to_string();
        result.file = extract_after(
            text,
            &[
                "读取源码",
                "读取源文件",
                "查看源码",
                "查看源文件",
                "读源码",
                "看源码",
            ],
        )
        .map(|value| {
            let value = value
                .trim_start_matches("文件")
                .trim_start_matches(':')
                .trim_start_matches('：')
                .trim();
            if value.is_empty() {
                "assets/css/base.css".to_string()
            } else {
                value.to_string()
            }
        });
        return result;
    }

    let edit_ops = parse_edit_ops(text);
    if !edit_ops.is_empty() {
        result.action = "edit".to_string();
        return result;
    }

    if contains_any(&lower, &["日志", "log"]) {
        result.action = "logs".to_string();
        return result;
    }
    if contains_any(
        &lower,
        &[
            "eval",
            "执行脚本",
            "运行脚本",
            "执行js",
            "执行 js",
            "javascript",
        ],
    ) {
        result.action = "clis".to_string();
        result.clis = Some("eval".to_string());
        result.script = extract_script(text);
        return result;
    }
    if contains_any(
        &lower,
        &["退出全屏", "取消全屏", "窗口模式", "windowed", "恢复窗口"],
    ) {
        result.action = "clis".to_string();
        result.clis = Some("windowed".to_string());
        result.size = find_size(text);
        return result;
    }
    if contains_any(&lower, &["全屏", "fullscreen"]) {
        result.action = "clis".to_string();
        result.clis = Some("fullscreen".to_string());
        return result;
    }
    if contains_any(
        &lower,
        &["大小", "尺寸", "size", "调整窗口", "窗口大小", "调整大屏"],
    ) {
        result.action = "clis".to_string();
        result.clis = Some("size".to_string());
        result.size = find_size(text);
        return result;
    }
    if contains_any(&lower, &["刷新", "重载", "重新加载", "reload"]) {
        result.action = "clis".to_string();
        result.clis = Some("reload".to_string());
        return result;
    }
    if contains_any(&lower, &["开发者工具", "调试工具", "devtools"]) {
        result.action = "clis".to_string();
        result.clis = Some("devtools".to_string());
        return result;
    }
    if contains_any(
        &lower,
        &[
            "有哪些大屏",
            "哪些大屏",
            "所有大屏",
            "大屏列表",
            "列出",
            "列表",
            "list screens",
            "screen list",
            "大屏有哪些",
        ],
    ) {
        result.action = "list".to_string();
        return result;
    }
    if contains_any(
        &lower,
        &[
            "状态",
            "status",
            "信息",
            "配置",
            "是否运行",
            "运行情况",
            "运行状态",
            "查看大屏",
            "查看 screen",
        ],
    ) {
        result.action = "status".to_string();
        return result;
    }
    if contains_any(&lower, &["停止", "关闭", "结束", "stop", "kill", "退出"]) {
        result.action = "stop".to_string();
        return result;
    }
    if contains_any(
        &lower,
        &[
            "启动", "打开", "运行", "调试", "start", "debug", "open", "launch",
        ],
    ) {
        result.action = "start".to_string();
        if contains_any(&lower, &["调试", "debug"]) {
            result.mode = Some("debug".to_string());
        }
        result.size = find_size(text);
        return result;
    }
    result.action = "help".to_string();
    result
}

fn resolve_explicit(raw: &str, req: &Value) -> ChatAction {
    let key = raw.trim().to_ascii_lowercase();
    let mut action = ChatAction::default();
    match key.as_str() {
        "list" | "screen_list" | "列表" => action.action = "list".to_string(),
        "status" | "screen_status" | "状态" => action.action = "status".to_string(),
        "logs" | "log" | "screen_logs" | "日志" => action.action = "logs".to_string(),
        "start" | "screen_start" | "open" | "launch" | "启动" | "打开" => {
            action.action = "start".to_string()
        }
        "debug" | "调试" => {
            action.action = "start".to_string();
            action.mode = Some("debug".to_string());
        }
        "stop" | "screen_stop" | "close" | "停止" | "关闭" => {
            action.action = "stop".to_string()
        }
        "reload" | "devtools" | "fullscreen" | "windowed" | "size" | "eval" => {
            action.action = "clis".to_string();
            action.clis = Some(key.clone());
        }
        "quit" => {
            action.action = "clis".to_string();
            action.clis = Some("quit".to_string());
        }
        "clis" | "screen_clis" => {
            action.action = "clis".to_string();
            action.clis = field_str(req, "command").map(|value| value.to_ascii_lowercase());
        }
        "read_source" | "readsource" | "source" | "读取源码" | "读取源文件" | "源码" => {
            action.action = "read_source".to_string();
            action.file = field_str(req, "file").map(str::to_string);
        }
        "edit" | "modify" | "修改" | "修改代码" | "改代码" | "edit_source" => {
            action.action = "edit".to_string();
        }
        "publish" | "release" | "发布" | "发版" => {
            action.action = "publish".to_string();
            action.bump = field_str(req, "bump").map(str::to_string);
            action.version = field_str(req, "version").map(str::to_string);
        }
        "sync" | "screen_sync" | "同步" | "同步大屏" | "同步预览" => {
            action.action = "sync".to_string();
        }
        _ => action.action = "help".to_string(),
    }
    action
}

fn build_action(req: &Value, prompt: &str) -> ChatAction {
    let mut action = match field_str(req, "action").or_else(|| field_str(req, "intent")) {
        Some(raw) => resolve_explicit(raw, req),
        None => detect_text_action(prompt),
    };

    if action.action == "start" {
        if action.mode.is_none() {
            if let Some(mode) = field_str(req, "mode") {
                action.mode = Some(mode.to_ascii_lowercase());
            }
        }
        if action.mode.is_none()
            && action.from_text
            && (prompt.to_lowercase().contains("debug") || prompt.contains("调试"))
        {
            action.mode = Some("debug".to_string());
        }
        if action.size.is_none() {
            action.size = field_str(req, "size")
                .map(str::to_string)
                .or_else(|| find_size(prompt));
        }
    }

    if action.action == "clis" {
        if action.clis.is_none() {
            action.clis = field_str(req, "command").map(|value| value.to_ascii_lowercase());
        }
        if action.size.is_none() {
            action.size = field_str(req, "size")
                .map(str::to_string)
                .or_else(|| find_size(prompt));
        }
        if action.script.is_none() {
            action.script = field_str(req, "script")
                .or_else(|| field_str(req, "js"))
                .map(str::to_string)
                .or_else(|| extract_script(prompt));
        }
    }

    action
}

fn format_list(data: &Value) -> String {
    let screens = data
        .get("screens")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if screens.is_empty() {
        let root = data
            .get("screen_root")
            .and_then(Value::as_str)
            .unwrap_or("-");
        return format!("未找到 screen 大屏工作目录（screen_root={root}）。");
    }
    let mut lines = vec![format!("找到 {} 个 screen 大屏：", screens.len())];
    for screen in screens {
        let name = screen["name"].as_str().unwrap_or("-");
        let work_dir = screen["work_dir"].as_str().unwrap_or("-");
        let project = screen["project"].as_str().unwrap_or("-");
        let port = screen["port"]
            .as_u64()
            .map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_string());
        let running = screen["running"].as_bool().unwrap_or(false);
        let pid = screen["pid"].as_u64();
        let state = if running {
            format!("运行中（PID {}）", pid.unwrap_or(0))
        } else {
            "未运行".to_string()
        };
        lines.push(format!(
            "- {name}：{work_dir} | 项目 {project} | 端口 {port} | {state}"
        ));
    }
    lines.join("\n")
}

fn format_status(data: &Value) -> String {
    let name = data["name"].as_str().unwrap_or("-");
    let work_dir = data["work_dir"].as_str().unwrap_or("-");
    let project = data["project"].as_str().unwrap_or("-");
    let port = data["port"]
        .as_u64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string());
    let file_uuid = data["file_uuid"].as_str().unwrap_or("-");
    let running = data["running"].as_bool().unwrap_or(false);
    let pid = data["pid"].as_u64();
    let state = if running {
        format!("运行中（PID {}）", pid.unwrap_or(0))
    } else {
        "未运行".to_string()
    };
    let url = data["url"].as_str().unwrap_or("-");
    let screen_exe = data["screen_exe"].as_str().unwrap_or("-");
    let log_tail = data["log"]["tail"].as_str().unwrap_or("").trim();
    let mut lines = vec![
        format!("screen 大屏 {name} 状态："),
        format!("- 工作目录: {work_dir}"),
        format!("- 运行状态: {state}"),
        format!("- 端口: {port}"),
        format!("- 项目: {project}"),
        format!("- 设计文件 uuid: {file_uuid}"),
        format!("- 页面地址: {url}"),
        format!("- 可执行文件: {screen_exe}"),
    ];
    if !log_tail.is_empty() {
        lines.push("- 最近日志:".to_string());
        lines.push(clip_text(log_tail, 1200));
    }
    lines.join("\n")
}

fn format_start(data: &Value) -> String {
    let name = data["name"].as_str().unwrap_or("-");
    let work_dir = data["work_dir"].as_str().unwrap_or("-");
    let mode = data["mode"].as_str().unwrap_or("start");
    let pid = data["pid"]
        .as_u64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string());
    let url = data["url"].as_str().unwrap_or("-");
    let ready = data["ready"].as_bool().unwrap_or(false);
    let restarted = data["restarted"].as_bool().unwrap_or(false);
    format!(
        "已{}启动 screen 大屏 {name}\n- 工作目录: {work_dir}\n- 形态: {mode}\n- PID: {pid}\n- 页面地址: {url}\n- 就绪: {}",
        if restarted { "停止旧实例并重新" } else { "" },
        if ready { "是" } else { "否（正在启动）" }
    )
}

fn output_details(data: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(code) = data["exit_code"].as_i64() {
        lines.push(format!("- 退出码: {code}"));
    }
    let stdout = data["stdout"].as_str().unwrap_or("").trim();
    if !stdout.is_empty() {
        lines.push(format!("- 输出: {}", clip_text(stdout, 800)));
    }
    let stderr = data["stderr"].as_str().unwrap_or("").trim();
    if !stderr.is_empty() {
        lines.push(format!("- 错误输出: {}", clip_text(stderr, 800)));
    }
    lines.join("\n")
}

fn format_stop(data: &Value) -> String {
    let name = data["name"].as_str().unwrap_or("-");
    let work_dir = data["work_dir"].as_str().unwrap_or("-");
    let running = data["running"].as_bool().unwrap_or(false);
    let details = output_details(data);
    let mut lines = vec![format!(
        "已向 screen 大屏 {name}（{work_dir}）发送停止命令。"
    )];
    if !details.is_empty() {
        lines.push(details);
    }
    lines.push(format!(
        "- 当前状态: {}",
        if running { "仍在运行" } else { "已停止" }
    ));
    lines.join("\n")
}

fn format_clis(data: &Value) -> String {
    let name = data["name"].as_str().unwrap_or("-");
    let work_dir = data["work_dir"].as_str().unwrap_or("-");
    let command = data["command"].as_str().unwrap_or("-");
    let details = output_details(data);
    let mut lines = vec![format!(
        "已向 screen 大屏 {name}（{work_dir}）发送 clis {command} 命令。"
    )];
    if !details.is_empty() {
        lines.push(details);
    }
    lines.join("\n")
}

fn format_logs(data: &Value) -> String {
    let name = data["name"].as_str().unwrap_or("-");
    let work_dir = data["work_dir"].as_str().unwrap_or("-");
    let path = data["path"].as_str().unwrap_or("-");
    let exists = data["exists"].as_bool().unwrap_or(false);
    if !exists {
        return format!("未找到 screen 大屏 {name} 的日志文件：{path}");
    }
    let tail = data["tail"].as_str().unwrap_or("").trim();
    format!(
        "screen 大屏 {name}（{work_dir}）最近日志：\n{}",
        clip_text(tail, 3000)
    )
}

fn json_list(data: &Value, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
                .join("、")
        })
        .unwrap_or_default()
}

fn format_sync(data: &Value) -> String {
    let screen = data["screen"].as_str().unwrap_or("-");
    let project = data["project"].as_str().unwrap_or("-");
    let deploy_dir = data["deploy_dir"].as_str().unwrap_or("-");
    let sync = &data["sync"];
    let mode = sync["mode"].as_str().unwrap_or("-");
    let success = sync["success"].as_bool().unwrap_or(true);
    let command = sync["command"].as_str().unwrap_or("");
    let stdout = sync["stdout"].as_str().unwrap_or("").trim();
    let stderr = sync["stderr"].as_str().unwrap_or("").trim();
    let mut lines = vec![
        format!(
            "{} screen 大屏 {screen}（项目 {project}）的快速同步。",
            if success { "已完成" } else { "失败：" }
        ),
        format!("- 同步方式: {mode}"),
        format!("- 部署目录: {deploy_dir}"),
    ];
    if !command.is_empty() {
        lines.push(format!("- 命令: {command}"));
    }
    if !stdout.is_empty() {
        lines.push(format!("- 输出:\n{}", clip_text(stdout, 1200)));
    }
    if !stderr.is_empty() {
        lines.push(format!("- 错误输出:\n{}", clip_text(stderr, 600)));
    }
    lines.join("\n")
}

fn format_read_source(data: &Value) -> String {
    let screen = data["screen"].as_str().unwrap_or("-");
    let project = data["project"].as_str().unwrap_or("-");
    let file = data["file"].as_str().unwrap_or("-");
    let source_dir = data["source_dir"].as_str().unwrap_or("-");
    let deploy_dir = data["deploy_dir"].as_str().unwrap_or("-");
    let files = json_list(data, "files");
    let content = data["content"].as_str().unwrap_or("").trim();
    let mut lines = vec![
        format!("已读取 screen 大屏 {screen} 的源文件（项目 {project}）。"),
        format!("- 文件: {file}"),
        format!("- 源码目录: {source_dir}"),
        format!("- 部署目录: {deploy_dir}"),
    ];
    if !files.is_empty() {
        lines.push(format!("- 可选文件: {files}"));
    }
    if content.is_empty() {
        lines.push("- 内容: （文件不存在或为空）".to_string());
    } else {
        lines.push("- 内容（截断）:".to_string());
        lines.push(clip_text(content, 2400));
    }
    lines.join("\n")
}

fn format_edit(data: &Value) -> String {
    let screen = data["screen"].as_str().unwrap_or("-");
    let project = data["project"].as_str().unwrap_or("-");
    let applied = json_list(data, "applied");
    let changed = json_list(data, "changed_files");
    let live_reload = data["live_reload"].as_str().unwrap_or("");
    format!(
        "已修改 screen 大屏 {screen}（项目 {project}）的代码。\n- 应用的修改: {}\n- 变更文件: {}\n- 生效方式: {live_reload}",
        if applied.is_empty() { "-".to_string() } else { applied },
        if changed.is_empty() { "-".to_string() } else { changed }
    )
}

fn format_publish(data: &Value) -> String {
    let screen = data["screen"].as_str().unwrap_or("-");
    let project = data["project"].as_str().unwrap_or("-");
    let old_version = data["old_version"].as_str().unwrap_or("-");
    let new_version = data["new_version"].as_str().unwrap_or("-");
    let dry_run = data["dry_run"].as_bool().unwrap_or(false);
    let publish = &data["publish"];
    let success = publish["success"].as_bool().unwrap_or(false);
    let exit_code = publish["exit_code"]
        .as_i64()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "-".to_string());
    let stdout = publish["stdout"].as_str().unwrap_or("").trim();
    let stderr = publish["stderr"].as_str().unwrap_or("").trim();
    let synced = json_list(data, "synced_deploy_files");
    let mut lines = vec![
        if dry_run {
            format!(
                "发布预览（dry-run，未实际上传）screen 大屏 {screen} 的项目 {project}：当前 {old_version}，预计升级到 {new_version}"
            )
        } else {
            format!(
                "已发布 screen 大屏 {screen} 的项目 {project}：{old_version} → {new_version}"
            )
        },
        format!(
            "- dytes publish{}: {}（退出码 {exit_code}）",
            if dry_run { " --dry-run" } else { "" },
            if success { "成功" } else { "失败" }
        ),
    ];
    if !synced.is_empty() {
        lines.push(format!("- 已同步部署文件: {synced}"));
    }
    if !stdout.is_empty() {
        lines.push("- 发布输出:".to_string());
        lines.push(clip_text(stdout, 1200));
    }
    if !stderr.is_empty() {
        lines.push("- 错误输出:".to_string());
        lines.push(clip_text(stderr, 600));
    }
    lines.join("\n")
}

/// 处理 `post_chat` 请求：解析自然语言或结构化 action，并调用 screen 操作。
pub fn handle_chat(req: &Value) -> Value {
    let app_dir = screen::resolve_app_dir(field_str(req, "app_dir"));
    let prompt = field_str(req, "prompt")
        .or_else(|| field_str(req, "input"))
        .or_else(|| field_str(req, "content"))
        .unwrap_or("")
        .to_string();
    let resolved = build_action(req, &prompt);

    if resolved.action == "help" {
        let mut list_req = req.clone();
        if let Some(object) = list_req.as_object_mut() {
            object.insert("app_dir".to_string(), json!(app_dir.to_string_lossy()));
        }
        let list_data = screen::screen_list(&list_req).unwrap_or_else(|_| json!({}));
        let content = format!(
            "我可以通过 screen_plugins 操作数字大屏。\n{}\n\n可用操作：启动（可指定 yumen98 / 玉门98，或给出工作目录）、停止、刷新、查看状态/日志、全屏/窗口/调整大小、执行 JS（eval）；读取源码（如「先读取一次screen中的源文件」）；修改代码（如「去掉边框」「只保留视频和列表」「列表变窄一些」「隐藏标题栏」「把背景改成深蓝色」「标题改成 XXX」）；发布版本（如「发布新版本」「升级次版本并发布」）。",
            format_list(&list_data)
        );
        return json!({
            "ok": true,
            "action": "help",
            "content": content,
            "result": list_data,
        });
    }

    if resolved.action == "list" {
        let mut list_req = req.clone();
        if let Some(object) = list_req.as_object_mut() {
            object.insert("app_dir".to_string(), json!(app_dir.to_string_lossy()));
        }
        return match screen::screen_list(&list_req) {
            Ok(data) => json!({
                "ok": true,
                "action": "list",
                "content": clip_text(&format_list(&data), 6000),
                "result": data,
            }),
            Err((code, message)) => json!({
                "ok": false,
                "action": "list",
                "code": code,
                "content": format!("操作失败：{message}"),
            }),
        };
    }

    let entry = match screen::resolve_target(req, &app_dir) {
        Ok(entry) => entry,
        Err((400103, _)) => {
            if let Some(entry) = screen::find_target_in_text(&app_dir, &prompt) {
                entry
            } else if let Some(last) = last_target() {
                let mut last_req = req.clone();
                if let Some(object) = last_req.as_object_mut() {
                    object.insert("name".to_string(), json!(last));
                }
                match screen::resolve_target(&last_req, &app_dir) {
                    Ok(entry) => entry,
                    Err(_) => {
                        return json!({
                            "ok": false,
                            "action": resolved.action,
                            "content": format!("没有识别到目标大屏，最近编辑的大屏 {last} 已不存在；请指定要操作的大屏名称或工作目录。"),
                        });
                    }
                }
            } else {
                let entries = screen::list_entries(&app_dir);
                let options = entries
                    .iter()
                    .map(|entry| {
                        let name = entry.name.clone();
                        if let Some(first) = entry.description.split_whitespace().next() {
                            if first.chars().count() >= 2 {
                                return format!("{name}（{first}）");
                            }
                        }
                        name
                    })
                    .collect::<Vec<_>>()
                    .join("、");
                let options = if options.is_empty() {
                    "（无）".to_string()
                } else {
                    options
                };
                return json!({
                    "ok": false,
                    "action": resolved.action,
                    "content": format!("请指定要操作的大屏名称或工作目录；当前可用：{options}。例如：启动 yumen98 大屏。"),
                });
            }
        }
        Err((code, message)) => {
            return json!({
                "ok": false,
                "action": resolved.action,
                "code": code,
                "content": format!("操作失败：{message}"),
            });
        }
    };
    remember_target(&entry.name);

    let mut child = req.clone();
    if let Some(object) = child.as_object_mut() {
        object.insert("app_dir".to_string(), json!(app_dir.to_string_lossy()));
        for key in [
            "name",
            "uuid",
            "file_uuid",
            "file_name",
            "project",
            "port",
            "target",
            "dir",
            "path",
        ] {
            object.remove(key);
        }
        object.insert(
            "work_dir".to_string(),
            json!(entry.work_dir.to_string_lossy()),
        );
    }

    let result: Result<Value, (i32, String)> = match resolved.action.as_str() {
        "status" => screen::screen_status(&child),
        "logs" => screen::screen_logs(&child),
        "stop" => screen::screen_stop(&child),
        "start" => {
            if let Some(object) = child.as_object_mut() {
                if let Some(mode) = resolved.mode.as_ref() {
                    object.insert("mode".to_string(), json!(mode));
                }
                if let Some(size) = resolved.size.as_ref() {
                    object.insert("size".to_string(), json!(size));
                }
            }
            screen::screen_start(&child)
        }
        "clis" => {
            if resolved.clis.is_none() {
                Err((
                    400103,
                    "缺少 clis 命令（reload / devtools / size / eval / fullscreen / windowed / quit）"
                        .to_string(),
                ))
            } else {
                if let Some(object) = child.as_object_mut() {
                    if let Some(command) = resolved.clis.as_ref() {
                        object.insert("command".to_string(), json!(command));
                    }
                    if let Some(size) = resolved.size.as_ref() {
                        object.insert("size".to_string(), json!(size));
                    }
                    if let Some(script) = resolved.script.as_ref() {
                        object.insert("script".to_string(), json!(script));
                    }
                }
                screen::screen_clis(&child)
            }
        }
        "read_source" => {
            if let Some(file) = resolved.file.as_ref() {
                if let Some(object) = child.as_object_mut() {
                    object.insert("file".to_string(), json!(file));
                }
            }
            project::screen_read_source(&child)
        }
        "edit" => {
            let ops = match req.get("ops").and_then(Value::as_array) {
                Some(array) if !array.is_empty() => array.clone(),
                _ => parse_edit_ops(&prompt),
            };
            if ops.is_empty() {
                Err((
                    400103,
                    "没有识别到可执行的修改要求（示例：去掉边框、只保留视频和列表、列表变窄 200、隐藏标题栏、背景改成深蓝色、把「旧文字」改成「新文字」）"
                        .to_string(),
                ))
            } else {
                if let Some(object) = child.as_object_mut() {
                    object.insert("ops".to_string(), json!(ops));
                }
                project::screen_edit(&child)
            }
        }
        "publish" => {
            if let Some(object) = child.as_object_mut() {
                if let Some(bump) = resolved.bump.as_ref() {
                    object.insert("bump".to_string(), json!(bump));
                }
                if let Some(version) = resolved.version.as_ref() {
                    object.insert("version".to_string(), json!(version));
                }
                if resolved.dry_run {
                    object.insert("dry_run".to_string(), json!(true));
                }
            }
            project::screen_publish(&child)
        }
        "sync" => project::screen_sync(&child),
        other => Err((400103, format!("不支持的操作: {other}"))),
    };

    match result {
        Ok(data) => {
            let content = match resolved.action.as_str() {
                "status" => format_status(&data),
                "logs" => format_logs(&data),
                "stop" => format_stop(&data),
                "start" => format_start(&data),
                "clis" => format_clis(&data),
                "read_source" => format_read_source(&data),
                "edit" => format_edit(&data),
                "publish" => format_publish(&data),
                "sync" => format_sync(&data),
                _ => String::new(),
            };
            json!({
                "ok": true,
                "action": resolved.action,
                "content": clip_text(&content, 8000),
                "result": data,
            })
        }
        Err((code, message)) => json!({
            "ok": false,
            "action": resolved.action,
            "code": code,
            "content": format!("操作失败：{message}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_actions() {
        assert_eq!(detect_text_action("列出所有大屏").action, "list");
        assert_eq!(detect_text_action("查看 yumen98 大屏状态").action, "status");
        assert_eq!(detect_text_action("查看 yumen98 日志").action, "logs");
        assert_eq!(detect_text_action("停止 yumen98 大屏").action, "stop");
        let start = detect_text_action("启动玉门98大屏");
        assert_eq!(start.action, "start");
        assert_eq!(start.mode, None);
        let debug = detect_text_action("调试 yumen98 大屏");
        assert_eq!(debug.action, "start");
        assert_eq!(debug.mode.as_deref(), Some("debug"));
        let reload = detect_text_action("刷新大屏");
        assert_eq!(reload.action, "clis");
        assert_eq!(reload.clis.as_deref(), Some("reload"));
        let size = detect_text_action("调整窗口大小 1600x900");
        assert_eq!(size.clis.as_deref(), Some("size"));
        assert_eq!(size.size.as_deref(), Some("1600x900"));
        let full = detect_text_action("全屏");
        assert_eq!(full.clis.as_deref(), Some("fullscreen"));
        let eval = detect_text_action("执行脚本 `document.title`");
        assert_eq!(eval.clis.as_deref(), Some("eval"));
        assert_eq!(eval.script.as_deref(), Some("document.title"));
    }

    #[test]
    fn extracts_sizes_and_scripts() {
        assert_eq!(
            find_size("把窗口改成 1600x900"),
            Some("1600x900".to_string())
        );
        assert_eq!(find_size("没有尺寸"), None);
        assert_eq!(
            extract_script("eval document.title"),
            Some("document.title".to_string())
        );
        assert_eq!(
            extract_script("执行脚本：location.reload()"),
            Some("location.reload()".to_string())
        );
    }

    #[test]
    fn detects_source_read_and_edit_and_publish() {
        // 读取源码
        assert_eq!(
            detect_text_action("先读取一次screen中的源文件。").action,
            "read_source"
        );
        assert_eq!(detect_text_action("读取源码").action, "read_source");
        assert_eq!(
            detect_text_action("查看源文件 base.css").action,
            "read_source"
        );
        // 编辑类话术
        let cases = [
            "将背景的边框去掉，只留下视频播放区域和视频列表区域，可以将视频列表区域再变窄一些。",
            "把视频列表变窄一些",
            "列表宽度改成 200",
            "隐藏标题栏",
            "显示标题栏",
            "把标题改成 玉门油田演示",
            "播放列表标题改成 工艺视频",
            "将背景颜色修改了。",
            "背景改成深蓝色",
            "把背景颜色改成 #123456",
            "把「工艺演示视频」替换成「玉门油田」",
            "精简布局",
        ];
        for text in cases {
            assert_eq!(detect_text_action(text).action, "edit", "text={text}");
        }
        // 发布
        let publish = detect_text_action("发布大屏新版本");
        assert_eq!(publish.action, "publish");
        assert_eq!(publish.bump.as_deref(), Some("patch"));
        let minor = detect_text_action("升级次版本并发布");
        assert_eq!(minor.action, "publish");
        assert_eq!(minor.bump.as_deref(), Some("minor"));
        let version = detect_text_action("发布 0.2.2 版本");
        assert_eq!(version.action, "publish");
        assert_eq!(version.version.as_deref(), Some("0.2.2"));
    }

    #[test]
    fn parses_edit_ops_from_text() {
        let ops = parse_edit_ops(
            "将背景的边框去掉，只留下视频播放区域和视频列表区域，可以将视频列表区域再变窄一些。",
        );
        let kinds: Vec<&str> = ops
            .iter()
            .filter_map(|op| op.get("kind").and_then(Value::as_str))
            .collect();
        assert!(kinds.contains(&"remove_borders"));
        assert!(kinds.contains(&"minimal_layout"));
        assert!(kinds.contains(&"narrow_list"));

        let bg = parse_edit_ops("背景改成深蓝色");
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0]["kind"], "background_color");
        assert_eq!(bg[0]["color"], "深蓝色");

        let title = parse_edit_ops("把标题改成 玉门油田演示");
        assert_eq!(title[0]["kind"], "set_title");
        assert_eq!(title[0]["value"], "玉门油田演示");

        let list_title = parse_edit_ops("播放列表标题改成 工艺视频");
        assert_eq!(list_title[0]["kind"], "set_list_title");
        assert_eq!(list_title[0]["value"], "工艺视频");

        let width = parse_edit_ops("列表宽度改成 200");
        assert_eq!(width[0]["kind"], "narrow_list");
        assert_eq!(width[0]["width"], 200);

        let replace = parse_edit_ops("把「工艺演示视频」替换成「玉门油田」");
        assert_eq!(replace[0]["kind"], "replace_text");
        assert_eq!(replace[0]["old"], "工艺演示视频");
        assert_eq!(replace[0]["new"], "玉门油田");
    }

    #[test]
    fn detects_warm_background_edit_and_preview_publish() {
        let enter = detect_text_action("开始编辑 yumen_screen98 文件了。");
        assert_eq!(enter.action, "read_source");

        for text in [
            "整个背景还是选择使用logo的主题色。",
            "将背景改的更加暖色调一些。",
            "这种颜色就行#FF8C42",
        ] {
            let action = detect_text_action(text);
            assert_eq!(action.action, "edit", "text={text}");
            let ops = parse_edit_ops(text);
            assert_eq!(ops.len(), 1, "text={text}");
            assert_eq!(ops[0]["kind"], "background_color");
            assert!(
                ops[0]["color"]
                    .as_str()
                    .unwrap_or("")
                    .eq_ignore_ascii_case("#FF8C42"),
                "text={text}"
            );
        }

        let preview = detect_text_action("预览发布 yumen98");
        assert_eq!(preview.action, "publish");
        assert!(preview.dry_run);
        let publish = detect_text_action("更新发布 yumen_screen98");
        assert_eq!(publish.action, "publish");
        assert!(!publish.dry_run);
    }
}
