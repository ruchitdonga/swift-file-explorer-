//! Windows Search index queries (filled in with M7).

use crate::jobs::Cancel;
use std::path::{Path, PathBuf};

/// Paths under `root` whose indexed contents contain `text`, or `None`
/// when the folder isn't indexed or the index is unavailable.
pub fn query(_root: &Path, _text: &str, _cancel: &Cancel) -> Option<Vec<PathBuf>> {
    None
}
