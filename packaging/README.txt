远联 桌面客户端使用说明（v0.18.4）
==========================================

远联只需要一个统一的客户端：两台电脑安装同一个程序。
本机既能被对方远程协助，也能在「开始协助」输入对方设备 ID 和验证码去控制对方。
无需注册或登录，只需一台部署了 server 的中继服务器。

双栏文件管理器与原生终端（仅限双方均支持扩展的构建）

先连接并核对双方的完整设备指纹。结束协助后，在被控端单独授权，再重新连接。
• 设置 → 文件直通。按设备选择目录和读写权限。控制中心 → 工具 → 文件传输，进入右栏授权目录后可双向拖放。断线后重新选择相同文件和目录，校验匹配时可续传。
• 默认优先直连。没有直连时可以等待、取消，或在被控端允许后主动选择「限速中继」。文件内容仍端到端加密，每方向按原始数据限速 512 KiB/s。
• 设置 → 远程终端。默认关闭。只授权给可信设备，终端以你的登录身份运行，能访问共享目录以外的文件。会话内选择「远程终端」即可新建标签。断线后在一小时内重新连接并选「恢复会话」。关闭标签、撤权或退出被控端远联会结束对应进程。
• Windows 需支持 ConPTY。Server 2016 可继续用 SSH。Mac 使用当前 GUI 用户。Linux 请登录图形桌面并解锁 Secret Service，原生终端需当前普通用户的本地活动会话。

v0.18.2 无人值守与文件直通（旧通道说明）

使用文件直通请将两端都升级到 v0.18.2。首次迁移请在能操作 Mac 时进行。

1. Mac 新安装和日常启动均自动打开，不读取钥匙串。已经设置远联主密码的用户只需输入一次旧主密码，原证书、已保存验证码和动态码随之迁移。仅有旧钥匙串的用户会生成新证书，需重新输入保存过的验证码。如动态码仍在旧钥匙串，请先在旧版验证并关闭，升级后重新绑定。
2. 请保护好 Mac 登录账户。凭据保存在配置目录的 vault.bin，随机密钥存放在 ~/Library/Application Support/io.yuanlian.remote.keys 下。能以此用户身份运行的程序也可能读取密钥。请将两者分别安全备份，不要发送给他人。提示证书变化时，在对方「设置 → 设备身份」核对完整指纹，确认一致后才能在连接窗口更新证书并重连。更新会清除该设备原有的文件夹授权。
3. 固定密码验证通过后，默认已信任设备直接连接，新设备首次需要确认。若要让新设备也免确认，在被控端「设置 → 连接确认与二次验证」选择「无人值守 · 验证通过直接连接（含新设备）」并保存，也可在 Mac 迁移时勾选。此模式仍验证密码、证书与已启用的动态码，不会自动打开麦克风和隐私遮罩。选择「每次都在本机确认」时每次仍需允许。
4. 首次连接完成后，在被控端断开协助，进入「设置 → 文件直通」，选中已核对的设备并授权具体文件夹。再次连接后，在「控制中心 → 工具 → 文件传输」打开独立窗口。打开右侧授权目录，左右拖放文件或文件夹即可直接传输。仅限授权设备和目录，移除设备信任将撤销其目录授权。
5. 文件只走 P2P，关闭窗口后同一会话内继续传输。中断后重新拖入同一文件到原目录即可复用已校验分块。每批最多 4096 项、合计 1 TiB，不覆盖原文件，不传输点号开头的项目、链接或重解析点。
6. 点击远程窗口的绿色按钮或按 Ctrl+Alt+F 进入全屏。全屏隐藏本地顶栏，画面拉伸铺满并保留四角。两端比例不同时画面会略有变形。拖动右上角的方块可移动控制中心，点击展开，移开鼠标后贴顶半隐藏。悬停唤出后可点击「退出全屏幕」，也可再按一次快捷键。

v0.18.1 全通道直连、文件续传与隐私遮罩（上一版）

两端至少需要 v0.18.1。点击会话顶部的信号图标，确认「控制通道」显示 P2P 直连（QUIC），「文件通道」显示已就绪。中继仍负责认证和信令。直连建立前或中途断开时，画面、系统声音、键鼠和剪贴板可以通过加密中继继续工作。文件、远程麦克风和多屏预览仅走直连。

- 跨网连接需要 WSS 和开启 P2P_PORT 的中继。仅支持 JPEG 的设备需要v0.18.1 中继才能跨网直连。可在设置中指定首选 UDP 端口，端口被占用时自动选择。路由器映射默认关闭，仅在受信任网络按需开启。
- 文件传输支持多选、拖入文件夹和两栏间拖拽。点击「共享所选」后，对方只能浏览本次分享的清单。接收前可查看清单。每批最多 4096 项、合计 1 TiB，跳过点号开头的子项，不支持符号链接及重解析点。接收目录默认为「下载 / 远联接收」。完成后核对 SHA-256，不覆盖同名文件。
- 关闭文件窗口后，同一次远程会话内继续传输。暂停后由发送方点「继续发送」，接收方重新确认。会话断开后，重新连接同一设备并选择原文件或目录，已保存的分块经校验后可复用。请保留接收目录内的 .part 文件。
- 在「SSH 工具」使用系统 SSH。远端已安装 tmux 时，点击「创建或恢复终端」，断线后再用同一账号、主机和会话名进入。TCP 和 SOCKS5 转发只监听本机 127.0.0.1，需先核对主机指纹并配置密钥或 SSH 代理。
- 多屏概览和独立预览窗口最多展示 8 屏，只有当前选中的桌面接受键鼠操作。麦克风须由被控方在连接确认时单独勾选，仅对本次直连有效。
- 可在连接设置中选择确认方式。动态码和断连锁屏需要单独开启。

本次隐私遮罩与系统确认

被控方可在本机确认连接时勾选「本次遮住本机屏幕」。Windows 10 2004 及更新版本的本地桌面按 Ctrl+Alt+F10，Mac 点击「结束协助并恢复显示」。退出后遮罩自动撤下。无人值守连接不自动开启。请先用普通画面验证显示效果，其他置顶窗口、显卡驱动或兼容采集可能影响遮挡效果。
Windows 锁屏或切入 UAC 安全桌面时，画面和键鼠暂停。请在本机处理系统提示，回到普通桌面后自动恢复。文件和音频不会因此自动停止。

历史版本功能说明

v0.18.0 多中继与兼容模式
只用一台中继可保留原服务器和设备 ID。多节点模式需要两端和服务器都升级到 v0.18.0，服务器端需按项目 README 设置集群密钥。
两端在「设置 → 中继与线路」添加相同的备用节点，最多 4 台，可测速、自动选路或固定节点。更换主中继地址会重新分配设备 ID。
切换会短暂重连。人工确认需再次允许，中断的文件请重新发送。公网请使用 wss://。

v0.17.0 低延迟视频传输
两端都升级到 v0.17.0 后，原生视频会自动尝试数据报传输。可沿用 v0.16.0 中继，无需增加中继端口。任一端仍为 v0.16.0 时继续使用原有可靠传输。

- 局域网在已有 TLS 直连内协商端口和密钥，双向探测通过后用 AES-256-GCM 保护的 Raw UDP 发送小的帧间画面。跨网使用 ICE 建立的 QUIC 连接发送 QUIC DATAGRAM。键鼠、声音和文件仍走原有加密通道。
- 关键帧和超过 35 KiB 的画面走可靠通道。多片画面带一片冗余数据，可恢复丢失的一片。无法及时补齐时请求重发并切回可靠传输。窗口最小化时允许暂停发送。
- 点击会话信号图标查看画面通道、数据报帧数和修复数。解码和显示帧率现在按同一时间段统计，前者是交给界面的画面数，后者是界面采用的画面数。编码目标是上限，静止画面不必持续刷新。
- 如需对比原有传输，请在任一端设置 YUANLIAN_DISABLE_DATAGRAMS=1 后完全退出远联并重启。

v0.16.0 视频和启动兼容性
两端升级到 v0.16.0 后，程序根据控制端的硬解能力和被控端可用的硬件编码器，依次尝试 AV1、HEVC、H.264。点击会话窗口的信号图标可查看实际编码和解码器。中继至少需要 v0.15.0，使用 v0.15.0 客户端时沿用旧视频格式。

- Windows 优先尝试 NVIDIA NVENC 和 NVDEC，其他设备尝试兼容的 Media Foundation 硬件组件。Mac 使用 VideoToolbox。能播放 AV1 的设备不一定能编码 AV1。
- 新编码仅使用 8 位 4:2:0。硬解失败时，控制端会请求在原连接内改发 H.264。排查兼容问题时，可设置 YUANLIAN_VIDEO_CODEC=h264 后重启，也可用 hevc 或 av1 限制优先尝试的格式。
- Windows Server 2016（14393）及同代 RDP 会话默认使用 GDI 纯 CPU 绘制界面，绕开 DX12 适配器初始化。较新服务器和 RDP 会话默认走 DirectX 12，普通桌面默认使用 OpenGL。可指定环境变量 YUANLIAN_RENDERER=gdi 手动启用兼容模式。启动日志位于 %APPDATA%\yuanlian\remote\config\startup.log。

从 v0.14 或更早版本升级
- 先更新中继，再更新两端。三方均需 v0.15.0 或更高版本，不支持旧版明文连接。
- 画面、声音、键鼠、剪贴板和文件使用端到端加密。信令仍包含设备信息，公网请用 WSS。
- 设备证书变化时先与对方核对新指纹，再到「设置 → 设备身份」移除旧记录。
- 旧配置会自动迁移。请在升级前确认记得固定密码，升级后不能显示或复制原文。

视频优化
- v0.14.1 Windows x64 客户端内置 VC++ 运行库，修复缺少 VCRUNTIME140_1.dll 时无法启动的问题。Media Foundation 改为按需加载，缺少该组件时仍可尝试软件解码。
- v0.14.0 在两端和中继更新且使用 WSS 时支持跨网 H.264 画面直连。局域网优先，跨网使用 ICE 和 QUIC。键鼠、声音和文件仍由中继转发。直连会让双方获知对方的公网地址，可设置 YUANLIAN_DISABLE_P2P=1 并重启客户端关闭此功能。Mac Dock 图标在启动后保持正确大小。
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

桌面新功能
- 局域网配对。两台电脑都打开「局域网配对」。允许协助且中继在线时，每 3 秒在本地网络广播设备 ID、名称和系统（IPv4 UDP 39741），不广播验证码。选择「配对」后核对设备 ID、输入验证码，仍通过原有中继验证。找不到时可直接输入 ID。请只在可信网络中打开该页。
- 文件与终端的最新操作方式见文首。
- Mac 键盘映射。控制端打开「设置 → Mac 键盘映射」修改 Control、Command、Option、Shift，点击「保存并应用」。任意一端为 Mac 时生效，可恢复自动映射。

一、准备服务端
  在你自己的服务器上使用 Docker 部署 server：
    docker compose up -d --build
  默认宿主机映射 18080 到容器 8080（本机 nginx 占用了 8080）；访问 http://127.0.0.1:18080/ 。
  公网使用请在 Caddy/Nginx 后启用 HTTPS/WSS。
  跨网直连还需在 WSS 域名对应的机器开放 UDP 3478。已有 WSS 代理时使用 docker compose -f docker-compose.yml -f deploy/docker-compose.p2p.yml up -d --build。直接运行 Node 时设置 P2P_PORT=3478。
  然后确认 http://你的服务器:18080/api/health 返回 ok:true 且 version 为 0.18.4。

二、安装客户端
  Windows（x64）：
    双击 YuanLian-Setup-0.18.4-x64.exe 运行安装向导。默认安装到当前用户的
    %LOCALAPPDATA%\Programs\YuanLian，不需要管理员权限；可选择创建桌面快捷方式、
    随 Windows 自动启动；安装完成后可从开始菜单「远联」或桌面快捷方式启动。
    在「设置 → 应用 → 已安装的应用」中可卸载（卸载不会删除设置、设备列表与记住的验证码）。
    喜欢免安装可下载 yuanlian-windows-x64.zip 解压后直接运行 远联.exe。
    登录自启默认关闭，开启后启动到托盘。关闭主窗口时自动收起到托盘，远联保持运行。
    点击托盘图标恢复主窗口，右键可打开设置或彻底退出。
    可选的「远联系统助手安装.exe」需要管理员确认。仅通知客户端网络恢复与睡眠唤醒，
    帮助已允许远程协助的客户端重新连接中继。它不代替客户端，不会自动批准远程请求。
    如不再需要，在 Windows 的「已安装的应用」中单独卸载「远联系统助手」。

  macOS（Intel + Apple Silicon 通用）：
    关闭主窗口后远联仍会运行。点击菜单栏的远联图标可以打开窗口、查看设置或选择「退出远联」。
    打开 YuanLian-0.18.4-macos-universal.dmg，把「远联」拖到 Applications 文件夹；
    或双击 YuanLian-0.18.4-macos-universal.pkg 按安装器向导安装到「应用程序」。
    首次打开若提示无法验证开发者，请右键点击 App 选择「打开」，或在
    「系统设置 → 隐私与安全性」中点击「仍要打开」。
    yuanlian-macos-universal.zip 是直接解压得到 远联.app 的压缩包。

  私有版更新（Windows / macOS）
    在设置中点击「检查更新」。需要本机安装 GitHub CLI 并用有仓库权限的账号执行 gh auth login。
    选择下载后，远联会核对安装包大小和 SHA-256。结束会话后点「退出并安装更新」，
    再按系统安装向导操作。免安装版使用此功能会打开安装向导。

三、首次运行与连接
  首次启动会自动连接中继并注册 9 位设备 ID；默认服务器是 ws://127.0.0.1:18080。
  把中继地址改成你的服务器可以在「设置」里修改并保存，或用命令行：
    yuanlian --server wss://remote.example.com
  界面布局与视觉规范参考 OpenRemote 桌面版（仅参考设计，不包含其代码/素材）：
  · 客户端已去掉系统标题栏，左上角为红黄绿三点窗口按钮；macOS 保留系统原生圆角与阴影
    （首页与会话窗口四角均为适中圆角），Windows/Linux 为无边框窗口。未连接时窗口固定为
    1080 × 690（绿色按钮置灰），连接远程桌面后窗口可拖拽四边/四角自由缩放或最大化
    （最小 720 × 480），断开后恢复固定首页窗口；顶栏空白处可拖动窗口，会话顶栏双击切换最大化。
  · 配色：页面背景 #F2F4F7、冷灰侧栏 #E8EAEE、纯白内容区/卡片 #FFFFFF、发丝边框 #E2E5EA、
    输入框底色 #F6F7F9、主色 #3378F6、黑色状态胶囊；苹方 PingFang SC Regular/Semibold
    （Windows 为微软雅黑 Regular/Bold）与手绘矢量图标；卡片 14px 圆角、胶囊按钮、38px 输入框。
  · 248px 左侧栏：分组「我的设备」直接列出已保存设备（平台图标 + 名称，点击即带入远程协助页
    并自动填入记住的验证码）和「全部设备」；分组「远程协助」包含「开始协助」「收藏设备」；
    底部固定「设置」。白色页头左侧显示当前页标题，右侧为黑色在线胶囊、关于远联、打开配置
    文件夹与菜单按钮。仍没有连接记录与运行日志。
  1. 被协助方打开「开始协助」，确认「本设备」右上角「允许他人远程协助」开关已打开，
     点击「复制并分享」把设备 ID 和验证码发给协助方（也可分别复制 ID、显示/复制验证码、
     刷新临时验证码）。默认是每次会话后自动更换的随机临时验证码；也可在「设置」里填写
     4–64 个字符的固定验证码/自定义密码（不会自动更换，勾选清除后恢复随机临时验证码）。
  2. 协助方在「远控伙伴设备」输入伙伴设备 ID 和设备验证码（两列带前缀图标、左右对齐的输入框），或
     直接点「粘贴分享信息」自动识别对方发来的分享文本；然后点击「连接」蓝色胶囊按钮
     （ID 与验证码都有效时按钮才可用），也可点「观看模式」只观看画面而不发送键鼠文字，
     或点星标按钮收藏该设备。
  3. 记住验证码：首次连接成功后，本机会按设备 ID 记住该验证码（保存在本机
     本机凭据库）。下次在「我的设备」点「连接」即直接连接，点选该设备、粘贴分享信息、
     在首页填入设备 ID 或使用命令行 --id（不传 --password）时也会自动带入，无需重输。
     验证失败不会覆盖已记住的验证码；改用新验证码连接成功后会更新；在「我的设备」
     移除设备会同时删除该验证码。
  4. 验证通过后直接进入远程桌面；若被协助方开启了「每次都在本机确认」，对方需在
     60 秒内点「允许」。会话顶栏采用 OpenRemote 桌面会话布局：左侧依次为红黄绿三点窗口
     按钮、白色设备标签（对方名称 + 绿色盾牌）、白色「显示器 N」标签、切换下一屏幕按钮
     （双屏箭头）与绿色信号格 + 计时；右侧为静音/恢复声音图标按钮与「控制中心」。空白顶栏
     可拖动窗口、双击切换最大化。
     点击「控制中心」展开右侧近白圆角浮层菜单：显示器 N、切换下一个屏幕、画质、窗口、
     声音、外设、工具、更多、进入全屏幕与红色「退出远控」；悬停行以主色（危险项红色）
     高亮，点击或悬停带箭头的分组展开左侧 332px 子菜单，选项均实际生效（结果在底部提示条
     反馈）：
       · 显示器 N / 切换下一个屏幕：显示当前显示器；点击切换或按 Ctrl+Alt+→ 会把被控端
         切到下一块显示器（对方只有一块时提示无法切换，多块时画面分辨率与标签自动更新）；
       · 画质：跟随被控端设置 / 清晰优先（最高 3840 px）/ 均衡（最高 1920 px）/ 省流
         （最高 1280 px），仅临时作用于本次会话的画面宽度上限与 JPEG 质量，不改写被控端配置；
       · 窗口：点击切换「全屏显示」「最大化窗口」，并显示当前窗口大小；
       · 声音：点击「静音远程声音」/恢复，查看播放状态或无法共享的原因；
       · 外设：查看剪贴板同步状态（外设重定向暂未支持）；
       · 工具：文件传输、向远端当前焦点发送文字（点击「发送」或回车）、打开配置文件夹；
       · 更多：打开网络详情、关于远联；
       · 进入全屏幕 / 退出远控：全屏切换；点击「退出远控」立即结束会话并回到首页。
     点击信号格 + 计时胶囊或「更多 → 网络详情」弹出网络详情卡片（网络延时、帧延时、
     帧率、带宽占用、丢包率、加密通道、客户端版本/系统、编解码器、编码模式、采集方式）。
     点击菜单外、顶栏空白处或按 Esc 关闭菜单；Ctrl+Alt+F（macOS 也可 Cmd+Option+F）
     在本地切换全屏，Ctrl+Alt+→（macOS 也可 Cmd+Option+→）切换被控端下一块显示屏，
     均不会转发给被控端。
  5. 默认同时开启：共享被控端系统声音（在控制端播放，非麦克风）、双向同步剪贴板
     （纯文本最多 32768 字符 + 截图/图片）、画质/帧率上限最高 4K 3840 px / 120 fps；
     均可在设置页调整或关闭。
  6. 剪贴板：在会话中直接用 Cmd/Ctrl+C、X、V 复制粘贴文本或截图（Mac 的 Cmd 与
     Windows 的 Ctrl 会自动互换）。复制截图后在远程会话里按 Cmd/Ctrl+V 即可粘贴图片；
     控制端先发送剪贴板内容再发送 V 键，被控端等写入成功后才粘贴；若写入失败会提示
     并跳过这次粘贴。任一端关闭剪贴板同步后，两个方向都不再转发（含图片）。
     图片限制：最长边 ≤ 8192、总像素 ≤ 1677 万、单帧 ≤ 24 MB；剪贴板不传文件，请使用「文件传输」。
  7. 系统声音：被控端默认输出设备正在播放的声音会传到控制端（macOS 14.2+ 用
     CoreAudio 进程 Tap，Windows 被控端用 WASAPI loopback）。Windows 控制端优先用
     WinMM waveOut 播放，无法打开时回退 WASAPI（cpal）；控制端播放设备打开失败会每 3 秒自动重试
     并在恢复时清除错误提示，被控端采集失败（如默认输出设备缺失、被切换或音频服务重启）
     会每 2 秒自动重试；被控端关闭系统声音共享时会发送原因，控制端 6 秒内未收到任何声音
     包也会提示确认被控端已开启共享且正在播放。本机播放失败时弹出「无法播放远程声音：
     原因」，被控端无法采集时弹出「对方未能共享系统声音：原因」，控制中心也会显示
     「对方未共享系统声音」，画面与控制不受影响；静音/恢复声音都会给出底部提示。

四、我的设备、收藏与配置保存位置
  · 左侧栏分为「我的设备」（已保存设备列表 +「全部设备」）、「远程协助」（「开始协助」
    「收藏设备」）与底部固定「设置」；白色页头右侧为黑色在线状态胶囊、关于远联、打开配置
    文件夹与菜单按钮，菜单中可重新连接中继、打开配置文件夹、查看「关于远联」或退出程序。
  · 每次成功连接后，对方的设备 ID、名称、平台、连接时间、成功次数会自动保存
    在「我的设备」，并直接显示在侧栏「我的设备」分组中；「全部设备 / 收藏设备」页上方为
    「已保存设备 / 收藏的设备」列表卡片（平台图标、名称、收藏星标、设备 ID/平台/连接时间/
    次数，右侧「连接」胶囊、星标与「移除」按钮），下方为「添加设备」卡片（设备 ID 与备注名
    两列输入 + 保存按钮）；可修改备注名（最多 32 字符）、收藏（置顶显示在「收藏设备」中）
    或移除。已移除「连接记录」「最近连接」与「运行日志」。
  · 配置目录：
      Windows：%APPDATA%\yuanlian\remote\config
      macOS：  ~/Library/Application Support/io.yuanlian.remote
      Linux：  ~/.config/remote
    history.json 保存设备列表与证书指纹。本机凭据库保存记住的验证码。
    请勿把该文件交给他人，公用电脑用完请在「我的设备」移除设备以删除验证码。

五、macOS 首次使用与权限
  在「系统设置 → 隐私与安全性」中给远联开启：
    - 屏幕录制（被协助方需要，授权后重启客户端）
    - 辅助功能（被协助方注入键鼠需要）
    - 音频录制 / Audio Capture（macOS 26 及以上，被协助方共享系统声音需要）：
      首次开始/接受带系统声音共享的会话时，macOS 会弹出授权提示，请点击「允许」；
      若之前拒绝过，请到「系统设置 → 隐私与安全性 → 音频录制（或屏幕与系统音频录制）」
      中为远联开启并重启客户端。未授权时系统声音采集只会得到静音（控制端听不到声音）。
  系统声音共享在 macOS 14.2 及以上通过 CoreAudio 进程 Tap 采集，无需麦克风权限；
  更低版本会自动跳过声音共享，并在控制端提示「对方未能共享系统声音」，画面与控制不受影响。
  macOS 版本为 Intel + Apple Silicon 通用二进制，未做 Apple 公证签名。

六、开机自动启动
  · macOS：在「设置」勾选「开机自动启动」，会在
    ~/Library/LaunchAgents/io.yuanlian.desktop.plist 注册 LaunchAgent，下次登录后由
    launchd 在后台启动远联；取消勾选会注销并删除该服务；移动 .app 后再次打开会自动刷新路径。
  · Windows：在「设置」勾选「开机自动启动」，会写入当前用户启动项
    HKCU\Software\Microsoft\Windows\CurrentVersion\Run 的值 YuanLian；安装向导里勾选
    「随 Windows 自动启动」写入的是同一项。通过「设置」修改后同样即时生效。
  · Linux：在「设置」勾选「开机自动启动」会写入
    ~/.config/autostart/io.yuanlian.desktop.desktop（遵循 XDG_CONFIG_HOME）。

七、Windows 使用说明
  安装向导或「设置」可以控制开机自动启动；软件界面为原生无边框窗口，不会弹出控制台黑框，
  最小化/最大化/关闭使用界面顶栏自带按钮。
  被协助方若要在管理员窗口上接受控制，请以管理员身份运行；Ctrl+Alt+Del、UAC 提权弹窗不支持
  键鼠注入。系统声音使用 WASAPI loopback 采集默认输出设备，控制端优先 WinMM waveOut，无法打开时回退 WASAPI（cpal）。
  无声音时请先确认被控端有默认声音输出设备且正在播放、两端均未静音，并查看界面弹出的
  声音异常提示；Windows 真机上的安装向导与声音链路未由本机验证。

八、已知限制
  - 4K / 120 fps 只是可配置上限；实际帧率取决于本机 CPU 编码速度、网络带宽与显示器刷新率。
  - 剪贴板仅同步纯文本与截图/图片，不同步文件/文件夹或富文本；音频仅采集被控端默认输出
    设备的系统声音（非麦克风），受 DRM 保护的音视频可能只能采集到静音。
  - 同机同时运行被控端与控制端测试时，声音会回环产生回声，请在两台电脑间验证。
  - 记住的验证码只对本机生效，保存在本机凭据库。更换电脑或清除配置后需重新输入。
  - 界面参考 OpenRemote 桌面版重设计（冷灰侧栏 + 白色内容区 + 14px 圆角卡片 + 胶囊按钮 +
    左上角红黄绿窗口按钮 + 会话设备/显示器标签 + 控制中心浮层菜单与子菜单），并非其 1:1
    像素级复刻，不包含 OpenRemote 的源代码、品牌素材或完整功能；无边框窗口不显示系统标题栏
    阴影/圆角；网络详情中丢包率按 TCP 显示 0.0%，被控端/控制端 IP 不显示（经中继转发），
    帧延时为本地解码耗时。
  - OpenRemote 的多显示器拼接/单应用窗口、远程麦克风、
    账号云同步等能力当前版本尚未包含，是后续继续参考完善的方向。
  - 本版本不包含多显示器同时拼接、账号云同步、远程开机、外设重定向等功能；
    一次只显示被控端的一块显示器，可在控制中心用「切换下一个屏幕」在被控端多块显示器
    之间逐块切换（仅一块时给出提示）；画质档位仅临时作用于本次会话，帧率上限仍由被控端
    设置决定。

随机临时密码在会话结束后自动更换。自定义密码只保存验证记录。
若凭据库无法使用，自动填写可能需要重新输入。旧配置备份请妥善保管。
公用电脑请及时在「我的设备」移除设备。客户端与服务端日志都不会记录密码、验证码、
剪贴板内容或画面内容。

Windows OpenH264 notices (BSD-2-Clause)
openh264 and openh264-sys2 v0.9.10, Copyright (c) Ralf Biedert
OpenH264 core
Copyright (c) 2013, Cisco Systems
All rights reserved.

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

* Redistributions of source code must retain the above copyright notice, this
  list of conditions and the following disclaimer.

* Redistributions in binary form must reproduce the above copyright notice, this
  list of conditions and the following disclaimer in the documentation and/or
  other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
(INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

if-addrs 0.16.0 (MIT)
Copyright 2018 MaidSafe.net limited.
Copyright 2020 messense

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
