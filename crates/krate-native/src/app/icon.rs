//! The icon of an app as the shell shows it on its windows.

use std::path::{Path, PathBuf};

use image::imageops::{FilterType, resize};

use crate::package::icons::{encode, load};

/// Enough for a title bar, a task bar and a dock at twice their size.
const EDGE: u32 = 256;

/// The icon of the config as a PNG, or why there is none. Packaging reports the
/// same as errors, but an app starts without an icon too.
pub fn read(root: &Path, icon: &str) -> Result<Vec<u8>, String> {
    let path: PathBuf = krate_diag::paths::native(root.join(icon));
    let real = krate_diag::paths::canonicalize;
    let (Ok(inside), Ok(file)) = (real(root), real(&path)) else {
        return Err(format!("native.icons: {} does not exist", path.display()));
    };
    if !file.starts_with(&inside) {
        return Err(format!("native.icons {icon} is outside the project"));
    }
    let image = load(&path).map_err(|e| format!("native.icons: {e}"))?;
    let image = if image.width() == EDGE {
        image
    } else {
        resize(&image, EDGE, EDGE, FilterType::CatmullRom)
    };
    encode(image).map_err(|e| format!("native.icons: {e}"))
}
