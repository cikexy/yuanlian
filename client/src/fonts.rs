use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

/// Candidate system fonts with CJK coverage: (path, face index inside a TTC collection).
/// egui's bundled fonts only cover Latin, so Chinese UI text needs a runtime system font.
const CJK_FONTS: &[(&str, u32)] = &[
    // macOS
    ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
    ("/Library/Fonts/Arial Unicode.ttf", 0),
    ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
    ("/System/Library/Fonts/PingFang.ttc", 0),
    // Windows
    ("C:\\Windows\\Fonts\\msyh.ttc", 0),
    ("C:\\Windows\\Fonts\\msyh.ttf", 0),
    ("C:\\Windows\\Fonts\\simhei.ttf", 0),
    ("C:\\Windows\\Fonts\\simsun.ttc", 0),
    // Linux
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 0),
    ("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", 0),
    ("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc", 0),
    ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
    ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0),
    ("/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc", 0),
];

const FONT_KEY: &str = "cjk_fallback";

/// Loads the first available CJK font and appends it as a fallback for both font families.
/// Returns the path that was loaded, or `None` when no system CJK font could be found.
pub fn install(ctx: &egui::Context) -> Option<String> {
    let env_path = std::env::var("YUANLIAN_CJK_FONT").ok();
    let env_candidate = env_path
        .as_deref()
        .map(|path| (path, 0u32))
        .into_iter();
    let candidates = env_candidate.chain(CJK_FONTS.iter().copied());

    let mut chosen: Option<String> = None;
    let mut fonts = FontDefinitions::default();
    for (path, index) in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        fonts.font_data.insert(FONT_KEY.to_owned(), Arc::new(data));
        chosen = Some(path.to_string());
        break;
    }

    let path = chosen?;
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push(FONT_KEY.to_owned());
    }
    ctx.set_fonts(fonts);
    Some(path)
}
