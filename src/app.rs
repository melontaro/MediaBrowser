use crate::{
    library::*,
    media::{self, Audio},
    view::View,
};
use categories::{Category, Filter, Tree};
use eframe::egui::*;
use rusqlite::Connection;
mod asset_drag;
mod category_ui;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
type Map<T> = BTreeMap<String, T>;
use crate::theme::{self, TEAL};
#[cfg(feature = "acceptance")]
mod acceptance;
mod selection;
pub struct App {
    #[cfg(feature = "acceptance")]
    trace: Option<acceptance::Trace>,
    watch: crate::watch::Changes,
    db: Connection,
    dbpath: PathBuf,
    cache: PathBuf,
    all: Vec<Item>,
    disk: Option<Vec<Item>>,
    browsing: Option<Receiver<Vec<Item>>>,
    ids: Vec<usize>,
    filter: Filter,
    mode: usize,
    reverse: bool,
    cats: Tree,
    category_ui: category_ui::State,
    importing: String,
    drag: asset_drag::State,
    smart: Map<Filter>,
    active_smart: Option<String>,
    lists: Map<Vec<String>>,
    playlist: String,
    title: String,
    note: String,
    selected: Option<View>,
    selection: selection::Selection,
    full: Option<View>,
    windows: Vec<(u64, View)>,
    serial: u64,
    audio: Audio,
    thumbs: lru::LruCache<String, Option<TextureHandle>>,
    pending: HashSet<String>,
    thumb_tx: Sender<(String, Option<image::RgbaImage>)>,
    thumb_rx: Receiver<(String, Option<image::RgbaImage>)>,
    tx: Sender<Update>,
    rx: Receiver<Update>,
    busy: bool,
    last: Instant,
    dirty: bool,
    idle: usize,
    left: bool,
    right: bool,
    bar: bool,
    grid: bool,
    auto: [bool; 3],
    slide: bool,
    timer: Instant,
    tag: String,
    cat: BTreeSet<String>,
    settings: bool,
    old_root: String,
}
fn read<T: serde::de::DeserializeOwned + Default>(db: &Connection, k: &str) -> T {
    serde_json::from_str(&get(db, k)).unwrap_or_default()
}
fn save_json(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap()
}
fn defaults() -> Filter {
    ("".into(), "".into(), "".into(), true, "".into())
}
impl App {
    pub fn new(ctx: &Context, dbpath: PathBuf, cache: PathBuf) -> anyhow::Result<Self> {
        let db = db(&dbpath)?;
        let cache_dir = cache.clone();
        std::thread::spawn(move || {
            let _ = media::trim_cache(&cache_dir, 1024 * 1024 * 1024);
        });
        let all = load(&db)?;
        let (tx, rx) = mpsc::channel();
        let (thumb_tx, thumb_rx) = mpsc::channel();
        let (left, right, bar, grid, auto) = serde_json::from_str(&get(&db, "layout")).unwrap_or((
            true,
            true,
            true,
            true,
            [true, true, false],
        ));
        let mut a = Self {
            #[cfg(feature = "acceptance")]
            trace: acceptance::Trace::create(&dbpath),
            cats: Tree::load(&db)?,
            category_ui: Default::default(),
            importing: String::new(),
            drag: Default::default(),
            smart: read(&db, "smart"),
            active_smart: None,
            lists: read(&db, "lists"),
            playlist: String::new(),
            watch: crate::watch::Changes::new(&db, ctx, &dbpath, &cache),
            db,
            dbpath,
            cache,
            all,
            disk: None,
            browsing: None,
            ids: vec![],
            filter: defaults(),
            mode: 0,
            reverse: false,
            title: String::new(),
            note: "就绪".into(),
            selected: None,
            selection: Default::default(),
            full: None,
            windows: vec![],
            serial: 0,
            audio: Audio::default(),
            thumbs: lru::LruCache::new(144.try_into().unwrap()),
            pending: Default::default(),
            thumb_tx,
            thumb_rx,
            tx,
            rx,
            busy: false,
            last: Instant::now(),
            dirty: true,
            idle: 0,
            left,
            right,
            bar,
            grid,
            auto,
            slide: false,
            timer: Instant::now(),
            tag: String::new(),
            cat: Default::default(),
            settings: false,
            old_root: String::new(),
        };
        if let Some(category) = read::<Option<Category>>(&a.db, "last_category") {
            if !a.apply_category(&category) {
                a.clear_category();
            }
        }
        a.refresh();
        a.run(ctx, vec![], false);
        Ok(a)
    }
    fn pref(&mut self, k: &str, v: String) {
        if let Err(e) = set(&self.db, k, &v) {
            self.note = e.to_string()
        }
    }
    fn apply_category(&mut self, category: &Category) -> bool {
        match category {
            Category::Virtual(path) => {
                if self.cats.node(path).is_none() {
                    return false;
                }
                self.browsing = None;
                if self.disk.take().is_some() {
                    self.selection.clear_paths();
                    self.selected = None;
                }
                self.playlist.clear();
                self.mode = 0;
                self.active_smart = None;
                self.filter.2.clone_from(path);
            }
            Category::Smart(name) => {
                let Some(filter) = self.smart.get(name).cloned() else {
                    return false;
                };
                self.reset();
                self.filter = filter;
                self.active_smart = Some(name.clone());
            }
        }
        self.dirty = true;
        true
    }
    fn select_category(&mut self, category: Category) {
        if self.apply_category(&category) {
            self.pref("last_category", save_json(&category));
        }
    }
    fn clear_category(&mut self) {
        self.active_smart = None;
        self.filter = defaults();
        self.dirty = true;
        self.pref("last_category", "null".into());
    }
    fn select_mode(&mut self, mode: usize) {
        self.reset();
        self.mode = mode;
        if mode == 0 {
            self.clear_category();
        }
    }
    fn smart_name(&self) -> Option<&str> {
        self.active_smart
            .as_deref()
            .filter(|name| self.smart.get(*name) == Some(&self.filter))
    }
    fn import(&mut self, ctx: &Context, roots: Vec<PathBuf>) {
        if !self.busy {
            let category = std::mem::take(&mut self.filter.2);
            let include_children = self.filter.3;
            self.reset();
            self.filter.2 = category;
            self.filter.3 = include_children;
        }
        self.start_scan(ctx, roots, self.filter.2.clone(), true);
    }
    fn run(&mut self, ctx: &Context, roots: Vec<PathBuf>, browse: bool) {
        if browse {
            let (tx, rx) = mpsc::channel();
            self.browsing = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(scan(&roots[0]));
                ctx.request_repaint();
            });
            return;
        }
        self.start_scan(ctx, roots, String::new(), false);
    }
    fn start_scan(&mut self, ctx: &Context, roots: Vec<PathBuf>, category: String, manual: bool) {
        if self.busy {
            if manual && !roots.is_empty() {
                self.drag.enqueue(roots, category);
                self.note = format!("已加入队列，等待 {} 批", self.drag.waiting());
            } else {
                self.note = "扫描进行中，请完成后再试".into();
            }
            return;
        }
        self.drag.manual = manual;
        self.importing = category.clone();
        self.busy = true;
        self.note = "正在扫描…".into();
        let tx = self.tx.clone();
        let path = self.dbpath.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = sync_into(&path, roots, &tx, &category, manual);
            let _ = tx.send(Update::Done(
                r.unwrap_or_else(|e| format!("扫描失败 · {e}")),
            ));
            ctx.request_repaint();
        });
    }
    fn poll_scan(&mut self, ctx: &Context) {
        while let Ok(u) = self.rx.try_recv() {
            match u {
                Update::Refresh(items) => {
                    self.all = if self.drag.resync {
                        load(&self.db).unwrap_or(items)
                    } else {
                        items
                    };
                    // A queued scan snapshot may predate a category deletion.
                    let valid: BTreeSet<_> = self.cats.rows.iter().map(|n| &n.id).collect();
                    for m in &mut self.all {
                        m.cats.retain(|id| valid.contains(id));
                    }
                    self.idle = 0;
                    if self.disk.is_none() {
                        if let Some(v) = &mut self.selected {
                            if let Some(m) = self.all.iter().find(|m| m.path == v.m.path) {
                                self.cat.extend(m.cats.difference(&v.m.cats).cloned());
                                for id in v.m.cats.difference(&m.cats) {
                                    self.cat.remove(id);
                                }
                                if m.stamp != v.m.stamp || m.status != v.m.status {
                                    *v = View::new(
                                        ctx,
                                        m.clone(),
                                        self.auto[usize::from(m.kind == "Spine")],
                                    );
                                } else {
                                    v.m = m.clone()
                                }
                            } else {
                                self.selected = None
                            }
                        }
                    }
                    self.dirty = true;
                }
                Update::Done(msg) => {
                    self.drag.resync = false;
                    if self.drag.manual {
                        let name = self
                            .cats
                            .node(&self.importing)
                            .map_or("仅入库", |n| n.path.as_str());
                        self.drag.record(&format!("{name} · {msg}"));
                        self.drag.manual = false;
                    }
                    self.last = Instant::now();
                    self.importing.clear();
                    self.busy = false;
                    self.note = msg;
                    self.lists = read(&self.db, "lists");
                    if !self.playlist.is_empty() {
                        if !self.lists.contains_key(&self.playlist) {
                            self.playlist.clear();
                        }
                        self.dirty = true;
                    }
                }
            }
        }
        self.next_import(ctx);
    }
    fn data(&self) -> &[Item] {
        self.disk.as_ref().unwrap_or(&self.all)
    }
    fn refresh(&mut self) {
        let (q, k, c, s, v) = &self.filter;
        let branch = self.cats.branch(c, *s);
        let mut rows: Vec<usize> = self
            .data()
            .iter()
            .enumerate()
            .filter(|(_, m)| match self.mode {
                1 => m.dup,
                2 => m.status != 0,
                3 => m.cats.is_empty(),
                _ => true,
            })
            .filter(|(_, m)| m.matches(q, k, &branch, v))
            .map(|(i, _)| i)
            .collect();
        if !self.playlist.is_empty() {
            let order: Map<_> = self.lists[&self.playlist]
                .iter()
                .enumerate()
                .map(|(i, x)| (x.clone(), i))
                .collect();
            rows.retain(|&i| order.contains_key(&self.data()[i].path));
            rows.sort_by_key(|&i| order[&self.data()[i].path]);
        }
        if self.reverse {
            rows.reverse()
        }
        self.ids = rows;
        self.retain_visible();
        self.dirty = false;
    }
    fn reload(&mut self) {
        match load(&self.db) {
            Ok(v) => {
                if let Some(view) = &mut self.selected {
                    if let Some(m) = v.iter().find(|x| x.path == view.m.path) {
                        view.m = m.clone()
                    } else if self.disk.is_none() {
                        self.selected = None;
                    }
                }
                self.all = v;
                self.dirty = true;
                self.idle = 0
            }
            Err(e) => self.note = e.to_string(),
        }
    }
    fn reset(&mut self) {
        if self.disk.is_some() {
            self.selection.clear_paths();
            self.selected = None;
        }
        self.browsing = None;
        self.disk = None;
        self.mode = 0;
        self.active_smart = None;
        self.filter = defaults();
        self.playlist.clear();
        self.dirty = true;
    }
    fn open_window(&mut self, ctx: &Context, path: &str, create: impl FnOnce() -> View) {
        if let Some((id, _)) = self.windows.iter().find(|(_, v)| v.m.path == path) {
            let viewport = ViewportId::from_hash_of(*id);
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
            return;
        }
        self.serial += 1;
        self.windows.push((self.serial, create()));
    }

    fn exit_full_view(&mut self, ctx: &Context, pop: bool) {
        self.slide = false;
        if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false))
        }
        if let Some(view) = self.full.take().filter(|_| pop) {
            let path = view.m.path.clone();
            self.open_window(ctx, &path, || view);
        }
    }

    fn activate(&mut self, ctx: &Context, m: Item, open: bool) {
        if m.kind == "音频" && open {
            let q = self
                .ids
                .iter()
                .map(|&i| &self.data()[i])
                .filter(|x| x.kind == "音频" && x.status == 0)
                .map(|x| x.path.clone())
                .collect();
            if m.status == 0 {
                self.audio.start(q, &m.path);
                self.bar = true
            }
        } else if open {
            self.full = Some(View::new(ctx, m, true));
            self.timer = Instant::now();
            return;
        }
        if !open && m.kind == "音频" && self.auto[2] {
            self.activate(ctx, m, true);
            return;
        }
        self.tag = m.tags.clone();
        self.cat = m.cats.clone();
        let auto = self.auto[usize::from(m.kind == "Spine")];
        self.selected = Some(View::new(ctx, m, auto));
    }
    fn nav(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.heading("媒体库");
        for (i, label) in ["全部素材", "重复素材", "失效素材", "未分类"]
            .iter()
            .enumerate()
        {
            if ui
                .add_sized(
                    [ui.available_width(), 33.],
                    SelectableLabel::new(
                        self.disk.is_none()
                            && self.mode == i
                            && self.smart_name().is_none()
                            && self.filter.2.is_empty()
                            && self.playlist.is_empty(),
                        *label,
                    ),
                )
                .clicked()
            {
                self.select_mode(i);
            }
        }
        ui.separator();
        ui.colored_label(TEAL, "导入与浏览");
        for (i, label) in ["导入文件…", "导入文件夹…", "监听文件夹…", "浏览磁盘…"]
            .iter()
            .enumerate()
        {
            if ui
                .add_enabled(i != 2 || !self.busy, Button::new(*label).frame(false))
                .clicked()
            {
                let f = rfd::FileDialog::new();
                let paths = if i == 0 {
                    f.pick_files()
                } else {
                    f.pick_folder().map(|p| vec![p])
                };
                if let Some(v) = paths {
                    if i < 2 {
                        self.import(&ctx, v);
                        continue;
                    }
                    if i == 2 {
                        let _ = self.db.execute(
                            "INSERT OR IGNORE INTO roots VALUES(?)",
                            [v[0].to_string_lossy()],
                        );
                    }
                    self.reset();
                    if i == 2 {
                        self.watch =
                            crate::watch::Changes::new(&self.db, &ctx, &self.dbpath, &self.cache);
                    }
                    self.run(&ctx, v, i == 3);
                }
            }
        }
        ui.separator();
        if self.mode == 2 && ui.button("批量更换根目录…").clicked() {
            self.settings = true;
        }
        self.category_tree(ui);
        ui.separator();
        ui.colored_label(TEAL, "智能分类");
        if ui.button("用上方名称保存筛选").clicked() && !self.title.trim().is_empty() {
            self.smart
                .insert(std::mem::take(&mut self.title), self.filter.clone());
            self.pref("smart", save_json(&self.smart));
        }
        for n in self.smart.keys().cloned().collect::<Vec<_>>() {
            if ui
                .selectable_label(self.smart_name() == Some(n.as_str()), &n)
                .clicked()
            {
                self.select_category(Category::Smart(n));
            }
        }
        ui.separator();
        ui.colored_label(TEAL, "播放列表");
        if ui.button("用上方名称创建列表").clicked() && !self.title.trim().is_empty() {
            self.lists
                .entry(std::mem::take(&mut self.title))
                .or_default();
            self.pref("lists", save_json(&self.lists))
        }
        for n in self.lists.keys().cloned().collect::<Vec<_>>() {
            if ui.selectable_label(n == self.playlist, &n).clicked() {
                self.reset();
                self.playlist = n
            }
        }
    }
    fn detail(&mut self, ui: &mut Ui) {
        let Some(v) = &mut self.selected else {
            ui.heading("素材详情");
            ui.separator();
            ui.add_space(52.);
            ui.vertical_centered(|ui| {
                ui.label("尚未选择素材");
                ui.colored_label(theme::MUTED, "单击素材查看预览和属性");
            });
            return;
        };
        let m = v.m.clone();
        ui.add_space(8.);
        ui.add(Label::new(RichText::new(m.name()).heading()).truncate())
            .on_hover_text(m.name());
        ui.colored_label(theme::MUTED, format!("{}  {}", m.kind, m.ver));
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), ui.available_height().min(330.)),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                v.ui(ui, false);
            },
        );
        ui.add_space(8.);
        ui.label(&m.path);
        if m.kind == "音频" {
            for label in &v.metadata {
                ui.label(label);
            }
        }
        if ui
            .button(if m.kind == "音频" {
                "播放音频"
            } else {
                "打开放大视图"
            })
            .clicked()
        {
            self.activate(ui.ctx(), m.clone(), true)
        }
        if self.disk.is_some() {
            if ui.button("加入媒体库").clicked() {
                self.start_scan(ui.ctx(), vec![PathBuf::from(m.path)], String::new(), true)
            }
            return;
        }
        if m.status != 0 {
            ui.colored_label(
                Color32::LIGHT_RED,
                if m.status == 2 {
                    "设备离线"
                } else {
                    "文件丢失"
                },
            );
            ui.colored_label(theme::MUTED, "选择已入库文件会合并双方的标签和分类。");
            if ui
                .add_enabled(!self.busy, Button::new("重新定位…"))
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    if let Some(x) = inspect(&path) {
                        match relink(&mut self.db, &m, &x) {
                            Ok(()) => {
                                self.selected = None;
                                self.lists = read(&self.db, "lists");
                                self.reload();
                                self.run(ui.ctx(), vec![path], false)
                            }
                            Err(e) => self.note = e.to_string(),
                        }
                    }
                }
            }
            if ui
                .add_enabled(!self.busy, Button::new("仅移除此失效记录"))
                .clicked()
            {
                let _ = self
                    .db
                    .execute("DELETE FROM media WHERE path=? AND status<>0", [m.path]);
                self.selected = None;
                self.reload()
            }
            return;
        }
        ui.separator();
        ui.label("标签 · 逗号分隔");
        ui.text_edit_singleline(&mut self.tag);
        ui.label("所属分类");
        for n in &self.cats.rows {
            let mut on = self.cat.contains(&n.id);
            if ui.checkbox(&mut on, &n.path).changed() {
                if on {
                    self.cat.insert(n.id.clone());
                } else {
                    self.cat.remove(&n.id);
                }
            }
        }
        if ui.button("保存分类与标签").clicked() {
            self.tag = self
                .tag
                .split([',', '，'])
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(",");
            match save_details(&mut self.db, &m.path, &self.tag, &self.cat) {
                Ok(_) => {
                    self.note = "已保存".into();
                    self.reload()
                }
                Err(e) => self.note = e.to_string(),
            }
        }
        if m.kind == "音频" {
            for n in self.lists.keys().cloned().collect::<Vec<_>>() {
                let q = self.lists.get_mut(&n).unwrap();
                let mut has = q.contains(&m.path);
                if ui.checkbox(&mut has, format!("歌单 · {n}")).changed() {
                    if has {
                        q.push(m.path.clone())
                    } else {
                        q.retain(|p| p != &m.path)
                    }
                    self.pref("lists", save_json(&self.lists));
                    self.dirty = true;
                }
            }
        }
    }
    fn request(&mut self, ctx: &Context, m: &Item) {
        let key = m.key();
        if self.pending.len() >= 4
            || self.thumbs.contains(&key)
            || !self.pending.insert(key.clone())
        {
            return;
        }
        let tx = self.thumb_tx.clone();
        let dir = self.cache.clone();
        let m = m.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let im = std::panic::catch_unwind(|| media::thumb(&dir, &m))
                .ok()
                .and_then(Result::ok);
            let _ = tx.send((key, im));
            ctx.request_repaint();
        });
    }
    fn browser(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(if !self.playlist.is_empty() {
                self.playlist.as_str()
            } else if self.disk.is_some() {
                "磁盘浏览"
            } else if let Some(name) = self.smart_name() {
                name
            } else if !self.filter.2.is_empty() {
                self.cats
                    .node(&self.filter.2)
                    .map_or("全部素材", |n| n.path.as_str())
            } else {
                ["全部素材", "重复素材", "失效素材", "未分类"][self.mode]
            });
            ui.colored_label(theme::MUTED, format!("{} 项", self.ids.len()));
        });
        ui.horizontal_wrapped(|ui| {
            for k in ["", "图片", "音频", "Spine"] {
                if ui
                    .selectable_label(self.filter.1 == k, if k.is_empty() { "全部" } else { k })
                    .clicked()
                {
                    self.filter.1 = k.into();
                    self.dirty = true
                }
            }
            ComboBox::from_id_salt("version")
                .selected_text(if self.filter.4.is_empty() {
                    "版本"
                } else {
                    &self.filter.4
                })
                .show_ui(ui, |ui| {
                    for v in ["", "3.8", "4.0", "4.1", "4.2"] {
                        if ui
                            .selectable_value(
                                &mut self.filter.4,
                                v.into(),
                                if v.is_empty() { "不限" } else { v },
                            )
                            .changed()
                        {
                            self.dirty = true
                        }
                    }
                });
            if ui
                .button(if self.reverse { "倒序" } else { "正序" })
                .clicked()
            {
                self.reverse = !self.reverse;
                self.dirty = true
            }
            if ui.button(if self.grid { "列表" } else { "网格" }).clicked() {
                self.grid = !self.grid
            }
        });
        ui.separator();
        if self.dirty {
            self.refresh()
        }
        self.selection_controls(ui);
        if self.ids.is_empty() {
            ui.add_space((ui.available_height() - 210.).max(0.) * 0.44);
            ui.vertical_centered(|ui| {
                theme::mark(ui, 54.);
                ui.add_space(8.);
                ui.heading(
                    if self.all.is_empty() && self.disk.is_none() && self.mode == 0 {
                        "把素材拖到这里"
                    } else {
                        "没有匹配的素材"
                    },
                );
                ui.colored_label(theme::MUTED, "支持图片、音频和 Spine 动画");
                ui.add_space(12.);
                if ui
                    .add(
                        Button::new(RichText::new("选择素材文件夹…").color(theme::CANVAS))
                            .fill(TEAL)
                            .min_size(vec2(160., 38.)),
                    )
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        self.import(ui.ctx(), vec![p])
                    }
                }
            });
            return;
        }
        let cols = if self.grid {
            ((ui.available_width() - 12.) / 166.).max(1.) as usize
        } else {
            1
        };
        let h = if self.grid { 159. } else { 43. };
        let mut pick = None;
        let scroll = ScrollArea::vertical().id_salt("library");
        #[cfg(feature = "acceptance")]
        let scroll = if let Some(y) = self.trace.as_ref().and_then(|t| t.scroll) {
            scroll.vertical_scroll_offset(y)
        } else {
            scroll
        };
        scroll.show_rows(ui, h, self.ids.len().div_ceil(cols), |ui, range| {
            let w = ((ui.available_width() - 12.) / cols as f32).max(50.);
            for row in range.clone() {
                let (r, _) = ui.allocate_exact_size(vec2(w * cols as f32, h), Sense::hover());
                for col in 0..cols {
                    let Some(&id) = self.ids.get(row * cols + col) else {
                        break;
                    };
                    let m = self.data()[id].clone();
                    let key = m.key();
                    let card =
                        Rect::from_min_size(r.min + vec2(w * col as f32, 0.), vec2(w - 6., h));
                    let res = ui.interact(
                        card,
                        ui.make_persistent_id(&m.path),
                        Sense::click_and_drag(),
                    );
                    let sel = self.selection.paths.contains(&m.path);
                    if res.drag_started_by(PointerButton::Primary) {
                        self.start_asset_drag(ui.ctx(), &m);
                    }
                    let p = ui.painter_at(card);
                    p.rect_filled(
                        card,
                        7.,
                        if sel {
                            Color32::from_rgb(31, 77, 73)
                        } else if res.hovered() {
                            Color32::from_rgb(50, 56, 67)
                        } else {
                            Color32::from_rgb(34, 39, 48)
                        },
                    );
                    if sel {
                        p.rect_stroke(card, 7., Stroke::new(1.5_f32, TEAL), StrokeKind::Inside);
                    }
                    let ink = if m.status != 0 {
                        Color32::LIGHT_RED
                    } else {
                        match m.kind.as_str() {
                            "Spine" => Color32::from_rgb(244, 168, 97),
                            "音频" => Color32::from_rgb(172, 158, 250),
                            _ => TEAL,
                        }
                    };
                    if self.grid {
                        self.request(ui.ctx(), &m);
                        let area = card.shrink(7.);
                        let center = area.center() - vec2(0., 13.);
                        if let Some(Some(t)) = self.thumbs.get(&key) {
                            let s = t.size_vec2();
                            let size = s * (area.width() / s.x).min(112. / s.y);
                            p.image(
                                t.id(),
                                Rect::from_center_size(center, size),
                                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                                Color32::WHITE,
                            );
                        } else {
                            p.text(
                                center,
                                Align2::CENTER_CENTER,
                                if m.kind == "音频" {
                                    "♫"
                                } else if m.kind == "Spine" {
                                    "Spine"
                                } else {
                                    "◇"
                                },
                                FontId::proportional(22.),
                                ink,
                            );
                        }
                    }
                    let pos = if self.grid {
                        card.left_bottom() + vec2(9., -16.)
                    } else {
                        card.left_center() + vec2(90., 0.)
                    };
                    let mut job = text::LayoutJob::simple_singleline(
                        m.name().to_owned(),
                        FontId::proportional(15.),
                        Color32::WHITE,
                    );
                    job.wrap =
                        text::TextWrapping::truncate_at_width((card.right() - pos.x - 8.).max(1.));
                    let name = p.layout_job(job);
                    if name.elided {
                        res.clone().on_hover_text(m.name());
                    }
                    p.galley(pos - vec2(0., name.size().y * 0.5), name, Color32::WHITE);
                    let badge = format!(
                        "{} {}",
                        if m.status == 2 {
                            "离线"
                        } else if m.status == 1 {
                            "丢失"
                        } else {
                            &m.kind
                        },
                        m.ver
                    );
                    let a = card.min + vec2(8., if self.grid { 8. } else { (h - 22.) / 2. });
                    let badge =
                        p.layout_no_wrap(badge.trim().to_owned(), FontId::proportional(13.), ink);
                    p.rect_filled(
                        Rect::from_min_size(a, vec2(badge.size().x + 12., 22.)),
                        4.,
                        Color32::from_black_alpha(175),
                    );
                    p.galley(a + vec2(6., 11. - badge.size().y * 0.5), badge, ink);
                    if res.clicked() {
                        pick = Some((m, res.double_clicked()))
                    }
                }
            }
            if self.grid && self.pending.is_empty() {
                for i in (range.end * cols..((range.end + 2) * cols).min(self.ids.len()))
                    .chain(range.start.saturating_sub(2) * cols..range.start * cols)
                {
                    let m = self.data()[self.ids[i]].clone();
                    if m.kind != "Spine" {
                        self.request(ui.ctx(), &m)
                    }
                }
            }
        });
        if let Some((m, open)) = pick {
            self.pick_item(ui.ctx(), m, open)
        }
    }
}

impl eframe::App for App {
    fn save(&mut self, _: &mut dyn eframe::Storage) {
        self.pref(
            "layout",
            save_json(&(self.left, self.right, self.bar, self.grid, self.auto)),
        )
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_secs(1));
        self.audio.tick(ctx);
        if let Some(rx) = &self.browsing {
            match rx.try_recv() {
                Ok(list) => {
                    self.selected = None;
                    self.selection.clear_paths();
                    self.disk = Some(list);
                    self.browsing = None;
                    self.dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.browsing = None;
                    self.note = "无法读取文件夹".into();
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.poll_scan(ctx);
        #[cfg(feature = "acceptance")]
        if let Some(mut t) = self.trace.take() {
            t.advance(self, ctx);
            self.trace = Some(t);
        }
        self.begin_asset_frame(ctx);
        if let Some(changes) = self.watch.poll(self.busy || self.selection.modal()) {
            self.run(ctx, changes, false)
        }
        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(180))
        } else if !self.selection.modal()
            && self.last.elapsed() > Duration::from_secs(30)
            && (self.all.iter().any(|m| m.status == 2) || !self.watch.failed.is_empty())
        {
            self.watch = crate::watch::Changes::new(&self.db, ctx, &self.dbpath, &self.cache);
            self.run(ctx, vec![], false)
        }
        while let Ok((k, im)) = self.thumb_rx.try_recv() {
            self.pending.remove(&k);
            self.thumbs.put(k, im.map(|im| media::upload(ctx, &im)));
        }
        TopBottomPanel::top("header")
            .frame(theme::panel())
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    theme::mark(ui, 30.);
                    ui.heading("MediaBrowser");
                    ui.add_space(10.);
                    if ui.selectable_label(self.left, "导航").clicked() {
                        self.left = !self.left
                    }
                    let w = (ui.available_width() - 295.).clamp(100., 590.);
                    if ui
                        .add_enabled(
                            self.full.is_none(),
                            TextEdit::singleline(&mut self.filter.0)
                                .margin(Margin::symmetric(10, 6))
                                .desired_width(w)
                                .hint_text(
                                    RichText::new("搜索名称、#标签   ·   #A|#B  -#排除")
                                        .color(theme::MUTED),
                                ),
                        )
                        .changed()
                    {
                        self.dirty = true
                    }
                    if ui.button("清空").clicked() {
                        self.clear_category();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("设置").clicked() {
                            self.settings = true
                        }
                        if ui.selectable_label(self.right, "详情").clicked() {
                            self.right = !self.right
                        }
                        if ui.selectable_label(self.bar, "播放器").clicked() {
                            self.bar = !self.bar
                        }
                    });
                });
            });
        TopBottomPanel::bottom("footer")
            .frame(theme::panel())
            .show(ctx, |ui| {
                if self.bar {
                    self.audio.ui(ui);
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    self.import_status(ui);
                    if self.busy || self.browsing.is_some() {
                        ui.spinner();
                    }
                    ui.colored_label(
                        theme::MUTED,
                        if self.browsing.is_some() {
                            "正在读取磁盘…"
                        } else {
                            &self.note
                        },
                    );
                    ui.colored_label(theme::MUTED, format!("  ·  库中 {} 项", self.all.len()));
                });
            });
        if self.settings {
            Window::new("偏好设置")
                .open(&mut self.settings)
                .show(ctx, |ui| {
                    ui.label("单击时自动播放");
                    for (i, s) in ["动图", "Spine 动画", "音频"].iter().enumerate() {
                        ui.checkbox(&mut self.auto[i], *s);
                    }
                    ui.separator();
                    ui.label("批量修复失效文件");
                    ui.add(
                        TextEdit::singleline(&mut self.old_root)
                            .hint_text("输入原根目录，如 D:\\素材"),
                    );
                    if ui
                        .add_enabled(
                            !self.busy && !self.old_root.trim().is_empty(),
                            Button::new("选新目录并修复同名文件…"),
                        )
                        .clicked()
                    {
                        if let Some(new) = rfd::FileDialog::new().pick_folder() {
                            self.note = match repair(
                                &mut self.db,
                                std::path::Path::new(self.old_root.trim()),
                                &new,
                            ) {
                                Ok(n) => {
                                    self.watch = crate::watch::Changes::new(
                                        &self.db,
                                        ctx,
                                        &self.dbpath,
                                        &self.cache,
                                    );
                                    self.lists = read(&self.db, "lists");
                                    format!("修复 {n} 项")
                                }
                                Err(e) => e.to_string(),
                            };
                            self.dirty = true;
                            if let Ok(v) = load(&self.db) {
                                self.all = v;
                            }
                        }
                    }
                    ui.label("监听目录 · Windows 文件事件");
                    for p in &self.watch.failed {
                        ui.colored_label(Color32::LIGHT_RED, format!("等待重新连接 · {p}"));
                    }
                    let roots: Vec<String> = self
                        .db
                        .prepare("SELECT path FROM roots")
                        .unwrap()
                        .query_map([], |r| r.get(0))
                        .unwrap()
                        .flatten()
                        .collect();
                    for p in roots {
                        ui.horizontal(|ui| {
                            ui.label(&p);
                            if ui.button("停止监听").clicked() {
                                let _ = self.db.execute("DELETE FROM roots WHERE path=?", [p]);
                                self.watch = crate::watch::Changes::new(
                                    &self.db,
                                    ctx,
                                    &self.dbpath,
                                    &self.cache,
                                );
                            }
                        });
                    }
                });
        }
        if self.dirty {
            self.refresh();
        }
        if self.full.is_none() {
            if self.left {
                SidePanel::left("navigation")
                    .frame(theme::panel())
                    .default_width(188.)
                    .width_range(145.0..=340.0)
                    .show(ctx, |ui| {
                        ScrollArea::vertical().show(ui, |ui| self.nav(ui));
                    });
            }
            self.finish_asset_frame(ctx);
            if self.right {
                SidePanel::right("detail")
                    .frame(theme::panel())
                    .default_width(310.)
                    .width_range(225.0..=600.0)
                    .show(ctx, |ui| {
                        ScrollArea::vertical().show(ui, |ui| self.detail(ui));
                    });
            }
            CentralPanel::default()
                .frame(Frame::new().fill(theme::CANVAS).inner_margin(16))
                .show(ctx, |ui| self.browser(ui));
            self.removal_dialog(ctx);
            self.category_dialog(ctx);
        } else {
            self.finish_asset_frame(ctx);
            let keyboard = !self.drag.modal()
                && !ctx.wants_keyboard_input()
                && !ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Ime(_))));
            let mut back = keyboard && ctx.input(|i| i.key_pressed(Key::Escape));
            let mut pop = false;
            let mut dir = 0isize;
            CentralPanel::default().show(ctx, |ui| {
                let v = self.full.as_mut().unwrap();
                ui.horizontal_wrapped(|ui| {
                    back |= ui.button("返回").clicked();
                    pop = ui.button("弹出窗口").clicked();
                    if ui.button("全屏").clicked()
                        || keyboard && ctx.input(|i| i.key_pressed(Key::F11))
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(
                            !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)),
                        ))
                    }
                    if ui.button("上一项").clicked()
                        || keyboard && ctx.input(|i| i.key_pressed(Key::ArrowLeft))
                    {
                        dir = -1
                    }
                    if ui.button("下一项").clicked()
                        || keyboard && ctx.input(|i| i.key_pressed(Key::ArrowRight))
                    {
                        dir = 1
                    }
                    if ui.checkbox(&mut self.slide, "幻灯片").changed() {
                        self.timer = Instant::now()
                    }
                    ui.label(v.m.name());
                });
                v.ui(ui, true);
            });
            if self.slide && self.timer.elapsed() >= Duration::from_secs(4) {
                dir = 1
            }
            if dir != 0 && !self.ids.is_empty() {
                let old = &self.full.as_ref().unwrap().m.path;
                let i = self
                    .ids
                    .iter()
                    .position(|&j| &self.data()[j].path == old)
                    .unwrap_or(0);
                let n = self.ids.len() as isize;
                let target = (1..=n)
                    .map(|k| &self.data()[self.ids[(i as isize + dir * k).rem_euclid(n) as usize]])
                    .find(|m| m.kind != "音频" && m.status == 0)
                    .cloned();
                if let Some(m) = target {
                    self.activate(ctx, m, true)
                }
            }
            if pop || back {
                self.exit_full_view(ctx, pop);
            }
        }
        self.import_dialog(ctx);
        self.windows.retain_mut(|(id, v)| {
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of(*id),
                {
                    let view = ViewportBuilder::default();
                    #[cfg(feature = "acceptance")]
                    let view = if self.trace.is_some() {
                        view.with_active(false).with_position([-4800., -3200.])
                    } else {
                        view
                    };
                    view
                }
                .with_title(v.m.name())
                .with_inner_size([800., 620.]),
                |c, _| {
                    CentralPanel::default().show(c, |ui| v.ui(ui, true));
                    !c.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape))
                },
            )
        });
        if !self.busy && self.pending.is_empty() && self.idle < self.all.len() {
            for _ in 0..64 {
                let Some(m) = self.all.get(self.idle).cloned() else {
                    break;
                };
                self.idle += 1;
                if m.kind == "Spine" || m.status != 0 {
                    continue;
                }
                let cache = self
                    .cache
                    .join(format!("{}.png", blake3::hash(m.key().as_bytes())));
                if !cache.exists() {
                    self.request(ctx, &m);
                    break;
                }
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

#[test]
fn independent_asset_windows() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("mb-windows-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, dir.join("db"), dir.join("Cache"))?;
    while !matches!(
        app.rx.recv_timeout(Duration::from_secs(5))?,
        Update::Done(_)
    ) {}
    let image = Item {
        path: dir.join("a.png").to_string_lossy().into_owned(),
        kind: "图片".into(),
        ..Default::default()
    };
    image::RgbaImage::new(2, 2).save(&image.path)?;
    let spine = Item {
        path: dir.join("b.skel").to_string_lossy().into_owned(),
        kind: "Spine".into(),
        ..Default::default()
    };
    app.all = vec![image.clone(), spine.clone()];
    app.refresh();
    app.pick_item(&ctx, image.clone(), false);
    assert!(app.selected.is_some() && app.windows.is_empty());
    app.pick_item(&ctx, image.clone(), true);
    app.pick_item(&ctx, spine.clone(), true);
    assert!(app.full.is_none());
    assert_eq!(app.windows.len(), 2);
    let (first, second) = (app.windows[0].0, app.windows[1].0);
    assert_ne!(first, second);
    app.windows[0].1.metadata.push("original".into());
    ctx.set_embed_viewports(false);
    for pop in [false, true] {
        let output = ctx.run(RawInput::default(), |ctx| {
            if pop {
                app.activate(ctx, image.clone(), true);
                assert!(app.full.is_some());
                app.exit_full_view(ctx, true);
            } else {
                app.pick_item(ctx, image.clone(), true);
            }
            // Keep the child viewports alive without a native window renderer.
            for (id, _) in &app.windows {
                ctx.show_viewport_deferred(
                    ViewportId::from_hash_of(*id),
                    Default::default(),
                    |_, _| {},
                );
            }
        });
        let viewport = &output.viewport_output[&ViewportId::from_hash_of(first)];
        assert!(matches!(
            viewport.commands.as_slice(),
            [ViewportCommand::Minimized(false), ViewportCommand::Focus]
        ));
        assert!(app.full.is_none());
        assert_eq!(app.windows.len(), 2);
        assert_eq!(app.windows[0].1.metadata, ["original"]);
    }
    app.windows.remove(0);
    app.activate(&ctx, image.clone(), true);
    app.exit_full_view(&ctx, true);
    app.pick_item(&ctx, image, true);
    assert_eq!(app.windows.len(), 2);
    assert_eq!(app.windows[0].0, second);
    assert_eq!(app.windows[0].1.m.path, spine.path);
    assert_ne!(app.windows[1].0, first);
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn folder_import_keeps_selected_category() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("mb-import-{}", std::process::id()));
    let nested = dir.join("素材").join("子目录");
    std::fs::create_dir_all(&nested)?;
    std::fs::write(nested.join("a.png"), b"fixture")?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, dir.join("db"), dir.join("Cache"))?;
    let finish = |app: &mut App| -> anyhow::Result<()> {
        while !matches!(
            app.rx.recv_timeout(Duration::from_secs(5))?,
            Update::Done(_)
        ) {}
        app.busy = false;
        app.importing.clear();
        app.reload();
        app.refresh();
        Ok(())
    };
    finish(&mut app)?;
    app.filter.3 = false;
    let first = Tree::create(&mut app.db, "", "已有")?;
    let second = Tree::create(&mut app.db, "", "角色/战士")?;
    app.cats = Tree::load(&app.db)?;
    for category in [&first, &second, &second] {
        app.filter.2 = category.clone();
        app.import(&ctx, vec![dir.join("素材")]);
        assert_eq!(&app.importing, category);
        if category == &second && app.cats.node(&second).unwrap().parent != first {
            let old = app.cats.node(&second).unwrap().parent.clone();
            assert!(app.cats.impact(&app.db, &old, &[&app.importing]).is_err());
            Tree::change(&mut app.db, &second, &first, "骑士")?;
            app.cats = Tree::load(&app.db)?;
            assert!(app.cats.impact(&app.db, &first, &[&app.importing]).is_err());
            assert!(app.cats.impact(&app.db, &old, &[&app.importing]).is_ok());
        }
        finish(&mut app)?;
        assert_eq!(&app.filter.2, category);
        assert!(!app.filter.3);
        assert_eq!(app.ids, [0]);
        if category == &first {
            app.db.execute("UPDATE media SET tags='保留'", [])?;
        }
    }
    assert_eq!(app.all[0].cats, BTreeSet::from([first, second]));
    assert_eq!(app.all[0].tags, "保留");
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn smart_filters_and_disk_browse() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("mb-app-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let data = dir.join("Data");
    std::fs::create_dir(&data)?;
    let path = data.join("library.sqlite");
    let ctx = Context::default();
    let mut app = App::new(&ctx, path.clone(), dir.join("Cache"))?;
    // Launch an independent temporary browse while the initial index worker is active.
    assert!(app.busy);
    std::fs::write(dir.join("sample.png"), b"test")?;
    app.run(&ctx, vec![dir.clone()], true);
    assert_eq!(
        app.browsing
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))?
            .len(),
        1
    );
    while !matches!(
        app.rx.recv_timeout(Duration::from_secs(5))?,
        Update::Done(_)
    ) {}
    assert!(load(&app.db)?.is_empty());
    let parent = Tree::create(&mut app.db, "", "角色/战士")?;
    let a = Tree::create(&mut app.db, &parent, "甲")?;
    let b = Tree::create(&mut app.db, &parent, "乙")?;
    app.cats = Tree::load(&app.db)?;
    let filter: Filter = (
        "#像素风|#战斗 -#未完成".into(),
        "Spine".into(),
        parent,
        true,
        "4.2".into(),
    );
    app.smart.insert("成品".into(), filter.clone());
    app.pref("smart", save_json(&app.smart));
    for (n, ver, tags) in [
        (1, "4.2", "像素风"),
        (2, "4.2", "战斗,未完成"),
        (3, "4.1", "战斗"),
        (4, "4.2", "战斗"),
    ] {
        save(
            &app.db,
            &Item {
                path: format!("{}.json", dir.join(n.to_string()).display()),
                kind: "Spine".into(),
                ver: ver.into(),
                tags: tags.into(),
                cats: BTreeSet::from([a.clone(), b.clone()]),
                ..Default::default()
            },
        )?;
    }
    app.filter = filter;
    app.reload();
    app.refresh();
    assert_eq!(app.ids, vec![0, 3]);
    app.filter.3 = false;
    app.refresh();
    assert!(app.ids.is_empty());
    app.db.execute(
        "UPDATE media SET tags='战斗' WHERE tags LIKE '%未完成%'",
        [],
    )?;
    drop(app);
    let mut app = App::new(&ctx, path, dir.join("Cache"))?;
    app.filter = app.smart["成品"].clone();
    app.refresh();
    assert_eq!(app.ids, vec![0, 1, 3]);
    while !matches!(
        app.rx.recv_timeout(Duration::from_secs(5))?,
        Update::Done(_)
    ) {}
    drop(app);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn category_restart() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("mb-category-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let open = || -> anyhow::Result<App> {
        let app = App::new(&Context::default(), dir.join("db"), dir.join("Cache"))?;
        while !matches!(
            app.rx.recv_timeout(Duration::from_secs(5))?,
            Update::Done(_)
        ) {}
        Ok(app)
    };
    let path = "游戏/角色";
    let filter: Filter = ("#收藏".into(), "图片".into(), "".into(), false, "".into());
    {
        let mut conn = db(&dir.join("db"))?;
        let id = Tree::create(&mut conn, "", path)?;
        Tree::create(&mut conn, "", "空分类")?;
        set(
            &conn,
            "smart",
            &save_json(&BTreeMap::from([(path, &filter), ("同条件", &filter)])),
        )?;
        for (name, cats, tags) in [
            ("a.png", BTreeSet::from([id]), ""),
            ("b.png", BTreeSet::new(), "收藏"),
        ] {
            save(
                &conn,
                &Item {
                    path: name.into(),
                    cats,
                    tags: tags.into(),
                    kind: "图片".into(),
                    ..Default::default()
                },
            )?;
        }
    }
    let mut app = open()?;
    let id = app
        .cats
        .rows
        .iter()
        .find(|n| n.path == path)
        .unwrap()
        .id
        .clone();
    let empty = app
        .cats
        .rows
        .iter()
        .find(|n| n.path == "空分类")
        .unwrap()
        .id
        .clone();
    assert_eq!(app.ids.len(), 2);
    app.select_category(Category::Virtual(id.clone()));
    drop(app);
    let mut app = open()?;
    assert_eq!(app.filter.2, id);
    assert_eq!(app.ids, [0]);
    app.select_category(Category::Smart(path.into()));
    drop(app);
    let mut app = open()?;
    assert_eq!(app.smart_name(), Some(path));
    assert_eq!(app.filter, filter);
    assert_eq!(app.ids, [1]);
    app.select_mode(0);
    drop(app);
    let mut app = open()?;
    assert_eq!(app.ids.len(), 2);
    assert_eq!(app.smart_name(), None);
    app.select_category(Category::Virtual(id));
    app.clear_category();
    drop(app);
    let mut app = open()?;
    assert_eq!(app.filter, defaults());
    app.select_category(Category::Virtual(empty.clone()));
    drop(app);
    let app = open()?;
    assert_eq!(app.filter.2, empty);
    assert!(app.ids.is_empty());
    app.db
        .execute("DELETE FROM categories WHERE id=?", [empty])?;
    drop(app);
    let mut app = open()?;
    assert_eq!(app.filter, defaults());
    app.select_category(Category::Smart(path.into()));
    set(&app.db, "smart", "{}")?;
    drop(app);
    let app = open()?;
    assert_eq!(app.ids.len(), 2);
    assert_eq!(app.smart_name(), None);
    set(&app.db, "last_category", "bad json")?;
    drop(app);
    assert_eq!(open()?.filter, defaults());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
