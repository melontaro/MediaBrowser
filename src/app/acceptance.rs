//! Instrumented builds only. Requires a separate, explicitly marked QA home.
use super::*;
use std::{env, fs::File, io::Write};
pub(super) struct Trace {
    mode: String,
    log: File,
    started: Instant,
    last: Instant,
    tick: Instant,
    frames: u64,
    phase: u32,
    max_gap: f64,
    stalls: u64,
    audio_at: f32,
    audio_tick: Instant,
    audio_stalls: u32,
    pub(super) scroll: Option<f32>,
}
impl Trace {
    pub(super) fn create(db: &std::path::Path) -> Option<Self> {
        let mode = env::var("MB_QA_MODE").ok()?;
        let home = db.parent()?.parent()?;
        assert!(home.join("qa.flag").is_file() && env::var_os("MEDIABROWSER_HOME").is_some());
        let t = Instant::now();
        Some(Self {
            mode,
            log: File::create(home.join("trace.txt")).unwrap(),
            started: t,
            last: t,
            tick: t,
            frames: 0,
            phase: 0,
            max_gap: 0.,
            stalls: 0,
            audio_at: 0.,
            audio_tick: t,
            audio_stalls: 0,
            scroll: None,
        })
    }
    fn finish(&mut self, ctx: &Context, msg: &str) {
        writeln!(self.log, "DONE {msg}").unwrap();
        self.mode.clear();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    pub(super) fn advance(&mut self, a: &mut App, ctx: &Context) {
        if self.mode.is_empty() {
            return;
        }
        let now = Instant::now();
        let gap = now.duration_since(self.last).as_secs_f64() * 1000.;
        self.last = now;
        self.frames += 1;
        if self.frames == 2 && self.phase == 0 {
            writeln!(self.log, "READY {} {}", a.all.len(), a.ids.len()).unwrap();
            if self.mode == "start" {
                self.finish(ctx, "startup");
                return;
            }
        }
        if self.frames < 3 {
            ctx.request_repaint();
            return;
        }
        if self.mode == "scan" {
            if a.busy {
                return;
            }
            if self.phase == 0 {
                let count: u32 = env::var("MB_BATCHES").unwrap().parse().unwrap();
                let paths = (0..count)
                    .map(|i| {
                        PathBuf::from(format!("target/qa-media/batch{i:03}"))
                            .canonicalize()
                            .unwrap()
                    })
                    .collect();
                self.started = now;
                self.phase = 1;
                a.run(ctx, paths, false);
            } else {
                writeln!(
                    self.log,
                    "SCAN {:.3}s rows {} indexed hashes {}",
                    self.started.elapsed().as_secs_f32(),
                    a.all.len(),
                    a.db.query_row("SELECT count(hash) FROM media", [], |r| r.get::<_, u32>(0))
                        .unwrap()
                )
                .unwrap();
                self.finish(ctx, "scan")
            }
            return;
        }
        if self.mode == "filters" {
            if self.phase == 0 && a.busy {
                return;
            }
            if self.phase > 5 {
                writeln!(
                    self.log,
                    "FILTER {} {:.3} {}",
                    self.phase - 5,
                    now.duration_since(self.tick).as_secs_f64() * 1000.,
                    a.ids.len()
                )
                .unwrap()
            }
            if self.phase == 105 {
                self.finish(ctx, "filters");
                return;
            }
            self.tick = now;
            let (q, k) = [
                ("asset-00", ""),
                ("pattern", "图片"),
                ("tone", "音频"),
                ("asset-01|asset-08 -jpg", ""),
                ("-gif -png", "图片"),
                ("asset-0001", ""),
                ("#review|#blue", ""),
                ("-#exclude", "音频"),
                ("tga|bmp", ""),
                ("", ""),
            ][self.phase as usize % 10];
            a.filter = (
                q.to_string(),
                k.to_string(),
                String::new(),
                true,
                String::new(),
            );
            a.dirty = true;
            self.phase += 1;
            ctx.request_repaint();
            return;
        }
        if self.mode == "verify" {
            if a.busy {
                return;
            }
            let id = &a.cats.rows.iter().find(|n| n.path == "测试").unwrap().id;
            let branch = a.cats.branch(id, true);
            let n = a
                .all
                .iter()
                .filter(|m| m.matches("#review #blue", "", &branch, ""))
                .count();
            assert!(a.cats.rows.iter().any(|n| n.path == "测试/样本"));
            assert_eq!(n, 20);
            writeln!(self.log, "RESTORED {n} entries").unwrap();
            self.finish(ctx, "verify");
            return;
        }
        if self.mode != "soak" {
            self.finish(ctx, "unknown");
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(75));
        if self.phase == 0 {
            if a.busy {
                return;
            }
            let id = Tree::create(&mut a.db, "", "测试/样本").unwrap();
            a.db.execute("UPDATE media SET tags='review,blue' WHERE rowid IN (SELECT rowid FROM media ORDER BY path LIMIT 20)",[]).unwrap();
            a.db.execute(
                "INSERT INTO media_category SELECT path,? FROM media ORDER BY path LIMIT 20",
                [id],
            )
            .unwrap();
            a.cats = Tree::load(&a.db).unwrap();
            for v in [38, 42] {
                let path = PathBuf::from(format!(
                    "target/spine{v}/examples/spineboy/export/spineboy-pro.skel"
                ))
                .canonicalize()
                .unwrap();
                let m = inspect(&path).unwrap();
                let mut view = View::new(ctx, m, true);
                assert!(view.check_animation(false));
                a.windows.push((v, view));
            }
            let path = PathBuf::from("target/qa-media/silence.wav")
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            a.audio.start(vec![path.clone()], &path);
            self.phase = 1;
            self.tick = Instant::now();
            return;
        }
        if self.phase == 1 {
            if a.audio.position().unwrap_or(0.) <= 0. {
                if self.tick.elapsed().as_secs() > 15 {
                    writeln!(self.log, "ERROR {}", a.audio.error).unwrap();
                    self.finish(ctx, "audio device unavailable")
                }
                return;
            }
            self.phase = 2;
            self.started = now;
            self.audio_tick = now;
            self.tick = now;
            self.frames = 0;
            writeln!(
                self.log,
                "BEGIN {:?} {} rows",
                std::time::SystemTime::now(),
                a.all.len()
            )
            .unwrap();
            return;
        }
        let elapsed = now.duration_since(self.started).as_secs_f64();
        self.max_gap = self.max_gap.max(gap);
        if gap > 500. {
            self.stalls += 1;
        }
        let position = a.audio.position().unwrap_or(-1.);
        if position > self.audio_at {
            self.audio_tick = now;
            self.audio_at = position
        } else if now.duration_since(self.audio_tick).as_secs_f32() > 1. {
            self.audio_stalls += 1;
            self.audio_tick = now
        }
        self.scroll = Some(((elapsed * 180.) % 245000.) as f32);
        if now.duration_since(self.tick).as_secs_f32() >= 5. {
            self.tick = now;
            assert_eq!(a.windows.len(), 2);
            for (i, (_, view)) in a.windows.iter_mut().enumerate() {
                assert!(view.check_animation((self.phase % 3) as usize == i))
            }
            // Exercise independent popup teardown, zoom and preview selection without changing audio.
            if self.phase % 12 == 0 {
                let (id, old) = a.windows.remove(0);
                let m = old.m.clone();
                drop(old);
                let mut view = View::new(ctx, m, true);
                assert!(view.check_animation(false));
                a.windows.push((id, view));
            }
            if let Some(item) = a.all.get((self.phase as usize * 31) % a.all.len()).cloned() {
                a.activate(ctx, item, false);
            }
            if !a.busy {
                // Force hashing a rotating group of 100 indexed files using the real scan worker.
                let index = self.phase % 10;
                let sample = PathBuf::from(format!("target/qa-media/batch{index:03}"))
                    .canonicalize()
                    .unwrap();
                a.db.execute("UPDATE media SET hash=NULL WHERE path IN (SELECT path FROM media WHERE path LIKE ? LIMIT 100)",[format!("{}%",sample.display())]).unwrap();
                a.run(ctx, vec![sample], false);
            }
            self.phase += 1;
            writeln!(self.log,"{:06.1} frames {} windows {} audio {:.3} audio_stalls {} max_gap_ms {:.1} gaps_gt500 {} cycles {} error {:?}",elapsed,self.frames,a.windows.len(),position,self.audio_stalls,self.max_gap,self.stalls,self.phase-2,a.audio.error).unwrap();
        }
        let limit = env::var("MB_DURATION")
            .unwrap_or_else(|_| "1800".to_string())
            .parse::<f64>()
            .unwrap();
        if elapsed >= limit && !a.busy {
            writeln!(
                self.log,
                "END {elapsed:.3} audio {position:.3} stalls {} windows {} rows {}",
                self.audio_stalls,
                a.windows.len(),
                a.all.len()
            )
            .unwrap();
            assert_eq!(a.windows.len(), 2);
            assert!(a.audio.error.is_empty() && self.audio_stalls == 0);
            assert!(position as f64 >= elapsed * 0.98);
            self.finish(ctx, "soak");
        }
    }
}
