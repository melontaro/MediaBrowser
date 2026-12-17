use super::*;
use anyhow::{ensure, Context};
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Forget,
    Recycle,
}

#[derive(Default)]
pub struct Report {
    pub done: HashSet<String>,
    pub errors: Vec<String>,
}

pub fn execute(db_path: &Path, items: &[Item], action: Action) -> Result<Report> {
    apply(&mut db(db_path)?, items, action, crate::windows::recycle)
}

fn apply(
    c: &mut Connection,
    items: &[Item],
    action: Action,
    mut recycle: impl FnMut(&Path) -> Result<()>,
) -> Result<Report> {
    let mut report = Report::default();
    let mut related = Dependencies::default();
    if action == Action::Recycle {
        related = Dependencies::collect(c, items)?;
    }
    for item in items {
        let p = Path::new(&item.path);
        let result = (|| -> Result<()> {
            let original: Option<String> = c
                .query_row(
                    "SELECT file_id FROM media WHERE path=? AND stamp=? AND grouped=0",
                    params![item.path, item.stamp],
                    |r| r.get(0),
                )
                .optional()?
                .context("素材记录已变化，请刷新后重试")?;
            let digest = match action {
                Action::Forget => Some(hash(&item.path).context("无法读取文件内容")?.0),
                Action::Recycle => {
                    if let Some(id) = original {
                        ensure!(
                            identity(&fs::File::open(p)?).as_ref() == Some(&id),
                            "文件已被替换，请刷新后重试"
                        );
                    }
                    ensure!(
                        inspect(p).is_some_and(|current| current.stamp == item.stamp),
                        "文件已变化或无法读取，请刷新后重试"
                    );
                    recycle(p)?;
                    None
                }
            };
            let update = (|| -> Result<()> {
                let tx = c.transaction()?;
                if let Some(digest) = digest {
                    tx.execute(
                        "INSERT OR REPLACE INTO removed(path,hash) VALUES(?,?)",
                        params![item.path, digest],
                    )?;
                } else if item.kind == "音频" {
                    let raw: Option<String> = tx
                        .query_row("SELECT v FROM prefs WHERE k='lists'", [], |r| r.get(0))
                        .optional()?;
                    if let Some(raw) = raw {
                        let mut lists: BTreeMap<String, Vec<String>> = serde_json::from_str(&raw)?;
                        for list in lists.values_mut() {
                            list.retain(|v| !v.eq_ignore_ascii_case(&item.path));
                        }
                        set(&tx, "lists", &serde_json::to_string(&lists)?)?;
                    }
                }
                tx.execute("DELETE FROM media WHERE path=?", [&item.path])?;
                tx.commit()?;
                Ok(())
            })();
            if action == Action::Recycle {
                update.context("文件已回收，但素材库更新失败，请重新扫描")
            } else {
                update
            }
        })();
        match result {
            Ok(()) => {
                report.done.insert(item.path.clone());
            }
            Err(e) => report.errors.push(format!("{}：{e:#}", item.path)),
        }
    }
    related.cleanup(c, &mut report, &mut recycle);
    Ok(report)
}

// The candidate set is built before any skeleton disappears. A failed skeleton
// continues to own all of its dependencies, even if selected in the same batch.
#[derive(Default)]
struct Dependencies {
    files: HashMap<PathBuf, (Vec<String>, std::time::SystemTime)>,
    protected: HashSet<PathBuf>,
}
fn key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn pages(atlas: &Path) -> Result<Vec<PathBuf>> {
    ensure!(atlas.symlink_metadata()?.is_file(), "无法确认图集来源");
    let base = atlas.parent().context("无图集目录")?;
    let data = fs::read_to_string(atlas)?;
    let mut paths = vec![];
    for block in data
        .replace("\r\n", "\n")
        .split("\n\n")
        .filter(|s| !s.trim().is_empty())
    {
        let mut lines = block.trim().lines();
        let name = lines.next().unwrap().trim();
        let rel = Path::new(name);
        ensure!(
            rel.components()
                .all(|x| matches!(x, std::path::Component::Normal(_)))
                && !name.contains(':')
                && classify(rel) == Some("图片")
                && lines.any(|line| line.contains(':')),
            "无法确认图集贴图"
        );
        let path = base.join(rel);
        ensure!(
            path.symlink_metadata()?.is_file()
                && path.canonicalize()?.starts_with(base.canonicalize()?),
            "贴图路径不安全"
        );
        paths.push(path);
    }
    ensure!(!paths.is_empty(), "空图集");
    Ok(paths)
}
impl Dependencies {
    fn collect(c: &Connection, items: &[Item]) -> Result<Self> {
        let mut result = Self::default();
        let mut dirs = HashSet::new();
        for m in items.iter().filter(|m| m.kind == "Spine") {
            let p = Path::new(&m.path);
            if let Some(dir) = p.parent() {
                dirs.insert(dir.to_owned());
            }
            let Ok(atlas) = crate::spine::atlas(p) else {
                // A failed or ambiguous owner may still need a candidate atlas.
                if p.exists() {
                    return Ok(Self::default());
                }
                continue;
            };
            let Ok(textures) = pages(&atlas) else {
                continue;
            };
            for path in textures.into_iter().chain([atlas]) {
                if let Ok(time) = path.symlink_metadata().and_then(|s| s.modified()) {
                    result
                        .files
                        .entry(path)
                        .or_insert_with(|| (vec![], time))
                        .0
                        .push(m.path.clone());
                }
            }
        }
        if result.files.is_empty() {
            return Ok(result);
        }
        let selected: HashSet<_> = items.iter().map(|m| key(Path::new(&m.path))).collect();
        // Include unindexed siblings (including manually excluded skeletons).
        // An ambiguous sibling or unreadable directory cannot prove exclusivity.
        for dir in dirs {
            let Ok(entries) = fs::read_dir(dir) else {
                return Ok(Self::default());
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    return Ok(Self::default());
                };
                let p = entry.path();
                if classify(&p) == Some("Spine") && !selected.contains(&key(&p)) {
                    if inspect(&p).is_none() {
                        if fs::File::open(&p).is_err() {
                            return Ok(Self::default());
                        }
                        continue;
                    }
                    let Ok(a) = crate::spine::atlas(&p) else {
                        return Ok(Self::default());
                    };
                    result.protected.insert(key(&a));
                }
            }
        }
        let candidates: HashSet<_> = result.files.keys().map(|p| key(p)).collect();
        let mut parents = HashSet::new();
        for path in result.files.keys() {
            if classify(path) == Some("图片") {
                let independent: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM media WHERE path=?1 AND grouped=0 UNION ALL SELECT 1 FROM removed WHERE path=?1)",
                    [path.to_string_lossy()],
                    |r| r.get(0),
                )?;
                if independent {
                    result.protected.insert(key(path));
                }
                // An atlas higher in the tree can refer to a nested texture.
                // Only relative paths without parent traversal are supported.
                parents.extend(path.ancestors().skip(1).map(Path::to_owned));
            }
        }
        for parent in parents {
            let Ok(entries) = fs::read_dir(parent) else {
                return Ok(Self::default());
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    return Ok(Self::default());
                };
                let p = entry.path();
                let name = p.to_string_lossy().to_lowercase();
                if !(name.ends_with(".atlas") || name.ends_with(".atlas.txt")) {
                    continue;
                }
                if candidates.contains(&key(&p)) && !result.protected.contains(&key(&p)) {
                    continue;
                }
                let Ok(textures) = pages(&p) else {
                    return Ok(Self::default());
                };
                result.protected.extend(textures.iter().map(|p| key(p)));
            }
        }
        Ok(result)
    }
    fn cleanup(
        self,
        c: &Connection,
        report: &mut Report,
        recycle: &mut impl FnMut(&Path) -> Result<()>,
    ) {
        let mut files: Vec<_> = self.files.into_iter().collect();
        files.sort_by_key(|(p, _)| classify(p) == Some("图片"));
        let mut protected = self.protected;
        for (path, (owners, stamp)) in files {
            if protected.contains(&key(&path)) || owners.iter().any(|p| !report.done.contains(p)) {
                continue;
            }
            let result = (|| -> Result<()> {
                ensure!(
                    path.symlink_metadata()?.modified()? == stamp,
                    "关联文件已变化"
                );
                recycle(&path)?;
                c.execute(
                    "DELETE FROM media WHERE path=? AND grouped=1",
                    [path.to_string_lossy()],
                )?;
                Ok(())
            })();
            if let Err(e) = result {
                report
                    .errors
                    .push(format!("关联文件 {}：{e:#}", path.display()));
                if classify(&path).is_none() {
                    if let Ok(paths) = pages(&path) {
                        protected.extend(paths.iter().map(|p| key(p)));
                    } else {
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Result<Self> {
            let p = std::env::temp_dir().join(format!("mb-removal-{name}-{}", std::process::id()));
            fs::create_dir(&p)?;
            Ok(Self(p))
        }
        fn open(&self) -> Result<Connection> {
            db(&self.0.join("test.db"))
        }
        fn scan(&self, root: &Path, manual: bool) -> Result<()> {
            let (tx, _rx) = std::sync::mpsc::channel();
            sync_into(&self.0.join("test.db"), vec![root.into()], &tx, "", manual).map(|_| ())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn exclusions_survive_automatic_scans_until_manual_import_or_change() -> Result<()> {
        let f = Fixture::new("restore")?;
        for n in 0..100 {
            fs::write(f.0.join(format!("{n}.mp3")), b"same")?;
        }
        f.scan(&f.0, true)?;
        let mut c = f.open()?;
        let items = load(&c)?;
        let lists = serde_json::json!({"a":[items[0].path]}).to_string();
        set(&c, "lists", &lists)?;
        let report = apply(&mut c, &items, Action::Forget, |_| panic!())?;
        assert_eq!(report.done.len(), 100);
        assert_eq!(get(&c, "lists"), lists);
        drop(c);
        let c = f.open()?;
        let first = f.0.join("0.mp3");
        fs::write(&first, b"same")?;
        f.scan(&f.0, false)?;
        f.scan(&first, false)?;
        assert!(load(&c)?.is_empty());
        f.scan(&first, true)?;
        assert_eq!(load(&c)?.len(), 1);
        fs::write(f.0.join("1.mp3"), b"diff")?;
        f.scan(&f.0, false)?;
        f.scan(&f.0, false)?;
        assert_eq!(load(&c)?.len(), 2);
        assert_eq!(
            c.query_row("SELECT count(*) FROM removed", [], |r| r.get::<_, usize>(0))?,
            98
        );
        f.scan(&f.0, true)?;
        assert_eq!(load(&c)?.len(), 100);
        assert_eq!(
            c.query_row("SELECT count(*) FROM removed", [], |r| r.get::<_, usize>(0))?,
            0
        );
        Ok(())
    }
    #[test]
    #[ignore = "moves two temporary fixtures to the Windows recycle bin"]
    fn recycle_fixture() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let f = Fixture::new("recycle")?;
        let first = f.0.join("MediaBrowser-占用.mp3");
        let second = f.0.join("MediaBrowser-测试.mp3");
        fs::write(&first, b"test1")?;
        fs::write(&second, b"test2")?;
        f.scan(&f.0, true)?;
        let c = f.open()?;
        let items = load(&c)?;
        assert_eq!(items.len(), 2);
        set(
            &c,
            "lists",
            &serde_json::json!({"a":[first,second]}).to_string(),
        )?;
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&first)?;
        let path = f.0.join("test.db");
        let report = execute(&path, &items, Action::Recycle)?;
        assert_eq!(report.done.len(), 1, "{:?}", report.errors);
        assert_eq!(report.errors.len(), 1);
        assert!(first.is_file() && !second.exists());
        assert_eq!(
            get(&c, "lists"),
            serde_json::json!({"a":[first]}).to_string()
        );
        drop(locked);
        f.scan(&f.0, false)?;
        let retry = load(&c)?;
        assert_eq!(retry.len(), 1);
        let report = execute(&path, &retry, Action::Recycle)?;
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(!first.exists() && load(&c)?.is_empty());
        assert_eq!(get(&c, "lists"), serde_json::json!({"a":[]}).to_string());
        Ok(())
    }
    #[test]
    fn database_failure_after_recycle_is_reported() -> Result<()> {
        let f = Fixture::new("db-error")?;
        let file = f.0.join("test.png");
        fs::write(&file, b"fixture")?;
        f.scan(&f.0, true)?;
        let mut c = f.open()?;
        let items = load(&c)?;
        c.execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON media BEGIN SELECT RAISE(ABORT,'busy'); END;")?;
        let report = apply(&mut c, &items, Action::Recycle, |p| {
            Ok(fs::rename(p, p.with_extension("recycled"))?)
        })?;
        assert!(report.done.is_empty());
        assert!(report.errors[0].contains("文件已回收"));
        assert!(!file.exists());
        f.scan(&f.0, false)?;
        assert_eq!(load(&c)?[0].status, 1);
        Ok(())
    }
    #[test]
    fn partial_failure_and_retry() -> Result<()> {
        let f = Fixture::new("audio")?;
        for n in 0..10 {
            fs::write(f.0.join(format!("{n}.mp3")), b"sound")?;
        }
        f.scan(&f.0, true)?;
        let mut c = f.open()?;
        let items = load(&c)?;
        let paths: Vec<_> = items.iter().map(|i| &i.path).collect();
        set(
            &c,
            "lists",
            &serde_json::json!({"a":paths,"b":paths}).to_string(),
        )?;
        let report = apply(&mut c, &items, Action::Recycle, |p| {
            ensure!(p != Path::new(paths[1]) && p != Path::new(paths[6]), "占用");
            fs::rename(p, p.with_extension("recycled"))?;
            Ok(())
        })?;
        assert_eq!((report.done.len(), report.errors.len()), (8, 2));
        let remaining = load(&c)?;
        assert_eq!(remaining.len(), 2);
        for list in
            serde_json::from_str::<BTreeMap<String, Vec<String>>>(&get(&c, "lists"))?.values()
        {
            assert_eq!(*list, vec![paths[1].clone(), paths[6].clone()]);
        }
        let report = apply(&mut c, &remaining, Action::Recycle, |p| {
            Ok(fs::rename(p, p.with_extension("recycled"))?)
        })?;
        assert_eq!(report.done.len(), 2);
        assert!(load(&c)?.is_empty());
        Ok(())
    }
    #[test]
    fn preserve_nested_texture_and_reject_traversal() -> Result<()> {
        let f = Fixture::new("nested")?;
        let dir = f.0.join("child");
        fs::create_dir(&dir)?;
        fs::write(dir.join("a.json"), br#"{"bones":[]}"#)?;
        fs::write(dir.join("a.atlas"), "part.png\nsize: 8,8\n")?;
        fs::write(dir.join("part.png"), b"texture")?;
        fs::write(f.0.join("parent.atlas"), "child/part.png\nsize: 8,8\n")?;
        f.scan(&dir, true)?;
        let mut c = f.open()?;
        let items = load(&c)?;
        let mut calls = vec![];
        let result = apply(&mut c, &items, Action::Recycle, |path| {
            calls.push(path.to_owned());
            Ok(())
        })?;
        assert!(result.errors.is_empty());
        assert_eq!(calls, [dir.join("a.json"), dir.join("a.atlas")]);
        fs::write(dir.join("a.atlas"), "../outside.png\nsize: 8,8\n")?;
        assert!(pages(&dir.join("a.atlas")).is_err());
        Ok(())
    }
    #[test]
    fn shared_spine_files_follow_successful_owners() -> Result<()> {
        let f = Fixture::new("spine")?;
        for name in ["a", "b"] {
            fs::write(f.0.join(format!("{name}.json")), br#"{"bones":[]}"#)?;
        }
        fs::write(f.0.join("shared.atlas"), "page.png\nsize: 8,8\n")?;
        fs::write(f.0.join("page.png"), b"texture")?;
        f.scan(&f.0, true)?;
        let mut c = f.open()?;
        let items = load(&c)?;
        assert_eq!(items.len(), 2);
        let mut called = vec![];
        let mut record = |p: &Path| {
            called.push(p.to_owned());
            Ok(())
        };
        apply(&mut c, &items[..1], Action::Recycle, &mut record)?;
        assert_eq!(called.len(), 1);
        save(&c, &items[0])?;
        let report = apply(&mut c, &items, Action::Recycle, |p| {
            ensure!(p.ends_with("a.json"), "占用");
            Ok(())
        })?;
        assert_eq!(report.errors.len(), 1);
        save(&c, &items[0])?;
        let report = apply(&mut c, &items, Action::Recycle, |p| {
            called.push(p.to_owned());
            Ok(())
        })?;
        assert!(report.errors.is_empty());
        assert_eq!(called.len(), 5);
        assert!(called[3].ends_with("shared.atlas"));
        assert!(called[4].ends_with("page.png"));
        Ok(())
    }
}
