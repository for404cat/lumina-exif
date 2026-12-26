<div align="center">

<img src="assets/icon.svg" width="88" height="88" alt="Lumina EXIF">

# Lumina EXIF · 白露影像台

**极速、本地优先的 Rust 照片与视频元数据工作台 — 无 Electron、无数据库、零遥测。**

[![Release](https://img.shields.io/github/v/release/for404cat/lumina-exif?style=flat-square&color=6ca8ff&labelColor=141926)](https://github.com/for404cat/lumina-exif/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/for404cat/lumina-exif/ci.yml?style=flat-square&label=CI&labelColor=141926)](https://github.com/for404cat/lumina-exif/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-f2b858?style=flat-square&logo=rust&logoColor=white&labelColor=141926)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-6ca8ff?style=flat-square&labelColor=141926)](#下载)
[![License](https://img.shields.io/github/license/for404cat/lumina-exif?style=flat-square&color=5ec7bb&labelColor=141926)](LICENSE)

简体中文 · [English](README.en.md) · [项目主页](https://for404cat.github.io/lumina-exif/) · [下载预编译包](https://github.com/for404cat/lumina-exif/releases) · [更新日志](CHANGELOG.md)

</div>

<br>

[![Lumina EXIF 浏览界面（夜露深色）](site/assets/browse.webp)](https://for404cat.github.io/lumina-exif/)

## 为什么选 Lumina EXIF？

直接打开普通目录或 NAS / SMB 共享即可工作：扫描、缩略图、多线程批量 EXIF 写入、EXIF 画框水印、互动摄影足迹地图、v2 视觉查重与基础自动选片、1600px 高清对比以及 v2 抗裁剪/抗二创隐写水印全部在本地完成（仅 GPS 地图选点与足迹地图按需拉取免 Key 开源瓦片与 Nominatim 地名检索）。

| 场景痛点 | 常见工具的短板 | Lumina EXIF 的解法 |
| --- | --- | --- |
| **大目录 / NAS 扫描** | 导入数据库耗时、WebView 内存暴涨 | 纯 Rust + `egui` 原生单文件（约 22 MB），**39,496 个 SMB 文件 37.1 秒扫完**，虚拟滚动只渲染可见行 |
| **批量改 EXIF 与校准时间** | ExifTool 记参数难；GUI 工具单线程卡死 | 多选批量工作台 + **Rust 多线程并发写入**（提速 4–8×）、`±天/时/分/秒` 时间偏移、一键全量隐私脱敏与模板提取 |
| **补录拍摄地与摄影足迹** | 手敲经纬度反人类，或需要自备地图 API Key | 内嵌 + 全屏 **5 样式免 Key 开源地图选点**；统计页直接接入**互动开源摄影足迹地图**（自动框选、气泡聚合与双向点击定位） |
| **连拍挑片与去重** | 单纯 dHash 误报多、小缩略图看不清谁更锐 | **`v2` 视觉查重 + 零依赖基础自动选片**（SHA-256 + DCT pHash + 双轴 dHash + YCbCr 色彩网格 + 5-ROI 锐度）+ **1600px 真高清双栏同步缩放对比台** |
| **高定 EXIF 画框与防盗图** | P 图软件批量套框慢；普通暗水印一裁剪/调色就失效 | 独立 **「个性水印 / 画框」工作台** + **4 风格 EXIF 画框** + **15 套原创 SDF 徽章**（含 DJI / Apple / 华为 / Insta360 等） / 自定义与私有商标 + `原图/4K/2560px` + **明暗双水印** |
| **可扩展插件与隐私安全** | 闭源黑盒、云端上传或把大模型塞进桌面端 | 内置中英双语与四栏设置中心；可选开启 **`lumina-plugin/1` 双向插件 API**（外接 Ollama / ONNX / 云端 AI 选片且**绝不改原文件**）；零遥测、`.bak` 备份与回收站确认 |

### v0.4.1 亮点速览

- **EXIF 原子写盘与真隐私脱敏**：改为内存字节缓冲 + 同目录临时文件 `sync_all()` + 原子 `rename`；相对基线差异写入保住快门/光圈精度、清空末标签自动调 `clear_metadata`、重定位前提取镜头名并剥离不安全 `MakerNote`；一键全量脱敏真剥敏感段/块并保留方向/ICC/尺寸。
- **SMB 回收站安全防护与全量异步后台任务**：Windows 改用 `IFileOperation` + `SHQueryRecycleBinW` 卷探测，无回收站驱动器禁用回收站并给出「安全移入隔离区」替代按钮；批量 EXIF（带确认框与 `.bak` 状态）、删除、隔离及 CSV/JSON 清单导出统一迁入带进度条和取消按钮的后台 `BackgroundTask`。
- **「完整信息 → 位置信息」只读地图 & 统一 1.5s 滚轮守卫**：展开「位置信息」即见只读 GPS 地图（含 5 样式、居中与复制坐标，带坐标视频自动兜底）；详情/单图/批量编辑的全部内嵌地图统一采用点击或静止停留 1.5s 解锁滚轮防误触守卫。
- **工坊收口与核心算法加固**：移除详情页重复的旧版隐写/画框弹窗并统一收口至顶层 `ViewTab::Studio`；修复 5-ROI 锐度边界、`UnionFind` 漂移链、暗水印 3×3 抗左边缘裁切、QuickTime 非 FullBox `meta` / `tkhd` 旋转、跨 ±180° 地图包裹、API 并发上限与退出 `unblock()`。
- **UI/UX 与双语细节打磨**：查重「双列」统一改名「瀑布流」、跨目录/重名组显示子目录、清理保护手动星标、对比台失败态重试与两行底栏防 1080px 重叠；浏览缩放加 `−`/`+`、灯箱跳过视频、`bar_row` 单行省略号、弹窗 `Esc` 隔离、CLI 主题/语言参数改为非持久化临时覆盖并补全英文 i18n。

> **说明**：项目已由原名 *Exif Studio* 正式更名为 **Lumina EXIF（白露影像台）**，仓库地址同步更新为 `for404cat/lumina-exif`。为保证现有脚本、配置与缓存目录平滑兼容，Cargo 包名与可执行文件名暂保持 `exif-studio`。

## 界面一览

| 晨露浅色主题 | 个性水印 / 画框工作台 |
| :---: | :---: |
| ![晨露浅色主题浏览界面](site/assets/browse-light.webp) | ![个性水印与画框工作台](site/assets/studio.webp) |

| 影像统计仪表盘 | 查重与画质优选（v2 视觉引擎） |
| :---: | :---: |
| ![影像统计仪表盘](site/assets/stats.webp) | ![查重与画质优选界面](site/assets/duplicates.webp) |

## 下载

预编译产物在 [Releases](https://github.com/for404cat/lumina-exif/releases) 页面：

| 平台 | 文件 | 运行要求 |
| --- | --- | --- |
| Windows 10/11 x64 | `exif-studio-v*-x86_64-windows.zip` | 解压即用，无需安装或运行库 |
| Linux x64 | `exif-studio-v*-x86_64-linux.tar.gz` | glibc 2.35+（Ubuntu 22.04 / Debian 12 及更新），X11 或 Wayland 桌面，中文字体 |
| macOS Apple Silicon (arm64) | `exif-studio-v*-arm64-macos.tar.gz` | macOS 13+，解压运行（未签名包首次运行可在系统设置放行） |

每个压缩包都附带对应的 `.sha256` 校验文件，合并清单见发布页的 `SHA256SUMS.txt`。

## 功能

### 界面与浏览

- 浅色「晨露」/ 深色「夜露」双主题一键切换，克制磨砂亚克力卡片与双瞳氛围画布，带 180ms 视图过渡微动效。
- 内置 **简体中文 / English** 双语界面，在分类式「设置中心」一键实时切换（无需重启，同步刷新窗口标题与 EXIF 字段名，支持 `--en` / `--zh` / `--lang` 启动参数）。
- 分类式「设置中心」（常规与外观 / 性能与缓存 / 工作流与水印 / 本地 API）：支持自定义扫描并行线程、批量 EXIF 写入线程、高清对比台解码边长（1200 / 1600 / 2400px）、视频外开确认开关、浏览视图隐藏隔离区与水印子目录，以及一键复制 API `curl` 命令。
- 多文件夹标签页，递归扫描，保留每个标签页的筛选、多选集合、统计和未保存编辑。
- 缩略图网格虚拟滚动，支持连续缩放；只加载可见行的缩略图，支持 `Ctrl` / `Shift` / `Ctrl+A` 多选。
- 全屏大图灯箱（点击预览或 `Space`）：滚轮缩放、双击 2×、拖拽平移、`←/→` 切图、`S` 星标，支持点击两侧空白、`Esc`、`Alt+←` 或鼠标侧键后退返回。
- 按文件名、相机、镜头搜索；按图片/视频、子目录、优选状态筛选；时间排序附带可点击/拖动的时间轴。
- 子目录分组显示为标签，默认两行；展开后限高虚拟滚动，不会把照片网格挤出视野。
- 视频默认先弹出“将在外部应用打开”的确认，再交给系统播放器（可在设置中关闭确认实现一键直开）。

### 元数据、批量工作台与在线地图选点

- **EXIF 读取（含 MakerNote 镜头名回退）**：读取相机、镜头、分辨率、拍摄时间、曝光、光圈、快门、焦距、ISO、GPS 等字段；标准 `LensModel` 缺失时自动回退解析松下（`0x0051`）/ 佳能（`0x0095`）`MakerNote` 镜头名；完整 EXIF 分组展示，支持折叠摘要、原始标签开关与一键「提取为批量模板」。
- 单图与多选批量工作台均支持编辑作者、版权、描述、软件、备注、机身、镜头、焦距、35mm 等效焦距、拍摄时间与 GPS；默认写入前生成 `.bak` 备份。
- **Rust 多线程并发批量写入**：按 CPU 核心数并发读写 EXIF，大批量处理提速 4–8×；支持**拍摄时间相对偏移（±天/时/分/秒）**修正时区与双机时钟差。
- **隐私脱敏与清单导出**：支持一键仅清除 GPS、一键全量隐私脱敏（清空 GPS/机身/镜头/署名并保留方向）、导出 CSV / JSON 清单（可选 SHA-256 校验值）。
- **二次确认批量删除**：默认移至系统回收站（Windows `IFileOperation` + 卷能力探测 / Linux `gio trash` / macOS `~/.Trash`），SMB/无回收站卷禁用回收站并推荐「安全移入隔离区」，显式勾选确认后支持彻底永久删除。
- **在线开源地图选点与只读位置预览**：「完整信息 → 位置信息」内嵌只读 GPS 地图预览；单图与批量 GPS 编辑均内嵌可交互小地图（全部内嵌地图统一 1.5s 停留 / 点击解锁滚轮防误触），并支持展开全屏大地图进行中文地名检索（Nominatim）或直接输入坐标跳转；内置 **黑金 / 夜露 / 晨露 / 详图 / 卫星** 5 种免 Key 公共瓦片源与本地磁盘缓存（Windows 经原生 WinHTTP 自动跟随系统代理，Linux/macOS 使用系统 `curl`）。
- 损坏、截断或不支持的图片显示简短提示，原始技术错误放在悬停提示里，不直接铺在界面上。

### 查重、基础自动选片与高清对比工作台

- 全新 `v2` 视觉查重引擎：SHA-256 字节级精确匹配 + 32×32 2D DCT `pHash` + 水平/垂直 128-bit `dHash` + 抗曝光漂移 4×4 空间 YCbCr 色彩网格 + 全分辨率 5-ROI Tenengrad/Laplacian 光学锐度评估。
- **零依赖基础自动选片**：结合高光/暗部溢出比例、光学锐度与连拍优胜，在本地一键生成非破坏性推荐/待定/废片角标；更复杂的闭眼/人脸/美学评估可交由外部本地或线上 AI 插件通过 `lumina-plugin/1` 回写。
- 提供 **仅完全相同 / 严格 / 均衡 / 宽松** 4 档严格度，切换即时重聚类无需重新解码原图。
- 单击列表缩略图仅聚焦预选，不再突脸弹窗；双击或点击「高清对比」切入全幅 **1600px 真高清双栏对比工作台**：
  - 独立高清解码通道，支持同步 1×–6× 滚轮缩放与拖拽平移，自动高亮分辨率/体积/锐度/综合分胜出项；
  - 左侧基准图下方切换「上一组 / 下一组」，右侧候选图下方切换「← 上一张 / 下一张 →」，底部胶片带可自由点选组内任意照片并随时互换保留基准；
  - 支持点击留白、`Esc`、`Alt+←` 或鼠标侧键后退返回列表，以及一键移入安全隔离文件夹或回收站。
- 分页（每页 20 组，支持首/尾页与页码直达）和瀑布流（支持「加载剩余全部」、无限滚动、视口虚拟化与 `0.28s` 平滑回到顶部 `↑`）两种布局；完全重复组显示同目录/异地范围标签，右键支持「在浏览中定位」与「打开文件所在位置」；支持按重复数、可省空间、相似度、时间或分辨率排序。

### 统计足迹地图、EXIF 画框与隐写水印

- **互动摄影足迹地图与智能排版统计**：统计文件数量/体积、格式/品牌/型号/镜头/分辨率、自适应年份与月度节奏（双击开新筛选会话、单击/悬停浮出代表图预览）、曝光三角分布；小文件夹自动按最短列归位补齐避免空洞；地理位置分布接入免 Key 开源地图引擎（5 套样式、自动框选全部足迹、数量气泡、点击/停留 1.5s 防误触滚轮与右侧聚点双向定位）。
- **顶层「个性水印 / 画框」工作台（自定义商标 + 仅用私有 Logo）**：独立顶栏标签页（支持 `--studio` 参数、`Ctrl+A` 全选与可跳过首次引导），提供经典白框（徕卡风）、暗房黑金、磨砂模糊卡片、胶片留白框 4 套风格、实时预览与多线程批量出图；自动剥离型号识别相机品牌并匹配 **15 套独立原创游戏风 SDF 徽章**（含红点光学、暖橙 `α`、红圈 `C`、松下/LUMIX 曜黑 `L`、尼康 `N`、富士 `F`、哈苏 `H`、旁轴、DJI、Insta360、GoPro、Apple、HUAWEI、vivo/OPPO/OnePlus 与白露双瞳），支持弹窗一键上传品牌自定义商标与「仅使用私有 Logo」全局独占覆盖；提供 `原图 / 4K / 社交高清 2560px` 导出档位及明暗双水印联动。
- **v2 抗裁剪与抗二创隐写水印**：写入瘦身 8-bit PNG 副本（全不透明图自动剥离 Alpha 通道 + Adaptive 滤波，不修改原图），支持口令打散；采用 **64×64 分块自同步平铺 LSB + 多块多数表决**，任意偏心裁剪（≥64px）或局部贴纸/文字涂抹仍可直接还原原文。
- **多尺度色彩无关视觉溯源**：入库 20 锚点水平/垂直双轴梯度 + 32×32 DCT 结构指纹并支持水平镜像匹配，即便经历**重度调色/LUT、黑白滤镜、水平翻转、裁切改比、贴字条幅或二次 JPEG 压缩**仍可在本机指纹库中精准匹配。LSB 不是加密。

### 本地插件 API（`lumina-plugin/1`）

默认关闭。启用后仅在 `127.0.0.1` 监听并强制 Bearer Token 鉴权：可读取已打开目录、当前选中照片与 EXIF 元数据，并按需开启**非破坏性注解回写**，方便外部本地（ONNX / Ollama）或线上视觉 AI 插件将评分、选片状态与标签实时回显到主界面，**绝不修改原始照片**。详见 [docs/API.md](docs/API.md) 与 [docs/PLUGINS.md](docs/PLUGINS.md)。

## 支持格式

| 能力 | 格式 |
| --- | --- |
| 扫描与列表 | JPEG、PNG、TIFF、WebP、HEIC/HEIF/HIF、AVIF、JXL；MP4、M4V、MOV、3GP、3G2 |
| EXIF 读取 | JPEG、TIFF；PNG/WebP/HEIC/AVIF/JXL 依赖 `little_exif` 容器支持，失败时按不支持处理 |
| 缩略图/预览 | JPEG、PNG、TIFF、WebP、BMP、GIF |
| EXIF 写入 | JPEG、PNG、TIFF、WebP、HEIC/HEIF/HIF、AVIF、JXL；实际写入能力取决于 `little_exif` 的容器支持，失败会明确报错 |
| 查重 | JPEG、PNG、TIFF、WebP、BMP、GIF |
| EXIF 画框水印 | 输入为可解码的 JPEG、PNG、TIFF、WebP、BMP、GIF；导出高质量 JPEG（或明暗双水印无损 PNG），支持 `原图 / 4K / 2560px` 与透明 PNG 商标导入 |
| 隐写水印 | 写入输出瘦身 8-bit 3 通道 RGB PNG 副本（带 64×64 平铺 LSB 与 20 锚点视觉指纹）；输入为可解码的 JPEG、PNG、TIFF、WebP、BMP、GIF |
| 视频元数据 | MP4、M4V、MOV、3GP、3G2；H.264/H.265 显示编码名称，其他 FourCC 原样显示 |
| RAW | 暂不支持 |

视频元数据始终只读。HEIC/AVIF/JXL 目前没有内置解码预览。

## 构建与运行

要求 Rust stable（edition 2024，最低 1.85）和可用的图形环境。

```bash
cargo run --release
cargo run --release -- "D:\\Photos"
cargo run --release -- "D:\\Photos" --stats
cargo run --release -- "D:\\Photos" --duplicates
cargo run --release -- "D:\\Photos" --light   # 临时以浅色「晨露」主题启动（支持 --light / --dark）
cargo run --release -- "D:\\Photos" --en      # 临时以英文界面启动（支持 --en / --zh / --lang en）
```

构建产物：

```bash
cargo build --release
# Windows: target/release/exif-studio.exe
# macOS / Linux: target/release/exif-studio
```

Linux 需要常见的 X11/Wayland 桌面依赖和中文字体（Noto Sans CJK、文泉驿等）。Debian/Ubuntu 下可用：

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev \
  libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

文件选择器使用 XDG Desktop Portal 或桌面环境提供的目录选择能力。

生成测试素材：

```bash
cargo run --example make_samples
# 默认写入 ./samples，不提交到仓库
```

质量检查：

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

## 快捷键

| 快捷键 | 作用 |
| --- | --- |
| `Ctrl+1/2/3/4` | 浏览 / 个性水印与画框 / 统计 / 查重 |
| `Ctrl+O` | 打开文件夹 |
| `Ctrl+W` | 关闭当前标签页 |
| `Ctrl+Tab` | 下一个标签页 |
| `Ctrl+A` | 浏览视图全选当前筛选结果 |
| `Space` | 打开/关闭大图灯箱 |
| `S` | 切换当前照片星标 |
| `← / →` | 切图 / 查重对比切换候选照片 |
| `[ / ]` | 查重对比切换上一组 / 下一组 |
| `0` | 复位灯箱或查重对比缩放 |
| `Esc` / `Alt+←` / 鼠标侧键后退 | 退出灯箱、查重对比、大地图选点或弹窗 |
| `F5` | 重新扫描 |
| `Ctrl+S` | 保存 EXIF 编辑 |
| `PageUp/PageDown` | 查重分页 |

## 配置与缓存

| 内容 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| 配置、星标、水印索引 | `%APPDATA%\exif-studio` | `~/Library/Application Support/exif-studio` | `~/.config/exif-studio` |
| 默认缓存 | `%LOCALAPPDATA%\exif-studio` | `~/Library/Caches/exif-studio` | `~/.cache/exif-studio` |

缓存目录：

```text
exif-studio/
├── metadata.json          # 文件元数据，按大小/修改时间失效
├── vision.json            # 视觉指纹（v2）与光学画质评分
├── thumbs/                # 缩略图/预览/1600px 对比图，按哈希分片
└── map_tiles/             # 在线开源地图瓦片磁盘缓存
```

缓存可以在设置中修改位置、上限或清理。目录中的照片是唯一数据源，删除缓存只会触发重新扫描和解码。

## 代码结构

```text
assets/
├── icon.svg           # 双瞳光圈矢量图标源稿
├── icon_128.png       # 窗口 / 任务栏运行时内嵌图标
├── icon.ico           # Windows .exe 多尺寸内嵌图标资源
└── social-preview.png # GitHub 1280×640 社交分享封面图
build.rs               # Windows MSVC 构建脚本（自动通过 rc.exe 嵌入 icon.ico）
src/
├── main.rs            # 入口、窗口图标、CLI 启动参数与 wgpu 初始化
├── app/               # 模块化 UI 与交互调度
│   ├── mod.rs         # 全局状态、轮询、快捷键与 1600px 对比通道
│   ├── tab.rs         # 标签页状态、批量草稿（含时间偏移/脱敏）
│   ├── shell.rs       # 顶栏、双主题切换、标签栏、状态栏与欢迎页
│   ├── browse.rs      # 虚拟滚动网格、多选、筛选与左侧面板
│   ├── studio.rs      # 顶层个性水印/画框工作台与实时预览
│   ├── detail.rs      # 单图详情/编辑与多线程批量工作台
│   ├── lightbox.rs    # 全屏大图灯箱
│   ├── stats.rs       # 统计仪表盘（自动归位/日期会话）与清单导出
│   ├── duplicates.rs  # 查重分组列表（瀑布流/分页）与停靠式高清对比台
│   ├── settings.rs    # 设置弹窗
│   ├── dialogs.rs     # 批量删除/隔离/水印/外开等二次确认弹窗
│   └── helpers.rs     # 纯函数辅助、时间轴与安全隔离移动
├── map_picker.rs      # 免 Key 开源地图瓦片引擎、黑金着色与 Nominatim 搜索
├── model.rs           # 媒体条目、格式与格式化
├── scan.rs            # 流式发现 + 并行元数据读取
├── details.rs         # 后台完整 EXIF 详情
├── exif_io.rs         # EXIF 读写（含松下/佳能 MakerNote 镜头名回退）、分组与缩略图
├── i18n.rs            # 中英双语实时本地化映射
├── video.rs           # MP4/MOV 容器解析
├── video_poster.rs    # 视频首帧封面（含 ffmpeg -ss 0 重试与无窗模式）
├── vision.rs          # SHA-256、pHash、H+V dHash、YCbCr 色彩网格、SMB 预取与 192 MB 闸门
├── frame_watermark.rs # EXIF 画框水印、15 套原创 SDF 徽章、自定义/私有商标与分辨率档位
├── watermark.rs       # v2 分块平铺 LSB 水印、瘦身 PNG 写入与 20 锚点多尺度视觉索引
├── annotations.rs     # 线程安全非破坏性选片/插件注解持久化库
├── stats.rs           # 多维统计与 GPS 足迹聚点聚合
├── cache.rs           # 缩略图磁盘缓存
├── metacache.rs       # 元数据缓存
├── catalog.rs         # 星标
├── settings.rs
├── api.rs             # 回环双向插件 HTTP API（lumina-plugin/1）
├── platform.rs        # 路径、字体、系统回收站与外部打开
└── widgets.rs         # 「晨露/夜露」双主题色板、缓存氛围底纹、统一按钮与图表组件
```

`site/` 是 GitHub Pages 主页，`docs/` 存放架构、开发、画框与插件 API 文档。

扫描、缓存、线程模型、状态不变量和性能约束见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 文档

- [画框水印与插件接入指南](docs/PLUGINS.md)：自定义品牌/私有商标、明暗双水印选型与本地/云端 AI 选片插件示例。
- [本地 API](docs/API.md)：`lumina-plugin/1` 端点、参数、返回结构和安全边界。
- [架构与实现](docs/ARCHITECTURE.md)：数据流、线程、缓存、算法和改动约束。
- [开发与维护](docs/DEVELOPMENT.md)：构建调试、扩展格式/字段/视图/API 的步骤、发布检查。
- [贡献指南](CONTRIBUTING.md)
- [安全说明](SECURITY.md)

## 已知限制

- 感知哈希（pHash + H+V dHash）与 YCbCr 色彩网格用于识别连拍、副本、轻度曝光漂移与小幅裁剪，不是语义搜索。
- 视频只读；Linux/macOS 封面依赖系统或外部工具（Quick Look、ffmpeg）。
- 隐写水印采用双层架构：纯像素 LSB 层（64×64 平铺）抗裁剪与局部遮挡但不抗强有损转码，重度调色、二次压缩与转发溯源由本机 20 锚点多尺度视觉指纹库兜底；口令用于位流打散，不是加密。
- 界面目前内置简体中文与英文双语，更多语言正在规划中。
- 本地插件 API（`lumina-plugin/1`）的文件元数据为最多每秒刷新一次的只读快照，不提供缩略图和完整 EXIF 分组；注解写入（`POST/DELETE /v1/annotations`）需在设置中显式开启且绝不修改原始文件。
- 查重时 GPU 占用低是正常的：SHA-256、pHash/dHash 与 ROI 光学锐度均在 CPU 多线程计算。

## 许可证

MIT，见 [LICENSE](LICENSE)。
