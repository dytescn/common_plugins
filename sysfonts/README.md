# sysfonts

system fonts plugin：列出系统已安装字体、把字体文件安装到系统（全系统安装）与导出系统字体文件。

## 工具

| 工具 | 输入 | 说明 |
| --- | --- | --- |
| `system_fonts` | `{}` | 列出系统已安装字体名 |
| `install_font` | `{ "font_path": "..." }` | 安装字体文件到系统字体目录（全系统，需要管理员权限） |
| `export_font` | `{ "font_path": "..." }` | 导出字体文件（路径或已安装字体名）到当前工作目录 |

## 安装位置

| 平台 | 目标目录 | 额外操作 |
| --- | --- | --- |
| Windows | `%SystemRoot%\Fonts` | 写入 HKLM `SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts`，调用 `AddFontResourceExW` 并广播字体变更 |
| Linux | `/usr/share/fonts` | 无需 root 时返回权限错误；成功后执行 `fc-cache -f` |
| macOS | `/Library/Fonts` | — |

`font_path` 支持相对路径，相对于调用方的工作目录（dytes 执行 `setup.json` 时为应用根目录）。
同一字体重复安装是幂等的：目标文件已存在且大小一致时跳过复制，但仍确保注册表与字体加载。

## FFI 协议

符号同时导出 `install_font` / `post_install_font`、`system_fonts` / `post_system_fonts`、
`export_font` / `post_export_font`。输入为 JSON 字符串，输出为
`{"code":200,"data":{...},"msg":"success"}`，失败时 `code` 非 200 且 `msg` 给出原因。

## 测试

```bash
cargo test
cargo build --release
```
