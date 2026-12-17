use super::*;
use categories::{Impact, Node};

#[derive(Default)]
pub(super) struct State {
    closed: BTreeSet<String>,
    dialog: Option<Dialog>,
    error: String,
    focus: bool,
}
impl State {
    pub(super) fn modal(&self) -> bool {
        self.dialog.is_some()
    }
}
enum Dialog {
    Create(String, String),
    Rename(String, String),
    Move(String, String),
    Delete(String, Impact),
}
enum Action {
    Select(String),
    Open(Dialog),
    Remove(String),
    Drop(String, String),
}
struct Drag(String);

fn actions(ui: &mut Ui, n: &Node, locked: bool, out: &mut Option<Action>) {
    ui.set_min_width(130.);
    let id = &n.id;
    let action = if ui.button("新建子分类").clicked() {
        Action::Open(Dialog::Create(id.clone(), String::new()))
    } else if ui.button("重命名").clicked() {
        Action::Open(Dialog::Rename(id.clone(), n.name.clone()))
    } else if ui.button("移动到…").clicked() {
        Action::Open(Dialog::Move(id.clone(), n.parent.clone()))
    } else {
        ui.separator();
        if !ui
            .add_enabled(
                !locked,
                Button::new(RichText::new("删除分类").color(Color32::LIGHT_RED)),
            )
            .on_disabled_hover_text("导入结束后可删除")
            .clicked()
        {
            return;
        }
        Action::Remove(id.clone())
    };
    *out = Some(action);
    ui.close_menu();
}

fn drop_target(r: &Response, target: &str, tree: &Tree, out: &mut Option<Action>) {
    let Some(drag) = r.dnd_hover_payload::<Drag>() else {
        return;
    };
    let Some(n) = tree.node(&drag.0) else { return };
    let valid = tree.check(&n.id, target, &n.name).is_ok();
    r.ctx.layer_painter(r.layer_id).rect_stroke(
        r.rect,
        4.,
        Stroke::new(1.5_f32, if valid { TEAL } else { Color32::LIGHT_RED }),
        StrokeKind::Inside,
    );
    if r.dnd_release_payload::<Drag>().is_some() {
        *out = Some(Action::Drop(n.id.clone(), target.into()));
    }
}

impl App {
    fn updated_tree(&mut self, reveal: &str) -> anyhow::Result<()> {
        self.cats = Tree::load(&self.db)?;
        let mut current = reveal;
        for n in self.cats.rows.iter().rev() {
            if n.id == current {
                self.category_ui.closed.remove(&n.parent);
                current = &n.parent;
            }
        }
        self.dirty = true;
        Ok(())
    }
    fn delete_branch(&mut self, id: &str, impact: &Impact) -> anyhow::Result<()> {
        let protected = self.drag.targets(&self.importing);
        self.smart = Tree::delete(&mut self.db, id, &protected, impact)?;
        if impact.ids.contains(&self.filter.2)
            || self
                .active_smart
                .as_ref()
                .is_some_and(|k| impact.smart.contains(k))
        {
            self.active_smart = None;
            self.filter = defaults();
        }
        self.cat.retain(|k| !impact.ids.contains(k));
        self.category_ui.closed.retain(|k| !impact.ids.contains(k));
        self.updated_tree("")?;
        self.reload();
        self.note = format!(
            "已删除 {} 个分类、{} 个智能分类，原文件已保留",
            impact.ids.len(),
            impact.smart.len()
        );
        Ok(())
    }
    fn apply_dialog(&mut self, d: &Dialog) -> anyhow::Result<()> {
        let id = match d {
            Dialog::Create(parent, name) => {
                anyhow::ensure!(
                    parent.is_empty() || !name.contains('/'),
                    "请输入单个子分类名称"
                );
                Tree::create(&mut self.db, parent, name)?
            }
            Dialog::Rename(id, name) => {
                Tree::change(&mut self.db, id, &self.cats.node(id).unwrap().parent, name)?;
                id.clone()
            }
            Dialog::Move(id, parent) => {
                Tree::change(&mut self.db, id, parent, &self.cats.node(id).unwrap().name)?;
                id.clone()
            }
            Dialog::Delete(id, impact) => return self.delete_branch(id, impact),
        };
        self.updated_tree(&id)?;
        self.note = format!("分类已更新 · {}", self.cats.node(&id).unwrap().path);
        Ok(())
    }
    fn category_action(&mut self, action: Action) -> anyhow::Result<()> {
        let dialog = match action {
            Action::Select(id) => {
                self.select_category(Category::Virtual(id));
                return Ok(());
            }
            Action::Drop(id, parent) => return self.apply_dialog(&Dialog::Move(id, parent)),
            Action::Open(d) => d,
            Action::Remove(id) => {
                let impact =
                    self.cats
                        .impact(&self.db, &id, &self.drag.targets(&self.importing))?;
                if !impact.confirm() {
                    return self.delete_branch(&id, &impact);
                }
                Dialog::Delete(id, impact)
            }
        };
        self.category_ui.dialog = Some(dialog);
        self.category_ui.focus = true;
        self.category_ui.error.clear();
        Ok(())
    }
    pub(super) fn category_tree(&mut self, ui: &mut Ui) {
        let mut action = None;
        let root = ui
            .add_sized(
                [ui.available_width(), 22.],
                Label::new(RichText::new("虚拟分类").color(TEAL)),
            )
            .on_hover_text("拖到这里移至顶级");
        drop_target(&root, "", &self.cats, &mut action);
        let input = ui.add(
            TextEdit::singleline(&mut self.title)
                .hint_text(RichText::new("名称或父类/子类").color(theme::MUTED))
                .desired_width(ui.available_width()),
        );
        if ui.button("新建分类").clicked()
            || input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        {
            match self.apply_dialog(&Dialog::Create(String::new(), self.title.clone())) {
                Ok(()) => self.title.clear(),
                Err(e) => self.note = e.to_string(),
            }
        }
        if ui.checkbox(&mut self.filter.3, "包含子分类").changed() {
            self.dirty = true;
        }
        let mut locked: BTreeSet<_> = self
            .drag
            .targets(&self.importing)
            .into_iter()
            .map(String::from)
            .collect();
        for n in self.cats.rows.iter().rev() {
            if locked.contains(n.id.as_str()) {
                locked.insert(n.parent.clone());
            }
        }
        self.drag.scroll(ui);
        let mut skip = usize::MAX;
        for (i, n) in self.cats.rows.iter().enumerate() {
            if n.depth > skip {
                continue;
            }
            skip = usize::MAX;
            let children = self
                .cats
                .rows
                .get(i + 1)
                .is_some_and(|next| next.parent == n.id);
            let closed = self.category_ui.closed.contains(&n.id);
            if children && closed {
                skip = n.depth
            }
            let selected = self.smart_name().is_none() && self.filter.2 == n.id;
            let w = ui.available_width();
            let rect = Rect::from_min_size(ui.next_widget_position(), vec2(w, 26.));
            let hover = ui.rect_contains_pointer(rect);
            let row = ui.push_id(&n.id, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.;
                    ui.add_space((n.depth as f32 * 12.).min((w - 124.).max(0.)));
                    if children {
                        if ui
                            .add_sized(
                                [16., 24.],
                                Button::new(if closed { "▸" } else { "▾" }).frame(false),
                            )
                            .clicked()
                        {
                            if closed {
                                self.category_ui.closed.remove(&n.id);
                            } else {
                                self.category_ui.closed.insert(n.id.clone());
                            }
                        }
                    } else {
                        ui.add_space(18.)
                    }
                    let size = vec2((ui.available_width() - 52.).max(30.), 24.);
                    let r = ui
                        .allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Button::new(&n.name)
                                    .min_size(size)
                                    .truncate()
                                    .frame(false)
                                    .selected(selected)
                                    .sense(Sense::click_and_drag()),
                            )
                        })
                        .inner
                        .on_hover_text(&n.path);
                    if r.clicked() {
                        action = Some(Action::Select(n.id.clone()))
                    }
                    r.dnd_set_drag_payload(Drag(n.id.clone()));
                    drop_target(&r, &n.id, &self.cats, &mut action);
                    r.context_menu(|ui| {
                        actions(ui, n, locked.contains(n.id.as_str()), &mut action)
                    });
                    let symbol = |s: &str| {
                        Button::new(RichText::new(s).color(if hover {
                            TEAL
                        } else {
                            Color32::TRANSPARENT
                        }))
                        .frame(false)
                        .min_size(vec2(22., 22.))
                    };
                    if ui.add(symbol("+")).on_hover_text("新建子分类").clicked() {
                        action = Some(Action::Open(Dialog::Create(n.id.clone(), String::new())));
                    }
                    // Keep the menu ID stable while the pointer enters its popup.
                    menu::menu_custom_button(ui, symbol("…"), |ui| {
                        actions(ui, n, locked.contains(n.id.as_str()), &mut action)
                    });
                })
            });
            if self
                .drag
                .target(ui, &n.id, row.response.rect, children && closed)
            {
                self.category_ui.closed.remove(&n.id);
            }
        }
        if let Some(a) = action {
            if let Err(e) = self.category_action(a) {
                self.note = e.to_string()
            }
        }
    }
    pub(super) fn category_dialog(&mut self, ctx: &Context) {
        let Some(mut d) = self.category_ui.dialog.take() else {
            return;
        };
        let mut ok = false;
        let mut cancel = false;
        let response = Modal::new(Id::new("category-editor")).show(ctx, |ui| {
            ui.set_width(350.);
            let (id, title) = match &d {
                Dialog::Create(id, _) => (id, "新建子分类"),
                Dialog::Rename(id, _) => (id, "重命名分类"),
                Dialog::Move(id, _) => (id, "移动分类"),
                Dialog::Delete(id, _) => (id, "删除分类？"),
            };
            ui.heading(title);
            ui.colored_label(TEAL, &self.cats.node(id).unwrap().path);
            ui.separator();
            match &mut d {
                Dialog::Create(_, name) | Dialog::Rename(_, name) => {
                    let r = ui.add(
                        TextEdit::singleline(name)
                            .hint_text("分类名称")
                            .desired_width(f32::INFINITY),
                    );
                    if self.category_ui.focus {
                        r.request_focus();
                        self.category_ui.focus = false;
                    }
                    ok = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
                Dialog::Move(id, parent) => {
                    ui.label("选择目标父分类");
                    let excluded = self.cats.branch(id, true);
                    ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                        ui.selectable_value(parent, String::new(), "顶级");
                        for n in &self.cats.rows {
                            if !excluded.contains(&n.id) {
                                ui.selectable_value(parent, n.id.clone(), &n.path);
                            }
                        }
                    });
                }
                Dialog::Delete(_, impact) => {
                    ui.label(format!(
                        "将删除 {} 个分类（含下级），解除 {} 个素材的分类关联。",
                        impact.ids.len(),
                        impact.files
                    ));
                    if !impact.smart.is_empty() {
                        ui.label(format!("同时删除 {} 个智能分类", impact.smart.len()));
                        ScrollArea::vertical().max_height(140.).show(ui, |ui| {
                            for name in &impact.smart {
                                ui.label(name);
                            }
                        });
                    }
                    ui.label("保留原文件和其他分类关联。此操作不可撤销。");
                }
            }
            if !self.category_ui.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &self.category_ui.error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                cancel = ui.button("取消").clicked();
                ok |= if matches!(d, Dialog::Delete(..)) {
                    ui.button(RichText::new("确认删除").color(Color32::LIGHT_RED))
                } else {
                    ui.button("确定")
                }
                .clicked();
            });
        });
        if cancel || response.should_close() {
            return;
        }
        if ok {
            match self.apply_dialog(&d) {
                Ok(()) => return,
                Err(e) => self.category_ui.error = e.to_string(),
            }
        }
        self.category_ui.dialog = Some(d);
    }
}

#[test]
fn category_interactions() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "mb-tree-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&dir)?;
    let ctx = Context::default();
    theme::install(&ctx);
    let mut app = App::new(&ctx, dir.join("db"), dir.join("Cache"))?;
    while !matches!(
        app.rx.recv_timeout(Duration::from_secs(5))?,
        Update::Done(_)
    ) {}
    app.busy = false;
    let a = Tree::create(&mut app.db, "", "Alpha")?;
    let b = Tree::create(&mut app.db, "", "Beta")?;
    app.updated_tree("")?;
    let frame = |app: &mut App, events: Vec<Event>| {
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 600.))),
                events,
                ..Default::default()
            },
            |ctx| {
                SidePanel::left("tree")
                    .frame(theme::panel())
                    .exact_width(188.)
                    .show(ctx, |ui| app.category_tree(ui));
                app.category_dialog(ctx);
            },
        );
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5)),
                _ => None,
            })
            .collect::<Map<Pos2>>()
    };
    let click = |app: &mut App, pos: Pos2, button: PointerButton| {
        frame(app, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                app,
                vec![Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        frame(app, vec![])
    };
    frame(&mut app, vec![]);
    let labels = frame(&mut app, vec![]);
    let (from, to) = (labels["Alpha"], labels["Beta"]);
    let pointer = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(
        &mut app,
        vec![Event::PointerMoved(from), pointer(from, true)],
    );
    frame(&mut app, vec![Event::PointerMoved(to)]);
    frame(&mut app, vec![pointer(to, false)]);
    assert_eq!(app.cats.node(&a).unwrap().parent, b);
    let labels = frame(&mut app, vec![]);
    let popup = click(&mut app, labels["Alpha"], PointerButton::Secondary);
    assert!(popup.contains_key("新建子分类"), "{popup:?}");
    click(&mut app, popup["新建子分类"], PointerButton::Primary);
    assert!(app.category_ui.modal());
    let labels = frame(&mut app, vec![Event::Text("Child".into())]);
    click(&mut app, labels["确定"], PointerButton::Primary);
    assert!(app.cats.rows.iter().any(|n| n.path == "Beta/Alpha/Child"));
    let labels = frame(&mut app, vec![]);
    let hover = frame(&mut app, vec![Event::PointerMoved(labels["Child"])]);
    let menu = click(&mut app, hover["…"], PointerButton::Primary);
    assert!(menu.contains_key("重命名"), "{menu:?}");
    click(&mut app, menu["重命名"], PointerButton::Primary);
    assert!(matches!(app.category_ui.dialog, Some(Dialog::Rename(..))));
    let labels = frame(&mut app, vec![]);
    click(&mut app, labels["取消"], PointerButton::Primary);
    assert!(!app.category_ui.modal());
    app.importing = a.clone();
    assert!(app.category_action(Action::Remove(b.clone())).is_err());
    app.importing.clear();
    app.category_action(Action::Remove(a.clone()))?;
    let labels = frame(&mut app, vec![]);
    let labels = if labels.contains_key("取消") {
        labels
    } else {
        frame(&mut app, vec![])
    };
    click(&mut app, labels["取消"], PointerButton::Primary);
    assert_eq!(app.cats.rows.len(), 3);
    app.category_action(Action::Remove(a.clone()))?;
    frame(&mut app, vec![]);
    let labels = frame(&mut app, vec![]);
    click(&mut app, labels["确认删除"], PointerButton::Primary);
    assert_eq!(app.cats.rows.len(), 1);
    let mut filter = defaults();
    filter.2 = b.clone();
    app.smart.insert("only".into(), filter);
    app.pref("smart", save_json(&app.smart));
    app.select_category(Category::Smart("only".into()));
    app.category_action(Action::Remove(b))?;
    assert!(!app.category_ui.modal());
    assert!(app.cats.rows.is_empty() && app.smart.is_empty());
    assert_eq!(app.filter, defaults());
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn upgrade_restart_and_move() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "mb-upgrade-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&dir)?;
    let path = dir.join("library.sqlite");
    let file = dir.join("photo.png");
    std::fs::write(&file, b"test source")?;
    {
        let c = Connection::open(&path)?;
        c.execute_batch("CREATE TABLE prefs(k TEXT PRIMARY KEY,v TEXT);
        CREATE TABLE media(path TEXT PRIMARY KEY COLLATE NOCASE,kind TEXT,ver TEXT,stamp INTEGER,tags TEXT DEFAULT '',cats TEXT DEFAULT '',status INTEGER DEFAULT 0,hash TEXT);")?;
        c.execute("INSERT INTO media(path,kind,ver,stamp,tags,cats) VALUES(?,'图片','',1,'收藏','电影/科幻/远航,影片')",[file.to_string_lossy()])?;
        set(
            &c,
            "categories",
            r#"["电影","电影/科幻","电影/科幻/远航","影片","空分类"]"#,
        )?;
        set(
            &c,
            "smart",
            r##"{"高清":["#收藏","图片","电影/科幻",true,""]}"##,
        )?;
        set(&c, "last_category", r#"{"Virtual":"电影/科幻"}"#)?;
    }
    let ctx = Context::default();
    let open = || -> anyhow::Result<App> {
        let mut app = App::new(&ctx, path.clone(), dir.join("Cache"))?;
        while !matches!(
            app.rx.recv_timeout(Duration::from_secs(5))?,
            Update::Done(_)
        ) {}
        app.busy = false;
        app.reload();
        app.refresh();
        Ok(app)
    };
    let mut app = open()?;
    assert_eq!(app.ids, [0]);
    let id = app.filter.2.clone();
    assert_eq!(app.smart["高清"].2, id);
    let dest = app
        .cats
        .rows
        .iter()
        .find(|n| n.name == "空分类")
        .unwrap()
        .id
        .clone();
    app.apply_dialog(&Dialog::Move(id.clone(), dest))?;
    app.apply_dialog(&Dialog::Rename(id.clone(), "新名".into()))?;
    app.select_category(Category::Smart("高清".into()));
    drop(app);
    let mut app = open()?;
    assert_eq!(app.smart_name(), Some("高清"));
    assert_eq!(app.filter.2, id);
    assert_eq!(app.cats.node(&id).unwrap().path, "空分类/新名");
    assert_eq!(app.ids, [0]);
    assert_eq!(app.all[0].cats.len(), 2);
    app.category_action(Action::Remove(id))?;
    let d = app.category_ui.dialog.take().unwrap();
    app.apply_dialog(&d)?;
    drop(app);
    let app = open()?;
    assert!(app.smart.is_empty());
    assert_eq!(app.filter, defaults());
    assert_eq!(app.all[0].cats.len(), 1);
    assert_eq!(app.all[0].tags, "收藏");
    assert_eq!(std::fs::read(file)?, b"test source");
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
