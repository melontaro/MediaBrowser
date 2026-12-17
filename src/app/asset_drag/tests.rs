use super::*;
use std::fs;
fn wait(a: &mut App, ctx: &Context) -> anyhow::Result<()> {
    let start = Instant::now();
    while a.busy || a.drag.waiting() > 0 {
        a.poll_scan(ctx);
        anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "导入超时");
        std::thread::sleep(Duration::from_millis(5));
    }
    a.refresh();
    Ok(())
}
fn setup(ctx: &Context) -> anyhow::Result<(App, PathBuf)> {
    let dir = std::env::temp_dir().join(format!(
        "mb-drop-{}-{:?}-{}",
        std::process::id(),
        std::thread::current().id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let mut app = App::new(ctx, dir.join("db"), dir.join("Cache"))?;
    wait(&mut app, ctx)?;
    Ok((app, dir))
}
#[test]
fn queued_imports() -> anyhow::Result<()> {
    let ctx = Context::default();
    let (mut a, dir) = setup(&ctx)?;
    let parent = Tree::create(&mut a.db, "", "A")?;
    let target = Tree::create(&mut a.db, &parent, "Child")?;
    let other = Tree::create(&mut a.db, "", "B")?;
    a.cats = Tree::load(&a.db)?;
    let mut files = vec![];
    for name in ["a.png", "b.png", "c.png", "d.png"] {
        let p = dir.join(name);
        fs::write(&p, b"data")?;
        files.push(p);
    }
    a.start_scan(&ctx, vec![files[0].clone()], other.clone(), true);
    a.start_scan(&ctx, vec![files[1].clone()], target.clone(), true);
    a.start_scan(&ctx, vec![files[2].clone()], target.clone(), true);
    a.start_scan(&ctx, vec![files[3].clone()], String::new(), true);
    assert_eq!(a.drag.waiting(), 3);
    let locked = |app: &App, id: &str| {
        app.cats
            .impact(&app.db, id, &app.drag.targets(&app.importing))
            .is_err()
    };
    assert!(locked(&a, &parent) && locked(&a, &target));
    Tree::change(&mut a.db, &target, &other, "new")?;
    a.cats = Tree::load(&a.db)?;
    assert!(!locked(&a, &parent));
    let start = Instant::now();
    for remaining in [2, 1, 0] {
        while a.drag.waiting() > remaining {
            a.poll_scan(&ctx);
            assert!(start.elapsed() < Duration::from_secs(15));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(locked(&a, &other), remaining > 0);
        assert_eq!(locked(&a, &target), remaining > 0);
    }
    wait(&mut a, &ctx)?;
    assert_eq!(a.all.len(), 4);
    assert_eq!(a.all[0].cats, BTreeSet::from([other]));
    for item in &a.all[1..3] {
        assert_eq!(item.cats, BTreeSet::from([target.clone()]));
    }
    assert!(a.all[3].cats.is_empty());
    assert_eq!(a.drag.recent.len(), 4);
    a.drag.enqueue(vec![files[0].clone()], target.clone());
    assert!(locked(&a, &target));
    a.drag.queue.pop_front();
    assert!(!locked(&a, &target));
    drop(a);
    fs::remove_dir_all(dir)?;
    Ok(())
}

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>, shift: bool) -> Map<Pos2> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1050., 690.))),
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
        events,
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| {
        app.begin_asset_frame(ctx);
        SidePanel::left("test-side")
            .exact_width(220.)
            .show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| app.category_tree(ui));
            });
        app.finish_asset_frame(ctx);
        CentralPanel::default().show(ctx, |ui| app.browser(ui));
        app.import_dialog(ctx);
    });
    output
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5)),
            _ => None,
        })
        .collect()
}
fn drag(ctx: &Context, a: &mut App, from: Pos2, to: Pos2, shift: bool) {
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
    };
    frame(
        ctx,
        a,
        vec![Event::PointerMoved(from), button(from, true)],
        shift,
    );
    frame(
        ctx,
        a,
        vec![Event::PointerMoved(from + vec2(15., 0.))],
        shift,
    );
    assert!(DragAndDrop::has_payload_of_type::<Payload>(ctx));
    frame(ctx, a, vec![Event::PointerMoved(to)], shift);
    frame(ctx, a, vec![button(to, false)], shift);
}
#[test]
fn grid_list_and_disk() -> anyhow::Result<()> {
    let ctx = Context::default();
    theme::install(&ctx);
    let (mut a, dir) = setup(&ctx)?;
    let src = Tree::create(&mut a.db, "", "Source")?;
    let sub = Tree::create(&mut a.db, &src, "Child")?;
    let target = Tree::create(&mut a.db, "", "Target")?;
    let other = Tree::create(&mut a.db, "", "Other")?;
    a.cats = Tree::load(&a.db)?;
    for (name, id) in [("alpha.png", &src), ("beta.png", &sub)] {
        let file = dir.join(name);
        fs::write(&file, b"data")?;
        save(
            &a.db,
            &Item {
                path: file.to_string_lossy().into_owned(),
                kind: "图片".into(),
                cats: BTreeSet::from([id.clone()]),
                ..Default::default()
            },
        )?;
    }
    a.reload();
    a.select_category(Category::Virtual(src.clone()));
    a.refresh();
    a.grid = true;
    a.selection.paths.insert(a.all[0].path.clone());
    a.start_asset_drag(&ctx, &a.all[1]);
    let single = DragAndDrop::take_payload::<Payload>(&ctx).unwrap();
    assert_eq!(single.paths, vec![a.all[1].path.clone()]);
    assert!(a.drop_assets(&ctx, &single, &target, true).is_err());
    assert!(!a.all[1].cats.contains(&target));
    a.selection.paths = a.all.iter().map(|m| m.path.clone()).collect();
    a.activate(&ctx, a.all[0].clone(), false);
    a.tag = "未保存".into();
    a.cat.insert(other.clone());
    frame(&ctx, &mut a, vec![], false);
    let labels = frame(&ctx, &mut a, vec![], false);
    drag(&ctx, &mut a, labels["alpha.png"], labels["Target"], false);
    assert!(a.all.iter().all(|m| m.cats.contains(&target)), "{}", a.note);
    assert!(a.cat.contains(&target) && a.cat.contains(&other));
    assert_eq!(a.tag, "未保存");
    save_details(&mut a.db, &a.all[0].path, &a.tag, &a.cat)?;
    a.grid = false;
    frame(&ctx, &mut a, vec![], false);
    let labels = frame(&ctx, &mut a, vec![], false);
    drag(&ctx, &mut a, labels["alpha.png"], labels["Target"], true);
    assert!(a.note.contains("跳过 1"), "{}", a.note);
    let rows = load(&a.db)?;
    assert_eq!(
        rows[0].cats,
        BTreeSet::from([target.clone(), other.clone()])
    );
    assert!(rows[1].cats.contains(&sub));
    assert_eq!(a.ids.len(), 1);
    a.reset();
    a.selection.clear_paths();
    a.disk = Some(scan(&dir));
    a.refresh();
    a.selection.paths = a.data().iter().map(|m| m.path.clone()).collect();
    let labels = frame(&ctx, &mut a, vec![], false);
    assert!(!labels.contains_key("删除所选…"));
    drag(&ctx, &mut a, labels["alpha.png"], labels["Other"], false);
    wait(&mut a, &ctx)?;
    assert!(a.all.iter().all(|m| m.cats.contains(&other)));
    assert!(a.disk.is_some());
    drop(a);
    fs::remove_dir_all(dir)?;
    Ok(())
}
fn click(ctx: &Context, a: &mut App, pos: Pos2) {
    frame(ctx, a, vec![Event::PointerMoved(pos)], false);
    for pressed in [true, false] {
        frame(
            ctx,
            a,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
            false,
        );
    }
}

#[test]
fn external_and_picker() -> anyhow::Result<()> {
    let ctx = Context::default();
    theme::install(&ctx);
    let (mut a, dir) = setup(&ctx)?;
    let target = Tree::create(&mut a.db, "", "Target")?;
    let current = Tree::create(&mut a.db, "", "Current")?;
    a.cats = Tree::load(&a.db)?;
    a.select_category(Category::Virtual(current.clone()));
    let p = dir.join("a.png");
    let q = dir.join("b.png");
    let folder = dir.join("batch");
    fs::create_dir(&folder)?;
    for f in [&p, &q, &folder.join("c.png")] {
        fs::write(f, b"source")?;
    }
    frame(&ctx, &mut a, vec![], false);
    let labels = frame(&ctx, &mut a, vec![], false);
    let external = |a: &mut App, path: &PathBuf, pos: Option<Pos2>, release: bool| {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1050., 690.))),
            ..Default::default()
        };
        if release {
            input.dropped_files.push(DroppedFile {
                path: Some(path.clone()),
                ..Default::default()
            })
        } else {
            input.hovered_files.push(HoveredFile {
                path: Some(path.clone()),
                ..Default::default()
            })
        }
        let _ = ctx.run(input, |ctx| {
            a.begin_with_cursor(ctx, || (pos, false));
            SidePanel::left("test-side")
                .exact_width(220.)
                .show(ctx, |ui| {
                    ScrollArea::vertical().show(ui, |ui| a.category_tree(ui));
                });
            a.finish_asset_frame(ctx);
            a.import_dialog(ctx);
        });
    };
    let hit = Some(labels["Target"]);
    external(&mut a, &p, hit, false);
    external(&mut a, &p, hit, true);
    assert!(!a.drag.modal());
    wait(&mut a, &ctx)?;
    assert_eq!(a.all[0].cats, BTreeSet::from([target]));
    assert_eq!(a.filter.2, current);
    external(&mut a, &q, hit, false);
    external(&mut a, &q, Some(labels["Current"]), true);
    assert!(a.drag.modal() && !a.busy);
    let labels = frame(&ctx, &mut a, vec![], false);
    click(&ctx, &mut a, labels["取消"]);
    assert!(!a.drag.modal() && !a.busy);
    assert_eq!(load(&a.db)?.len(), 1);
    external(&mut a, &q, None, true);
    let labels = frame(&ctx, &mut a, vec![], false);
    click(&ctx, &mut a, labels["仅入库，不指定分类"]);
    let labels = frame(&ctx, &mut a, vec![], false);
    click(&ctx, &mut a, labels["确认导入"]);
    wait(&mut a, &ctx)?;
    assert_eq!(a.all.len(), 2);
    assert!(a.all[1].cats.is_empty());
    external(&mut a, &folder, None, true);
    a.drag.picker.as_mut().unwrap().name = "新建测试".into();
    let labels = frame(&ctx, &mut a, vec![], false);
    click(&ctx, &mut a, labels["新建分类"]);
    frame(&ctx, &mut a, vec![], false);
    let labels = frame(&ctx, &mut a, vec![], false);
    click(&ctx, &mut a, labels["确认导入"]);
    wait(&mut a, &ctx)?;
    let id = &a
        .cats
        .rows
        .iter()
        .find(|n| n.name == "新建测试")
        .unwrap()
        .id;
    assert!(
        a.all
            .iter()
            .any(|m| m.name() == "c.png" && m.cats.contains(id)),
        "{} {:?} {:?} {:?}",
        a.note,
        a.all,
        a.drag.picker.as_ref().map(|p| &p.target),
        labels
    );
    drop(a);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn expand_scroll_and_cancel() -> anyhow::Result<()> {
    let ctx = Context::default();
    let (mut a, dir) = setup(&ctx)?;
    Tree::create(&mut a.db, "", "Alpha/Child")?;
    for n in 0..45 {
        Tree::create(&mut a.db, "", &format!("Row{n:02}"))?;
    }
    a.cats = Tree::load(&a.db)?;
    frame(&ctx, &mut a, vec![], false);
    let labels = frame(&ctx, &mut a, vec![], false);
    click(&ctx, &mut a, labels["▾"]);
    let labels = frame(&ctx, &mut a, vec![], false);
    assert!(!labels.contains_key("Child"));
    DragAndDrop::set_payload(
        &ctx,
        Payload {
            paths: vec!["x".into()],
            source: String::new(),
            disk: false,
            direct: 0,
        },
    );
    let pos = labels["Alpha"];
    let labels = frame(&ctx, &mut a, vec![Event::PointerMoved(pos)], false);
    assert!(!labels.contains_key("Child"));
    for _ in 0..42 {
        frame(&ctx, &mut a, vec![], false);
    }
    assert!(frame(&ctx, &mut a, vec![], false).contains_key("Child"));
    frame(
        &ctx,
        &mut a,
        vec![Event::PointerMoved(pos2(80., 677.))],
        false,
    );
    for _ in 0..40 {
        frame(&ctx, &mut a, vec![], false);
    }
    assert!(!frame(&ctx, &mut a, vec![], false).contains_key("Alpha"));
    frame(
        &ctx,
        &mut a,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        false,
    );
    assert!(!DragAndDrop::has_any_payload(&ctx));
    assert!(a.drag.hit.is_none() && !a.busy);
    drop(a);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn external_coordinates() {
    for scale in [1., 1.25, 1.5, 2.] {
        let rect = Rect::from_min_size(pos2(-800., 80.), vec2(800., 600.));
        assert_eq!(
            client_position((-720. * scale) as i32, (200. * scale) as i32, scale, rect),
            Some(pos2(80., 120.))
        );
        assert_eq!(client_position(3000, 200, scale, rect), None);
    }
    let mut d = State {
        hit: Some("A".into()),
        ..Default::default()
    };
    assert_eq!(d.confirmed(0.), None);
    d.previous = Some(("A".into(), 1.));
    assert_eq!(d.confirmed(1.04), Some("A".into()));
    assert_eq!(d.confirmed(2.), None);
    d.hit = Some("B".into());
    assert_eq!(d.confirmed(1.04), None);
}
