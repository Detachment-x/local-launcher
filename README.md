# Local Launcher —— v1 骨架（Rust + Tauri）

个人自用的本地启动器替代品骨架，从零写成，不复制原程序的代码、
图片、文案、图标、皮肤。只做能跑起来的最小骨架，不是完整产品。

## 已确认的范围

- 技术栈：Rust + Tauri；插件：脚本插件（清单 + 脚本，子进程调用）；
  配置：程序目录 `data/`（便携，全新 JSON 格式，不用原程序格式）。
- 核心只留：搜索框、本地搜索、触发词分发、插件加载。
  小程序全部做插件，核心里不留任何小程序。
- 不做：四边框、局域网、账号/签到/云同步、联网校验/自动更新/统计、
  插件商店、内嵌网页运行环境。
- 隐私硬性要求：核心不联网、不上传、不统计、不读文件内容、
  不记按键/剪贴板；插件子进程隔离、超时 3 秒、不得读写核心配置、
  不得后台常驻；联网只在用户主动触发时发生。
- Everything 不内嵌，优先复用用户本机已装的 Everything。

## 目录结构

```
local-launcher/
├── Cargo.toml            # workspace：local-launcher-core + src-tauri
├── local-launcher-core/         # 纯 Rust 核心库（无 GUI 依赖，可独立测试）
│   └── src/
│       ├── lib.rs
│       ├── config.rs     # 配置（data/*.json 全新格式）
│       ├── registry.rs   # 触发器注册表（关键字 + 插件同一张表）
│       ├── dispatcher.rs # 输入解析 → 触发词分发 → 默认搜索
│       ├── search.rs     # 搜索后端：Everything CLI / 目录遍历兜底
│       └── plugin.rs     # 脚本插件加载 + 子进程调用（3 秒超时）
├── src-tauri/            # Tauri 壳：窗口、全局快捷键、托盘、命令桥接
├── src/                  # 前端（原生 HTML/JS，无构建步骤，无网络请求）
├── data/                 # 示例配置（config/keywords/search-engines/plugins）
└── plugins/              # 示例插件
    ├── calc/             # 计算器（Python 标准库，ast 安全求值）
    └── notes/            # 记事本（只写插件自己的 data 目录）
```

## 本机（Linux）验证

```sh
# 核心库测试（已通过：26 个测试）
cargo test -p local-launcher-core

# 端到端冒烟（真实配置 + 插件 + 算式直输）
cargo run -p local-launcher-core --example smoke

# Windows 目标类型检查（Tauri 壳 + 核心，含双击 Ctrl、IPC、开机启动）
# 需要一个 llvm-rc 桩（见 tools/check-only-stub/，仅供 cargo check，
# 绝不能用于 cargo build）；/tmp 下的桩会被系统清理，不要只放 /tmp。
export PATH="$PWD/tools/check-only-stub:$HOME/.cargo/bin:$PATH"
cargo check -p local-launcher --target x86_64-pc-windows-msvc
cargo check -p local-launcher --target x86_64-pc-windows-msvc --tests
```

Linux 需要 Tauri 图形依赖才能编译 Tauri 壳：

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev \
  libjavascriptcoregtk-4.1-dev
```

## Windows 上验证（目标平台）

```powershell
# 1. 安装 Rust（rustup）与 Node.js
# 2. 安装 WebView2（Windows 10/11 一般自带）
# 3. 在项目目录运行：
cargo tauri dev
#    或打包：
cargo tauri build
```

Windows 上需要另外验证的点：

1. **唤出**：默认快捷键是双击 Ctrl（`data/config.json` 的
   `hotkey` 为 `Ctrl+Ctrl`，可在设置里改，改后重启生效）。
   也可改成 `Ctrl+Space` 等组合键。
2. **Everything**：启动你自己的 Everything。优先走本机 IPC 查询；
   若 IPC 不通，会自动降级到 `es.exe`（需 `es.exe` 在 PATH 里或
   Everything 安装目录下）；两者都没有时，搜索框显示降级提示行，
   可在设置里启用自建索引兜底。
3. **插件**：`calc` / `notes` 插件需要本机有 Python（`python` 命令）。
   试 `calc 6+6`、`note add 测试`、`note list`，以及算式直输
   `6+6=`、`sqrt(16)=`。
4. **托盘**：托盘图标菜单有显示搜索框 / 设置 / 退出。
5. **开机启动**：设置里勾选后，检查注册表
   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下是否有
   `LocalLauncher` 值；取消勾选后应消失。

## 已知缺口（v1 骨架故意未做 / 待下一步）

1. **双击 Ctrl 唤出**：已实现（`src-tauri/src/double_ctrl.rs`，Windows
   底层键盘钩子 `WH_KEYBOARD_LL`，两次 Ctrl 按下间隔默认 500ms，
   按住不重复触发，不吞按键）。默认快捷键已改回 `Ctrl+Ctrl`
   （`data/config.json`），改快捷键后需重启生效；`Ctrl+Space` 等
   组合键仍走全局快捷键插件。
2. **Everything IPC**：已实现（`local-launcher-core/src/search.rs` 的
   `EverythingIpcBackend`，QUERY2W 窗口消息，本机 IPC 为首选，
   `es.exe` 命令行降级）。不开 HTTP/ETP 服务。IPC 的线格式与回复
   解析有单元测试覆盖；但未在真实 Windows + Everything 环境实测，
   首次在 Windows 上用时请按下面步骤验证，失败时会自动降级到
   es.exe，不会卡住。
3. **自建索引兜底**：已接通。设置里有“启用自建索引兜底”开关与
   搜索目录输入框（留空 = 用户主目录），保存后立即生效。
4. **快捷启动 / 综合导航 / 网址导航大库 / 收藏夹搜索 / 皮肤编辑器**：
   均不在 v1 范围内，按功能规格第 8 节待用户确认后逐个加。
5. **图形计算器**：不在 v1 范围内。算式直输已实现：搜索框直接输
   `6+6=`、`sqrt(16)=` 即出结果（核心安全求值，不用插件），
   不带 `=` 的算式仍走本地搜索。
6. **开机启动**：已接通。设置里勾选后写入 Windows Run 键
   （`HKCU\...\Run`，值名 `LocalLauncher`），默认关；设置页
   显示实际注册状态。改动后立即生效，不用重启。
7. **剪贴板复制**：前端用浏览器剪贴板 API；`copy_text` 动作不经过 Rust。
8. 插件运行时只支持 `python` / `powershell` / `node` / `exe`；
   Windows 上 `python` 需用户自己装好并在 PATH 里。

## 干净清单（实现时遵守，勿回退）

- 不引入任何联网、统计、上报代码；不读用户文件内容；不记按键/剪贴板。
- 不复制原程序的代码、图片、文案、图标、皮肤、配置文件格式。
- 插件只从本地 `plugins/` 加载，不做插件商店与在线下载。
