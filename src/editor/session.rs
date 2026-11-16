//! Edit sessions on disk: `<root>/<shot file stem>/` holds the pristine
//! frame (`original.png`) plus the applied command journal
//! (`commands.json`), so the edit history outlives the editor window —
//! until the OS clears the folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2_core_foundation::CFURL;
use objc2_core_graphics::CGImage;
use objc2_image_io::CGImageSource;

use super::render;
use super::{Command, EditorDoc, Element};

/// An open shot being edited: the document plus everything needed to
/// persist it. The document is private and mutates only through the
/// methods below — every one of them persists, so the file and the
/// session journal cannot drift from the in-memory state.
pub struct OpenShot {
    doc: EditorDoc,
    /// The shot's PNG file in the save folder.
    shot_path: PathBuf,
    sessions_root: PathBuf,
}

impl OpenShot {
    /// Open a shot file for editing. With a live session — the original
    /// frame plus the replayed journal; without one — the file itself
    /// becomes the original of a fresh session.
    pub fn open(shot_path: PathBuf, sessions_root: &Path) -> Option<OpenShot> {
        let (doc, fresh) = match load(sessions_root, &shot_path) {
            Some((original, commands)) => {
                let mut doc = EditorDoc::new(original);
                for cmd in commands {
                    doc.apply(cmd);
                }
                (doc, false)
            }
            None => {
                let original = decode_file(&shot_path)?;
                (EditorDoc::new(original), true)
            }
        };
        if fresh {
            if let Err(e) = store_original(sessions_root, &shot_path, doc.original()) {
                crate::log!("session: cannot store original: {e}");
            }
        }
        Some(OpenShot {
            doc,
            shot_path,
            sessions_root: sessions_root.to_path_buf(),
        })
    }

    /// The shot's file name (the window title).
    pub fn file_name(&self) -> String {
        self.shot_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The shot's PNG file in the save folder.
    pub fn shot_path(&self) -> &Path {
        &self.shot_path
    }

    // Document readers. Mutations have no reader counterpart — they only
    // go through the apply/undo/redo methods, which persist.

    /// The current base frame (after any crop/resize commands).
    pub fn base(&self) -> &Retained<CGImage> {
        self.doc.base()
    }

    /// The current elements, bottom-most first (paint order).
    pub fn elements(&self) -> &[Element] {
        self.doc.elements()
    }

    pub fn element(&self, id: u64) -> Option<&Element> {
        self.doc.element(id)
    }

    /// The next free element id (the redo tail counts).
    pub fn next_element_id(&self) -> u64 {
        self.doc.next_element_id()
    }

    pub fn can_undo(&self) -> bool {
        self.doc.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.doc.can_redo()
    }

    /// Apply a command and auto-save.
    pub fn apply(&mut self, cmd: Command) -> Result<(), String> {
        self.doc.apply(cmd);
        self.persist()
    }

    /// Apply a stroke-width change (consecutive slider events coalesce in
    /// the journal) and auto-save.
    pub fn apply_width(&mut self, id: u64, width: f64) -> Result<(), String> {
        self.doc.apply_width(id, width);
        self.persist()
    }

    /// Apply a text-size change (consecutive slider events coalesce in the
    /// journal) and auto-save.
    pub fn apply_text_size(&mut self, id: u64, size: f64) -> Result<(), String> {
        self.doc.apply_text_size(id, size);
        self.persist()
    }

    /// Undo the last command and auto-save. False when nothing to undo.
    pub fn undo(&mut self) -> Result<bool, String> {
        if !self.doc.undo() {
            return Ok(false);
        }
        self.persist().map(|()| true)
    }

    /// Redo the next retracted command and auto-save.
    pub fn redo(&mut self) -> Result<bool, String> {
        if !self.doc.redo() {
            return Ok(false);
        }
        self.persist().map(|()| true)
    }

    /// Render the current state and write it to the shot's PNG file plus the
    /// session journal.
    fn persist(&self) -> Result<(), String> {
        let composite = render::render_composite(self.doc.base(), self.doc.elements())
            .ok_or("composite render failed")?;
        crate::output::encode_png_atomic(&composite, &self.shot_path)?;
        store_commands(&self.sessions_root, &self.shot_path, self.doc.applied_log())
            .map_err(|e| format!("session save: {e}"))
    }
}

/// At most this many session directories survive on disk.
pub const MAX_SESSIONS: usize = 50;

/// The default sessions root (cleared by the OS on reboot — the degraded
/// mode is "no history", not a broken editor).
pub fn default_root() -> PathBuf {
    PathBuf::from("/tmp/.minisnap")
}

/// Session directory for a shot file: root + file name without `.png`.
fn session_dir(root: &Path, shot_path: &Path) -> PathBuf {
    let stem = shot_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "shot".into());
    root.join(stem)
}

/// Pixel density carried by the shot's file name: a capture from a
/// display with `n` pixels per point is saved as `...@<n>x.png` and the
/// editor shows it at 1/n — the size it had on screen. A name without a
/// valid trailing `@<n>x` (plus the name-collision suffix `_2`, which
/// lands after the density mark) reads as 1.
pub fn name_density(file_name: &str) -> f64 {
    let Some(stem) = file_name.strip_suffix(".png") else {
        return 1.0;
    };
    let Some(at) = stem.rfind('@') else {
        return 1.0;
    };
    let tail = &stem[at + 1..];
    let tail = match tail.split_once('_') {
        Some((density, collision))
            if !collision.is_empty() && collision.bytes().all(|b| b.is_ascii_digit()) =>
        {
            density
        }
        _ => tail,
    };
    let Some(digits) = tail.strip_suffix('x') else {
        return 1.0;
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 1.0;
    }
    digits.parse::<f64>().unwrap_or(1.0).max(1.0)
}

/// Load the session for `shot_path`: the original frame and the applied
/// commands. A missing or unreadable session reads as "no history".
pub fn load(root: &Path, shot_path: &Path) -> Option<(Retained<CGImage>, Vec<Command>)> {
    let dir = session_dir(root, shot_path);
    let image = decode_file(&dir.join("original.png"))?;
    let text = match fs::read_to_string(dir.join("commands.json")) {
        Ok(text) => text,
        Err(e) => {
            crate::log!("session: no commands for {}: {e}", shot_path.display());
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(commands) => Some((image, commands)),
        Err(e) => {
            crate::log!("session: bad commands.json for {}: {e}", shot_path.display());
            None
        }
    }
}

/// Persist the session for `shot_path`: the pristine frame and the applied
/// command journal (rewritten whole after every edit). Runs retention.
pub fn save(
    root: &Path,
    shot_path: &Path,
    original: &CGImage,
    commands: &[Command],
) -> io::Result<()> {
    store_original(root, shot_path, original)?;
    store_commands(root, shot_path, commands)
}

/// Store the pristine frame of a session (once per session, at open).
/// Runs retention: the session directory exists from this moment on,
/// edits or not — the "at most 50 sessions" limit is enforced at every
/// place a session is created, not only where a journal is written.
pub fn store_original(root: &Path, shot_path: &Path, original: &CGImage) -> io::Result<()> {
    let dir = session_dir(root, shot_path);
    fs::create_dir_all(&dir)?;
    write_atomic(&dir.join("original.tmp"), &dir.join("original.png"), |path| {
        crate::output::encode_png(original, path).map_err(io::Error::other)
    })?;
    enforce_retention(root, MAX_SESSIONS);
    Ok(())
}

/// Rewrite the command journal of a session and run retention.
pub fn store_commands(root: &Path, shot_path: &Path, commands: &[Command]) -> io::Result<()> {
    let dir = session_dir(root, shot_path);
    fs::create_dir_all(&dir)?;
    let json = serde_json::to_string_pretty(commands)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_atomic(&dir.join("commands.tmp"), &dir.join("commands.json"), |path| {
        fs::write(path, json)
    })?;
    enforce_retention(root, MAX_SESSIONS);
    Ok(())
}

/// Write via a temporary file and rename, so a crash mid-write never leaves
/// a half-written file behind.
fn write_atomic(
    tmp: &Path,
    target: &Path,
    write: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    write(tmp)?;
    fs::rename(tmp, target)
}

/// Keep at most `limit` session directories, deleting the oldest by mtime.
/// Best-effort: a directory that cannot be removed is logged and skipped.
pub fn enforce_retention(root: &Path, limit: usize) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(PathBuf, std::time::SystemTime)> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((entry.path(), modified))
        })
        .collect();
    dirs.sort_by_key(|(_, modified)| *modified);
    let excess = dirs.len().saturating_sub(limit);
    for (path, _) in dirs.into_iter().take(excess) {
        if let Err(e) = fs::remove_dir_all(&path) {
            crate::log!("session retention: cannot remove {}: {e}", path.display());
        } else {
            crate::log!("session retention: removed {}", path.display());
        }
    }
}

/// Decode a PNG file to a CGImage.
pub(crate) fn decode_file(path: &Path) -> Option<Retained<CGImage>> {
    let url = CFURL::from_file_path(path)?;
    // SAFETY: url is a live CF object; no read options needed.
    let source = unsafe { CGImageSource::with_url(&url, None) }?;
    // SAFETY: plain decode of the first image of a live source.
    let image = unsafe { source.image_at_index(0, None) }?;
    Some(image.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::tests::solid_frame;
    use crate::editor::{Element, ElementKind, Point};
    use std::time::{Duration, SystemTime};

    fn tmp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "minisnap-session-test-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_commands() -> Vec<Command> {
        vec![
            Command::AddElement(Element {
                id: 1,
                kind: ElementKind::Arrow {
                    a: Point::new(5.0, 5.0),
                    b: Point::new(20.0, 25.0),
                    color: [1.0, 0.0, 1.0, 1.0],
                    width: 3.0,
                },
            }),
            Command::MoveElement(1, Point::new(2.0, -1.0)),
            Command::EditText(1, "правка".into()),
            Command::SetWidth(1, 6.5),
        ]
    }

    #[test]
    fn density_from_file_name() {
        assert_eq!(name_density("MiniSnap_2026-10-31_19-33-21@2x.png"), 2.0);
        assert_eq!(name_density("MiniSnap_2026-10-31_19-33-21.png"), 1.0);
        // The collision suffix lands after the density mark.
        assert_eq!(name_density("MiniSnap_2026-10-31_19-33-21@2x_2.png"), 2.0);
        assert_eq!(name_density("shot@3x.png"), 3.0);
        // A non-numeric tail after the mark is not a density.
        assert_eq!(name_density("shot@2x_backup.png"), 1.0);
        assert_eq!(name_density("shot@x.png"), 1.0);
        assert_eq!(name_density("shot@.png"), 1.0);
        assert_eq!(name_density("shot@0x.png"), 1.0);
        assert_eq!(name_density("shot@2x.jpg"), 1.0);
    }

    #[test]
    fn round_trips_original_and_journal() {
        let root = tmp_root("roundtrip");
        let shot = Path::new("MiniSnap_2026-10-29_12-00-00.png");
        let frame = solid_frame(32, 32);
        let commands = sample_commands();
        save(&root, shot, &frame, &commands).expect("save");

        let (image, loaded) = load(&root, shot).expect("session exists");
        assert_eq!(CGImage::width(Some(&image)), 32);
        assert_eq!(CGImage::height(Some(&image)), 32);
        assert_eq!(loaded, commands);
    }

    #[test]
    fn missing_session_reads_as_no_history() {
        let root = tmp_root("missing");
        let shot = Path::new("MiniSnap_2026-10-29_12-00-01.png");
        assert!(load(&root, shot).is_none());
        // A corrupted journal also degrades to "no history" instead of
        // poisoning the editor.
        let dir = session_dir(&root, shot);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("commands.json"), "not json").unwrap();
        assert!(load(&root, shot).is_none());
    }

    #[test]
    fn edit_persists_and_reopening_restores_history() {
        use crate::editor::{Element, ElementKind};

        let root = tmp_root("openshot");
        let shot = root.join("MiniSnap_2026-10-29_12-00-00.png");
        let frame = solid_frame(32, 32);
        crate::output::encode_png(&frame, &shot).expect("write the shot file");

        // First open: no session, the file itself is the original.
        let mut open = OpenShot::open(shot.clone(), &root).expect("open");
        assert!(!open.can_undo());
        assert_eq!(open.file_name(), "MiniSnap_2026-10-29_12-00-00.png");

        // One edit: the file on disk updates immediately.
        open.apply(Command::AddElement(Element {
            id: 1,
            kind: ElementKind::Arrow {
                a: Point::new(2.0, 2.0),
                b: Point::new(28.0, 28.0),
                color: [1.0, 0.0, 1.0, 1.0],
                width: 4.0,
            },
        }))
        .expect("apply");
        assert!(!open.can_redo());
        drop(open);

        // "Close and reopen": the history comes back from the session.
        let mut reopened = OpenShot::open(shot.clone(), &root).expect("reopen");
        assert!(reopened.can_undo(), "history restored");
        assert_eq!(reopened.doc.applied_log().len(), 1);

        // The file on disk shows the arrow: some pixel differs from the
        // solid gray original.
        let edited = decode_file(&shot).expect("decode edited file");
        let bytes = crate::editor::tests::pixel_bytes(&edited);
        assert!(bytes.chunks_exact(4).any(|px| px[0] > 200 && px[2] > 200));

        // Undo: the file reverts to the pristine frame.
        reopened.undo().expect("undo").then_some(()).expect("undo applied");
        let reverted = decode_file(&shot).expect("decode reverted file");
        let bytes = crate::editor::tests::pixel_bytes(&reverted);
        assert!(bytes.iter().all(|&v| v == 128 || v == 255), "back to solid gray");
    }

    #[test]
    fn set_text_size_survives_a_session_roundtrip() {
        let root = tmp_root("textsize");
        let shot = root.join("MiniSnap_2026-11-02_12-00-00.png");
        let frame = solid_frame(200, 200);
        crate::output::encode_png(&frame, &shot).expect("write the shot file");

        let mut open = OpenShot::open(shot.clone(), &root).expect("open");
        open.apply(Command::AddElement(Element {
            id: 1,
            kind: ElementKind::Text {
                origin: Point::new(180.0, 40.0),
                text: "WW".into(),
                color: [1.0, 0.0, 1.0, 1.0],
                size: 20.0,
            },
        }))
        .expect("add");
        open.apply(Command::SetTextSize(1, 48.0)).expect("set size");
        let before: Vec<Element> = open.elements().to_vec();
        drop(open);

        // The persisted journal carries the command; the replay on reopen
        // lands on the same resized, clamped state.
        let mut reopened = OpenShot::open(shot.clone(), &root).expect("reopen");
        assert!(reopened.can_undo());
        assert_eq!(reopened.doc.applied_log().len(), 2);
        assert_eq!(reopened.elements(), before.as_slice());
    }

    #[test]
    fn retention_keeps_the_newest_directories() {
        let root = tmp_root("retention");
        let extra = 2;
        // Sequential creation with a small pause: strictly increasing dir
        // mtimes (std cannot set a directory's mtime directly).
        for i in 0..(MAX_SESSIONS + extra) {
            fs::create_dir_all(root.join(format!("MiniSnap_2026-10-29_12-{i:02}-00"))).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        enforce_retention(&root, MAX_SESSIONS);
        let left = fs::read_dir(&root).unwrap().count();
        assert_eq!(left, MAX_SESSIONS);
        assert!(!root.join("MiniSnap_2026-10-29_12-00-00").exists(), "oldest gone");
        assert!(!root.join("MiniSnap_2026-10-29_12-01-00").exists(), "second oldest gone");
        assert!(root
            .join(format!("MiniSnap_2026-10-29_12-{:02}-00", MAX_SESSIONS + extra - 1))
            .exists(), "newest kept");
    }

    #[test]
    fn store_original_keeps_the_session_limit() {
        let root = tmp_root("store-original-retention");
        let frame = solid_frame(32, 32);
        let extra = 2;
        // Open MAX+2 sessions without a single edit — only originals are
        // stored. Sequential creation with a small pause: strictly
        // increasing dir mtimes (std cannot set a directory's mtime).
        for i in 0..(MAX_SESSIONS + extra) {
            let shot = PathBuf::from(format!("MiniSnap_2026-10-29_13-{i:02}-00.png"));
            store_original(&root, &shot, &frame).expect("store original");
            std::thread::sleep(Duration::from_millis(2));
        }
        let left = fs::read_dir(&root).unwrap().count();
        assert_eq!(left, MAX_SESSIONS);
        assert!(
            !root.join("MiniSnap_2026-10-29_13-00-00").exists(),
            "oldest gone"
        );
        assert!(root
            .join(format!("MiniSnap_2026-10-29_13-{:02}-00", MAX_SESSIONS + extra - 1))
            .exists(), "newest kept");
    }
}
