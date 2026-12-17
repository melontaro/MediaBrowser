use anyhow::Result;
use rusqlite::{params, Connection};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
    time::UNIX_EPOCH,
};
use walkdir::WalkDir;
pub mod categories;
pub mod removal;
use std::collections::BTreeSet;
#[derive(Clone, Debug, Default)]
pub struct Item {
    pub path: String,
    pub kind: String,
    pub ver: String,
    pub stamp: i64,
    pub tags: String,
    pub cats: BTreeSet<String>,
    pub status: i32,
    pub dup: bool,
}
impl Item {
    pub fn name(&self) -> &str {
        Path::new(&self.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&self.path)
    }
    pub fn key(&self) -> String {
        format!("{}:{}", self.path, self.stamp)
    }
    pub fn matches(&self, q: &str, kind: &str, cats: &BTreeSet<String>, ver: &str) -> bool {
        if !kind.is_empty() && self.kind != kind || !ver.is_empty() && self.ver != ver {
            return false;
        }
        if !cats.is_empty() && self.cats.is_disjoint(cats) {
            return false;
        }
        q.split_whitespace().all(|word| {
            let neg = word.starts_with('-');
            let word = word.trim_start_matches('-');
            neg != word.split('|').any(|w| {
                if let Some(tag) = w.strip_prefix('#') {
                    self.tags.split(',').any(|t| t.eq_ignore_ascii_case(tag))
                } else {
                    self.name().to_lowercase().contains(&w.to_lowercase())
                }
            })
        })
    }
}
pub fn classify(p: &Path) -> Option<&'static str> {
    Some(match &*p.extension()?.to_str()?.to_ascii_lowercase() {
        "jpg" | "jpeg" | "png" | "bmp" | "webp" | "gif" | "apng" | "ico" | "cur" | "tif"
        | "tiff" | "avif" | "tga" | "dds" | "ktx" | "ktx2" | "psd" | "svg" => "图片",
        "wav" | "mp3" | "m4a" | "ogg" | "aac" | "flac" | "opus" | "wma" | "aiff" | "aif"
        | "alac" => "音频",
        "skel" | "json" => "Spine",
        _ => return None,
    })
}
fn group_stamp(file: &Path, seed: i64) -> i64 {
    let Ok(a) = crate::spine::atlas(file) else {
        return seed;
    };
    let Ok(data) = fs::read_to_string(&a) else {
        return seed;
    };
    let mut h = blake3::Hasher::new();
    h.update(&seed.to_le_bytes());
    h.update(data.as_bytes());
    for page in data
        .replace("\r\n", "\n")
        .split("\n\n")
        .filter_map(|s| s.trim().lines().next())
    {
        let rel = Path::new(page.trim());
        if rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            if let Ok(m) = a.parent().unwrap().join(rel).metadata() {
                h.update(&m.len().to_le_bytes());
                if let Some(t) = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                {
                    h.update(&t.as_nanos().to_le_bytes());
                }
            }
        }
    }
    i64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().unwrap())
}
pub fn inspect(p: &Path) -> Option<Item> {
    let kind = classify(p)?;
    let m = p.metadata().ok()?;
    if !m.is_file() {
        return None;
    }
    let mut ver = String::new();
    let mut stamp = m
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos() as i64;
    if kind == "Spine" {
        let binary = p.extension()?.eq_ignore_ascii_case("skel");
        if !binary && m.len() > 128 * 1024 * 1024 {
            return None;
        }
        use std::io::Read;
        let mut raw = Vec::new();
        fs::File::open(p)
            .ok()?
            .take(if binary { 128 } else { m.len() })
            .read_to_end(&mut raw)
            .ok()?;
        ver = crate::spine::version(&raw, binary).unwrap_or_default();
        if !binary && ver.is_empty() && !raw.windows(7).any(|s| s == b"\"bones\"") {
            return None;
        }
        stamp = group_stamp(p, stamp);
    }
    Some(Item {
        path: p.to_str()?.into(),
        kind: kind.into(),
        ver,
        stamp,
        ..Default::default()
    })
}
pub fn db(p: &Path) -> Result<Connection> {
    let mut conn = Connection::open(p)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA journal_mode=WAL;
 CREATE TABLE IF NOT EXISTS media(path TEXT PRIMARY KEY COLLATE NOCASE,kind TEXT,ver TEXT,stamp INTEGER,tags TEXT DEFAULT '',cats TEXT DEFAULT '',status INTEGER DEFAULT 0,hash TEXT);
 CREATE INDEX IF NOT EXISTS media_hash ON media(hash);
 CREATE TABLE IF NOT EXISTS prefs(k TEXT PRIMARY KEY,v TEXT);
 CREATE TABLE IF NOT EXISTS removed(path TEXT PRIMARY KEY COLLATE NOCASE,hash TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS roots(path TEXT PRIMARY KEY COLLATE NOCASE);")?;
    if conn.query_row(
        "SELECT count(*) FROM pragma_table_info('media') WHERE name='file_id'",
        [],
        |r| r.get::<_, i64>(0),
    )? == 0
    {
        conn.execute_batch("ALTER TABLE media ADD COLUMN file_id TEXT;")?;
    }
    if conn.query_row(
        "SELECT count(*) FROM pragma_table_info('media') WHERE name='grouped'",
        [],
        |r| r.get::<_, i64>(0),
    )? == 0
    {
        conn.execute_batch("ALTER TABLE media ADD COLUMN grouped INTEGER NOT NULL DEFAULT 0;")?;
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS media_identity ON media(file_id)")?;
    categories::migrate(&mut conn)?;
    Ok(conn)
}
pub fn set(c: &Connection, k: &str, v: &str) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO prefs VALUES(?,?)", [k, v])?;
    Ok(())
}
pub fn get(c: &Connection, k: &str) -> String {
    c.query_row("SELECT v FROM prefs WHERE k=?", [k], |r| r.get(0))
        .unwrap_or_default()
}
pub fn load(c: &Connection) -> Result<Vec<Item>> {
    let mut s=c.prepare("SELECT path,kind,ver,stamp,tags,(SELECT group_concat(category_id) FROM media_category WHERE path=media.path),status,hash IN (SELECT hash FROM media WHERE hash IS NOT NULL AND status=0 AND grouped=0 GROUP BY hash HAVING count(*)>1) FROM media WHERE grouped=0 ORDER BY path")?;
    let data = s.query_map([], |r| {
        Ok(Item {
            path: r.get(0)?,
            kind: r.get(1)?,
            ver: r.get(2)?,
            stamp: r.get(3)?,
            tags: r.get(4)?,
            cats: r
                .get::<_, Option<String>>(5)?
                .unwrap_or_default()
                .split(',')
                .filter(|x| !x.is_empty())
                .map(String::from)
                .collect(),
            status: r.get(6)?,
            dup: r.get::<_, Option<bool>>(7)?.unwrap_or(false),
        })
    })?;
    Ok(data.collect::<rusqlite::Result<_>>()?)
}
pub fn save(c: &Connection, m: &Item) -> Result<()> {
    c.execute("INSERT INTO media(path,kind,ver,stamp,tags) VALUES(?,?,?,?,?) ON CONFLICT(path) DO UPDATE SET grouped=0,kind=excluded.kind,ver=excluded.ver,stamp=excluded.stamp,status=0,hash=CASE WHEN stamp=excluded.stamp THEN hash END WHERE grouped<>0 OR stamp<>excluded.stamp OR status<>0",params![m.path,m.kind,m.ver,m.stamp,m.tags])?;
    for id in &m.cats {
        c.execute(
            "INSERT OR IGNORE INTO media_category VALUES(?,?)",
            params![m.path, id],
        )?;
    }
    Ok(())
}
pub fn save_details(
    c: &mut Connection,
    path: &str,
    tags: &str,
    cats: &BTreeSet<String>,
) -> Result<()> {
    let t = c.transaction()?;
    anyhow::ensure!(
        t.execute("UPDATE media SET tags=? WHERE path=?", params![tags, path])? == 1,
        "素材已不存在"
    );
    t.execute("DELETE FROM media_category WHERE path=?", [path])?;
    for id in cats {
        t.execute("INSERT INTO media_category VALUES(?,?)", params![path, id])?;
    }
    t.commit()?;
    Ok(())
}
pub fn scan(root: &Path) -> Vec<Item> {
    scan_grouped(root, &mut HashSet::new())
}
fn scan_grouped(root: &Path, hidden: &mut HashSet<PathBuf>) -> Vec<Item> {
    let mut out = Vec::new();
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
    {
        if let Some(m) = inspect(entry.path()) {
            if m.kind == "Spine" {
                if let Ok(a) = crate::spine::atlas(entry.path()) {
                    if let Ok(t) = fs::read_to_string(&a) {
                        for page in t.replace("\r\n", "\n").split("\n\n") {
                            if let Some(n) = page.trim().lines().next() {
                                let relative = Path::new(n.trim());
                                if relative
                                    .components()
                                    .all(|part| matches!(part, std::path::Component::Normal(_)))
                                {
                                    hidden.insert(a.parent().unwrap().join(relative));
                                }
                            }
                        }
                    }
                }
            }
            out.push(m);
        }
    }
    out.retain(|m| !hidden.contains(Path::new(&m.path)));
    out
}
pub enum Update {
    Refresh(Vec<Item>),
    Done(String),
}
fn identity(f: &fs::File) -> Option<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
    {
        return None;
    }
    Some(format!(
        "{}:{}:{}:{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}
fn remap_lists(c: &Connection, changes: &std::collections::HashMap<String, String>) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let raw = get(c, "lists");
    if raw.is_empty() {
        return Ok(());
    }
    let mut data: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(&raw)?;
    for items in data.values_mut() {
        for item in items.iter_mut() {
            if let Some(new) = changes.get(item) {
                *item = new.clone()
            }
        }
        let mut seen = HashSet::new();
        items.retain(|v| seen.insert(v.clone()));
    }
    set(c, "lists", &serde_json::to_string(&data)?)
}
fn hash(path: &str) -> Option<(String, Option<String>)> {
    let mut f = fs::File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some((h.finalize().to_string(), identity(&f)))
}
#[cfg(test)]
pub fn sync(path: &Path, roots: Vec<PathBuf>, tx: &Sender<Update>) -> Result<()> {
    sync_into(path, roots, tx, "", false).map(|_| ())
}
pub fn sync_into(
    path: &Path,
    mut roots: Vec<PathBuf>,
    tx: &Sender<Update>,
    category: &str,
    manual: bool,
) -> Result<String> {
    let mut c = db(path)?;
    let all_roots = roots.is_empty();
    if roots.is_empty() {
        roots = c
            .prepare("SELECT path FROM roots")?
            .query_map([], |r| r.get::<_, String>(0))?
            .flatten()
            .map(PathBuf::from)
            .collect()
    }
    let old = load(&c)?;
    let mut missing = vec![];
    let known: HashSet<_> = old.iter().map(|m| m.path.as_str()).collect();
    for m in &old {
        let p = Path::new(&m.path);
        if !all_roots && m.status == 0 && !roots.iter().any(|r| p.starts_with(r)) {
            continue;
        }
        let status = if p.is_file() {
            0
        } else if p.ancestors().last().is_some_and(Path::exists) {
            1
        } else {
            2
        };
        if status != m.status {
            c.execute(
                "UPDATE media SET status=? WHERE path=?",
                params![status, m.path],
            )?;
        }
        if status == 1 {
            missing.push(&m.path)
        }
    }
    let mut notify = std::time::Instant::now();
    let mut imported = HashSet::new();
    let mut empty_sources = 0;
    let mut removed = c
        .prepare("SELECT path,hash FROM removed")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?.to_ascii_lowercase(),
                r.get::<_, String>(1)?,
            ))
        })?
        .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
    for root in roots {
        let mut hidden = HashSet::new();
        let mut found = scan_grouped(&root, &mut hidden);
        // An atlas can arrive after its PNG. Keep explicitly organised images independent.
        if !hidden.is_empty() {
            let t = c.transaction()?;
            for page in hidden.into_iter().filter(|p| p.starts_with(&root)) {
                t.execute("UPDATE media SET grouped=1 WHERE path=? AND kind='图片' AND tags='' AND NOT EXISTS(SELECT 1 FROM media_category WHERE path=media.path) AND status=0",[page.to_string_lossy()])?;
            }
            t.commit()?;
        }
        if let Some(base) = path.parent().and_then(Path::parent) {
            let cache = base.join("Cache");
            if path.file_name().is_some_and(|x| x == "library.sqlite") {
                found.retain(|m| !Path::new(&m.path).starts_with(&cache));
            }
        }
        let mut restore = HashSet::new();
        if !removed.is_empty() {
            found.retain(|m| {
                let path = m.path.to_ascii_lowercase();
                let Some(previous) = removed.get(&path) else {
                    return true;
                };
                if !manual && hash(&m.path).is_none_or(|(digest, _)| digest == *previous) {
                    return false;
                }
                removed.remove(&path);
                restore.insert(m.path.clone());
                true
            });
        }
        for batch in found.chunks(512) {
            let t = c.transaction()?;
            for m in batch {
                save(&t, m)?;
                if restore.contains(&m.path) {
                    t.execute("DELETE FROM removed WHERE path=?", [&m.path])?;
                }
            }
            t.commit()?;
            if notify.elapsed().as_secs() >= 2 {
                if tx.send(Update::Refresh(load(&c)?)).is_err() {
                    return Ok(String::new());
                }
                notify = std::time::Instant::now();
            }
        }
        if manual && !all_roots {
            if found.is_empty() {
                empty_sources += 1;
            }
            imported.extend(found.into_iter().map(|m| m.path));
        }
    }
    let need = c
        .prepare("SELECT path FROM media WHERE (hash IS NULL OR file_id IS NULL) AND status=0")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !need.is_empty() {
        let _ = tx.send(Update::Refresh(load(&c)?));
    }
    for batch in need.chunks(100) {
        let values: Vec<_> = batch.iter().filter_map(|x| Some((x, hash(x)?))).collect();
        let t = c.transaction()?;
        for (file, (h, id)) in values {
            t.execute(
                "UPDATE media SET hash=?,file_id=? WHERE path=? AND status=0",
                params![h, id, file],
            )?;
        }
        t.commit()?;
    }
    // Only relink an unambiguous rename inside a monitored folder; never merge tagged records.
    let mut moves = std::collections::HashMap::new();
    let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for prev in missing {
        let candidates=t.prepare("SELECT path FROM media WHERE hash=(SELECT hash FROM media WHERE path=?1) AND path<>?1 AND grouped=0 LIMIT 2")?.query_map([prev],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if candidates.len() != 1 || known.contains(candidates[0].as_str()) {
            continue;
        }
        let new = &candidates[0];
        let changed=t.execute("UPDATE media SET tags=(SELECT tags FROM media WHERE path=?1)
        WHERE path=?2 AND status=0 AND tags='' AND NOT EXISTS(SELECT 1 FROM media_category WHERE path=media.path) AND file_id=(SELECT file_id FROM media WHERE path=?1 AND status=1)",params![prev,new])?;
        if changed == 1 {
            t.execute(
                "UPDATE media_category SET path=? WHERE path=?",
                params![new, prev],
            )?;
            t.execute("DELETE FROM media WHERE path=? AND status=1", [prev])?;
            moves.insert(prev.clone(), new.clone());
        }
    }
    remap_lists(&t, &moves)?;
    // Rename detection above needs an unclassified destination to restore old metadata.
    let count = imported.len();
    let mut assigned = 0;
    if !category.is_empty() && !imported.is_empty() {
        let mut assign = t.prepare(
            "INSERT OR IGNORE INTO media_category(path,category_id) SELECT path,?1 FROM media WHERE path=?2",
        )?;
        for file in imported {
            assigned += assign.execute(params![category, file])?;
        }
    }
    t.commit()?;
    let _ = tx.send(Update::Refresh(load(&c)?));
    let mut msg = if !manual {
        "已更新".into()
    } else if category.is_empty() {
        format!("已扫描 {count} 个素材")
    } else {
        format!(
            "已添加 {assigned} 个素材，跳过 {} 个已有或无效关联",
            count - assigned
        )
    };
    if empty_sources > 0 {
        msg += &format!(" · {empty_sources} 项未找到可导入素材");
    }
    Ok(msg)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage() -> Result<()> {
        let mut c = db(Path::new(":memory:"))?;
        let child = categories::Tree::create(&mut c, "", "游戏/战士")?;
        let tree = categories::Tree::load(&c)?;
        let root = &tree.rows[0].id;
        let mut m = Item {
            path: "C:/a.jpg".into(),
            tags: "红,战斗".into(),
            cats: BTreeSet::from([child]),
            ..Default::default()
        };
        save(&c, &m)?;
        m.tags.clear();
        save(&c, &m)?;
        let rows = load(&c)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].matches("#战斗|#其他 -#灰", "", &tree.branch(root, true), ""));
        assert!(!rows[0].matches("#战斗", "", &tree.branch(root, false), ""));
        Ok(())
    }
}

pub fn relink(c: &mut Connection, prev: &Item, m: &Item) -> Result<()> {
    anyhow::ensure!(m.kind == prev.kind, "请选择同一类型的素材");
    let t = c.transaction()?;
    let count=t.execute("UPDATE OR IGNORE media SET path=?,stamp=?,ver=?,status=0,hash=NULL,file_id=NULL WHERE path=? AND status<>0",params![m.path,m.stamp,m.ver,prev.path])?;
    if count == 0 {
        let tags: String = t.query_row(
            "SELECT tags FROM media WHERE path=? AND status=0",
            [&m.path],
            |r| r.get(0),
        )?;
        t.execute("INSERT OR IGNORE INTO media_category SELECT ?,category_id FROM media_category WHERE path=?",params![m.path,prev.path])?;
        let merge = |a: &str, b: &str| {
            a.split(',')
                .chain(b.split(','))
                .filter(|v| !v.is_empty())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(",")
        };
        anyhow::ensure!(
            t.execute("DELETE FROM media WHERE path=? AND status<>0", [&prev.path])? == 1,
            "原记录已恢复，请刷新"
        );
        t.execute(
            "UPDATE media SET tags=? WHERE path=?",
            params![merge(&tags, &prev.tags), m.path],
        )?;
    }
    remap_lists(
        &t,
        &std::collections::HashMap::from([(prev.path.clone(), m.path.clone())]),
    )?;
    t.commit()?;
    Ok(())
}
pub fn repair(c: &mut Connection, old: &Path, new: &Path) -> Result<usize> {
    anyhow::ensure!(old.is_absolute(), "原目录必须是绝对路径");
    let items = load(c)?;
    let t = c.transaction()?;
    let mut n = 0;
    let mut changes = std::collections::HashMap::new();
    for m in items.into_iter().filter(|m| m.status != 0) {
        let Ok(suffix) = Path::new(&m.path).strip_prefix(old) else {
            continue;
        };
        let Some(x) = inspect(&new.join(suffix)) else {
            continue;
        };
        if x.kind != m.kind {
            continue;
        }
        if t.execute("UPDATE OR IGNORE media SET path=?,stamp=?,ver=?,status=0,hash=NULL,file_id=NULL WHERE path=? AND status<>0",params![x.path,x.stamp,x.ver,m.path])?==1{
 changes.insert(m.path,x.path);n+=1;
 }
    }
    remap_lists(&t, &changes)?;
    if n > 0 {
        t.execute(
            "UPDATE OR IGNORE roots SET path=? WHERE path=?",
            params![new.to_string_lossy(), old.to_string_lossy()],
        )?;
    }
    t.commit()?;
    Ok(n)
}
#[test]
fn lifecycle() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "media-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_nanos()
    ));
    let dir = root.join("原始");
    fs::create_dir_all(&dir)?;
    let file = root.join("db");
    let mut c = db(&file)?;
    let (tx, _rx) = std::sync::mpsc::channel();
    let refresh = || sync(&file, vec![dir.clone()], &tx);
    fs::write(dir.join("a.png"), b"fixture")?;
    refresh()?;
    let id = crate::library::categories::Tree::create(&mut c, "", "test")?;
    c.execute("INSERT INTO media_category SELECT path,? FROM media", [&id])?;
    c.execute("UPDATE media SET tags='foo'", [])?;
    fs::rename(dir.join("a.png"), dir.join("b.png"))?;
    refresh()?;
    let m = load(&c)?;
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].tags, "foo");
    assert_eq!(m[0].name(), "b.png");
    fs::copy(dir.join("b.png"), dir.join("c.png"))?;
    refresh()?;
    assert!(load(&c)?.iter().all(|x| x.dup));
    fs::rename(&dir, root.join("新"))?;
    refresh()?;
    assert!(load(&c)?.iter().all(|m| m.status == 1));
    let mut c = c;
    assert_eq!(repair(&mut c, &dir, &root.join("新"))?, 2);
    assert_eq!(load(&c)?[0].cats, std::collections::BTreeSet::from([id]));
    drop(c);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
#[ignore = "synthetic performance check, cargo test --release bench_library -- --ignored --nocapture"]
fn bench_library() -> Result<()> {
    let allowed = BTreeSet::from(["1".into(), "2".into()]);
    use std::time::Instant;
    let c = db(Path::new(":memory:"))?;
    c.execute_batch("WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<100000)
 INSERT INTO media(path,kind,stamp,ver,tags) SELECT printf('D:/测试/%06d.png',i),CASE i%3 WHEN 0 THEN '图片' WHEN 1 THEN 'Spine' ELSE '音频' END,i,'4.2',CASE i%2 WHEN 0 THEN '战斗,像素' ELSE '战斗,未完成' END FROM seq; INSERT INTO categories(name) VALUES('角色'); INSERT INTO categories(parent_id,name) VALUES(1,'战士'); INSERT INTO media_category SELECT path,2 FROM media;")?;
    let now = Instant::now();
    let data = load(&c)?;
    assert_eq!(data.len(), 100000);
    eprintln!("100k in-memory SQLite read: {:?}", now.elapsed());
    let mut timings = Vec::new();
    for i in 0..100 {
        let q = ["#战斗 -#未完成", "#像素|#战斗", "012", "测试", "-#像素"][i % 5];
        let now = Instant::now();
        let n = data
            .iter()
            .filter(|m| m.matches(q, "", &allowed, ""))
            .count();
        if i % 5 == 0 {
            assert_eq!(n, 50000)
        }
        std::hint::black_box(n);
        timings.push(now.elapsed());
    }
    timings.sort();
    eprintln!("100 mixed filter evaluations p95: {:?}", timings[94]);
    Ok(())
}

#[test]
#[ignore = "temporarily map two unused Windows drive letters with subst"]
fn portable_repair() -> Result<()> {
    use std::process::Command;
    struct Mapping(String, String);
    fn subst() -> Command {
        Command::new(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/subst.exe"),
        )
    }
    impl Mapping {
        fn mount(letter: &str, folder: &Path) -> Result<Self> {
            anyhow::ensure!(
                subst().arg(letter).arg(folder).status()?.success(),
                "subst failed"
            );
            Ok(Self(letter.into(), folder.display().to_string()))
        }
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            let output = subst().output().unwrap();
            let line = format!("{}\\: => {}", self.0, self.1);
            if String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|s| s.trim().eq_ignore_ascii_case(&line))
            {
                assert!(subst().args([&self.0, "/D"]).status().unwrap().success());
            }
        }
    }
    let free: Vec<_> = ('G'..='Z')
        .rev()
        .map(|x| format!("{x}:"))
        .filter(|d| !Path::new(&format!("{d}\\")).exists())
        .take(2)
        .collect();
    anyhow::ensure!(free.len() == 2, "need two unused drives");
    let base = std::env::current_dir()?
        .join("target")
        .join(format!("drive-test-{}", std::process::id()));
    anyhow::ensure!(
        base.to_string_lossy().is_ascii(),
        "subst verification requires an ASCII workspace"
    );
    fs::create_dir(&base)?;
    fs::create_dir(base.join("assets"))?;
    fs::create_dir(base.join("Cache"))?;
    fs::copy("target/fixtures/pattern.png", base.join("assets/原件.png"))?;
    let file = base.join("library.sqlite");
    let mut c = db(&file)?;
    let (tx, _rx) = std::sync::mpsc::channel();
    let old = PathBuf::from(format!("{}\\assets", free[0]));
    let new = PathBuf::from(format!("{}\\assets", free[1]));
    c.execute("INSERT INTO roots VALUES(?)", [old.to_string_lossy()])?;
    let update = || sync(&file, vec![], &tx);
    let map = Mapping::mount(&free[0], &base)?;
    update()?;
    let id = crate::library::categories::Tree::create(&mut c, "", "A/B")?;
    c.execute("INSERT INTO media_category SELECT path,? FROM media", [&id])?;
    c.execute("UPDATE media SET tags='test'", [])?;
    let cache = base.join("Cache");
    let image = crate::media::thumb(&cache, &load(&c)?[0])?;
    drop(map);
    update()?;
    let offline = load(&c)?;
    assert_eq!(offline[0].status, 2);
    assert_eq!(image, crate::media::thumb(&cache, &offline[0])?);
    let map = Mapping::mount(&free[0], &base)?;
    update()?;
    assert_eq!(load(&c)?[0].status, 0);
    drop(map);
    let map = Mapping::mount(&free[1], &base)?;
    update()?;
    assert_eq!(repair(&mut c, &old, &new)?, 1);
    update()?;
    let row = load(&c)?.remove(0);
    assert_eq!(row.tags, "test");
    assert_eq!(row.cats, std::collections::BTreeSet::from([id]));
    assert_eq!(row.status, 0);
    assert!(Path::new(&row.path).starts_with(&new));
    assert_eq!(
        c.query_row("SELECT path FROM roots", [], |r| r.get::<_, String>(0))?,
        new.to_string_lossy()
    );
    eprintln!("{} offline, restored, remapped to {}", free[0], free[1]);
    drop(c);
    drop(map);
    assert!(!new.exists());
    fs::remove_dir_all(base)?;
    Ok(())
}
