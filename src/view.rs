use crate::{library::Item, media, spine::Player};
use eframe::egui::*;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
type Frames = Vec<(image::RgbaImage, u64)>;
pub struct View {
    pub metadata: Vec<String>,
    pub m: Item,
    zoom: f32,
    pan: Vec2,
    angle: i32,
    fit: bool,
    frames: Frames,
    tex: Option<TextureHandle>,
    idx: usize,
    next: Instant,
    play: bool,
    rx: mpsc::Receiver<anyhow::Result<Frames>>,
    spine: Option<Player>,
    error: String,
    wave: Option<mpsc::Receiver<Vec<f32>>>,
    levels: Vec<f32>,
}
impl View {
    #[cfg(feature = "acceptance")]
    pub fn check_animation(&mut self, hold: bool) -> bool {
        if let Some(p) = &mut self.spine {
            self.zoom = if hold { 1.2 } else { 0.9 };
            p.hold(hold);
            true
        } else {
            false
        }
    }

    pub fn new(ctx: &Context, m: Item, auto: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut spine = None;
        let mut error = String::new();
        let mut wave = None;
        let mut metadata = Vec::new();
        if m.kind == "Spine" {
            if auto {
                match Player::load(ctx, m.path.as_ref()) {
                    Ok(p) => spine = Some(p),
                    Err(e) => error = format!("{e:#}"),
                }
            } else {
                error = "单击播放预览".into()
            }
        } else {
            if m.kind == "音频" {
                use lofty::{file::TaggedFileExt, tag::Accessor};
                if let Ok(tags) = lofty::read_from_path(&m.path) {
                    if let Some(t) = tags.primary_tag().or_else(|| tags.first_tag()) {
                        for (label, val) in [
                            ("曲名", t.title()),
                            ("艺术家", t.artist()),
                            ("专辑", t.album()),
                        ] {
                            if let Some(text) = val {
                                metadata.push(format!("{label} · {text}"));
                            }
                        }
                    }
                }
                wave = Some(media::wave(m.path.clone()))
            }
            let c = ctx.clone();
            let i = m.clone();
            std::thread::spawn(move || {
                let result = std::panic::catch_unwind(|| media::preview(&i))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("解码异常，请检查文件是否完整")));
                let _ = tx.send(result);
                c.request_repaint();
            });
        }
        Self {
            metadata,
            m,
            zoom: 1.,
            pan: Vec2::ZERO,
            angle: 0,
            fit: true,
            frames: vec![],
            tex: None,
            idx: 0,
            next: Instant::now(),
            play: auto,
            rx,
            spine,
            error,
            wave,
            levels: vec![],
        }
    }
    fn step(&mut self, k: isize) {
        self.idx = (self.idx as isize + k).rem_euclid(self.frames.len() as _) as _;
        self.tex = None;
    }
    pub fn ui(&mut self, ui: &mut Ui, full: bool) {
        if let Ok(result) = self.rx.try_recv() {
            match result {
                Ok(f) => self.frames = f,
                Err(e) => self.error = e.to_string(),
            }
        }
        if let Some(rx) = &self.wave {
            while let Ok(w) = rx.try_recv() {
                self.levels = w
            }
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
            for (i, &h) in self.levels.iter().enumerate() {
                let c = pos2(r.left() + r.width() * i as f32 / 180., r.center().y);
                let d = vec2(0., (h * 26.).max(1.));
                ui.painter().line_segment(
                    [c - d, c + d],
                    Stroke::new(1.4f32, Color32::from_rgb(77, 211, 183)),
                );
            }
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        if !self.error.is_empty() {
            ui.centered_and_justified(|ui| {
                if self.error == "单击播放预览" {
                    if ui.button(&self.error).clicked() {
                        *self = Self::new(ui.ctx(), self.m.clone(), true)
                    }
                } else {
                    ui.label(&self.error);
                }
            });
            return;
        }
        if full {
            ui.horizontal_wrapped(|ui| {
                if ui.button("−").clicked() {
                    self.zoom *= 0.8
                }
                ui.label(format!("{:.0}%", self.zoom * 100.));
                if ui.button("＋").clicked() {
                    self.zoom *= 1.25
                }
                if ui.button("适应").clicked() {
                    self.fit = true;
                    self.zoom = 1.;
                    self.pan = Vec2::ZERO
                }
                if self.spine.is_none() {
                    if ui.button("原始尺寸").clicked() {
                        self.fit = false;
                        self.zoom = 1.;
                        self.pan = Vec2::ZERO
                    }
                    if ui.button("旋转").clicked() {
                        self.angle = (self.angle + 1) % 4
                    }
                }
            });
        }
        self.zoom = self.zoom.clamp(0.01, 64.);
        if let Some(p) = &mut self.spine {
            p.ui(ui, self.zoom);
            return;
        }
        if self.frames.is_empty() {
            ui.spinner();
            return;
        }
        if self.frames.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                if ui.button("前帧").clicked() {
                    self.play = false;
                    self.step(-1)
                }
                if ui.button(if self.play { "暂停" } else { "播放" }).clicked() {
                    self.play = !self.play
                }
                if ui.button("后帧").clicked() {
                    self.play = false;
                    self.step(1)
                }
                ui.label(format!("{} / {}", self.idx + 1, self.frames.len()));
            });
            if self.play && self.tex.is_some() && Instant::now() >= self.next {
                self.step(1)
            }
        }
        if self.tex.is_none() {
            self.tex = Some(media::upload(ui.ctx(), &self.frames[self.idx].0));
            self.next = Instant::now() + Duration::from_millis(self.frames[self.idx].1)
        }
        if self.play && self.frames.len() > 1 {
            ui.ctx()
                .request_repaint_after(self.next.saturating_duration_since(Instant::now()))
        }
        let tex = self.tex.as_ref().unwrap();
        let (r, response) =
            ui.allocate_exact_size(ui.available_size().max(Vec2::splat(1.)), Sense::drag());
        if response.hovered() {
            self.zoom *= ui.input(|i| (i.smooth_scroll_delta.y * 0.002).exp());
        }
        self.pan += response.drag_delta();
        let size = tex.size_vec2();
        let extent = if self.angle % 2 == 0 { size } else { size.yx() };
        let k = if self.fit {
            (r.width() / extent.x).min(r.height() / extent.y)
        } else {
            1. / ui.ctx().pixels_per_point()
        } * self.zoom;
        let center = r.center() + self.pan;
        let rect = Rect::from_center_size(center, size * k);
        let painter = ui.painter_at(r);
        let area = Rect::from_center_size(center, extent * k).intersect(r);
        if area.is_positive() {
            painter.rect_filled(area, 0., Color32::from_gray(45));
            for x in 0..(area.width() / 18.).ceil() as i32 {
                for y in 0..(area.height() / 18.).ceil() as i32 {
                    if (x + y) % 2 == 0 {
                        painter.rect_filled(
                            Rect::from_min_size(
                                area.min + vec2(x as f32, y as f32) * 18.,
                                Vec2::splat(18.),
                            )
                            .intersect(area),
                            0.,
                            Color32::from_gray(54),
                        );
                    }
                }
            }
        }
        ui.set_clip_rect(ui.clip_rect().intersect(r));
        Image::new(tex)
            .rotate(
                self.angle as f32 * std::f32::consts::FRAC_PI_2,
                Vec2::splat(0.5),
            )
            .paint_at(ui, rect);
    }
}
