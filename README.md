# 远联 YuanLian

类似 UU 远程的跨平台原生远程桌面：**一个 Docker 服务端 + 一个统一桌面客户端**。

两台电脑安装同一个 **远联 YuanLian 客户端**，无需注册或登录：

- 被协助方打开客户端首页，直接看到本机的 **9 位设备 ID** 和 **连接密码**（默认随机临时密码，也可以自定义固定密码）；
- 协助方在自己客户端的「连接远程电脑」输入对方的设备 ID 和连接密码，点击「开始连接」；
- 连接建立后，协助方即可在客户端内看到并操作对方桌面、听到对方系统声音、双向同步文本剪贴板；被协助方可以随时断开；
- 同一台电脑既能被远程协助，也能去协助别人，不需要装两个不同的程序。

> 请仅用于你拥有或已获授权管理的设备。公网部署服务端务必套上 HTTPS/WSS（见下文）。

---

## 功能特性

- **统一客户端（原生桌面软件）**：Rust + egui/eframe 直接绘制窗口，不依赖浏览器或 WebView；Windows / macOS / Linux 编译为单个可执行文件。
- **免注册免登录**：首次启动自动向中继注册并分配固定 9 位设备 ID；凭据（`id` + `secret`）保存在本机配置文件，服务端只保存 `secret` 的 SHA-256 哈希。
- **随机临时密码 / 自定义密码**：默认启动时随机生成 8 位易读密码，仅存在内存，每次会话结束自动更换，也可在首页手动更换；在「设置与日志」中填写 4–64 个字符即可改用固定的自定义密码（会话结束、连续 5 次错误都不再自动更换），清空后恢复随机临时密码。
- **像 UU 远程一样的首页**：
  - 左侧「本机设备」：设备 ID（自动 `XXX XXX XXX` 分组）、连接密码、复制 ID / 复制设备信息 / 复制密码 / 更换或修改密码、在线状态；
  - 右侧「连接远程电脑」：输入对方 9 位设备 ID 和连接密码，回车或点击「开始连接」；
  - 会话中显示远程桌面，顶栏包含对方名称/平台、RTT、FPS、分辨率、声音播放状态、发送文字、全屏、断开。
- **被控能力内嵌**：同一个客户端后台运行本机服务，接收连接请求、校验连接密码、采集屏幕、编码 JPEG、采集系统声音、同步文本剪贴板、注入键鼠与文本、统计流量。
- **系统声音共享（被控端 → 控制端）**：被控端对默认输出设备做系统回环采集（macOS CoreAudio 进程 Tap / Windows WASAPI loopback），重采样为 48 kHz 立体声 PCM，以独立高优先级队列随中继转发；控制端通过自己的默认输出设备低延迟播放，不占用麦克风。
- **双向文本剪贴板同步**：会话期间任意一方复制文本，另一方直接粘贴即可；仅同步纯文本、最多 32768 个字符，本地轮询并去重防止回环。
- **画质最高 4K / 120 fps**：帧率上限可选 5–120 fps、画面最大宽度可选 640–3840 px，内置「1080p · 60 fps」「4K · 120 fps」「省流」预设；实际帧率取决于 CPU 编码速度、网络带宽与显示器刷新率。
- **macOS 开机自动启动（登录服务）**：设置页一键注册/注销 `~/Library/LaunchAgents/io.yuanlian.desktop.plist`（LaunchAgent，`launchctl bootstrap` 到当前用户的 GUI 域），下次登录由 launchd 自动在后台启动。
- **可选人工确认**：开启后，对方通过密码验证还需在本机客户端点击「允许」；60 秒未确认自动拒绝。
- **仅观看模式**：可关闭远程键鼠注入，只允许观看画面。
- **安全机制**：同一设备同一时间只允许一个控制会话；连续 5 次密码错误断开（随机临时密码会更换，自定义密码保持不变）；随机临时密码和自定义密码都不打印日志。
- **轻量中继**：服务端不保存画面，仅负责设备注册、在线状态、认证撮合和数据转发；无数据库，单条 JSON 控制消息上限 256 KB，剪贴板 32768 个字符（UTF-16 上限 65536），单条 WebSocket 消息上限 32 MB，画面帧在积压时丢弃、声音包优先，按 IP 限速。

---

## 架构

```text
┌────────────────────────────┐                         ┌────────────────────────────┐
│ 电脑 A：同一个远联客户端    │       WSS / 中继转发     │ 电脑 B：同一个远联客户端    │
│  · 本机服务（可被控制）     │ ◄─────────────────────► │  · 本机服务（可被控制）     │
│  · 远程协助 UI（去控制）    │  控制(JSON) / 帧 / 音频   │  · 远程协助 UI（去控制）    │
└──────────────┬─────────────┘                         └─────────────┬──────────────┘
               │  WSS /ws/agent（本机服务注册、收请求）               │
               │  WSS /ws/control?id=<对方9位ID>（发起控制）          │
               ▼                                                     ▼
┌─────────────────────────────────────────────────────────────────────────────────────┐
│                   远联 YuanLian 服务端（Docker 部署，Node.js + ws）                  │
│  · /api/health 健康检查                                                             │
│  · 设备注册/凭据校验 · 在线状态 · 密码验证转发 · 人工确认 · 单会话配对 · 限速/心跳     │
│  · 无数据库：仅 DATA_DIR/agents.json 保存 设备ID -> sha256(secret)                  │
└─────────────────────────────────────────────────────────────────────────────────────┘
```

- **统一客户端**：同一个进程里同时包含「本机服务」（host 角色，旧的 `/ws/agent` 通道）和「远程协助」（controller 角色，`/ws/control` 通道）。两台电脑装完全相同的程序。
- **连接流程**：协助方输入对方设备 ID 和连接密码 → 服务端找到对方并转发 `incoming`/`auth` → 对方本机校验密码（或等待人工允许）→ 服务端配对 → 对方采集屏幕逐帧发送给协助方，同时按设置共享系统声音、同步文本剪贴板；协助方的键鼠/文本输入与剪贴板内容沿同一会话转发回来注入或写入。
- **非 P2P**：V1 中继模型，不穿透 NAT 做 P2P；所有画面、声音、剪贴板与输入经你部署的服务端转发，公网部署请预留带宽并启用 TLS。
- **非端到端加密**：中继能看到转发内容（不落盘），属于可信中继模型；不想让第三方看到时请自行部署。

### 目录结构

```text
yuanlian/
├── client/                         # 统一原生桌面客户端（Rust + egui）
│   ├── src/
│   │   ├── main.rs                 # CLI、配置初始化、启动本机服务与 eframe
│   │   ├── app.rs                  # 应用状态：被控服务 + 控制连接 + 远程输入
│   │   ├── app/ui.rs               # 样式、顶栏、事件循环、输入采集、几何换算
│   │   ├── app/ui/dashboard.rs     # 远程协助首页：本机设备 + 连接远程电脑
│   │   ├── app/ui/settings.rs      # 设置与日志
│   │   ├── app/ui/session.rs       # 远程桌面会话、覆盖层、全屏
│   │   ├── host.rs                 # 本机服务：注册/认证/审批/会话/采集调度
│   │   ├── host_state.rs           # 运行状态、密码轮换、日志
│   │   ├── host_config.rs          # config.json 读写与校验、自定义密码规则
│   │   ├── host_capture.rs         # xcap 采屏 + JPEG 编码（长驻采集线程，最高 120 fps）
│   │   ├── host_input.rs           # enigo 键鼠/滚轮/文本注入
│   │   ├── host_ops.rs             # 设置、换密码、审批、断开、重连操作
│   │   ├── host_protocol.rs        # YLF1 帧编码、输入事件定义
│   │   ├── audio.rs                # YLA1 系统声音：cpal 回环采集 + 重采样 + 低延迟播放
│   │   ├── clipboard.rs            # arboard 纯文本剪贴板轮询同步与去重
│   │   ├── autostart.rs            # macOS LaunchAgent 登录服务注册/注销/刷新
│   │   ├── control.rs              # 远程协助：WebSocket、认证、独立帧解码任务、音频播放
│   │   ├── build.rs                # macOS 弱链接 CoreAudio（兼容低于 14.2 的系统）
│   │   ├── input.rs                # 控制端键鼠状态与输入 JSON
│   │   ├── keys.rs                 # egui Key -> W3C code 映射
│   │   ├── protocol.rs             # 地址规范化、设备 ID、帧头、错误文案
│   │   ├── fonts.rs                # 系统 CJK 字体探测与加载
│   │   └── testdata/sample.jpg     # 网络层测试样本帧
│   ├── assets/AppIcon.icns         # macOS 图标（可选）
│   └── Cargo.toml
├── server/                         # Node.js 中继服务端（Docker）
│   ├── src/{index.js,config.js,registry.js,hub.js}
│   ├── test/relay.test.js
│   ├── Dockerfile
│   └── package.json
├── deploy/                         # Caddy HTTPS 反向代理 Compose 示例
├── scripts/make-macos-app.sh       # 生成 YuanLian.app（Universal）
├── packaging/README.txt            # 安装包内使用说明
├── .github/workflows/build.yml     # CI：测试、Docker 构建、Windows/macOS 打包
├── docker-compose.yml
├── .env.example
└── README.md
```

> 不再有单独的 `agent/` 被控端或独立 `client/` 控端：两者已合并为 `client/` 里的同一个 `yuanlian` 客户端。

---

## 快速开始（本地体验）

需要：Node.js ≥ 20、Rust 工具链（stable，edition 2024）、图形桌面会话。

```bash
# 1) 启动中继服务端（默认 http://127.0.0.1:18080）
cd server
npm install
npm start

# 2) 另开终端，构建统一客户端
cd ../client
cargo build --release
# 产物：client/target/release/yuanlian（Windows 为 yuanlian.exe）
```

在**两台**电脑上运行同一个客户端，都指向你的中继服务器：

```bash
./yuanlian --server ws://127.0.0.1:18080     # 本机测试；跨电脑时换为服务器局域网 IP 或域名
```

1. 两台电脑的客户端都会在左侧「本机设备」显示自己的 9 位设备 ID 和连接密码（默认是随机临时密码）；
2. 被协助方点击「复制设备信息」发给协助方；
3. 协助方在右侧「连接远程电脑」输入对方设备 ID 和连接密码，点击「开始连接」；
4. 连接成功后立即进入远程桌面，并可同时听到对方系统声音、双向同步文本剪贴板（默认开启，可在设置页关闭）；若被协助方开启了「新连接需要人工确认」，需在 60 秒内点击「允许」。

同一台电脑上体验两个角色时，可用不同的 `HOME`（macOS/Linux）隔离两份配置：

```bash
HOME=/tmp/yl-a ./target/release/yuanlian --server ws://127.0.0.1:18080 --name "电脑 A"
HOME=/tmp/yl-b ./target/release/yuanlian --server ws://127.0.0.1:18080 --name "电脑 B"
```

也可以脚本化直接发起连接（预填对方设备 ID 和密码，启动后自动连接）：

```bash
./yuanlian --server ws://127.0.0.1:18080 --id 312973047 --password abcd2345
```

> 注意：`--id` 是**要连接的对方设备**的 ID，不是本机 ID；本机 ID 由服务端自动分配并保存在配置文件中。

---

## 统一客户端（yuanlian）

### 命令行参数

```text
用法：yuanlian [选项]

  --server <地址>    设置并保存中继服务器地址，如 ws://127.0.0.1:18080 或 wss://remote.example.com
                     （也支持 http:// / https://，会自动转换为 ws:// / wss://）
  --name <名称>      设置并保存本机在对方客户端显示的名称（最多 48 个字符）
  --id <设备ID>      预填要连接的对方设备 ID（可带空格）
  --password <密码>  预填对方的连接密码（随机临时密码或自定义密码）；与 --id 同时提供时启动后自动连接
  --fullscreen       以全屏启动
  --reset-id         清除本机设备 ID 与凭据，重新注册后分配新设备 ID
  -h, --help         显示此帮助
  -V, --version      显示版本号

环境变量：
  YUANLIAN_SERVER    未指定 --server 时使用的中继服务器地址
  YUANLIAN_CJK_FONT  指定中文字体文件路径（默认自动探测系统字体）
```

`--server`、`--name`、`--id`、`--password` 支持 `--flag=value` 写法；命令行设置的服务器/名称会写回配置文件。首次启动默认服务器为 `ws://127.0.0.1:18080`，可在「设置与日志」里修改。

### 界面说明

- **顶部导航**：「远程协助」首页 / 「设置与日志」；右侧显示本机服务在线状态与当前中继地址。
- **本机设备卡片**：设备 ID、连接密码（随机临时密码或自定义密码，可显示/隐藏）、复制 ID、复制设备信息（ID + 密码）、复制密码、更换密码（使用自定义密码时改为「修改密码」，点击跳到设置页）；中继离线时显示错误原因。
- **连接远程电脑卡片**：对方设备 ID（只保留数字、最多 9 位、自动分组，不许连本机 ID）、连接密码（显示/隐藏，回车可提交）、表单错误提示、开始连接。
- **请求与状态提示**：
  - 黄色审批条：有设备请求控制本机，显示剩余秒数和「拒绝 / 允许」；
  - 绿色状态条：本机正在被对方控制，显示连接时长、模式、已发送帧数/流量与「断开远程控制」；
  - 底部临时提示条：复制成功、设置保存、密码更换等反馈。
- **远程会话页**：顶栏显示对方名称、平台、RTT、FPS、分辨率、声音是否正在播放、「发送文字到远程…」「发送」「全屏」「断开」，画面按比例居中适配窗口。
- **连接中 / 错误覆盖层**：连接中可取消；密码错误、设备不在线、设备正忙、超时、对方断开、中继重启等都有中文说明，可「重新连接」或「返回」。
- **被控中也能收到新请求**：如果你正在控制别的电脑时有人连接本机，会话画面上方会弹出审批条；处理前暂停向远程发送键鼠，避免误操作。

### 远程输入

- 点击远程画面后用真实键鼠操作对方；鼠标坐标按实际绘制画面（含黑边适配）归一化映射，滚轮支持纵向和横向。
- 键盘按物理键位（W3C `event.code`）上报并自动合成 Shift / Ctrl / Alt / Cmd 修饰键；`Ctrl/Cmd+C/X/V` 会转发到远程。
- 失焦、点击工具栏、断开、按 Esc 或离开会话时自动释放所有按住的键、修饰键和鼠标按钮，防止按键卡住。
- 「发送文字到远程…」支持中文等任意 Unicode 文本，回车发送，焦点在输入框时不会把正在输入的字转发成远程按键；Esc 退出输入框，点击画面恢复远程键鼠控制。
- 剪贴板：开启「双向同步文本剪贴板」（默认开启）后，会话期间在一方复制文本（`Cmd/Ctrl+C` 或右键复制），另一方的本机剪贴板会自动更新，直接在远程会话里按 `Cmd/Ctrl+V` 即可粘贴；`Cmd/Ctrl+V` 本身仍作为快捷键发给对方。
  - 仅同步**纯文本**（最多 32768 个字符），不同步图片、文件或剪贴板历史；非文本剪贴板内容会被忽略。
  - 同一段文本不会在两个方向来回回环；剪贴板内容不会写入日志。
  - 关闭同步后不会读取或发送本机剪贴板；剪贴板只在会话已连接期间同步。
- **系统声音**：被协助方开启「共享本机系统声音给控制端」（默认开启）后，协助方会通过自己的默认输出设备听到对方电脑正在播放的系统声音（非麦克风）；在顶栏出现「声音 播放中」表示已开始播放。

### 设置与日志

- 设备名称、中继服务器（`ws://` 明文时显示黄色提醒）、连接密码（可选，4–64 个字符；留空 = 随机临时密码，填写后为固定自定义密码，可点「显示/隐藏」切换明文）、共享显示器（下拉选择 + 刷新列表）、画质 30–95、帧率上限 5–120 fps、画面最大宽度 640–3840 px。
- 画质预设：「1080p · 60 fps」（1920/60/画质 70）、「4K · 120 fps」（3840/120/画质 82）、「省流」（1280/24/画质 55）。
- 开关：新连接需要人工确认、允许对方控制鼠标和键盘、共享本机系统声音给控制端、双向同步文本剪贴板；macOS 上还有「开机自动启动（注册为 macOS 登录服务）」及当前注册状态。
- 保存时校验所有字段；自定义密码少于 4 个或多于 64 个字符、包含控制字符会明确提示错误且不修改已保存配置；中继地址、设备名称或密码变更也会提示；清空自定义密码立即恢复为新的随机临时密码。
- 页面底部有固定的操作栏（设置表单滚动时始终可见）：「保存并应用」写回配置文件；修改服务器地址或名称后本机服务自动重连中继；「重新连接中继」可手动触发；「还原当前配置」恢复表单。
- 右侧运行日志最多保留 40 条（含输入注入未就绪、连接、验证、会话、系统声音采集、剪贴板异常、密码轮换、开机启动等事件，不记录密码与剪贴板内容），底部显示当前生效设置（地址、名称、密码类型、声音/剪贴板/人工确认/远程输入）、会话统计与配置文件路径。

### 配置文件

位置由 `directories` 的 `ProjectDirs(io.yuanlian.remote)` 决定：

| 平台 | 路径 |
| --- | --- |
| macOS | `~/Library/Application Support/io.yuanlian.remote/config.json` |
| Windows | `%APPDATA%\yuanlian\remote\config\config.json` |
| Linux | `~/.config/remote/config.json`（遵循 `XDG_CONFIG_HOME`） |

Unix 下文件权限为 `0600`，原子写入。字段：

| 字段 | 默认值 | 说明 |
| --- | --- | --- |
| `server` | `ws://127.0.0.1:18080` | 中继地址，支持 `ws://`、`wss://`、`http://`、`https://` |
| `id` / `secret` | 自动生成 | 服务端分配的本机 9 位设备 ID 与长期凭据，请勿泄露 |
| `name` | 主机名 | 对方连接时看到的本机名称 |
| `quality` | `62` | JPEG 质量，30–95 |
| `max_fps` | `60` | 帧率上限，5–120（受 CPU/带宽/显示器刷新率限制） |
| `max_width` | `1920` | 画面最大宽度（等比缩放），640–3840（3840 为 4K 宽度） |
| `monitor` | `null` | 共享显示器索引；`null` 表示主显示器（自动） |
| `allow_input` | `true` | 是否允许对方注入键鼠；`false` 为仅观看模式 |
| `require_approval` | `false` | 密码验证通过后是否需要本机点击「允许」 |
| `custom_password` | `null` | 自定义固定密码（4–64 字符）；`null` 表示使用随机临时密码并在会话后轮换。以明文保存在权限 `0600` 的本机配置中 |
| `send_audio` | `true` | 被控会话开始时是否向控制端共享本机系统声音 |
| `sync_clipboard` | `true` | 会话期间是否双向同步纯文本剪贴板（同时控制本机作为控制端时是否上报剪贴板变化） |

### 字体与系统权限

- **中文字体**：启动时自动探测系统中文字体（macOS 优先 `Arial Unicode.ttf`，Windows `msyh.ttc`，Linux Noto CJK / wqy 等）作为回退字体；如系统缺少中文字体，可设 `YUANLIAN_CJK_FONT=/path/to/font.ttf`。
- **macOS**：需要为运行客户端的程序开启「系统设置 → 隐私与安全性」中的：
  - **屏幕录制**：本机作为被协助方时采集画面；授权后需重启客户端；
  - **辅助功能**：向本机注入对方的鼠标和键盘操作；未授权时仍能看画面，但本机日志会提示输入注入未就绪。
  - **系统声音**：macOS 14.2 及以上通过 CoreAudio 进程 Tap 采集默认输出设备的系统声音，不需要麦克风权限；低于 14.2 的系统会自动跳过声音共享并在日志中提示（应用仍可正常使用画面与控制）。CoreAudio 采用弱链接，因此旧系统可以启动客户端并正常播放来自其他被控端的声音。
- **Windows**：普通桌面会话一般无需额外授权；控制管理员窗口需客户端也以管理员身份运行。锁屏 / UAC 提权弹窗与 `Ctrl+Alt+Del` 不支持注入。
- **Linux**：需要在图形会话（建议 X11）运行并具备显示、输入设备权限；原生窗口需要 OpenGL（已启用 X11/Wayland 后端）。Wayland 下采集与输入注入受桌面环境限制。

---

## 服务端部署

服务端只提供 JSON API、WebSocket 中继和静态的首页说明，**不提供网页控端**；两端都必须使用远联桌面客户端。

### 方式一：Docker Compose（推荐）

```bash
cd yuanlian
docker compose up -d --build
docker compose logs -f
curl http://127.0.0.1:18080/api/health
```

- 镜像基于 `node:22-alpine`，以非 root 用户 `node` 运行，内置 `HEALTHCHECK`（`/api/health`）。
- 数据持久化在命名卷 `yuanlian-data`（容器内 `/data`，仅含 `agents.json`）。**请备份该卷**，否则重建后会丢失已有设备 ID 的注册记录。
- 默认映射宿主机 `18080` 到容器 `8080`（避免与本机 Homebrew nginx 默认占用的 8080 冲突）；访问 `http://127.0.0.1:18080/` 或 `http://<本机局域网IP>:18080/`。直接暴露公网时请配合 HTTPS 反向代理。

### 方式二：直接运行 Node

```bash
cd server
npm ci --omit=dev
cp ../.env.example .env   # 可选
PORT=18080 DATA_DIR=./data npm start
```

### 方式三：HTTPS/WSS 反向代理（Caddy 自动证书）

```bash
cd deploy
# 1. 把 Caddyfile 与 docker-compose.caddy.yml 里的 remote.example.com 改成你的域名
# 2. 确认域名解析到本机，放行 80/443 端口
docker compose -f docker-compose.caddy.yml up -d --build
```

- Caddy 原生支持 WebSocket，`reverse_proxy yuanlian:8080` 即可。
- 反代后服务端环境变量设 `TRUST_PROXY=1`，按 `X-Forwarded-For` 识别真实客户端 IP（仅在你信任的反向代理后开启）。
- 客户端使用 `--server wss://remote.example.com`；服务端 TLS 走系统证书，客户端使用内置 `webpki-roots` 校验证书。

### 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `PORT` | `18080`（Docker 内为 `8080`） | HTTP/WebSocket 监听端口 |
| `HOST` | `0.0.0.0` | 监听地址；仅本机反代可改为 `127.0.0.1` |
| `DATA_DIR` | `server/data`（Docker 为 `/data`） | `agents.json` 所在目录 |
| `TRUST_PROXY` | `0` | 置 `1` 时按 `X-Forwarded-For` 取客户端 IP |
| `CONTROL_CONNECTIONS_PER_MINUTE` | `60` | 每个 IP 每分钟允许的远程协助连接次数 |
| `AGENT_CONNECTIONS_PER_MINUTE` | `120` | 每个 IP 每分钟允许的本机服务连接次数 |
| `MAX_PAYLOAD_BYTES` | `33554432`（32 MB） | 单条 WebSocket 消息最大字节数（4K 画面帧、剪贴板等） |
| `LOG_REQUESTS` | `1` | 置 `0` 关闭 HTTP 访问日志 |

### 接口一览

| 路径 | 说明 |
| --- | --- |
| `GET /` | 返回服务说明 JSON（提示使用桌面客户端） |
| `GET /api/health` | `{ok, name, version, uptimeSeconds, onlineHosts, activeSessions, pending, registeredHosts}` |
| `WS /ws/agent` | 客户端本机服务注册与长连接（host 角色） |
| `WS /ws/control?id=<9位数字>` | 客户端发起远程协助（controller 角色） |

---

## 安全机制说明

- **设备身份**：首次注册由服务端分配随机 9 位 ID（首位非 0）和 64 位十六进制 `secret`；同 ID 重连校验 `sha256(secret)`。重复 ID 的旧连接被替换（关闭码 `4001`，客户端固定 60 秒退避）。
- **连接密码**：随机临时密码由客户端本机生成且不落盘、不打印日志；自定义密码保存在本机 `config.json`（Unix 权限 `0600`，不打印日志、不上传服务端保存）。协助方在 `auth` 中提交后服务端原样转发给被协助方本机校验。连续错误 5 次断开（`4003`）；随机临时密码在断开、会话结束、手动更换时轮换，自定义密码保持不变；待认证/待确认超时 90 秒（`4010`）；人工确认超时 60 秒自动拒绝。
- **会话隔离**：同一设备同一时刻只允许一个控制者（忙碌返回 `4005`）；任一方断开另一方都会收到通知并结束会话。
- **剪贴板**：只在已配对会话中转发 `{type:"clipboard", text}`，双向都限制长度（客户端 32768 字符，中继 65536 个 UTF-16 码元），不转发图片/文件，不打印内容，不落盘。关闭 `sync_clipboard` 后两端都不读写剪贴板。
- **客户端 Origin 校验**：`/ws/control` 没有 `Origin` 的原生客户端请求允许通过；带浏览器 Origin 的请求必须同源或在 `ALLOWED_ORIGINS` 中，防止恶意网页借用浏览器发起跨站连接。
- **输入白名单**：服务端与本机服务仅接受 `mouse_move`、`mouse_button`、`wheel`、`key`、`text` 五类输入；`text` 最长 4096 字符；单条 JSON 控制消息上限 256 KB（剪贴板也受此上限约束），未知消息丢弃。
- **音频**：`YLA1` 二进制包由中继原样转发给已配对的协助方；中继仅对积压中的画面帧限流（8 MB），不对声音包做丢弃。音频内容不落盘、不写日志。
- **日志脱敏**：客户端日志、服务端日志都不打印密码；原生窗口也只在设备本机显示密码。

---

## 测试

```bash
# 服务端集成测试（8 项）
cd server && npm test

# 统一客户端单元测试（38 项：URL/ID/帧头、按键映射、输入跟踪/滚轮/坐标、几何适配、
# 自定义密码/4K/120 校验、YLA1 音频帧编解码与重采样/播放插值、剪贴板文本校验与消息、
# LaunchAgent plist 生成与路径识别、本机服务配置/密码/帧协议/输入注入表、
# 控制端假中继握手/认证/帧解码/错误关闭码/断开）
cd client && cargo test

# 需要真实音频设备或桌面剪贴板的可选测试（已在本机实测通过）
cd client
cargo test real_loopback_capture_hears_played_tone -- --ignored --nocapture   # 播放 440 Hz 音并回环采集
cargo test real_clipboard_worker_applies_remote_and_reports_local -- --ignored --nocapture  # 需桌面会话
```

客户端与测试相关说明：

- 网络层测试使用真实 TCP + 本地假 WebSocket 服务端，验证 `requesting -> auth -> connected -> ping/pong -> YLF1 帧解码 -> 输入转发 -> 断开回 Idle`、密码错误、错误码、关闭码。
- 客户端内置调试截图：`YUANLIAN_SCREENSHOT=/tmp/shot.png YUANLIAN_SCREENSHOT_DELAY_MS=3000 YUANLIAN_SCREENSHOT_EXIT=1 ./client/target/release/yuanlian`（可加 `YUANLIAN_SCREENSHOT_TAB=settings` 截设置页）；保存 PNG 后退出。需要截“等待确认”可先把 `require_approval` 设为 `true`。
- **本机权限限制**：自动化环境若未授予 macOS 辅助功能权限，无法注入真实系统键鼠事件；输入注入函数、按键/滚轮/文本协议与端到端连接（真实画面传输）由测试和手工/截图验证分别覆盖。

---

## 构建与发布

### macOS（Universal：Intel + Apple Silicon）

```bash
cd client
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
cd ..
mkdir -p dist
lipo -create client/target/aarch64-apple-darwin/release/yuanlian \
  client/target/x86_64-apple-darwin/release/yuanlian -output dist/yuanlian-universal
bash scripts/make-macos-app.sh dist/yuanlian-universal dist/YuanLian.app
ditto -c -k --norsrc --keepParent dist/YuanLian.app dist/yuanlian-macos-universal.zip
```

生成 `dist/yuanlian-macos-universal.zip`，解压后得到 `YuanLian.app`（显示名「远联」，ad-hoc 签名，不含 Apple Developer ID 公证）。

### Windows x64

在 Windows 上（或 GitHub Actions `windows-latest`）：

```powershell
cd client
cargo build --release
# 产物：client\target\release\yuanlian.exe（GUI 子系统，不弹出控制台窗口）
```

本机 macOS 交叉编译（可选，需要 `brew install mingw-w64` 与 `rustup target add x86_64-pc-windows-gnu`）：

```bash
cd client && cargo build --release --target x86_64-pc-windows-gnu
# 产物：client/target/x86_64-pc-windows-gnu/release/yuanlian.exe
```

### CI 自动构建与 Release

`.github/workflows/build.yml` 在 push / PR / 手动触发时执行：

- `test`：Node 服务端 `npm test`、客户端 `cargo test`、Docker 构建 `./server`；
- `macos`：交叉构建 arm64 + x86_64 后 `lipo` 成通用二进制，脚本打包 `YuanLian.app` 并上传 `yuanlian-macos-universal.zip`；
- `windows`：构建 `yuanlian.exe` 并上传 `yuanlian-windows-x64.zip`；
- 推送 `v*` 标签时自动创建 GitHub Release 并挂上 Windows / macOS 压缩包。

```bash
git tag v0.2.0 && git push origin v0.2.0
```

下载后的安装包均附带 `README.txt`（服务端 Docker 部署、连接步骤、macOS 权限与安全提示）。

---

## 已知限制

- **中继模型**：V1 不穿透 NAT 做 P2P，所有屏幕帧、系统声音、剪贴板和输入经服务端转发；默认 60 fps / 画质 62 / 最大宽度 1920，但实际帧率与带宽取决于本机 CPU（CPU 采屏 + JPEG 编码）、网络带宽和显示分辨率，4K / 120 fps 只是可配置的上限而非保证值。
- **单显示器、单控制者**：一次会话只共享一块显示器，不支持多屏拼接或会话中切换显示器（下次会话生效）；同一设备同一时刻只允许一个远程协助会话。
- **系统声音限制**：仅共享被控端**默认输出设备**的系统声音（非麦克风）；48 kHz 立体声 16-bit PCM、约 20 ms 一包，端到端延迟通常约 100–300 ms，适合影音/演示，不保证唇音同步。macOS 需要 14.2+（CoreAudio 进程 Tap），Windows 使用 WASAPI loopback；声卡/驱动不支持回环、设备被拔出或切换输出设备时采集可能失败，此时只在日志中提示并继续共享画面（重新开始会话即可恢复）。受 DRM 保护的音视频可能采集到静音；在同一台电脑上同时运行被控端和控制端测试会形成回环回声，属正常现象，请在两台电脑间验证。Linux 依赖 cpal 的 ALSA/PulseAudio 后端，未做实测。
- **剪贴板限制**：仅纯文本、最多 32768 个字符，不支持图片/文件/富文本（Word、网页富格式粘贴为纯文本）；不监听系统剪贴板历史；会话建立前复制的文本不会自动补发（会话开始后复制一次才会同步）。
- **开机自动启动限制**：仅在 macOS 客户端内提供，通过当前用户的 GUI LaunchAgent 在**登录后**自动启动远联（不是开机未登录前的系统级守护进程，也非 LaunchDaemon）；Windows / Linux 需自行将可执行文件加入系统启动项。移动 `.app` 后再次运行远联会自动更新 LaunchAgent 的路径；删除 `~/Library/LaunchAgents/io.yuanlian.desktop.plist` 或在设置页取消勾选即可移除。
- **无文件传输、无无人值守账号体系**：沿用免注册设计；UU 远程的账号设备列表、无人值守、固定验证码、远程开机、多端 App 等账号/增值能力不在本项目范围内。
- **快捷键限制**：控制端直接采集窗口内键盘，比浏览器少一层拦截；但操作系统/桌面保留的快捷键仍可能被本机先处理（`Ctrl+Alt+Del`、`Cmd+Tab`、`Cmd+Space`、`Win+L` 等）。中文等字符请用「发送文字到远程…」。
- **系统权限与界面差异**：macOS 未授权屏幕录制/辅助功能时无法采屏或注入；Windows 锁屏/UAC 弹窗不支持；Linux 建议 X11 + OpenGL。本机自动化环境因 macOS 未授权辅助功能，未对真实键鼠注入做端到端实测（协议与映射由单元测试覆盖，画面传输与连接流程已实测）。
- **GPU / 画质**：CPU 采屏 + JPEG 编码（未使用硬件编码器），4K / 120 fps 时单帧约数 MB、每秒数据量很高，一般只在局域网/高带宽且 CPU 足够强时接近上限；适合办公协助与影音演示，不适合竞技游戏串流。
- **分发**：目前是未公证的本地/CI 构建，macOS 首次打开可能需在系统设置中允许，Windows 未做代码签名或安装向导；客户端无系统托盘、自动更新；macOS 开机自启仅为登录后 LaunchAgent。
- **中文字体**：依赖系统字体；缺失时设置 `YUANLIAN_CJK_FONT`。
- **设备 ID 持久性**：`agents.json` 丢失后原客户端重新注册会获得新 ID；请备份服务端数据卷或本机配置中的 `id`/`secret`。
- **非端到端加密**：中继可见转发内容（不落盘）；公网必须使用 HTTPS/WSS，本地 `127.0.0.1` 的明文 `ws://` 仅用于内网/调试。

---

## 协议速查

**屏幕帧（本机服务 → 中继 → 协助方，二进制）**

```text
[4B "YLF1"][u32 BE width][u32 BE height][u32 BE frameSeq][JPEG bytes...]
```

**系统声音帧（本机服务 → 中继 → 协助方，二进制）**

```text
[4B "YLA1"][u32 BE seq][u32 BE sample_rate=48000][u16 BE channels=2][u16 reserved=0][interleaved stereo i16 LE PCM...]
```

一包 20 ms = 960 个立体声采样帧 = 3840 字节 PCM（1920 个 i16），整包 3856 字节；中继对画面帧做 8 MB 积压丢弃，但始终转发声音包和小体积 JSON。

输入坐标均为 0..1 归一化值，按当前画面等比映射；滚轮 `dy` 以 120 为一个常规步进单位。

**主要 JSON 消息**

| 方向 | 消息 | 说明 |
| --- | --- | --- |
| 客户端本机服务 → 中继 | `{type:"register", id?, secret?, name, platform, version}` | 注册/复用本机设备 ID |
| 中继 → 本机服务 | `{type:"registered", id, secret}` | 返回设备 ID 与凭据 |
| 中继 → 本机服务 | `{type:"incoming", requestId}` | 有协助方请求连接本机 |
| 协助方 → 中继 → 对方 | `{type:"auth", requestId, password}` | 提交连接密码（随机临时密码或自定义密码） |
| 对方 → 中继 → 协助方 | `{type:"auth_result", requestId, ok, reason?}` | 校验结果（人工确认时批准后才 `ok:true`） |
| 中继 → 协助方 | `{type:"connected", requestId, host:{name, platform}}` | 配对成功 |
| 中继 → 本机服务 | `{type:"peer_connected", requestId}` | 协助方接入，开始采屏 |
| 协助方 → 对方 | `{type:"input", kind, ...}`、`{type:"ping", t}` | 输入事件 / 心跳测速 |
| 对方 → 协助方 | `{type:"pong", t}` | 测速响应 |
| 双向 | `{type:"clipboard", text}` | 会话期间纯文本剪贴板同步（仅已配对会话，最多 32768 字符） |
| 对方向中继 | `{type:"kick"}` → 协助方收 `{type:"error", code:"disconnected_by_host"}` | 本机主动断开当前会话 |

**关闭码**

| 码 | 含义 |
| --- | --- |
| `4000` | `invalid_id` 设备 ID 格式错误或不存在 |
| `4001` | `replaced` 同一设备 ID 在别处登录，旧连接被替换 |
| `4003` | `auth_failed` 密码连续错误 5 次 |
| `4004` | `host_offline` 对方客户端不在线 |
| `4005` | `host_busy` 对方正在被其他人控制 |
| `4006` | `host_reconnected` 对方重新连接导致会话中断 |
| `4008` | `disconnected_by_host` 对方主动断开 |
| `4010` | `auth_timeout` 等待认证/确认超时（90 秒） |
