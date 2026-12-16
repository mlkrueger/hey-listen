//! The app icon on Linux: written into the user's icon theme under the app ID, so
//! the app launcher, the window, notifications and the tray find it by name.
//! Sources: `assets/icons/` (shared with the macOS app and the web dashboard).

use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::gui::APP_ID;

pub const APP_SVG: &[u8] = include_bytes!("../assets/icons/app.svg");
pub const GLYPH_SVG: &[u8] = include_bytes!("../assets/icons/glyph.svg");

/// The icon theme folder this writes into (~/.local/share/icons).
pub fn theme_root() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.data_dir().join("icons"))
}

/// The files: the full icon, and the one-color mark that GNOME recolors to the
/// top bar's text color (a "-symbolic" icon).
fn files() -> Option<[(PathBuf, &'static [u8]); 2]> {
    let hicolor = theme_root()?.join("hicolor");
    Some([
        (hicolor.join(format!("scalable/apps/{APP_ID}.svg")), APP_SVG),
        (
            hicolor.join(format!("symbolic/apps/{APP_ID}-symbolic.svg")),
            GLYPH_SVG,
        ),
    ])
}

/// Write the icons if they are missing or out of date. Cheap when they are there.
pub fn install() -> Result<Vec<PathBuf>> {
    let mut written = vec![];
    for (path, data) in files().context("no home folder")? {
        if std::fs::read(&path).is_ok_and(|have| have == data) {
            continue;
        }
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, data).with_context(|| format!("writing {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

pub fn uninstall() -> Vec<PathBuf> {
    files()
        .into_iter()
        .flatten()
        .filter_map(|(path, _)| std::fs::remove_file(&path).ok().map(|()| path))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sources_are_svg() {
        for data in [super::APP_SVG, super::GLYPH_SVG] {
            assert!(std::str::from_utf8(data).unwrap().starts_with("<svg"));
        }
    }
}
