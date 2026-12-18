# chinadaily-ink

China Daily 头条 → 墨水屏日报。抓取 [chinadaily.com.cn](https://www.chinadaily.com.cn/) 首页头条区，
渲染 400×300 像素风日报，推送到局域网内的 Zectrix Note 4 墨水屏设备常驻显示，每天定时刷新。
项目结构与设备交互方式沿用 [weread-ink](https://github.com/hadronliu/weread-ink)。

![日报预览](docs/sample.png)

- **头条区定位**：轮播大图 → 右侧焦点图 → 焦点标题列表，按版面顺序、按文章去重，自动剔除移动端副本
- **点阵像素字体**（Fusion Pixel 12px，阈值二值化渲染，边缘锐利无抗锯齿）
- **2bpp 四灰阶**（Gray4）显示：黑字 / 深灰标记 / 浅灰分隔线，灰阶经过线性光校准
- **每天定时刷新**（默认 08:00）：睡眠错过的时刻唤醒后补发，取数失败 5 分钟后自动重试
- 长驻设备会话 + 断线自愈（实测每次约半分钟恢复画面）+ Mac 睡眠唤醒后自动重连
- 一次推送 = 取数 → 渲染 → 推屏，全部在本地完成，**不需要任何 API Key**

```
┌────────────────────────────────┐
│ CHINA DAILY          12-17 Thu │
│ Highlights of G20 Miami Summit │
│ ────────────────────────────── │
│ ▪ Energy security, innovation  │
│   emphasized                   │
│ ▪ China, Brazil agree to work  │
│   for closer relations         │
│ ▪ Xi and Trump: Four meetings  │
│   in 2026                      │
└────────────────────────────────┘
```

## 架构

```
launchd（KeepAlive 常驻）
   │
   ▼
chinadaily-ink --daemon --daily 08:00
   ├─ src/chinadaily.rs  首页下载 + 头条区解析（规则见下）
   ├─ src/html.rs        零依赖容错 HTML 扫描器：按文档顺序取 <a> 及其祖先 class
   ├─ src/render.rs      400×300 渲染：头条 + 悬挂缩进简讯列表 + 点阵排版
   ├─ src/font.rs        字体发现（CHINADAILY_FONT → fonts/ 内置点阵字体 → 系统字体）
   ├─ src/push.rs        Zectrix 推屏与重试
   └─ src/lib.rs         daemon：长驻会话 + 每日时刻表 + 事件排水 + 缓存帧恢复

scripts/launchd.sh       安装 / 卸载 launchd 用户代理（每天定时）
```

## 环境要求

- Rust stable（含 tokio 异步运行时）
- 一台 Zectrix Note 4 设备（`zectrix-s3-epaper-4.2`），已在「设置 → 网络同步」
  开启「待机保持 Wi-Fi」；SDK 版本需与设备固件配套，见[下方](#sdk-与固件版本)
- 无需 API Key

## 快速开始

```bash
# 0) 把本项目和设备 SDK 克隆到同一父目录
mkdir -p ~/ink-projects && cd ~/ink-projects
git clone https://github.com/hadronliu/chinadaily-ink.git
git clone https://github.com/itopinion/zectrix-local-push-sdk.git
cd chinadaily-ink

# 1) 预览渲染效果（不需要网络和设备）
cargo run --release --example sample && open sample.png

# 2) 只抓取渲染不推屏（验证抓取链路，需要联网）
cargo run --release --bin chinadaily-ink -- --dry-run dashboard.png

# 3) 推屏
cargo run --release --bin chinadaily-ink -- --target 192.168.1.100

# 4) 常驻模式：每天 08:00 自动刷新（推荐配 launchd）
cargo run --release --bin chinadaily-ink -- --daemon

# 5) 测试（假站点 + 真实首页快照，无需网络和设备）
cargo test
```

> 设备 SDK 默认按路径依赖 `../zectrix-local-push-sdk`。如果不想按目录放置，
> 可把 `Cargo.toml` 中的依赖改为 git 方式：
> `zectrix-sdk = { git = "https://github.com/itopinion/zectrix-local-push-sdk" }`

### SDK 与固件版本

本项目只用到两个 SDK 版本共有的接口，0.1.0 与 0.2.0 都能编译、测试全过。但 SDK 要和设备固件配套，
按自己设备的固件选择（在「设置 → 关于」查看）：

| 设备固件 | SDK 版本 | 获取方式 | 验证情况 |
| --- | --- | --- | --- |
| 3.7.2 | 0.1.0 | 克隆后 `git -C ../zectrix-local-push-sdk checkout c71412f` | 作者实机验证（推送、常驻、每日定时） |
| 3.7.5 | 0.2.0 | 直接克隆（GitHub 当前版本） | 编译与测试通过，未实机验证 |

固件版本可在 SDK 仓库的 [README](https://github.com/itopinion/zectrix-local-push-sdk) 核对配套关系。

## 配置

全部可选，不配置也能运行。

| 环境变量 / CLI 参数 | 说明 |
| --- | --- |
| `CHINADAILY_DEVICE_TARGET` / `--target` | 设备 IPv4 / `IPv4:端口` / 12 位设备 ID；省略则自动发现唯一设备 |
| `CHINADAILY_DAILY` / `--daily` | daemon 每天刷新时刻（本地时间 `HH:MM`），默认 `08:00` |
| `CHINADAILY_INTERVAL` / `--interval` | 改为每隔 N 秒刷新（≥ 60），优先于 `--daily` |
| `--layout` | `standard`（头条 24px + 简讯 12px，一屏约 10 条，默认）/ `large`（全部 24px，一屏 4~5 条） |
| `--format` | `mono` / `gray4` / `gray16`，默认 `gray4`（2bpp） |
| `CHINADAILY_FONT` / `--font` | 字体路径；省略用 `fonts/` 内置点阵字体 |
| `CHINADAILY_BASE_URL` / `--base-url` | 覆盖首页地址（调试 / 测试用） |
| `--dry-run <FILE>` | 只抓取渲染并保存 PNG，不连接设备 |

CLI 启动时自动加载当前目录 `.env`（`KEY=VALUE` 行，不覆盖已有环境变量）。
参考 `.env.example`。

## 每天定时（launchd）

daemon 启动后立即出一帧，之后每天在设定时刻刷新。用 `scripts/launchd.sh` 装成 launchd 用户代理，
即可开机自启、崩溃自动拉起：

```bash
cargo build --release
scripts/launchd.sh install            # 默认每天 08:00，安装后立即启动
scripts/launchd.sh install 07:30      # 或指定时刻
scripts/launchd.sh status             # 运行状态 + 最近日志
scripts/launchd.sh uninstall          # 停止并移除

# 局域网里有多台设备、想固定连某一台，或换大字版式：
CHINADAILY_DEVICE_TARGET=192.168.1.100 CHINADAILY_LAYOUT=large scripts/launchd.sh install
```

脚本把 plist 写到 `~/Library/LaunchAgents/com.chinadaily.ink.plist`（`scripts/launchd.sh plist` 可预览内容）。
想手动配置的话，关键项如下，其余与 weread-ink 相同：

```xml
<!-- ProgramArguments 指向 release 二进制：
     /path/to/chinadaily-ink/target/release/chinadaily-ink --daemon --daily 08:00
     并设置 RunAtLoad + KeepAlive + WorkingDirectory=项目目录 -->
```

改刷新时刻：重新执行 `scripts/launchd.sh install HH:MM`（会先停掉旧的）。日常操作：

```bash
tail -f chinadaily-ink.err.log                          # 实时日志（全部走 stderr，带时间戳）
launchctl kickstart -k gui/$(id -u)/com.chinadaily.ink  # 立即重启（启动即刷新一帧）
scripts/launchd.sh uninstall                            # 停止常驻
```

### 定时规则

- **启动即刷新**：daemon 一连上设备就取数出一帧，屏幕不留空。
- **到点刷新**：每天 `--daily` 时刻（本地时间）刷新一次；当天已刷新过就等第二天。
- **错过补发**：电脑在刷新时刻处于睡眠，唤醒重连后发现今天的还没做，立即补发。
- **失败重试**：取数失败（断网、站点异常）不影响设备会话，屏幕保留上一帧，5 分钟后重试。
- **想更频繁**：`--interval 14400` 即每 4 小时刷新一次。

## 头条抓取规则

首页是服务端渲染的规整 HTML。解析分三步：

1. **定位头条区**：取 class 为 `Home_Focus_Swiper`（轮播大图）、`Home_Focus_Right_Pic`
   （右侧焦点图）、`Home_Focus_List`（焦点标题列表）的容器里的文章链接，
   按文档顺序即版面顺序。
2. **清洗**：只认 `/a/YYYYMM/DD/...` 形式的文章链接；没有文字的锚点（配图、空 `<em>`）
   和同一文章的重复链接丢弃；`Mobile_Show`、`mHome_*` 的移动端副本丢弃。
3. **改版兜底**：头条区不足 3 条时退回全页文章链接（过滤 20 字符以下的导航短链接）；
   一条都没有则报 `首页无法识别`，屏幕保留上一帧。

文章地址里 `WS` 编号的前 8 位十六进制，在绝大多数文章上等于发布时间的时间戳
（2026-12-17 快照 80 篇里 76 篇吻合，其余是重新发布导致日期不一致），需要按时间排序时可据此扩展；
本项目按版面顺序呈现，与打开网页看到的一致。

## 与其他共屏程序的关系

墨水屏同一时刻只有一个管理连接，且**管理连接断开后设备会恢复原画面**——所以常显必须
用 `--daemon` 长驻，也因此它运行期间其他推屏程序（桌面宠物、多画面调度器等）连不上这台设备：

- 启动本程序前，先停止其他占用设备的程序；
- 其他程序要用时，先 `scripts/launchd.sh uninstall`；
- 日志里出现 `设备忙碌` 即表示被其他程序占用，属预期行为，稍后自动重连。

## 设备固件怪癖（沿用 weread-ink 的实测结论）

针对 zectrix-s3-epaper-4.2 / 固件 3.7.2（常驻运行一夜的实测记录）：

1. **显示提交后立刻断开连接会取消物理刷新**——单次推送成功后保持连接 8 秒再退出。
2. **管理连接断开后设备把屏幕回滚到上一会话画面**——常驻显示必须维持会话。
3. 设备会不定期主动掐断会话（DeviceExit / WiFi 省电超时；实测一夜出现 4 次）——daemon 自动重连
   （10 秒起、封顶 5 分钟退避）并立即补推缓存帧，每次约半分钟恢复画面。
4. 设备 WiFi 深度省电时 2 秒探测可能落空（表现为「没有发现可用设备」）——短退避重试即可；
   daemon 启动后第一次连接就撞上这种情况很常见，日志里会先出现一条重连记录。
5. 上一个管理连接刚停（例如重启服务、换用别的推屏程序）时，设备要等约 15 秒保活超时才释放，
   期间报「设备忙碌」——属预期行为，daemon 会自动重连，不需要手动干预。

## 测试

39 个测试，无需网络、API Key 和设备：

- HTML 扫描器单测：文档顺序、祖先 class、注释 / script / style 跳过、未闭合与多余标签、
  `<a>` 嵌套、属性引号变体、实体解码与空白折叠
- 解析单测：以 **2026-12-17 真实首页快照**（`tests/fixtures/homepage.html`）验证头条顺序与去重，
  另有移动端副本剔除、改版兜底、文章链接识别、loopback 假站点的重试剧本
- 渲染单测：400×300、只用四个调色板灰度、长短标题都不出版心、两种版式的排版条数、
  换行与省略号截断、标点折叠
- 时刻表单测：启动即刷新、到点刷新、错过补发、失败重试、最小间隔保护
- 集成测试：loopback 假站点（正常 / 503 / 改版）走真实 reqwest 全链路，含 UA 断言与 dry-run 落盘

## 许可

- 本项目代码：MIT（见 [LICENSE](LICENSE)）
- 内置字体 `fonts/fusion-pixel-12px-monospaced.ttf`：Fusion Pixel Font，
  Copyright (c) 2022 TakWolf，OFL 1.1（全文见 `fonts/fusion-pixel-LICENSE.txt`）
- 设备通信基于 [zectrix-local-push-sdk](https://github.com/itopinion/zectrix-local-push-sdk)（MIT）
- 新闻标题版权归 China Daily 所有；本项目仅供个人阅读使用，每天只请求一次首页。
