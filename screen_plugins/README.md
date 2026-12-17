# screen_plugins

`common_plugins` 中的 `screen` 数字大屏操作插件。用于在 AI 对话（`chat_plugins`）中查询、启动、停止、刷新和调试 `screen` 大屏。

| 项 | 内容 |
| --- | --- |
| 包名 | `screen_plugins` |
| 版本 | `0.1.7` |
| UUID | `7c140b51-e09c-44b8-b7dd-b28cbd9bd740` |
| 类型 | `design_plugins`（`plugins_type: chat_plugins`） |
| 适用 | `targets: ["common"]`，`use_ai: true` |
| 产物 | `target/release/screen_plugins.dll` / `libscreen_plugins.so` / `libscreen_plugins.dylib` |
| HTTP 端点 | `POST http://127.0.0.1:44944/screen_plugins` |
| 对话入口 | `post_chat`（chatllm `chat_plugins` 阶段回调） |
| FFI 工具 | `screen_list`、`screen_status`、`screen_start`、`screen_stop`、`screen_clis`、`screen_logs`、`screen_read_source`、`screen_edit`、`screen_publish`、`screen_first_load`、`screen_first_load_apply` |
| MCP | `mcp.json`（包根，内联工具定义） |
| 提示词 | `prompts.json`（对话检索关键词） |
| 技能 | `skills/screen_plugins_control.md`、`skills/screen_plugins_clis.md` |
| 任务流 | `taskflow.json`（`ffi_symbol: post_chat`） |

## 目录

```text
screen_plugins/
├── Cargo.toml
├── Cargo.lock
├── dytes.json
├── mcp.json
├── prompts.json
├── taskflow.json
├── docs/
│   └── ffi.md
├── skills/
│   ├── screen_plugins_control.md
│   └── screen_plugins_clis.md
├── src/
│   ├── lib.rs
│   ├── ffi/
│   │   ├── mod.rs
│   │   └── screen.rs
│   └── utils/
│       ├── mod.rs
│       ├── cjson.rs
│       ├── screen.rs
│       └── chat.rs
├── tests/
│   └── ffi_validation.rs
└── README.md
```

## 操作与目录

- 工作目录：`<app_dir>/screen/*.screen`；`screen.json` 提供 `port` / `project` / `file_uuid`；
- 可执行文件：优先 `SCREEN_EXE`，其次 `<app_dir>/apps/screen/screen.exe`；
- 状态：`<work_dir>/run.pid` 与 `logs/screen.log`；
- 目标参数：`work_dir`、`name`、`uuid`、`project`、`port` 任一；`name` 支持 `yumen98`、`yumen_screen98`、`yumen98.screen`。

## 工具

| 工具 | 说明 |
| --- | --- |
| `screen_list` | 列出所有大屏工作目录及运行状态 |
| `screen_status` | 查询配置、PID、端口、可执行文件与最近日志 |
| `screen_start` | 停止旧实例后按 `start` / `debug` 启动，可指定 `size`、`watch` |
| `screen_stop` | 停止目标大屏实例 |
| `screen_clis` | 发送 `reload` / `devtools` / `size` / `eval` / `fullscreen` / `windowed` / `quit` |
| `screen_logs` | 读取 `logs/screen.log` 末尾若干行 |

## 对话入口

- 发送「开始编辑 <项目> 文件了」（如 `开始编辑 yumen_screen98 文件了。`）会定位 screen 并记住最近编辑目标，后续不带大屏名称的指令（如「整个背景还是选择使用logo的主题色。」「将背景改的更加暖色调一些。」「这种颜色就行#FF8C42」）自动作用于该大屏；
- 背景支持暖色/主题色关键词（映射 `#FF8C42`）和 `#hex`，写入 `assets/css/base.css` 与部署 `base.css`，由 screen 的本地 `web_watch` 自动刷新预览；
- 「预览发布 / dry-run」只执行 `dytes publish --dry-run`；「发布新版本 / 更新发布」会升级版本、重新打包并调用 `dytes publish` 发布。

`post_chat` 接收 chatllm 的 `chat_plugins` 请求，自动解析常见中文意图（列出大屏、查看状态、启动/停止、刷新、全屏、调整窗口、执行脚本、查看日志），匹配目标大屏并调用对应操作，返回用户可读的 `data.content`。也支持显式 `action` 字段直接指定操作。

## 首次加载优化

- screen 首次加载项目页面时，通过 `screen_first_load` 获取隐藏对话 id（`screen.json.file_uuid`）、压缩的代码结构摘要与优化提示词；
- 调用方按 chatllm 规范调用 `/chatllm` `message`（`skip_plugins: true`）创建隐藏对话（`show_status=2`，不在对话列表显示），AI 返回代码结果；
- 再调用 `screen_first_load_apply` 解析 JSON ops，应用到源码/部署文件并触发热刷新；
- 每次改动写入 `<work_dir>/logs/optimize-<UTC>-<project>.log`，并在 `logs/screen.log` 追加 `[first_load]` 记录。

## 构建与测试

```bash
cargo test
cargo build --release
dytes check .
```

## 安装

```bash
dytes install plugin screen_plugins
```

本地联调时可将本目录复制到 `plugins/screen_plugins/`，将动态库复制到 `libary/screen_plugins.dll`，再调用 `plugin_lib` 的 `install_plugin`（`dir` 指向 `plugins/screen_plugins`）导入 `plugins.db`、skills、prompts 与 taskflow。
