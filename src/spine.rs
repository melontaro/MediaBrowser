use crate::spine_gpu::{Batch, Gpu, Page};
use std::sync::{Arc, Mutex};
// Some runtime releases keep global counters. Keep foreign calls serialized,
// but never hold the lock during disk reads, texture decoding or painting.
static NATIVE: Mutex<()> = Mutex::new(());
fn native_lock() -> std::sync::MutexGuard<'static, ()> {
    NATIVE.lock().unwrap_or_else(|e| e.into_inner())
}
use anyhow::{bail, ensure, Context, Result};
use eframe::egui::{self, *};
use libloading::Library;
use std::{
    collections::HashMap,
    ffi::{c_char, c_void, CStr},
    fs,
    path::{Path, PathBuf},
    slice,
};
type Ptr = *mut c_void;
type Draw = unsafe extern "C" fn(
    Ptr,
    *const c_char,
    *const c_char,
    *const f32,
    *const f32,
    i32,
    *const u16,
    i32,
    *const f32,
    i32,
);
type Step = unsafe extern "C" fn(Ptr, f32, Draw, Ptr);
type Select = unsafe extern "C" fn(Ptr, i32, i32, i32);
type Close = unsafe extern "C" fn(Ptr);
type Open = unsafe extern "C" fn(*const u8, i32, *const u8, i32, i32) -> Ptr;
type Name = unsafe extern "C" fn(Ptr, i32, i32) -> *const c_char;
pub fn version(data: &[u8], binary: bool) -> Option<String> {
    let s = if binary {
        // 3.8 uses a length-prefixed hash, 4.x uses a fixed 64-bit hash.
        [8, usize::from(*data.first()?)].into_iter().find_map(|i| {
            let len = data.get(i)?.checked_sub(1)? as usize;
            let v = std::str::from_utf8(data.get(i + 1..i + 1 + len)?).ok()?;
            (v.starts_with("3.") || v.starts_with("4.") || v.starts_with("5."))
                .then(|| v.to_string())
        })?
    } else {
        let j: serde_json::Value = serde_json::from_slice(data).ok()?;
        j.get("skeleton")?.get("spine")?.as_str()?.to_string()
    };
    let mut it = s.split('.');
    Some(format!(
        "{}.{}",
        it.next()?.parse::<u16>().ok()?,
        it.next()?.parse::<u16>().ok()?
    ))
}
pub fn atlas(p: &Path) -> Result<PathBuf> {
    for ext in ["atlas", "atlas.txt"] {
        let a = p.with_extension(ext);
        if a.exists() {
            return Ok(a);
        }
    }
    let stem = p.file_stem().unwrap().to_string_lossy();
    let mut files: Vec<_> = fs::read_dir(p.parent().unwrap())?
        .flatten()
        .map(|e| e.path())
        .filter(|a| a.extension().is_some_and(|s| s == "atlas"))
        .collect();
    if files.len() != 1 {
        files.retain(|a| stem.starts_with(a.file_stem().unwrap().to_string_lossy().as_ref()));
    }
    ensure!(files.len() == 1, "找不到唯一匹配的 .atlas 图集");
    Ok(files.remove(0))
}
#[derive(Default)]
struct Frame {
    parts: Vec<(String, String, Mesh)>,
    bones: Vec<[Pos2; 2]>,
    materials: Vec<(usize, [f32; 7])>,
}
unsafe extern "C" fn draw(
    ctx: Ptr,
    page: *const c_char,
    name: *const c_char,
    xy: *const f32,
    uv: *const f32,
    n: i32,
    idx: *const u16,
    t: i32,
    tint: *const f32,
    blend: i32,
) {
    let frame = &mut *(ctx as *mut Frame);
    if n < 4 || n > 131072 {
        return;
    }
    let xy = slice::from_raw_parts(xy, n as usize);
    if !xy.iter().all(|v| v.is_finite()) {
        return;
    }
    if page.is_null() {
        frame.bones.push([pos2(xy[0], -xy[1]), pos2(xy[2], -xy[3])]);
        return;
    }
    if t <= 0 || t > 3000000 || t % 3 != 0 {
        return;
    }
    let uv = slice::from_raw_parts(uv, n as usize);
    let c = slice::from_raw_parts(tint, 7);
    let col = if blend == 1 {
        Color32::from_rgb_additive(
            (c[0] * c[3] * 255.) as u8,
            (c[1] * c[3] * 255.) as u8,
            (c[2] * c[3] * 255.) as u8,
        )
    } else {
        Color32::from_rgba_unmultiplied(
            (c[0] * 255.) as u8,
            (c[1] * 255.) as u8,
            (c[2] * 255.) as u8,
            (c[3] * 255.) as u8,
        )
    };
    let mut mesh = Mesh::default();
    for i in (0..xy.len() - 1).step_by(2) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: pos2(xy[i], -xy[i + 1]),
            uv: pos2(uv[i], uv[i + 1]),
            color: col,
        });
    }
    mesh.indices = slice::from_raw_parts(idx, t as usize)
        .iter()
        .map(|v| *v as u32)
        .collect();
    if mesh.is_valid() {
        frame.materials.push((
            blend.clamp(0, 3) as usize,
            [c[0], c[1], c[2], c[3], c[4], c[5], c[6]],
        ));
        frame.parts.push((
            CStr::from_ptr(page).to_string_lossy().into_owned(),
            CStr::from_ptr(name).to_string_lossy().into_owned(),
            mesh,
        ))
    }
}
pub struct Player {
    ptr: Ptr,
    step: Step,
    select: Select,
    close: Close,
    _lib: Library,
    pages: HashMap<String, Option<Arc<Page>>>,
    pixels: HashMap<String, (image::RgbaImage, bool)>,
    gpu: Option<Arc<Gpu>>,
    names: [Vec<String>; 3],
    choices: [i32; 3],
    repeat: bool,
    playing: bool,
    bones: bool,
    slots: bool,
    speed: f32,
    bounds: Rect,
    last: std::time::Instant,
    #[cfg(feature = "acceptance")]
    advances: u64,
}
impl Drop for Player {
    fn drop(&mut self) {
        let _guard = native_lock();
        unsafe { (self.close)(self.ptr) }
    }
}
impl Player {
    #[cfg(feature = "acceptance")]
    pub fn hold(&mut self, hold: bool) {
        if self.playing {
            assert!(
                self.advances > 0 || self.last.elapsed().as_millis() < 1000,
                "animation failed to advance"
            );
        }
        self.advances = 0;
        self.playing = !hold;
    }
    pub fn load(ctx: &egui::Context, path: &Path) -> Result<Self> {
        let binary = path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("skel"));
        let mut data = fs::read(path)?;
        let v = version(&data, binary).context("无法识别 Spine 导出版本")?;
        if !matches!(&*v, "3.8" | "4.0" | "4.1" | "4.2") {
            bail!("未支持 Spine {v}")
        }
        let dll = if cfg!(test) {
            PathBuf::from("target/debug/mediabrowser.exe").canonicalize()?
        } else {
            std::env::current_exe()?
        }
        .parent()
        .unwrap()
        .join("plugins")
        .join(format!("spine{}.dll", v.replace('.', "")));
        let lib = unsafe { Library::new(dll) }.with_context(|| format!("缺少 Spine {v} 运行时"))?;
        let a = atlas(path)?;
        let txt = fs::read_to_string(&a)?.replace("\r\n", "\n");
        let mut pages = HashMap::new();
        let mut pixels = HashMap::new();
        let gpu = Gpu::get(ctx);
        let base = a.parent().unwrap().canonicalize()?;
        for block in txt.trim().split("\n\n") {
            let Some(file) = block.trim().lines().next() else {
                continue;
            };
            let file = file.trim();
            let p = base
                .join(file)
                .canonicalize()
                .with_context(|| format!("缺少纹理 {file}"))?;
            ensure!(p.starts_with(&base), "纹理超出图集目录");
            let rgba = image::open(&p)?.to_rgba8();
            let pma = block.lines().any(|l| {
                l.split_once(':')
                    .is_some_and(|(k, v)| k.trim() == "pma" && v.trim() == "true")
            }) || file.to_lowercase().contains("-pma.");
            if let Some(g) = &gpu {
                pages.insert(
                    file.to_owned(),
                    Some(g.page(&rgba, pma).context("纹理超出 GPU 尺寸上限")?),
                );
            } else {
                pages.insert(file.to_owned(), None);
                pixels.insert(file.to_owned(), (rgba, pma));
            }
        }
        ensure!(
            !pages.is_empty() && data.len() < i32::MAX as usize && txt.len() < i32::MAX as usize,
            "图集为空或资源过大"
        );
        let len = data.len();
        data.extend_from_slice(&[0; 32]);
        unsafe {
            let _guard = native_lock();
            let open = *lib.get::<Open>(b"mb_open")?;
            let step = *lib.get(b"mb_frame_v2")?;
            let close = *lib.get(b"mb_close")?;
            let select = *lib.get::<Select>(b"mb_select")?;
            let name = *lib.get::<Name>(b"mb_name")?;
            let ptr = open(
                txt.as_ptr(),
                txt.len() as _,
                data.as_ptr(),
                len as _,
                binary as _,
            );
            ensure!(!ptr.is_null(), "Spine {v} 加载失败，请检查骨架和图集");
            let names = std::array::from_fn(|k| {
                let mut names = vec![];
                for i in 0..65536 {
                    let n = name(ptr, k as _, i);
                    if n.is_null() {
                        break;
                    }
                    names.push(CStr::from_ptr(n).to_string_lossy().into_owned())
                }
                names
            });
            select(ptr, 0, 0, 1);
            Ok(Self {
                ptr,
                step,
                close,
                select,
                _lib: lib,
                pages,
                gpu,
                pixels,
                names,
                choices: [0, -1, -1],
                repeat: true,
                playing: true,
                bones: false,
                slots: false,
                speed: 1.,
                bounds: Rect::NOTHING,
                last: std::time::Instant::now(),
                #[cfg(feature = "acceptance")]
                advances: 0,
            })
        }
    }
    fn frame(&mut self, dt: f32) -> Frame {
        let _guard = native_lock();
        let mut f = Frame::default();
        unsafe { (self.step)(self.ptr, dt, draw, &mut f as *mut _ as Ptr) }
        f
    }
    pub fn ui(&mut self, ui: &mut Ui, zoom: f32) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if self.playing { "暂停" } else { "播放" })
                .clicked()
            {
                self.playing = !self.playing
            }
            let cycle = ui.checkbox(&mut self.repeat, "循环").changed();
            for (i, label) in ["动作", "叠加", "皮肤"].iter().enumerate() {
                let list = &self.names[(i == 2) as usize];
                let old = self.choices[i];
                ComboBox::from_id_salt(label)
                    .selected_text(list.get(old as usize).map_or(*label, String::as_str))
                    .show_ui(ui, |ui| {
                        if i == 1 {
                            ui.selectable_value(&mut self.choices[i], -1, "无");
                        }
                        for (j, x) in list.iter().enumerate() {
                            ui.selectable_value(&mut self.choices[i], j as i32, x);
                        }
                    });
                if old != self.choices[i] || (cycle && i < 2) {
                    unsafe {
                        let _guard = native_lock();
                        (self.select)(
                            self.ptr,
                            if i == 2 { -1 } else { i as i32 },
                            self.choices[i],
                            self.repeat as _,
                        )
                    }
                }
            }
            ui.checkbox(&mut self.bones, "骨骼");
            ui.checkbox(&mut self.slots, "插槽");
            ui.add(Slider::new(&mut self.speed, 0.1..=3.).suffix("×"));
        });
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = std::time::Instant::now();
        #[cfg(feature = "acceptance")]
        if self.playing && dt > 0. {
            self.advances += 1;
        }
        let f = self.frame(if self.playing { dt * self.speed } else { 0. });
        if self.bounds == Rect::NOTHING {
            for (_, _, m) in &f.parts {
                self.bounds = self.bounds.union(m.calc_bounds())
            }
        }
        let r = ui.available_rect_before_wrap();
        let scale = zoom
            * 0.88
            * (r.width() / self.bounds.width().max(1.))
                .min(r.height() / self.bounds.height().max(1.));
        let tr = |p: Pos2| r.center() + (p - self.bounds.center()) * scale;
        let paint = ui.painter_at(r);
        if self.bounds.is_positive() {
            let mut batch = Batch::default();
            let mut labels = vec![];
            for ((page, name, mut m), material) in f.parts.into_iter().zip(f.materials) {
                if let Some(Some(texture)) = self.pages.get(&page) {
                    for v in &mut m.vertices {
                        v.pos = tr(v.pos)
                    }
                    if self.slots {
                        labels.push((m.calc_bounds().center(), name))
                    }
                    batch.push(r, &m, texture, material);
                }
            }
            if let Some(g) = &self.gpu {
                batch.submit(g, &paint, r);
            }
            for (center, name) in labels {
                paint.text(
                    center,
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(12.),
                    Color32::YELLOW,
                );
            }
            if self.bones {
                for line in f.bones {
                    paint.line_segment(line.map(tr), Stroke::new(2_f32, Color32::LIGHT_GREEN));
                    paint.circle_filled(tr(line[0]), 3., Color32::WHITE);
                }
            }
        }
        if self.playing {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}
#[test]
fn detect() {
    assert_eq!(
        version(br#"{"skeleton":{"spine":"4.2.12"}}"#, false).as_deref(),
        Some("4.2")
    );
    assert_eq!(version(b"\x02x\x063.8.1", true).as_deref(), Some("3.8"));
    assert_eq!(version(b"abcdefgh\x064.1.2", true).as_deref(), Some("4.1"));
    assert_eq!(version(b"", true), None);
}

#[test]
#[ignore = "requires four local official runtime source trees and compiled adapters"]
fn runtime_matrix() -> Result<()> {
    let ctx = egui::Context::default();
    let mut players = Vec::new();
    for v in ["38", "40", "41", "42"] {
        for ext in ["json", "skel"] {
            let dir = PathBuf::from(format!("target/spine{v}/examples/spineboy/export"));
            let main = dir.join(format!("spineboy-pro.{ext}"));
            eprintln!("Testing {}", main.display());
            assert_eq!(
                version(&fs::read(&main)?, ext == "skel")
                    .unwrap_or_default()
                    .replace('.', ""),
                v
            );
            let mut p = Player::load(&ctx, &main)?;
            assert!(p.names[0].len() >= 2 && !p.names[1].is_empty() && !p.names[2].is_empty());
            {
                let _guard = native_lock();
                unsafe {
                    (p.select)(p.ptr, -1, 0, 1);
                    (p.select)(p.ptr, 0, 1, 0);
                    (p.select)(p.ptr, 1, 0, 1);
                }
            }
            let f = p.frame(0.032);
            assert!(!f.bones.is_empty() && f.parts.iter().all(|(_, s, _)| p.names[2].contains(s)));
            {
                let _guard = native_lock();
                unsafe {
                    (p.select)(p.ptr, 1, -1, 0);
                }
            }
            assert!(!p.frame(0.016).parts.is_empty());
            players.push(p);
        }
    }
    for p in &mut players {
        for _ in 0..8 {
            let frame = p.frame(0.032);
            assert!(!frame.parts.is_empty());
            assert!(frame
                .parts
                .iter()
                .all(|(name, _, mesh)| p.pages.contains_key(name) && mesh.is_valid()))
        }
    }
    Ok(())
}

// Render a setup thumbnail without uploading temporary pages to the GPU.
pub fn thumbnail(ctx: &egui::Context, path: &str) -> Result<image::RgbaImage> {
    let mut p = Player::load(ctx, Path::new(path))?;
    let f = p.frame(0.);
    let bounds = f
        .parts
        .iter()
        .fold(Rect::NOTHING, |b, (_, _, m)| b.union(m.calc_bounds()));
    ensure!(bounds.is_positive(), "无可见附件");
    let scale = (220. / bounds.width()).min(160. / bounds.height());
    let mut out = image::RgbaImage::new(224, 164);
    for ((file, _, mesh), (mode, tint)) in f.parts.into_iter().zip(f.materials) {
        let Some((tex, pma)) = p.pixels.get(&file) else {
            continue;
        };
        for tri in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| mesh.vertices[i as usize]);
            let [x, y, z] = [a, b, c].map(|v| pos2(112., 82.) + (v.pos - bounds.center()) * scale);
            let r = Rect::from_points(&[x, y, z]);
            let cross = |u: Vec2, v: Vec2| u.x * v.y - u.y * v.x;
            let det = cross(y - x, z - x);
            if det.abs() < 0.00001 {
                continue;
            }
            for j in r.top() as u32..(r.bottom().ceil() as u32).min(164) {
                for i in r.left() as u32..(r.right().ceil() as u32).min(224) {
                    let q = pos2(i as f32 + 0.5, j as f32 + 0.5) - x;
                    let u = cross(q, z - x) / det;
                    let v = cross(y - x, q) / det;
                    if u < 0. || v < 0. || u + v > 1. {
                        continue;
                    }
                    let uv = a.uv + (b.uv - a.uv) * u + (c.uv - a.uv) * v;
                    let pixel = tex.get_pixel(
                        ((uv.x * tex.width() as f32) as u32).min(tex.width() - 1),
                        ((uv.y * tex.height() as f32) as u32).min(tex.height() - 1),
                    );
                    let dst = out.get_pixel_mut(i, j);
                    let sa = pixel[3] as f32 / 255.;
                    let alpha = sa * tint[3];
                    let da = dst[3] as f32 / 255.;
                    let total = alpha + da * (1. - alpha);
                    if total > 0. {
                        for k in 0..3 {
                            let x = pixel[k] as f32 / 255. * if *pma { 1. } else { sa };
                            let light = (x * tint[k] + (sa - x) * tint[k + 4]) * tint[3];
                            let background = dst[k] as f32 / 255. * da;
                            let result = match mode {
                                1 => light + background,
                                2 => light * background + background * (1. - alpha),
                                3 => light + background * (1. - light),
                                _ => light + background * (1. - alpha),
                            };
                            dst[k] = (result / total * 255.).round() as u8;
                        }
                        dst[3] = (total * 255.).round() as u8;
                    }
                }
            }
        }
    }
    Ok(out)
}

#[test]
#[ignore = "needs runtime DLLs and official 4.2 celestial-circus export"]
fn constraints_and_sequence() -> Result<()> {
    let ctx = egui::Context::default();
    let dir = PathBuf::from("target/spine42/examples/celestial-circus/export");
    for ext in ["json", "skel"] {
        let mut player = Player::load(&ctx, &dir.join(format!("celestial-circus-pro.{ext}")))?;
        let start = player.frame(0.01).bones;
        for _ in 0..90 {
            let f = player.frame(1. / 60.);
            assert!(!f.parts.is_empty() && f.parts.iter().all(|(_, _, mesh)| mesh.is_valid()));
        }
        assert_ne!(start, player.frame(0.01).bones);
    }
    let dir = std::env::temp_dir().join(format!("mb-seq-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("sample.json");
    fs::write(&path, br#"{"bones":[]}"#)?;
    let error = || Player::load(&ctx, &path).err().unwrap().to_string();
    assert!(error().contains("无法识别"));
    fs::write(&path, br#"{"skeleton":{"spine":"4.9.0"}}"#)?;
    assert!(error().contains("未支持"));
    fs::write(&path,br#"{
      "skeleton":{"spine":"4.1.24"},
      "bones":[{"name":"root"}],
      "slots":[{"name":"sprite","bone":"root","attachment":"pic"}],
      "skins":[{"name":"default","attachments":{"sprite":{"pic":{"width":4,"height":4,"sequence":{"count":2,"start":1}}}}}],
      "animations":{"run":{"attachments":{"default":{"sprite":{"pic":{"sequence":[{"mode":"loop","delay":0.1},{"time":1,"index":1}]}}}}}}
    }"#)?;
    assert!(error().contains("图集"));
    let atlas =
        "page.png\nsize:8,4\nfilter:Linear,Linear\npic1\nbounds:0,0,4,4\npic2\nbounds:4,0,4,4\n";
    fs::write(dir.join("sample.atlas"), atlas)?;
    assert!(error().contains("缺少纹理"));
    image::RgbaImage::new(8, 4).save(dir.join("page.png"))?;
    let mut player = Player::load(&ctx, &path)?;
    let uv = |p: &mut Player, dt| p.frame(dt).parts[0].2.vertices[0].uv;
    let first = uv(&mut player, 0.01);
    assert_ne!(first, uv(&mut player, 0.1));
    assert_eq!(first, uv(&mut player, 0.1));
    drop(player);
    fs::remove_dir_all(dir)?;
    Ok(())
}
