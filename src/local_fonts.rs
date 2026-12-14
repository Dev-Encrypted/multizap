//! Faces of one's own for the interface (Settings, Appearance, Font): the
//! families installed on this computer, a font file copied into MultiZap's
//! folder, and the chosen face, each read off the interface thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use fastframe_fonts::{LocalFont, MAX_FONT_BYTES};
use skrifa::MetadataProvider as _;

use crate::backend::Waker;
use crate::settings::LocalFace;

/// The extensions of font files and collections.
const EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// How deep the installed fonts' folders are searched: Linux files them by
/// format, foundry and family.
const DEPTH: usize = 6;

/// The most faces read from one collection.
const FACES_AT_MOST: u32 = 64;

/// One face of a file, as far as choosing a family's regular face goes.
struct Face {
    index: u32,
    family: String,
    /// Italic or oblique faces, then condensed or expanded ones, then those
    /// furthest from the regular weight come last.
    rank: (bool, bool, u32),
}

/// The faces in a font file or collection that name their family.
fn faces(bytes: &[u8]) -> Vec<Face> {
    let mut faces = Vec::new();
    for index in 0..FACES_AT_MOST {
        let Ok(font) = skrifa::FontRef::from_index(bytes, index) else {
            break;
        };
        let Some(family) = family_name(&font) else {
            continue;
        };
        let attributes = font.attributes();
        faces.push(Face {
            index,
            family,
            rank: (
                attributes.style != skrifa::attribute::Style::Normal,
                attributes.stretch != skrifa::attribute::Stretch::NORMAL,
                (attributes.weight.value() - 400.0).abs().round() as u32,
            ),
        });
    }
    faces
}

/// The family a face belongs to: its typographic family, which groups every
/// weight, else its legacy family name. Names starting with a dot are the
/// system's private faces on macOS, never offered.
fn family_name(font: &skrifa::FontRef<'_>) -> Option<String> {
    [
        skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME,
        skrifa::string::StringId::FAMILY_NAME,
    ]
    .into_iter()
    .find_map(|id| {
        let name = font.localized_strings(id).english_or_first()?.to_string();
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    })
    .filter(|name| !name.starts_with('.'))
}

/// A font file's bytes, if it is a file no larger than a face may be.
fn read_font(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("not a file".to_owned());
    }
    if metadata.len() > MAX_FONT_BYTES as u64 {
        return Err(fastframe_fonts::FontError::TooLarge.to_string());
    }
    std::fs::read(path).map_err(|error| error.to_string())
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// The font files under `dir`, `depth` folders down at most. Links to
/// folders are not followed, so a loop of them cannot hold the search.
fn font_files(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if depth > 0 {
                    font_files(&path, depth - 1, files);
                }
            }
            Ok(_) if is_font_file(&path) => files.push(path),
            _ => {}
        }
    }
}

/// The families installed in `dirs`, one regular face each (upright, normal
/// width, nearest the regular weight), sorted by name. Only the faces the
/// interface can draw with are listed. Reads every font file, so never call
/// it on the interface thread.
pub fn scan(dirs: &[PathBuf]) -> Vec<LocalFace> {
    let mut files = Vec::new();
    for dir in dirs {
        font_files(dir, DEPTH, &mut files);
    }
    files.sort();
    files.dedup();
    let mut best: HashMap<String, ((bool, bool, u32), LocalFace)> = HashMap::new();
    for path in files {
        let Ok(bytes) = read_font(&path) else {
            continue;
        };
        for face in faces(&bytes) {
            let key = face.family.to_lowercase();
            if best.get(&key).is_some_and(|(rank, _)| *rank <= face.rank) {
                continue;
            }
            best.insert(
                key,
                (
                    face.rank,
                    LocalFace {
                        family: face.family,
                        path: path.clone(),
                        index: face.index,
                    },
                ),
            );
        }
    }
    let mut families: Vec<LocalFace> = best
        .into_values()
        .map(|(_, face)| face)
        .filter(|face| LocalFont::load(&face.path, face.index).is_ok())
        .collect();
    families.sort_by_cached_key(|face| (face.family.to_lowercase(), face.family.clone()));
    families
}

/// Copies the font file at `source` into `folder`, MultiZap's own, so the
/// original may move or go, and names its regular face. The copy is named
/// by its contents, so another file never takes the name of the face in use;
/// earlier copies are removed once the new one is in place.
pub fn import(source: &Path, folder: &Path) -> Result<LocalFace, String> {
    let bytes = read_font(source)?;
    let face = faces(&bytes)
        .into_iter()
        .min_by_key(|face| face.rank)
        .ok_or_else(|| fastframe_fonts::FontError::InvalidFace.to_string())?;
    LocalFont::from_bytes(bytes.clone(), face.index).map_err(|error| error.to_string())?;
    let collection = bytes.starts_with(b"ttcf");
    let extension = if collection {
        "ttc"
    } else if bytes.starts_with(b"OTTO") {
        "otf"
    } else {
        "ttf"
    };
    let name = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        format!("{:016x}.{extension}", hasher.finish())
    };
    crate::paths::create_private(folder).map_err(|error| error.to_string())?;
    let target = folder.join(name);
    fastframe_file::write(&target, bytes).map_err(|error| error.to_string())?;
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path != target
                && is_font_file(&path)
                && let Err(error) = std::fs::remove_file(&path)
            {
                log::debug!("could not delete an earlier font copy: {error}");
            }
        }
    }
    Ok(LocalFace {
        family: face.family,
        path: target,
        index: face.index,
    })
}

/// The installed families, read on a thread whenever the list is asked for.
/// The last list read stays while a new read is under way.
#[derive(Default)]
pub struct Installed {
    families: Option<Vec<LocalFace>>,
    pending: Option<mpsc::Receiver<Vec<LocalFace>>>,
}

impl Installed {
    /// Reads the installed families again, unless a read is under way.
    pub fn read(&mut self, waker: &Waker) {
        if self.pending.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let waker = waker.clone();
        let spawned = std::thread::Builder::new()
            .name("installed-fonts".into())
            .spawn(move || {
                let families = scan(&fastframe_fonts::system::font_directories());
                let _ = sender.send(families);
                waker.wake();
            });
        match spawned {
            Ok(_) => self.pending = Some(receiver),
            Err(error) => log::debug!("could not start reading the installed fonts: {error}"),
        }
    }

    /// Takes a finished read.
    pub fn poll(&mut self) {
        let Some(pending) = &self.pending else {
            return;
        };
        match pending.try_recv() {
            Ok(families) => {
                self.families = Some(families);
                self.pending = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
        }
    }

    /// The families last read, or `None` before the first read is done.
    pub fn families(&self) -> Option<&[LocalFace]> {
        self.families.as_deref()
    }

    /// `families` as read, for demos and layout tests.
    #[cfg(any(test, feature = "demo"))]
    pub fn preview(families: Vec<LocalFace>) -> Self {
        Self {
            families: Some(families),
            pending: None,
        }
    }
}

/// What reading the chosen face came to.
pub enum Loaded {
    /// The face, ready to draw with.
    Ready(LocalFace, LocalFont),
    /// The face could not be read, and why.
    Failed(LocalFace, String),
}

/// The face the settings choose, read on a thread whenever the choice names
/// another one.
#[derive(Default)]
pub struct Loader {
    wanted: Option<LocalFace>,
    pending: Option<mpsc::Receiver<Result<LocalFont, String>>>,
}

impl Loader {
    /// Follows the setting: starts reading a newly named face, forgets one no
    /// longer named, and hands over a finished read once.
    pub fn sync(&mut self, wanted: Option<&LocalFace>, waker: &Waker) -> Option<Loaded> {
        if self.wanted.as_ref() != wanted {
            self.wanted = wanted.cloned();
            self.pending = None;
            if let Some(face) = self.wanted.clone() {
                let (sender, receiver) = mpsc::channel();
                let waker = waker.clone();
                let spawned = std::thread::Builder::new()
                    .name("interface-font".into())
                    .spawn(move || {
                        let font = LocalFont::load(&face.path, face.index)
                            .map_err(|error| error.to_string());
                        let _ = sender.send(font);
                        waker.wake();
                    });
                match spawned {
                    Ok(_) => self.pending = Some(receiver),
                    Err(error) => log::debug!("could not start reading the chosen font: {error}"),
                }
            }
        }
        let pending = self.pending.as_ref()?;
        let font = match pending.try_recv() {
            Ok(font) => font,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                return None;
            }
        };
        self.pending = None;
        let face = self.wanted.clone()?;
        Some(match font {
            Ok(font) => Loaded::Ready(face, font),
            Err(error) => Loaded::Failed(face, error),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder holding Inter, which the interface can draw with, the emoji
    /// font, which has no letters, and two files that are no fonts.
    fn fonts_folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Inter.ttf"), fastframe_fonts::INTER).unwrap();
        let nested = dir.path().join("noto");
        std::fs::create_dir(&nested).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/NotoColorEmoji.ttf"),
            nested.join("NotoColorEmoji.ttf"),
        )
        .unwrap();
        std::fs::write(dir.path().join("broken.otf"), b"not a font at all").unwrap();
        std::fs::write(dir.path().join("readme.txt"), b"Inter").unwrap();
        dir
    }

    /// The list names each family once, by its name, and leaves out what the
    /// interface cannot draw with: a damaged file and a face without letters.
    #[test]
    fn installed_families_list_only_faces_that_load() {
        let dir = fonts_folder();
        let families = scan(&[dir.path().to_path_buf()]);
        assert_eq!(
            families,
            [LocalFace {
                family: "Inter Variable".into(),
                path: dir.path().join("Inter.ttf"),
                index: 0,
            }]
        );
        // A second copy of a family adds nothing.
        std::fs::write(dir.path().join("Inter copy.ttf"), fastframe_fonts::INTER).unwrap();
        assert_eq!(scan(&[dir.path().to_path_buf()]).len(), 1);
        assert!(scan(&[dir.path().join("missing")]).is_empty());
    }

    /// A chosen font file is copied into MultiZap's folder under a name of
    /// its contents, replacing the copy before it; a file that is no font is
    /// refused and copies nothing.
    #[test]
    fn a_font_file_is_copied_and_named() {
        let dir = fonts_folder();
        let folder = dir.path().join("state").join("fonts");
        let face = import(&dir.path().join("Inter.ttf"), &folder).unwrap();
        assert_eq!(face.family, "Inter Variable");
        assert_eq!(face.index, 0);
        assert_eq!(face.path.parent(), Some(folder.as_path()));
        assert_eq!(std::fs::read(&face.path).unwrap(), fastframe_fonts::INTER);
        assert!(LocalFont::load(&face.path, face.index).is_ok());

        assert!(import(&dir.path().join("broken.otf"), &folder).is_err());
        assert!(import(&dir.path().join("noto").join("NotoColorEmoji.ttf"), &folder).is_err());
        assert!(import(&dir.path().join("gone.ttf"), &folder).is_err());
        let copies: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().collect();
        assert_eq!(copies.len(), 1, "a refused file leaves the copy in use");

        let mut other = fastframe_fonts::INTER.to_vec();
        other.extend_from_slice(&[0; 4]);
        std::fs::write(dir.path().join("Other.ttf"), other).unwrap();
        let second = import(&dir.path().join("Other.ttf"), &folder).unwrap();
        assert_ne!(second.path, face.path);
        assert!(!face.path.exists(), "the earlier copy goes");
        assert!(second.path.exists());
    }

    /// The chosen face is read on a thread and handed over once; a file that
    /// is gone comes back as a failure.
    #[test]
    fn the_chosen_face_is_read_once() {
        let dir = fonts_folder();
        let waker = Waker::default();
        let mut loader = Loader::default();
        let inter = LocalFace {
            family: "Inter Variable".into(),
            path: dir.path().join("Inter.ttf"),
            index: 0,
        };
        let wait = |loader: &mut Loader, face: Option<&LocalFace>| {
            for _ in 0..500 {
                if let Some(loaded) = loader.sync(face, &waker) {
                    return Some(loaded);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            None
        };
        match wait(&mut loader, Some(&inter)) {
            Some(Loaded::Ready(face, _)) => assert_eq!(face, inter),
            _ => panic!("Inter loads"),
        }
        assert!(loader.sync(Some(&inter), &waker).is_none(), "only once");
        let gone = LocalFace {
            family: "Gone".into(),
            path: dir.path().join("gone.ttf"),
            index: 0,
        };
        match wait(&mut loader, Some(&gone)) {
            Some(Loaded::Failed(face, _)) => assert_eq!(face, gone),
            _ => panic!("a missing file fails"),
        }
        assert!(loader.sync(None, &waker).is_none());
    }
}
