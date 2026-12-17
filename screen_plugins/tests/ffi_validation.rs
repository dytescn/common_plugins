//! screen_plugins FFI 校验：空输入、非法 JSON、大屏列表/状态/日志与对话解析。

use std::ffi::{c_char, CStr, CString};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

fn call(name: &str, raw: Option<&str>) -> (i32, Value) {
    let input = raw.map(|text| CString::new(text).expect("no NUL"));
    let input_ptr: *const c_char = input
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    let mut output: Vec<c_char> = vec![0; 1_048_576];
    let output_ptr = output.as_mut_ptr();
    let rc = match name {
        "post_screen_list" => screen_plugins::post_screen_list(input_ptr, output_ptr),
        "post_screen_status" => screen_plugins::post_screen_status(input_ptr, output_ptr),
        "post_screen_start" => screen_plugins::post_screen_start(input_ptr, output_ptr),
        "post_screen_stop" => screen_plugins::post_screen_stop(input_ptr, output_ptr),
        "post_screen_clis" => screen_plugins::post_screen_clis(input_ptr, output_ptr),
        "post_screen_logs" => screen_plugins::post_screen_logs(input_ptr, output_ptr),
        "post_screen_read_source" => {
            screen_plugins::post_screen_read_source(input_ptr, output_ptr)
        }
        "post_screen_sync" => screen_plugins::post_screen_sync(input_ptr, output_ptr),
        "post_chat" => screen_plugins::post_chat(input_ptr, output_ptr),
        other => panic!("unknown function: {other}"),
    };
    let text = unsafe { CStr::from_ptr(output.as_ptr()) }
        .to_str()
        .expect("UTF-8 output");
    let body = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(text).expect("JSON output")
    };
    (rc, body)
}

fn temp_app(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "screen-plugins-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let work_dir = dir.join("screen").join("demo.screen");
    fs::create_dir_all(work_dir.join("logs")).unwrap();
    fs::write(
        work_dir.join("screen.json"),
        r#"{"version":1,"port":45001,"project":"demo_web","file_uuid":"uuid-demo"}"#,
    )
    .unwrap();
    fs::write(
        work_dir.join("dytes.json"),
        r#"{"description":"玉门98 数字大屏（screen 工作目录）"}"#,
    )
    .unwrap();
    fs::write(
        work_dir.join("logs").join("screen.log"),
        "line-one\nline-two\nline-three\n",
    )
    .unwrap();
    dir
}

#[test]
fn null_input_returns_400100() {
    let (rc, body) = call("post_screen_list", None);
    assert_eq!(rc, 0);
    assert_eq!(body["code"], 400100);
}

#[test]
fn invalid_json_returns_400102() {
    let (_, body) = call("post_screen_list", Some("not-json"));
    assert_eq!(body["code"], 400102);
}

#[test]
fn screen_list_reads_config_and_status() {
    let app = temp_app("list");
    let request = json!({ "app_dir": app.to_string_lossy() }).to_string();
    let (rc, body) = call("post_screen_list", Some(&request));
    assert_eq!(rc, 0);
    assert_eq!(body["code"], 200);
    let screens = body["data"]["screens"].as_array().unwrap();
    assert_eq!(screens.len(), 1);
    assert_eq!(screens[0]["name"], "demo.screen");
    assert_eq!(screens[0]["project"], "demo_web");
    assert_eq!(screens[0]["port"], 45001);
    assert_eq!(screens[0]["running"], false);
    assert_eq!(screens[0]["url"], "http://127.0.0.1:45001/");
    let _ = fs::remove_dir_all(&app);
}

#[test]
fn screen_status_and_logs_return_tail() {
    let app = temp_app("status");
    let request = json!({
        "app_dir": app.to_string_lossy(),
        "name": "demo",
        "lines": 2
    })
    .to_string();
    let (_, body) = call("post_screen_status", Some(&request));
    assert_eq!(body["code"], 200);
    assert_eq!(body["data"]["name"], "demo.screen");
    assert_eq!(body["data"]["config"]["project"], "demo_web");
    assert_eq!(body["data"]["log"]["exists"], true);
    let tail = body["data"]["log"]["tail"].as_str().unwrap();
    assert!(tail.contains("line-two"));
    assert!(tail.contains("line-three"));
    assert!(!tail.contains("line-one"));

    let request = json!({
        "app_dir": app.to_string_lossy(),
        "uuid": "uuid-demo",
        "lines": 1
    })
    .to_string();
    let (_, body) = call("post_screen_logs", Some(&request));
    assert_eq!(body["code"], 200);
    let lines = body["data"]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0], "line-three");
    let _ = fs::remove_dir_all(&app);
}

#[test]
fn missing_target_and_unknown_target_are_reported() {
    let app = temp_app("target");
    let request = json!({ "app_dir": app.to_string_lossy() }).to_string();
    let (_, body) = call("post_screen_status", Some(&request));
    assert_eq!(body["code"], 400103);

    let request = json!({
        "app_dir": app.to_string_lossy(),
        "name": "missing"
    })
    .to_string();
    let (_, body) = call("post_screen_status", Some(&request));
    assert_eq!(body["code"], 404100);
    let _ = fs::remove_dir_all(&app);
}

#[test]
fn start_without_screen_exe_returns_500300() {
    let app = temp_app("noexe");
    let request = json!({
        "app_dir": app.to_string_lossy(),
        "name": "demo"
    })
    .to_string();
    let (_, body) = call("post_screen_start", Some(&request));
    assert_eq!(body["code"], 500300);
    let _ = fs::remove_dir_all(&app);
}

#[test]
fn clis_rejects_unknown_command() {
    let app = temp_app("clis");
    let request = json!({
        "app_dir": app.to_string_lossy(),
        "name": "demo",
        "command": "nope"
    })
    .to_string();
    let (_, body) = call("post_screen_clis", Some(&request));
    assert_eq!(body["code"], 400103);
    let _ = fs::remove_dir_all(&app);
}

#[test]
fn post_chat_lists_screens_from_natural_language() {
    let app = temp_app("chat-list");
    let request = json!({
        "app_dir": app.to_string_lossy(),
        "prompt": "列出大屏"
    })
    .to_string();
    let (rc, body) = call("post_chat", Some(&request));
    assert_eq!(rc, 0);
    assert_eq!(body["code"], 200);
    assert_eq!(body["data"]["ok"], true);
    assert_eq!(body["data"]["action"], "list");
    let content = body["data"]["content"].as_str().unwrap();
    assert!(content.contains("demo.screen"));

    let request = json!({
        "app_dir": app.to_string_lossy(),
        "prompt": "查看 玉门98 大屏状态"
    })
    .to_string();
    let (_, body) = call("post_chat", Some(&request));
    assert_eq!(body["data"]["ok"], true);
    assert_eq!(body["data"]["action"], "status");
    let content = body["data"]["content"].as_str().unwrap();
    assert!(content.contains("demo.screen"));
    assert!(content.contains("未运行"));

    let request = json!({
        "app_dir": app.to_string_lossy(),
        "prompt": "启动 yumen98 大屏"
    })
    .to_string();
    let (_, body) = call("post_chat", Some(&request));
    assert_eq!(body["data"]["action"], "start");
    // 测试目录没有 screen 可执行文件，应返回可读失败信息而不是 panic。
    assert_eq!(body["data"]["ok"], false);
    assert!(body["data"]["content"]
        .as_str()
        .unwrap()
        .contains("screen 可执行文件"));
    let _ = fs::remove_dir_all(&app);
}
