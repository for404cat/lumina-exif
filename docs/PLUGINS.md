# EXIF 画框水印与插件接入指南

简体中文 | [English](PLUGINS.en.md)

本文面向摄影工作流用户与外部插件开发者，说明 **EXIF 画框水印（自定义商标 / 仅用私有 Logo / 明暗双水印）** 的配置方式，以及如何通过 `lumina-plugin/1` 将本地（ONNX / Ollama）或线上视觉 AI 选片模型接入 Lumina EXIF。

---

## 一、EXIF 画框水印与自定义商标

在顶层 **`个性水印 / 画框`** 工作台标签页（启动参数 `--studio` / `--watermark`）、单图详情页点击「画框水印」，或在浏览网格多选照片后点击批量工具栏中的「批量画框出图」，均可实时预览与批量导出。

### 1. 商标解析三级优先级

渲染引擎在绘制画框底部徽标时，严格按以下顺序解析：

1. **仅使用私有 Logo（最高优先级）**：开启「仅使用私有 Logo（无视相机型号统一覆盖）」后，设置页中下方所有内置徽章与品牌映射选项全部置灰锁定，所有照片无论机身品牌均统一使用你上传的私有透明 PNG 图案（适合工作室统一落款或个人水印）。
2. **自定义品牌商标映射**：根据 EXIF `Make` / `Model` 不区分大小写子串匹配用户上传的商标 PNG。上传的图片会自动缩放到 ≤512px 并托管保存在配置目录 `watermark_logos/` 下（不会随原图移动而失效）。
   - 在画框弹窗内会自动剥离机身型号（如 `SONY ZV-E10M2` → `SONY`、`Panasonic DC-S1` → `Panasonic`），可直接点击 **`为 <品牌> 上传商标…`** 一键绑定并即时刷新预览；
   - 也可以在「设置 → 工作流与水印」统一管理、删除或打开 `watermark_logos/` 目录。
3. **内置 15 套原创游戏风 SDF 致敬徽章（零商标风险）**：未配置自定义 PNG 时按识别出的品牌自动匹配原创矢量几何徽标，深色画框自动补齐细银描边：
   - **Leica / Xiaomi**：红点光学徽章
   - **SONY**：暖橙 `α` 曲线徽章
   - **Canon**：绯红光学红圈 `C` 徽章
   - **Panasonic / LUMIX**：曜黑钢蓝 `L` + 红点徽章
   - **Nikon**：明黄棱镜 `N` 徽章
   - **FUJIFILM**：祖母绿胶片齿孔 `F` 徽章
   - **Hasselblad**：北欧冷银中画幅 `H` 徽章
   - **RICOH / OM System / Olympus / SIGMA**：冷灰旁轴取景框徽章
   - **DJI**：航拍钛黑斜体流线 `D` 徽章
   - **Insta360**：曜黑全景球面黄环徽章
   - **GoPro**：深海四格蓝阶方块徽章
   - **Apple / iPhone**：冷钛银品字三摄徽章
   - **HUAWEI**：暗曜金红光学 `X` 切芒徽章
   - **vivo / OPPO / OnePlus**：宝蓝棱镜折光 `V` 徽章
   - **其余机身 / 无品牌**：白露双瞳光圈徽章（可在设置中切换为「统一白露双瞳标」或「纯文字无徽章」）

### 2. 导出分辨率与明暗双水印选型

高像素相机（2400 万–6000 万像素）加上画框留边后像素量很大，建议按发布渠道选择导出档位与双水印格式：

| 使用场景 | 推荐导出分辨率 | 明暗双水印格式 | 典型体积（24MP 实拍参考） | 能力说明 |
| --- | --- | --- | --- | --- |
| 微信 / QQ / 小红书分享 | `社交高清 (2560)` | `轻量 JPEG（视觉指纹）` | ~1 – 2 MB | 画质清晰、体积极轻，同时登记本机 v2 20-锚点多尺度视觉指纹，被平台二次压缩、裁剪或调色仍可在本机溯源 |
| 高清直出（保留全像素） | `原图尺寸` 或 `4K (3840)` | `轻量 JPEG（视觉指纹）` | ~4 – 9 MB | 完整画质，保留视觉指纹抗裁剪/抗二创溯源 |
| 版权母片离线归档 | `原图尺寸` 或 `社交高清 (2560)` | `无损 PNG（LSB + 指纹）` | ~5 – 24 MB | 自动剥离多余 Alpha 存为 3 通道 RGB8 + Adaptive 滤波 PNG；额外写入 64×64 平铺 LSB，脱离本机索引也能直接离线提取版权文本 |

---

## 二、编写外部 AI 选片 / 打标插件（`lumina-plugin/1`）

Lumina EXIF 保持自身纯 Rust 单文件、零大模型臃肿依赖，同时通过 `127.0.0.1` 回环协议 `lumina-plugin/1` 允许任意语言（Python / Node / Rust / Go）的外部插件读取当前打开的目录与选区，并把 **非破坏性选片状态、0–10 评分、短角标与标签** 实时回显到主界面。

### 1. 开启插件写入权限

1. 打开「设置 → 本地 API」；
2. 勾选 **「启用仅限 127.0.0.1 的本地插件接口」** 与 **「允许外部插件回写评分、选片状态与标签注解」**；
3. 保存应用，点击「复制 Token」。

### 2. 极简 Python 插件示例（读取当前选区并回写选片注解）

下面的脚本不依赖第三方框架，可直接替换 `evaluate_photo()` 为本地 **Ollama（如 `qwen2.5vl` / `llava`）**、**ONNX Runtime（人脸/闭眼/美学评分）** 或任意云端视觉 API：

```python
import json
import os
import urllib.request

BASE = os.environ.get("LUMINA_API", "http://127.0.0.1:7420")
TOKEN = os.environ["EXIF_STUDIO_TOKEN"]
HEADERS = {
    "Authorization": f"Bearer {TOKEN}",
    "Content-Type": "application/json",
}

def api_get(path: str):
    req = urllib.request.Request(f"{BASE}{path}", headers=HEADERS)
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))

def api_post(path: str, payload: dict):
    data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(f"{BASE}{path}", data=data, headers=HEADERS, method="POST")
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))

def evaluate_photo(file_info: dict) -> dict:
    # TODO: 在此处接入本地 Ollama / ONNX 闭眼检测 / 云端多模态模型
    # file_info["path"] 为本地原图绝对路径，可直接读取推理
    iso = file_info.get("iso") or 100
    if iso <= 800:
        return {
            "path": file_info["path"],
            "source": "demo-ai-cull",
            "status": "pick",          # "pick" | "maybe" | "reject"
            "score": 8.9,              # 0.0 ..= 10.0
            "badges": ["构图佳", "低噪点"],  # 最多 8 个短角标
            "tags": ["clean-iso"],     # 最多 24 个标签
            "note": "示例插件自动评估",
        }
    return {
        "path": file_info["path"],
        "source": "demo-ai-cull",
        "status": "maybe",
        "score": 6.5,
        "badges": [f"高ISO {iso}"],
        "tags": ["high-iso"],
    }

if __name__ == "__main__":
    ping = api_get("/v1/ping")
    assert ping["capabilities"]["write_annotations"], "请先在设置 → 本地 API 开启注解回写"

    sel = api_get("/v1/selection")
    targets = [f for f in sel["selected"] if f["kind"] == "image"]
    if not targets:
        print("当前未选中图片，请先在 Lumina EXIF 中框选需要评估的照片。")
        raise SystemExit(0)

    items = [evaluate_photo(f) for f in targets]
    res = api_post("/v1/annotations", {"items": items})
    print("回写完成：", res)
```

### 3. 安全约定与数据位置

- 插件注解保存在配置目录的 `annotations.json` 中，**永远不会修改、覆盖或删除磁盘上的任何原图或 EXIF**；
- `POST /v1/annotations` 会校验每条 `path` 必须属于当前已打开的标签页目录，自动过滤非法/非有限评分并截断超长文本；
- 如需撤销某款插件写入的全部角标，可调用 `DELETE /v1/annotations?source=<插件名>` 或在「设置 → 本地 API」一键清空。

完整端点定义与状态码请参见 [docs/API.md](API.md)。
