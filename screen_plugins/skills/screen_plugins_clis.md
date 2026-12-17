# screen_plugins clis 调试命令

向运行中的 `screen` 大屏实例发送调试命令，无需重启窗口。

## 触发条件

用户要求刷新大屏、调整大屏窗口大小、进入/退出全屏、打开开发者工具、在大屏页面执行 JavaScript，或结束正在运行的大屏。

## 命令

通过 `screen_clis` 工具发送，`command` 取值：

| command | 说明 | 额外参数 |
| --- | --- | --- |
| `reload` | 重新加载当前页面 | 无 |
| `size` | 调整窗口大小 | `size`（例如 `1280x800`） |
| `fullscreen` | 进入全屏（core 形态保持全屏） | 无 |
| `windowed` | 退出全屏，可指定窗口尺寸 | `size`（可选） |
| `devtools` | 打开 DevTools（需 debug / watch 形态） | 无 |
| `eval` | 在页面中执行 JavaScript | `script` |
| `quit` | 通知实例优雅退出 | 无 |

底层等价命令：

```text
screen clis reload     --work-dir <dir>
screen clis size 1280x800 --work-dir <dir>
screen clis eval "document.title" --work-dir <dir>
screen clis fullscreen --work-dir <dir>
screen clis windowed 960x600 --work-dir <dir>
screen clis devtools   --work-dir <dir>
screen clis quit       --work-dir <dir>
```

## 规则

1. 目标大屏必须已在运行；若未运行，先提示用户启动大屏；
2. `size` 格式为 `宽x高`（如 `1280x800`），数值必须大于 0；
3. `eval` 的 `script` 不能为空；优先使用对话中反引号包裹的脚本文本；
4. 命令执行返回退出码、stdout 与 stderr，按原样向用户汇报关键输出；
5. 停止大屏优先使用 `screen_stop`，不要用 `eval` 修改页面来替代停止操作。
