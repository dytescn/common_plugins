# screen_plugins

`common_plugins` 中的 `screen` 数字大屏操作插件。用于在 AI 对话（`chat_plugins`）中查询、启动、停止、刷新和调试 `screen` 大屏，以及读写 screen 项目源码（screen 是静态网页加载器：`web/index.html` + js + css）、快速同步与发布版本。

| 项 | 内容 |
| --- | --- |
| 包名 | `screen_plugins` |
| 版本 | `0.1.10` |
| UUID | `7c140b51-e09c-44b8-b7dd-b28cbd9bd740` |
| 类型 | `design_plugins`（`plugins_type: chat_plugins`） |
| 适用 | `targets: ["common"]`，`use_ai: true` |
| 产物 | `target/release/screen_plugins.dll` / `libscreen_plugins.so` / `libscreen_plugins.dylib` |
| HTTP 端点 | `POST http://127.0.0.1:44944/screen_plugins` |
| 对话入口 | `post_chat`（chatllm `chat_plugins` 阶段回调） |
| FFI 工具 | `screen_list`、`screen_status`、`screen_start`、`screen_stop`、`screen_clis`、`screen_logs`、`screen_read_source`、`screen_edit`、`screen_sync`、`screen_publish`、`screen_first_load`、`screen_first_load_apply` |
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
| `screen_read_source` | 读取项目源文件（默认 `assets/css/base.css`，支持 index.html / js / css） |
| `screen_edit` | 修改源码（预设 / replace_text / write_file），有构建脚本时自动构建同步，并调用 workspace_lib 记录设计文件升级 |
| `screen_sync` | 构建并快速同步到部署目录，更新工作目录 `dytes.json`（`dependencies-web`）与 `dytes.lock` 触发热刷新，并调用 workspace_lib 记录设计文件升级 |
| `screen_publish` | 升版本 + 构建 + `dytes publish` + 同步部署，成功后调用 workspace_lib 记录发布版本升级 |
| `screen_first_load` / `screen_first_load_apply` | 首次加载优化（压缩摘要 → AI → 应用 ops），有改动时调用 workspace_lib 记录升级 |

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

## 0.1.8 优化要点

- **通用源码定位**：`screen.json` 的 `project_dir` → 环境变量 `SCREEN_PROJECT_ROOTS`（`;` 分隔）→ 工作目录上级/当前目录 → 默认源码根；不再硬编码项目前缀（`yumen`）或特定文件名。
- **index.html / js / css 读写**：`screen_read_source` 默认返回源码 + 部署文件；`screen_edit` 支持 `replace_text` / `write_file`，`file` 支持简称（`html`、`css`、`ts`、`js`）。
- **快速同步 `screen_sync`**：优先调用项目 `scripts/build.ts --sync --work-dir <dir>` 或 `deno task sync`，旧项目退回按 `dytes.json` exports 复制并更新 `dytes.lock`；`screen_edit` 改完源码后会自动同步。

## 0.1.9 修正（按 screen 1.0.14 实测逻辑）

- screen 运行时读取 `<work-dir>/dytes.json` 的 `dependencies-web` 定位项目并扫描 `<work-dir>/web/<project>/` 下的 `.js`/`.css` 生成 `web/index.html`，**不读取 `dytes.lock`**；
- `screen_sync` / legacy 同步在写部署文件的同时更新 `<work-dir>/dytes.json` 的 `dependencies-web[project] = 版本`（缺失时创建最小 app 清单），并保留 `dytes.lock` 更新以兼容 dytes 安装器；
- `screen.json` 由 screen 自身使用的字段为 `version` / `port` / `project` / `url`（扩展字段会被忽略），源码定位仍优先 `screen.json` 的 `project_dir`（screen_plugins 扩展字段）、`SCREEN_PROJECT_ROOTS` 与参数 `project_dir`。
- **快速发布**：`screen_publish` 只改 `dytes.json` / `deno.json` 版本号，调用 `deno task build`（旧项目 `deno task pack`），`dytes publish` 后自动同步部署；不再直接改写打包产物。

## 0.1.10 变更：workspace 文件管理联动

`screen_edit` / `screen_sync` / `screen_publish` / `screen_first_load_apply` 成功后会调用
`./libary/workspace_lib.*` 的 `post_upgrade_screen_design`，把本次变更记录为 workspace 设计文件的升级：

- 写 `design_versions`（版本记录）、`design_version_objects`（`db_name` = 文件 uuid、`collection` = `objects`、
  `object_uid` = 版本 uuid、`object_info` 含 project / work_dir / web 版本与文件摘要）、
  `design_file_logs`（`design_uid` = 文件 uuid，`action` = `upgrade`，`remark` 为来源 action），
  并更新 `design_files.latest_version_uuid` / `latest_version_name`；
- 手动 `screen_publish`（`dry_run=false` 且发布成功）记录发布版本号；`dry_run` 不记录；
- 补齐工作目录 `screen.json` 缺失的 `file_uuid` / `file_name` / `project` / `project_dir`（不覆盖已有值）；
- 各接口返回体新增 `workspace` 字段：`{ "ok": true, "upgrade": {...} }` 或
  `{ "ok": false, "error": "..." }`；未注册的 screen 文件或 workspace_lib 不可用不会阻断 screen 操作。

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
