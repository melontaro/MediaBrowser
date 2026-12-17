use crate::library::Item;
use anyhow::{bail, ensure, Context as _, Result};
use eframe::egui::*;
use image::{AnimationDecoder, DynamicImage, RgbaImage};
use lofty::{file::TaggedFileExt, probe::Probe};
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};
use std::{
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

fn texture(bytes: &[u8], second: bool) -> Result<RgbaImage> {
    use texture2ddecoder::*;
    let at = |i: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(bytes.get(i..i + 4).context("贴图头不完整")?.try_into()?) as usize)
    };
    let r;
    let (w, h, fmt, data) = if second {
        r = ktx2::Reader::new(bytes)?;
        let head = r.header();
        if head.format.is_none() {
            let (w, h) = (head.pixel_width, head.pixel_height);
            ensure!(
                w > 0
                    && h > 0
                    && w as u64 * h as u64 <= 64000000
                    && bytes.len() < u32::MAX as usize,
                "无效贴图尺寸"
            );
            let mut rgba = RgbaImage::new(w, h);
            let exe = std::env::current_exe()?;
            let dll = if cfg!(test) {
                PathBuf::from("target/debug/plugins/basis.dll").canonicalize()?
            } else {
                exe.parent().unwrap().join("plugins/basis.dll")
            };
            unsafe {
                let lib = libloading::Library::new(dll).context("缺少 Basis 转码插件")?;
                let decode = lib
                    .get::<unsafe extern "C" fn(*const u8, u32, *mut u8, u32, u32) -> i32>(
                        b"mb_basis",
                    )?;
                ensure!(
                    decode(bytes.as_ptr(), bytes.len() as u32, rgba.as_mut_ptr(), w, h) == 1,
                    "Basis 转码失败"
                );
            }
            return Ok(rgba);
        }
        let l = r.levels().next().context("没有贴图层")?;
        (
            head.pixel_width as usize,
            head.pixel_height as usize,
            head.format.context("Basis Universal 需要转码")?.value() as usize,
            l.data,
        )
    } else {
        ensure!(
            bytes.starts_with(b"\xabKTX 11\xbb\r\n\x1a\n") && at(12)? == 0x04030201,
            "无效 KTX"
        );
        let offset = 68 + at(60)?;
        let fmt = match at(28)? {
            0x8058 | 0x1908 => 37,
            0x8051 | 0x1907 => 23,
            0x9274 | 0x9275 => 147,
            0x9276 | 0x9277 => 149,
            0x9278 | 0x9279 => 151,
            x @ 0x93b0..=0x93bd => 157 + 2 * (x - 0x93b0),
            _ => bail!("不支持的 KTX 编码"),
        };
        (
            at(36)?,
            at(40)?,
            fmt,
            bytes.get(offset..).context("缺少贴图数据")?,
        )
    };
    ensure!(
        w > 0 && h > 0 && w.saturating_mul(h) <= 64000000,
        "贴图尺寸异常"
    );
    let mut buf = vec![0u32; w * h];
    let result = match fmt {
        23 | 29 | 37 | 43 => {
            let c = if fmt < 37 { 3 } else { 4 };
            let stride = if second { w * c } else { (w * c + 3) & !3 };
            ensure!(data.len() >= stride * (h - 1) + w * c, "像素数据不足");
            return Ok(RgbaImage::from_fn(w as _, h as _, |x, y| {
                let p = &data[y as usize * stride + x as usize * c..];
                image::Rgba([p[0], p[1], p[2], if c == 4 { p[3] } else { 255 }])
            }));
        }
        131..=134 => decode_bc1(data, w, h, &mut buf),
        135 | 136 => decode_bc2(data, w, h, &mut buf),
        137 | 138 => decode_bc3(data, w, h, &mut buf),
        139 | 140 => decode_bc4(data, w, h, &mut buf),
        141 | 142 => decode_bc5(data, w, h, &mut buf),
        143 | 144 => decode_bc6(data, w, h, &mut buf, fmt == 144),
        145 | 146 => decode_bc7(data, w, h, &mut buf),
        147 | 148 => decode_etc2_rgb(data, w, h, &mut buf),
        149 | 150 => decode_etc2_rgba1(data, w, h, &mut buf),
        151 | 152 => decode_etc2_rgba8(data, w, h, &mut buf),
        157..=184 => {
            let (bw, bh) = [
                (4, 4),
                (5, 4),
                (5, 5),
                (6, 5),
                (6, 6),
                (8, 5),
                (8, 6),
                (8, 8),
                (10, 5),
                (10, 6),
                (10, 8),
                (10, 10),
                (12, 10),
                (12, 12),
            ][(fmt - 157) / 2];
            decode_astc(data, w, h, bw, bh, &mut buf)
        }
        _ => bail!("不支持的贴图编码 {fmt}"),
    };
    result.map_err(|s| anyhow::anyhow!("{s}"))?;
    Ok(RgbaImage::from_fn(w as _, h as _, |x, y| {
        let [b, g, r, a] = buf[y as usize * w + x as usize].to_le_bytes();
        image::Rgba([r, g, b, a])
    }))
}
pub fn still(item: &Item) -> Result<DynamicImage> {
    let p = Path::new(&item.path);
    if item.kind == "音频" {
        let meta = Probe::open(p)?.read()?;
        let cover = meta
            .tags()
            .iter()
            .flat_map(|t| t.pictures())
            .next()
            .context("无内嵌封面")?;
        return Ok(image::load_from_memory(cover.data())?);
    }
    let ext = p
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let img = match &*ext {
        "avif" => crate::windows::image(p)?,
        "psd" => {
            let bytes = fs::read(p)?;
            let message = "PSD 合成图读取失败，请启用最大兼容性后重新保存";
            ensure!(
                bytes.len() >= 40 && bytes.starts_with(b"8BPS\0\x01"),
                "{message}"
            );
            let u32_at = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) as u64;
            ensure!(
                (1..=64000000).contains(&(u32_at(14) * u32_at(18))),
                "PSD 尺寸超出限制"
            );
            std::panic::catch_unwind(|| {
                let psd = psd::Psd::from_bytes(&bytes).ok()?;
                RgbaImage::from_raw(psd.width(), psd.height(), psd.rgba())
            })
            .ok()
            .flatten()
            .context(message)?
        }
        "svg" => {
            let tree = resvg::usvg::Tree::from_data(&fs::read(p)?, &Default::default())?;
            let size = tree.size().to_int_size();
            ensure!(
                u64::from(size.width()) * u64::from(size.height()) <= 64000000,
                "SVG 尺寸过大"
            );
            let mut pix = resvg::tiny_skia::Pixmap::new(size.width(), size.height())
                .context("SVG 尺寸无效")?;
            resvg::render(&tree, Default::default(), &mut pix.as_mut());
            RgbaImage::from_fn(size.width(), size.height(), |x, y| {
                let c = pix.pixel(x, y).unwrap().demultiply();
                image::Rgba([c.red(), c.green(), c.blue(), c.alpha()])
            })
        }
        "cur" => {
            let mut data = fs::read(p)?;
            ensure!(data.len() >= 22, "无效 CUR");
            data[2] = 1;
            data[10..14].fill(0);
            image::load_from_memory(&data)?.into_rgba8()
        }
        "ktx" | "ktx2" => texture(&fs::read(p)?, ext == "ktx2")?,
        "dds" => {
            let mut d = dds::Decoder::new(BufReader::new(File::open(p)?))?;
            let s = d.main_size();
            ensure!(s.pixels() <= 64000000, "DDS 尺寸过大");
            let mut pixels = vec![0; s.pixels() as usize * 4];
            d.read_surface(
                dds::ImageViewMut::new(&mut pixels, s, dds::ColorFormat::RGBA_U8)
                    .context("DDS 尺寸错误")?,
            )?;
            RgbaImage::from_raw(s.width, s.height, pixels).unwrap()
        }
        _ => {
            use image::ImageDecoder;
            let mut decoder = image::ImageReader::open(p)?
                .with_guessed_format()?
                .into_decoder()?;
            let (w, h) = decoder.dimensions();
            ensure!(w as u64 * h as u64 <= 64000000, "图片尺寸超过 6400 万像素");
            let orientation = decoder
                .orientation()
                .unwrap_or(image::metadata::Orientation::NoTransforms);
            let mut img = DynamicImage::from_decoder(decoder)?;
            img.apply_orientation(orientation);
            return Ok(img);
        }
    };
    Ok(DynamicImage::ImageRgba8(img))
}
pub fn preview(m: &Item) -> Result<Vec<(RgbaImage, u64)>> {
    let p = Path::new(&m.path);
    let read = || File::open(p).map(BufReader::new);
    let frames = match &*p
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
    {
        "gif" => Some(image::codecs::gif::GifDecoder::new(read()?)?.into_frames()),
        "png" | "apng" => {
            let d = image::codecs::png::PngDecoder::new(read()?)?;
            if d.is_apng()? {
                Some(d.apng()?.into_frames())
            } else {
                None
            }
        }
        "webp" => {
            let d = image::codecs::webp::WebPDecoder::new(read()?)?;
            d.has_animation().then(|| d.into_frames())
        }
        _ => None,
    };
    if let Some(frames) = frames {
        let mut out = vec![];
        let mut size = 0usize;
        for f in frames {
            let f = f?;
            size += f.buffer().len();
            ensure!(size < 384 * 1024 * 1024, "动图解码超过 384 MiB");
            let (a, b) = f.delay().numer_denom_ms();
            out.push((f.into_buffer(), (a / b.max(1)).max(10) as u64));
        }
        ensure!(!out.is_empty(), "空动图");
        return Ok(out);
    }
    Ok(vec![(still(m)?.into_rgba8(), 0)])
}
pub fn upload(ctx: &Context, img: &RgbaImage) -> TextureHandle {
    let max = ctx.input(|i| i.max_texture_side).max(1) as u32;
    let scaled;
    let img = if img.width().max(img.height()) > max {
        let ratio = max as f64 / img.width().max(img.height()) as f64;
        scaled = image::imageops::resize(
            img,
            ((img.width() as f64 * ratio) as u32).max(1),
            ((img.height() as f64 * ratio) as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
        &scaled
    } else {
        img
    };
    ctx.load_texture(
        "media",
        ColorImage::from_rgba_unmultiplied([img.width() as _, img.height() as _], img),
        TextureOptions::LINEAR,
    )
}
// Only our own hash-named PNGs are eligible for eviction. Never follow symlinks.
pub(crate) fn trim_cache(dir: &Path, limit: u64) -> std::io::Result<u64> {
    let mut files = vec![];
    let mut total = 0;
    for entry in fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_none_or(|x| x != "png")
            || name.len() != 64
            || !name.bytes().all(|b| b.is_ascii_hexdigit())
        {
            continue;
        }
        let Ok(m) = entry.metadata() else { continue };
        if m.is_file() && !m.file_type().is_symlink() {
            total += m.len();
            files.push((m.modified().ok(), m.len(), path));
        }
    }
    if total > limit {
        files.sort_unstable();
        for (_, size, path) in files {
            if total <= limit * 9 / 10 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                total -= size
            }
        }
    }
    Ok(total)
}
pub fn thumb(dir: &Path, m: &Item) -> Result<RgbaImage> {
    let cache = dir.join(format!("{}.png", blake3::hash(m.key().as_bytes())));
    if let Ok(im) = image::open(&cache) {
        return Ok(im.into_rgba8());
    }
    ensure!(m.status == 0, "离线");
    let im = if m.kind == "Spine" {
        crate::spine::thumbnail(&Context::default(), &m.path)?
    } else {
        still(m)?.thumbnail(224, 164).into_rgba8()
    };
    if im.save(cache).is_ok() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEW_BYTES: AtomicU64 = AtomicU64::new(0);
        if NEW_BYTES.fetch_add(im.as_raw().len() as u64, Ordering::Relaxed) > 64 * 1024 * 1024 {
            NEW_BYTES.store(0, Ordering::Relaxed);
            let _ = trim_cache(dir, 1024 * 1024 * 1024);
        }
    }
    Ok(im)
}
type PlaySource = Box<dyn Source<Item = f32> + Send>;
fn decode_audio(p: &str) -> Result<PlaySource> {
    let file = File::open(p)?;
    if let Ok(d) = Decoder::try_from(file) {
        return Ok(Box::new(d));
    }
    if p.to_ascii_lowercase().ends_with(".opus") || p.to_ascii_lowercase().ends_with(".ogg") {
        let mut og = ogg::reading::PacketReader::new(BufReader::new(File::open(p)?));
        let header = og.read_packet_expected()?.data;
        ensure!(
            header.starts_with(b"OpusHead") && header.len() >= 19,
            "无效的 Opus 文件"
        );
        let ch = header[9] as usize;
        let skip = u16::from_le_bytes([header[10], header[11]]) as usize * ch;
        let mut dec = opus_decoder::OpusDecoder::new(48000, ch)?;
        let mut out = vec![];
        let mut pcm = vec![0i16; 5760 * ch];
        while let Some(packet) = og.read_packet()? {
            if packet.data.starts_with(b"OpusTags") {
                continue;
            }
            let n = dec.decode(&packet.data, &mut pcm, false)? * ch;
            out.extend(pcm[..n].iter().map(|v| *v as f32 / 32768.));
            if packet.last_in_stream() {
                out.truncate((packet.absgp_page() as usize).saturating_mul(ch));
            }
            ensure!(out.len() < 96 * 1024 * 1024, "Opus 音频过长");
        }
        ensure!(out.len() > skip, "无音频数据");
        out.drain(..skip);
        return Ok(Box::new(rodio::buffer::SamplesBuffer::new(
            ch as u16, 48000, out,
        )));
    }
    Ok(Box::new(crate::windows::audio(Path::new(p))?))
}
pub struct Audio {
    loading: Option<mpsc::Receiver<Result<PlaySource>>>,
    stream: Option<OutputStream>,
    sink: Option<Sink>,
    queue: Vec<String>,
    index: usize,
    total: f32,
    vol: f32,
    mode: usize,
    mute: bool,
    pub error: String,
}
impl Default for Audio {
    fn default() -> Self {
        Self {
            stream: None,
            loading: None,
            sink: None,
            queue: vec![],
            index: 0,
            total: 0.,
            vol: 0.7,
            mode: 0,
            mute: false,
            error: String::new(),
        }
    }
}
impl Audio {
    pub fn forget_paths(&mut self, paths: &std::collections::HashSet<String>) {
        let current = self.queue.get(self.index).cloned();
        self.queue.retain(|p| !paths.contains(p));
        if let Some(i) = self.queue.iter().position(|p| Some(p) == current.as_ref()) {
            self.index = i;
        } else {
            self.sink = None;
            self.loading = None;
            self.index = 0;
            self.total = 0.;
        }
    }
    #[cfg(feature = "acceptance")]
    pub fn position(&self) -> Option<f32> {
        self.sink.as_ref().map(|s| s.get_pos().as_secs_f32())
    }
    pub fn start(&mut self, q: Vec<String>, p: &str) {
        let Some(idx) = q.iter().position(|x| x == p) else {
            self.queue = vec![p.into()];
            self.index = 0;
            self.play();
            return;
        };
        self.index = idx;
        self.queue = q;
        self.play()
    }
    fn play(&mut self) {
        self.error.clear();
        self.sink = None;
        let (tx, rx) = mpsc::channel();
        self.loading = Some(rx);
        let file = self.queue[self.index].clone();
        std::thread::spawn(move || {
            let _ = tx.send(decode_audio(&file));
        });
    }
    fn open(&mut self, d: PlaySource) -> Result<()> {
        if self.stream.is_none() {
            self.stream = Some(OutputStreamBuilder::open_default_stream()?);
        }
        let s = Sink::connect_new(self.stream.as_ref().unwrap().mixer());

        self.total = d.total_duration().unwrap_or_default().as_secs_f32();
        s.set_volume(if self.mute { 0. } else { self.vol });
        s.append(d);
        self.sink = Some(s);
        Ok(())
    }
    fn next(&mut self, delta: isize) {
        let n = self.queue.len();
        if n == 0 {
            return;
        }
        self.index = (self.index as isize + delta).rem_euclid(n as _) as usize;
        self.play()
    }
    pub fn tick(&mut self, ctx: &Context) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(r) => {
                    self.loading = None;
                    if let Err(e) = r.and_then(|d| self.open(d)) {
                        self.error = e.to_string()
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(30))
                }
                Err(_) => {
                    self.loading = None;
                    self.error = "音频解码失败".into()
                }
            }
        }
        if let Some(s) = &self.sink {
            if s.empty() {
                let delta = match self.mode {
                    1 => 0,
                    2 => std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .subsec_nanos() as isize,
                    _ => 1,
                };
                self.next(delta)
            } else if !s.is_paused() {
                ctx.request_repaint_after(Duration::from_millis(150))
            }
        }
    }
    pub fn ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.queue.is_empty() {
                ui.weak("未在播放   ·   双击音频开始播放");
                return;
            }
            if ui.button("上一首").clicked() {
                self.next(-1)
            }
            if ui
                .button(if self.sink.as_ref().is_some_and(|s| !s.is_paused()) {
                    "暂停"
                } else {
                    "播放"
                })
                .clicked()
            {
                if let Some(s) = &self.sink {
                    if s.is_paused() {
                        s.play()
                    } else {
                        s.pause()
                    }
                } else {
                    self.play()
                }
            }
            if ui.button("停止").clicked() {
                self.loading = None;
                self.sink = None;
            }
            if ui.button("下一首").clicked() {
                self.next(1)
            }
            ui.label(
                PathBuf::from(&self.queue[self.index])
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
            );
            if let Some(s) = &self.sink {
                let mut pos = s.get_pos().as_secs_f32();
                if ui
                    .add(Slider::new(&mut pos, 0.0..=self.total).suffix(" s"))
                    .changed()
                {
                    if let Err(e) = s.try_seek(Duration::from_secs_f32(pos)) {
                        self.error = format!("无法跳转 · {e}");
                    }
                }
            }
            if ui
                .button(["列表循环", "单曲循环", "随机播放"][self.mode])
                .clicked()
            {
                self.mode = (self.mode + 1) % 3
            }
            ui.checkbox(&mut self.mute, "静音");
            ui.add(Slider::new(&mut self.vol, 0.0..=1.0).show_value(false));
            if let Some(s) = &self.sink {
                s.set_volume(if self.mute { 0. } else { self.vol })
            }
            if !self.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &self.error);
            }
        });
    }
}
pub fn wave(p: String) -> mpsc::Receiver<Vec<f32>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(d) = decode_audio(&p) {
            let n = (d
                .total_duration()
                .unwrap_or(Duration::from_secs(90))
                .as_secs_f64()
                * d.sample_rate() as f64
                * d.channels() as f64) as usize;
            let mut w = vec![0f32; 180];
            for (i, s) in d.enumerate() {
                if i % 32768 == 0 && tx.send(w.clone()).is_err() {
                    return;
                }
                let j = (i * 180 / n.max(1)).min(179);
                w[j] = w[j].max(s.abs());
            }
            let _ = tx.send(w);
        }
    });
    rx
}

#[test]
#[ignore = "requires target/fixtures media samples"]
fn codecs() -> Result<()> {
    let items = crate::library::scan(Path::new("target/fixtures"));
    assert!(!items.is_empty());
    let mut failed = vec![];
    for item in items {
        let res = if item.kind == "音频" {
            decode_audio(&item.path).and_then(|mut source| {
                let duration = source.total_duration().context("missing duration")?;
                ensure!(duration.as_secs_f32() > 0.8, "short audio");
                source
                    .try_seek(Duration::from_millis(450))
                    .map_err(|e| anyhow::anyhow!("seek: {e:?}"))?;
                let rate = source.sample_rate() as usize * source.channels() as usize;
                let samples = source.filter(|x| x.is_finite()).count();
                ensure!(
                    samples > rate / 4 && samples < rate * 4 / 5,
                    "seek samples {samples} at {rate}"
                );
                let peak = wave(item.path.clone())
                    .into_iter()
                    .last()
                    .context("no waveform")?;
                ensure!(
                    peak.iter().filter(|x| **x > 0.001).count() > 100,
                    "waveform"
                );
                if item.name() == "cover.mp3" {
                    ensure!(still(&item)?.width() > 0, "cover");
                }
                if item.name() == "tone.mp3" {
                    ensure!(still(&item).is_err(), "unexpected cover");
                }
                Ok(())
            })
        } else {
            preview(&item).and_then(|frames| {
                if item.name().starts_with("motion.") {
                    ensure!(
                        frames.len() == 5 && frames.iter().all(|x| x.1 > 0),
                        "frames {}",
                        frames.len()
                    );
                }
                let image = &frames[0].0;
                if matches!(
                    item.name(),
                    "pattern.psd" | "sample.svg" | "tex-32856.ktx" | "tex-37808.ktx"
                ) {
                    ensure!(
                        image.get_pixel(0, 0).0 == [255, 0, 0, 255],
                        "red {:?}",
                        image.get_pixel(0, 0)
                    );
                }
                if item.name() == "sample.svg" {
                    ensure!(image.get_pixel(30, 0).0[3] == 0, "alpha");
                }
                Ok(())
            })
        };
        eprintln!("{}: {res:?}", item.name());
        if res.is_err() {
            failed.push(item.path);
        }
    }
    ensure!(failed.is_empty(), "{failed:?}");
    Ok(())
}

#[test]
fn cache_eviction_and_bad_input() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("mb-cache-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let file = dir.join("test.png");
    let new =
        |value| image::RgbaImage::from_pixel(4, 4, image::Rgba([value, 0, 0, 255])).save(&file);
    let inspect = || crate::library::inspect(&file).unwrap();
    new(11)?;
    let first = inspect();
    assert_eq!(thumb(&dir, &first)?.get_pixel(0, 0).0[0], 11);
    std::thread::sleep(Duration::from_millis(25));
    new(90)?;
    assert_ne!(first.key(), inspect().key());
    assert_eq!(thumb(&dir, &inspect())?.get_pixel(0, 0).0[0], 90);
    assert_eq!(trim_cache(&dir, 1)?, 0);
    assert!(file.exists());
    for ext in [
        "ktx", "ktx2", "psd", "dds", "png", "cur", "gif", "webp", "svg",
    ] {
        let bad = dir.join(format!("bad.{ext}"));
        fs::write(&bad, b"bad")?;
        let err = preview(&crate::library::inspect(&bad).unwrap()).unwrap_err();
        if ext == "psd" {
            assert!(err.to_string().contains("最大兼容性"))
        }
    }
    assert_eq!(preview(&inspect())?[0].0.get_pixel(0, 0).0[0], 90);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
#[ignore = "uses a Windows audio endpoint with the application sink muted"]
fn playback_controls() -> Result<()> {
    let mut player = Audio {
        mute: true,
        ..Default::default()
    };
    let ctx = Context::default();
    let mut files: Vec<_> = crate::library::scan(Path::new("target/fixtures"))
        .into_iter()
        .filter(|x| x.kind == "音频" && x.name() != "cover.mp3")
        .map(|x| x.path)
        .collect();
    files.sort();
    assert_eq!(files.len(), 10);
    let wait = |player: &mut Audio| -> Result<()> {
        let until = std::time::Instant::now() + Duration::from_secs(4);
        while std::time::Instant::now() < until {
            player.tick(&ctx);
            ensure!(player.error.is_empty(), "{}", player.error);
            if player
                .sink
                .as_ref()
                .is_some_and(|s| s.get_pos().as_millis() > 40)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        bail!("no playback progression")
    };
    for (i, file) in files.iter().enumerate() {
        player.start(files.clone(), file);
        wait(&mut player)?;
        assert_eq!(player.index, i);
        let sink = player.sink.as_ref().unwrap();
        assert_eq!(sink.volume(), 0.);
        sink.pause();
        std::thread::sleep(Duration::from_millis(65));
        assert!(sink.is_paused());
        let at = sink.get_pos();
        std::thread::sleep(Duration::from_millis(45));
        assert_eq!(sink.get_pos(), at);
        sink.set_volume(0.25);
        assert_eq!(sink.volume(), 0.25);
        sink.set_volume(0.);
        sink.play();
        sink.try_seek(Duration::from_millis(480))
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        std::thread::sleep(Duration::from_millis(90));
        assert!(sink.get_pos() >= Duration::from_millis(480));
        sink.stop();
        eprintln!(
            "muted playback, pause, volume, seek and stop {}",
            Path::new(file).file_name().unwrap().to_string_lossy()
        );
    }
    player.next(1);
    assert_eq!(player.index, 0);
    player.next(-1);
    assert_eq!(player.index, files.len() - 1);
    for mode in [1, 0, 2] {
        player.mode = mode;
        wait(&mut player)?;
        let before = player.index;
        player.sink.as_ref().unwrap().skip_one();
        std::thread::sleep(Duration::from_millis(100));
        player.tick(&ctx);
        assert!(player.loading.is_some());
        match mode {
            1 => assert_eq!(before, player.index),
            0 => assert_eq!(player.index, 0),
            _ => assert!(player.index < files.len()),
        }
    }
    Ok(())
}

#[test]
fn texture_layouts() -> Result<()> {
    fn put(header: &mut [u8], offset: usize, n: u32) {
        header[offset..offset + 4].copy_from_slice(&n.to_le_bytes())
    }
    // Minimal in-memory headers isolate block dispatch. No external decoder or GPU is used.
    for format in [131, 135, 137, 139, 141, 143, 145, 147, 149, 151, 157] {
        let mut sample = vec![0; 176];
        sample[..12].copy_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
        for (i, v) in [
            (12, format),
            (16, 1),
            (20, 4),
            (24, 4),
            (36, 1),
            (40, 1),
            (48, 104),
            (52, 44),
            (80, 160),
            (88, 16),
            (96, 16),
            (104, 44),
        ] {
            put(&mut sample, i, v)
        }
        if format == 145 {
            sample[160] = 64;
        }
        if format == 157 {
            sample[160..].copy_from_slice(&[
                252, 253, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255,
            ]);
        }
        let image = texture(&sample, true)?;
        assert_eq!(image.dimensions(), (4, 4));
        if format == 157 {
            assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        }
    }
    // Two 1-pixel rows with KTX1 4-byte row alignment.
    let mut rgb = vec![0; 76];
    rgb[..12].copy_from_slice(b"\xabKTX 11\xbb\r\n\x1a\n");
    for (i, v) in [
        (12, 0x04030201),
        (16, 0x1401),
        (20, 1),
        (24, 0x1907),
        (28, 0x8051),
        (32, 0x1907),
        (36, 1),
        (40, 2),
        (52, 1),
        (56, 1),
        (64, 8),
    ] {
        put(&mut rgb, i, v)
    }
    rgb[68..].copy_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0]);
    assert_eq!(texture(&rgb, false)?.get_pixel(0, 1).0, [0, 255, 0, 255]);
    let dir = std::env::temp_dir().join(format!("mb-dds-{}", std::process::id()));
    fs::create_dir(&dir)?;
    for (cube, layers) in [(true, 1), (false, 3)] {
        let mut buf = vec![0; 148];
        for (offset, value) in [
            (0, 0x20534444),
            (4, 124),
            (8, 0x100f),
            (12, 2),
            (16, 2),
            (20, 8),
            (28, 1),
            (76, 32),
            (80, 4),
            (84, 0x30315844),
            (108, 0x1008),
            (112, if cube { 0xfe00 } else { 0 }),
            (128, 28),
            (132, 3),
            (136, if cube { 4 } else { 0 }),
            (140, layers),
        ] {
            put(&mut buf, offset, value)
        }
        for i in 0..if cube { 6 } else { layers } {
            buf.extend_from_slice(&[if i == 0 { 255 } else { 0 }, i as u8, 0, 255].repeat(4));
        }
        let file = dir.join("layers.dds");
        fs::write(&file, buf)?;
        let image = still(&crate::library::inspect(&file).unwrap())?.to_rgba8();
        assert_eq!(image.get_pixel(1, 1).0, [255, 0, 0, 255]);
    }
    fs::remove_dir_all(dir)?;
    Ok(())
}
