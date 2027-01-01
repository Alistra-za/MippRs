use eframe::egui::{
    self,
    style::{WidgetVisuals, Widgets},
    Color32, Stroke,
};

pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(pin_036_style);
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        ctx.add_font(egui::FontInsert::new(
            "Segoe UI",
            egui::FontData::from_owned(bytes),
            vec![egui::InsertFontFamily {
                family: egui::FontFamily::Proportional,
                priority: egui::FontPriority::Highest,
            }],
        ));
    }
}

// Tessalith crates/gui/src/look.rs at 30f886a48 keeps egui 0.36's spacing and colours.
fn pin_036_style(style: &mut egui::Style) {
    style.spacing.button_padding = egui::vec2(4., 1.);
    style.spacing.interact_size = egui::vec2(40., 18.);
    style.spacing.scroll.kinetic.rubber_band = false;
    let v = &mut style.visuals;
    let rgb = Color32::from_rgb;
    v.selection = egui::style::Selection::default();
    if v.dark_mode {
        v.widgets = Widgets {
            noninteractive: widget(27, 27, Some(60), 1., 140, 2),
            inactive: widget(60, 60, None, 1., 180, 2),
            hovered: widget(70, 70, Some(150), 1.5, 240, 3),
            active: widget(55, 55, Some(255), 2., 255, 2),
            open: widget(45, 27, Some(60), 1., 210, 2),
        };
        v.warn_fg_color = rgb(230, 160, 30);
        v.error_fg_color = rgb(240, 110, 110);
        v.weak_text_color = Some(Color32::from_gray(135));
    } else {
        v.widgets = Widgets {
            noninteractive: widget(248, 248, Some(190), 1., 80, 2),
            inactive: widget(230, 230, None, 1., 60, 2),
            hovered: widget(220, 220, Some(105), 1.5, 0, 3),
            active: widget(165, 165, Some(0), 2., 0, 2),
            open: widget(220, 220, Some(160), 1., 0, 2),
        };
        v.disabled_alpha = 0.85;
        v.warn_fg_color = rgb(140, 90, 0);
        v.error_fg_color = rgb(180, 40, 40);
        v.weak_text_color = Some(Color32::from_gray(100));
        v.hyperlink_color = rgb(0, 100, 180);
    }
}

fn widget(weak: u8, fill: u8, edge: Option<u8>, width: f32, text: u8, radius: u8) -> WidgetVisuals {
    let grey = Color32::from_gray;
    WidgetVisuals {
        weak_bg_fill: grey(weak),
        bg_fill: grey(fill),
        bg_stroke: edge.map(|c| Stroke::new(1., grey(c))).unwrap_or_default(),
        fg_stroke: Stroke::new(width, grey(text)),
        corner_radius: egui::CornerRadius::same(radius),
        expansion: 0.,
    }
}
