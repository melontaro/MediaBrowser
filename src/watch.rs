use crate::library::classify;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::Connection;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

pub struct Changes {
    _watcher: Option<RecommendedWatcher>,
    rx: Receiver<notify::Result<notify::Event>>,
    pending: BTreeSet<PathBuf>,
    rescan: bool,
    last: Option<Instant>,
    pub failed: Vec<String>,
}
impl Changes {
    pub fn new(db: &Connection, ctx: &eframe::egui::Context, db_path: &Path, cache: &Path) -> Self {
        let (sender, rx) = mpsc::channel();
        let wake = ctx.clone();
        let data = db_path.parent().unwrap().to_path_buf();
        let cache = cache.to_owned();
        let mut watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            if let Ok(event) = &e {
                if !event.need_rescan()
                    && event
                        .paths
                        .iter()
                        .all(|p| p.starts_with(&data) || p.starts_with(&cache))
                {
                    return;
                }
            }
            let _ = sender.send(e);
            wake.request_repaint_after(Duration::from_millis(300));
        })
        .ok();
        let mut failed = vec![];
        if let Ok(mut q) = db.prepare("SELECT path FROM roots") {
            if let Ok(rows) = q.query_map([], |r| r.get::<_, String>(0)) {
                for root in rows.flatten() {
                    if !watcher.as_mut().is_some_and(|w| {
                        w.watch(Path::new(&root), RecursiveMode::Recursive).is_ok()
                    }) {
                        failed.push(root)
                    }
                }
            }
        }
        Self {
            _watcher: watcher,
            rx,
            pending: BTreeSet::new(),
            rescan: false,
            last: None,
            failed,
        }
    }
    pub fn poll(&mut self, busy: bool) -> Option<Vec<PathBuf>> {
        for e in self.rx.try_iter().take(2048) {
            self.last = Some(Instant::now());
            match e {
                Ok(e) if !e.need_rescan() => {
                    for path in e.paths {
                        if self.pending.len() > 1024 {
                            self.rescan = true;
                            break;
                        }
                        // A texture, atlas and skeleton may arrive in separate filesystem events.
                        if path.is_dir() {
                            self.pending.insert(path);
                        } else if classify(&path).is_some()
                            || path.to_string_lossy().contains(".atlas")
                        {
                            if let Some(dir) = path.parent() {
                                self.pending.insert(dir.to_owned());
                            }
                        } else if !path.exists() {
                            self.rescan = true
                        }
                    }
                }
                _ => self.rescan = true,
            }
        }
        if busy
            || self
                .last
                .is_none_or(|t| t.elapsed() < Duration::from_millis(350))
        {
            return None;
        }
        self.last = None;
        let paths = std::mem::take(&mut self.pending);
        if std::mem::take(&mut self.rescan) {
            Some(vec![])
        } else if paths.is_empty() {
            None
        } else {
            Some(paths.into_iter().collect())
        }
    }
}

#[test]
fn windows_events() -> anyhow::Result<()> {
    use crate::library::*;
    use std::fs;
    let root = std::env::temp_dir().join(format!("mb-watch-{}", std::process::id()));
    let directory = root.join("素材");
    fs::create_dir(&root)?;
    fs::create_dir(&directory)?;
    fs::create_dir(root.join("Data"))?;
    let db_path = root.join("Data/library.sqlite");
    let mut c = db(&db_path)?;
    let (tx, _) = mpsc::channel();
    c.execute("INSERT INTO roots VALUES(?)", [directory.to_string_lossy()])?;
    let mut monitor = Changes::new(&c, &Default::default(), &db_path, &root.join("Cache"));
    assert!(monitor.failed.is_empty());
    let mut receive = || -> anyhow::Result<()> {
        let limit = Instant::now() + Duration::from_secs(6);
        while Instant::now() < limit {
            if let Some(paths) = monitor.poll(false) {
                sync(&db_path, paths, &tx)?;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        anyhow::bail!("no filesystem notification")
    };
    let src = directory.join("一.mp3");
    fs::write(&src, b"fixture")?;
    sync(&db_path, vec![src.clone()], &tx)?;
    let id = crate::library::categories::Tree::create(&mut c, "", "音乐/场景")?;
    c.execute("INSERT INTO media_category SELECT path,? FROM media", [&id])?;
    c.execute("UPDATE media SET tags='曲目'", [])?;
    set(&c, "lists", &serde_json::json!({"q":[src]}).to_string())?;
    receive()?;
    assert_eq!(load(&c)?.len(), 1);
    let dst = directory.join("二.mp3");
    fs::rename(&src, &dst)?;
    receive()?;
    assert_eq!(load(&c)?[0].tags, "曲目");
    assert_eq!(get(&c, "lists"), serde_json::json!({"q":[dst]}).to_string());
    fs::copy(&dst, &src)?;
    fs::remove_file(&dst)?;
    receive()?;
    let both = load(&c)?;
    assert_eq!(both.len(), 2);
    let missing = both.iter().find(|m| m.status == 1).unwrap();
    assert_eq!(missing.tags, "曲目");
    c.execute("UPDATE media SET tags='新' WHERE status=0", [])?;
    relink(&mut c, missing, &inspect(&src).unwrap())?;
    let rows = load(&c)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].cats, std::collections::BTreeSet::from([id]));
    assert_eq!(rows[0].tags, "新,曲目");
    assert_eq!(get(&c, "lists"), serde_json::json!({"q":[src]}).to_string());
    assert_eq!(fs::read(&src)?, b"fixture");
    let page = directory.join("page.png");
    fs::write(&page, b"sprite")?;
    receive()?;
    assert!(load(&c)?.iter().any(|m| m.name() == "page.png"));
    fs::write(directory.join("unit.atlas"), "page.png\nsize: 8,8\n")?;
    fs::write(
        directory.join("unit.json"),
        br#"{"skeleton":{"spine":"4.2.12"},"bones":[]}"#,
    )?;
    receive()?;
    let rows = load(&c)?;
    assert_eq!(rows.len(), 2);
    let unit = rows.iter().find(|m| m.kind == "Spine").unwrap();
    assert_eq!(unit.ver, "4.2");
    fs::write(&page, b"changed texture")?;
    receive()?;
    assert_ne!(unit.key(), inspect(Path::new(&unit.path)).unwrap().key());
    drop(monitor);
    drop(c);
    fs::remove_dir_all(&root)?;
    Ok(())
}
