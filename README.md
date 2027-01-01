<p align="center">
  <img src="assets/icon.png" width="128" alt="Link Start Logo" />
</p>

# Link Start

跨平台（macOS / Windows / Linux）Raycast 风格效率启动器，采用 Cargo Workspace 三层解耦架构：

- `crates/link-start-core`：纯业务逻辑、声明式插件协议、双模式 `CommandProvider`、Frecency 排序、拼音预处理、`nucleo-matcher` 权重搜索引擎，以及内置计算器、网页搜索与系统控制命令 Provider（零 UI / 零 OS 依赖）。
- `crates/link-start-sys`：跨平台系统集成层（三平台条件编译应用扫描、UTF-16 本地化名称解析、分离进程启动、剪贴板、`config.json`/`usage.json` 原子持久化、`global-hotkey` 异步桥接、外部进程插件宿主）。
- `crates/link-start-ui`：GPUI + `gpui-kit`（内置 `gpui-component`）桌面薄外壳（产物二进制名为 `link-start`）。
- `assets/`：跨平台应用图标与桌面入口资源（1024px 主图 `icon.png`、含完整 Retina `@2x` 规格的 `icon.icns`、Windows 混合规格 `icon.ico`、UI/Linux 用 `icon-256.png` 及 `link-start.desktop`）。
- `examples/plugins/hello-plugin`：零依赖 Python 3 外部动态插件示例。
- `.github/workflows/ci.yml` / `release.yml`：macOS / Windows / Linux 三端自动编译、测试与标签发布（自动打包 `.dmg` / `.zip` / `.tar.gz` 与 `SHA256SUMS.txt`）工作流。

## 本机编译与验证步骤

### 1. 环境准备（macOS）
1. 安装 Rust 工具链：
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```
2. 从 App Store 安装完整版 Xcode（编译 GPUI Metal Shader 必需），并切换开发者目录：
   ```bash
   sudo xcode-select -s /Applications/Xcode.app/Contents/Developer
   xcrun -sdk macosx metal -v
   ```

### 2. 分阶段验证命令
```bash
cargo fetch
cargo tree -d                                   # 确认无 gpui 版本分裂
cargo check --workspace                         # 校验三层 Workspace 编译
cargo test -p link-start-core                   # 运行核心引擎、拼音、Frecency、计算器与插件协议单测
cargo run -p link-start-sys --example scan_apps # 实测扫描本机应用
cargo run -p link-start-ui                      # 启动 Link Start 桌面端
```

## 内置效率能力

- **中英文与拼音混搜**：支持汉字、全拼、首字母与英文原名匹配，并结合 Frecency（使用频次 + 时间衰减）自动置顶常用应用。
- **实时计算器**：输入四则运算、括号、小数、负数或百分比（如 `128 * 3.5 + 24`）即时求值，回车复制到剪贴板。
- **快捷网页搜索**：设置 → 网页搜索可一键添加预设或自定义「前缀 + URL 模板」（如 `bd` → 百度、`gg` → Google），输入 `bd 关键词` 即用默认浏览器打开搜索结果，支持增删改且保存后立即生效。
- **快捷控制命令**：搜索 `reload`/`刷新` 重新扫描应用，`config`/`配置` 打开数据与插件目录，`quit`/`退出` 关闭进程。
- **全键盘流**：`Option + Space`（macOS）/ `Ctrl + Space`（Windows/Linux）呼出/隐藏，`↑↓` / `Ctrl+N/P` 导航，`⌘1-9` 直达前 9 项，`Esc` 清空或隐藏。
- **开机自启动与后台常驻**：设置 → 常规 → 「开机自启动」一键开启。登录系统后以 `--background` 静默拉起，不弹出窗口、不占任务栏，仅注册全局快捷键并在后台运行剪贴板监听与文件索引；随时按快捷键呼出，隐藏后继续常驻后台（`quit`/`退出` 命令才会真正结束进程）。各平台落地方式：
  - Windows：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `LinkStart` 值（当前用户，无需管理员权限）
  - macOS：`~/Library/LaunchAgents/com.linkstart.launcher.plist`（`RunAtLoad`）
  - Linux：`~/.config/autostart/link-start.desktop`（XDG Autostart）
  - 命令行手动静默启动：`link-start --background`

## 外部插件协议（任意语言即插即用）

将插件文件夹放入 Link Start 数据目录的 `plugins/` 下（macOS：`~/Library/Application Support/LinkStart/plugins/`），包含 `manifest.json` 与可执行脚本/二进制即可自动加载：

- **请求（stdin JSON）**：`{"type":"list_items"}`（静态模式）或 `{"type":"query","input":"..."}`（动态模式）。
- **响应（stdout JSON）**：`{"items":[ ...SearchItem... ]}`，详见 `examples/plugins/hello-plugin/`。
