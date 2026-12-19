# screen_plugins FFI

`screen_plugins` 导出 cyctron / chatllm 可调用的 JSON FFI 函数，编译为 `cdylib`（`screen_plugins.dll` / `screen_plugins.so` / `screen_plugins.dylib`）。

## 调用约定

```c
int (*)(const char *json_in, char *json_out);
```

| 约定 | 说明 |
| --- | --- |
| 输入 | NUL 结尾的 UTF-8 JSON 对象 |
| 输出 | 调用方提供 1 MiB 缓冲区（含结尾 NUL） |
| 返回值 | `0` 已写入；`-1` 输出指针为空；`-2` 缓冲区不足 |
| 响应 | `{"code":200,"data":{...},"msg":"success"}`；错误时 `code != 200`、`data: null`、读取 `msg` |

HTTP 形态（cyctron 会把方法名转小写并拼接 `post_<FFI-Symbol>`）：

```http
POST http://127.0.0.1:44944/screen_plugins
Content-Type: application/libary
FFI-Symbol: screen_list

{}
```

## 导出函数

| FFI-Symbol | 导出函数 | 说明 |
| --- | --- | --- |
| `screen_list` | `post_screen_list` | 列出 screen 大屏及状态 |
| `screen_status` | `post_screen_status` | 查询单个大屏状态与日志 |
| `screen_start` | `post_screen_start` | 启动大屏 |
| `screen_stop` | `post_screen_stop` | 停止大屏 |
| `screen_clis` | `post_screen_clis` | 发送 clis 调试命令 |
| `screen_logs` | `post_screen_logs` | 读取大屏日志末尾 |
| `screen_read_source` | `post_screen_read_source` | 读取 screen 对应 web 项目源文件（index.html / js / css） |
| `screen_edit` | `post_screen_edit` | 按预设/替换/write_file 修改源码，有构建脚本时自动构建并同步部署目录触发自动刷新 |
| `screen_sync` | `post_screen_sync` | 构建并快速同步到 screen 部署目录（更新工作目录 dytes.json 的 dependencies-web 与 dytes.lock），不发布 |
| `screen_publish` | `post_screen_publish` | 升级版本、构建（deno task build / pack）并执行 `dytes publish` + 同步部署 |
| `screen_first_load` | `post_screen_first_load` | 首次加载：生成隐藏对话 id、压缩代码摘要与优化提示词 |
| `screen_first_load_apply` | `post_screen_first_load_apply` | 解析 AI 返回的 JSON ops，应用到目录并写改动日志 |
| `chat` | `post_chat` | 对话入口（chatllm `chat_plugins` 阶段回调） |

`screen_edit` / `screen_sync` / `screen_publish` / `screen_first_load_apply` 的响应 `data` 额外包含
`workspace` 字段（`{ ok, upgrade }` 或 `{ ok: false, error }`），表示本次变更是否已通过
`workspace_lib.post_upgrade_screen_design` 记录为设计文件升级（失败不阻断主操作）。

## 目标选择

除 `screen_list` 与 `chat` 外，操作类接口需要目标，可用字段任一：

- `work_dir`：工作目录绝对路径或 `.screen` 目录名；
- `name`：`yumen98` / `yumen_screen98` / `yumen98.screen` / `yumen98_screen_web` 等；
- `uuid` / `file_uuid`：`screen.json` 的 `file_uuid`；
- `project`：`screen.json` 的 `project`；
- `port`：`screen.json` 的端口。

可选 `app_dir` 指定应用根目录；缺省按 `SCREEN_APP_DIR` 环境变量、当前目录、可执行文件目录依次查找包含 `screen/` 或 `apps/screen/` 的目录。

## 接口

### screen_list

请求：`{ "app_dir": "E:\\" }`（`app_dir` 可选）

响应 `data`：

```json
{
  "app_dir": "E:\\",
  "screen_root": "E:\\screen",
  "screen_exe": "E:\\apps\\screen\\screen.exe",
  "count": 2,
  "screens": [
    {
      "name": "yumen98.screen",
      "work_dir": "E:\\screen\\yumen98.screen",
      "file_uuid": "7bb8ddb2-e6a1-4f12-a581-3eb22a894eb3",
      "file_name": null,
      "project": "yumen98_screen_web",
      "port": 45001,
      "url": "http://127.0.0.1:45001/",
      "running": false,
      "pid": null,
      "stale_pid": null,
      "description": "玉门98 数字大屏（screen 工作目录）"
    }
  ]
}
```

### screen_status

请求：`{ "name": "yumen98", "lines": 20, "max_bytes": 8192 }`

响应 `data`：`entry_json` 字段 + `config`（`screen.json` 内容）+ `log`（`path` / `exists` / `size` / `lines` / `tail` / `truncated`）+ `screen_exe`。

### screen_start

请求：

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| 目标字段 | - | 是 | `work_dir` / `name` / `uuid` / `project` / `port` 任一 |
| `mode` | string | 否 | `start`（默认）或 `debug` |
| `size` | string | 否 | 窗口尺寸 `宽x高`，仅窗口形态生效 |
| `watch` | bool | 否 | 是否传 `--watch` 开启 WebView 监听 |
| `wait_ms` | integer | 否 | 等待端口就绪的毫秒数，默认 1500 |

行为：若目标已有存活实例，先执行 `screen stop --work-dir <dir>`，再 `spawn` 运行：

```text
screen <mode> --work-dir <dir> [--size <WxH>] [--watch]
```

响应 `data`：`name` / `work_dir` / `mode` / `pid` / `port` / `url` / `ready` / `restarted` / `previous_pid` / `screen_exe` / `size`。

### screen_stop

请求：目标字段。

行为：执行 `screen stop --work-dir <dir>`。

响应 `data`：`exit_code` / `success` / `stdout` / `stderr` / `name` / `work_dir` / `running` / `pid`。

### screen_clis

请求：

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| 目标字段 | - | 是 | 同上 |
| `command` | string | 是 | `reload` / `devtools` / `size` / `eval` / `fullscreen` / `windowed` / `quit` |
| `size` | string | `size` 必填、`windowed` 可选 | 窗口尺寸 |
| `script` | string | `eval` 必填 | 要执行的 JavaScript |

行为：执行 `screen clis <command> [参数] --work-dir <dir>`。

响应 `data`：`exit_code` / `success` / `stdout` / `stderr` / `name` / `work_dir` / `command` / `sent`。

### screen_logs

请求：目标字段 + 可选 `lines`（默认 40）、`max_bytes`（默认 8192，范围 256~65536）。

响应 `data`：`path` / `exists` / `size` / `lines` / `tail` / `truncated` / `name` / `work_dir`。

### chat（post_chat）

供 chatllm 的 `chat_plugins` 阶段调用。请求可包含 `prompt` 或结构化字段；响应始终为 `code=200`，`data`：

```json
{
  "ok": true,
  "action": "list",
  "content": "找到 2 个 screen 大屏：...",
  "result": {}
}
```

支持的自然语言意图：

- 列表：列出/有哪些大屏/所有大屏/大屏列表；
- 状态：查看大屏状态/是否运行/配置；
- 日志：查看大屏日志/日志；
- 启动：启动/打开/运行 + 大屏名称（含 `debug`/调试时使用 debug 形态）；
- 停止：停止/关闭/结束/退出；
- 刷新：刷新/重载/重新加载；
- 窗口：全屏/退出全屏/调整大小（识别 `宽x高`）/windowed；
- 脚本：执行脚本/eval（支持反引号或冒号后的脚本）；
- 调试工具：开发者工具/devtools；
- 读取源码：读取源码/源文件/先读取一次screen中的源文件（`action=read_source`，可带 `file`）；
- 修改代码（`action=edit`）：去掉边框、只保留视频和列表、精简布局、列表变窄（可带宽度）、隐藏/显示标题栏、背景颜色（中文色名或 `#hex`/`rgb(...)`）、标题/列表标题改成 XXX、把「A」换成「B」；
- 发布版本（`action=publish`）：发布/发布新版本/升级次版本并发布（`bump` 默认 `patch`，支持 `minor`/`major` 或显式版本号如 `0.2.2`）。

若成功匹配到唯一大屏可省略名称；存在多个大屏且无法匹配名称时返回可选列表与提示。

## 错误码

| 码 | 含义 |
| --- | --- |
| `200` | 成功 |
| `400100` | `json_in` 为空指针 |
| `400101` | 请求不是 UTF-8 |
| `400102` | 请求 JSON 非法 |
| `400103` | 参数缺失或类型错误（目标、mode、size、command、script 等） |
| `404100` | 未找到 screen 工作目录 / 目标不匹配 |
| `500300` | 未找到 screen 可执行文件或启动失败 |
| `500301` | 执行 screen 命令失败 |


### screen_read_source

请求：目标字段 + 可选 `file`（默认 `assets/css/base.css`）、`max_chars`。

响应 `data`：`screen` / `work_dir` / `project` / `source_dir` / `deploy_dir` / `files` / `file` / `source_exists` / `content` / `deployed_path` / `deployed_exists` / `deployed_content`。

### screen_edit

请求：目标字段 + `ops`（数组）或 `preset`（单个 kind）或 `old`/`new`（文本替换）。`ops[].kind` 支持：`remove_borders`、`minimal_layout`、`narrow_list`（`width`）、`hide_header`、`show_header`、`background_color`（`color`）、`set_title` / `set_list_title`（`value`）、`replace_text`（`file` / `old` / `new`）。

行为：写入 `assets/css/base.css`（或 `src/app.ts`）及打包后的 `assets/*_base_*.css` / `*_app_*.js`，并同步 `<work_dir>/web/<project>/` 部署文件；screen 的 `web_watch` 检测到变动后自动刷新页面。

响应 `data`：`screen` / `project` / `source_dir` / `deploy_dir` / `applied` / `changed_files` / `live_reload`。

### screen_publish

请求：目标字段 + 可选 `bump`（`patch` 默认 / `minor` / `major`）、`version`（显式版本号）、`dry_run`、`force`。

行为：修改 `dytes.json` / `deno.json` 等版本号 → 依次执行 `deno task pack src/videoplayer.ts`、`src/app.ts`、`assets/css/base.css` → `dytes publish --dir <source_dir>`；成功后把新的 `*_base_*.css` / `*_app_*.js` 同步到部署目录触发热刷新。

响应 `data`：`screen` / `project` / `source_dir` / `old_version` / `new_version` / `pack` / `publish` / `synced_deploy_files`。


### screen_first_load

请求：`{ "project": "yumen98_screen_web", "force": false }`（或 work_dir/name 等目标字段）。

- 以 `screen.json.file_uuid` 作为隐藏对话 id（`show_status=2`），查询 `dialogue` 表；`message_count >= 2` 视为已完成，返回 `first: false`；
- `force: true` 强制重新生成摘要；
- 首次返回 `first: true`、`dialogue_id`、`title`、`summary`（压缩后的代码结构摘要：文件/清单/CSS 变量与关键规则/JS 声明结构/HTML 结构/screen_plugins 注入块）与 `prompt`（要求 AI 只返回 JSON `{summary, ops}`）。

### screen_first_load_apply

请求：`{ "project": "...", "dialogue_id": "...", "content": "<AI 返回>" }`。

- 从 `content` 的 JSON 代码块解析 `{summary, ops}`，白名单过滤 ops（remove_borders / minimal_layout / narrow_list / hide_header / show_header / background_color / set_title / set_list_title / replace_text）；
- 逐个应用到源码与部署文件（`apply_css_ops`），触发 screen `web_watch` 自动刷新；
- 每次调用生成改动日志 `<work_dir>/logs/optimize-<UTC>-<project>.log`，并在 `<work_dir>/logs/screen.log` 追加 `[first_load]` 行。
