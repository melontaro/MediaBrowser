#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod app;
mod library;
mod media;
mod spine;
mod spine_gpu;
mod theme;
mod view;
mod watch;
mod windows;
use eframe::egui::*;
use std::{fs, path::PathBuf};
fn main() -> anyhow::Result<()> {
    let bin = std::env::current_exe()?.parent().unwrap().to_path_buf();
    let root = if let Some(path) = std::env::var_os("MEDIABROWSER_HOME") {
        PathBuf::from(path)
    } else if bin.join("portable.flag").exists() {
        bin
    } else {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("MediaBrowser")
    };
    let data = root.join("Data");
    let cache = root.join("Cache");
    fs::create_dir_all(&data)?;
    fs::create_dir_all(&cache)?;
    let mut viewport = ViewportBuilder::default()
        .with_inner_size([1320., 840.])
        .with_min_inner_size([900., 580.]);
    if cfg!(feature = "acceptance") && std::env::var_os("MB_QA_MODE").is_some() {
        viewport = viewport.with_active(false).with_position([-4800., -3200.]);
    }
    let opts = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        persistence_path: Some(data.join("ui.ron")),
        ..Default::default()
    };
    eframe::run_native(
        "MediaBrowser",
        opts,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            theme::install(ctx);
            if let Some(rs) = cc.wgpu_render_state.as_ref() {
                crate::spine_gpu::Gpu::init(ctx, rs);
            }
            Ok(Box::new(app::App::new(
                ctx,
                data.join("library.sqlite"),
                cache,
            )?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
