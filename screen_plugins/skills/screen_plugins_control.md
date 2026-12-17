# screen_plugins 数字大屏操作

在 AI 对话中操作 `screen` 数字大屏：查看列表与状态、启动/停止、刷新、读取日志、发送 clis 调试命令，并可以读取/修改大屏源文件（screen 监听 web 变动自动刷新页面）、用 `dytes publish` 升级版本并发布。

## 触发条件

用户提到 screen 大屏、数字大屏、启动/打开/停止/关闭/刷新大屏、查看大屏状态或日志、调整大屏窗口大小、全屏/退出全屏、执行页面脚本等。

## 工作目录

- 大屏工作目录位于 `<app_dir>/screen/<name>.screen`（如 `E:\screen\yumen98.screen`）；
- `screen.json` 记录 `port`、`project`、`file_uuid`；`run.pid` 记录运行进程；
- 日志位于 `<work_dir>/logs/screen.log`；
- 可执行文件优先来自 `SCREEN_EXE`，其次 `<app_dir>/apps/screen/screen.exe`。

## 常用操作

| 用户意图 | 工具 / 动作 | 说明 |
| --- | --- | --- |
| 列出大屏 | `screen_list` | 列出所有工作目录、端口、项目与运行状态 |
| 查看状态 | `screen_status` | 返回配置、PID、端口、页面地址与最近日志 |
| 启动大屏 | `screen_start` | 默认 `mode=start`；调试模式用 `mode=debug`；可带 `size` |
| 停止大屏 | `screen_stop` | 调用 `screen stop --work-dir <dir>` |
| 刷新页面 | `screen_clis` + `reload` | 通知运行实例重新加载页面 |
| 查看日志 | `screen_logs` | 读取 `logs/screen.log` 末尾若干行 |
| 读取源码 | `screen_read_source` | 默认 读取 `assets/css/base.css`，可传 `file` |
| 修改代码 | `screen_edit` | 修改源文件并同步部署目录，screen 自动刷新页面 |
| 发布版本 | `screen_publish` | 升版本 + `deno task pack` + `dytes publish`，并同步部署文件 |

目标可以通过 `work_dir`、`name`、`uuid`、`project`、`port` 指定；`name` 支持 `yumen98`、`yumen_screen98`、`yumen98.screen` 等写法。

## 使用规则

1. 操作前先确认目标；存在多个大屏时必须根据用户说法匹配名称，匹配不到就先列出可选大屏；
2. 启动会先停止该工作目录已有实例，再以指定形态重新启动；
3. 运行中的窗口操作使用 `screen_clis`，不要直接结束进程；
4. 返回结果以工具响应为准，不要编造 PID、端口或日志内容；
5. 修改代码仅在用户明确描述需求时执行（如去掉边框、列表变窄、背景色、标题、文本替换等）；
6. 发布版本会改 `dytes.json` 版本号并执行 `dytes publish`，只有用户明确要求发布时执行；
7. 修改部署文件后 screen 的 `web_watch` 会自动刷新页面，无需手动 `reload`。

## 输出要求

- 用简洁中文总结执行结果，并带上关键信息：工作目录、运行状态/PID、页面地址、命令退出码；
- 失败时说明错误原因（如工作目录不存在、未找到 screen 可执行文件），并给出下一步建议。


## 读源码 / 改代码 / 发布（对话话术示例）

- 读取源码：「先读取一次screen中的源文件。」「读取源码」「查看源文件 src/app.ts」→ `action=read_source`
- 修改代码（`action=edit`）：
  - 「去掉边框」「将背景的边框去掉」→ `remove_borders`
  - 「只保留视频播放区域和视频列表区域」「精简布局」→ `minimal_layout`
  - 「列表变窄一些」「列表宽度改成 200」→ `narrow_list`
  - 「隐藏标题栏」「显示标题栏」→ `hide_header` / `show_header`
  - 「把背景改成深蓝色」「将背景颜色修改了。」→ `background_color`
  - 「把标题改成 XXX」「播放列表标题改成 XXX」→ `set_title` / `set_list_title`
  - 「把「旧文本」换成「新文本」」→ `replace_text`
- 发布（`action=publish`）：「发布新版本」「升级次版本并发布」「用 dytes publish 发布 0.2.2」→ 升级版本 → `deno task pack` → `dytes publish` → 同步部署文件 → 页面自动刷新

结构化调用也可以用 `screen_read_source` / `screen_edit` / `screen_publish` 这几个 FFI 工具。
