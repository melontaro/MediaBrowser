use super::{params, set, Connection, Result};
use anyhow::{ensure, Context};
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, BTreeSet};

pub type Filter = (String, String, String, bool, String);
pub type Smart = BTreeMap<String, Filter>;
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Category {
    Virtual(String),
    Smart(String),
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: String,
    pub parent: String,
    pub name: String,
    pub path: String,
    pub depth: usize,
}
#[derive(Default, Clone)]
pub struct Tree {
    pub rows: Vec<Node>,
}

fn pref<T: serde::de::DeserializeOwned + Default>(c: &Connection, key: &str) -> Result<T> {
    let raw: Option<String> = c
        .query_row("SELECT v FROM prefs WHERE k=?", [key], |r| r.get(0))
        .optional()?;
    match raw {
        Some(s) => Ok(serde_json::from_str(&s).with_context(|| format!("无法读取 {key}"))?),
        None => Ok(T::default()),
    }
}

pub fn migrate(c: &mut Connection) -> Result<()> {
    c.execute_batch("PRAGMA foreign_keys=ON;")?;
    if pref::<u32>(c, "category_schema")? == 1 {
        return Ok(());
    }
    let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // A second opener may have completed the migration while we waited for the writer.
    if pref::<u32>(&t, "category_schema")? == 1 {
        return Ok(());
    }
    t.execute_batch(
        "CREATE TABLE categories(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        parent_id INTEGER REFERENCES categories(id),
        name TEXT NOT NULL CHECK(length(name)>0));
        CREATE UNIQUE INDEX sibling_name ON categories(ifnull(parent_id,0),name);
        CREATE INDEX category_parent ON categories(parent_id);
        CREATE TABLE media_category(
        path TEXT COLLATE NOCASE REFERENCES media(path) ON DELETE CASCADE ON UPDATE CASCADE,
        category_id INTEGER NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
        PRIMARY KEY(path,category_id)) WITHOUT ROWID;
        CREATE INDEX category_media ON media_category(category_id);",
    )?;
    let mut ids = BTreeMap::new();
    let mut resolve = |path: &str| -> Result<String> {
        ensure!(!path.is_empty(), "分类路径为空");
        let mut prefix = String::new();
        let mut parent = None;
        for name in path.split('/') {
            validate(name)?;
            if !prefix.is_empty() {
                prefix.push('/')
            }
            prefix.push_str(name);
            parent = Some(if let Some(&id) = ids.get(&prefix) {
                id
            } else {
                t.execute(
                    "INSERT INTO categories(parent_id,name) VALUES(?,?)",
                    params![parent, name],
                )?;
                let id = t.last_insert_rowid();
                ids.insert(prefix.clone(), id);
                id
            });
        }
        Ok(parent.context("无效分类")?.to_string())
    };
    for path in pref::<Vec<String>>(&t, "categories")? {
        resolve(&path)?;
    }
    {
        let mut q = t.prepare("SELECT path,cats FROM media WHERE cats<>''")?;
        let mut link = t.prepare("INSERT OR IGNORE INTO media_category VALUES(?,?)")?;
        for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (file, paths) = row?;
            for path in paths.split(',').filter(|x| !x.is_empty()) {
                link.execute(params![file, resolve(path)?])?;
            }
        }
    }
    let mut smart: Smart = pref(&t, "smart")?;
    for f in smart.values_mut() {
        if !f.2.is_empty() {
            f.2 = resolve(&f.2)?
        }
    }
    set(&t, "smart", &serde_json::to_string(&smart)?)?;
    if let Some(Category::Virtual(path)) = pref(&t, "last_category")? {
        let last = ids.get(&path).map(|id| Category::Virtual(id.to_string()));
        set(&t, "last_category", &serde_json::to_string(&last)?)?;
    }
    t.execute("UPDATE media SET cats='' WHERE cats<>''", [])?;
    t.execute("DELETE FROM prefs WHERE k='categories'", [])?;
    set(&t, "category_schema", "1")?;
    t.commit()?;
    Ok(())
}

fn validate(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && !name.contains(['/', ',']),
        "名称不能为空或包含 / 和逗号"
    );
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Impact {
    pub ids: BTreeSet<String>,
    pub files: usize,
    pub smart: Vec<String>,
}
impl Impact {
    pub fn confirm(&self) -> bool {
        self.ids.len() > 1 || self.files > 0
    }
}

impl Tree {
    pub fn load(c: &Connection) -> Result<Self> {
        let mut children: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        let mut q=c.prepare("SELECT CAST(id AS TEXT),ifnull(CAST(parent_id AS TEXT),''),name FROM categories ORDER BY name DESC")?;
        let mut total = 0;
        for row in q.query_map([], |r| {
            Ok(Node {
                id: r.get(0)?,
                parent: r.get(1)?,
                name: r.get(2)?,
                path: String::new(),
                depth: 0,
            })
        })? {
            let n = row?;
            children.entry(n.parent.clone()).or_default().push(n);
            total += 1;
        }
        let mut rows = Vec::new();
        let mut stack = children.remove("").unwrap_or_default();
        while let Some(mut n) = stack.pop() {
            n.path.push_str(&n.name);
            for mut child in children.remove(&n.id).unwrap_or_default() {
                child.depth = n.depth + 1;
                child.path = format!("{}/", n.path);
                stack.push(child);
            }
            rows.push(n);
        }
        ensure!(rows.len() == total, "分类层级异常");
        Ok(Self { rows })
    }
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.rows.iter().find(|n| n.id == id)
    }
    pub fn branch(&self, id: &str, sub: bool) -> BTreeSet<String> {
        let mut ids = BTreeSet::new();
        if !id.is_empty() {
            ids.insert(id.to_string());
        }
        if sub && !id.is_empty() {
            for n in &self.rows {
                if ids.contains(&n.parent) {
                    ids.insert(n.id.clone());
                }
            }
        }
        ids
    }
    pub fn create(c: &mut Connection, parent: &str, path: &str) -> Result<String> {
        let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut p = parent.to_owned();
        let mut parts = path.split('/').map(str::trim).peekable();
        while let Some(name) = parts.next() {
            validate(name)?;
            let existing: Option<i64> = t
                .query_row(
                    "SELECT id FROM categories WHERE parent_id IS nullif(?,'') AND name=?",
                    params![p, name],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                ensure!(parts.peek().is_some(), "同级分类名称已存在");
                p = id.to_string();
            } else {
                t.execute(
                    "INSERT INTO categories(parent_id,name) VALUES(nullif(?,''),?)",
                    params![p, name],
                )?;
                p = t.last_insert_rowid().to_string();
            }
        }
        t.commit()?;
        Ok(p)
    }
    pub fn check(&self, id: &str, parent: &str, name: &str) -> Result<()> {
        validate(name)?;
        ensure!(self.node(id).is_some(), "分类不存在");
        ensure!(
            parent.is_empty() || self.node(parent).is_some(),
            "目标不存在"
        );
        ensure!(
            !self.branch(id, true).contains(parent),
            "不能移动到自身或下级分类"
        );
        ensure!(
            !self
                .rows
                .iter()
                .any(|n| n.parent == parent && n.name == name && n.id != id),
            "同级分类名称已存在"
        );
        Ok(())
    }
    pub fn change(c: &mut Connection, id: &str, parent: &str, name: &str) -> Result<()> {
        let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::load(&t)?.check(id, parent, name.trim())?;
        t.execute(
            "UPDATE categories SET parent_id=nullif(?,''),name=? WHERE id=?",
            params![parent, name.trim(), id],
        )?;
        t.commit()?;
        Ok(())
    }
    pub fn impact(&self, c: &Connection, id: &str, imports: &[&str]) -> Result<Impact> {
        ensure!(self.node(id).is_some(), "分类不存在");
        let ids = self.branch(id, true);
        ensure!(
            !imports.iter().any(|id| ids.contains(*id)),
            "有正在导入或排队的任务，暂时无法删除目标分类或其上级"
        );
        let files=c.query_row("WITH RECURSIVE branch(id) AS (SELECT id FROM categories WHERE id=? UNION ALL SELECT c.id FROM categories c JOIN branch b ON c.parent_id=b.id)
        SELECT count(DISTINCT path) FROM media_category WHERE category_id IN branch",[id],|r|r.get(0))?;
        let smart = pref::<Smart>(c, "smart")?
            .into_iter()
            .filter_map(|(k, f)| ids.contains(&f.2).then_some(k))
            .collect();
        Ok(Impact { ids, files, smart })
    }
    pub fn delete(
        c: &mut Connection,
        id: &str,
        imports: &[&str],
        expected: &Impact,
    ) -> Result<Smart> {
        let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let tree = Self::load(&t)?;
        ensure!(
            &tree.impact(&t, id, imports)? == expected,
            "分类内容已变化，请重新确认"
        );
        let mut smart: Smart = pref(&t, "smart")?;
        smart.retain(|_, f| !expected.ids.contains(&f.2));
        set(&t, "smart", &serde_json::to_string(&smart)?)?;
        let clear = match pref::<Option<Category>>(&t, "last_category")? {
            Some(Category::Virtual(v)) => expected.ids.contains(&v),
            Some(Category::Smart(v)) => !smart.contains_key(&v),
            None => false,
        };
        if clear {
            set(&t, "last_category", "null")?;
        }
        // Delete children first without depending on SQLite's trigger depth limit.
        for n in tree
            .rows
            .iter()
            .rev()
            .filter(|n| expected.ids.contains(&n.id))
        {
            t.execute("DELETE FROM categories WHERE id=?", [&n.id])?;
        }
        t.commit()?;
        Ok(smart)
    }
}

#[derive(Default, Debug)]
pub struct Assigned {
    pub changed: std::collections::HashSet<String>,
    pub duplicates: usize,
    pub invalid: usize,
}

// Validate against the database again: the source snapshot can predate a scan.
pub fn assign(
    c: &mut Connection,
    paths: &[String],
    source: Option<&str>,
    target: &str,
) -> Result<Assigned> {
    let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        t.prepare("SELECT 1 FROM categories WHERE id=?")?
            .exists([target])?,
        "目标分类已不存在"
    );
    let mut result = Assigned::default();
    {
        let mut eligible = t.prepare(
            "SELECT 1 FROM media WHERE path=?1 AND grouped=0 AND
          (?2 IS NULL OR EXISTS(SELECT 1 FROM media_category WHERE path=?1 AND category_id=?2))",
        )?;
        let mut add = t.prepare("INSERT OR IGNORE INTO media_category VALUES(?,?)")?;
        let mut remove = t.prepare("DELETE FROM media_category WHERE path=? AND category_id=?")?;
        for path in paths {
            if !eligible.exists(params![path, source])? {
                result.invalid += 1;
                continue;
            }
            if source == Some(target) {
                result.duplicates += 1;
                continue;
            }
            let added = add.execute(params![path, target])?;
            if let Some(from) = source {
                ensure!(remove.execute(params![path, from])? == 1, "来源分类已变化");
            } else if added == 0 {
                result.duplicates += 1;
                continue;
            }
            result.changed.insert(path.clone());
        }
    }
    t.commit()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{db, get, load, save_details};
    use std::path::Path;
    fn legacy() -> Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE prefs(k TEXT PRIMARY KEY,v TEXT);
        CREATE TABLE media(path TEXT PRIMARY KEY COLLATE NOCASE,cats TEXT,tags TEXT);
        INSERT INTO media VALUES('file','电影/科幻,收藏/科幻','保留');",
        )?;
        set(&c, "categories", r#"["空分类","电影/科幻","收藏/科幻"]"#)?;
        set(&c, "last_category", r#"{"Virtual":"电影/科幻"}"#)?;
        set(
            &c,
            "smart",
            r##"{"高清":["#电影","图片","电影/科幻",true,""]}"##,
        )?;
        Ok(c)
    }
    #[test]
    fn migrate_and_retry() -> Result<()> {
        let mut c = legacy()?;
        c.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON media BEGIN SELECT RAISE(ABORT,'模拟写入失败'); END;")?;
        assert!(migrate(&mut c).is_err());
        assert!(get(&c, "category_schema").is_empty());
        assert!(get(&c, "smart").contains("电影/科幻"));
        assert_eq!(
            c.query_row("SELECT cats FROM media", [], |r| r.get::<_, String>(0))?,
            "电影/科幻,收藏/科幻"
        );
        c.execute_batch("DROP TRIGGER fail")?;
        migrate(&mut c)?;
        let tree = Tree::load(&c)?;
        assert_eq!(tree.rows.len(), 5);
        let id = &tree.rows.iter().find(|n| n.path == "电影/科幻").unwrap().id;
        assert!(matches!(pref(&c,"last_category")?,Some(Category::Virtual(v)) if v==*id));
        migrate(&mut c)?;
        let smart: Smart = pref(&c, "smart")?;
        assert_eq!(&smart["高清"].2, id);
        assert_eq!(smart["高清"].0, "#电影");
        let count: i64 = c.query_row(
            "SELECT count(*) FROM media_category WHERE path='file'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 2);
        assert_eq!(Tree::load(&c)?.rows.len(), 5);
        Ok(())
    }
    #[test]
    fn move_import_and_delete() -> Result<()> {
        let mut c = db(Path::new(":memory:"))?;
        let root = Tree::create(&mut c, "", "电影")?;
        let id = Tree::create(&mut c, &root, "科幻")?;
        let child = Tree::create(&mut c, &id, "星际/远航")?;
        let other = Tree::create(&mut c, &root, "科幻片")?;
        let dest = Tree::create(&mut c, "", "收藏")?;
        let same = Tree::create(&mut c, &dest, "科幻")?;
        assert!(Tree::create(&mut c, "", "电影/科幻").is_err());
        assert!(Tree::create(&mut c, "", "电影").is_err());
        assert!(Tree::change(&mut c, &id, &root, "科幻片").is_err());
        assert!(Tree::change(&mut c, &id, &dest, "科幻").is_err());
        assert!(Tree::change(&mut c, &id, &child, "新名").is_err());
        assert!(Tree::change(&mut c, &id, &id, "新名").is_err());
        c.execute(
            "INSERT INTO media(path,kind,stamp,ver) VALUES('file','图片',1,'')",
            [],
        )?;
        save_details(
            &mut c,
            "file",
            "保留",
            &BTreeSet::from([id.clone(), child.clone(), other.clone()]),
        )?;
        let filter = |i: &str| {
            (
                "".to_owned(),
                "".to_owned(),
                i.to_owned(),
                true,
                "".to_owned(),
            )
        };
        let smart = Smart::from([
            ("分支".into(), filter(&id)),
            ("后代".into(), filter(&child)),
            ("类似".into(), filter(&other)),
            ("空".into(), filter(&same)),
        ]);
        set(&c, "smart", &serde_json::to_string(&smart)?)?;
        set(&c, "last_category", r#"{"Smart":"后代"}"#)?;
        let old = Tree::load(&c)?;
        assert!(old.impact(&c, &root, &[&child]).is_err());
        Tree::change(&mut c, &id, &dest, "宇宙")?;
        let tree = Tree::load(&c)?;
        assert_eq!(tree.node(&child).unwrap().path, "收藏/宇宙/星际/远航");
        assert!(!tree.branch(&root, true).contains(&child));
        assert!(tree.branch(&dest, true).contains(&child));
        assert!(tree.impact(&c, &root, &[&child]).is_ok());
        assert!(tree.impact(&c, &dest, &[&child]).is_err());
        let empty = tree.impact(&c, &same, &[])?;
        assert!(!empty.confirm());
        assert!(!Tree::delete(&mut c, &same, &[], &empty)?.contains_key("空"));
        let impact = tree.impact(&c, &id, &[])?;
        assert!(impact.confirm());
        assert_eq!(
            (impact.ids.len(), impact.files, impact.smart.len()),
            (3, 1, 2)
        );
        assert!(Tree::delete(&mut c, &id, &[&child], &impact).is_err());
        c.execute_batch("CREATE TRIGGER fail BEFORE DELETE ON categories BEGIN SELECT RAISE(ABORT,'失败'); END;")?;
        assert!(Tree::delete(&mut c, &id, &[], &impact).is_err());
        assert_eq!(tree.impact(&c, &id, &[])?, impact);
        assert_eq!(load(&c)?[0].cats.len(), 3);
        c.execute_batch("DROP TRIGGER fail")?;
        let kept = Tree::delete(&mut c, &id, &[], &impact)?;
        assert_eq!(kept.keys().collect::<Vec<_>>(), ["类似"]);
        assert_eq!(get(&c, "last_category"), "null");
        let m = load(&c)?.remove(0);
        assert_eq!(m.cats, BTreeSet::from([other]));
        assert_eq!(m.tags, "保留");
        assert!(Tree::load(&c)?.node(&child).is_none());
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn bulk_assignment() -> Result<()> {
    let mut c = super::db(std::path::Path::new(":memory:"))?;
    let from = Tree::create(&mut c, "", "来源")?;
    let target = Tree::create(&mut c, "", "目标")?;
    let sub = Tree::create(&mut c, &from, "下级")?;
    c.execute_batch(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<10000)
        INSERT INTO media(path,tags) SELECT 'item'||n,'保留' FROM seq;",
    )?;
    c.execute(
        "INSERT INTO media_category SELECT path,? FROM media WHERE rowid<=18",
        [&from],
    )?;
    c.execute(
        "INSERT INTO media_category SELECT path,? FROM media WHERE rowid<=20",
        [&sub],
    )?;
    let paths: Vec<_> = (1..=10000).map(|i| format!("item{i}")).collect();
    assert_eq!(assign(&mut c, &paths[..1], None, &target)?.changed.len(), 1);
    assert_eq!(assign(&mut c, &paths[..1], None, &target)?.duplicates, 1);
    let report = assign(&mut c, &paths[..20], Some(&from), &target)?;
    assert_eq!((report.changed.len(), report.invalid), (18, 2));
    let count = |db: &Connection, id: &str| {
        db.query_row(
            "SELECT count(*) FROM media_category WHERE category_id=?",
            [id],
            |r| r.get::<_, usize>(0),
        )
    };
    assert_eq!(count(&c, &from)?, 0);
    assert_eq!(count(&c, &target)?, 18);
    assert_eq!(count(&c, &sub)?, 20);
    assert_eq!(
        assign(&mut c, &paths[..18], Some(&target), &target)?.duplicates,
        18
    );
    c.execute_batch("CREATE TRIGGER fail BEFORE DELETE ON media_category WHEN old.path='item2' BEGIN SELECT RAISE(ABORT,'失败');END;")?;
    assert!(assign(&mut c, &paths[..18], Some(&target), &from).is_err());
    assert_eq!(count(&c, &from)?, 0);
    assert_eq!(count(&c, &target)?, 18);
    c.execute_batch("DROP TRIGGER fail")?;
    for n in [100, 10000] {
        let start = std::time::Instant::now();
        let report = assign(&mut c, &paths[..n], None, &target)?;
        eprintln!(
            "批量追加 {n} 项，新增 {}，重复 {}，耗时 {:?}",
            report.changed.len(),
            report.duplicates,
            start.elapsed()
        );
        assert_eq!(report.changed.len() + report.duplicates, n);
        assert_eq!(count(&c, &target)?, n);
    }
    assert_eq!(
        c.query_row("SELECT count(*) FROM media WHERE tags='保留'", [], |r| {
            r.get::<_, usize>(0)
        })?,
        10000
    );
    Ok(())
}
