# 远联

## v0.18.2 无人值守与文件直通

使用文件直通请将两端都升级到 v0.18.2。首次迁移请在能操作 Mac 时进行。

1. Mac 新安装和日常启动均自动打开，不读取钥匙串。已经设置远联主密码的用户只需输入一次旧主密码，原证书、已保存验证码和动态码随之迁移。仅有旧钥匙串的用户会生成新证书，需重新输入保存过的验证码。如动态码仍在旧钥匙串，请先在旧版验证并关闭，升级后重新绑定。
2. 请保护好 Mac 登录账户。凭据保存在配置目录的 vault.bin，随机密钥存放在 ~/Library/Application Support/io.yuanlian.remote.keys 下。能以此用户身份运行的程序也可能读取密钥。请将两者分别安全备份，不要发送给他人。提示证书变化时，在对方「设置 → 设备身份」核对完整指纹，确认一致后才能在连接窗口更新证书并重连。更新会清除该设备原有的文件夹授权。
3. 固定密码验证通过后，默认已信任设备直接连接，新设备首次需要确认。若要让新设备也免确认，在被控端「设置 → 连接确认与二次验证」选择「无人值守 · 验证通过直接连接（含新设备）」并保存，也可在 Mac 迁移时勾选。此模式仍验证密码、证书与已启用的动态码，不会自动打开麦克风和隐私遮罩。选择「每次都在本机确认」时每次仍需允许。
4. 首次连接完成后，在被控端断开协助，进入「设置 → 文件直通」，选中已核对的设备并授权具体文件夹。再次连接后，在「控制中心 → 工具 → 文件传输」打开独立窗口。打开右侧授权目录，左右拖放文件或文件夹即可直接传输。仅限授权设备和目录，移除设备信任将撤销其目录授权。
5. 文件只走 P2P，关闭窗口后同一会话内继续传输。中断后重新拖入同一文件到原目录即可复用已校验分块。每批最多 4096 项、合计 1 TiB，不覆盖原文件，不传输点号开头的项目、链接或重解析点。
6. 点击远程窗口的绿色按钮或按 Ctrl+Alt+F 进入全屏。全屏隐藏本地顶栏，画面拉伸铺满并保留四角。两端比例不同时画面会略有变形。拖动右上角的方块可移动控制中心，点击展开，移开鼠标后贴顶半隐藏。悬停唤出后可点击「退出全屏幕」，也可再按一次快捷键。

## v0.18.1 全通道直连、文件续传与隐私遮罩（上一版）

两端至少需要 v0.18.1。点击会话顶部的信号图标，确认「控制通道」显示 P2P 直连（QUIC），「文件通道」显示已就绪。中继仍负责认证和信令。直连建立前或中途断开时，画面、系统声音、键鼠和剪贴板可以通过加密中继继续工作。文件、远程麦克风和多屏预览仅走直连。

- 跨网连接需要 WSS 和开启 P2P_PORT 的中继。仅支持 JPEG 的设备需要v0.18.1 中继才能跨网直连。可在设置中指定首选 UDP 端口，端口被占用时自动选择。路由器映射默认关闭，仅在受信任网络按需开启。
- 文件传输支持多选、拖入文件夹和两栏间拖拽。点击「共享所选」后，对方只能浏览本次分享的清单。接收前可查看清单。每批最多 4096 项、合计 1 TiB，跳过点号开头的子项，不支持符号链接及重解析点。接收目录默认为「下载 / 远联接收」。完成后核对 SHA-256，不覆盖同名文件。
- 关闭文件窗口后，同一次远程会话内继续传输。暂停后由发送方点「继续发送」，接收方重新确认。会话断开后，重新连接同一设备并选择原文件或目录，已保存的分块经校验后可复用。请保留接收目录内的 .part 文件。
- 在「SSH 工具」使用系统 SSH。远端已安装 tmux 时，点击「创建或恢复终端」，断线后再用同一账号、主机和会话名进入。TCP 和 SOCKS5 转发只监听本机 127.0.0.1，需先核对主机指纹并配置密钥或 SSH 代理。
- 多屏概览和独立预览窗口最多展示 8 屏，只有当前选中的桌面接受键鼠操作。麦克风须由被控方在连接确认时单独勾选，仅对本次直连有效。
- 可在连接设置中选择确认方式。动态码和断连锁屏需要单独开启。

### 隐私与系统确认

- 被控方在允许连接前，可以只为本次协助勾选「本次遮住本机屏幕」。Windows 10 2004 及更新版本的本地桌面用 Ctrl+Alt+F10 结束协助。Mac 点击本机屏幕上的「结束协助并恢复显示」。未开启人工确认时不会自动启用。会话结束后遮罩自动撤下。
- 这是遮挡旁观视线的本机窗口。系统弹窗、切换桌面、显示器热插拔、其他置顶窗口和不同显卡的采集方式都可能影响效果。先用不含隐私的画面验证两端。Windows RDP 会话及老系统不会显示该选项。Mac 依赖 ScreenCaptureKit，兼容采集可能把遮罩一并传出。
- Windows 上出现锁屏、UAC 安全桌面或交互桌面不可用时，暂停桌面采集和远程键鼠。回到已解锁的普通桌面后重新选择显示器并重启编码。不会接管登录界面或代替本机确认 UAC，文件和音频不会因此自动停止。如需暂停所有共享，请断开协助。

### 独立 STUN 节点（可选）

先配置 WSS 和主中继的 P2P_PORT。每个独立节点需要可达的公网 UDP 地址，且可向主中继发起 WSS 连接。独立节点只做短期 UDP 地址验证，主中继仍负责信令。请只使用自己管理的节点。

1. 每个节点单独运行 `openssl rand -hex 32` 生成密钥，妥善保存在主中继和对应节点的环境变量中，勿提交到仓库。不要使用设备密码或集群密钥。
2. 主中继配置 `STUN_NODES`，格式为 `公网IP:端口=密钥`。IPv6 地址需用方括号包裹。多项用逗号分隔，最多 4 项。反向代理需支持 `/ws/stun-node` 的 WebSocket 升级并保留授权头。更新主中继后重启服务。
3. 备用服务器在 server 目录运行 `npm ci --omit=dev`。设置 `STUN_PRIMARY` 为主中继的 wss 地址，`STUN_ENDPOINT` 为与主中继配置一致的 IP 和端口，`STUN_KEY` 为该节点密钥。只需开放对应 UDP 端口并运行 `node src/stun-node.js`。日志出现 `STUN listener connected` 后，后续新会话即可使用。不要把这些密钥提供给桌面端。
4. 每种地址族先试主节点，再尝试在线的备用节点或其他 DNS 地址，每族最多 3 个地址。直连只采用已验证的地址和端口。切换网卡时控制端尝试迁移 QUIC 连接。公网地址、NAT 或信令同时失效时仍可能需要重连。

## v0.18.0 多中继选路与 Windows Server 启动兼容

- 只用一台中继可保留原设置和 v0.16.0 中继，也能使用新的 Windows 界面兼容模式。
- 多中继需要两端和全部节点升级到 v0.18.0。在两端「设置 → 中继与线路」填写相同的主中继和最多 4 台备用中继，保存并应用。更换主中继地址会重新分配本机 ID。添加或移除备用节点会重连本机接入服务，请避开正在进行的会话。
- 被控端首次注册必须能连上主节点。主节点签发备用注册凭据，备用节点验证后使用同一设备 ID，无需复制设备数据库。被控端会缓存该凭据，主节点临时离线也可登录备用节点。每台设备只允许一个控制者。所有中继共用主节点地址对应的设备证书信任记录。
- 自动选路时，同时检测可用节点到对端的往返延迟、抖动、探测超时、发送排队和 16 KiB 样本的额外传输时间。设置页的「并发测速」只检测本机到节点。信号面板中的探测超时不代表 UDP 视频丢包率，短样本也不代表实际可用带宽。选「固定」可指定控制中继并停用自动切换。画面仍优先尝试局域网或跨网直连。
- 约每 10 秒复测。仅在中继传画面、没有文件传输或待确认文件、无需人工确认且另一条线路连续三次明显更好时主动换线。线路断开时，原窗口尝试在其他节点重新认证，画面会有短暂停顿。恢复凭据只在内存中有效 20 秒，原设备证书必须匹配，开启人工确认后需再次允许。中断的文件传输需要重发。主动断开、密码错误和证书异常不会触发自动重连。

### 配置中继组

1. 保留原主节点的数据目录。用 `openssl rand -hex 32` 生成一份集群密钥。在每台中继的服务环境或 Docker Compose 的本机 `.env` 中设置相同的 `RELAY_CLUSTER_KEY`，主节点设置 `RELAY_REPLICA=0`，其余节点设置 `RELAY_REPLICA=1`。每组只允许一台主节点。集群密钥只放在受信任的服务器上，不要写入客户端或提交到仓库。
2. 各节点使用独立数据目录。Docker Compose 部署在各自目录运行 `docker compose up -d --build`。反向代理应转发整个 `/ws/` 路径，包括新增的 `/ws/probe` 和 `/ws/replica`，支持 WebSocket 升级。公网节点请全部使用 WSS，WS 会暴露注册凭据和信令。需要跨网画面直连时，每台中继还需按下文配置 P2P 端口。
3. 确认被控端设置页各节点显示「已注册」，再从控制端连接。先检查信号面板中的当前中继，再在测试环境停掉该节点验证恢复。密钥轮换时需在全部节点同步更换，并让被控端重新连上主节点获取新凭据。

## v0.17.0 低延迟视频传输

两端都升级到 v0.17.0 后，原生视频会自动尝试数据报传输。可沿用 v0.16.0 中继，无需增加中继端口。任一端仍为 v0.16.0 时继续使用原有可靠传输。

- 局域网在已有 TLS 直连内协商端口和密钥，双向探测通过后用 AES-256-GCM 保护的 Raw UDP 发送小的帧间画面。跨网使用 ICE 建立的 QUIC 连接发送 QUIC DATAGRAM。键鼠、声音和文件仍走原有加密通道。
- 关键帧和超过 35 KiB 的画面走可靠通道。多片画面带一片冗余数据，可恢复丢失的一片。无法及时补齐时请求重发并切回可靠传输。窗口最小化时允许暂停发送。
- 点击会话信号图标查看画面通道、数据报帧数和修复数。解码和显示帧率现在按同一时间段统计，前者是交给界面的画面数，后者是界面采用的画面数。编码目标是上限，静止画面不必持续刷新。
- 如需对比原有传输，请在任一端设置 `YUANLIAN_DISABLE_DATAGRAMS=1` 后完全退出远联并重启。

## v0.16.0 硬件视频与服务器启动兼容性

两端升级到 v0.16.0 后，程序根据控制端的硬解能力和被控端可用的硬件编码器，依次尝试 AV1、HEVC、H.264。点击会话窗口的信号图标可查看实际编码和解码器。中继至少需要 v0.15.0，使用 v0.15.0 客户端时沿用旧视频格式。

- Windows 优先尝试 NVIDIA NVENC 和 NVDEC，其他设备尝试兼容的 Media Foundation 硬件组件。Mac 使用 VideoToolbox。能播放 AV1 的设备不一定能编码 AV1。
- 新编码仅使用 8 位 4:2:0。硬解失败时，控制端会请求在原连接内改发 H.264。排查兼容问题时，可设置 `YUANLIAN_VIDEO_CODEC=h264` 后重启，也可用 hevc 或 av1 限制优先尝试的格式。
- Windows Server 2016（14393）及同代 RDP 会话默认使用 GDI 纯 CPU 绘制界面，绕开 DX12 适配器初始化。较新服务器和 RDP 会话默认走 DirectX 12，普通桌面默认使用 OpenGL。可指定环境变量 YUANLIAN_RENDERER=gdi 手动启用兼容模式。启动日志位于 %APPDATA%\yuanlian\remote\config\startup.log。

## v0.15.0 端到端加密

请在同一个维护窗口内升级中继、Windows 和 Mac 客户端。先部署新版 `server`，检查 `/api/health` 的版本，再升级两端。旧版无法接入新版中继，新版客户端也不会向旧中继提交连接密码。正在进行的会话会在中继重启时断开。

- 连接时照常填写 ID 和验证码。两端通过 OPAQUE 验证密码，再用设备证书建立双向 TLS 1.3。点击会话顶栏的信号图标，可分别查看会话加密、设备认证和中继信令。
- 局域网视频邀请经加密通道传递。跨网 QUIC 视频使用会话绑定的证书和令牌。直连失败后，视频回到加密的中继通道。
- 设置中的「设备身份」可查看本机证书指纹。已记录设备的证书变化时会阻止连接。请通过独立方式核实对方的新指纹，确认后再移除旧记录。首次验证依赖密码，设备名称和 9 位 ID 本身不能证明身份。
- 升级前请确认自己知道固定密码。旧配置会转换为 OPAQUE 验证记录，无法从新版界面找回原密码。控制端的记住密码功能改用系统凭据库。请妥善处理旧备份，不要与旧版共用配置目录。

会话内容包括画面、声音、键鼠、剪贴板和文件。中继仍可看到注册信息、设备标识、握手及路由元数据、流量大小和时间。公网请使用 WSS，避免在网络上暴露注册凭据。SSH 工具仍由操作系统的 SSH 客户端独立验证。

## v0.14.1 Windows 启动兼容性

Windows x64 客户端内置 VC++ 运行库，修复缺少 VCRUNTIME140_1.dll 时无法启动的问题。Media Foundation 改为按需加载，缺少该组件时仍可尝试软件解码。该历史版本仅适用于旧中继。

## v0.14.0 跨网画面直连

- Windows 和 macOS 先显示中继画面。局域网 TLS 直连优先，局域网不可用时，支持新版的两端可通过自建中继探测公网地址，再用 ICE 检查 IPv4 和 IPv6 路径。控制端选择先完成证书验证的 QUIC 连接。信号面板在收到并解码第一帧后显示实际通道。
- 仅 H.264 画面走跨网直连。声音、键鼠、剪贴板和文件仍走中继。中继协助双方发现地址，直连令牌由两端从加密会话派生。对方会获知参与直连的公网地址。若不希望进行公网地址探测，可设置 `YUANLIAN_DISABLE_P2P=1` 并重启客户端。
- 修复 Mac 应用启动后 Dock 图标变大的问题，运行时和安装包复用相同的带透明边距图标。

## v0.13.0 视频优化

- v0.13.0 优化连续播放。发送队列满时，先等空位再编码，让采集端仅保留最新画面，避免因短时积压切到 JPEG。持续积压时逐级下调帧率，支持动态调节的编码器同步降低码率。队列恢复后逐级提高。信号面板分别显示编码目标与实际带宽，静止桌面帧率较低属于正常现象。
- Mac 使用最多两个待完成的编码任务，按提交顺序输出。为没有声明帧重排深度的兼容 VideoToolbox 视频补充低延迟信息，Windows 优先硬解，保留 OpenH264 备用。Mac Dock 图标主体缩到画布约 80%，Windows 图标不变。
- 硬解画面优先使用 Windows D3D11 共享纹理或 Mac IOSurface 显示，驱动不支持时自动改用 NV12 上传。可设置 YUANLIAN_DISABLE_GPU_SHARE=1 后重启，强制使用兼容路径。
- v0.12.6 修复控制 Mac 时出现两个鼠标指针的问题。Mac 允许远程键鼠操作时，ScreenCaptureKit 不再把系统指针录进视频。若在 Mac 设置中关闭远程键鼠操作，视频会保留演示者的指针。
- v0.12.5 支持多网卡局域网画面直连。两端升级后，即使中继在本机或通过 IPv6 连接，也会尝试可用的局域网 IPv4 地址。尝试失败时继续使用中继。
- Mac 由 ScreenCaptureKit 唤醒编码线程，静止画面会降低帧率。Windows 为硬解补充帧边界和关键帧标记。信号面板分别显示每秒进入解码器和提交显示的帧数，硬解切换到软解时提示原因。
- v0.12.4 的 Windows 客户端在硬解启动失败时，使用内置的 OpenH264 回放起始视频包。点击信号图标查看实际解码方式。调试时可设置环境变量 YUANLIAN_FORCE_OPENH264=1 直接使用 OpenH264。
- v0.12.3 支持分开发送 H.264 参数和关键帧，硬解启动没有输出时可重用起始帧切换到系统软解。v0.12.2 在 H.264 缺帧后等待下一张独立关键帧并恢复播放。硬件解码出错时先尝试系统 H.264 软解。v0.12.1 调整中继视频的启动缓冲，避免解码器刚启动时因短时积压切回 JPEG。点击信号图标可查看直连状态及视频回退提示。对方版本与采集失败原因需要被控端也使用 v0.12.1 或更新版本。中继可继续使用 v0.12.0。
- Windows 先用 DXGI 取得桌面纹理，由 D3D11 缩放、转换颜色，优先使用 NVIDIA NVENC，其他受支持的驱动可使用系统硬件编码器。Windows 接收端使用 Media Foundation 与 D3D11 解码。
- macOS 12.3 及以上接入 ScreenCaptureKit 和 VideoToolbox。被控端需允许屏幕录制。采集与编码所需的权限或硬件不可用时，尝试原有兼容路径。
- 新版先发送一张宽度不超过 1280 像素的预览，再切换到设定画质。点击远程窗口的信号图标可看连接到首帧、取帧、编码和解码耗时，以及实际使用的视频模式。
- 局域网直连只需两台电脑都运行新版即可协商原生 H.264。经中继传输原生 H.264 还需要 v0.12.0 中继。旧中继保留 JPEG 兼容传输。设置环境变量 YUANLIAN_DISABLE_NATIVE_VIDEO=1 再启动可暂时关闭原生视频。

编码端直接使用 GPU 纹理或系统像素缓冲。解码端在支持共享的设备上避免整帧读回和重新上传。Windows 使用显卡内的颜色转换及纹理复制，Mac 直接导入 IOSurface 的两个平面。取帧耗时指获取图像和提交预处理的时间，画面包读取指直连收到包长后读完该帧的时间，不代表端到端时延。

## 桌面功能

- **局域网配对**。两台电脑都打开「局域网配对」。允许协助且中继在线时，每 3 秒在本地网络广播设备 ID、名称和系统（IPv4 UDP 39741），不广播验证码。选择「配对」后核对设备 ID、输入验证码，仍通过原有中继验证。找不到时可直接输入 ID。请只在可信网络中打开该页。
- 文件与终端的最新操作方式见文首。
- **Mac 键盘映射**。控制端打开「设置 → Mac 键盘映射」修改 Control、Command、Option、Shift，点击「保存并应用」。任意一端为 Mac 时生效，可恢复自动映射。

- 关闭主窗口时，Windows 自动收起到托盘，macOS 自动收起到菜单栏。远联继续运行，已打开的远程窗口不受影响。要结束程序，请从 Windows 托盘右键菜单或 Mac 菜单栏图标中选择「退出远联」。Windows 登录自启默认关闭，启用后启动到托盘。
- 正式 Windows 包附带「远联系统助手安装.exe」。用户单独确认管理员权限后才会安装为 LocalService 服务。它通过只读事件报告网络可用和系统唤醒，不读取账号、设备或验证码。客户端仍需运行，允许远程协助且没有活动会话或待确认请求时才会尝试重新连接中继。助手在 Windows 的已安装应用中单独卸载。
- Windows 和 macOS 在「设置 → 检查更新」使用已登录私有仓库的 GitHub CLI。只下载对应系统的新正式版安装包，核对 GitHub 提供的文件大小和 SHA-256，结束会话后可退出并打开安装向导。免安装版也会使用安装向导。更新功能不保存 GitHub 令牌。
- Windows 完整打包需先构建 release，再使用 PowerShell 执行 `./scripts/package-windows.ps1 -Makensis "C:\Program Files (x86)\NSIS\makensis.exe"`。脚本使用 .NET Framework 编译并自测助手。macOS 交叉构建的 Windows 包仅包含客户端。

界面参考 OpenRemote 桌面版布局与视觉规范（仅参考设计，不包含其源码与素材）的跨平台原生远程桌面：**一个 Docker 服务端 + 一个统一桌面客户端**。

两台电脑安装同一个 **远联 客户端**，无需注册或登录：

- 被协助方打开客户端的「远程协助」，直接看到本机的 **9 位设备 ID** 和 **验证码**（默认随机临时密码，也可以自定义固定密码）；
- 协助方在自己客户端的「连接设备」输入对方的设备 ID 和验证码，点击「连接」；连接成功一次后验证码会记在本机，下次无需重输；
- 连接建立后，协助方即可在客户端内看到并操作对方桌面、听到对方系统声音、双向同步文本与截图剪贴板；被协助方可以随时断开；
- 同一台电脑既能被远程协助，也能去协助别人，不需要装两个不同的程序。

> 请仅用于你拥有或已获授权管理的设备。公网部署服务端务必套上 HTTPS/WSS（见下文）。

---

## 功能特性

- **统一客户端（原生桌面软件）**：Rust + egui/eframe 直接绘制窗口，不依赖浏览器或 WebView；Windows / macOS / Linux 编译为单个可执行文件。
- **免注册免登录**：首次启动自动向中继注册并分配固定 9 位设备 ID；凭据（`id` + `secret`）保存在本机配置文件，服务端只保存 `secret` 的 SHA-256 哈希。
- **随机临时密码 / 自定义密码**：默认启动时随机生成 8 位易读密码，仅存在内存，每次会话结束自动更换，也可在首页手动更换；在「设置」中填写 4–64 个字符即可改用固定的自定义密码（会话结束、连续 5 次错误都不再自动更换），勾选清除固定密码后可恢复临时密码。
- **远程协助首页与会话**
  - 白色首页左侧是设备 ID 和验证码输入框，右侧是本机 ID、协助开关和分享按钮。验证码默认隐藏，点击眼睛可查看。
  - 侧栏可进入远程协助、全部设备、收藏设备和设置。中继状态菜单提供重新连接、配置目录和关于远联等操作。
  - 首页下方列出最多四台已保存设备。点击「连接」会打开一个独立的远程窗口。主窗口保留在原页面，可继续连接其他设备。
  - **会话顶栏、控制中心与网络详情（OpenRemote 桌面会话风格）**：顶栏左侧为红黄绿三点窗口按钮、白色设备标签（对方名称 + 绿色盾牌）、白色「显示器 N」标签、切换下一屏幕按钮（双屏箭头）和绿色信号格 + 等宽字体计时；右侧为静音/恢复图标按钮与「控制中心」按钮（空白处可拖动窗口）。点击「控制中心」展开近白圆角浮层菜单：
    - 菜单项：显示器 N、切换下一个屏幕（`Ctrl+Alt+→`）、画质、窗口、声音、外设、工具、更多、进入全屏幕（`Ctrl+Alt+F`）、红色「退出远控」；悬停菜单行以主色（危险项为红色）高亮，点击或悬停带箭头的分组在左侧展开 332px 子菜单；
    - 选项均实际生效：切换被控端下一块显示器、临时切换本次会话画质档位（跟随被控端 / 清晰优先 / 均衡 / 省流）、全屏与最大化、静音/恢复远程声音、发送文字到远程、打开配置文件夹、打开网络详情/关于远联、退出远控；执行结果通过底部提示条反馈；
- **网络详情卡片**：点击顶栏信号格或计时器，查看画面通道、编解码器、分辨率、帧率、带宽和控制通道往返时间。硬件流水线暂无单帧解码计时，显示为「—」。控制通道延时不代表画面端到端延时。
- **我的设备 / 收藏设备（设备列表）**：成功连接过的电脑自动保存（名称、平台、上次连接时间、成功连接次数）；支持手动添加 9 位设备 ID、设置/覆盖备注名（别名）、收藏置顶、搜索与移除；备注名只保存在本机。「全部设备」页顶部为「已保存设备 N 台」+ 白色圆角列表卡片（平台图标、名称、设备 ID/平台/上次连接/次数，右侧「连接」「收藏星标」「移除」按钮），下方为「添加设备」卡片（设备 ID 与备注名两列输入 + 胶囊保存按钮）；「收藏设备」页结构与筛选一致。
- **记住验证码**。仅在对方验证并同意后，才尝试保存到 Windows 凭据管理器或 Mac 本地自动解锁的加密凭据库。系统凭据库不可用时不会回退到明文文件。移除设备时同时请求删除对应的凭据。
- **已移除的功能**：设置页的「运行日志」、侧栏与首页的「连接记录」「最近连接」、设备页说明文字均已去掉；连接记录不再写入或展示，旧版 `history.json` 中的 `records` 会在下次保存时自动清除。
- **被控能力内嵌**：同一个客户端后台运行本机服务，接收连接请求、校验连接密码、采集屏幕、编码 JPEG 或 H.264、采集系统声音、同步文本/截图剪贴板、注入键鼠与文本、统计流量。
- **系统声音共享（被控端 → 控制端）**：被控端对默认输出设备做系统回环采集（macOS CoreAudio 进程 Tap / Windows WASAPI loopback），重采样为 48 kHz 立体声 PCM，以独立高优先级队列随中继转发（控制端队列上限 1 秒，约 20 ms 一包）；控制端通过自己的默认输出设备低延迟播放，不占用麦克风。**Windows 控制端优先使用 WinMM `waveOut`（48 kHz 立体声 16-bit PCM，与 v0.6.0 一致）**，WinMM 无法打开时自动回退到 cpal/WASAPI 播放；控制端播放设备打开失败会每 3 秒自动重试（切换/热插拔输出设备后可恢复）并自动清除错误提示。**macOS 被控端共享系统声音需要「音频录制 / Audio Capture」权限**（macOS 26+ 起由系统 TCC 管控；应用包 Info.plist 已声明 `NSAudioCaptureUsageDescription`，首次开始或接受共享声音的会话时 macOS 会弹出授权提示，请点「允许」；若未授权或拒绝，CoreAudio 进程 Tap 会返回全零采样，控制端听到的是静音）。Windows/macOS/Linux 被控端采集失败会每 2 秒自动重试（例如默认输出设备暂时缺失、切换设备或音频服务重启），并通过 `audio_status` 告知控制端具体原因；被控端关闭系统声音共享时会发送「对方已关闭系统声音共享」，控制端 6 秒内未收到任何声音包也会提示确认被控端已开启共享且正在播放。播放失败或对方无法采集时，控制端会弹出中文提示（如「无法播放远程声音：…」「对方未能共享系统声音：…」），控制中心也会显示「对方未共享系统声音」；点击会话顶栏扬声器图标或控制中心「静音远程声音」都会提示已静音/已恢复。
- **双向剪贴板同步（纯文本 + 截图/图片）**：会话期间任意一方复制文本或截图，另一方在本地/远程会话中直接粘贴即可；文本最多 32768 个字符，80 ms 轮询；截图/图片以 `YLI1` 二进制帧（`[4B "YLI1"][u32 BE 宽][u32 BE 高][PNG...]`）经中继双向转发，最长边 ≤ 8192、总像素 ≤ 1677 万、单帧 ≤ 24 MB，700 ms 轮询并用摘要去重。跨 macOS 与 Windows/Linux 自动转换 Cmd/Ctrl；粘贴时先发送剪贴板内容再发粘贴键，被控端等写入成功后才注入按键；写入失败重试并提示。非文本剪贴板中不支持的格式会被忽略。
- **画质最高 4K / 120 fps**：帧率上限可选 5–120 fps、画面最大宽度可选 640–3840 px，内置「1080p · 60 fps」「4K · 120 fps」「省流」预设；实际帧率取决于 CPU 编码速度、网络带宽与显示器刷新率。
- **跨平台开机自动启动**：设置页开关即时生效——macOS 注册/注销 `~/Library/LaunchAgents/io.yuanlian.desktop.plist`（LaunchAgent，`launchctl bootstrap` 到当前用户 GUI 域）；Windows 写入/删除当前用户启动项 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\YuanLian`（安装向导写入同一项）；Linux 写入/删除 XDG 自启动项 `~/.config/autostart/io.yuanlian.desktop.desktop`。程序更新或移动位置后再次打开会自动刷新启动项路径。
- **安装包 / 安装形式交付**：Windows 提供 NSIS 中文安装向导 `YuanLian-Setup-0.18.2-x64.exe`（每用户安装到 `%LOCALAPPDATA%\Programs\YuanLian`、开始菜单/可选桌面快捷方式、可选随 Windows 启动、应用卸载项，无需管理员权限；另保留免安装 zip）；macOS 提供拖拽安装 `YuanLian-0.18.2-macos-universal.dmg`（内含 Applications 快捷方式）、安装器 `YuanLian-0.18.2-macos-universal.pkg`（安装到 /Applications）与 app 压缩包；应用图标与 Windows exe 资源（图标、产品名、版本）已内嵌。
- **更完整的设置页**：单列圆角卡片分组（常规 / 安全与连接密码 / 画面与显示 / 权限与确认 / 声音与剪贴板 / 系统与启动），底部固定「保存并应用」操作栏，新增「填入默认选项」（只重置画质、帧率、权限等选项，保留服务器地址、设备名称与验证码，保存后生效）；不再显示运行日志面板。
- **可选人工确认**：开启后，对方通过密码验证还需在本机客户端点击「允许」；60 秒未确认自动拒绝。
- **仅观看模式**：可关闭远程键鼠注入，只允许观看画面。
- **安全机制**。每台被控设备同一时间只接受一位控制者。每分钟最多发起五次未完成验证的密码握手，验证成功后计数清零。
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
               │  WSS /ws/control?id=<对方9位ID>&e2ee=1（发起控制）          │
               ▼                                                     ▼
┌─────────────────────────────────────────────────────────────────────────────────────┐
│                   远联 服务端（Docker 部署，Node.js + ws）                  │
│  · /api/health 健康检查                                                             │
│  · 设备注册/凭据校验 · 在线状态 · 握手消息转发 · 人工确认 · 单会话配对 · 限速/心跳     │
│  · 无数据库：仅 DATA_DIR/agents.json 保存 设备ID -> sha256(secret)                  │
└─────────────────────────────────────────────────────────────────────────────────────┘
```

- **统一客户端**：同一个进程里同时包含「本机服务」（host 角色，旧的 `/ws/agent` 通道）和「远程协助」（controller 角色，`/ws/control` 通道）。两台电脑装完全相同的程序。
- **连接流程**：协助方输入对方设备 ID 和连接密码 → 服务端找到对方并转发 `incoming`/`auth` → 对方本机校验密码（或等待人工允许）→ 服务端配对 → 对方采集屏幕逐帧发送给协助方，同时按设置共享系统声音、同步文本剪贴板；协助方的键鼠/文本输入与剪贴板内容沿同一会话转发回来注入或写入。
- **局域网画面直连**：验证通过后先显示中继画面。双方使用新版客户端，且有可用网卡处于同一私有 IPv4 子网（按网卡掩码判断，范围最大 /16）时，可切换至加密直连。声音、键鼠和剪贴板继续通过中继传送。
- 当双方和中继都支持跨网 P2P 时，先给局域网直连 1.2 秒的优先时间，随后最多用 9 秒在后台尝试跨网直连。UDP 被阻止、端口映射不稳定或连接中断时使用中继。

### 目录结构

```text
yuanlian/
├── client/                         # 统一原生桌面客户端（Rust + egui）
│   ├── src/
│   │   ├── main.rs                 # CLI、配置初始化、启动本机服务与 eframe
│   │   ├── app.rs                  # 应用状态：被控服务 + 控制连接 + 远程输入
│   │   ├── app/ui.rs               # 样式、顶栏、事件循环、输入采集、几何换算
│   │   ├── app/ui/navigation.rs    # OpenRemote 风格左侧栏（远程协助 / 全部设备 / 收藏 / 底部设置）与白色页头
│   │   ├── app/ui/dashboard.rs     # 远程协助首页：连接设备、本设备和已保存设备快捷入口
│   │   ├── app/ui/devices.rs       # 我的设备/收藏设备：记住的验证码直连、收藏、备注名、手动添加、搜索、移除
│   │   ├── app/ui/settings.rs      # 设置（单列分组卡片 + 固定底栏）
│   │   ├── app/ui/session.rs       # 远程桌面会话、自适应缩放、覆盖层、全屏、提示条
- **网络详情卡片**：点击顶栏信号格或计时器，查看画面通道、编解码器、分辨率、帧率、带宽和控制通道往返时间。硬件流水线暂无单帧解码计时，显示为「—」。控制通道延时不代表画面端到端延时。
│   │   ├── history.rs              # history.json：我的设备与记住的验证码持久化（0600，丢弃旧连接记录）
│   │   ├── host.rs                 # 本机服务：注册/认证/审批/会话/采集调度
│   │   ├── host_state.rs           # 运行状态、密码轮换、日志
│   │   ├── host_config.rs          # config.json 读写与校验、自定义密码规则
│   │   ├── host_capture.rs         # 原生视频调度与 xcap / JPEG 兼容路径
│   │   ├── host_input.rs           # enigo 键鼠/滚轮/文本注入
│   │   ├── host_ops.rs             # 设置、换密码、审批、断开、重连操作
│   │   ├── host_protocol.rs        # YLF1 帧编码、输入事件定义
│   │   ├── audio.rs                # YLA1 系统声音：cpal 回环采集（失败重试）+ 重采样 + WinMM 优先 / WASAPI 回退
│   │   ├── clipboard.rs            # arboard 纯文本/截图剪贴板轮询同步与去重
│   │   ├── autostart.rs            # 开机自动启动：macOS LaunchAgent / Windows Run / Linux XDG
│   │   ├── control.rs              # 远程协助：WebSocket、hello、认证、记住验证码、帧解码、音频播放
│   │   ├── build.rs                # macOS 弱链接 CoreAudio；Windows 嵌入图标与版本资源
│   │   ├── input.rs                # 控制端键鼠状态与输入 JSON
│   │   ├── keys.rs                 # egui Key -> W3C code 映射
│   │   ├── protocol.rs             # 地址规范化、设备 ID、帧头、错误文案
│   │   ├── fonts.rs                # 系统 CJK 字体探测（PingFang/微软雅黑 Regular + Semibold/Bold）
│   │   └── testdata/sample.jpg     # 网络层测试样本帧
│   ├── assets/{AppIcon.icns,AppIcon.ico,icon-1024.png}  # 应用图标（scripts/make-icons.sh 生成）
│   └── Cargo.toml
├── server/                         # Node.js 中继服务端（Docker）
│   ├── src/{index.js,config.js,registry.js,hub.js}
│   ├── test/relay.test.js
│   ├── Dockerfile
│   └── package.json
├── deploy/                         # Caddy HTTPS 反向代理 Compose 示例
├── scripts/make-icon.swift         # 用 AppKit 绘制 1024px 应用图标
├── scripts/make-icons.sh           # 生成 AppIcon.icns / AppIcon.ico / icon-1024.png
├── scripts/make-macos-app.sh       # 生成 远联.app（Universal）
├── scripts/make-macos-dmg.sh       # 生成拖拽安装 DMG（内含 Applications 快捷方式）
├── scripts/make-macos-pkg.sh       # 生成安装器 PKG（安装到 /Applications）
├── scripts/windows-installer.nsi   # Windows NSIS 安装向导（每用户、无管理员权限）
├── scripts/build-dist.sh           # 一键构建全部 macOS / Windows 发布产物
├── packaging/README.txt            # 安装包内使用说明（随安装包与 dist 分发）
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

1. 两台电脑的客户端打开「远程协助」都会在「本设备」面板显示自己的 9 位设备 ID 和验证码（默认是随机临时密码）；
2. 被协助方点击「复制并分享」发给协助方；
3. 协助方在「连接设备」输入对方设备 ID 和验证码（或点「粘贴分享信息」自动识别），点击「连接」；
4. 连接成功后立即进入远程桌面，并可同时听到对方系统声音、双向同步文本与截图剪贴板（默认开启，可在设置页关闭）；若被协助方开启了「每次都在本机确认」，需在 60 秒内点击「允许」。
5. 首次连接成功后，本机客户端会按设备 ID 记住验证码；之后在「我的设备」点「连接」、点选该设备或直接填入设备 ID 时都会自动带入，无需重复输入。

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
  --id <设备ID>      预填要连接的对方设备 ID（可带空格）；若此前连接成功并记住验证码会自动带入
  --password <密码>  预填对方的连接密码（随机临时密码或自定义密码）；与 --id 同时提供（或 --id 命中已记住的验证码）时启动后自动连接
  --fullscreen       以全屏启动
  --reset-id         清除本机设备 ID 与凭据，重新注册后分配新设备 ID
  -h, --help         显示此帮助
  -V, --version      显示版本号

环境变量：
  YUANLIAN_SERVER    未指定 --server 时使用的中继服务器地址
  YUANLIAN_CJK_FONT  指定中文字体文件路径（默认自动探测系统字体）
```

`--server`、`--name`、`--id`、`--password` 支持 `--flag=value` 写法；命令行设置的服务器/名称会写回配置文件。首次启动默认服务器为 `ws://127.0.0.1:18080`，可在「设置」里修改。

### 界面说明

- 首页固定为 1080 × 690，独立的会话窗口支持缩放。可在左侧选择远程协助、全部设备、收藏设备或设置。
- 在「连接设备」输入对方 ID 和验证码，也可粘贴分享信息。选择「观看模式」时仅查看远端画面。
- 在「本设备」可以复制 ID、显示或更换临时验证码、复制分享信息，以及关闭他人远程协助。固定验证码可在设置页修改。
- 每台设备使用独立窗口，可以并排观看；再次连接已打开的设备会唤起原窗口。声音、键鼠和剪贴板跟随获得焦点的窗口。使用新版中继和被控端时，最小化会暂停该窗口的画面采集，还原后恢复。
- **全部设备 / 收藏设备与添加设备**：页面为上下结构——上方是「已保存设备 / 收藏的设备」区域（OpenRemote 列表分组：白色圆角卡片，每行左侧 40px 平台图标，中间名称 + 收藏星标 + 设备 ID/平台/上次连接时间/次数，右侧「连接」蓝色胶囊、星标图标按钮与「移除」柔和红色按钮）；已记住验证码的设备点「连接」会直接连到对方，无需再次输入。下方是「添加设备」卡片：标题 20px + 副标题，两列输入框（设备 ID 与备注名（可选），重复 ID 覆盖备注，备注名最多 32 字符）与「保存到设备列表」胶囊按钮；页面无额外说明段落。点侧栏「收藏设备」只显示已收藏设备，结构相同。
- **远程会话页**：顶栏采用 OpenRemote 桌面会话布局——左侧依次为红黄绿三点窗口按钮、白色设备标签（对方名称 + 绿色盾牌状态图标，悬停显示平台）、白色「显示器 N」标签（悬停显示平台与分辨率）、切换下一屏幕按钮（双屏箭头，`Ctrl+Alt+→`）与绿色信号格 + 等宽字体会话计时；右侧为静音/恢复远程声音图标按钮（有声时显示）与「控制中心」按钮（展开时深色按下态）。除控件外的空白顶栏可拖动窗口，双击切换最大化。画面按比例居中适配窗口，黑边填充；窗口可拖拽四边/四角自由缩放或最大化，画面随窗口大小自适应。
- **控制中心（会话内下拉菜单，选项均实际生效）**：点击「控制中心」展开右侧近白圆角浮层菜单，依次为「显示器 N >」「切换下一个屏幕 Ctrl+Alt+→」「画质 >」「窗口 >」「声音 >」「外设 >」「工具 >」「更多 >」，分隔线后是「进入全屏幕 Ctrl+Alt+F」与红色「退出远控」；悬停行以主色高亮（退出远控为红色高亮），点击或悬停带箭头的菜单行会展开左侧 332px 子菜单；点击可执行项后会立即准备/发送请求或在本机生效，并通过底部提示条显示结果（失败也会说明原因）：
  - 显示器 N / 切换下一个屏幕：显示当前共享的显示器编号与分辨率；点击「切换下一个屏幕」会向被控端发送切换请求，被控端连接多块显示器时切到下一块（画面分辨率与顶栏标签自动更新），只有一块时提示「被控端仅连接了一块显示屏，无法切换」。
  - 画质：可选「跟随被控端设置」「清晰优先（最高 3840 px）」「均衡（最高 1920 px）」「省流（最高 1280 px）」，临时调整本次会话被控端的画面宽度上限与编码质量，当前档位带勾选标记；不写回被控端配置，断开后恢复。
  - 窗口：可点击切换「全屏显示」与「最大化窗口」（勾选表示当前状态），并显示当前窗口大小与自由缩放提示。
  - 声音：可点击「静音远程声音」/恢复（勾选表示已静音），显示当前状态或对方未共享声音的原因。
  - 外设：显示剪贴板同步状态（已开启 / 已关闭 / 写入失败）与「外设重定向暂未支持」（仅状态说明）。
  - 工具：文件传输、内嵌「发送文字到远程」输入框 +「发送」按钮（回车也可发送），以及「打开配置文件夹」。
  - 更多：显示当前 RTT 的「网络详情」入口与「关于远联」。
  - 全屏 / 退出远控：点击「进入全屏幕」切换全屏；点击红色「退出远控」会立即结束并关闭当前会话窗口。
  点击菜单外任意位置、顶栏空白处或按 Esc 关闭菜单；菜单打开期间暂停向被控端发送键鼠和文字输入。`Ctrl+Alt+F`（macOS 也支持 `Cmd+Option+F`）切换全屏，`Ctrl+Alt+→`（macOS 也支持 `Cmd+Option+→`）切换被控端下一块显示屏；这两个快捷键仅在本机处理，不会转发给被控端。
- **网络详情卡片**：点击顶栏信号格或计时器，查看画面通道、编解码器、分辨率、帧率、带宽和控制通道往返时间。硬件流水线暂无单帧解码计时，显示为「—」。控制通道延时不代表画面端到端延时。
- **连接中 / 错误覆盖层**：连接中可取消；密码错误、设备不在线、设备正忙、超时、对方断开、中继重启等都有中文说明，可「重新连接」或「返回」。
- **声音异常提示**：本机无法播放时弹出「无法播放远程声音：原因」；被控端无法采集时弹出「对方未能共享系统声音：原因」，并在控制中心显示「对方未共享系统声音」（悬停可看原因），不再只有不可见的控制台日志。

### 远程输入

- 点击远程画面后用真实键鼠操作对方；鼠标坐标按实际绘制画面（含黑边适配）归一化映射，滚轮支持纵向和横向。
- 键盘按物理键位（W3C `event.code`）上报并自动合成 Shift / Ctrl / Alt / Cmd 修饰键；`Ctrl/Cmd+C/X/V` 会转发到远程。
- 失焦、点击工具栏、断开、按 Esc 或离开会话时自动释放所有按住的键、修饰键和鼠标按钮，防止按键卡住。
- 「控制中心 → 工具 → 发送文字到远程」支持中文等任意 Unicode 文本，点击「发送」或回车发送，焦点在输入框时不会把正在输入的字转发成远程按键；Esc 或点击菜单外关闭菜单并释放焦点，点击画面恢复远程键鼠控制。
- 剪贴板：开启「双向同步文本剪贴板」（默认开启）后，会话期间在一方复制文本（`Cmd/Ctrl+C` 或右键复制）或复制截图/图片，另一方的本机剪贴板会自动更新，直接在远程会话里按 `Cmd/Ctrl+V` 即可粘贴。
  - 同步**纯文本**（最多 32768 个字符）与**截图/图片**（PNG 经 `YLI1` 二进制帧传输，最长边 ≤ 8192、总像素 ≤ 1677 万、单帧 ≤ 24 MB）；不同步文件、文件夹或剪贴板历史；文本中的空字符会被拒绝，Windows 换行会统一为 `\n`。
  - 复制截图后无需先在本地保存：图片在 700 ms 内同步到另一端；在控制端窗口按 `Cmd/Ctrl+V` 时会先补发当前剪贴板图片再发送 `V` 键（补丁版 `egui-winit` 在剪贴板只有图片、没有文本时不再吞掉粘贴快捷键），被控端写入图片剪贴板成功后才粘贴到远端应用。
  - 跨系统自动转换修饰键：Mac 上按 `Cmd` 发送到 Windows/Linux 时转换为 `Ctrl`，Windows/Linux 上按 `Ctrl` 发送到 Mac 时转换为 `Cmd`（普通快捷键与剪贴板快捷键都生效）；自定义快捷方式（如 Cmd+C）会补发按键抬起，不会卡键。
  - 粘贴顺序保证：控制端粘贴本地剪贴板文本时，先发送剪贴板消息再发送 `V` 键；被控端等待文本写入本机剪贴板成功后才处理紧随其后的 `V` 键，写入失败会重试并在界面提示，同时跳过该次粘贴键，避免把旧内容粘到远端。
  - 同一段文本不会在两个方向来回回环；剪贴板内容不会写入日志。
  - 任一端关闭「双向同步文本剪贴板」时，服务端在会话配对时协商并在两个方向都停止转发剪贴板消息（修改该设置时如果当前正被控会重连使设置生效）；剪贴板只在会话已连接期间同步。
- **系统声音**：被协助方开启「共享本机系统声音给控制端」（默认开启）后，协助方会通过自己的默认输出设备听到对方电脑正在播放的系统声音（非麦克风）；在「控制中心 → 声音」可查看播放状态/静音/恢复，静音后本地丢弃收到的音频包。

### 设置

- 表单分为「常规」「安全与连接密码」「画面与显示」「权限与确认」「声音与剪贴板」「系统与启动」六组：
  - 常规：设备名称、中继服务器（`ws://` 明文时显示黄色提醒）；
  - 安全与连接密码：连接密码（可选，4–64 个字符；已设置时留空会保留原密码，可勾选清除选项恢复临时密码）；
  - 画面与显示：共享显示器（下拉选择 + 刷新列表）、画质 30–95、帧率上限 5–120 fps、画面最大宽度 640–3840 px；
  - 权限与确认：允许对方控制鼠标和键盘（关闭为仅观看）、新连接是否需要人工确认见「连接确认与二次验证」。
  - 声音与剪贴板：共享本机系统声音给控制端、双向同步文本剪贴板；
  - 系统与启动：开机自动启动及当前注册状态（macOS LaunchAgent / Windows 注册表 Run / Linux XDG 自启动项）。
- 画质预设：「1080p · 60 fps」（1920/60/画质 70）、「4K · 120 fps」（3840/120/画质 82）、「省流」（1280/24/画质 55）。
- 底部「填入默认选项」可把画质/帧率/显示器/权限/声音/剪贴板恢复为默认值（保留服务器地址、设备名称和验证码），点击「保存并应用」后生效。
- 设置页不再显示运行日志；需要排查时请查看启动客户端的终端输出（macOS 可从「终端」运行，Windows 发布版无控制台）。
- 保存时校验所有字段；自定义密码少于 4 个或多于 64 个字符、包含控制字符会明确提示错误且不修改已保存配置；中继地址、设备名称或密码变更也会提示；清空自定义密码立即恢复为新的随机临时密码。
- 页面底部有固定的操作栏（设置表单滚动时始终可见）：「保存并应用」写回配置文件；修改服务器地址或名称后本机服务自动重连中继；「重新连接中继」可手动触发；「还原当前配置」恢复表单。
- 页面底部为固定操作栏（表单滚动时始终可见）：左「重新连接中继」「还原当前配置」，右「保存并应用」；保存成功有提示。

### 配置文件

位置由 `directories` 的 `ProjectDirs(io.yuanlian.remote)` 决定：

| 平台 | 路径 |
| --- | --- |
| macOS | `~/Library/Application Support/io.yuanlian.remote/config.json` |
| Windows | `%APPDATA%\yuanlian\remote\config\config.json` |
| Linux | `~/.config/remote/config.json`（遵循 `XDG_CONFIG_HOME`） |

`history.json` 记录设备列表、收藏、备注和按中继地址与设备 ID 区分的证书指纹。升级时会尝试将旧验证码迁移到系统凭据库，随后移除 JSON 中的原文。若凭据库不可用，需要重新输入。旧备份和旧版本生成的损坏文件副本不在迁移范围内。

`config.json` 字段：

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
| `verifier` | `null` | 固定密码的 OPAQUE 注册记录及服务端参数，含敏感信息，请妥善保管。未设置时使用随机临时密码。 |
| `send_audio` | `true` | 被控会话开始时是否向控制端共享本机系统声音 |
| `sync_clipboard` | `true` | 会话期间是否双向同步纯文本与截图/图片剪贴板（同时控制本机作为控制端时是否上报剪贴板变化） |

### 字体与系统权限

- **中文字体**：启动时自动探测系统中文字体——macOS 优先 `PingFang.ttc`（Regular 作正文、Semibold 作标题；依次尝试 `/System/Library/Fonts`、`/Library/Fonts` 与系统字体资源目录），Windows 使用 `msyh.ttc` / `msyhbd.ttc`（微软雅黑 Regular + Bold），Linux 使用 Noto CJK / 文泉驿等；通过 `YUANLIAN_CJK_FONT=/path/to/font.ttf` 可强制指定单一字体文件（此时不启用粗体字重，仅用于缺字兜底）。
- **macOS**：需要为运行客户端的程序开启「系统设置 → 隐私与安全性」中的：
  - **屏幕录制**：本机作为被协助方时采集画面；授权后需重启客户端；
  - **辅助功能**：向本机注入对方的鼠标和键盘操作；未授权时仍能看画面，但本机日志会提示输入注入未就绪；
  - **音频录制 / Audio Capture**（macOS 26 及以上）：用于采集本机正在播放的系统声音。首次开始/接受共享声音的会话时系统会弹出「远联 想录制此电脑的音频」类授权提示，请点击「允许」；如果之前拒绝过，请到「系统设置 → 隐私与安全性 → 音频录制（或屏幕与系统音频录制）」中开启远联并重启客户端。**未授权时 CoreAudio 进程 Tap 仍会运行但只返回静音（全零采样），控制端表现为没有声音**。应用包 Info.plist 已声明 `NSAudioCaptureUsageDescription`。
  - **系统声音**：macOS 14.2 及以上通过 CoreAudio 进程 Tap 采集默认输出设备的系统声音，不需要麦克风权限；低于 14.2 的系统会自动跳过声音共享并在日志中提示，同时在控制端弹出「对方未能共享系统声音：被控端系统版本过低…」（应用仍可正常使用画面与控制）。CoreAudio 采用弱链接，因此旧系统可以启动客户端并正常播放来自其他被控端的声音。
- **Windows**：普通桌面会话一般无需额外授权；控制管理员窗口需客户端也以管理员身份运行。锁屏 / UAC 提权弹窗与 `Ctrl+Alt+Del` 不支持注入。控制端播放声音优先 cpal/WASAPI，WASAPI 无法打开时回退 WinMM `waveOut`；被控端使用 WASAPI loopback 采集默认输出设备，失败每 2 秒自动重试。
- **Linux**：需要在图形会话（建议 X11）运行并具备显示、输入设备权限；原生窗口需要 OpenGL（已启用 X11/Wayland 后端）。Wayland 下采集与输入注入受桌面环境限制。

---

## 服务端部署

两端都需要远联桌面客户端。服务端提供 JSON API、WebSocket 中继和可选的 UDP 地址探测。

### 启用跨网画面直连

1. 双端和中继使用 v0.15.0 或更高版本。两端中继地址都使用同一台可信中继的 `wss://` 域名。已有的 `ws://` 配置仍支持局域网与中继。
2. 使用仓库自带的 `deploy/docker-compose.caddy.yml` 时已配置 UDP 3478。若已有 WSS 反向代理并使用根目录 Compose，执行 `docker compose -f docker-compose.yml -f deploy/docker-compose.p2p.yml up -d --build`。直接运行 Node 时设置 `P2P_PORT=3478`，默认 0 关闭探测。
3. 将同一域名的 UDP 3478 映射到该中继实例的 UDP 3478。HTTP 反向代理只承载 WSS。客户端分别尝试域名解析到的第一个公网 IPv4 和第一个公网 IPv6 地址。要支持 IPv6，UDP 路径也需要保持 IPv6 源地址。多个后端时，WebSocket 与 UDP 必须到达同一实例。
4. `/api/health` 的 `p2pPort` 表示本机实际监听端口。它不保证公网可达。用两个网络连接，在信号面板检查「画面通道」。单次会话只发起一轮跨网协商。

地址探测仅处理已配对会话的短期 STUN 事务，含回包确认扩展。设备不必配置第三方 STUN 服务。服务器对每个地址族分别确认双方的来源地址和端口，探测凭据在 15 秒后或会话结束时清理。双方在对应的 UDP 套接字上完成 ICE 检查，随后进行 QUIC 握手。控制端核对本次会话的临时证书，被控端验证会话令牌后才发送视频。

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
| `WS /ws/control?id=<9位数字>&e2ee=1` | 客户端发起远程协助（controller 角色） |

---

## 安全机制说明

- **设备身份**：首次注册由服务端分配随机 9 位 ID（首位非 0）和 64 位十六进制 `secret`；同 ID 重连校验 `sha256(secret)`。重复 ID 的旧连接被替换（关闭码 `4001`，客户端固定 60 秒退避）。
- **连接验证**。每次注册密码使用随机生成的 OPAQUE 参数，密钥拉伸使用 PBKDF2-HMAC-SHA512（220000 次）。认证上下文绑定目标 ID、请求 ID、控制端信息及双方证书。通过后使用双向 TLS 1.3（X25519，AES-256-GCM 或 ChaCha20-Poly1305）。授权证明绑定本次 OPAQUE 与 TLS 会话。
- **本机存储**。设备证书私钥与控制端记住的密码使用 Windows 凭据管理器或 Mac 本地自动解锁的加密凭据库。固定密码只保留验证记录。Linux 暂无生产用凭据库适配。
- **会话隔离**：同一设备同一时刻只允许一个控制者（忙碌返回 `4005`）；任一方断开另一方都会收到通知并结束会话。
- **剪贴板**。客户端执行开关和大小限制，文本最多 32768 字符，图片最长边不超过 8192，单帧不超过 24 MB。
- **客户端 Origin 校验**：`/ws/control` 没有 `Origin` 的原生客户端请求允许通过；带浏览器 Origin 的请求必须同源或在 `ALLOWED_ORIGINS` 中，防止恶意网页借用浏览器发起跨站连接。
- **输入白名单**。被控端接收解密后的鼠标移动、按键、滚轮和文本输入，单次文本限制为 4096 个字符。
- **流量控制**。加密前优先发送控制和声音。中继不能单独丢弃视频密文。目标套接字积压超过 40 MiB 时中止转发并断开连接。
- **日志**。请勿把密码写入日志，也不建议通过命令行传递密码，以免保留在命令历史中。

---

## 测试

安装 Node 后，运行 `cargo test --locked --manifest-path client/Cargo.toml p2p::tests -- --include-ignored`，在回环网络测试双栈、模拟端口映射、阻断和会话令牌。Windows 和 Mac 还会检查 H.264 解码和断线后的路由释放。

```bash
# 服务端测试覆盖协议版本、握手顺序、明文拒绝、加密记录转发和跨网信令。
# 安装中继依赖后，可从仓库根目录运行本地端到端联调
cargo test --locked --manifest-path client/Cargo.toml encrypted_relay_end_to_end -- --ignored
cd server && npm test

# 统一客户端单元测试（53 项通过 + 4 项需真实设备的 ignored：URL/ID/帧头、按键映射、
# 输入跟踪/滚轮/坐标、几何适配、自定义密码/4K/120 校验、YLA1 音频帧编解码与重采样/播放插值、
# 剪贴板文本校验与消息、YLI1 图片帧编码/解码/去回环摘要与限制、
# 跨系统 Cmd/Ctrl 剪贴板快捷键、粘贴前等待写入与失败传播、
# history.json 设备/收藏/记住密码与旧连接记录清理/损坏恢复/上限、分享信息识别、
# LaunchAgent plist 与 Linux desktop 渲染/路径识别、本机服务配置/密码/被协助开关/帧协议/输入注入表、
# 控制端假中继握手/hello 上报/connected 保存设备并记住密码/audio_status 状态处理/认证/帧解码/错误关闭码/断开、
# 自定义控制中心菜单行/子菜单选项点击识别）
cd client && cargo test

# 需要真实音频设备或桌面剪贴板的可选测试（已在本机实测通过；勿并发运行，避免互相占用系统剪贴板）
cd client
cargo test audio::tests::real_loopback_capture_hears_played_tone -- --ignored --exact --nocapture   # 播放 440 Hz 音并回环采集
cargo test clipboard::tests::real_clipboard_worker_applies_remote_and_reports_local -- --ignored --exact --nocapture
cargo test control::tests::real_clipboard_roundtrip_with_relay -- --ignored --exact --nocapture  # 控制端假中继真实文本剪贴板同步与去回环
cargo test control::tests::real_clipboard_image_roundtrip_with_relay -- --ignored --exact --nocapture  # 截图/图片 YLI1 经假中继同步与去回环
```

客户端与测试相关说明：

- 网络层测试使用真实 TCP + 本地假 WebSocket 服务端，验证 `requesting -> auth -> connected -> ping/pong -> YLF1 帧解码 -> 输入转发 -> 断开回 Idle`、密码错误、错误码、关闭码。
- 设置 YUANLIAN_CONFIG_DIR 可用独立目录保存此客户端的配置和设备列表。
- 客户端内置调试截图：`YUANLIAN_SCREENSHOT=/tmp/shot.png YUANLIAN_SCREENSHOT_DELAY_MS=3000 YUANLIAN_SCREENSHOT_EXIT=1 ./client/target/release/yuanlian`；`YUANLIAN_SCREENSHOT_TAB` 可选 `remote`（默认）/ `devices` / `favorites` / `settings`，保存 PNG 后退出（首页窗口固定 1080 × 690）。连接后的调试截图可用 `YUANLIAN_SCREENSHOT_OPEN=control|stats|control:tools|control:window|control:sound|control:display|control:quality|control:peripherals|control:more` 自动展开控制中心/子菜单/网络详情，用 `YUANLIAN_SCREENSHOT_SIZE=1280x800` 指定会话窗口大小，用 `YUANLIAN_SCREENSHOT_CONTROL=next_monitor|quality:balanced` 在连接后自动发送一次控制中心请求。需要截“等待确认”可先把 `require_approval` 设为 `true`；可用临时 `HOME` 隔离真实配置并准备 `history.json` 检查「我的设备」与记住验证码。
- **本机权限限制**：自动化环境若未授予 macOS 辅助功能权限，无法注入真实系统键鼠事件；输入注入函数、按键/滚轮/文本协议与端到端连接（真实画面传输）由测试和手工/截图验证分别覆盖。

---

## 构建与发布

### 一键构建全部安装包（macOS 本机）

```bash
# 依赖：Xcode 命令行工具、Rust 目标 aarch64-apple-darwin / x86_64-apple-darwin /
# x86_64-pc-windows-gnu + mingw-w64（brew install mingw-w64）、
# Windows 安装向导需要 NSIS（brew install makensis）
rustup target add aarch64-apple-darwin x86_64-apple-darwin x86_64-pc-windows-gnu
bash scripts/build-dist.sh
```

脚本先生成应用图标（`scripts/make-icons.sh`，输出 `client/assets/AppIcon.icns`、`AppIcon.ico`、`icon-1024.png`），再构建三个目标并产出：

| 产物 | 说明 |
| --- | --- |
| `dist/YuanLian-Setup-0.18.2-x64.exe` | Windows x64 中文安装向导（NSIS，每用户安装，无需管理员权限） |
| `dist/yuanlian-windows-x64.zip` | Windows 免安装压缩包（远联.exe、可选助手安装包和使用说明） |
| `dist/YuanLian-0.18.2-macos-universal.dmg` | macOS 拖拽安装磁盘映像（`远联.app` + `Applications` 快捷方式） |
| `dist/YuanLian-0.18.2-macos-universal.pkg` | macOS 安装器包（安装到 `/Applications`） |
| `dist/yuanlian-macos-universal.zip` | macOS 通用 app 压缩包 |
| `dist/远联.app` | 通用二进制（arm64 + x86_64）应用包，含 `AppIcon.icns` |
| `dist/README.txt` | 使用说明（同 `packaging/README.txt`） |

也可分步执行：

```bash
# macOS（Universal：Intel + Apple Silicon）
cd client
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
cd ..
mkdir -p dist
lipo -create client/target/aarch64-apple-darwin/release/yuanlian \
  client/target/x86_64-apple-darwin/release/yuanlian -output dist/yuanlian-universal
bash scripts/make-macos-app.sh dist/yuanlian-universal dist/远联.app        # 含 ad-hoc 签名与图标
bash scripts/make-macos-dmg.sh dist/远联.app                                 # DMG（拖拽安装）
bash scripts/make-macos-pkg.sh dist/远联.app                                 # PKG（安装器）
ditto -c -k --norsrc --keepParent dist/远联.app dist/yuanlian-macos-universal.zip
```

`远联.app` 显示名「远联」，ad-hoc 签名，不含 Apple Developer ID 公证与 stapling，首次打开可能需要在「系统设置 → 隐私与安全性」中放行。

```bash
# Windows：交叉编译 + NSIS 安装包（在 macOS 上）
cd client && cargo build --release --target x86_64-pc-windows-gnu
cd ..
mkdir -p dist/yuanlian-windows-x64
cp client/target/x86_64-pc-windows-gnu/release/yuanlian.exe dist/yuanlian-windows-x64/远联.exe
cp packaging/README.txt dist/yuanlian-windows-x64/README.txt
(cd dist && rm -f yuanlian-windows-x64.zip && zip -qr yuanlian-windows-x64.zip yuanlian-windows-x64)
makensis -V2 -DVERSION=0.18.2 \
  -DSOURCE_EXE="$PWD/dist/yuanlian-windows-x64/远联.exe" \
  -DICON_PATH="$PWD/client/assets/AppIcon.ico" \
  -DREADME_PATH="$PWD/packaging/README.txt" \
  -DOUT_FILE="$PWD/dist/YuanLian-Setup-0.18.2-x64.exe" \
  scripts/windows-installer.nsi
```

`scripts/windows-installer.nsi` 安装向导：Unicode 中文界面，`RequestExecutionLevel user`（每用户安装，不弹 UAC），默认安装目录 `$LOCALAPPDATA\Programs\YuanLian`，组件含主程序（必需）、桌面快捷方式（可选）、随 Windows 自动启动（首次默认关闭，升级沿用原选择，写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\YuanLian`；升级时取消勾选会删除旧启动项）；写入 `HKCU\...\Uninstall\YuanLian` 卸载项、开始菜单文件夹与卸载快捷方式；卸载前请从托盘退出远联。卸载会删除程序/快捷方式/启动项，但保留 `%APPDATA%\yuanlian\remote\config` 下的设置、设备列表与已记住的验证码（`history.json`）。exe 本身由 `build.rs` 通过 `winresource` 嵌入图标、产品名与版本信息，Windows 发布构建为 GUI 子系统（无控制台窗口）。

在 Windows 上本机构建可用 `cargo build --release`，若已安装 NSIS（`winget install NSIS.NSIS` 或 `choco install nsis`）也可直接 `makensis` 运行同一脚本；CI 的 Windows 作业在 `windows-latest` 上生成安装包。

### CI 自动构建与 Release

`.github/workflows/build.yml` 在 push / PR / 手动触发时执行：

- `test`：Node 服务端 `npm test`、客户端 `cargo test`、Docker 构建 `./server`；
- `macos`：交叉构建 arm64 + x86_64 后 `lipo` 成通用二进制，生成 `远联.app`、zip、DMG 与 PKG 并上传；
- `windows`：构建 `yuanlian.exe`（含图标资源）并生成 zip 与 NSIS 安装包，上传产物；
- 推送 `v*` 标签时自动创建 GitHub Release 并挂上 Windows 安装包/zip 与 macOS DMG/PKG/zip。

```bash
git tag v0.18.2 && git push origin v0.18.2
```

下载后的安装包内均附带 `README.txt`（服务端 Docker 部署、安装步骤、设备列表、记住验证码说明、权限与安全提示）。

---

## 已知限制

- 当双方和中继都支持跨网 P2P 时，先给局域网直连 1.2 秒的优先时间，随后最多用 9 秒在后台尝试跨网直连。UDP 被阻止、端口映射不稳定或连接中断时使用中继。
- **单显示器、单控制者**：一次会话同一时刻只显示一块显示器，不支持多屏拼接；被控端连接多块显示器时可用控制中心的「切换下一个屏幕」或 `Ctrl+Alt+→`（macOS 也支持 `Cmd+Option+→`）逐块切换（分辨率与输入坐标同步更新），只有一块时提示无法切换；外设重定向暂未支持；同一设备同一时刻只允许一个远程协助会话。
- **系统声音限制**：仅共享被控端**默认输出设备**的系统声音（非麦克风、不是被控端麦克风输入）；48 kHz 立体声 16-bit PCM、约 20 ms 一包，端到端延迟通常约 100–300 ms，适合影音/演示，不保证唇音同步。macOS 需要 14.2+（CoreAudio 进程 Tap）；Windows 被控端使用 WASAPI loopback，macOS/Linux/Windows 被控端采集失败时每 2 秒自动重试，并把原因通过 `audio_status` 通知控制端（画面继续共享）。**Windows 控制端优先 WinMM `waveOut`（48 kHz 立体声 16-bit PCM，与 v0.6.0 一致），无法打开时回退 cpal/WASAPI；macOS/Linux 控制端使用 cpal**。**v0.9.3 定位到 Windows 连接本机（macOS 被控端）无声的真正原因在 macOS 被控端**：应用包 Info.plist 缺少 `NSAudioCaptureUsageDescription`，通过 LaunchServices / LaunchAgent（`open -g`）启动的 App 在 macOS 26 上没有「音频录制 / Audio Capture」权限，CoreAudio 进程 Tap 虽运行但只返回全零采样（终端直接运行调试二进制会继承终端的权限，所以测试当时听得到声音；Windows 侧的 WinMM/WASAPI 播放路径本身没有坏）。v0.9.3 在 Info.plist 声明该用途并恢复 v0.6.0 的 Windows WinMM 优先播放路径；首次共享声音时请在 Mac 上允许系统授权弹窗。若仍无声音，请先确认 Mac 已授权「音频录制」、被控端有默认输出设备且正在播放、未被静音，控制端默认输出设备与音量正常，并查看界面弹出的声音异常提示与终端日志；受 DRM 保护的音视频可能采集到静音。同一台电脑同时运行被控端和控制端测试会形成回环回声，请在两台电脑间验证。Linux 音频依赖 cpal 后端，未做实测。
- **剪贴板限制**：支持纯文本（最多 32768 个字符）与截图/图片（PNG 经 `YLI1` 二进制帧，最长边 ≤ 8192、总像素 ≤ 1677 万、单帧 ≤ 24 MB）；不支持文件/文件夹、富文本格式（Word、网页富格式粘贴为纯文本）或剪贴板历史；图片最多约 700 ms 检测一次，因此复制截图后立刻粘贴时依赖粘贴前补发；会话建立前已复制的内容不会自动补发（会话开始后复制一次才会同步）。
- **开机自动启动限制**：macOS 通过当前用户的 GUI LaunchAgent、Windows 通过 `HKCU\...\Run`、Linux 通过 XDG autostart 在**用户登录后**自动启动远联（不是未登录前的系统级服务，也非 LaunchDaemon/Windows 服务）；未登录、锁屏或服务尚未启动时无法连接。移动程序后重新运行会自动刷新启动项路径（Windows 的 Run 值在每次启动时刷新）。
- **本地设备记录**。不提供账号云同步。更换电脑后需要重新验证。
- **尚未包含的 OpenRemote 功能**：本项目保留「免注册、一个自托管中继」的轻量架构；OpenRemote 的多显示器拼接/单应用窗口、远程麦克风、隐私黑屏/解锁、账号云同步等能力目前**尚未实现**，是后续继续参考 OpenRemote 完善的方向；自定义固定验证码已支持。
- **快捷键限制**：控制端直接采集窗口内键盘，比浏览器少一层拦截；但操作系统/桌面保留的快捷键仍可能被本机先处理（`Ctrl+Alt+Del`、`Cmd+Tab`、`Cmd+Space`、`Win+L` 等）。`Ctrl+Alt+F`（macOS 也支持 `Cmd+Option+F`）为本地全屏切换，`Ctrl+Alt+→`（macOS 也支持 `Cmd+Option+→`）为切换被控端下一块显示屏，均不会转发给被控端；控制中心/网络详情打开时暂停转发键鼠与文字。中文等字符请用「控制中心 → 工具 → 发送文字到远程」。
- **系统权限与界面差异**：macOS 未授权屏幕录制/辅助功能时无法采屏或注入；Windows 锁屏/UAC 弹窗不支持；Linux 建议 X11 + OpenGL。本机自动化环境因 macOS 未授权辅助功能，未对真实键鼠注入做端到端实测（协议与映射由单元测试覆盖，画面传输与连接流程已实测）。
- **硬件加速**：新版原生路径不依赖外部 FFmpeg。旧版 H.264 直连兼容模式需要双方有可用的 FFmpeg。Windows 被控端使用 NVIDIA NVENC，控制端使用 D3D11VA。macOS 两端使用 VideoToolbox。把可信的 `ffmpeg.exe`（macOS 为 `ffmpeg`）放在客户端可执行文件同目录，或通过 `YUANLIAN_FFMPEG` 指定绝对路径。macOS 也会检查 `/opt/homebrew/bin/ffmpeg` 和 `/usr/local/bin/ffmpeg`。设为 `off` 可停用硬件路径。缺少加速组件时使用直连 JPEG，H.264 中断时尝试直连 JPEG，直连失败后自动恢复中继。画质或显示器尺寸变更会重新协商，单次会话最多发出 8 次邀请。4K / 120 fps 为设置上限。
- **分发**：Windows 已提供 NSIS 安装向导、macOS 已提供 DMG 拖拽安装与 PKG 安装器，但均为未做代码签名/公证的本地与 CI 构建：macOS 首次打开可能需在系统设置中允许，Windows SmartScreen 可能提示未知发布者；Windows 支持托盘，Mac 支持菜单栏图标，两端可检查私有更新。Linux 目前仅提供源码构建，未提供 deb/rpm/AppImage 安装包。
- **桌面界面** 采用浅灰侧栏、白色内容区和常用设备卡片。Windows 使用右侧窗口按钮，远程会话在独立窗口中打开。
- **Windows 真机验证**：Windows 安装包由 macOS 交叉编译与 CI 生成，本机无法启动 Windows 真机验证安装向导与声音采集/播放；Windows 音频的 WinMM 优先 / WASAPI 回退、采集重试与 `audio_status` 提示已通过交叉编译检查，macOS 端到端声音链路已实测，Windows 真机结果请以实际运行为准。
- **中文字体**：依赖系统字体；缺失时设置 `YUANLIAN_CJK_FONT`。
- **设备 ID 持久性**：`agents.json` 丢失后原客户端重新注册会获得新 ID；请备份服务端数据卷或本机配置中的 `id`/`secret`。
- **中继信令**。会话端到端加密不能隐藏路由元数据或防止中继主动中断会话。公网请使用 WSS。

---

## 协议速查

注册和配对使用外层 JSON 信令。下列画面、声音、剪贴板、文件及控制消息描述的是解密后的载荷。中继路径在 TLS 内使用一字节类型和四字节大端长度，每个 WebSocket 二进制消息承载一组完整的 TLS 记录。

**屏幕帧（本机服务 → 中继 → 协助方，二进制）**

```text
[4B "YLV2"][u16 BE width][u16 BE height][u32 BE backend][u32 BE frameSeq][u32 BE captureUs][u32 BE encodeUs][H.264 Annex B access unit]
[4B "YLF1"][u32 BE width][u32 BE height][u32 BE frameSeq][JPEG bytes...]
```

**系统声音帧（本机服务 → 中继 → 协助方，二进制）**

```text
[4B "YLA1"][u32 BE seq][u32 BE sample_rate=48000][u16 BE channels=2][u16 reserved=0][interleaved stereo i16 LE PCM...]
```

每包声音为 20 ms，共 960 个立体声采样帧，含头部共 3856 字节。

输入坐标均为 0..1 归一化值，按当前画面等比映射；滚轮 `dy` 以 120 为一个常规步进单位。

**主要 JSON 消息**

| 方向 | 消息 | 说明 |
| --- | --- | --- |
| 客户端本机服务 → 中继 | `{type:"register", e2ee:1, id?, secret?, name, platform, version}` | 注册/复用本机设备 ID |
| 中继 → 本机服务 | `{type:"registered", e2ee:1, id, secret}` | 返回设备 ID 与凭据 |
| 中继 → 协助方 | `{type:"requesting", requestId, e2ee:1}` | 仅新版握手 |
| 中继 → 本机服务 | `{type:"incoming", requestId}` | 请求双向验证 |
| 双向经中继转发 | `{type:"auth", requestId, data, step}` | 五步 OPAQUE 和双向 TLS 握手，中继标记步骤，不传密码 |
| 对方 → 中继 → 协助方 | `{type:"auth_result", requestId, ok, proof?, reason?}` | 校验结果（人工确认时批准后才 `ok:true`） |
| 中继 → 协助方 | `{type:"connected", proof, requestId, host:{id, name, platform}}` | 配对成功（含被控端设备 ID，用于更新设备列表并记住验证码） |
| 中继 → 本机服务 | `{type:"peer_connected", requestId}` | 协助方接入，开始采屏 |
| 协助方 → 对方 | `{type:"input", kind, ...}`、`{type:"ping", t}` | 输入事件 / 心跳测速 |
| 对方 → 协助方 | `{type:"pong", t}` | 测速响应 |
| 对方 → 协助方 | `{type:"audio_status", available, reason?}` | 被控端系统声音采集是否可用及中文原因（经音频优先队列发送，不随画面背压丢弃） |
| 协助方 → 中继 → 对方 | `{type:"control", action:"next_monitor"}` / `{type:"control", action:"quality", preset:"auto"\|"original"\|"balanced"\|"smooth"}` | 控制中心请求：切换被控端下一块显示屏 / 临时调整本次会话画质档位（仅已配对会话；白名单外的动作与 preset 由被控端处理） |
| 对方 → 中继 → 协助方 | `{type:"control_status", action, ok, message, displayIndex?, preset?}` | 被控端对控制中心请求的执行结果（用于提示条、更新「显示器 N」标签与画质勾选） |
| 双向 | `{type:"clipboard", text}` | 会话期间纯文本剪贴板同步（仅已配对会话，最多 32768 字符） |
| 对方向中继 | `{type:"kick"}` → 协助方收 `{type:"error", code:"disconnected_by_host"}` | 本机主动断开当前会话 |

**剪贴板图片帧（二进制，已配对会话且双方都允许剪贴板同步时双向转发）**

```text
[4B "YLI1"][u32 BE width][u32 BE height][PNG bytes...]
```

- 文本仍用 `{type:"clipboard", text}`（最多 32768 字符）；图片用 `YLI1`，单帧 ≤ 24 MB（受 WebSocket 32 MB 上限保护），客户端执行剪贴板开关。
- 控制端按 `Cmd/Ctrl+V` 时若本机剪贴板只有图片，会先发送 `YLI1` 再发送 `{type:"input", kind:"key", code:"KeyV", action:"down"}`；被控端等待图片写入本机剪贴板后才注入 `V` 键。

**关闭码**

| 码 | 含义 |
| --- | --- |
| `4000` | `invalid_id` 设备 ID 格式错误或不存在 |
| `4001` | `replaced` 同一设备 ID 在别处登录，旧连接被替换 |
| `4003` | `auth_failed` 验证失败或被拒绝 |
| `4009` | `upgrade_required` 需要升级 |
| `4004` | `host_offline` 对方客户端不在线 |
| `4005` | `host_busy` 对方正在被其他人控制 |
| `4006` | `host_reconnected` 对方重新连接导致会话中断 |
| `4008` | `disconnected_by_host` 对方主动断开 |
| `4010` | `auth_timeout` 等待认证/确认超时（90 秒） |
