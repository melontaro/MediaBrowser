use eframe::egui::*;

pub const TEAL: Color32 = Color32::from_rgb(95, 226, 193);
pub const CANVAS: Color32 = Color32::from_rgb(16, 20, 28);
pub const MUTED: Color32 = Color32::from_rgb(158, 171, 190);
const PANEL: Color32 = Color32::from_rgb(24, 29, 39);
const LINE: Color32 = Color32::from_rgb(49, 58, 72);
const TEXT: Color32 = Color32::from_rgb(220, 227, 238);

pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::path::PathBuf::from(
        std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()),
    )
    .join("Fonts");
    let heading = FontFamily::Name("heading".into());
    let mut bold = Vec::new();
    // Keep egui's symbol fonts and the fixed-width Latin face as fallbacks.
    for (file, weight) in [
        ("msyh.ttc", false),
        ("segoeui.ttf", false),
        ("msyhbd.ttc", true),
        ("segoeuib.ttf", true),
    ] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(file.into(), FontData::from_owned(bytes).into());
            if weight {
                bold.insert(0, file.into());
            } else {
                fonts
                    .families
                    .get_mut(&FontFamily::Proportional)
                    .unwrap()
                    .insert(0, file.into());
                if file == "msyh.ttc" {
                    fonts
                        .families
                        .get_mut(&FontFamily::Monospace)
                        .unwrap()
                        .push(file.into());
                }
            }
        }
    }
    bold.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(heading.clone(), bold);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Dark);
    ctx.style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Heading, FontId::new(20., heading));
        for t in [TextStyle::Body, TextStyle::Button] {
            s.text_styles.insert(t, FontId::proportional(15.));
        }
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(13.));
        s.spacing.button_padding = vec2(10., 5.);
        s.spacing.item_spacing = vec2(7., 7.);
        s.visuals = Visuals::dark();
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = Color32::from_rgb(30, 36, 47);
        v.extreme_bg_color = CANVAS;
        v.selection.bg_fill = Color32::from_rgb(27, 81, 77);
        v.selection.stroke = Stroke::new(1_f32, TEAL);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, LINE);
        v.widgets.noninteractive.fg_stroke.color = TEXT;
        for (widget, fill, ink) in [
            (&mut v.widgets.inactive, Color32::from_rgb(40, 48, 62), TEXT),
            (
                &mut v.widgets.hovered,
                Color32::from_rgb(54, 67, 84),
                Color32::WHITE,
            ),
            (&mut v.widgets.active, Color32::from_rgb(34, 87, 83), TEAL),
        ] {
            widget.corner_radius = 6.into();
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.fg_stroke.color = ink;
            widget.bg_stroke = Stroke::NONE;
            widget.expansion = 0.;
        }
    });
}

pub fn panel() -> Frame {
    Frame::new()
        .fill(PANEL)
        .inner_margin(Margin::symmetric(12, 10))
}

// A landscape in a rounded tile, shared by the wordmark and drop target.
pub fn mark(ui: &mut Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let pt = |x, y| r.min + vec2(x, y) * size;
    let p = ui.painter();
    p.rect_filled(r, size * 0.24, TEAL);
    p.circle_filled(pt(0.68, 0.31), size * 0.09, CANVAS);
    p.add(Shape::convex_polygon(
        vec![pt(0.14, 0.76), pt(0.41, 0.34), pt(0.72, 0.76)],
        CANVAS,
        Stroke::NONE,
    ));
    p.add(Shape::convex_polygon(
        vec![pt(0.43, 0.76), pt(0.69, 0.5), pt(0.88, 0.76)],
        CANVAS,
        Stroke::NONE,
    ));
}
