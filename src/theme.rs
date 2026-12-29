//! Dark theme and fonts, matching memwarden.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals,
};

use wisak::i18n::Lang;

pub const BG: Color32 = Color32::from_rgb(0x0f, 0x13, 0x1a);
pub const CARD: Color32 = Color32::from_rgb(0x18, 0x1e, 0x28);
pub const CARD_BORDER: Color32 = Color32::from_rgb(0x26, 0x2e, 0x3b);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xea, 0xf0);
pub const MUTED: Color32 = Color32::from_rgb(0x8a, 0x94, 0xa6);
pub const BLUE: Color32 = Color32::from_rgb(0x4c, 0x9a, 0xff);
pub const GREEN: Color32 = Color32::from_rgb(0x34, 0xd3, 0x99);
pub const AMBER: Color32 = Color32::from_rgb(0xfb, 0xbf, 0x24);
pub const RED: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);

/// Colors that tell networks apart in the graph.
pub const SERIES: [Color32; 12] = [
    BLUE,
    Color32::from_rgb(0xfb, 0x92, 0x3c),
    GREEN,
    Color32::from_rgb(0xf4, 0x72, 0xb6),
    AMBER,
    Color32::from_rgb(0xa7, 0x8b, 0xfa),
    Color32::from_rgb(0x22, 0xd3, 0xee),
    RED,
    Color32::from_rgb(0xa3, 0xe6, 0x35),
    Color32::from_rgb(0xd6, 0xa5, 0x7a),
    Color32::from_rgb(0xe8, 0x79, 0xf9),
    Color32::from_rgb(0xcb, 0xd5, 0xe1),
];

pub fn apply(ctx: &egui::Context) {
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = Color32::from_rgb(0x12, 0x17, 0x1f);
    v.faint_bg_color = Color32::from_rgb(0x15, 0x1b, 0x24);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = BLUE.gamma_multiply(0.35);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_BORDER);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.corner_radius = CornerRadius::same(6);
    }
    // Always dark, regardless of the system theme.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.visuals = v;
        s.spacing.item_spacing = egui::vec2(10.0, 10.0);
    });
}

/// Font file and the face index inside it.
type Font = (&'static str, u32);

#[cfg(windows)]
mod files {
    use super::Font;
    pub const TC: Font = (r"C:\Windows\Fonts\msjh.ttc", 0);
    pub const JA: Font = (r"C:\Windows\Fonts\YuGothM.ttc", 0);
    pub const KO: Font = (r"C:\Windows\Fonts\malgun.ttf", 0);
}
#[cfg(target_os = "macos")]
mod files {
    use super::Font;
    pub const TC: Font = ("/System/Library/Fonts/STHeiti Light.ttc", 0);
    pub const JA: Font = ("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0);
    pub const KO: Font = ("/System/Library/Fonts/AppleSDGothicNeo.ttc", 0);
}
#[cfg(not(any(windows, target_os = "macos")))]
mod files {
    use super::Font;
    const NOTO: &str = "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc";
    pub const TC: Font = (NOTO, 3);
    pub const JA: Font = (NOTO, 0);
    pub const KO: Font = (NOTO, 1);
}

/// Adds system fonts after egui's Latin fonts. The language's own font goes
/// first so shared Han characters use the right regional glyphs.
pub fn set_fonts(ctx: &egui::Context, lang: Lang) {
    use files::{JA, KO, TC};
    let chain = match lang {
        Lang::ZhTw | Lang::En => [TC, KO],
        Lang::Ja => [JA, KO],
        Lang::Ko => [KO, TC],
    };
    let mut fonts = FontDefinitions::default();
    for (i, (path, index)) in chain.into_iter().enumerate() {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let name = format!("{path}#{index}");
        let data = FontData { index, ..FontData::from_owned(bytes) };
        fonts.font_data.insert(name.clone(), Arc::new(data));
        let list = fonts.families.entry(FontFamily::Proportional).or_default();
        // Yu Gothic's baseline differs from egui's Latin font; let it draw both.
        if i == 0 && lang == Lang::Ja {
            list.insert(0, name.clone());
        } else {
            list.push(name.clone());
        }
        fonts.families.entry(FontFamily::Monospace).or_default().push(name);
    }
    ctx.set_fonts(fonts);
}

// Other systems may lack the fonts; they are for development only.
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_cover_every_language() {
        for (lang, text) in [
            (Lang::ZhTw, include_str!("../locales/zh-TW.yml")),
            (Lang::En, include_str!("../locales/en.yml")),
            (Lang::Ja, include_str!("../locales/ja.yml")),
            (Lang::Ko, include_str!("../locales/ko.yml")),
        ] {
            let ctx = egui::Context::default();
            set_fonts(&ctx, lang);
            ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
            let font = egui::FontId::proportional(14.0);
            // Also the names of all languages, which the menu always shows.
            let names = Lang::ALL.map(Lang::native_name).concat();
            let text = text.chars().chain(names.chars()).filter(|c| !c.is_control());
            let missing: String =
                ctx.fonts_mut(|f| text.filter(|c| !f.has_glyph(&font, *c)).collect());
            assert!(missing.is_empty(), "{}: no glyph for {missing}", lang.code());
        }
    }
}
