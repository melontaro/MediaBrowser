use super::*;
use std::collections::VecDeque;

struct Payload {
    paths: Vec<String>,
    disk: bool,
    source: String,
    direct: usize,
}

struct Job {
    files: Vec<PathBuf>,
    target: String,
}

#[derive(Default)]
struct Picker {
    files: Vec<PathBuf>,
    target: Option<String>,
    name: String,
    error: String,
    closed: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct State {
    queue: VecDeque<Job>,
    recent: VecDeque<String>,
    pub(super) manual: bool,
    pub(super) resync: bool,
    picker: Option<Picker>,
    pointer: Option<Pos2>,
    external: usize,
    dropped: Vec<PathBuf>,
    previous: Option<(String, f64)>,
    hit: Option<String>,
    hover: Option<(String, f64)>,
    color: Option<Color32>,
    shift: bool,
    label: String,
}

// winit forwards the dropped paths without the Windows drop coordinates.
// Sample the screen cursor during hover and require the last painted target on release.
#[link(name = "user32")]
extern "system" {
    fn GetCursorPos(point: *mut windows_sys::Win32::Foundation::POINT) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
}
fn client_position(x: i32, y: i32, scale: f32, window: Rect) -> Option<Pos2> {
    let p = pos2(x as f32 / scale, y as f32 / scale);
    window.contains(p).then_some((p - window.min).to_pos2())
}
fn external_pointer(ctx: &Context) -> Option<Pos2> {
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return None;
    }
    client_position(
        p.x,
        p.y,
        ctx.pixels_per_point(),
        ctx.input(|i| i.viewport().inner_rect)?,
    )
}

impl State {
    pub(super) fn modal(&self) -> bool {
        self.picker.is_some()
    }
    pub(super) fn targets<'a>(&'a self, current: &'a str) -> Vec<&'a str> {
        std::iter::once(current)
            .chain(self.queue.iter().map(|j| j.target.as_str()))
            .filter(|s| !s.is_empty())
            .collect()
    }
    pub(super) fn enqueue(&mut self, files: Vec<PathBuf>, target: String) {
        self.queue.push_back(Job { files, target })
    }
    pub(super) fn waiting(&self) -> usize {
        self.queue.len()
    }
    pub(super) fn record(&mut self, msg: &str) {
        self.recent.push_front(msg.to_owned());
        self.recent.truncate(5);
    }
    pub(super) fn scroll(&self, ui: &Ui) {
        let Some(p) = self.pointer else { return };
        let clip = ui.clip_rect();
        if !clip.contains(p) {
            return;
        }
        let dy = if p.y < clip.top() + 34. {
            1.
        } else if p.y > clip.bottom() - 34. {
            -1.
        } else {
            return;
        };
        ui.scroll_with_delta_animation(
            vec2(0., dy * ui.input(|i| i.stable_dt.min(0.05)) * 360.),
            style::ScrollAnimation::none(),
        );
        ui.ctx().request_repaint();
    }
    pub(super) fn target(&mut self, ui: &Ui, id: &str, row: Rect, closed: bool) -> bool {
        let Some(pos) = self.pointer else {
            return false;
        };
        let rect = row.intersect(ui.clip_rect());
        if !rect.contains(pos) || ui.ctx().layer_id_at(pos) != Some(ui.layer_id()) {
            return false;
        }
        self.hit = Some(id.to_owned());
        if self.shift && DragAndDrop::payload::<Payload>(ui.ctx()).is_some_and(|p| p.source == id) {
            self.color = Some(Color32::LIGHT_RED);
            self.label = "来源和目标分类相同".into();
        }
        let color = self.color.unwrap_or(TEAL);
        ui.painter()
            .rect_filled(rect, 4., color.gamma_multiply(0.16));
        ui.painter()
            .rect_stroke(rect, 4., Stroke::new(1.6_f32, color), StrokeKind::Inside);
        let time = ui.input(|i| i.time);
        if !closed {
            self.hover = None;
            return false;
        }
        if !self.hover.as_ref().is_some_and(|(key, _)| key == id) {
            self.hover = Some((id.to_owned(), time));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(30));
        self.hover.as_ref().is_some_and(|(_, t)| time - t >= 0.6)
    }
    fn confirmed(&self, now: f64) -> Option<String> {
        let (prior, at) = self.previous.as_ref()?;
        self.hit
            .as_ref()
            .filter(|id| *id == prior && (0.0..=0.2).contains(&(now - at)))
            .cloned()
    }
}
impl App {
    pub(super) fn next_import(&mut self, ctx: &Context) {
        while !self.busy {
            let Some(job) = self.drag.queue.pop_front() else {
                break;
            };
            if !job.target.is_empty() && self.cats.node(&job.target).is_none() {
                self.note = "已跳过任务，目标分类已不存在".into();
                self.drag.record(&self.note);
                continue;
            }
            self.start_scan(ctx, job.files, job.target, true);
        }
    }
    pub(super) fn import_status(&mut self, ui: &mut Ui) {
        if !self.drag.manual && self.drag.queue.is_empty() && self.drag.recent.is_empty() {
            return;
        }
        let title = if self.drag.waiting() > 0 {
            format!("等待 {} 批 ▾", self.drag.waiting())
        } else {
            "导入记录 ▾".into()
        };
        let mut cancel = None;
        let name = |id: &str| self.cats.node(id).map_or("仅入库", |n| n.path.as_str());
        ui.menu_button(title, |ui| {
            ui.set_min_width(250.);
            if self.drag.manual {
                ui.colored_label(TEAL, format!("导入中 · {}", name(&self.importing)));
            }
            ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                for (i, j) in self.drag.queue.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("取消").clicked() {
                            cancel = Some(i);
                        }
                        ui.label(format!("{} · {} 项", name(&j.target), j.files.len()));
                    });
                }
                for entry in &self.drag.recent {
                    ui.label(entry);
                }
            });
        });
        if let Some(i) = cancel {
            self.drag.queue.remove(i);
            self.note = "已取消等待中的导入任务".into();
        }
    }

    pub(super) fn start_asset_drag(&self, ctx: &Context, m: &Item) {
        let disk = self.disk.is_some();
        let source = if disk || self.active_smart.is_some() || !self.playlist.is_empty() {
            String::new()
        } else {
            self.filter.2.clone()
        };
        let mut direct = 0;
        let mut paths = Vec::new();
        let mut add = |item: &Item| {
            if item.cats.contains(&source) {
                direct += 1;
            }
            paths.push(item.path.clone());
        };
        if self.selection.paths.contains(&m.path) {
            for &i in &self.ids {
                let item = &self.data()[i];
                if self.selection.paths.contains(&item.path) {
                    add(item)
                }
            }
        } else {
            add(m);
        }
        DragAndDrop::set_payload(
            ctx,
            Payload {
                paths,
                disk,
                source,
                direct,
            },
        );
    }

    pub(super) fn begin_asset_frame(&mut self, ctx: &Context) {
        self.begin_with_cursor(ctx, || {
            (external_pointer(ctx), unsafe { GetAsyncKeyState(0x10) } < 0)
        });
    }

    fn begin_with_cursor(&mut self, ctx: &Context, cursor: impl FnOnce() -> (Option<Pos2>, bool)) {
        let d = &mut self.drag;
        d.hit = None;
        d.pointer = None;
        d.label.clear();
        d.color = None;
        d.dropped = ctx
            .input_mut(|i| std::mem::take(&mut i.raw.dropped_files))
            .into_iter()
            .filter_map(|f| f.path)
            .collect();
        d.external = ctx
            .input(|i| i.raw.hovered_files.len())
            .max(d.dropped.len());
        if self.selection.modal() || self.category_ui.modal() || d.modal() {
            if !d.dropped.is_empty() {
                self.note = "请先关闭当前窗口再拖入文件".into();
            }
            d.dropped.clear();
            d.external = 0;
            d.previous = None;
            d.hover = None;
            return;
        }
        d.shift = ctx.input(|i| i.modifiers.shift);
        let (count, eligible, import) = if d.external > 0 {
            (d.pointer, d.shift) = cursor();
            if self.full.is_some() || self.settings {
                d.pointer = None;
            }
            ctx.request_repaint_after(Duration::from_millis(16));
            (d.external, 0, true)
        } else if let Some(p) = DragAndDrop::payload::<Payload>(ctx) {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                DragAndDrop::clear_payload(ctx);
                d.hover = None;
                return;
            }
            d.pointer = ctx.pointer_latest_pos();
            (p.paths.len(), p.direct, p.disk)
        } else {
            d.hover = None;
            d.previous = None;
            return;
        };
        if d.shift && eligible == 0 {
            d.label = "无法移动，请从素材直接所属的分类拖动".into();
            d.color = Some(Color32::LIGHT_RED);
        } else if d.shift {
            d.label = format!("移动 {eligible} 项");
            if count > eligible {
                d.label += &format!(" · 跳过 {} 项", count - eligible);
            }
            d.color = Some(Color32::from_rgb(105, 180, 255));
        } else {
            d.label = format!("{} {count} 项", if import { "导入" } else { "添加" });
            d.color = Some(Color32::from_rgb(96, 228, 155));
        }
    }

    pub(super) fn finish_asset_frame(&mut self, ctx: &Context) {
        let d = &mut self.drag;
        if d.hit.is_none() {
            d.hover = None;
        }
        if let (Some(p), Some(color)) = (d.pointer, d.color) {
            let text = match d.hit.as_ref().and_then(|id| self.cats.node(id)) {
                Some(n) => format!("{} · {}", d.label, n.path),
                None => d.label.clone(),
            };
            let painter =
                ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("asset-drop-tip")));
            let galley = painter.layout(text, FontId::proportional(14.), color, 300.);
            let mut rect = Rect::from_min_size(p + vec2(16., 18.), galley.size() + vec2(20., 12.));
            let screen = ctx.screen_rect();
            if rect.right() > screen.right() {
                rect = rect.translate(vec2(screen.right() - rect.right(), 0.));
            }
            if rect.bottom() > screen.bottom() {
                rect = rect.translate(vec2(0., -rect.height() - 32.));
            }
            painter.rect_filled(rect, 6., theme::CANVAS);
            painter.rect_stroke(rect, 6., Stroke::new(1_f32, color), StrokeKind::Inside);
            painter.galley(rect.min + vec2(10., 6.), galley, color);
        }
        let now = ctx.input(|i| i.time);
        if !d.dropped.is_empty() {
            let paths = std::mem::take(&mut d.dropped);
            let target = d.confirmed(now);
            d.previous = None;
            d.hover = None;
            if d.shift {
                self.note = d.label.clone();
            } else if let Some(id) = target {
                self.start_scan(ctx, paths, id, true);
            } else {
                d.picker = Some(Picker {
                    files: paths,
                    ..Default::default()
                });
            }
            return;
        }
        if d.external > 0 {
            d.previous = d.hit.clone().map(|id| (id, now));
            return;
        }
        d.previous = None;
        if ctx.input(|i| i.pointer.primary_released()) {
            if let (Some(target), Some(payload)) =
                (d.hit.clone(), DragAndDrop::take_payload::<Payload>(ctx))
            {
                let shift = d.shift;
                if let Err(e) = self.drop_assets(ctx, &payload, &target, shift) {
                    self.note = e.to_string();
                }
            }
        }
    }

    fn drop_assets(
        &mut self,
        ctx: &Context,
        p: &Payload,
        target: &str,
        shift: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !shift || (!p.source.is_empty() && p.direct > 0),
            "已跳过 {} 项，请进入素材直接所属的分类后再移动",
            p.paths.len()
        );
        anyhow::ensure!(
            !shift || p.source != target,
            "来源和目标分类相同，未移动素材"
        );
        if p.disk {
            self.start_scan(
                ctx,
                p.paths.iter().map(PathBuf::from).collect(),
                target.into(),
                true,
            );
            return Ok(());
        }
        let source = shift.then_some(p.source.as_str());
        let report = categories::assign(&mut self.db, &p.paths, source, target)?;
        if !report.changed.is_empty() {
            let update = |ids: &mut BTreeSet<String>| {
                ids.insert(target.to_owned());
                if let Some(from) = source {
                    ids.remove(from);
                }
            };
            for item in &mut self.all {
                if report.changed.contains(&item.path) {
                    update(&mut item.cats);
                }
            }
            if let Some(view) = &mut self.selected {
                if report.changed.contains(&view.m.path) {
                    update(&mut view.m.cats);
                    update(&mut self.cat);
                }
            }
            self.drag.resync |= self.busy;
            self.dirty = true;
        }
        self.note = format!(
            "已{} {} 项",
            if shift { "移动" } else { "添加" },
            report.changed.len()
        );
        if report.invalid > 0 {
            self.note += &format!(
                " · 跳过 {} 项（不直接属于当前分类或已移除）",
                report.invalid
            );
        }
        if report.duplicates > 0 {
            self.note += &format!(" · 跳过 {} 项（已在目标分类）", report.duplicates);
        }
        Ok(())
    }

    pub(super) fn import_dialog(&mut self, ctx: &Context) {
        let Some(mut picker) = self.drag.picker.take() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let response = Modal::new(Id::new("asset-import")).show(ctx, |ui| {
            ui.set_width(380.);
            ui.heading(format!("导入 {} 项", picker.files.len()));
            ui.label("请选择目标分类，或选择仅入库。");
            ui.separator();
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(226.)
                .show(ui, |ui| {
                    let mut skip = usize::MAX;
                    for (i, n) in self.cats.rows.iter().enumerate() {
                        if n.depth > skip {
                            continue;
                        }
                        skip = usize::MAX;
                        let has_children = self
                            .cats
                            .rows
                            .get(i + 1)
                            .is_some_and(|next| next.parent == n.id);
                        let closed = picker.closed.contains(&n.id);
                        if has_children && closed {
                            skip = n.depth;
                        }
                        ui.horizontal(|ui| {
                            ui.add_space((n.depth as f32 * 14.).min(180.));
                            if has_children {
                                if ui.small_button(if closed { "▸" } else { "▾" }).clicked() {
                                    if closed {
                                        picker.closed.remove(&n.id);
                                    } else {
                                        picker.closed.insert(n.id.clone());
                                    }
                                }
                            } else {
                                ui.add_space(24.);
                            }
                            if ui
                                .selectable_label(picker.target.as_ref() == Some(&n.id), &n.name)
                                .on_hover_text(&n.path)
                                .clicked()
                            {
                                picker.target = Some(n.id.clone());
                                picker.error.clear();
                            }
                        });
                    }
                    if self.cats.rows.is_empty() {
                        ui.label("还没有虚拟分类，可在下方新建。");
                    }
                });
            ui.separator();
            let parent = picker.target.clone().unwrap_or_default();
            let hint = if parent.is_empty() {
                "新建顶级分类"
            } else {
                "在所选分类下新建子分类"
            };
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut picker.name)
                        .desired_width(248.)
                        .hint_text(hint),
                );
                if ui.button("新建分类").clicked() {
                    match Tree::create(&mut self.db, &parent, &picker.name) {
                        Ok(id) => match Tree::load(&self.db) {
                            Ok(tree) => {
                                self.cats = tree;
                                picker.closed.remove(&parent);
                                picker.target = Some(id);
                                picker.name.clear();
                                picker.error.clear();
                            }
                            Err(e) => picker.error = e.to_string(),
                        },
                        Err(e) => picker.error = e.to_string(),
                    }
                }
            });
            ui.radio_value(
                &mut picker.target,
                Some(String::new()),
                "仅入库，不指定分类",
            );
            let selected = match picker.target.as_deref() {
                Some("") => "仅入库",
                Some(id) => self.cats.node(id).map_or("分类已失效", |n| n.path.as_str()),
                None => "尚未选择",
            };
            ui.add(Label::new(RichText::new(format!("目标 · {selected}")).color(TEAL)).truncate())
                .on_hover_text(selected);
            if !picker.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &picker.error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                cancel = ui.button("取消").clicked();
                confirm = ui
                    .add_enabled(picker.target.is_some(), Button::new("确认导入"))
                    .clicked();
            });
        });
        if cancel || response.should_close() {
            return;
        }
        if confirm {
            if let Some(target) = picker.target {
                self.start_scan(ctx, picker.files, target, true);
            }
        } else {
            self.drag.picker = Some(picker);
        }
    }
}

#[cfg(test)]
mod tests;
