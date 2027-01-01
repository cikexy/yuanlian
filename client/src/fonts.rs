use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

/// Named font family holding the semibold CJK face. Regular UI text uses the
/// default proportional family (first font = regular CJK face).
pub const SEMIBOLD_FAMILY: &str = "yuanlian_semibold";

/// Returns the font family used for page titles, card headings and buttons.
pub fn semibold_family() -> FontFamily {
    FontFamily::Name(SEMIBOLD_FAMILY.into())
}

const REGULAR_KEY: &str = "yl_cjk_regular";
const SEMIBOLD_KEY: &str = "yl_cjk_semibold";

/// Regular-weight system CJK fonts: (path, face index inside a TTC collection).
/// macOS PingFang SC (UU Remote's font) is probed separately because newer
/// macOS versions only ship it inside the MobileAsset store.
const REGULAR_FONTS: &[(&str, u32)] = &[
    ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
    ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
    ("/Library/Fonts/Arial Unicode.ttf", 0),
    // Windows
    ("C:\\Windows\\Fonts\\msyh.ttc", 0),
    ("C:\\Windows\\Fonts\\msyh.ttf", 0),
    ("C:\\Windows\\Fonts\\simhei.ttf", 0),
    ("C:\\Windows\\Fonts\\simsun.ttc", 0),
    // Linux
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc", 2),
    ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
    ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0),
    ("/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc", 0),
];

/// Bold/semibold system CJK fonts for headings. When none is available the
/// semibold family falls back to the regular face.
const SEMIBOLD_FONTS: &[(&str, u32)] = &[
    // Windows (Microsoft YaHei Bold, same family UU Remote uses on Windows)
    ("C:\\Windows\\Fonts\\msyhbd.ttc", 0),
    ("C:\\Windows\\Fonts\\msyhbd.ttf", 0),
    // Linux
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2),
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 2),
    ("/usr/share/fonts/truetype/noto/NotoSansCJK-Bold.ttc", 2),
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc", 2),
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc", 2),
];

/// Face indices inside PingFang.ttc: 3 = PingFang SC Regular, 11 = PingFang SC Semibold.
const PINGFANG_SC_REGULAR: u32 = 3;
const PINGFANG_SC_SEMIBOLD: u32 = 11;

/// Finds PingFang.ttc on macOS. Besides the classic locations, macOS 13+
/// keeps it in the MobileAsset font store (`.../com_apple_MobileAsset_Font*/*/AssetData/PingFang.ttc`).
fn pingfang_path() -> Option<String> {
    for fixed in ["/System/Library/Fonts/PingFang.ttc", "/Library/Fonts/PingFang.ttc"] {
        if std::path::Path::new(fixed).is_file() {
            return Some(fixed.to_string());
        }
    }
    let assets = std::fs::read_dir("/System/Library/AssetsV2").ok()?;
    let mut roots: Vec<std::path::PathBuf> = assets
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("com_apple_MobileAsset_Font"))
        })
        .collect();
    roots.sort();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue; };
        let mut dirs: Vec<std::path::PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        dirs.sort();
        for dir in dirs {
            let candidate = dir.join("AssetData").join("PingFang.ttc");
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn load_face(fonts: &mut FontDefinitions, key: &str, path: &str, index: u32) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    fonts.font_data.insert(key.to_owned(), Arc::new(data));
    true
}

/// Loads the system CJK fonts and builds the proportional / semibold families.
/// Returns a short description of what was loaded, or `None` when nothing was found.
pub fn install(ctx: &egui::Context) -> Option<String> {
    let env_path = std::env::var("YUANLIAN_CJK_FONT")
        .ok()
        .filter(|path| !path.trim().is_empty());
    let mut fonts = FontDefinitions::default();

    let mut regular: Option<(String, String)> = None;
    if let Some(path) = &env_path {
        if load_face(&mut fonts, REGULAR_KEY, path, 0) {
            regular = Some((path.clone(), format!("{path} (YUANLIAN_CJK_FONT)")));
        }
    }
    let mut semibold_loaded = false;
    if regular.is_none() {
        if let Some(path) = pingfang_path() {
            if load_face(&mut fonts, REGULAR_KEY, &path, PINGFANG_SC_REGULAR) {
                regular = Some(("pingfang".to_string(), format!("{path} [PingFang SC Regular]")));
                if load_face(&mut fonts, SEMIBOLD_KEY, &path, PINGFANG_SC_SEMIBOLD) {
                    semibold_loaded = true;
                }
            }
        }
    }
    if regular.is_none() {
        for (path, index) in REGULAR_FONTS {
            if load_face(&mut fonts, REGULAR_KEY, path, *index) {
                regular = Some(((*path).to_string(), format!("{path} (face {index})")));
                break;
            }
        }
    }
    let Some((regular_source, description)) = regular else {
        // Even without a system CJK font, bind the semibold family to the
        // bundled fallback so headings never panic on font lookup.
        let fallback = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        fonts.families.insert(semibold_family(), fallback);
        ctx.set_fonts(fonts);
        return None;
    };

    // Semibold face: PingFang SC Semibold was loaded above; otherwise probe the
    // dedicated bold candidates (unless the user forced a custom font file).
    if !semibold_loaded && env_path.is_none() {
        for (path, index) in SEMIBOLD_FONTS {
            if load_face(&mut fonts, SEMIBOLD_KEY, path, *index) {
                semibold_loaded = true;
                break;
            }
        }
    }

    // Our CJK face becomes the primary proportional font (Latin letters, digits
    // and Chinese all share one typeface), with egui's bundled fonts as fallback.
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, REGULAR_KEY.to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(REGULAR_KEY.to_owned());

    let semibold_list = if semibold_loaded {
        vec![SEMIBOLD_KEY.to_owned(), REGULAR_KEY.to_owned()]
    } else {
        vec![REGULAR_KEY.to_owned()]
    };
    fonts
        .families
        .insert(semibold_family(), semibold_list);

    let mut mono = fonts.families[&FontFamily::Monospace].clone();
    for path in [r"C:\Windows\Fonts\consola.ttf", "/System/Library/Fonts/Menlo.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", "/usr/share/fonts/dejavu/DejaVuSansMono.ttf"] {
        if load_face(&mut fonts, "terminal_mono", path, 0) {
            mono.insert(0, "terminal_mono".into());
            fonts.families.insert(FontFamily::Name("terminal_mono".into()), mono);
            break;
        }
    }
    ctx.set_fonts(fonts);
    let mut loaded = description;
    if semibold_loaded {
        loaded.push_str(" + semibold face");
    } else {
        loaded.push_str(&format!(" (regular only; semibold falls back, base={regular_source})"));
    }
    Some(loaded)
}
