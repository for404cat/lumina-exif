# EXIF Frame Watermark & Plugin Integration Guide

[简体中文](PLUGINS.md) | English

This guide covers two workflows in Lumina EXIF: configuring **EXIF Frame Watermarks (custom brand logos, private-logo override, and dual watermarks)**, and connecting external local (ONNX / Ollama) or cloud AI culling models through the `lumina-plugin/1` local HTTP protocol.

---

## 1. EXIF Frame Watermark & Custom Logos

Open the top-level **Frames & Marks** studio tab (`--studio` / `--watermark`), click **Frame Watermark** in the single-photo detail pane, or select multiple images in Browse and click **Batch Frame** to preview and export.

### Logo resolution priority

The frame renderer resolves logos strictly in three tiers:

1. **Private Logo Only (highest priority)**: enabling *Private Logo Only (override all camera brands)* grays out and locks all built-in emblem and brand mapping controls; every exported photo uses your uploaded private PNG regardless of camera make or model.
2. **Custom brand mappings**: case-insensitive substring rules matched against EXIF `Make` + `Model`. Uploaded images are resized to ≤512 px and stored as transparent PNGs inside `<config_dir>/watermark_logos/`.
   - The frame dialog strips model numbers automatically (e.g. `SONY ZV-E10M2` → `SONY`, `Panasonic DC-S1` → `Panasonic`) and offers a one-click **`Set Logo for <Brand>…`** button that updates the preview immediately.
   - Manage, remove, or browse stored logo files under **Settings → Workflow & Watermark**.
3. **15 built-in original SDF parody emblems (zero trademark risk)**: when no custom PNG matches, Lumina EXIF automatically selects a crisp, original vector-SDF emblem (with subtle silver outlines on dark frames):
   - **Leica / Xiaomi**: Red-Dot Optik emblem
   - **SONY**: Amber `α` emblem
   - **Canon**: Crimson optical `C`-ring emblem
   - **Panasonic / LUMIX**: Obsidian `L` + red dot emblem
   - **Nikon**: Prism Yellow `N` emblem
   - **FUJIFILM**: Emerald Film Sprocket `F` emblem
   - **Hasselblad**: Monochrome Medium-Format `H` emblem
   - **RICOH / OM System / Olympus / SIGMA**: Slate Rangefinder emblem
   - **DJI**: Aero titanium streamline `D` emblem
   - **Insta360**: 360 Sphere ring emblem
   - **GoPro**: Action Grid 4-step blue emblem
   - **Apple / iPhone**: Tri-Lens Titanium emblem
   - **HUAWEI**: X-Flare gold-crimson emblem
   - **vivo / OPPO / OnePlus**: Prism Blue `V` emblem
   - **Fallback / Unknown**: Lumina Dual-Iris emblem (or switch to *Lumina Only* / *Text Only* in Settings)

### Choosing output resolution & dual-watermark format

High-megapixel photos (24–60 MP) plus frame margins contain tens of millions of pixels. Pick the export preset that matches your destination:

| Use case | Output resolution | Dual-watermark format | Typical size (24 MP shot) | Notes |
| --- | --- | --- | --- | --- |
| Chat / social sharing | `Social (2560px)` | `Light JPEG (Fingerprint)` | ~1 – 2 MB | Sharp, lightweight JPEG that still registers v2 20-anchor visual fingerprints locally (survives crops, re-encoding, and grading) |
| Full-res JPEG sharing | `Original` or `4K (3840px)` | `Light JPEG (Fingerprint)` | ~4 – 9 MB | Full detail with local crop/remix visual fingerprint tracking |
| Archival master with offline LSB | `Original` or `Social (2560px)` | `Lossless PNG (LSB)` | ~5 – 24 MB | Auto-strips unused alpha to 3-channel RGB8 + Adaptive PNG filtering; embeds 64×64 tiled LSB extractable without the local index |

---

## 2. Building External AI Culling / Tagging Plugins (`lumina-plugin/1`)

Lumina EXIF stays a single, dependency-free Rust binary while letting any external script or service (Python, Node, Rust, Go) read open folders and active selections over loopback HTTP and post **non-destructive Pick/Maybe/Reject statuses, 0–10 scores, short badges, and tags** back to the UI.

### Enabling annotation writes

1. Open **Settings → Local API**.
2. Enable both **Local Plugin API (127.0.0.1)** and **Allow plugins to post scores, cull status & tags**.
3. Save and copy your Bearer token.

### Minimal Python plugin example

Replace `evaluate_photo()` with your local **Ollama vision model** (`qwen2.5vl` / `llava`), **ONNX Runtime** (blink/face/aesthetic scorer), or cloud vision API:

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
    # TODO: plug in local Ollama / ONNX blink detector / cloud vision model
    iso = file_info.get("iso") or 100
    if iso <= 800:
        return {
            "path": file_info["path"],
            "source": "demo-ai-cull",
            "status": "pick",          # "pick" | "maybe" | "reject"
            "score": 8.9,              # 0.0 ..= 10.0
            "badges": ["Sharp", "Clean ISO"],
            "tags": ["clean-iso"],
            "note": "Evaluated by demo plugin",
        }
    return {
        "path": file_info["path"],
        "source": "demo-ai-cull",
        "status": "maybe",
        "score": 6.5,
        "badges": [f"ISO {iso}"],
        "tags": ["high-iso"],
    }

if __name__ == "__main__":
    ping = api_get("/v1/ping")
    assert ping["capabilities"]["write_annotations"], "Enable annotation writes in Settings → Local API"

    sel = api_get("/v1/selection")
    targets = [f for f in sel["selected"] if f["kind"] == "image"]
    if not targets:
        print("Select one or more images in Lumina EXIF first.")
        raise SystemExit(0)

    items = [evaluate_photo(f) for f in targets]
    res = api_post("/v1/annotations", {"items": items})
    print("Posted:", res)
```

### Safety guarantees

- Annotations are persisted exclusively in `<config_dir>/annotations.json` — **original media files and EXIF tags are never modified or deleted**.
- `POST /v1/annotations` validates that every `path` belongs to a currently open tab, filters non-finite scores, and enforces payload/field length bounds.
- Remove any plugin's output via `DELETE /v1/annotations?source=<name>` or clear all annotations in **Settings → Local API**.

For complete endpoint schemas and status codes, see [docs/API.en.md](API.en.md).
