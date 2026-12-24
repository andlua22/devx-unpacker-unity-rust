//! Where the script index of one input, built by one build of this tool, lives:
//! `<root>/<input sha256>/<tool sha256>/`. Either change misses the cache.

use devx_scripts::index::ScriptIndex;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// SHA-256 of a file's contents, in hex.
pub fn file_digest(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        let read = std::io::Read::read(&mut file, &mut block)?;
        if read == 0 {
            break;
        }
        hasher.update(&block[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// `devx-cache` beside the cargo profile directory the tool runs from.
pub fn default_root() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let target = exe
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new("."));
    Ok(target.join("devx-cache"))
}

pub fn directory(root: &Path, input: &Path) -> std::io::Result<PathBuf> {
    directory_of(root, &file_digest(input)?)
}

/// [`directory`] for a caller that already has the input's digest.
pub fn directory_of(root: &Path, input_sha256: &str) -> std::io::Result<PathBuf> {
    // The executable stands for the tool version: any rebuild may read differently.
    let tool = file_digest(&std::env::current_exe()?)?;
    Ok(root.join(input_sha256).join(&tool[..16]))
}

/// The cached index, or `None` when this input and tool have none yet.
pub fn load(dir: &Path) -> Result<Option<ScriptIndex>, String> {
    if !dir.join("methods.tsv").is_file() {
        return Ok(None);
    }
    ScriptIndex::read_dir(dir)
        .map(Some)
        .map_err(|e| format!("{}: {e}", dir.display()))
}
