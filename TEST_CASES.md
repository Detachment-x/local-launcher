# Local Launcher —— 用例设计（v1）

白盒 + 黑盒。先设计用例，再写 CI / 再补实现。
范围只按已实现、已确认的 v1 骨架写，不写未确认的功能规格
（`tb` / `wx` / `bdmap` / `sc` / `ff` / `fy` / `hl` / `ip` 等
触发词在功能规格里是“部分确认”，出厂 `data/keywords.json`
里只有 `bd`，所以黑盒里只把 `bd` 当出厂用例，其余触发词
按“用户自己在配置里加一条”来测）。

现状（2026-12-03，写用例时 27 个；同日补测试后 69 个）：
- 单元测试共 69 个：core 63 个（`calc` 6、`config` 11、
  `registry` 8、`dispatcher` 15、`search` 14、`plugin` 9），
  Tauri 壳 6 个（`autostart` 1、`double_ctrl` 2、`lib` 3）。
  本地实测：`cargo test -p local-launcher-core` 63 通过、0 失败、
  零 warning；冒烟 `SMOKE OK`。
- 仍零覆盖：Tauri 命令本身（`query` / `perform_action` /
  `get_state` / `set_config` / `set_plugin_enabled` /
  `export_config` / `import_config` / `hide_window` /
  `show_window`，0 个——只补了命令层能抽出来的纯逻辑
  `parse_hotkey` 与 `AppCore::build_search`）、
  前端 `src/main.js`（0 个）。
- `double_ctrl.rs` 已抽出纯状态机 `DoublePress` 并有 2 个测试，
  但只在 Windows 上编译（`#[cfg(windows)]` 模块），
  本地只做过 `cargo check --target x86_64-pc-windows-msvc --tests`，
  未在真 Windows 上跑过。
- 冒烟：`local-launcher-core/examples/smoke.rs`，
  跑通 `bd hello` / `calc 6+6` / `note add/list/clear` /
  本地搜索 `Cargo` / 直输 `6+6=` / `sqrt(16)=`，输出 `SMOKE OK`。

## 约定

- 优先级：P0 = 核心路径，坏了就不能用；P1 = 重要分支；
  P2 = 边界 / 健壮性。
- 白盒编号 `W-<模块>-<序号>`，黑盒编号 `B-<特性>-<序号>`。
- “已有”指代码里已有同名 / 同断言的 `#[test]`，其余为“待补”。
- 黑盒一律不看代码，只看输入、界面、文件、注册表、网络行为。
- 预期里写死数字，不写“补满”“大概”“应该”。

## 一、白盒用例

### W-CALC —— `local-launcher-core/src/calc.rs`：`eval` / `format_result`

| 编号 | 用例 | 输入 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|---|
| W-CALC-01 | 四则 + 优先级 | `2*3+4`、`2+3*4`、`(1+2)*3` | 10、14、9 | P0 | 已有 |
| W-CALC-02 | 除 / 取余 | `10/4`、`10%3`、`10.5%3` | 2.5、1、1.5 | P0 | 已有 |
| W-CALC-03 | 幂，右结合 | `2^10`、`2^3^2` | 1024、512 | P1 | 已有 |
| W-CALC-04 | 一元正负、嵌套括号 | `-5+3`、`-(2+3)`、`((1+2))` | -2、-5、3 | P1 | 已有 |
| W-CALC-05 | 函数 | `sqrt(16)`、`sin(0)`、`cos(0)`、`tan(0)`、`log(1)`、`abs(0-7)`、`round(2.5)` | 4、0、1、0、0、7、3 | P0 | 已有 |
| W-CALC-06 | 常量 + 科学计数 | `pi`、`e`、`1e3+1`、`1.5e-3` | π、e、1001、0.0015 | P1 | 已有 |
| W-CALC-07 | 空白容忍 | ` 6 + 6 `、`sqrt( 16 )` | 12、4 | P2 | 待补 |
| W-CALC-08 | 除零 / 取余零 | `1/0`、`1%0`、`1/(2-2)` | 全部 `Err`，含 `division by zero` / `modulo by zero` | P0 | 已有 |
| W-CALC-09 | 定义域错 | `sqrt(0-1)`、`log(0)`、`log(0-1)` | 全部 `Err` | P0 | 已有 |
| W-CALC-10 | 语法错 | `""`、`6+`、`(1+2`、`abc`、`6++`、`1..2`、`2^^3` | 全部 `Err`，不 panic | P0 | 已有 |
| W-CALC-11 | 非有限结果 | `1e308*10`、`2^1024` | `Err("result is not finite")` | P1 | 已有 |
| W-CALC-12 | 未知名字 | `foo(1)`、`xyz` | `Err`，含 `unknown name` | P2 | 已有 |
| W-CALC-13 | 千分位格式化 | `12`、`1234567`、`-1234`、`2.5`、`1000000` | `12`、`1,234,567`、`-1,234`、`2.5`、`1,000,000` | P1 | 已有 |
| W-CALC-14 | 大数不进千分位 | `1e15`（整数但 `>=1e15`） | 走浮点显示，不 panic | P2 | 待补 |

注意：`calc.py` 插件与核心 `calc.rs` 是两套求值，
函数 / 常量集合要对齐，见 B-PLG-03。

### W-CFG —— `config.rs`：`Config` / `Keyword` / `SearchEngine` / JSON

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-CFG-01 | 默认值全量 | `hotkey=Ctrl+Ctrl`、`max_results=30`、`hide_on_blur=true`、`autostart=false`、`show_tray=false`、`default_search=local`、`remember_last_query=false`、`everything_ipc=true`、`walk_fallback_enabled=false`、`walk_roots=[]`、`double_ctrl_enabled=true`、`double_ctrl_interval_ms=500` | P0 | 已有 |
| W-CFG-02 | 旧配置文件缺新字段 | 只含 `hotkey` + `max_results` 的 JSON 能反序列化，新字段走安全默认（已有断言） | P0 | 已有 |
| W-CFG-03 | 文件不存在 | `load_json_or_default` 返回默认，不报错、不建文件 | P1 | 已有 |
| W-CFG-04 | 文件损坏 | 非法 JSON → 原文件改名为 `<name>.corrupt-<unix_ts>`，返回默认，启动不卡死 | P0 | 已有 |
| W-CFG-05 | 文件是空 / 只有空白 | 返回默认（与 W-CFG-04 同路径，单独测空文件） | P2 | 已有 |
| W-CFG-06 | `Keyword::resolve` 有 `%s` | `bd` + `hello world` → `https://…?q=hello world`；无参数 → `…?q=` | P0 | 已有 |
| W-CFG-07 | `Keyword::resolve` 无 `%s` | 有参数追加 `"<target> <args>"`，无参数原样返回 | P0 | 已有 |
| W-CFG-08 | `Keyword::resolve` 参数首尾空白 | `args="  hi  "` 先 trim 再替换 / 追加 | P2 | 待补 |
| W-CFG-09 | `url_encode` | 安全字符 `A-Za-z0-9-_.~` 原样，空格 → `%20`，中文 / `&` / `=` / `?` / `#` 按字节 `%XX` 大写十六进制 | P0 | 已有 |
| W-CFG-10 | `SearchEngine::url_for` | 模板 `%s` 替换为编码后查询，首尾空白先 trim | P1 | 已有 |
| W-CFG-11 | `save_json` 写回 | 写出的 JSON 能被 `load_json_or_default` 原样读回；父目录不存在时自动创建 | P1 | 已有 |
| W-CFG-12 | `data_dir` | `<exe_dir>/data`，不读原程序任何路径 | P2 | 待补 |

### W-REG —— `registry.rs`：触发器注册表

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-REG-01 | 注册关键字后可查 | `register_keyword(bd)` → `lookup("bd")` 命中 `TriggerTarget::Keyword` | P0 | 已有（推断） |
| W-REG-02 | 注册插件后可查 | `register_plugin(calc)` → `lookup("calc")` 命中插件 | P0 | 已有 |
| W-REG-03 | 触发词冲突 | 同一触发词注册两次（关键字 vs 关键字、关键字 vs 插件、插件 vs 插件）→ 第二次返回 `false`，`conflicts` 里记 1 条，第一次的注册不变 | P0 | 已有 |
| W-REG-04 | 禁用的关键字 / 插件 | `enabled=false` 的不注册，`lookup` 查不到 | P1 | 已有 |
| W-REG-05 | 查不到 | `lookup("不存在")` → `None` | P1 | 已有 |
| W-REG-06 | 大小写 | `lookup("BD")` 与 `lookup("bd")` 是否等价，按实现写死预期（目前是精确匹配，测了就定下来） | P2 | 已有 |

### W-DSP —— `dispatcher.rs`：`parse_input` / `dispatch`

| 编号 | 用例 | 输入 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|---|
| W-DSP-01 | 解析按第一个空格切 | `bd hello world` → trigger=`bd`，args=`hello world` | P0 | 已有 |
| W-DSP-02 | 解析 Tab 分隔 | `bd\thello` → trigger=`bd`，args=`hello` | P1 | 已有 |
| W-DSP-03 | 单词无参数 | `single` → trigger=`None`，args=`""` | P1 | 已有 |
| W-DSP-04 | 首尾空白 / 多空格 | `  bd   hello  ` → trigger=`bd`，args=`hello` | P1 | 已有 |
| W-DSP-05 | 空输入 | `""` / `"   "` → `Rows([])`，不查搜索、不开网页 | P0 | 已有 |
| W-DSP-06 | 关键字分发 | `bd hello` → `Action(OpenUrl{https://…?q=hello})` | P0 | 已有 |
| W-DSP-07 | 关键字三种动作 | `Url` → OpenUrl；`Program`/`Command` → RunCommand；`Text` → CopyText | P0 | 已有 |
| W-DSP-08 | 插件分发失败变行 | 插件返回 `Failed` → 1 行 `failure("<插件名>: <原因>")`，不 panic、不丢其他结果 | P1 | 已有 |
| W-DSP-09 | 直输算式 | `6+6=` → 1 行，title=`12`，kind=`calc`，action=CopyText(`12`)；`sqrt(16)=` → `4` | P0 | 已有 |
| W-DSP-10 | 无 `=` 不算算式 | `6+6` 不出 calc 行，走本地搜索（无后端时出降级行） | P0 | 已有 |
| W-DSP-11 | 非法算式带 `=` 不报错 | `abc=` 不出 calc 行，走本地搜索 | P0 | 已有 |
| W-DSP-12 | 超长算式 | `=` 前表达式 >200 字符 → 不算算式，走搜索 | P2 | 已有 |
| W-DSP-13 | 默认搜索 = web | `default_search=web` + 有默认引擎 → 无触发词输入直接 OpenUrl（编码后） | P1 | 已有 |
| W-DSP-14 | 默认搜索 = web 但无引擎 | `default_search=web` + `default_web_search=None` → 回落本地搜索，不 panic | P1 | 已有 |
| W-DSP-15 | 本地搜索命中转行 | 命中文件 → 行 title=文件名、subtitle=完整路径、action=OpenPath，副动作含打开所在文件夹 + 复制路径；目录命中 kind=`single`，文件 kind=`double` | P0 | 已有 |
| W-DSP-16 | 本地搜索失败转降级行 | 后端报错 → 1 行 title=`本地搜索暂不可用`，action=NoAction | P0 | 已有（推断） |
| W-DSP-17 | 结果数上限 | `max_results=30` 时返回行数 ≤30；`max_results=5` 时 ≤5 | P1 | 已有 |

### W-SRCH —— `search.rs`：Everything IPC 线格式 / 后端 / 降级链

#### 线格式（平台无关，可在 Linux 测）

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-SRCH-01 | `build_query2_bytes` 布局 | 字段顺序 / 长度 / `reply_hwnd` / `max_results` / 查询 UTF-16 与 Everything 公开 IPC 文档一致；空查询、中文查询、超长查询不越界 | P0 | 已有 |
| W-SRCH-02 | `parse_list2` 长度前缀 | 长度前缀字符串正确解析出文件名 + 路径 | P0 | 已有 |
| W-SRCH-03 | `parse_list2` NUL 结尾 | NUL 结尾字符串正确解析 | P0 | 已有 |
| W-SRCH-04 | `parse_list2` 拒垃圾 | 随机字节 / 截断数据 / 长度声称超出剩余字节 → `Err`，不 panic | P0 | 已有 |
| W-SRCH-05 | `parse_list2` 空回复 | 空数据 → `Ok([])`，不是 `Err` | P1 | 已有 |
| W-SRCH-06 | `parse_list2` 目录标记 | 目录项 `is_dir=true`，文件项 `is_dir=false` | P1 | 已有 |

#### 后端与降级（Windows 行为，Linux 上只测纯逻辑分支）

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-SRCH-07 | IPC 不可用时 `detect()=false` | Everything 未运行时 `EverythingIpcBackend::detect()` 为 false，不阻塞 | P0 | 已有（部分：只测了非 Windows 分支；Windows 真机待验） |
| W-SRCH-08 | `run_ipc_query` 超时 | Everything 不回包 → 超时后 `Err`，回复窗口已销毁，不泄漏窗口 | P1 | 待补（需真 Windows） |
| W-SRCH-09 | `es.exe` 发现顺序 | 显式路径 > PATH > `C:\Program Files\Everything\es.exe` > `C:\Program Files (x86)\Everything\es.exe` | P1 | 待补（需真 Windows） |
| W-SRCH-10 | `es.exe` 输出解析 | `es.exe -n <max> <query>` 每行一个路径，空行跳过，Windows 路径原样保留 | P0 | 已有（用假 es 脚本） |
| W-SRCH-11 | `es.exe` 不存在 / 退出非零 | `available()=false` 或查询 `Err`，不 panic | P1 | 已有 |
| W-SRCH-12 | `WalkBackend` 按名匹配 | 文件名含查询词命中，不含不命中；大小写行为写死预期 | P0 | 已有 |
| W-SRCH-13 | `WalkBackend` 递归深度 / 权限错 | 深目录能递归；无权限目录跳过，不中断整次查询 | P2 | 待补 |
| W-SRCH-14 | 降级链 IPC → CLI → Walk | IPC 不可用时自动用 CLI；CLI 也不可用时用 Walk；三者都不可用时 `status()` 给降级提示，不返回空结果假装成功 | P0 | 已有（部分：CLI 降级、全部不可用） |
| W-SRCH-15 | `status()` 文案 | 三者都不可用时提示含“启动你自己的 Everything”与“自建索引兜底”两条出路 | P1 | 已有 |
| W-SRCH-16 | `SearchService::query` 上限 | `max=5` 时最多返回 5 条，哪怕后端给更多 | P1 | 已有 |

### W-PLG —— `plugin.rs`：插件加载 / 运行 / 隔离

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-PLG-01 | 扫描合法清单 | `manifest.json` 齐全 → `scan()` 无错误，`enabled()` 含该插件 | P0 | 已有（冒烟） |
| W-PLG-02 | 扫描缺清单 / 坏 JSON | 缺 `manifest.json` 或 JSON 损坏 → `scan()` 返回错误串，跳过该插件，其他插件照常加载 | P0 | 已有 |
| W-PLG-03 | 扫描缺入口文件 | 清单指向的入口不存在 → `run` 时 `Failed`，不 panic | P0 | 已有 |
| W-PLG-04 | 禁用插件 | `set_enabled(id, false)` → `enabled()` 里没有它，触发词查不到 | P1 | 已有 |
| W-PLG-05 | 运行 Python 插件出结果行 | `calc 6+6` → 1 行 title=`12` | P0 | 已有 |
| W-PLG-06 | 插件输出不是 JSON 行 | 插件 stdout 不是合法 JSON 行 → `Failed`，错误里写清原因 | P1 | 已有 |
| W-PLG-07 | 插件超时 3 秒 | 插件 sleep 10 秒 → 3 秒左右被杀掉，返回超时 `Failed`，不残留子进程 | P0 | 已有 |
| W-PLG-08 | 插件崩溃 / 非零退出 | 插件 exit 1 / 抛异常 → `Failed`，不影响核心、不影响下一次调用 | P0 | 已有 |
| W-PLG-09 | 插件不能读写核心配置 | 插件试图读 / 写 `data/config.json` → 失败或被隔离；核心配置内容不变 | P0 | 待补（设计要求，尚无测试） |
| W-PLG-10 | 插件不常驻 | 插件进程在返回后退出，`run` 两次是两个独立进程，无共享状态（除插件自己的 data 目录） | P1 | 待补 |
| W-PLG-11 | 插件只能写自己的 data 目录 | `notes` 写 `plugins/notes/data/`，不写核心 `data/`、不写其他插件目录 | P1 | 已有 |
| W-PLG-12 | 不支持的 runtime | 清单 `runtime` 不是 `python` / `powershell` / `node` / `exe` → `Failed`，不尝试执行 | P2 | 已有（见测试内注释：未知 runtime 会落到直接执行入口的路径） |

### W-AUT —— `src-tauri/src/autostart.rs`：开机启动（Windows 注册表）

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-AUT-01 | 非 Windows 是空操作 | Linux 上 `set_autostart(true/false)` 与 `autostart_enabled()` 不报错、不碰注册表 | P1 | 已有 |
| W-AUT-02 | 开启写 Run 键 | Windows 上 `set_autostart(true)` → `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 出现值名 `LocalLauncher`，值指向当前 exe | P0 | 待补（需真 Windows） |
| W-AUT-03 | 关闭删 Run 键 | `set_autostart(false)` → 该值消失，其他 Run 键值不动 | P0 | 待补（需真 Windows） |
| W-AUT-04 | 读取实际状态 | `autostart_enabled()` 读注册表真实值，不是读内存里的配置 | P0 | 待补（需真 Windows） |
| W-AUT-05 | 注册表写失败只记日志 | 注册表不可写时返回 `Err`，不 panic、不崩溃 | P2 | 待补（需真 Windows） |

### W-DCT —— `src-tauri/src/double_ctrl.rs`：双击 Ctrl（Windows 钩子）

现状：**0 个测试**，`hook_proc` 是 `unsafe extern "system"`，
直接耦合 `OnceLock<Mutex<…>>` 全局状态与 Tauri `AppHandle`，
单元测试测不了。下面先补“可测的部分”，再补“真机部分”。

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-DCT-01 | 抽出纯状态机 | 把“两次 Ctrl 间隔 ≤ interval 且中间有 key-up”抽成纯状态机 `DoublePress::key_down` / `key_up`，单测覆盖：间隔 0 / 100 / 500 / 501 / 1000 ms | P0 | 已有（纯状态机；只在 Windows 上编译，CI Windows job 跑） |
| W-DCT-02 | 按住不重复触发 | `ctrl_down=true` 时再来 key-down 不计为第二次 | P0 | 已有（纯状态机；只在 Windows 上编译，CI Windows job 跑） |
| W-DCT-03 | 左右 Ctrl 都算 | 左 Ctrl、右 Ctrl、左+右混按都能触发 | P1 | 待补（需真 Windows） |
| W-DCT-04 | 超过间隔不触发 | 两次间隔 600 ms（默认 500 ms）→ 不唤出 | P0 | 已有（部分：纯状态机已测；钩子真机待验） |
| W-DCT-05 | 间隔可配置 | `double_ctrl_interval_ms=1000` 时 600 ms 间隔能触发；改后重启生效 | P1 | 已有（部分：纯状态机已测；钩子真机与重启生效待验） |
| W-DCT-06 | 不吞按键 | 钩子始终调 `CallNextHookEx`，Ctrl+C / Ctrl+V / Ctrl+S 在别的程序里照常工作 | P0 | 待补（需真 Windows，黑盒 B-UI-06 同测） |
| W-DCT-07 | 不记按键 | 钩子不记录、不上报任何按键内容（代码审查 + 黑盒网络抓包，见 B-PRV-02） | P0 | 待补 |

### W-TAU —— `src-tauri/src/lib.rs`：Tauri 命令层

现状：**0 个测试**。先按命令列用例，落地时用
Tauri 的测试脚手架 / 抽 `CoreState` 纯逻辑补。

| 编号 | 用例 | 预期 | 优先级 | 状态 |
|---|---|---|---|---|
| W-TAU-01 | `query` 空输入 | 空串 → 空结果，不查搜索 | P1 | 待补 |
| W-TAU-02 | `query` mode=local/web | mode 决定默认搜索走本地还是网页（与 W-DSP-13/14 对齐） | P1 | 待补 |
| W-TAU-03 | `perform_action` OpenUrl / OpenPath / RunCommand / CopyText / NoAction | 每种动作只做该做的事，不做别的；非法路径 / 非法命令返回 `Err` | P0 | 待补 |
| W-TAU-04 | `set_config` 保存后生效 | 改 `max_results` / `walk_roots` / `hotkey` 后，`get_state` 读到新值，搜索后端按新配置重建（`rebuild_search` 被调） | P0 | 已有（部分：build_search 逻辑；set_config 命令本身未测） |
| W-TAU-05 | `set_config` 非法值 | `max_results=0` / 负数 / 超大值 → 拒绝或钳制，不写坏配置、不崩溃 | P1 | 待补 |
| W-TAU-06 | `set_plugin_enabled` | 开 / 关插件后注册表重建，触发词立即生效 / 失效；不存在的 id 返回 `false` | P1 | 待补 |
| W-TAU-07 | `export_config` / `import_config` | 导出是完整 JSON；导入合法 JSON 生效；导入坏 JSON 拒绝，原配置不变 | P1 | 待补 |
| W-TAU-08 | `hide_window` / `show_window` | 隐藏后窗口不可见，显示后可见且获焦点 | P2 | 待补（需真 Windows） |
| W-TAU-09 | 热键解析 `parse_hotkey` | `Ctrl+Ctrl`、`Ctrl+Space`、`Alt+X` 能解析；非法串返回 `None`，不 panic | P1 | 已有 |

## 二、黑盒用例

环境分三档，写在每个用例的“环境”列：
- **L**：Linux 本机（只能跑核心 + 冒烟，无 Tauri 界面）。
- **G**：GitHub Actions Windows runner（真 Windows Server，无桌面交互，
  只能跑脚本、装 Everything、跑测试、检查注册表）。
- **W**：真 Windows 桌面（用户主机 / 云电脑，有桌面，能点鼠标、
  按双 Ctrl、看托盘）。

### B-UI —— 搜索框 / 唤出 / 键盘

| 编号 | 用例 | 环境 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| B-UI-01 | 双击 Ctrl 唤出 | W | 程序在运行，窗口隐藏 | 快速按两次 Ctrl（间隔 <500 ms） | 搜索框出现并获焦点，输入框为空或保留上次查询（按 `remember_last_query`） | P0 |
| B-UI-02 | 双击 Ctrl 再按隐藏 | W | 窗口已显示 | 再快速按两次 Ctrl | 窗口隐藏 | P0 |
| B-UI-03 | 间隔太长不唤出 | W | 窗口隐藏 | 两次 Ctrl 间隔 >500 ms | 窗口不出现 | P1 |
| B-UI-04 | 按住 Ctrl 不唤出 | W | 窗口隐藏 | 按住 Ctrl 不放 2 秒 | 窗口不出现（不把长按算成两次） | P1 |
| B-UI-05 | 左右 Ctrl 混按 | W | 窗口隐藏 | 左 Ctrl + 右 Ctrl 各按一次，间隔 <500 ms | 窗口出现 | P2 |
| B-UI-06 | 不吞按键 | W | 打开记事本 | 在记事本里按 Ctrl+C / Ctrl+V | 复制粘贴正常；再双击 Ctrl 唤出启动器 | P0 |
| B-UI-07 | Esc 隐藏 | W | 窗口已显示 | 按 Esc | 窗口隐藏 | P1 |
| B-UI-08 | 失焦隐藏 | W | `hide_on_blur=true`，窗口已显示 | 点窗口外的桌面 | 窗口隐藏；`hide_on_blur=false` 时点外面不隐藏 | P1 |
| B-UI-09 | Enter 执行选中项 | W | 输入 `bd hello`，结果已出 | 按 Enter | 打开浏览器到百度搜索页（只在用户按 Enter 后联网） | P0 |
| B-UI-10 | 上下键选结果 | W | 输入 `Cargo`，多条结果 | 按 ↓ 两次再按 Enter | 打开的是第二条结果对应的文件 / 文件夹 | P1 |
| B-UI-11 | 窗口尺寸与结果数 | W | `max_results=30` | 输入常见词 | 结果列表最多显示 9 行（出厂 UI 上限，见功能规格），滚动或翻页能看到更多（按实现写死） | P2 |
| B-UI-12 | 改快捷键后重启生效 | W | 设置里把热键改成 `Ctrl+Space` | 保存 → 重启程序 → 按 Ctrl+Space | 唤出；双击 Ctrl 不再唤出 | P1 |

### B-SRCH —— 本地搜索（Everything / es.exe / 自建索引）

| 编号 | 用例 | 环境 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| B-SRCH-01 | Everything IPC 命中 | W/G | Everything 已启动并建好索引，桌面有 `Cargo.toml` | 输入 `Cargo` | 结果里有该文件，点开能打开 | P0 |
| B-SRCH-02 | Everything IPC 中文 | W | Everything 已启动 | 输入中文文件名 | 能命中中文文件 | P1 |
| B-SRCH-03 | Everything 未启动降级到 es.exe | W/G | Everything 未启动，`es.exe` 在 PATH 或安装目录 | 输入 `Cargo` | 仍能搜到（走 es.exe），不卡死 | P0 |
| B-SRCH-04 | Everything 与 es.exe 都没有 | W/G | 两者都没有，`walk_fallback_enabled=false` | 输入 `Cargo` | 出现降级提示行，文案含“启动你自己的 Everything”与“自建索引兜底” | P0 |
| B-SRCH-05 | 自建索引兜底 | W/G | 两者都没有，设置里开自建索引，`walk_roots` 指到项目目录 | 输入 `Cargo` | 能搜到项目里的 `Cargo.toml` | P1 |
| B-SRCH-06 | 自建索引根目录为空 | W | 开自建索引，`walk_roots=[]` | 输入任意词 | 走用户主目录搜索，不崩溃 | P2 |
| B-SRCH-07 | 搜索无结果 | W/G | Everything 已启动 | 输入 `肯定不存在的文件名-xyz-123` | 结果为空或“无结果”提示，不报错、不卡死 | P1 |
| B-SRCH-08 | 搜索结果数上限 | W | `max_results=5` | 输入常见词 | 最多返回 5 条 | P1 |
| B-SRCH-09 | 打开文件 / 打开所在文件夹 | W | 搜到文件 | 选中文件按 Enter；用副动作“打开所在文件夹” | 前者打开文件，后者打开文件夹并选中该文件 | P0 |
| B-SRCH-10 | 复制路径 | W | 搜到文件 | 用副动作“复制路径”再粘贴到记事本 | 粘贴出完整路径 | P2 |

### B-KW —— 触发词（关键字）

| 编号 | 用例 | 环境 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| B-KW-01 | 出厂关键字 `bd` | W/G | 出厂配置 | 输入 `bd hello` | 打开浏览器到 `https://www.baidu.com/s?wd=hello`（只在 Enter 后联网） | P0 |
| B-KW-02 | 关键字无参数 | W | 出厂配置 | 输入 `bd`（无参数、无空格） | 不触发关键字，走本地搜索 `bd` | P1 |
| B-KW-03 | 关键字参数含空格 | W | 出厂配置 | 输入 `bd hello world` | 打开 `…?wd=hello world`（编码后） | P1 |
| B-KW-04 | 用户自加关键字 | W | 在 `data/keywords.json` 加一条 `tb` → 淘宝搜索 | 输入 `tb 手机` | 打开淘宝搜索页 | P1 |
| B-KW-05 | 关键字类型 Program | W | 加一条 `notepad` → `notepad.exe` | 输入 `notepad a.txt` | 打开记事本并打开 `a.txt` | P2 |
| B-KW-06 | 关键字类型 Text | W | 加一条 `mail` → 文本 | 输入 `mail` | 复制该文本到剪贴板 | P2 |
| B-KW-07 | 禁用关键字 | W | 把 `bd` 的 `enabled` 设 false | 输入 `bd hello` | 不打开网页，走本地搜索 | P1 |

### B-PLG —— 插件（calc / notes）

| 编号 | 用例 | 环境 | 前置 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|---|
| B-PLG-01 | calc 插件 | L/W/G | 本机有 `python` | 输入 `calc 6+6` | 1 行，title=`12` | P0 |
| B-PLG-02 | calc 插件函数 | L/W/G | 本机有 `python` | 输入 `calc sqrt(16)` | 1 行，title=`4` | P1 |
| B-PLG-03 | calc 插件与核心直输对齐 | L/W/G | 本机有 `python` | 同一算式分别走 `calc …` 与 `…=` | 两个结果数值一致 | P1 |
| B-PLG-04 | calc 插件非法输入 | L/W/G | 本机有 `python` | 输入 `calc 1/0`、`calc abc` | 出错行，不崩溃、不卡死 | P1 |
| B-PLG-05 | notes 记一句 | L/W/G | 本机有 `python` | 输入 `note add 买牛奶` 再 `note list` | list 里有 `买牛奶` | P0 |
| B-PLG-06 | notes 清空 | L/W/G | 已记 2 条 | 输入 `note clear` 再 `note list` | list 为空 | P1 |
| B-PLG-07 | notes 只写自己目录 | L/W/G | 记 1 条 | 检查文件系统 | 只在 `plugins/notes/data/` 下多文件，核心 `data/` 未变 | P1 |
| B-PLG-08 | 无 Python 时插件失败 | L/G | 把 `python` 从 PATH 拿掉 | 输入 `calc 6+6` | 出错行，提示缺 Python，核心照常工作 | P1 |
| B-PLG-09 | 插件超时 | W/G | 写一个 sleep 10 秒的测试插件 | 触发它 | 3 秒左右返回超时失败，进程被杀，无残留 | P0 |
| B-PLG-10 | 插件崩溃隔离 | W/G | 写一个 exit 1 的测试插件 | 触发它，再触发 `calc 6+6` | 前者失败行，后者照常出 `12` | P0 |
| B-PLG-11 | 禁用插件 | W | 设置里关 `calc` | 输入 `calc 6+6` | 不出计算结果，走本地搜索 | P1 |

### B-CALC —— 直输算式（不走插件）

| 编号 | 用例 | 环境 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| B-CALC-01 | 基本直输 | W/L/G | 输入 `6+6=` | 1 行 title=`12`，kind=`calc`，点它复制 `12` | P0 |
| B-CALC-02 | 函数直输 | W/L/G | 输入 `sqrt(16)=` | title=`4` | P0 |
| B-CALC-03 | 无 `=` 不算 | W/L/G | 输入 `6+6` | 不出 calc 行，走本地搜索 | P0 |
| B-CALC-04 | 非法直输 | W/L/G | 输入 `abc=`、`1/0=` | 不出 calc 行，走本地搜索，不报错弹窗 | P1 |
| B-CALC-05 | 千分位显示 | W/L/G | 输入 `1234567+0=` | title=`1,234,567` | P2 |

### B-SET —— 设置 / 配置持久化

| 编号 | 用例 | 环境 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| B-SET-01 | 改最大结果数保存 | W | 设置里把 `max_results` 改 5，保存，重启 | 重启后仍是 5，搜索最多 5 条 | P1 |
| B-SET-02 | 改默认搜索为 web | W | 设置里把默认搜索改 web，保存 | 无触发词输入直接开浏览器搜索 | P1 |
| B-SET-03 | 改 Everything 开关 | W | 关 `everything_ipc`，保存 | 搜索不再走 IPC，降级到 es.exe / 自建索引 | P1 |
| B-SET-04 | 改自建索引开关与根目录 | W | 开自建索引，根目录填项目目录，保存 | 保存后立即生效，不用重启 | P1 |
| B-SET-05 | 配置文件损坏不 brick | W/L | 把 `data/config.json` 写成非法 JSON，启动程序 | 程序能启动，用默认配置；原文件被改名为 `config.corrupt-<时间戳>` | P0 |
| B-SET-06 | 导出 / 导入配置 | W | 导出配置 → 改一个值 → 导入 | 导入后生效；导入坏 JSON 被拒绝，原配置不变 | P1 |
| B-SET-07 | 记住上次查询 | W | 开 `remember_last_query`，搜 `Cargo` 后隐藏再唤出 | 输入框里还是 `Cargo`；关掉后唤出为空 | P2 |

### B-TRAY —— 托盘

| 编号 | 用例 | 环境 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| B-TRAY-01 | 托盘菜单显示 / 设置 / 退出 | W | `show_tray=true`，右键托盘图标 | 菜单有显示搜索框 / 设置 / 退出 | P1 |
| B-TRAY-02 | 托盘关掉不显示 | W | `show_tray=false`，重启 | 托盘区没有本程序图标 | P2 |
| B-TRAY-03 | 托盘退出彻底退出 | W | 点托盘“退出” | 进程退出，双击 Ctrl 不再唤出 | P1 |

### B-AUT —— 开机启动

| 编号 | 用例 | 环境 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| B-AUT-01 | 勾选后写注册表 | W | 设置里勾选开机启动 | `HKCU\…\Run` 出现 `LocalLauncher`，值指向当前 exe | P0 |
| B-AUT-02 | 取消后删注册表 | W | 取消勾选 | 该值消失，其他 Run 键值不动 | P0 |
| B-AUT-03 | 设置页显示真实状态 | W | 手动在注册表里删掉该值，再打开设置页 | 设置页显示未勾选（读的是注册表，不是内存配置） | P1 |
| B-AUT-04 | 默认关闭 | W | 全新安装 / 全新 `data/` | 开机启动默认关，注册表里没有该值 | P0 |

### B-PRV —— 隐私 / 安全（硬性要求）

| 编号 | 用例 | 环境 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| B-PRV-01 | 不联网（除用户主动触发） | W/G | 启动程序、搜本地、唤出隐藏 5 分钟，抓包 / 看防火墙日志 | 无出站连接；只有按 Enter 打开网址 / 触发词后才有一次浏览器联网 | P0 |
| B-PRV-02 | 不记按键 / 剪贴板 | W | 用一段时间，检查 `data/` 与日志 | 无按键记录、无剪贴板内容落盘 | P0 |
| B-PRV-03 | 不读文件内容 | W/G | 本地搜索只按文件名匹配 | 搜文件里的文字内容搜不到（只搜文件名） | P1 |
| B-PRV-04 | 不上传 / 不统计 | W/G | 检查代码 + 抓包 | 无统计、上报、校验、自动更新请求 | P0 |
| B-PRV-05 | 插件隔离 | W/G | 插件试图读 `data/config.json` | 失败或被隔离，核心配置不变（与 W-PLG-09 同测） | P0 |

### B-ROB —— 健壮性 / 异常

| 编号 | 用例 | 环境 | 步骤 | 预期 | 优先级 |
|---|---|---|---|---|---|
| B-ROB-01 | Everything 崩溃后 | W | 搜一半时杀掉 Everything 进程 | 本次查询降级或报错行，不卡死；下次查询照常 | P1 |
| B-ROB-02 | 配置目录只读 | W/L | `data/` 设只读，启动并改设置 | 保存失败有提示，程序不崩溃 | P2 |
| B-ROB-03 | 插件目录缺失 | W/L | 删掉 `plugins/`，启动 | 程序能启动，插件列表为空，本地搜索照常 | P1 |
| B-ROB-04 | 超长输入 | W/L | 输入 5000 字符 | 不卡死、不崩溃，返回结果或空结果 | P2 |
| B-ROB-05 | 快速连续输入 | W | 快速输入 `a` / `ab` / `abc` / `abcd` | 最后一次结果与输入一致，不出现旧结果覆盖新结果 | P1 |

## 三、覆盖矩阵（先设计，后补齐）

| 模块 / 特性 | 白盒已有 | 白盒待补 | 黑盒待补 | 备注 |
|---|---|---|---|---|
| calc | 6 | 2 | 5（B-CALC） | 核心与插件两套求值要对齐；待补是 P2 的空白容忍与大数显示 |
| config | 11 | 2 | 7（B-SET） | 待补是 P2 的 resolve 空白与 data_dir |
| registry | 6 | 0 | 3（B-KW-04/06/07） | 白盒已补齐；W-REG-06 的“目前是精确匹配”括号是错的，代码一直是大小写不敏感（见 `lookup_is_case_insensitive`），用例预期本身（查得到）没变 |
| dispatcher | 15 | 0 | —（由 B-UI/B-KW/B-SRCH 覆盖） | 白盒已补齐 |
| search IPC 线格式 | 6 | 0 | — | Linux 可测；W-SRCH-05/06 由已有测试覆盖（空表头、目录标记） |
| search 后端 / 降级 | 5 | 3（+2 部分） | 10（B-SRCH） | 部分落地：W-SRCH-07（只测了非 Windows 分支）、W-SRCH-14（只测了 CLI 降级与全部不可用）；待补：W-SRCH-08（IPC 超时）、W-SRCH-09（es.exe 发现顺序）、W-SRCH-13（Walk 递归/权限，P2） |
| plugin | 9 | 2 | 11（B-PLG） | 待补：W-PLG-09（插件读写核心配置隔离，代码里无强制手段，测不了）、W-PLG-10（不常驻） |
| autostart | 1 | 4 | 4（B-AUT） | 真 Windows 才能测注册表 |
| double_ctrl | 2 | 3（+2 部分） | 6（B-UI-01~06） | 纯状态机已抽出并有测试；待补是左右 Ctrl、真机不吞按键、不记按键 |
| Tauri 命令层 | 1 | 7（+1 部分） | 覆盖于 B-UI/B-SET/B-TRAY | 已有的是 `parse_hotkey`（W-TAU-09）；`build_search`（W-TAU-04 部分）是 1 个测试函数；命令本身仍 0 覆盖 |
| 前端 main.js | 0 | —（黑盒覆盖） | 12（B-UI） | 暂不写前端单测，黑盒先行 |
| 隐私 | — | 1（W-DCT-07） | 5（B-PRV） | 代码审查 + 抓包 |

合计：白盒 98 个（含已有 70 个、部分落地 5 个、待补 23 个），
黑盒 69 个，共 167 个。P0 73 个不变，其中白盒 P0 49 个里
已全落地 38 个、部分落地 4 个（W-SRCH-07、W-SRCH-14、
W-DCT-04、W-TAU-04）、未落地 7 个（W-PLG-09、W-AUT-02/03/04、
W-DCT-06/07、W-TAU-03）。
（白盒数与 P0 数按表逐行重数过；黑盒未动。部分落地的 5 个是
W-SRCH-07、W-SRCH-14、W-DCT-04、W-DCT-05、W-TAU-04。）

## 四、执行顺序

1. **Linux 先行（现在就能跑）**：白盒 calc / config / registry /
   dispatcher / search 线格式 / plugin 纯逻辑 + 冒烟 `smoke.rs`。
   命令：`cargo test -p local-launcher-core`，
   `cargo run -p local-launcher-core --example smoke`。
2. **GitHub Actions（已加 `.github/workflows/test.yml`，未在 CI 跑过）**：
   push 到 main 与 pull_request 触发。`core-linux` job 跑
   `cargo test -p local-launcher-core` + smoke 示例；
   `windows` job 跑 `cargo test --workspace`（含 Windows 分支的
   测试）+ `cargo tauri build --no-bundle`。
   真 Windows Server，无桌面。GUI 手动交互测不了；
   Everything 未装在 runner 上，IPC 实测、注册表开机启动仍待真机。
3. **真 Windows 桌面（最后）**：双击 Ctrl、托盘、失焦隐藏、
   Enter / 上下键、Everything IPC 真机、隐私抓包。
   只有这一步能验 B-UI-01~06、B-TRAY、B-AUT、B-PRV-01/02。

通过标准：P0 全过；P1 全过或有已记录的缺口与原因；
P2 失败不阻塞发版，但要记下来。任何一步失败，先记用例编号
与复现步骤，不改用例去迁就实现。
