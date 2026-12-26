use std::collections::BTreeMap;

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Id, Layout, Margin, Order, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::i18n;
use crate::settings::ThemeMode;

/// 「白露未晞」设计色板：白毛霜白 × 左瞳冰蓝 × 右瞳暖珀 × 咖啡灰过渡。
/// 浅色「晨露」与深色「夜露」共享同一套语义 Token，严禁在业务界面硬编码死黑颜色。
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    pub acrylic_surface: Color32,
    pub acrylic_sidebar: Color32,
    pub acrylic_topbar: Color32,
    pub surface_solid: Color32,
    pub surface_soft: Color32,
    pub surface_hover: Color32,
    pub media_well: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub sheen: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub coffee: Color32,
    pub ice: Color32,
    pub amber: Color32,
    pub teal: Color32,
    pub green: Color32,
    pub red: Color32,
    pub on_accent: Color32,
    pub scrim: Color32,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            canvas: Color32::from_rgb(234, 239, 247),
            acrylic_surface: Color32::from_rgba_unmultiplied(255, 255, 255, 240),
            acrylic_sidebar: Color32::from_rgba_unmultiplied(245, 248, 254, 244),
            acrylic_topbar: Color32::from_rgba_unmultiplied(249, 251, 255, 246),
            surface_solid: Color32::from_rgb(255, 255, 255),
            surface_soft: Color32::from_rgb(236, 241, 249),
            surface_hover: Color32::from_rgb(223, 232, 245),
            media_well: Color32::from_rgb(225, 232, 243),
            border: Color32::from_rgba_unmultiplied(118, 136, 168, 86),
            border_strong: Color32::from_rgba_unmultiplied(92, 114, 152, 138),
            sheen: Color32::from_rgba_unmultiplied(255, 255, 255, 230),
            text: Color32::from_rgb(22, 30, 46),
            muted: Color32::from_rgb(84, 98, 122),
            coffee: Color32::from_rgb(122, 110, 102),
            ice: Color32::from_rgb(45, 114, 238),
            amber: Color32::from_rgb(202, 128, 22),
            teal: Color32::from_rgb(16, 142, 128),
            green: Color32::from_rgb(30, 148, 92),
            red: Color32::from_rgb(212, 68, 78),
            on_accent: Color32::from_rgb(255, 255, 255),
            scrim: Color32::from_rgba_unmultiplied(22, 30, 48, 95),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            canvas: Color32::from_rgb(16, 20, 30),
            acrylic_surface: Color32::from_rgba_unmultiplied(25, 31, 46, 218),
            acrylic_sidebar: Color32::from_rgba_unmultiplied(20, 25, 38, 230),
            acrylic_topbar: Color32::from_rgba_unmultiplied(19, 24, 36, 236),
            surface_solid: Color32::from_rgb(27, 33, 48),
            surface_soft: Color32::from_rgb(34, 41, 60),
            surface_hover: Color32::from_rgb(43, 52, 74),
            media_well: Color32::from_rgb(11, 14, 22),
            border: Color32::from_rgba_unmultiplied(148, 170, 212, 48),
            border_strong: Color32::from_rgba_unmultiplied(148, 170, 212, 96),
            sheen: Color32::from_rgba_unmultiplied(255, 255, 255, 24),
            text: Color32::from_rgb(234, 239, 248),
            muted: Color32::from_rgb(150, 164, 188),
            coffee: Color32::from_rgb(160, 146, 134),
            ice: Color32::from_rgb(108, 168, 255),
            amber: Color32::from_rgb(242, 184, 88),
            teal: Color32::from_rgb(76, 202, 186),
            green: Color32::from_rgb(98, 208, 148),
            red: Color32::from_rgb(240, 112, 120),
            on_accent: Color32::from_rgb(14, 18, 26),
            scrim: Color32::from_rgba_unmultiplied(8, 10, 18, 175),
        }
    }
}

pub fn palette_for(mode: ThemeMode) -> Palette {
    match mode {
        ThemeMode::Light => Palette::light(),
        ThemeMode::Dark => Palette::dark(),
    }
}

pub fn palette(ui: &Ui) -> Palette {
    if ui.visuals().dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    }
}

pub fn palette_ctx(ctx: &egui::Context) -> Palette {
    if ctx.theme() == egui::Theme::Dark {
        Palette::dark()
    } else {
        Palette::light()
    }
}

pub fn color_soft(color: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// 等比矩形 GPU 圆角纹理绘制：绝不拉伸图片比例，仅对实际 `rect` 裁出贴合外框的平滑圆角。
pub fn paint_rounded_image(
    painter: &egui::Painter,
    rect: Rect,
    tex_id: egui::TextureId,
    radius: u8,
) {
    let shape = egui::epaint::RectShape::filled(rect, radius, Color32::WHITE)
        .with_texture(tex_id, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)));
    painter.add(shape);
}

/// 在根 `Ui` 最底层绘制克制的「白露未晞」双瞳氛围底纹（左上冰蓝柔光 + 右下暖珀柔光）。
/// 使用一次性缓存的 128×80 不透明 GPU 纹理线性拉伸绘制（每帧仅 2 个三角形、1× Overdraw），
/// 相比逐帧绘制 7 个超大半径半透明圆，在高分屏（2560×1600+）下可削减 85%+ GPU 填充率开销且过渡更平滑无色带。
pub fn paint_ambient_canvas(ui: &Ui, mode: ThemeMode) {
    let rect = ui.max_rect();
    let tex_id = Id::unique(("ambient-canvas-tex", mode as u8));
    let ctx = ui.ctx();
    let texture = match ctx.data(|data| data.get_temp::<egui::TextureHandle>(tex_id)) {
        Some(handle) => handle,
        None => {
            let color_image = build_ambient_texture(mode);
            let handle = ctx.load_texture(
                format!("ambient-bg-{}", mode as u8),
                color_image,
                egui::TextureOptions::LINEAR,
            );
            ctx.data_mut(|data| data.insert_temp(tex_id, handle.clone()));
            handle
        }
    };
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn build_ambient_texture(mode: ThemeMode) -> egui::ColorImage {
    const W: usize = 128;
    const H: usize = 80;
    let p = palette_for(mode);
    let base = [
        p.canvas.r() as f32,
        p.canvas.g() as f32,
        p.canvas.b() as f32,
    ];
    let ice = [p.ice.r() as f32, p.ice.g() as f32, p.ice.b() as f32];
    let amber = [p.amber.r() as f32, p.amber.g() as f32, p.amber.b() as f32];
    let coffee = [
        p.coffee.r() as f32,
        p.coffee.g() as f32,
        p.coffee.b() as f32,
    ];

    let (ice_strength, amber_strength, coffee_strength) = if p.dark {
        (0.115f32, 0.095f32, 0.045f32)
    } else {
        (0.075f32, 0.040f32, 0.025f32)
    };

    let mut pixels = Vec::with_capacity(W * H);
    for y in 0..H {
        let fy = (y as f32 + 0.5) / H as f32;
        for x in 0..W {
            let fx = (x as f32 + 0.5) / W as f32;
            let glow = |cx: f32, cy: f32, radius: f32| -> f32 {
                let dx = (fx - cx) * 1.45;
                let dy = fy - cy;
                let d = (dx * dx + dy * dy).sqrt() / radius;
                if d >= 1.0 {
                    0.0
                } else {
                    let t = 1.0 - d;
                    t * t * (3.0 - 2.0 * t)
                }
            };
            let w_ice = glow(0.14, 0.08, 0.72) * ice_strength;
            let w_amber = glow(0.88, 0.90, 0.68) * amber_strength;
            let w_coffee = glow(0.58, 0.24, 0.48) * coffee_strength;

            let blend = |c: [f32; 3], target: [f32; 3], a: f32| -> [f32; 3] {
                [
                    c[0] * (1.0 - a) + target[0] * a,
                    c[1] * (1.0 - a) + target[1] * a,
                    c[2] * (1.0 - a) + target[2] * a,
                ]
            };
            let mut rgb = base;
            rgb = blend(rgb, ice, w_ice);
            rgb = blend(rgb, amber, w_amber);
            rgb = blend(rgb, coffee, w_coffee);
            pixels.push(Color32::from_rgb(
                rgb[0].round().clamp(0.0, 255.0) as u8,
                rgb[1].round().clamp(0.0, 255.0) as u8,
                rgb[2].round().clamp(0.0, 255.0) as u8,
            ));
        }
    }
    egui::ColorImage::new([W, H], pixels)
}

/// 磨砂亚克力主卡片：半透明表面 + 细边框 + 克制 1px 顶部柔光线。
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    acrylic_frame(ui, 13, Margin::same(16), add)
}

/// 紧凑版磨砂亚克力卡片：用于工具条、分组头与摘要卡。
pub fn card_compact<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    acrylic_frame(ui, 11, Margin::same(12), add)
}

fn acrylic_frame<R>(ui: &mut Ui, radius: u8, margin: Margin, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    let inner = Frame::new()
        .fill(p.acrylic_surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(radius)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    let rect = inner.response.rect;
    if p.dark && rect.width() > 24.0 && ui.is_rect_visible(rect) {
        let inset = radius as f32;
        ui.painter().line_segment(
            [
                Pos2::new(rect.left() + inset, rect.top() + 1.2),
                Pos2::new(rect.right() - inset, rect.top() + 1.2),
            ],
            Stroke::new(1.0, p.sheen),
        );
    }
    inner.inner
}

/// 轻量半透明弹窗遮罩（瞬间出现，吸收底层点击与拖拽防止穿透误触）。
pub fn modal_scrim(ctx: &egui::Context) {
    let p = palette_ctx(ctx);
    let rect = ctx.content_rect();
    egui::Area::new(Id::unique("exif-modal-scrim"))
        .order(Order::Middle)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (bg, _) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
            ui.painter().rect_filled(bg, 0, p.scrim);
        });
}

/// 页面/视图切换平滑淡入微移动效（ease-out，180ms；完成后 0 性能开销）。
pub fn transition_progress(ctx: &egui::Context, id: Id) -> f32 {
    let now = ctx.input(|i| i.time);
    let started = ctx.data_mut(|data| {
        if let Some(t) = data.get_temp::<f64>(id) {
            t
        } else {
            data.insert_temp(id, now);
            now
        }
    });
    let elapsed = (now - started).max(0.0) as f32;
    let raw = (elapsed / 0.18).clamp(0.0, 1.0);
    if raw < 1.0 {
        ctx.request_repaint();
    }
    // Cubic ease-out
    1.0 - (1.0 - raw).powi(3)
}

pub fn collapsible_header(ui: &mut Ui, title: &str, hint: &str, collapsed: bool) -> bool {
    let p = palette(ui);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, 7, color_soft(p.ice, if p.dark { 18 } else { 14 }));
        }
        let expand =
            ui.ctx()
                .animate_bool_with_time(ui.make_persistent_id(title), !collapsed, 0.16);
        let angle = expand * std::f32::consts::FRAC_PI_2;
        let (sin, cos) = angle.sin_cos();
        let rotate = |x: f32, y: f32| Vec2::new(x * cos - y * sin, x * sin + y * cos);
        let center = rect.left_center() + Vec2::new(9.0, 0.0);
        let tip = center + rotate(2.0, 0.0);
        let upper = center + rotate(-3.0, -4.0);
        let lower = center + rotate(-3.0, 4.0);
        let stroke = Stroke::new(1.5, p.ice);
        ui.painter().line_segment([upper, tip], stroke);
        ui.painter().line_segment([tip, lower], stroke);
        let title_font = FontId::proportional(14.0);
        ui.painter().text(
            rect.left_center() + Vec2::new(22.0, 0.0),
            Align2::LEFT_CENTER,
            title,
            title_font.clone(),
            p.text,
        );
        if !hint.is_empty() {
            let title_width = ui
                .painter()
                .layout_no_wrap(title.to_string(), title_font, p.text)
                .size()
                .x;
            ui.painter().text(
                rect.left_center() + Vec2::new(30.0 + title_width, 0.5),
                Align2::LEFT_CENTER,
                hint,
                FontId::proportional(11.0),
                p.coffee,
            );
        }
        ui.painter().text(
            rect.right_center() - Vec2::new(6.0, 0.0),
            Align2::RIGHT_CENTER,
            if collapsed {
                i18n::tr("展开", "Expand")
            } else {
                i18n::tr("收起", "Collapse")
            },
            FontId::proportional(11.0),
            if response.hovered() { p.ice } else { p.muted },
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(i18n::tr("点击展开或收起", "Click to expand or collapse"))
        .clicked()
}

pub fn section_header(ui: &mut Ui, title: &str, hint: &str) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(6.0, 14.0), Sense::hover());
        ui.painter().circle_filled(dot_rect.center(), 2.8, p.ice);
        ui.add_space(2.0);
        ui.label(RichText::new(title).size(14.5).strong().color(p.text));
        if !hint.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(hint).size(11.0).color(p.coffee));
        }
    });
    ui.add_space(8.0);
}

pub fn empty_hint(ui: &mut Ui, text: &str) {
    let p = palette(ui);
    ui.add_space(14.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).size(12.5).color(p.muted));
    });
    ui.add_space(14.0);
}

pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let p = palette(ui);
    let fill_alpha = if p.dark { 28 } else { 22 };
    let border_alpha = if p.dark { 78 } else { 64 };
    Frame::new()
        .fill(color_soft(color, fill_alpha))
        .stroke(Stroke::new(0.8, color_soft(color, border_alpha)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color));
        })
        .response
}

/// 统一规范按钮高度与圆角，消除全站 `.small()` 导致的高度错落与文字贴边。
pub const BTN_HEIGHT: f32 = 28.0;

pub fn button_primary_widget(ui: &Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(
        RichText::new(text.to_string())
            .size(12.0)
            .strong()
            .color(p.on_accent),
    )
    .fill(p.ice)
    .stroke(Stroke::NONE)
    .corner_radius(8)
    .min_size(Vec2::new(0.0, BTN_HEIGHT))
}

pub fn button_amber_widget(ui: &Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(
        RichText::new(text.to_string())
            .size(12.0)
            .strong()
            .color(p.on_accent),
    )
    .fill(p.amber)
    .stroke(Stroke::NONE)
    .corner_radius(8)
    .min_size(Vec2::new(0.0, BTN_HEIGHT))
}

pub fn button_danger_widget(ui: &Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(
        RichText::new(text.to_string())
            .size(12.0)
            .strong()
            .color(p.on_accent),
    )
    .fill(p.red)
    .stroke(Stroke::NONE)
    .corner_radius(8)
    .min_size(Vec2::new(0.0, BTN_HEIGHT))
}

pub fn button_secondary_widget(ui: &Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(RichText::new(text.to_string()).size(12.0).color(p.text))
        .fill(p.surface_soft)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .min_size(Vec2::new(0.0, BTN_HEIGHT))
}

pub fn button_tinted_widget(ui: &Ui, text: &str, color: Color32) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(RichText::new(text.to_string()).size(12.0).color(color))
        .fill(color_soft(color, if p.dark { 26 } else { 18 }))
        .stroke(Stroke::new(
            1.0,
            color_soft(color, if p.dark { 96 } else { 80 }),
        ))
        .corner_radius(8)
        .min_size(Vec2::new(0.0, BTN_HEIGHT))
}

pub fn button_ghost_widget(ui: &Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(RichText::new(text.to_string()).size(12.0).color(p.muted))
        .fill(color_soft(p.surface_soft, if p.dark { 100 } else { 140 }))
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(8)
        .min_size(Vec2::new(0.0, BTN_HEIGHT))
}

fn with_pointer(ui: &Ui, resp: Response) -> Response {
    if resp.hovered() && resp.enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn btn_primary(ui: &mut Ui, text: &str) -> Response {
    let w = button_primary_widget(ui, text);
    let r = ui.add(w);
    with_pointer(ui, r)
}

pub fn btn_amber(ui: &mut Ui, text: &str) -> Response {
    let w = button_amber_widget(ui, text);
    let r = ui.add(w);
    with_pointer(ui, r)
}

pub fn btn_danger(ui: &mut Ui, text: &str) -> Response {
    let w = button_danger_widget(ui, text);
    let r = ui.add(w);
    with_pointer(ui, r)
}

pub fn btn_secondary(ui: &mut Ui, text: &str) -> Response {
    let w = button_secondary_widget(ui, text);
    let r = ui.add(w);
    with_pointer(ui, r)
}

pub fn btn_tinted(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let w = button_tinted_widget(ui, text, color);
    let r = ui.add(w);
    with_pointer(ui, r)
}

pub fn btn_ghost(ui: &mut Ui, text: &str) -> Response {
    let w = button_ghost_widget(ui, text);
    let r = ui.add(w);
    with_pointer(ui, r)
}

/// 矢量绘制太阳 / 新月图标，彻底避免不同系统字体下 Unicode 符号显示为豆腐块。
pub fn paint_theme_icon(painter: &egui::Painter, center: Pos2, mode: ThemeMode, color: Color32) {
    match mode {
        ThemeMode::Light => {
            painter.circle_filled(center, 3.3, color);
            let stroke = Stroke::new(1.3, color);
            for i in 0..8 {
                let angle = i as f32 * std::f32::consts::FRAC_PI_4;
                let dir = Vec2::new(angle.cos(), angle.sin());
                painter.line_segment([center + dir * 4.8, center + dir * 6.8], stroke);
            }
        }
        ThemeMode::Dark => {
            // 用 24 点封闭弯月多边形绘制锐利新月，完全透明不依赖遮盖底色
            let r_out = 6.2_f32;
            let r_in = 5.1_f32;
            let shift = Vec2::new(2.8, -1.6);
            let mut pts = Vec::with_capacity(28);
            // 外弧：从右上 (-52°) 顺时针绕左下到右下 (+118°)
            let steps = 14;
            let a0 = -0.92_f32;
            let a1 = 2.15_f32;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = a0 + (a1 - a0) * t;
                pts.push(center + Vec2::new(a.cos() * r_out, a.sin() * r_out));
            }
            // 内弧反向回来形成新月凹口
            let b0 = 2.05_f32;
            let b1 = -0.68_f32;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = b0 + (b1 - b0) * t;
                pts.push(center + shift + Vec2::new(a.cos() * r_in, a.sin() * r_in));
            }
            painter.add(egui::Shape::Path(egui::epaint::PathShape::closed_line(
                pts.clone(),
                Stroke::new(1.4, color),
            )));
            // 在月牙中部点一笔柔和亮弧增强辨识度
            painter.circle_filled(center + Vec2::new(-2.4, 1.4), 1.6, color);
        }
    }
}

pub fn segment_chip(ui: &mut Ui, text: &str, selected: bool) -> Response {
    let p = palette(ui);
    let response = ui.add(
        egui::Button::new(RichText::new(text).size(12.0).color(if selected {
            p.ice
        } else {
            p.muted
        }))
        .fill(if selected {
            color_soft(p.ice, if p.dark { 28 } else { 20 })
        } else {
            p.surface_soft
        })
        .stroke(Stroke::new(
            1.0,
            if selected {
                color_soft(p.ice, if p.dark { 135 } else { 115 })
            } else {
                p.border
            },
        ))
        .corner_radius(8)
        .min_size(Vec2::new(0.0, BTN_HEIGHT)),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// 精致 KPI 卡片：顶部细圆角短色条 + 柔和层级 + 呼吸留白。
pub fn metric_tile(ui: &mut Ui, title: &str, value: &str, sub: &str, accent: Color32) {
    let p = palette(ui);
    card_compact(ui, |ui| {
        let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(26.0, 3.0), Sense::hover());
        ui.painter().rect_filled(bar_rect, 2, accent);
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(11.0).color(p.muted));
        ui.add_space(2.0);
        ui.add(egui::Label::new(RichText::new(value).size(22.0).strong().color(p.text)).truncate());
        if !sub.is_empty() {
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(sub).size(10.5).color(p.coffee)).truncate());
        }
    });
}

/// 横向分布条：圆润轨道 + 悬停微亮 + 右侧等宽对齐的数量与百分比双读数（绝不粘连轨道）。
pub fn bar_rows(ui: &mut Ui, data: &[(String, usize)], color: Color32) {
    if data.is_empty() {
        empty_hint(ui, i18n::tr("暂无可统计数据", "No data available"));
        return;
    }
    let p = palette(ui);
    let max = data.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let sum: usize = data.iter().map(|(_, v)| *v).sum::<usize>().max(1);
    let stat_font = FontId::monospace(11.0);
    // 用真实绘制字体统一测量整组最大读数宽度，确保所有轨道右端严格垂直对齐且留足安全间距
    let max_stat_width = data
        .iter()
        .map(|(_, value)| {
            let pct = (*value as f64 * 100.0 / sum as f64).round() as usize;
            let text = format!("{value} · {pct}%");
            ui.painter()
                .layout_no_wrap(text, stat_font.clone(), p.text)
                .size()
                .x
        })
        .fold(58.0_f32, f32::max);
    for (label, value) in data {
        bar_row(ui, label, *value, max, sum, max_stat_width, color);
    }
}

fn bar_row(
    ui: &mut Ui,
    label: &str,
    value: usize,
    max: usize,
    sum: usize,
    stat_col_width: f32,
    color: Color32,
) {
    let p = palette(ui);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 6, color_soft(color, if p.dark { 16 } else { 12 }));
    }

    let pct = (value as f64 * 100.0 / sum as f64).round() as usize;
    let stat_text = format!("{value} · {pct}%");
    let label_font = FontId::proportional(11.5);
    let stat_font = FontId::monospace(11.0);
    let label_width = (width * 0.30).clamp(64.0, 148.0);
    let bar_left = rect.left() + label_width + 10.0;
    let bar_right = (rect.right() - stat_col_width - 18.0).max(bar_left + 12.0);
    let bar_rect = Rect::from_min_max(
        Pos2::new(bar_left, rect.center().y - 3.0),
        Pos2::new(bar_right, rect.center().y + 3.0),
    );
    ui.painter().rect_filled(bar_rect, 3, p.surface_soft);

    let fraction = (value as f32 / max as f32).clamp(0.0, 1.0);
    if fraction > 0.0 {
        let filled = Rect::from_min_size(
            bar_rect.min,
            Vec2::new((bar_rect.width() * fraction).max(4.0), bar_rect.height()),
        );
        ui.painter().rect_filled(filled, 3, color);
    }

    let label_clip = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.top()),
        Pos2::new(rect.left() + label_width, rect.bottom()),
    );
    let label_color = if response.hovered() { p.text } else { p.muted };
    let mut job = egui::text::LayoutJob::single_section(
        label.to_string(),
        egui::TextFormat::simple(label_font, label_color),
    );
    job.wrap.max_width = (label_width - 8.0).max(16.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    ui.painter().with_clip_rect(label_clip).galley(
        Pos2::new(rect.left() + 4.0, rect.center().y - galley.size().y * 0.5),
        galley,
        label_color,
    );
    ui.painter().text(
        Pos2::new(rect.right() - 4.0, rect.center().y),
        Align2::RIGHT_CENTER,
        stat_text,
        stat_font,
        p.text,
    );
    if response.hovered() {
        response.on_hover_text(if i18n::is_en() {
            format!("{label}\n{value} files ({pct}%)")
        } else {
            format!("{label}\n{value} 个文件（占比 {pct}%）")
        });
    }
}

#[derive(Clone, Debug, Default)]
pub struct BarInteraction {
    pub hovered: Option<(usize, Rect)>,
    pub clicked: Option<(usize, Rect)>,
    pub double_clicked: Option<usize>,
    pub rects: Vec<Rect>,
}

/// 克制精致的柱状图：严格限制最大柱宽（<= 38px）并居中排布，彻底告别大黄砖！
pub fn vertical_bars(
    ui: &mut Ui,
    labels: &[String],
    values: &[usize],
    color: Color32,
    height: f32,
    show_default_tooltip: bool,
) -> BarInteraction {
    let mut out = BarInteraction::default();
    if labels.is_empty() || values.is_empty() {
        empty_hint(ui, i18n::tr("暂无时间数据", "No timeline data"));
        return out;
    }
    let p = palette(ui);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height + 28.0), Sense::hover());
    let chart = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.top() + 18.0),
        Pos2::new(rect.right() - 4.0, rect.bottom() - 22.0),
    );

    // 极淡水平参考线（3 条）
    for step in 0..=2 {
        let y = egui::lerp(chart.top()..=chart.bottom(), step as f32 / 2.0);
        ui.painter().line_segment(
            [Pos2::new(chart.left(), y), Pos2::new(chart.right(), y)],
            Stroke::new(0.8, color_soft(p.border, 120)),
        );
    }

    let max = values.iter().copied().max().unwrap_or(1).max(1);
    let sum: usize = values.iter().sum::<usize>().max(1);
    let count = labels.len().max(1);
    let slot_width = chart.width() / count as f32;
    let bar_width = (slot_width * 0.56).clamp(6.0, 36.0);

    for (index, (label, &value)) in labels.iter().zip(values.iter()).enumerate() {
        let slot_left = chart.left() + index as f32 * slot_width;
        let center_x = slot_left + slot_width * 0.5;
        let bar_left = center_x - bar_width * 0.5;
        let hit_rect = Rect::from_min_max(
            Pos2::new(slot_left, chart.top() - 14.0),
            Pos2::new(slot_left + slot_width, rect.bottom()),
        );
        let interactive = value > 0;
        let resp = ui.interact(
            hit_rect,
            ui.make_persistent_id(("vbar", index, label)),
            if interactive {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let hovered = interactive && resp.hovered();
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let track_rect = Rect::from_min_max(
            Pos2::new(bar_left, chart.top()),
            Pos2::new(bar_left + bar_width, chart.bottom()),
        );
        ui.painter().rect_filled(
            track_rect,
            5,
            if hovered {
                p.surface_hover
            } else {
                color_soft(p.surface_soft, if p.dark { 170 } else { 200 })
            },
        );

        let mut anchor_rect = track_rect;
        if value > 0 {
            let frac = value as f32 / max as f32;
            let bar_h = (chart.height() * frac).max(5.0);
            let bar_rect = Rect::from_min_max(
                Pos2::new(bar_left, chart.bottom() - bar_h),
                Pos2::new(bar_left + bar_width, chart.bottom()),
            );
            anchor_rect = bar_rect;
            let bar_fill = if hovered {
                color
            } else {
                color_soft(color, if p.dark { 220 } else { 235 })
            };
            ui.painter().rect_filled(bar_rect, 5, bar_fill);
            if hovered || bar_width >= 16.0 {
                ui.painter().text(
                    Pos2::new(center_x, bar_rect.top() - 4.0),
                    Align2::CENTER_BOTTOM,
                    value.to_string(),
                    FontId::monospace(10.0),
                    if hovered { p.text } else { p.muted },
                );
            }
        }

        let show_label = count <= 14 || index % ((count as f32 / 10.0).ceil() as usize) == 0;
        if show_label {
            ui.painter().text(
                Pos2::new(center_x, rect.bottom() - 4.0),
                Align2::CENTER_BOTTOM,
                label,
                FontId::proportional(10.0),
                if hovered { p.text } else { p.coffee },
            );
        }

        if interactive && resp.double_clicked() {
            out.double_clicked = Some(index);
        } else if interactive && resp.clicked() {
            out.clicked = Some((index, anchor_rect));
        }
        out.rects.push(anchor_rect);
        if hovered {
            out.hovered = Some((index, anchor_rect));
            if show_default_tooltip {
                let pct = value as f64 * 100.0 / sum as f64;
                resp.on_hover_text(if i18n::is_en() {
                    format!("{label}\n{value} files ({pct:.1}%)")
                } else {
                    format!("{label}\n{value} 个文件（{pct:.1}%）")
                });
            }
        }
    }
    out
}

pub fn years_chart(ui: &mut Ui, years: &BTreeMap<i32, usize>, color: Color32) {
    let _ = years_chart_interactive(ui, years, color, true);
}

pub fn years_chart_interactive(
    ui: &mut Ui,
    years: &BTreeMap<i32, usize>,
    color: Color32,
    show_default_tooltip: bool,
) -> BarInteraction {
    let labels: Vec<String> = years.keys().map(|y| y.to_string()).collect();
    let values: Vec<usize> = years.values().copied().collect();
    vertical_bars(ui, &labels, &values, color, 134.0, show_default_tooltip)
}

pub fn months_chart_interactive(
    ui: &mut Ui,
    months: &[usize; 12],
    color: Color32,
    show_default_tooltip: bool,
) -> BarInteraction {
    const MONTHS_EN: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let labels: Vec<String> = if i18n::is_en() {
        MONTHS_EN.iter().map(|m| (*m).to_string()).collect()
    } else {
        (1..=12).map(|m| format!("{m}月")).collect()
    };
    vertical_bars(ui, &labels, months, color, 126.0, show_default_tooltip)
}

pub fn divider(ui: &mut Ui) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, p.border);
}

/// 防碰撞左右分栏行：先由右侧控件（从右到左排列）精确占位，再将剩余宽度严格锁给左侧内容并裁剪防溢出，
/// 彻底根治长文件名/长目录名冲进右侧按钮叠字打架的问题。
pub fn split_row(
    ui: &mut Ui,
    height: f32,
    right: impl FnOnce(&mut Ui),
    left: impl FnOnce(&mut Ui),
) {
    let total_w = ui.available_width().max(24.0);
    ui.allocate_ui_with_layout(
        Vec2::new(total_w, height),
        Layout::right_to_left(Align::Center),
        |ui| {
            right(ui);
            let left_w = (ui.available_width() - 6.0).max(16.0);
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if ui.spacing().item_spacing.x < 1.0 {
                        ui.spacing_mut().item_spacing.x = 6.0;
                    }
                    ui.set_max_width(left_w);
                    let clip = ui.max_rect().intersect(ui.clip_rect());
                    ui.set_clip_rect(clip);
                    left(ui);
                },
            );
        },
    );
}

/// 精确尺寸加载环：默认 `ui.spinner()` 会吃进 `interact_size.y`（28px），塞进 19px 状态栏或紧凑标题行会顶穿边框。
/// 这里严格把几何外径锁在 `size` 内部并自带淡底轨，30 FPS 重绘既顺滑又省 GPU。
pub fn spinner(ui: &mut Ui, size: f32) -> Response {
    let side = size.max(10.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = palette(ui);
        let painter = ui.painter();
        let optical_shift = (side * 0.05).min(0.8);
        let center = Pos2::new(rect.center().x, rect.center().y - optical_shift);
        let stroke_w = (side * 0.135).clamp(1.3, 2.2);
        let radius = (side * 0.5 - stroke_w * 0.65 - optical_shift).max(2.5);
        let track = color_soft(p.ice, if p.dark { 46 } else { 38 });
        painter.circle_stroke(center, radius, Stroke::new(stroke_w, track));

        let t = ui.input(|i| i.time);
        let start = (t * 4.8) as f32;
        let sweep = 105.0_f32.to_radians();
        const SEGMENTS: usize = 20;
        let points: Vec<Pos2> = (0..=SEGMENTS)
            .map(|idx| {
                let frac = idx as f32 / SEGMENTS as f32;
                let angle = start + sweep * frac;
                Pos2::new(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                )
            })
            .collect();
        painter.add(egui::Shape::line(points, Stroke::new(stroke_w, p.ice)));
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    response
}

pub fn stroke_rect(ui: &Ui, rect: Rect, stroke: Stroke, radius: u8) {
    ui.painter()
        .rect_stroke(rect, radius, stroke, StrokeKind::Inside);
}

pub fn truncate(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        let mut result: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        result.push('…');
        result
    }
}

/// 应用「白露未晞」浅色 / 深色双主题，可运行时无损切换。
pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode) {
    let p = palette_for(mode);
    let egui_theme = match mode {
        ThemeMode::Light => {
            ctx.set_theme(egui::ThemePreference::Light);
            egui::Theme::Light
        }
        ThemeMode::Dark => {
            ctx.set_theme(egui::ThemePreference::Dark);
            egui::Theme::Dark
        }
    };
    let mut style = (*ctx.style_of(egui_theme)).clone();
    style.visuals.dark_mode = p.dark;
    style.visuals.panel_fill = Color32::TRANSPARENT;
    style.visuals.window_fill = p.surface_solid;
    style.visuals.extreme_bg_color = p.surface_soft;
    style.visuals.faint_bg_color = p.surface_soft;
    style.visuals.override_text_color = None;
    style.visuals.hyperlink_color = p.ice;
    style.visuals.selection.bg_fill = color_soft(p.ice, if p.dark { 58 } else { 42 });
    style.visuals.selection.stroke = Stroke::new(1.0, p.ice);

    style.visuals.widgets.noninteractive.bg_fill = p.surface_solid;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    style.visuals.widgets.noninteractive.corner_radius = 9.into();

    style.visuals.widgets.inactive.bg_fill = p.surface_soft;
    style.visuals.widgets.inactive.weak_bg_fill = p.surface_soft;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    style.visuals.widgets.inactive.corner_radius = 8.into();

    style.visuals.widgets.hovered.bg_fill = p.surface_hover;
    style.visuals.widgets.hovered.weak_bg_fill = p.surface_hover;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.border_strong);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    style.visuals.widgets.hovered.corner_radius = 8.into();

    style.visuals.widgets.active.bg_fill = color_soft(p.ice, if p.dark { 46 } else { 32 });
    style.visuals.widgets.active.weak_bg_fill = color_soft(p.ice, if p.dark { 46 } else { 32 });
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.ice);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.ice);
    style.visuals.widgets.active.corner_radius = 8.into();

    style.visuals.window_stroke = Stroke::new(1.0, p.border_strong);
    style.visuals.window_corner_radius = 14.into();
    style.visuals.menu_corner_radius = 10.into();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.5);
    style.spacing.interact_size.y = 28.0;
    style.spacing.scroll.bar_width = 7.0;
    style.spacing.scroll.handle_min_length = 34.0;
    style.animation_time = 0.16;

    style.text_styles.insert(
        egui::TextStyle::Body,
        FontId::new(13.5, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        FontId::new(13.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        FontId::new(11.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Heading,
        FontId::new(20.0, egui::FontFamily::Proportional),
    );
    ctx.set_style_of(egui_theme, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_premultiplied(color: Color32) {
        assert!(
            color.r() <= color.a() && color.g() <= color.a() && color.b() <= color.a(),
            "发现非法预乘色：{color:?}"
        );
    }

    #[test]
    fn palettes_use_valid_premultiplied_colors() {
        for p in [Palette::light(), Palette::dark()] {
            for c in [
                p.canvas,
                p.acrylic_surface,
                p.acrylic_sidebar,
                p.acrylic_topbar,
                p.surface_solid,
                p.surface_soft,
                p.surface_hover,
                p.media_well,
                p.border,
                p.border_strong,
                p.sheen,
                p.text,
                p.muted,
                p.coffee,
                p.ice,
                p.amber,
                p.teal,
                p.green,
                p.red,
                p.on_accent,
                p.scrim,
            ] {
                assert_valid_premultiplied(c);
            }
        }
    }

    #[test]
    fn ambient_canvas_paints_behind_panels() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            paint_ambient_canvas(ui, ThemeMode::Dark);
            egui::Panel::top("test-top").show(ui, |ui| {
                ui.label("Exif Studio");
            });
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label("Welcome");
            });
        });
        let ambient_bg_idx = output
            .shapes
            .iter()
            .position(|cs| matches!(cs.shape, egui::Shape::Mesh(_)))
            .expect("应存在缓存背景纹理 Mesh");
        let first_text = output
            .shapes
            .iter()
            .position(|cs| matches!(cs.shape, egui::Shape::Text(_)))
            .expect("应存在面板文本");
        output.textures_delta.clear();
        assert!(
            ambient_bg_idx < first_text,
            "背景纹理 (idx={ambient_bg_idx}) 必须严格位于面板文本 (idx={first_text}) 之前，禁止遮挡界面"
        );
    }

    #[test]
    fn split_row_never_overlaps_long_text_with_right_buttons() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let long_name =
            "12.10 MG Vre.KA 飞翼零式改超长文件夹名称测试_ABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789";
        let mut left_rect = Rect::NOTHING;
        let mut right_union = Rect::NOTHING;
        let mut out = ctx.run_ui(raw.clone(), |root| {
            egui::Panel::left("narrow-left")
                .exact_size(260.0)
                .show(root, |ui| {
                    split_row(
                        ui,
                        24.0,
                        |ui| {
                            let r1 = btn_ghost(ui, "刷新").rect;
                            let r2 = segment_chip(ui, "★ 37215", false).rect;
                            let r3 = segment_chip(ui, "子目录", true).rect;
                            right_union = r1.union(r2).union(r3);
                        },
                        |ui| {
                            left_rect = ui
                                .add(
                                    egui::Label::new(RichText::new(long_name).size(14.0))
                                        .truncate(),
                                )
                                .rect;
                        },
                    );
                });
        });
        out.textures_delta.clear();
        raw.time = Some(0.016);
        assert!(
            left_rect.is_positive() && right_union.is_positive(),
            "左右区域都必须完成有效布局"
        );
        assert!(
            left_rect.right() <= right_union.left() + 0.5,
            "左侧长文本 ({left_rect:?}) 不得侵入右侧按钮区 ({right_union:?})"
        );
    }

    #[test]
    fn status_bar_spinner_stays_inside_compact_split_row() {
        let ctx = egui::Context::default();
        apply_theme(&ctx, ThemeMode::Dark);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 200.0))),
            ..Default::default()
        };
        let mut row_rect = Rect::NOTHING;
        let mut spin_rect = Rect::NOTHING;
        let mut out = ctx.run_ui(raw, |root| {
            egui::Panel::bottom("compact-status")
                .exact_size(27.0)
                .frame(Frame::new().inner_margin(Margin::symmetric(16, 4)))
                .show(root, |ui| {
                    let top = ui.cursor().top();
                    row_rect = Rect::from_min_size(
                        Pos2::new(ui.cursor().left(), top),
                        Vec2::new(ui.available_width(), 19.0),
                    );
                    split_row(
                        ui,
                        19.0,
                        |ui| {
                            ui.label("API");
                        },
                        |ui| {
                            spin_rect = spinner(ui, 12.0).rect;
                            ui.label("正在发现文件… 已找到 31622 个");
                        },
                    );
                });
        });
        out.textures_delta.clear();
        assert!(spin_rect.is_positive(), "spinner 必须完成布局");
        assert!(
            spin_rect.height() <= 12.5,
            "紧凑状态栏 spinner 高度 ({spin_rect:?}) 不得被 interact_size 撑大"
        );
        assert!(
            spin_rect.top() >= row_rect.top() - 0.5
                && spin_rect.bottom() <= row_rect.bottom() + 0.5,
            "spinner ({spin_rect:?}) 必须严格落在 19px 状态栏行 ({row_rect:?}) 内"
        );
    }

    #[test]
    fn color_soft_preserves_hue_on_semi_transparent_colors() {
        let light_border = Palette::light().border;
        let softened = color_soft(light_border, 180);
        let [r, g, b, a] = softened.to_srgba_unmultiplied();
        assert_eq!(a, 180);
        assert!(
            (r as i16 - 118).abs() <= 3
                && (g as i16 - 136).abs() <= 3
                && (b as i16 - 168).abs() <= 3,
            "color_soft 不得把半透明色预乘暗灰放大，实际 unmultiplied=({r},{g},{b},{a})"
        );
    }
}
