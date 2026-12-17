use super::*;
use removal::{Action, Report};

#[derive(Default)]
pub(super) struct Selection {
    pub(super) paths: HashSet<String>,
    anchor: Option<String>,
    pending: Vec<Item>,
    task: Option<(Action, Receiver<anyhow::Result<Report>>)>,
    errors: Vec<String>,
}
impl Selection {
    pub(super) fn clear_paths(&mut self) {
        self.paths.clear();
        self.anchor = None;
    }
    pub(super) fn modal(&self) -> bool {
        !self.pending.is_empty() || self.task.is_some() || !self.errors.is_empty()
    }
    fn pick(&mut self, items: &[Item], ids: &[usize], path: &str, mods: Modifiers) {
        let position = |name: &str| ids.iter().position(|&i| items[i].path == name);
        if mods.shift {
            if let (Some(a), Some(b)) = (self.anchor.as_deref().and_then(position), position(path))
            {
                if !mods.ctrl {
                    self.paths.clear();
                }
                self.paths.extend(
                    ids[a.min(b)..=a.max(b)]
                        .iter()
                        .map(|&i| items[i].path.clone()),
                );
                return;
            }
        }
        self.anchor = Some(path.into());
        if !mods.ctrl {
            self.paths.clear();
        }
        if !self.paths.insert(path.into()) {
            self.paths.remove(path);
        }
    }
}
impl App {
    pub(super) fn retain_visible(&mut self) {
        let s = &mut self.selection;
        let items = self.disk.as_ref().unwrap_or(&self.all);
        if s.paths.is_empty() && s.anchor.is_none() {
            return;
        }
        let visible: HashSet<_> = self.ids.iter().map(|&i| items[i].path.as_str()).collect();
        s.paths.retain(|p| visible.contains(p.as_str()));
        if s.anchor
            .as_ref()
            .is_some_and(|p| !visible.contains(p.as_str()))
        {
            s.anchor = None;
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|v| !s.paths.contains(&v.m.path))
        {
            self.selected = None;
        }
    }
    pub(super) fn pick_item(&mut self, ctx: &Context, m: Item, open: bool) {
        {
            let mods = ctx.input(|i| i.modifiers);
            self.selection.pick(
                self.disk.as_ref().unwrap_or(&self.all),
                &self.ids,
                &m.path,
                mods,
            );
            if !self.selection.paths.contains(&m.path) {
                if self.selected.as_ref().is_some_and(|v| v.m.path == m.path) {
                    self.selected = None;
                }
                return;
            }
            if mods.ctrl || mods.shift {
                return;
            }
        }
        if open && matches!(m.kind.as_str(), "图片" | "Spine") {
            self.open_window(ctx, &m.path, || View::new(ctx, m.clone(), true));
        } else {
            self.activate(ctx, m, open);
        }
    }
    pub(super) fn selection_controls(&mut self, ui: &mut Ui) {
        let s = &mut self.selection;
        let items = self.disk.as_ref().unwrap_or(&self.all);
        let available = !self.drag.modal()
            && !self.category_ui.modal()
            && !s.modal()
            && !self.settings
            && self.browsing.is_none();
        let keyboard = available
            && !ui.ctx().wants_keyboard_input()
            && !ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Ime(_))));
        ui.horizontal_wrapped(|ui| {
            let can_select = available && s.paths.len() < self.ids.len();
            let select_all = ui
                .add_enabled(can_select, Button::new("全选"))
                .on_hover_text("全选当前筛选结果（Ctrl + A）")
                .clicked();
            if select_all
                || (can_select
                    && keyboard
                    && ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::A)))
            {
                s.paths = self.ids.iter().map(|&i| items[i].path.clone()).collect();
                s.anchor = self.ids.first().map(|&i| items[i].path.clone());
            }
            let enabled = self.disk.is_none() && available && !self.busy && !s.paths.is_empty();
            ui.colored_label(TEAL, format!("已选 {} 项", s.paths.len()));
            let click = self.disk.is_none()
                && ui
                    .add_enabled(enabled, Button::new("删除所选…"))
                    .on_hover_text("Delete")
                    .clicked();
            if enabled
                && (click
                    || keyboard && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete)))
            {
                s.pending = self
                    .ids
                    .iter()
                    .map(|&i| &self.all[i])
                    .filter(|m| s.paths.contains(&m.path))
                    .cloned()
                    .collect();
            }
            if ui
                .add_enabled(!s.paths.is_empty(), Button::new("取消选择").frame(false))
                .clicked()
            {
                s.paths.clear();
                s.anchor = None;
                self.selected = None;
            }
        });
    }
    pub(super) fn removal_dialog(&mut self, ctx: &Context) {
        if let Some((action, rx)) = &self.selection.task {
            let action = *action;
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("删除任务中断，请重新扫描"))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    Modal::new(Id::new("removing")).show(ctx, |ui| {
                        ui.spinner();
                        ui.label("正在处理所选素材…");
                    });
                    return;
                }
            };
            self.selection.task = None;
            self.busy = false;
            self.last = Instant::now();
            match result {
                Ok(report) => {
                    self.note = format!(
                        "已处理 {} 项，{} 个问题",
                        report.done.len(),
                        report.errors.len()
                    );
                    if action == Action::Recycle {
                        self.audio.forget_paths(&report.done);
                        self.windows
                            .retain(|(_, v)| !report.done.contains(&v.m.path));
                    }
                    self.selection.paths.retain(|p| !report.done.contains(p));
                    self.selection.errors = report.errors;
                }
                Err(e) => self.selection.errors.push(format!("{e:#}")),
            }
            self.lists = read(&self.db, "lists");
            self.reload();
            self.refresh();
        }
        let s = &mut self.selection;
        if !s.errors.is_empty() {
            let response = Modal::new(Id::new("removal-errors")).show(ctx, |ui| {
                ui.set_max_width(520.);
                ui.heading("部分操作未完成");
                ScrollArea::vertical().max_height(300.).show(ui, |ui| {
                    for message in &s.errors {
                        ui.label(message);
                    }
                });
                ui.button("关闭").clicked()
            });
            if response.inner || response.should_close() {
                s.errors.clear();
            }
            return;
        }
        if s.pending.is_empty() {
            return;
        }
        let mut action = None;
        let response = Modal::new(Id::new("remove-selection")).show(ctx, |ui| {
            ui.set_max_width(460.);
            ui.heading(format!("删除选中的 {} 个素材？", s.pending.len()));
            ScrollArea::vertical().max_height(146.).show_rows(
                ui,
                20.,
                s.pending.len(),
                |ui, range| {
                    for m in &s.pending[range] {
                        ui.add(Label::new(m.name()).truncate())
                            .on_hover_text(&m.path);
                    }
                },
            );
            ui.separator();
            ui.label("仅移除会保留源文件和歌单项，并清除库内的标签与分类。");
            ui.label("移入回收站会同时移除歌单项，并回收确认未共享的 Spine 图集和贴图。");
            ui.add_space(8.);
            ui.horizontal(|ui| {
                if ui.button("仅从素材库移除").clicked() {
                    action = Some(Action::Forget);
                }
                if ui
                    .button(RichText::new("移入回收站").color(Color32::LIGHT_RED))
                    .clicked()
                {
                    action = Some(Action::Recycle);
                }
                ui.button("取消").clicked()
            })
            .inner
        });
        if let Some(action) = action {
            let items = std::mem::take(&mut s.pending);
            let path = self.dbpath.clone();
            let (tx, rx) = mpsc::channel();
            self.busy = true;
            s.task = Some((action, rx));
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(removal::execute(&path, &items, action));
                ctx.request_repaint();
            });
        } else if response.inner || response.should_close() {
            s.pending.clear();
        }
    }
}

#[test]
fn selection_and_shortcuts() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("mb-selection-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let ctx = Context::default();
    let mut a = App::new(&ctx, dir.join("db"), dir.join("Cache"))?;
    while !matches!(a.rx.recv_timeout(Duration::from_secs(5))?, Update::Done(_)) {}
    a.busy = false;
    a.all = (0..10)
        .map(|i| Item {
            path: format!("{i}.png"),
            tags: if i < 3 { "keep".into() } else { String::new() },
            ..Default::default()
        })
        .collect();
    a.refresh();
    let s = &mut a.selection;
    s.pick(&a.all, &a.ids, "4.png", Modifiers::NONE);
    s.pick(&a.all, &a.ids, "1.png", Modifiers::SHIFT);
    assert_eq!(s.paths.len(), 4);
    s.pick(&a.all, &a.ids, "2.png", Modifiers::CTRL);
    assert!(!s.paths.contains("2.png"));
    s.pick(&a.all, &a.ids, "8.png", Modifiers::CTRL);
    assert_eq!(s.paths.len(), 4);
    let key = |a: &mut App, key: Key, modifiers: Modifiers, editing: bool| {
        let mut raw = RawInput {
            modifiers,
            ..Default::default()
        };
        raw.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        let _ = ctx.run(raw, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                if editing {
                    ui.text_edit_singleline(&mut a.tag).request_focus();
                }
                a.selection_controls(ui)
            });
            a.removal_dialog(ctx);
        });
    };
    key(&mut a, Key::A, Modifiers::CTRL, true);
    assert_eq!(a.selection.paths.len(), 4);
    ctx.memory_mut(|m| m.stop_text_input());
    key(&mut a, Key::A, Modifiers::CTRL, false);
    assert_eq!(a.selection.paths.len(), 10);
    a.filter.0 = "#keep".into();
    a.refresh();
    assert_eq!(a.selection.paths.len(), 3);
    a.selection.paths.clear();
    let mut pos = Pos2::ZERO;
    let _ = ctx.run(RawInput::default(), |ctx| {
        CentralPanel::default().show(ctx, |ui| {
            pos = ui.next_widget_position() + vec2(8., 8.);
            a.selection_controls(ui);
        });
    });
    for pressed in [true, false] {
        let input = RawInput {
            events: vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| a.selection_controls(ui));
        });
    }
    assert_eq!(a.selection.paths.len(), 3);
    assert!(a
        .ids
        .iter()
        .all(|&i| a.selection.paths.contains(&a.all[i].path)));
    key(&mut a, Key::Delete, Modifiers::NONE, true);
    assert!(a.selection.pending.is_empty());
    ctx.memory_mut(|m| m.stop_text_input());
    key(&mut a, Key::Delete, Modifiers::NONE, false);
    assert_eq!(a.selection.pending.len(), 3);
    key(&mut a, Key::Escape, Modifiers::NONE, false);
    assert!(a.selection.pending.is_empty());
    assert_eq!(a.selection.paths.len(), 3);
    a.disk = Some(vec![]);
    a.refresh();
    assert!(a.selection.paths.is_empty());
    drop(a);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
