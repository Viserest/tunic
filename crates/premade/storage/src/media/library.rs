use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use database::{Database, DbError, Record, Table, Uuid, field_enum};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryKind {
    Movies,
    Shows,
    Music,
    Photos,
    /// Whatever is inside: kinds are decided per file.
    Mixed,
}
field_enum!(LibraryKind { Movies => "movies", Shows => "shows", Music => "music", Photos => "photos", Mixed => "mixed" });

impl LibraryKind {
    pub fn parse(s: &str) -> Option<LibraryKind> {
        Some(match s.to_ascii_lowercase().as_str() {
            "movies" | "movie" => LibraryKind::Movies,
            "shows" | "show" | "tv" => LibraryKind::Shows,
            "music" => LibraryKind::Music,
            "photos" | "photo" => LibraryKind::Photos,
            "mixed" => LibraryKind::Mixed,
            _ => return None,
        })
    }
    pub fn name(&self) -> &'static str {
        match self {
            LibraryKind::Movies => "movies",
            LibraryKind::Shows => "shows",
            LibraryKind::Music => "music",
            LibraryKind::Photos => "photos",
            LibraryKind::Mixed => "mixed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Record)]
pub struct Library {
    pub id: Uuid,
    pub name: String,
    /// Absolute directory.
    pub path: String,
    pub kind: LibraryKind,
    pub created_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Video,
    Audio,
    Photo,
}

impl ItemKind {
    pub fn name(&self) -> &'static str {
        match self {
            ItemKind::Video => "video",
            ItemKind::Audio => "audio",
            ItemKind::Photo => "photo",
        }
    }
}

/// One playable file found inside a library directory.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: Uuid,
    pub library: Uuid,
    /// Path relative to the library directory, `/` separated.
    pub rel_path: String,
    pub title: String,
    pub kind: ItemKind,
    /// Show / artist / top folder.
    pub group: String,
    /// Season / album / second folder (may be empty).
    pub subgroup: String,
    pub size: u64,
    pub mime: &'static str,
    pub modified: u64,
}

#[derive(Debug)]
pub enum MediaError {
    NotFound,
    Invalid(String),
    Storage(String),
}
impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::NotFound => write!(f, "Nothing found"),
            MediaError::Invalid(s) => write!(f, "{s}"),
            MediaError::Storage(s) => write!(f, "storage error: {s}"),
        }
    }
}
impl std::error::Error for MediaError {}
impl From<DbError> for MediaError {
    fn from(e: DbError) -> Self {
        MediaError::Storage(e.to_string())
    }
}

const EXTENSIONS: &[(&str, ItemKind, &str)] = &[
    ("mp4", ItemKind::Video, "video/mp4"),
    ("m4v", ItemKind::Video, "video/mp4"),
    ("webm", ItemKind::Video, "video/webm"),
    ("mkv", ItemKind::Video, "video/x-matroska"),
    ("mov", ItemKind::Video, "video/quicktime"),
    ("avi", ItemKind::Video, "video/x-msvideo"),
    ("mp3", ItemKind::Audio, "audio/mpeg"),
    ("flac", ItemKind::Audio, "audio/flac"),
    ("ogg", ItemKind::Audio, "audio/ogg"),
    ("opus", ItemKind::Audio, "audio/opus"),
    ("wav", ItemKind::Audio, "audio/wav"),
    ("m4a", ItemKind::Audio, "audio/mp4"),
    ("jpg", ItemKind::Photo, "image/jpeg"),
    ("jpeg", ItemKind::Photo, "image/jpeg"),
    ("png", ItemKind::Photo, "image/png"),
    ("webp", ItemKind::Photo, "image/webp"),
    ("gif", ItemKind::Photo, "image/gif"),
];

const MAX_ITEMS: usize = 100_000;
const MAX_DEPTH: usize = 12;

/// `Some(kind, mime)` for file names the library shows.
fn classify(name: &str, lib: LibraryKind) -> Option<(ItemKind, &'static str)> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    let (_, k, m) = EXTENSIONS.iter().find(|(e, _, _)| *e == ext)?;
    let wanted = match lib {
        LibraryKind::Movies | LibraryKind::Shows => *k == ItemKind::Video,
        LibraryKind::Music => *k == ItemKind::Audio,
        LibraryKind::Photos => *k == ItemKind::Photo,
        LibraryKind::Mixed => true,
    };
    wanted.then_some((*k, *m))
}

/// "The.Great_Movie.2019" -> "The Great Movie 2019"
fn pretty(stem: &str) -> String {
    let s: String = stem
        .chars()
        .map(|c| if matches!(c, '.' | '_') { ' ' } else { c })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Walk `lib.path` and list the media inside. Symlinks and hidden entries are skipped.
pub fn scan(lib: &Library) -> Result<Vec<Item>, MediaError> {
    let root = PathBuf::from(&lib.path);
    if !root.is_dir() {
        return Err(MediaError::Invalid(format!(
            "{} is not a directory",
            lib.path
        )));
    }
    let mut out = vec![];
    let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(root, vec![])];
    while let Some((dir, parts)) = stack.pop() {
        if parts.len() > MAX_DEPTH {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let mut p = parts.clone();
            p.push(name.clone());
            if ft.is_dir() {
                stack.push((entry.path(), p));
            } else if ft.is_file() {
                let Some((kind, mime)) = classify(&name, lib.kind) else {
                    continue;
                };
                let meta = entry.metadata().ok();
                let rel = p.join("/");
                let stem = name.rsplit_once('.').map(|x| x.0).unwrap_or(&name);
                let (group, subgroup) = match (lib.kind, p.len()) {
                    (LibraryKind::Movies, _) => ("Movies".to_string(), String::new()),
                    (_, 1) => (lib.name.clone(), String::new()),
                    (_, 2) => (pretty(&p[0]), String::new()),
                    (_, _) => (pretty(&p[0]), pretty(&p[1])),
                };
                out.push(Item {
                    id: Uuid::from_name(&lib.id, rel.as_bytes()),
                    library: lib.id,
                    rel_path: rel,
                    title: pretty(stem),
                    kind,
                    group,
                    subgroup,
                    size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    mime,
                    modified: meta
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                });
                if out.len() >= MAX_ITEMS {
                    return Ok(out);
                }
            }
        }
    }
    out.sort_by(|a, b| {
        (&a.group, &a.subgroup, &a.rel_path).cmp(&(&b.group, &b.subgroup, &b.rel_path))
    });
    Ok(out)
}

#[derive(Clone)]
pub struct Media {
    pub libraries: Table<Library>,
    cache: Arc<Mutex<HashMap<Uuid, (Instant, Arc<Vec<Item>>)>>>,
    pub scan_ttl: Duration,
}

impl Media {
    pub fn new(db: Database) -> Result<Media, MediaError> {
        Ok(Media {
            libraries: Table::new(db)?,
            cache: Default::default(),
            scan_ttl: Duration::from_secs(60),
        })
    }

    /// Add a library, or update the directory and kind of the one with the same name.
    pub fn add_library(
        &self,
        name: &str,
        path: &str,
        kind: LibraryKind,
    ) -> Result<Library, MediaError> {
        let name = name.trim();
        if name.is_empty() || name.len() > 100 {
            return Err(MediaError::Invalid(
                "library name must be 1-100 characters".into(),
            ));
        }
        let canon =
            fs::canonicalize(path).map_err(|e| MediaError::Invalid(format!("{path}: {e}")))?;
        if !canon.is_dir() {
            return Err(MediaError::Invalid(format!("{path} is not a directory")));
        }
        let path = canon.to_string_lossy().into_owned();
        if let Some(existing) = self.libraries.first(|l| l.name == name)? {
            let l = self.libraries.update(&existing.id, |l| {
                l.path = path.clone();
                l.kind = kind;
            })?;
            utils::lock(&self.cache).remove(&existing.id);
            return l.ok_or(MediaError::NotFound);
        }
        let lib = Library {
            id: Uuid::new_v4(),
            name: name.into(),
            path,
            kind,
            created_at: utils::unix_now(),
        };
        self.libraries.insert(&lib)?;
        Ok(lib)
    }

    pub fn remove_library(&self, id: &Uuid) -> Result<bool, MediaError> {
        utils::lock(&self.cache).remove(id);
        Ok(self.libraries.remove(id)?)
    }

    pub fn libraries(&self) -> Result<Vec<Library>, MediaError> {
        let mut v = self.libraries.all()?;
        v.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(v)
    }

    pub fn library(&self, id: &Uuid) -> Result<Library, MediaError> {
        self.libraries.get(id)?.ok_or(MediaError::NotFound)
    }

    /// Items of a library; rescans when the cached scan is older than `scan_ttl` or `fresh` is set.
    pub fn items(&self, id: &Uuid, fresh: bool) -> Result<Arc<Vec<Item>>, MediaError> {
        if !fresh {
            if let Some((at, items)) = utils::lock(&self.cache).get(id) {
                if at.elapsed() < self.scan_ttl {
                    return Ok(items.clone());
                }
            }
        }
        let items = Arc::new(scan(&self.library(id)?)?);
        utils::lock(&self.cache).insert(*id, (Instant::now(), items.clone()));
        Ok(items)
    }

    /// Find an item by id across all libraries.
    pub fn item(&self, id: &Uuid) -> Result<(Library, Item), MediaError> {
        for lib in self.libraries()? {
            if let Ok(items) = self.items(&lib.id, false) {
                if let Some(i) = items.iter().find(|i| i.id == *id) {
                    return Ok((lib, i.clone()));
                }
            }
        }
        Err(MediaError::NotFound)
    }

    /// Absolute path of an item, verified to still lie inside its library directory.
    pub fn file_path(&self, lib: &Library, item: &Item) -> Result<PathBuf, MediaError> {
        let root = fs::canonicalize(&lib.path).map_err(|_| MediaError::NotFound)?;
        let full = fs::canonicalize(Path::new(&lib.path).join(&item.rel_path))
            .map_err(|_| MediaError::NotFound)?;
        if full.starts_with(&root) && full.is_file() {
            Ok(full)
        } else {
            Err(MediaError::NotFound)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn tree() -> PathBuf {
        let root = std::env::temp_dir().join(format!("tunic-media-{}", Uuid::new_v4()));
        for f in [
            "Movies/The.Great_Movie.2019.mp4",
            "Movies/.hidden.mp4",
            "Movies/notes.txt",
            "Shows/Space Show/Season 1/e01.mkv",
            "Shows/Space Show/Season 1/e02.mkv",
            "Shows/Space Show/Season 2/e01.mkv",
            "Music/Band/Album One/01 intro.flac",
            "Music/Band/Album One/02 song.mp3",
        ] {
            let p = root.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"0123456789abcdef").unwrap();
        }
        root
    }

    fn lib(root: &Path, name: &str, kind: LibraryKind) -> Library {
        Library {
            id: Uuid::new_v4(),
            name: name.into(),
            path: root.join(name).to_string_lossy().into_owned(),
            kind,
            created_at: 0,
        }
    }

    #[test]
    fn scan_groups_by_directory_layout() {
        let root = tree();
        let movies = scan(&lib(&root, "Movies", LibraryKind::Movies)).unwrap();
        assert_eq!(movies.len(), 1, "hidden and non-media files are ignored");
        assert_eq!(
            (
                movies[0].title.as_str(),
                movies[0].group.as_str(),
                movies[0].mime
            ),
            ("The Great Movie 2019", "Movies", "video/mp4")
        );

        let shows = scan(&lib(&root, "Shows", LibraryKind::Shows)).unwrap();
        assert_eq!(shows.len(), 3);
        assert!(shows.iter().all(|i| i.group == "Space Show"));
        assert_eq!(shows.iter().filter(|i| i.subgroup == "Season 1").count(), 2);

        let music = scan(&lib(&root, "Music", LibraryKind::Music)).unwrap();
        assert_eq!(
            (
                music[0].group.as_str(),
                music[0].subgroup.as_str(),
                music[0].kind
            ),
            ("Band", "Album One", ItemKind::Audio)
        );
        // kind filters: a music library does not list video
        assert!(
            scan(&lib(&root, "Shows", LibraryKind::Music))
                .unwrap()
                .is_empty()
        );
        // ids are stable across scans
        let l = lib(&root, "Music", LibraryKind::Music);
        assert_eq!(scan(&l).unwrap()[0].id, scan(&l).unwrap()[0].id);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn symlinks_are_not_followed_and_paths_stay_inside() {
        let root = tree();
        let outside = std::env::temp_dir().join(format!("tunic-outside-{}", Uuid::new_v4()));
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.mp4"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("Movies/escape")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.mp4"), root.join("Movies/link.mp4"))
            .unwrap();
        let m = Media::new(Database::memory().scope("media").unwrap()).unwrap();
        let l = m
            .add_library(
                "Movies",
                root.join("Movies").to_str().unwrap(),
                LibraryKind::Movies,
            )
            .unwrap();
        let items = m.items(&l.id, true).unwrap();
        assert_eq!(items.len(), 1, "{items:?}");
        // an item whose file was swapped for a link after scanning is refused
        let item = items[0].clone();
        fs::remove_file(root.join("Movies/The.Great_Movie.2019.mp4")).unwrap();
        std::os::unix::fs::symlink(
            outside.join("secret.mp4"),
            root.join("Movies/The.Great_Movie.2019.mp4"),
        )
        .unwrap();
        assert!(matches!(m.file_path(&l, &item), Err(MediaError::NotFound)));
        fs::remove_dir_all(root).ok();
        fs::remove_dir_all(outside).ok();
    }

    #[test]
    fn library_management() {
        let root = tree();
        let m = Media::new(Database::memory().scope("media").unwrap()).unwrap();
        let a = m
            .add_library(
                "Films",
                root.join("Movies").to_str().unwrap(),
                LibraryKind::Movies,
            )
            .unwrap();
        let b = m
            .add_library(
                "Films",
                root.join("Shows").to_str().unwrap(),
                LibraryKind::Shows,
            )
            .unwrap();
        assert_eq!(a.id, b.id, "same name updates in place");
        assert_eq!(m.libraries().unwrap().len(), 1);
        assert_eq!(m.items(&a.id, false).unwrap().len(), 3);
        assert!(
            m.add_library("x", "/definitely/not/here", LibraryKind::Mixed)
                .is_err()
        );
        assert!(
            m.add_library("", root.to_str().unwrap(), LibraryKind::Mixed)
                .is_err()
        );
        let (l, i) = m.item(&m.items(&a.id, false).unwrap()[0].id).unwrap();
        assert!(m.file_path(&l, &i).unwrap().is_file());
        assert!(m.remove_library(&a.id).unwrap());
        assert!(m.item(&i.id).is_err());
        fs::remove_dir_all(root).ok();
    }
}
