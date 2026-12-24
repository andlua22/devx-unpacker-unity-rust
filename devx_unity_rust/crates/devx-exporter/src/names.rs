//! The one allocator of output file names, for every kind of exported asset.
//!
//! An asset is known by its object: the file on disk that holds it, the path inside that file
//! and the path id. The same object keeps its path from run to run. When different objects
//! want the same name, one keeps it and every other one gets a suffix made from its identity.
//! Which one that is follows from the identities alone, not from the order of runs or of
//! loading. The price is that a run which brings in an object that sorts earlier moves the
//! file an earlier run wrote; the references to it in the manifest and the documents move too.
//!
//! Two files clash if their paths differ at most in case, so that the output also fits a disk
//! that ignores it.
//!
//! Files are first written below a staging directory and get their names when the run is done,
//! as one [`Commit`]. A file whose bytes are no longer what the record says is left where it is.

use devx_unity_schema::ObjectId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Component, Path, PathBuf};

mod commit;
mod portable;

pub(crate) use commit::{Commit, recover};
pub(crate) use portable::{Portable, retoken_text};
use commit::{JOURNAL, Staging};

/// The record of an unpack directory, which has no manifest.
const UNPACK_RECORD: &str = "devx-exports.json";
const ARCHIVES: [&str; 5] = ["apk", "apks", "xapk", "obb", "zip"];

#[cfg(test)]
mod tests;

/// Writes beside the file and renames over it, so it is never half written.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

/// One object that an output file was made from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Owner {
    /// As in the manifest: the path below the input, which depends on what the input was.
    pub source_file: String,
    pub path_id: i64,
    /// The file on disk, relative to the output directory, to see whether it is still there.
    origin: String,
    /// The path inside that file.
    inner: String,
    /// The part of the identity that does not depend on where the input is. Like `place`, it
    /// follows from the canonical path of the input alone, and names are made from the two.
    key: String,
    /// Hash of the canonical path of the file on disk.
    place: String,
    /// 0, or 1 for a panel's own image of the object.
    #[serde(default)]
    variant: u8,
    /// The object's name, for a manifest entry that several objects share.
    #[serde(default)]
    pub label: String,
}

impl Owner {
    pub(crate) fn id(&self) -> ObjectId {
        ObjectId::new(&self.source_file, self.path_id)
    }
}

/// Where one source file of the input is.
#[derive(Debug, Clone)]
struct Origin {
    origin: String,
    inner: String,
    key: String,
    place: String,
}

/// The canonical form of `path`, which need not exist: a split file has no file of its own
/// name, and then its folder places it.
fn canonical(path: &Path) -> PathBuf {
    if let Ok(found) = path.canonicalize() {
        return found;
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match path.file_name() {
        Some(name) => canonical(parent).join(name),
        None => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// Whether `path` is a file, or the first part of a split one.
fn holds_file(path: &Path) -> bool {
    let mut split = path.as_os_str().to_owned();
    split.push(".split0");
    path.is_file() || Path::new(&split).is_file()
}

/// One output file, as `exports.json` records it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Asset {
    /// The name it asked for, without a suffix.
    stem: String,
    ext: String,
    /// SHA-256 of the file.
    digest: String,
    /// It took the place of a file that no record owned, so it keeps that file's name.
    #[serde(default)]
    pinned: bool,
    /// Extensions of the files that go with it under the same stem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    companions: Vec<String>,
    /// SHA-256 of each file as it is on disk, by extension. `digest` is of the content before
    /// the names are put into a document.
    #[serde(default)]
    sha256: BTreeMap<String, String>,
    pub owners: Vec<Owner>,
}

impl Asset {
    /// The extension and path of each of its files, the file at `path` first.
    fn files<'a>(&'a self, path: &'a str) -> impl Iterator<Item = (&'a str, String)> {
        let stem = &path[..path.len() - self.ext.len()];
        std::iter::once((self.ext.as_str(), path.to_owned())).chain(
            self.companions
                .iter()
                .map(move |ext| (ext.as_str(), format!("{stem}{ext}"))),
        )
    }
}

/// What to do with a file that is in the way and that no record says anything about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unowned {
    /// Replace it if it looks like the same asset: the game trees of earlier versions.
    Similar,
    /// Replace it only if nothing changes.
    Identical,
}

/// What an earlier run says about a file that has no [`Asset`].
#[derive(Debug, Default)]
pub(crate) struct Legacy {
    pub objects: BTreeSet<ObjectId>,
    pub source_bundle: Option<String>,
}

/// A file that waits for its name. `stem` and `path` stand for the final ones wherever the run
/// writes them, and [`Resolution::rewrite`] puts the final ones in.
#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub stem: String,
    pub path: String,
    /// Where to write the file.
    pub file: PathBuf,
    index: usize,
}

#[derive(Debug)]
struct Staged {
    dir: String,
    stem: String,
    ext: String,
    token_stem: String,
    file: PathBuf,
    companions: Vec<(String, PathBuf)>,
    /// Identical files may be one asset.
    shared: bool,
    owners: Vec<Owner>,
}

impl Staged {
    fn token_path(&self, ext: &str) -> String {
        join(&self.dir, &self.token_stem, ext)
    }
}

/// The names of one finished run.
#[derive(Debug, Default)]
pub(crate) struct Resolution {
    /// Token stem to final stem.
    tokens: HashMap<String, String>,
    /// Token path to final path.
    paths: HashMap<String, String>,
    /// Paths of earlier runs that moved.
    pub moved: BTreeMap<String, String>,
    /// The paths of the files that this run made.
    pub written: BTreeSet<String>,
    /// Every output file, by its path.
    pub assets: BTreeMap<String, Asset>,
}

impl Resolution {
    /// The final form of a path or name that this run was given as a token.
    pub(crate) fn path(&self, token: &str) -> String {
        self.paths
            .get(token)
            .map_or_else(|| token.to_owned(), Clone::clone)
    }

    /// Puts the final names into a JSON text of this run.
    pub(crate) fn rewrite(&self, text: &str) -> String {
        replace_tokens(text, &self.tokens)
    }

    /// Notes that the run changes the content of the recorded file `path`. A file that was not
    /// what the record said stays so.
    pub(crate) fn rewritten(&mut self, path: &str, before: &[u8], after: &[u8]) {
        let before = digest_of(before);
        for (main, asset) in &mut self.assets {
            let Some(ext) = asset
                .files(main)
                .find_map(|(ext, file)| (file == path).then(|| ext.to_owned()))
            else {
                continue;
            };
            if asset.sha256.get(&ext) == Some(&before) {
                asset.sha256.insert(ext, digest_of(after));
            }
        }
    }

    /// Follows the moves of earlier files in a JSON text of an earlier run.
    pub(crate) fn follow_moves(&self, text: &str) -> String {
        // In one pass, so that two files can swap names.
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('"') {
            out.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            let mut close = 0;
            let bytes = rest.as_bytes();
            while close < bytes.len() && bytes[close] != b'"' {
                close += if bytes[close] == b'\\' { 2 } else { 1 };
            }
            let close = close.min(rest.len());
            let value = &rest[..close];
            // `path#label` names a part of a file.
            let (path, label) = value.split_at(value.find('#').unwrap_or(value.len()));
            out.push_str(self.moved.get(path).map_or(path, String::as_str));
            out.push_str(label);
            rest = &rest[close..];
            if let Some(after) = rest.strip_prefix('"') {
                out.push('"');
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }
}

fn join(dir: &str, stem: &str, ext: &str) -> String {
    let slash = if dir.is_empty() { "" } else { "/" };
    let dot = if ext.is_empty() { "" } else { "." };
    format!("{dir}{slash}{stem}{dot}{ext}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `file` can be a document that names other files of the run.
fn is_json(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "json")
}

fn digest_of(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn file_digest(path: &Path) -> io::Result<String> {
    crate::index_cache::file_digest(path)
}

/// Replaces each token in `text`. A token is `~<run>-<number>~`, and `<run>` is made up when
/// the run starts, so nothing that a game holds can be taken for one.
fn replace_tokens(text: &str, tokens: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('~') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = rest[1..]
            .find('~')
            .and_then(|close| tokens.get_key_value(&rest[..close + 2]));
        if let Some((token, stem)) = found {
            out.push_str(stem);
            rest = &rest[token.len()..];
        } else {
            out.push('~');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// [`replace_tokens`] from a reader to a writer, for documents that are too large to hold twice.
fn stream_tokens(
    mut from: impl io::Read,
    tokens: &HashMap<String, String>,
    mut to: impl io::Write,
) -> io::Result<()> {
    let longest = tokens.keys().map(String::len).max().unwrap_or(0);
    let mut block = vec![0; 1 << 16];
    // Read and not written yet: at most a block and the start of a token.
    let mut held: Vec<u8> = Vec::new();
    loop {
        let read = match from.read(&mut block) {
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        held.extend_from_slice(&block[..read]);
        let end = read == 0;
        let mut at = 0;
        while at < held.len() {
            let rest = &held[at..];
            let open = rest.iter().position(|&b| b == b'~').unwrap_or(rest.len());
            to.write_all(&rest[..open])?;
            at += open;
            let rest = &held[at..];
            // Whether this is a token shows within the length of the longest one.
            if rest.is_empty() || !end && rest.len() < longest {
                break;
            }
            let found = rest[1..]
                .iter()
                .take(longest.saturating_sub(1))
                .position(|&b| b == b'~')
                .and_then(|close| std::str::from_utf8(&rest[..close + 2]).ok())
                .and_then(|token| tokens.get_key_value(token));
            if let Some((token, stem)) = found {
                to.write_all(stem.as_bytes())?;
                at += token.len();
            } else {
                to.write_all(b"~")?;
                at += 1;
            }
        }
        held.drain(..at);
        if end {
            return Ok(());
        }
    }
}

/// Puts `tokens` into the document `file`.
fn retoken_file(file: &Path, tokens: &HashMap<String, String>) -> io::Result<()> {
    let mut partial = file.as_os_str().to_owned();
    partial.push(".partial");
    let mut out = io::BufWriter::new(std::fs::File::create(&partial)?);
    stream_tokens(std::fs::File::open(file)?, tokens, &mut out)?;
    io::Write::flush(&mut out)?;
    std::fs::rename(partial, file)
}

/// The digest that `file` would have with `tokens` in it.
fn retokened_digest(file: &Path, tokens: &HashMap<String, String>) -> io::Result<String> {
    struct Hasher(Sha256);
    impl io::Write for Hasher {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut hasher = Hasher(Sha256::new());
    stream_tokens(std::fs::File::open(file)?, tokens, &mut hasher)?;
    Ok(hex(&hasher.0.finalize()))
}

/// The files that no record owns and that new ones must not clash with, by lowercased path.
#[derive(Default)]
struct InTheWay(HashMap<String, Vec<String>>);

impl InTheWay {
    fn scan(root: &Path, dirs: &BTreeSet<&str>, recorded: &BTreeSet<String>) -> io::Result<Self> {
        let mut found = Self::default();
        for &dir in dirs {
            let entries = match std::fs::read_dir(root.join(dir)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let entry = entry?;
                let path = join(dir, &entry.file_name().to_string_lossy(), "");
                if !recorded.contains(&path) && entry.path().is_file() {
                    found.0.entry(path.to_lowercase()).or_default().push(path);
                }
            }
        }
        Ok(found)
    }

    /// The file that clashes with `path`, itself if it is there.
    fn find(&self, path: &str) -> Option<&str> {
        let all = self.0.get(&path.to_lowercase())?;
        all.iter()
            .find(|found| *found == path)
            .or_else(|| all.first())
            .map(String::as_str)
    }
}

fn png_size(path: &Path) -> Option<[u8; 8]> {
    let mut head = [0; 24];
    io::Read::read_exact(&mut std::fs::File::open(path).ok()?, &mut head).ok()?;
    head[16..].try_into().ok()
}

fn relative_to(path: &Path, base: &Path) -> String {
    let path_parts: Vec<Component> = path.components().collect();
    let base_parts: Vec<Component> = base.components().collect();
    let common = path_parts
        .iter()
        .zip(&base_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = Vec::new();
    if common > 0 {
        parts.resize(base_parts.len() - common, "..".to_owned());
    }
    parts.extend(
        path_parts[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

/// The groups of this run by the directory, path id and inner path of their objects.
type Current<'a> = HashMap<(&'a str, i64, &'a str), Vec<(usize, &'a Owner)>>;

/// The name of a recorded file, without its directory and extension.
fn name_of(path: &str, ext: &str) -> String {
    let file = path.rsplit_once('/').map_or(path, |(_, file)| file);
    let length = if ext.is_empty() {
        file.len()
    } else {
        file.len().saturating_sub(ext.len() + 1)
    };
    file[..length].to_owned()
}

/// A group of objects that share one output file.
struct Group {
    dir: String,
    stem: String,
    /// The name of the file without a record that it took.
    pinned: Option<String>,
    /// Sorted by rank.
    owners: Vec<Owner>,
    /// Index into the staged files of this run.
    staged: Option<usize>,
    /// Path of an earlier run that holds the content.
    old: Option<String>,
    ext: String,
    digest: String,
    companions: Vec<String>,
    /// SHA-256 of the files as they will be on disk.
    sha256: BTreeMap<String, String>,
    /// The name it has to keep, because its file is not what the record says.
    frozen: Option<String>,
}

impl Group {
    /// The lowercased paths of its files under `name`.
    fn paths<'a>(&'a self, name: &'a str) -> impl Iterator<Item = String> + 'a {
        std::iter::once(&self.ext)
            .chain(&self.companions)
            .map(move |ext| join(&self.dir, name, ext).to_lowercase())
    }

    fn is_free(&self, name: &str, taken: &BTreeSet<String>) -> bool {
        self.paths(name).all(|path| !taken.contains(&path))
    }
}

/// Which of the objects that want one name gets it: the smallest rank.
fn rank(dir: &str, owner: &Owner) -> (u8, bool, bool, String, i64, String) {
    let low = owner.key.to_ascii_lowercase();
    let preferred: &[&str] = match dir.split('/').next().unwrap_or(dir) {
        "audio" => &["sound/", "audio/", "bgm/", "sfx/"],
        "ui" => &["icon", "uiatlas", "/ui"],
        "ui_panels" => &["ui/"],
        "scenes" | "models" | "runtime" => &["sceneprefab/", "role/", "partskinmesh/", "model/"],
        _ => &[],
    };
    (
        owner.variant,
        low.contains("bin/data/"),
        !preferred.iter().any(|tag| low.contains(tag)),
        owner.key.clone(),
        owner.path_id,
        owner.place.clone(),
    )
}

pub(crate) struct Names {
    root: PathBuf,
    input: PathBuf,
    staging: Staging,
    staged: Vec<Staged>,
    /// What owners are recorded relative to: where the files end up.
    base: PathBuf,
    /// What makes the tokens of this run its own, if not the staging directory.
    token_run: Option<String>,
    /// Staged files that identical content can join, by directory, stem and digest.
    shared: HashMap<(String, String, String), usize>,
    origins: HashMap<String, Origin>,
    count: usize,
    /// Whether the `.json` files of this run name other files of it.
    documents: bool,
}

impl Names {
    /// Names files below `root`, an existing directory, made from the files of `input`.
    pub(crate) fn new(root: &Path, input: &Path) -> io::Result<Self> {
        Ok(Self {
            root: root.to_path_buf(),
            input: input.to_path_buf(),
            staging: Staging::create(root)?,
            staged: Vec::new(),
            base: root.to_path_buf(),
            token_run: None,
            shared: HashMap::new(),
            origins: HashMap::new(),
            count: 0,
            documents: true,
        })
    }

    /// The file on disk that holds `source_file`, and the path inside it.
    fn origin(&mut self, source_file: &str) -> Origin {
        if let Some(found) = self.origins.get(source_file) {
            return found.clone();
        }
        let parts: Vec<&str> = source_file.split(['/', '\\']).collect();
        let (disk, inner) = if self.input.is_dir() {
            let mut disk = self.input.clone();
            let mut used = 0;
            for part in &parts {
                disk.push(part);
                used += 1;
                if holds_file(&disk) {
                    break;
                }
            }
            (disk, parts[used..].join("/"))
        } else {
            let name = self.input.file_name().and_then(|n| n.to_str());
            let skip = usize::from(name == parts.first().copied());
            (self.input.clone(), parts[skip..].join("/"))
        };
        let disk = canonical(&disk);
        let names: Vec<String> = disk
            .components()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        let archive = names
            .last()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(_, ext)| ARCHIVES.contains(&ext.to_ascii_lowercase().as_str()));
        let keep = if archive { 1 } else { 2 };
        let mut key = names[names.len().saturating_sub(keep)..].join("/");
        if !inner.is_empty() {
            key.push('/');
            key.push_str(&inner);
        }
        let found = Origin {
            origin: relative_to(&disk, &canonical(&self.base)),
            inner,
            key,
            place: hex(&Sha256::digest(disk.as_os_str().as_encoded_bytes())[..8]),
        };
        self.origins.insert(source_file.to_owned(), found.clone());
        found
    }

    pub(crate) fn owner(&mut self, source_file: &str, path_id: i64, label: &str) -> Owner {
        let source_file = source_file.replace('\\', "/");
        let Origin {
            origin,
            inner,
            key,
            place,
        } = self.origin(&source_file);
        Owner {
            source_file,
            path_id,
            origin,
            inner,
            key,
            place,
            variant: 0,
            label: label.to_owned(),
        }
    }

    /// The same, for a panel's own image of the object.
    pub(crate) fn panel_owner(&mut self, source_file: &str, path_id: i64, label: &str) -> Owner {
        Owner {
            variant: 1,
            ..self.owner(source_file, path_id, label)
        }
    }

    /// Reserves a name for a file of one object. Nothing is kept until [`Self::claim`].
    pub(crate) fn stage(&mut self, dir: &str, ext: &str) -> Token {
        let index = self.count;
        self.count += 1;
        let run = self.token_run.as_ref().unwrap_or(&self.staging.unique);
        let token_stem = format!("~{run}-{index}~");
        Token {
            path: join(dir, &token_stem, ext),
            stem: token_stem,
            file: self.staging.dir.join(format!("{index}.{ext}")),
            index,
        }
    }

    /// Where to write a file that goes with `token` under the same stem.
    pub(crate) fn companion(&self, token: &Token, ext: &str) -> PathBuf {
        self.staging.dir.join(format!("{}.{ext}", token.index))
    }

    /// Keeps the file of `token` as the asset of `owner`. `companions` were written where
    /// [`Self::companion`] said.
    pub(crate) fn claim(&mut self, token: &Token, stem: &str, owner: Owner, companions: &[&str]) {
        let dir = token.path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let ext = token.path[token.path.find(&token.stem).unwrap_or(0) + token.stem.len()..]
            .trim_start_matches('.')
            .to_owned();
        let companions = companions
            .iter()
            .map(|&ext| (ext.to_owned(), self.companion(token, ext)))
            .collect();
        self.staged.push(Staged {
            dir: dir.to_owned(),
            stem: stem.to_owned(),
            ext,
            token_stem: token.stem.clone(),
            file: token.file.clone(),
            companions,
            shared: false,
            owners: vec![owner],
        });
    }

    /// Stages and claims `bytes`. Returns the token path.
    pub(crate) fn add(
        &mut self,
        dir: &str,
        stem: &str,
        ext: &str,
        bytes: &[u8],
        owner: Owner,
    ) -> io::Result<String> {
        let token = self.stage(dir, ext);
        std::fs::write(&token.file, bytes)?;
        self.claim(&token, stem, owner, &[]);
        Ok(token.path)
    }

    /// As [`Self::add`], but objects with identical images and one name share the file.
    pub(crate) fn add_image(
        &mut self,
        dir: &str,
        stem: &str,
        png: &[u8],
        owner: Owner,
    ) -> io::Result<String> {
        let key = (dir.to_owned(), stem.to_owned(), hex(&Sha256::digest(png)));
        if let Some(&index) = self.shared.get(&key) {
            let staged = &mut self.staged[index];
            staged.owners.push(owner);
            return Ok(staged.token_path("png"));
        }
        let path = self.add(dir, stem, "png", png, owner)?;
        let index = self.staged.len() - 1;
        self.staged[index].shared = true;
        self.shared.insert(key, index);
        Ok(path)
    }

    fn origin_exists(&self, origin: &str) -> bool {
        let disk = self.root.join(origin);
        let mut split = disk.clone().into_os_string();
        split.push(".split0");
        disk.exists() || Path::new(&split).exists()
    }

    /// Whether a recorded owner is the object that this run calls `now`. An input that has
    /// gone from where it was is the same if its folder and name are the same, or if it is
    /// now in a folder of another name and what it gives has not changed.
    fn same_object(&self, recorded: &Owner, now: &Owner, unchanged: bool) -> bool {
        let file_name = |origin: &str| origin.rsplit('/').next().map(ToOwned::to_owned);
        recorded.variant == now.variant
            && recorded.path_id == now.path_id
            && recorded.inner == now.inner
            && (recorded.place == now.place
                // The output moved together with the input.
                || recorded.origin == now.origin
                || (recorded.key == now.key
                    || unchanged && file_name(&recorded.origin) == file_name(&now.origin))
                    && !self.origin_exists(&recorded.origin))
    }

    /// Whether the files of `asset` that are there hold what the record says.
    fn intact(&self, path: &str, asset: &Asset) -> io::Result<bool> {
        for (ext, file) in asset.files(path) {
            let file = self.root.join(file);
            if file.is_file() && asset.sha256.get(ext) != Some(&file_digest(&file)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether a file without a record is known to be this group's: `Some(true)` if it holds
    /// the same bytes, `Some(false)` if an earlier run says whose it is.
    fn identified(
        &self,
        group: &Group,
        file: &Path,
        legacy: Option<&Legacy>,
        unowned: Unowned,
    ) -> io::Result<Option<bool>> {
        if group.staged.is_none() {
            return Ok(None);
        }
        if file_digest(file)? == group.digest {
            return Ok(Some(true));
        }
        let Some(legacy) = legacy.filter(|_| unowned == Unowned::Similar) else {
            return Ok(None);
        };
        let known = if !legacy.objects.is_empty() {
            group
                .owners
                .iter()
                .any(|o| legacy.objects.contains(&o.id()))
        } else if let Some(bundle) = &legacy.source_bundle {
            let parent = |path: &str| path.rsplit_once('/').map(|(p, _)| p.to_owned());
            group
                .owners
                .iter()
                .any(|o| parent(&o.source_file) == parent(bundle))
        } else {
            false
        };
        Ok(known.then_some(false))
    }

    /// The same, and also `Some(false)` for a file that nothing speaks of but that looks like
    /// an earlier form of this group's.
    fn looks_like(
        &self,
        group: &Group,
        file: &Path,
        legacy: Option<&Legacy>,
        unowned: Unowned,
    ) -> io::Result<Option<bool>> {
        let identified = self.identified(group, file, legacy, unowned)?;
        let recorded = legacy.is_some_and(|l| !l.objects.is_empty() || l.source_bundle.is_some());
        if identified.is_some()
            || recorded
            || unowned == Unowned::Identical
            || group.staged.is_none()
        {
            return Ok(identified);
        }
        let staged = &self.staged[group.staged.unwrap_or_default()].file;
        let alike = match group.ext.as_str() {
            "png" => png_size(file).is_some_and(|size| png_size(staged) == Some(size)),
            "wav" | "ogg" | "mp3" | "ttf" | "otf" => {
                std::fs::metadata(file)?.len() == std::fs::metadata(staged)?.len()
            }
            _ => true,
        };
        Ok(alike.then_some(false))
    }

    /// Gives every file of this run its name, beside the files that earlier runs recorded in
    /// `previous`, and plans the moves. Nothing changes before [`Commit::commit`].
    pub(crate) fn finish(
        self,
        previous: &BTreeMap<String, Asset>,
        legacy: &HashMap<String, Legacy>,
        unowned: Unowned,
    ) -> io::Result<(Resolution, Commit)> {
        let previous: BTreeMap<&str, &Asset> = previous
            .iter()
            .filter(|(path, _)| self.root.join(path).is_file())
            .map(|(path, asset)| (path.as_str(), asset))
            .collect();
        let dir_of = |path: &str| path.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned();
        // A document holds tokens, which differ from run to run.
        let requested: HashMap<String, String> = self
            .staged
            .iter()
            .map(|s| (s.token_stem.clone(), s.stem.clone()))
            .collect();

        // One group for each file: of this run first, then what only earlier runs have.
        let mut groups: Vec<Group> = Vec::new();
        let mut by_content: HashMap<(String, String, String), usize> = HashMap::new();
        let mut group_of_staged = vec![0; self.staged.len()];
        // An object that was written twice has one file, with what was written last.
        let mut by_object: HashMap<(&str, &str, &Owner), usize> = HashMap::new();
        // Where an object that this run writes was before: old path to group.
        let mut superseded: Vec<(String, usize)> = Vec::new();
        let mut current: Current = HashMap::new();
        for (index, staged) in self.staged.iter().enumerate() {
            let digest = if self.documents && is_json(&staged.file) {
                retokened_digest(&staged.file, &requested)?
            } else {
                file_digest(&staged.file)?
            };
            let key = (staged.dir.clone(), staged.stem.clone(), digest.clone());
            let object = staged
                .owners
                .first()
                .map(|owner| (staged.dir.as_str(), staged.ext.as_str(), owner));
            let joined = staged
                .shared
                .then(|| by_content.get(&key).copied())
                .flatten();
            let companions = staged.companions.iter().map(|c| c.0.clone()).collect();
            if !staged.shared
                && let Some(&group) = object.and_then(|object| by_object.get(&object))
            {
                groups[group].staged = Some(index);
                groups[group].digest = digest;
                groups[group].companions = companions;
                group_of_staged[index] = group;
                continue;
            }
            let group = match joined {
                Some(group) => {
                    groups[group].owners.extend(staged.owners.iter().cloned());
                    group
                }
                None => {
                    if staged.shared {
                        by_content.insert(key, groups.len());
                    }
                    groups.push(Group {
                        dir: staged.dir.clone(),
                        stem: staged.stem.clone(),
                        pinned: None,
                        owners: staged.owners.clone(),
                        staged: Some(index),
                        old: None,
                        ext: staged.ext.clone(),
                        digest,
                        companions,
                        sha256: BTreeMap::new(),
                        frozen: None,
                    });
                    if let Some(object) = object {
                        by_object.insert(object, groups.len() - 1);
                    }
                    groups.len() - 1
                }
            };
            group_of_staged[index] = group;
            for owner in &staged.owners {
                current
                    .entry((&staged.dir, owner.path_id, &owner.inner))
                    .or_default()
                    .push((group, owner));
            }
        }
        for (&path, &asset) in &previous {
            let dir = dir_of(path);
            let name = name_of(path, &asset.ext);
            let earlier = |owners: Vec<Owner>, frozen: Option<String>| Group {
                dir: dir.clone(),
                stem: asset.stem.clone(),
                pinned: asset.pinned.then(|| name.clone()),
                owners,
                staged: None,
                old: Some(path.to_owned()),
                ext: asset.ext.clone(),
                digest: asset.digest.clone(),
                companions: asset.companions.clone(),
                sha256: asset.sha256.clone(),
                frozen,
            };
            // Bytes that are not what the record says belong to no object for sure: they are
            // not moved, and only the object that the record names may replace them.
            if !self.intact(path, asset)? {
                let claim = asset.owners.iter().find_map(|owner| {
                    current
                        .get(&(dir.as_str(), owner.path_id, owner.inner.as_str()))?
                        .iter()
                        .find(|&&(group, now)| {
                            groups[group].frozen.is_none()
                                && groups[group].ext == asset.ext
                                && self.same_object(owner, now, false)
                        })
                        .map(|&(group, _)| group)
                });
                if let Some(group) = claim {
                    groups[group].frozen = Some(name.clone());
                    let others = asset.owners.iter().filter(|o| {
                        !current.contains_key(&(dir.as_str(), o.path_id, o.inner.as_str()))
                    });
                    groups[group].owners.extend(others.cloned());
                } else {
                    groups.push(earlier(asset.owners.clone(), Some(name.clone())));
                }
                continue;
            }
            let pinned = asset.pinned.then(|| name.clone());
            let mut kept = Vec::new();
            for owner in &asset.owners {
                let now = current
                    .get(&(dir.as_str(), owner.path_id, owner.inner.as_str()))
                    .and_then(|all| {
                        all.iter().find(|(group, now)| {
                            self.same_object(owner, now, groups[*group].digest == asset.digest)
                        })
                    });
                match now {
                    Some(&(group, _)) => {
                        if groups[group].pinned.is_none() {
                            groups[group].pinned.clone_from(&pinned);
                        }
                        superseded.push((path.to_owned(), group));
                    }
                    None => kept.push(owner.clone()),
                }
            }
            if kept.is_empty() {
                continue;
            }
            let key = (dir.clone(), asset.stem.clone(), asset.digest.clone());
            let shared = asset.ext == "png" && dir.starts_with("ui");
            if let Some(&group) = shared.then(|| by_content.get(&key)).flatten() {
                groups[group].owners.extend(kept);
                if groups[group].pinned.is_none() {
                    groups[group].pinned = pinned;
                }
                superseded.push((path.to_owned(), group));
                continue;
            }
            if shared {
                by_content.insert(key, groups.len());
            }
            groups.push(earlier(kept, None));
        }
        for group in &mut groups {
            let dir = group.dir.clone();
            group.owners.sort_by_cached_key(|owner| rank(&dir, owner));
            group.owners.dedup_by(|a, b| {
                a.variant == b.variant
                    && a.path_id == b.path_id
                    && a.place == b.place
                    && a.inner == b.inner
            });
        }

        // Files that are recorded here may be replaced or moved; other files are in the way.
        let recorded: BTreeSet<String> = previous
            .iter()
            .flat_map(|(&path, asset)| asset.files(path).map(|(_, file)| file))
            .collect();
        let dirs = groups.iter().map(|g| g.dir.as_str()).collect();
        let blocking = InTheWay::scan(&self.root, &dirs, &recorded)?;

        let mut order: Vec<usize> = (0..groups.len()).collect();
        order.sort_by_cached_key(|&i| {
            let g = &groups[i];
            let first = g.owners.first().map(|owner| rank(&g.dir, owner));
            (
                g.dir.clone(),
                g.stem.to_lowercase(),
                first,
                g.stem.clone(),
                g.ext.clone(),
                g.digest.clone(),
            )
        });
        let mut names: Vec<Option<String>> = vec![None; groups.len()];
        // Lowercased paths.
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for &i in &order {
            if let Some(name) = &groups[i].frozen {
                taken.extend(groups[i].paths(name));
                names[i] = Some(name.clone());
            }
        }
        // What a file without a record was replaced by keeps its name.
        for &i in &order {
            if names[i].is_none()
                && let Some(name) = &groups[i].pinned
                && groups[i].is_free(name, &taken)
            {
                taken.extend(groups[i].paths(name));
                names[i] = Some(name.clone());
            }
        }
        // Trees of earlier versions number the files of one name: a group that such a file is
        // known to be takes it, whatever the file with the plain name looks like.
        for &i in &order {
            let group = &groups[i];
            let plain = join(&group.dir, &group.stem, &group.ext);
            let Some(blocker) = blocking.find(&plain) else {
                continue;
            };
            if names[i].is_some()
                || blocker == plain
                    && self
                        .identified(group, &self.root.join(&plain), legacy.get(&plain), unowned)?
                        .is_some()
            {
                continue;
            }
            for n in 1..=16 {
                let name = format!("{}_{n}", group.stem);
                let path = join(&group.dir, &name, &group.ext);
                if blocking.find(&path) != Some(path.as_str()) || !group.is_free(&name, &taken) {
                    continue;
                }
                let file = self.root.join(&path);
                if self
                    .identified(group, &file, legacy.get(&path), unowned)?
                    .is_some()
                {
                    taken.extend(group.paths(&name));
                    groups[i].pinned = Some(name.clone());
                    names[i] = Some(name);
                    break;
                }
            }
        }
        // The plain names next, so that no suffixed name can take one.
        let mut at = 0;
        while at < order.len() {
            let head = &groups[order[at]];
            let stem = head.stem.to_lowercase();
            let end = at
                + order[at..]
                    .iter()
                    .take_while(|&&i| {
                        groups[i].dir == head.dir && groups[i].stem.to_lowercase() == stem
                    })
                    .count();
            // `cfg.txt` and `cfg.json` do not clash, so each may have its plain name.
            let mut by_file: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for &i in &order[at..end] {
                if names[i].is_none() {
                    let group = &groups[i];
                    let file = join(&group.dir, &group.stem, &group.ext).to_lowercase();
                    by_file.entry(file).or_default().push(i);
                }
            }
            at = end;
            for waiting in by_file.into_values() {
                let plain = |i: usize| join(&groups[i].dir, &groups[i].stem, &groups[i].ext);
                let free = |i: usize| groups[i].is_free(&groups[i].stem, &taken);
                let blocker = waiting.iter().find_map(|&i| blocking.find(&plain(i)));
                let winner = match blocker {
                    None => waiting.iter().copied().find(|&i| free(i)),
                    Some(path) => {
                        let file = self.root.join(path);
                        let mut best: Option<(bool, usize)> = None;
                        for &i in &waiting {
                            if plain(i) != path || !free(i) {
                                continue;
                            }
                            let found =
                                self.looks_like(&groups[i], &file, legacy.get(path), unowned)?;
                            if let Some(identical) = found
                                && best.is_none_or(|(old, _)| identical && !old)
                            {
                                best = Some((identical, i));
                            }
                        }
                        best.map(|(_, i)| i)
                    }
                };
                if let Some(i) = winner {
                    if blocking.find(&plain(i)).is_some() {
                        groups[i].pinned = Some(groups[i].stem.clone());
                    }
                    names[i] = Some(groups[i].stem.clone());
                    taken.extend(groups[i].paths(&groups[i].stem));
                }
            }
        }
        for &i in &order {
            if names[i].is_some() {
                continue;
            }
            let group = &groups[i];
            let first = group.owners.first().cloned().unwrap_or_default();
            let identity = format!("{}\0{}\0{}", first.key, first.path_id, first.variant);
            let short = hex(&Sha256::digest(identity.as_bytes()));
            let long = hex(&Sha256::digest(
                format!("{identity}\0{}\0{}", first.place, group.digest).as_bytes(),
            ));
            let name = [&short[..8], &short[..16], &long[..]]
                .iter()
                .map(|suffix| format!("{}_{suffix}", group.stem))
                .find(|name| {
                    group.is_free(name, &taken)
                        && blocking.find(&join(&group.dir, name, &group.ext)).is_none()
                })
                .unwrap_or_else(|| format!("{}_{long}_{i}", group.stem));
            taken.extend(group.paths(&name));
            names[i] = Some(name);
        }
        let names: Vec<String> = names.into_iter().map(Option::unwrap_or_default).collect();
        let changes = Changes {
            groups,
            names,
            group_of_staged,
            superseded,
        };
        self.place(changes, &previous)
    }

    /// Plans the moves that give the files their names.
    fn place(
        self,
        changes: Changes,
        previous: &BTreeMap<&str, &Asset>,
    ) -> io::Result<(Resolution, Commit)> {
        let Changes {
            mut groups,
            names,
            group_of_staged,
            superseded,
        } = changes;
        let mut resolution = Resolution::default();
        let finals: Vec<String> = groups
            .iter()
            .zip(&names)
            .map(|(g, name)| join(&g.dir, name, &g.ext))
            .collect();
        for (staged, &group) in self.staged.iter().zip(&group_of_staged) {
            resolution
                .tokens
                .insert(staged.token_stem.clone(), names[group].clone());
            resolution
                .paths
                .insert(staged.token_path(&staged.ext), finals[group].clone());
            for (ext, _) in &staged.companions {
                let path = join(&staged.dir, &names[group], ext);
                resolution.paths.insert(staged.token_path(ext), path);
            }
        }
        let sibling = |path: &str, ext: &str, companion: &str| {
            format!("{}{companion}", &path[..path.len() - ext.len()])
        };
        let earlier = superseded.iter().map(|(old, group)| (old.as_str(), *group));
        let moving = groups
            .iter()
            .enumerate()
            .filter_map(|(i, g)| g.old.as_deref().map(|old| (old, i)));
        let uses: Vec<(&str, usize)> = moving.chain(earlier).collect();
        // A file that one of its objects still holds has not moved, whoever else left it.
        let stays: BTreeSet<&str> = uses
            .iter()
            .filter(|&&(old, group)| finals[group] == old)
            .map(|&(old, _)| old)
            .collect();
        for &(old, group) in &uses {
            if stays.contains(old) || resolution.moved.contains_key(old) {
                continue;
            }
            resolution
                .moved
                .insert(old.to_owned(), finals[group].clone());
            let asset = previous[old];
            for ext in &asset.companions {
                resolution.moved.insert(
                    sibling(old, &asset.ext, ext),
                    join(&groups[group].dir, &names[group], ext),
                );
            }
        }

        let documents = self.documents;
        let mut commit = Commit::new(self.root.clone(), self.staging);
        // Copy what moves, since another file may take its place.
        for (i, group) in groups.iter().enumerate() {
            let Some(old) = group.old.as_deref().filter(|&old| old != finals[i]) else {
                continue;
            };
            let extensions = std::iter::once(&group.ext).chain(&group.companions);
            for ext in extensions {
                let from = self.root.join(sibling(old, &group.ext, ext));
                if from.is_file() {
                    let held = commit.staging_path(&format!("moved-{i}.{ext}"));
                    std::fs::copy(&from, &held)?;
                    commit.move_in(&held, join(&group.dir, &names[i], ext));
                }
            }
        }
        for (i, group) in groups.iter_mut().enumerate() {
            let Some(index) = group.staged else {
                continue;
            };
            let staged = &self.staged[index];
            let main = (&group.ext, &staged.file);
            let companions = staged.companions.iter().map(|(ext, file)| (ext, file));
            let files: Vec<(String, &PathBuf)> = std::iter::once(main)
                .chain(companions)
                .map(|(ext, file)| (ext.clone(), file))
                .collect();
            for (ext, file) in files {
                if documents && is_json(file) {
                    retoken_file(file, &resolution.tokens)?;
                }
                let to = join(&group.dir, &names[i], &ext);
                group.sha256.insert(ext, file_digest(file)?);
                commit.move_in(file, to.clone());
                resolution.written.insert(to);
            }
        }
        let names = &names;
        let kept: BTreeSet<String> = groups
            .iter()
            .enumerate()
            .flat_map(|(i, g)| {
                let companions = g
                    .companions
                    .iter()
                    .map(move |ext| join(&g.dir, &names[i], ext));
                std::iter::once(join(&g.dir, &names[i], &g.ext)).chain(companions)
            })
            .collect();
        for (&path, asset) in previous {
            for (ext, old) in asset.files(path) {
                if !kept.contains(&old)
                    && let Some(digest) = asset.sha256.get(ext)
                {
                    commit.remove(old, digest.clone());
                }
            }
        }
        for (group, path) in groups.into_iter().zip(finals) {
            resolution.assets.insert(
                path,
                Asset {
                    stem: group.stem,
                    ext: group.ext,
                    digest: group.digest,
                    pinned: group.pinned.is_some(),
                    companions: group.companions,
                    sha256: group.sha256,
                    owners: group.owners,
                },
            );
        }
        Ok((resolution, commit))
    }
}

/// What [`Names::finish`] settled on.
struct Changes {
    groups: Vec<Group>,
    names: Vec<String>,
    group_of_staged: Vec<usize>,
    superseded: Vec<(String, usize)>,
}

/// The files of an unpack: named as in [`Names`], with the record in the directory itself.
pub(crate) struct Unpack {
    names: Names,
    previous: BTreeMap<String, Asset>,
    tokens: Vec<String>,
}

impl Unpack {
    pub(crate) fn open(out_dir: &Path, input: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(out_dir)?;
        recover(out_dir)?;
        let record = out_dir.join(UNPACK_RECORD);
        let previous = if record.is_file() {
            serde_json::from_slice(&std::fs::read(&record)?).map_err(|e| {
                io::Error::other(format!("invalid existing {}: {e}", record.display()))
            })?
        } else {
            BTreeMap::new()
        };
        let mut names = Names::new(out_dir, input)?;
        names.documents = false;
        Ok(Self {
            names,
            previous,
            tokens: Vec::new(),
        })
    }

    /// Takes a file that wants the path `relative`.
    pub(crate) fn add(
        &mut self,
        relative: &str,
        bytes: &[u8],
        source_file: &str,
        path_id: i64,
    ) -> io::Result<()> {
        let relative = Path::new(relative);
        let part = |part: Option<&std::ffi::OsStr>| {
            part.map_or_else(String::new, |p| p.to_string_lossy().into_owned())
        };
        // Only the plain parts: nothing may be written outside of the directory.
        let dir: Vec<String> = relative
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        let dir = dir.join("/");
        let mut stem = part(relative.file_stem());
        let ext = part(relative.extension());
        // The names that the unpack keeps for itself.
        if dir.is_empty() {
            let file = join("", &stem, &ext).to_lowercase();
            let reserved = [UNPACK_RECORD, JOURNAL]
                .iter()
                .any(|name| file.strip_suffix(".partial").unwrap_or(&file) == *name);
            if reserved {
                stem.push_str("_asset");
            }
        }
        let owner = self.names.owner(source_file, path_id, &stem);
        let token = self.names.add(&dir, &stem, &ext, bytes, owner)?;
        self.tokens.push(token);
        Ok(())
    }

    /// Names the files and returns the path of each, in the order they were added.
    pub(crate) fn finish(self) -> io::Result<Vec<PathBuf>> {
        let root = self.names.root.clone();
        let (resolution, mut commit) =
            self.names
                .finish(&self.previous, &HashMap::new(), Unowned::Identical)?;
        let record = serde_json::to_vec(&resolution.assets).map_err(io::Error::other)?;
        commit.put(UNPACK_RECORD, &record)?;
        commit.commit()?;
        Ok(self
            .tokens
            .iter()
            .map(|token| root.join(resolution.path(token)))
            .collect())
    }
}
