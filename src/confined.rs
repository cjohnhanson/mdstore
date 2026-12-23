//! A store directory this process may read and write, and nothing
//! above it.
//!
//! # Why a handle rather than a predicate
//!
//! A store joins caller text onto a directory to build a file path.
//! The text is not trusted: a note id, an issue id, a skill name, and
//! a project name all arrive from a person, from a published store, or
//! from the network. Guarding that with a predicate puts the burden on
//! every caller to remember the predicate, and four rounds of review
//! found a different caller that did not.
//!
//! [`StoreDir`] holds an open directory. Every read, write, and scan
//! goes through the handle, so a path that leaves the store is
//! refused. A caller cannot forget the check, because there is no
//! check to forget.
//!
//! # Kernel and userspace confinement
//!
//! cap-std uses kernel confinement when possible: `openat2` with
//! `RESOLVE_BENEATH` on Linux and `O_RESOLVE_BENEATH` on FreeBSD.
//! Whenever cap-std cannot use kernel confinement, it uses a userspace
//! resolver. Any platform can use this resolver.
//!
//! The userspace resolver opens one component at a time, follows each
//! symlink itself, and refuses components that leave the confined store.
//! The walk is not atomic. Directory renames between steps create a race
//! that kernel confinement avoids. cap-primitives' `racy_asserts` build flag
//! controls its race checks.
//!
//! In cap-std/cap-primitives 4.0.2, the userspace resolver could follow
//! links outside the confined store when a path or symlink target ended
//! in `/` (RUSTSEC-2026-0482). This crate requires cap-std 4.0.3, which
//! fixes the defect.
//!
//! This module handles untrusted path text on every platform.
//! It does not protect against a hostile process racing the walk from
//! inside the confined store directory. This gap can occur on any
//! platform.
//!
//! # What this does not cover
//!
//! A store whose content lives in a git tree reads through the object
//! database, so no path is built from third-party text and nothing
//! here applies. The bare clone that backs such a store lives at a
//! location mdstore chooses, not one a dependency names.
//!
//! A hard link is not refused. It has no target to inspect and its
//! metadata says regular file, so a store shipping one reads the
//! linked content. git does not carry hard links; tar does, and so
//! does a hand-copied tree.
//!
//! A directory symlink whose target stays inside the store is
//! followed by read, scan and is_document, because cap-std permits
//! resolution that never leaves the root. [`StoreDir::subdirectories`]
//! skips it by dirent type, so such a directory is reachable but not
//! listed. A consumer that must not follow one checks the type first,
//! the way almanac refuses a linked references directory and tisket
//! gates a project name on the listing.

use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

use crate::error::{Error, Result};
use crate::store::{Scan, ScanEntry};

/// The options for an exclusive create of a staged file. With `kept`,
/// the create takes that mode, so no other account can open the staged
/// file while it holds a wider default mode. An open file stays
/// readable after a later chmod.
fn staged_options(kept: Option<&cap_std::fs::Permissions>) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(perms) = kept {
        use cap_std::fs::{OpenOptionsExt as _, PermissionsExt as _};
        options.mode(perms.mode());
    }
    #[cfg(not(unix))]
    let _ = kept;
    options
}

/// One store's directory, and the authority to read and write inside
/// it.
///
/// A clone shares the open directory rather than opening the root
/// again. Re-opening per operation would resolve the root through
/// ambient authority every time, so a root swapped between two calls
/// would be followed. Sharing one handle is also what makes a scan of
/// 500 documents one root open rather than 501.
#[derive(Debug, Clone)]
pub struct StoreDir {
    /// Where the store is, for a message or an identity. Never used to
    /// build a path for an operation.
    root: PathBuf,
    dir: std::sync::Arc<Dir>,
}

/// A held store write lock. Dropping it releases the lock.
///
/// The guard stays on the thread that took it: the record of which
/// stores a thread holds is per thread, so a guard dropped elsewhere
/// would clear the wrong record.
#[derive(Debug)]
#[must_use = "the lock is released when the guard drops"]
pub struct StoreLock {
    /// The locked open of the store directory. Closing it on drop
    /// releases the lock.
    _file: std::fs::File,
    key: LockKey,
    _not_send: std::marker::PhantomData<*const ()>,
}

/// Which directory a lock covers: device and inode, so two paths to
/// one directory name one lock.
type LockKey = (u64, u64);

thread_local! {
    /// The stores this thread holds the write lock on.
    static HELD: std::cell::RefCell<std::collections::HashSet<LockKey>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        // try_with: a guard dropped while the thread's locals are torn
        // down has no record left to clear.
        let _ = HELD.try_with(|held| held.borrow_mut().remove(&self.key));
    }
}

#[cfg(unix)]
fn lock_key(file: &std::fs::File) -> Result<LockKey> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

/// Without an inode, the root path names the directory.
#[cfg(not(unix))]
fn lock_key_from_root(root: &Path) -> LockKey {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    (0, hasher.finish())
}

/// Two handles are the same store when they name the same root.
impl PartialEq for StoreDir {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl Eq for StoreDir {}

impl StoreDir {
    /// Open a store root.
    ///
    /// The root itself is resolved with the authority this process
    /// already holds, because a person may keep a store behind a link
    /// and name it on the command line. Everything under the root is
    /// then confined to it.
    pub fn open(root: &Path) -> Result<Self> {
        let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(|e| {
            Error::InvalidStore(format!("cannot open store at {}: {e}", root.display()))
        })?;
        Ok(StoreDir {
            root: root.to_path_buf(),
            dir: std::sync::Arc::new(dir),
        })
    }

    /// Refuse a name that carries a parent component, wherever it
    /// would land.
    ///
    /// One rule, applied by every operation: a store-relative name
    /// never contains '..'. A consumer builds names by joining stems
    /// forward, so a name with a parent component is never one of
    /// ours, and refusing it lexically here removes the per-method
    /// disagreements it caused. read followed docs/../docs, scan
    /// refused docs/../absent and accepted docs/../docs, and
    /// dir_is_empty answered through the climb. The handle still
    /// refuses an actual escape either way; this makes the answer the
    /// same before cap-std is asked.
    fn no_climb(&self, rel: &str) -> Result<()> {
        if Path::new(rel)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            // The same shape cap-std gives an escape: PermissionDenied
            // with no errno. A consumer keying on
            // refused_by_confinement then treats a lexical refusal and
            // an operating-system refusal as one thing, which they are.
            return Err(Error::StorePath {
                rel: rel.to_string(),
                root: self.root.display().to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "a '..' component does not name a store-relative path",
                ),
            });
        }
        Ok(())
    }

    /// The name of the store root itself.
    ///
    /// An empty relative path names the root to every caller, but the
    /// resolver refuses it. Reading it as "." made a scan of
    /// the root return no documents, and the NotFound arm hid that as
    /// an empty store.
    fn at(rel: &str) -> &str {
        if rel.is_empty() { "." } else { rel }
    }

    /// Where this store is on this machine.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Hold this store's write lock until the returned guard drops.
    ///
    /// A consumer that reads a document, changes it, and writes it back
    /// takes this lock first, so two processes doing that at once
    /// cannot lose each other's change. Readers need no lock: every
    /// write is an atomic rename.
    ///
    /// The lock is an exclusive `flock` on a fresh open of the store
    /// directory itself, so no lock file appears in the store. A fresh
    /// open is a new open file description, which makes two threads of
    /// one process exclude each other as two processes do. The kernel
    /// releases the lock when the process exits, so a crash leaves no
    /// stale lock. The call blocks until the lock is free.
    ///
    /// Taking the lock again on the same thread while the guard lives
    /// returns [`Error::LockHeld`] instead of waiting on itself.
    pub fn lock(&self) -> Result<StoreLock> {
        // `open_dir` uses `O_PATH` on Linux, and flock refuses an
        // `O_PATH` descriptor with EBADF. A read-only open has no
        // `O_PATH`.
        #[cfg(unix)]
        let file = self
            .dir
            .open_with(Self::at(""), OpenOptions::new().read(true))?
            .into_std();
        #[cfg(not(unix))]
        let file = self.dir.open_dir(Self::at(""))?.into_std_file();
        #[cfg(unix)]
        let key = lock_key(&file)?;
        #[cfg(not(unix))]
        let key = lock_key_from_root(&self.root);
        if HELD.with(|held| held.borrow().contains(&key)) {
            return Err(Error::LockHeld {
                root: self.root.display().to_string(),
            });
        }
        file.lock()?;
        HELD.with(|held| held.borrow_mut().insert(key));
        Ok(StoreLock {
            _file: file,
            key,
            _not_send: std::marker::PhantomData,
        })
    }

    /// Read one document.
    ///
    /// A path that leaves the store fails. A file that is not a
    /// regular file is refused by type rather than opened, so a link,
    /// a directory, and a device are all errors.
    pub fn read(&self, rel: &str) -> Result<String> {
        self.no_climb(rel)?;
        let meta = self
            .dir
            .symlink_metadata(rel)
            .map_err(|e| self.io_error(rel, &e))?;
        if meta.is_symlink() {
            return Err(Error::InvalidStore(format!(
                "{rel} is a symlink and is not read"
            )));
        }
        if !meta.is_file() {
            return Err(Error::InvalidStore(format!("{rel} is not a regular file")));
        }
        self.dir
            .read_to_string(rel)
            .map_err(|e| self.io_error(rel, &e))
    }

    /// True when a regular file sits at this path.
    #[must_use]
    pub fn is_document(&self, rel: &str) -> bool {
        if self.no_climb(rel).is_err() {
            return false;
        }
        self.dir
            .symlink_metadata(rel)
            .is_ok_and(|m| m.is_file() && !m.is_symlink())
    }

    /// Write one document, replacing what was there.
    ///
    /// The write stages into a uniquely named temporary file created
    /// with `O_EXCL`, then renames it over the destination. The
    /// exclusive create refuses a temporary path something else
    /// planted, and the rename means a reader sees the old document or
    /// the new one and never a half-written one.
    pub fn write(&self, rel: &str, contents: &str) -> Result<()> {
        self.no_climb(rel)?;
        let parent = Path::new(rel).parent().unwrap_or(Path::new(""));
        let name = Path::new(rel)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::InvalidStore(format!("{rel} has no file name")))?;

        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.write_staged(rel, contents, parent, name, unique)
    }

    /// The staging name one write uses.
    ///
    /// The counter is a parameter so a test can plant a file at the
    /// exact name a write will take. A test that plants a guess
    /// against a process-global counter asserts nothing: every earlier
    /// write in the process has already moved it past the guess.
    fn stage_name(parent: &Path, name: &str, unique: u64) -> String {
        parent
            .join(format!(".{name}.{}.{unique}.tmp", std::process::id()))
            .to_string_lossy()
            .into_owned()
    }

    fn write_staged(
        &self,
        rel: &str,
        contents: &str,
        parent: &Path,
        name: &str,
        unique: u64,
    ) -> Result<()> {
        use std::io::Write as _;

        let temp = Self::stage_name(parent, name, unique);

        // The rename puts the staged file in place of the old one, so
        // the staged file takes the old one's permissions. A document
        // kept private at 0600 stays 0600. Only a regular file passes
        // its mode on: a symlink's own mode is 0777 on Linux. The
        // setuid, setgid and sticky bits stay off, as `cp` drops them
        // for a file the writer now owns.
        let existing = self.dir.symlink_metadata(rel).ok().filter(|m| m.is_file());
        let kept = existing.map(|meta| {
            let mut perms = meta.permissions();
            #[cfg(unix)]
            {
                use cap_std::fs::PermissionsExt as _;
                perms.set_mode(perms.mode() & 0o777);
            }
            perms
        });

        // The exclusive create is the point where this call takes
        // ownership of the staging name. Before it succeeds the file
        // belongs to whoever else is mid-write there, and the error
        // path must not remove it. Removing it destroyed that writer's
        // staged content.
        let mut file = match self.dir.open_with(&temp, &staged_options(kept.as_ref())) {
            Ok(file) => file,
            Err(e) => return Err(self.io_error(&temp, &e)),
        };

        let staged = (|| -> std::io::Result<()> {
            // The umask can narrow the create mode, so set the exact
            // bits again.
            if let Some(perms) = kept {
                file.set_permissions(perms)?;
            }
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        })();
        if let Err(e) = staged {
            let _ = self.dir.remove_file(&temp);
            return Err(self.io_error(&temp, &e));
        }

        if let Err(e) = self.dir.rename(&temp, &self.dir, rel) {
            let _ = self.dir.remove_file(&temp);
            return Err(self.io_error(rel, &e));
        }
        Ok(())
    }

    /// True when the name exists inside the store but is not a
    /// regular file.
    ///
    /// A scan skips a link by type, so this is what tells a caller
    /// that something was there and was refused. A name that leaves
    /// the store is not present, so this answers false rather than
    /// reaching out to follow it.
    #[must_use]
    pub fn present_but_irregular(&self, rel: &str) -> bool {
        if self.no_climb(rel).is_err() {
            return false;
        }
        self.dir
            .symlink_metadata(rel)
            .is_ok_and(|m| !m.file_type().is_file())
    }

    /// Remove one document.
    pub fn remove(&self, rel: &str) -> Result<()> {
        self.no_climb(rel)?;
        self.dir
            .remove_file(rel)
            .map_err(|e| self.io_error(rel, &e))
    }

    /// Move one entry to another name inside the store.
    ///
    /// Both names go through the handle, so neither end can leave the
    /// store. The move is one operation, so a reader sees the entry at
    /// the old name or the new one and never at neither. A consumer
    /// that moved a document by reading, writing and removing left a
    /// copy at both names when the remove failed.
    ///
    /// # This destroys an existing destination
    ///
    /// An entry already at `to` is replaced, and what it held is gone.
    /// No error is raised.
    ///
    /// The operating system can refuse atomically: Linux has
    /// `renameat2(RENAME_NOREPLACE)` and macOS has
    /// `renameatx_np(RENAME_EXCL)`. cap-std exposes neither, so a
    /// refusal here could only test the name first, and that check can
    /// go stale between the test and the move. A handle exists so that there is
    /// no such check to get wrong, so the primitive is not wrapped in
    /// one here.
    ///
    /// A consumer that must not lose a document needs a destination
    /// that cannot collide. Testing the name first has the same stale
    /// window and only looks safer.
    ///
    /// # A directory moves too
    ///
    /// A directory moves with everything under it, and replaces an
    /// empty directory at `to`. The name says entry for that reason.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.no_climb(from)?;
        self.no_climb(to)?;
        self.dir
            .rename(from, &self.dir, to)
            .map_err(|e| self.io_error(from, &e))
    }

    /// Remove one empty directory inside the store.
    ///
    /// The store root itself is refused. An empty root answers true to
    /// [`Self::dir_is_empty`] and errors here, which is the one input
    /// where that pair disagrees: a store cannot unlink its own root
    /// through its own handle.
    pub fn remove_dir(&self, rel: &str) -> Result<()> {
        self.no_climb(rel)?;
        self.dir
            .remove_dir(Self::at(rel))
            .map_err(|e| self.io_error(rel, &e))
    }

    /// True when the directory holds no entry at all.
    ///
    /// Every entry counts, including a dotfile and a name that is not
    /// valid UTF-8. A caller that removes a directory it believes is
    /// empty must not be told so by a listing that filtered.
    ///
    /// A path that leaves the store, and a path with no directory, are
    /// both not empty. Neither is a directory this store may remove.
    #[must_use]
    pub fn dir_is_empty(&self, rel: &str) -> bool {
        if self.no_climb(rel).is_err() {
            return false;
        }
        self.dir
            .read_dir(Self::at(rel))
            .is_ok_and(|mut entries| entries.next().is_none())
    }

    /// Create a directory and its parents inside the store.
    pub fn create_dir_all(&self, rel: &str) -> Result<()> {
        self.no_climb(rel)?;
        self.dir
            .create_dir_all(rel)
            .map_err(|e| self.io_error(rel, &e))
    }

    /// The subdirectory names under one directory of the store.
    ///
    /// A link is skipped because the dirent type of a link is a link,
    /// not a directory, and this never follows it. Names starting with
    /// a dot are omitted. The result is sorted.
    ///
    /// A path that leaves the store lists nothing. This signature
    /// carries no refusal, so the escape is empty rather than an
    /// error; `scan` and `read` refuse the same path outright.
    #[must_use]
    pub fn subdirectories(&self, rel: &str) -> Vec<String> {
        if self.no_climb(rel).is_err() {
            return Vec::new();
        }
        let Ok(entries) = self.dir.read_dir(Self::at(rel)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().to_str().map(ToString::to_string))
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    /// The `.md` files of one directory, with their stems.
    ///
    /// Every entry the scan refuses is recorded with its reason, so a
    /// consumer's `check` command can name it. A skipped file is never
    /// silent.
    pub fn scan(&self, rel: &str) -> Result<Scan> {
        self.no_climb(rel)?;
        let mut scan = Scan::default();
        let entries = match self.dir.read_dir(Self::at(rel)) {
            Ok(entries) => entries,
            // A store with no document directory yet holds no
            // documents. That is not a failure. A climbing path never
            // reaches this arm: no_climb refused it at the top, which
            // is what keeps a missing leading component from hiding a
            // refusal as an empty store.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(scan);
            }
            Err(e) => return Err(self.io_error(rel, &e)),
        };

        let mut found: Vec<(PathBuf, String)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                scan.skipped.push((
                    Path::new(rel).join(entry.file_name()),
                    "name is not valid UTF-8".to_string(),
                ));
                continue;
            };
            let path = Path::new(rel).join(name);
            if Path::new(name).extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            // The dirent type does not follow a link.
            let Ok(file_type) = entry.file_type() else {
                scan.skipped.push((path, "type is unreadable".to_string()));
                continue;
            };
            if file_type.is_symlink() {
                scan.skipped
                    .push((path, "symlink (not followed)".to_string()));
                continue;
            }
            if !file_type.is_file() {
                scan.skipped.push((path, "not a regular file".to_string()));
                continue;
            }
            let stem = Path::new(name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(name)
                .to_string();
            found.push((path, stem));
        }
        found.sort();
        scan.entries = found
            .into_iter()
            .map(|(path, stem)| ScanEntry { path, stem })
            .collect();
        Ok(scan)
    }

    /// One error shape, so a message never leaks a path outside the
    /// store and always names the store it refers to.
    fn io_error(&self, rel: &str, e: &std::io::Error) -> Error {
        Error::StorePath {
            rel: rel.to_string(),
            root: self.root.display().to_string(),
            // io::Error is not Clone, so it is rebuilt. The errno is
            // carried when there is one, because that is what tells a
            // refusal from a fault: cap-std refuses an escaping path
            // with its own message and no errno, while a real denial
            // carries EACCES. Rebuilding from the kind alone lost that
            // and made the two identical.
            source: e.raw_os_error().map_or_else(
                || std::io::Error::new(e.kind(), e.to_string()),
                std::io::Error::from_raw_os_error,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with one note, plus a directory outside it holding a
    /// file that must stay untouched.
    struct Fixture {
        base: PathBuf,
        store: StoreDir,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let base =
                std::env::temp_dir().join(format!("mdstore-confined-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("store/docs")).unwrap();
            std::fs::create_dir_all(base.join("outside")).unwrap();
            std::fs::write(base.join("outside/secret.md"), "SECRET").unwrap();
            std::fs::write(base.join("store/docs/note.md"), "a note").unwrap();
            let store = StoreDir::open(&base.join("store")).unwrap();
            Fixture { base, store }
        }

        fn outside_is_intact(&self) -> bool {
            std::fs::read_to_string(self.base.join("outside/secret.md"))
                .is_ok_and(|s| s == "SECRET")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    // -- escape through a document name --

    #[test]
    fn a_name_that_climbs_out_reads_nothing() {
        let f = Fixture::new("climb");
        for name in [
            "../outside/secret.md",
            "../../outside/secret.md",
            "docs/../../outside/secret.md",
            "docs/a/b/../../../../outside/secret.md",
        ] {
            assert!(f.store.read(name).is_err(), "{name} must not read");
            assert!(!f.store.is_document(name), "{name} must not exist");
        }
        assert!(f.outside_is_intact());
    }

    #[test]
    fn an_absolute_name_reads_nothing() {
        let f = Fixture::new("abs");
        let absolute = f.base.join("outside/secret.md");
        let name = absolute.to_string_lossy();
        assert!(f.store.read(&name).is_err());
        assert!(f.store.read("/etc/passwd").is_err());
        assert!(f.outside_is_intact());
    }

    #[test]
    fn a_dot_name_is_not_a_document() {
        let f = Fixture::new("dots");
        for name in ["..", ".", "docs/..", "docs/."] {
            assert!(f.store.read(name).is_err(), "{name}");
            assert!(!f.store.is_document(name), "{name}");
        }
    }

    #[test]
    fn a_name_with_a_nul_byte_is_refused() {
        let f = Fixture::new("nul");
        assert!(f.store.read("docs/note\0.md").is_err());
        assert!(f.store.write("docs/note\0.md", "x").is_err());
    }

    #[test]
    fn a_backslash_name_reads_nothing_outside() {
        // A backslash is an ordinary character on this platform, so
        // the name simply does not exist. It must never resolve out.
        let f = Fixture::new("backslash");
        assert!(f.store.read("..\\outside\\secret.md").is_err());
        assert!(f.outside_is_intact());
    }

    #[test]
    fn a_unicode_separator_lookalike_is_not_a_separator() {
        // U+2215 DIVISION SLASH looks like a separator and is not one,
        // so it can only ever be part of one file name.
        let f = Fixture::new("lookalike");
        assert!(f.store.read("..\u{2215}outside\u{2215}secret.md").is_err());
        assert!(f.outside_is_intact());
    }

    #[test]
    fn a_percent_encoded_climb_is_one_name() {
        let f = Fixture::new("percent");
        assert!(f.store.read("%2e%2e%2foutside%2fsecret.md").is_err());
        assert!(f.outside_is_intact());
    }

    // -- escape through the filesystem --

    #[cfg(unix)]
    #[test]
    fn a_linked_document_is_refused_by_type() {
        let f = Fixture::new("linkdoc");
        std::os::unix::fs::symlink(
            f.base.join("outside/secret.md"),
            f.base.join("store/docs/linked.md"),
        )
        .unwrap();

        let err = f.store.read("docs/linked.md").unwrap_err();
        assert!(format!("{err}").contains("symlink"), "{err}");
        assert!(!f.store.is_document("docs/linked.md"));

        // The scan names it rather than dropping it silently.
        let scan = f.store.scan("docs").unwrap();
        assert!(scan.entries.iter().all(|e| e.stem != "linked"));
        assert!(
            scan.skipped.iter().any(|(p, why)| {
                p.to_string_lossy().contains("linked") && why.contains("symlink")
            })
        );
    }

    /// On macOS with cap-std 4.0.2, `scan` and `subdirectories` escaped
    /// the confined store through `escape/` and `escape2/`
    /// (RUSTSEC-2026-0482). The links target `../outside` and
    /// `../outside/`, respectively.
    /// cap-std 4.0.2 already refused names without the trailing slash
    /// and `read` calls through either link. Those assertions preserve
    /// behavior that was already safe.
    ///
    /// This Unix-only test detects the defect only when the userspace
    /// resolver runs, as measured on macOS.
    /// When the kernel refuses these paths, the test passes with any
    /// cap-std version. A Linux CI run that uses kernel confinement
    /// therefore cannot detect this resolver regression.
    /// `tests/dependency_floor.rs` checks the cap-std dependency floor
    /// on every platform.
    #[cfg(unix)]
    #[test]
    fn a_trailing_slash_does_not_follow_a_link_out() {
        let f = Fixture::new("trailing-slash");
        // A subdirectory outside, so a listing that escaped would show it.
        std::fs::create_dir_all(f.base.join("outside/inner")).unwrap();
        std::os::unix::fs::symlink("../outside", f.base.join("store/escape")).unwrap();
        std::os::unix::fs::symlink("../outside/", f.base.join("store/escape2")).unwrap();

        for name in ["escape/", "escape2/", "escape2"] {
            assert!(f.store.scan(name).is_err(), "scan {name} must refuse");
            assert!(
                f.store.subdirectories(name).is_empty(),
                "subdirectories {name} must list nothing"
            );
        }
        assert!(f.store.read("escape/secret.md").is_err());
        assert!(f.store.read("escape2/secret.md").is_err());
        assert!(f.outside_is_intact());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_directory_is_not_walked() {
        let f = Fixture::new("linkdir");
        std::os::unix::fs::symlink(f.base.join("outside"), f.base.join("store/linked")).unwrap();

        assert!(f.store.subdirectories("").iter().all(|n| n != "linked"));
        assert!(f.store.read("linked/secret.md").is_err());

        // Every method that takes a name, not only the readers. A
        // guard written on a parent component and a leading slash
        // answers all of these wrong, because a link carries neither.
        assert!(f.store.rename("docs/note.md", "linked/stolen.md").is_err());
        assert!(f.store.rename("linked/secret.md", "docs/taken.md").is_err());
        assert!(!f.store.is_document("linked/secret.md"));
        assert!(f.store.remove("linked/secret.md").is_err());
        assert!(f.store.scan("linked").is_err());

        // An empty directory through the link, so the refusal cannot
        // be mistaken for ENOTEMPTY.
        std::fs::create_dir_all(f.base.join("outside/hollow")).unwrap();
        assert!(!f.store.dir_is_empty("linked/hollow"));
        assert!(f.store.remove_dir("linked/hollow").is_err());
        assert!(
            f.base.join("outside/hollow").is_dir(),
            "a directory outside the store was removed through a link"
        );

        assert!(f.outside_is_intact());
        assert!(!f.store.is_document("docs/taken.md"));
        assert_eq!(f.store.read("docs/note.md").unwrap(), "a note");
    }

    #[cfg(unix)]
    #[test]
    fn a_write_cannot_be_captured_by_a_planted_staging_link() {
        // The capability refuses this, not the exclusive create: an
        // open through a link that leaves the store fails whatever
        // flags it carries. Proven by the sibling test below, which
        // shows a plain create fails the same way.
        let f = Fixture::new("staging");
        // The exact staging name the write will take. Guessing at a
        // process-global counter proves nothing, because every earlier
        // write in the process has already moved it.
        let planted = StoreDir::stage_name(Path::new("docs"), "note.md", 7);
        std::os::unix::fs::symlink(
            f.base.join("outside/secret.md"),
            f.base.join("store").join(&planted),
        )
        .unwrap();

        let result = f.store.write_staged(
            "docs/note.md",
            "new content",
            Path::new("docs"),
            "note.md",
            7,
        );
        assert!(result.is_err(), "a write onto a planted link must fail");

        assert!(f.outside_is_intact(), "the victim file was written");
        let meta = std::fs::symlink_metadata(f.base.join("store/docs/note.md")).unwrap();
        assert!(!meta.file_type().is_symlink(), "the document became a link");
    }

    #[cfg(unix)]
    #[test]
    fn a_plain_create_through_an_escaping_link_also_fails() {
        // What the handle gives that a flag cannot: the resolver
        // refuses the escape, so a caller that forgets O_EXCL still
        // cannot write outside the store.
        let f = Fixture::new("plaincreate");
        std::os::unix::fs::symlink(
            f.base.join("outside/secret.md"),
            f.base.join("store/docs/planted.tmp"),
        )
        .unwrap();
        let opened = f.store.dir.open_with(
            "docs/planted.tmp",
            OpenOptions::new().write(true).create(true).truncate(true),
        );
        assert!(opened.is_err(), "an escaping link must not open");
        assert!(f.outside_is_intact());
    }

    #[test]
    fn an_exclusive_create_refuses_a_staging_file_already_there() {
        // What O_EXCL still gives, now that escape is handled: two
        // writers inside one store never share a staging file, so
        // neither truncates the other's half-written document.
        let f = Fixture::new("exclusive");
        f.store.write("docs/taken.md", "first").unwrap();
        // Plant at the name the second write will take, then drive the
        // real write. Calling the raw open instead of `write` is why
        // this test missed that the error path deleted the file.
        let planted = StoreDir::stage_name(Path::new("docs"), "taken.md", 3);
        std::fs::write(f.base.join("store").join(&planted), "in progress").unwrap();

        let again =
            f.store
                .write_staged("docs/taken.md", "second", Path::new("docs"), "taken.md", 3);
        assert!(
            again.is_err(),
            "an exclusive create must refuse a taken name"
        );
        assert_eq!(
            std::fs::read_to_string(f.base.join("store").join(&planted)).unwrap(),
            "in progress",
            "the other writer's staging file was destroyed"
        );
        assert_eq!(
            f.store.read("docs/taken.md").unwrap(),
            "first",
            "the document changed despite the failed write"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_not_a_document() {
        let f = Fixture::new("fifo");
        let fifo = f.base.join("store/docs/pipe.md");
        let out = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !out {
            return; // mkfifo is unavailable; nothing to assert
        }
        assert!(!f.store.is_document("docs/pipe.md"));
        let scan = f.store.scan("docs").unwrap();
        assert!(scan.entries.iter().all(|e| e.stem != "pipe"));
        assert!(
            scan.skipped
                .iter()
                .any(|(p, _)| p.to_string_lossy().contains("pipe"))
        );

        // The reason the regular-file guard exists. Opening a FIFO to
        // read blocks until a writer arrives, and no writer is coming,
        // so a read without the guard never returns. The read runs on
        // its own thread because a hang here would hang the suite.
        let store = f.store.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(store.read("docs/pipe.md").is_err());
        });
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(refused) => assert!(refused, "a fifo was read as a document"),
            Err(_) => panic!("read on a fifo blocked; the regular-file guard is gone"),
        }
    }

    /// The reason the handle is held rather than re-derived.
    ///
    /// A path re-opened per operation resolves through ambient
    /// authority every time. Swapping the root between two reads then
    /// redirects the second one. An open handle names the directory
    /// itself, so the swap has nothing to catch.
    #[cfg(unix)]
    #[test]
    fn a_swapped_root_does_not_redirect_an_open_store() {
        let f = Fixture::new("swap");
        assert_eq!(f.store.read("docs/note.md").unwrap(), "a note");

        // Move the real store aside and put a link to a decoy at the
        // name the store was opened under.
        std::fs::create_dir_all(f.base.join("decoy/docs")).unwrap();
        std::fs::write(f.base.join("decoy/docs/note.md"), "SWAPPED").unwrap();
        std::fs::rename(f.base.join("store"), f.base.join("store-moved")).unwrap();
        std::os::unix::fs::symlink(f.base.join("decoy"), f.base.join("store")).unwrap();

        assert_eq!(
            f.store.read("docs/note.md").unwrap(),
            "a note",
            "the swapped root redirected a read on an open store"
        );

        f.store.write("docs/note.md", "written").unwrap();
        assert_eq!(
            std::fs::read_to_string(f.base.join("store-moved/docs/note.md")).unwrap(),
            "written",
            "a write landed outside the store the handle was opened on"
        );
        assert_eq!(
            std::fs::read_to_string(f.base.join("decoy/docs/note.md")).unwrap(),
            "SWAPPED",
            "a write reached the decoy"
        );
    }

    #[test]
    fn a_move_cannot_take_a_file_out_of_the_store_or_bring_one_in() {
        let f = Fixture::new("rename");
        assert!(
            f.store
                .rename("docs/note.md", "../outside/stolen.md")
                .is_err(),
            "a move carried a document out of the store"
        );
        assert!(
            f.store
                .rename("../outside/secret.md", "docs/taken.md")
                .is_err(),
            "a move brought a file in from outside the store"
        );
        assert!(f.outside_is_intact());
        assert_eq!(f.store.read("docs/note.md").unwrap(), "a note");

        // A move inside the store works, and leaves nothing behind.
        f.store.create_dir_all("docs/.closed").unwrap();
        f.store
            .rename("docs/note.md", "docs/.closed/note.md")
            .unwrap();
        assert_eq!(f.store.read("docs/.closed/note.md").unwrap(), "a note");
        assert!(!f.store.is_document("docs/note.md"));

        // The refused inbound move must not have created anything.
        assert!(!f.store.is_document("docs/taken.md"));
    }

    /// A move replaces what sat at the destination, and raises no
    /// error. Pinned on its own, because it is a contract a consumer
    /// looks for by name, and it does not belong under a confinement
    /// claim.
    #[test]
    fn a_move_replaces_what_sat_at_the_destination() {
        let f = Fixture::new("replace");
        f.store.write("docs/a.md", "AAA").unwrap();
        f.store.write("docs/b.md", "BBB").unwrap();
        f.store.rename("docs/a.md", "docs/b.md").unwrap();
        assert_eq!(f.store.read("docs/b.md").unwrap(), "AAA", "BBB survived");
        assert!(!f.store.is_document("docs/a.md"), "the source stayed");

        // A directory replaces an empty directory the same way, and
        // the changelog advertises that a directory moves.
        f.store.create_dir_all("docs/src").unwrap();
        f.store.write("docs/src/kept.md", "KEPT").unwrap();
        f.store.create_dir_all("docs/dst").unwrap();
        f.store.rename("docs/src", "docs/dst").unwrap();
        assert_eq!(f.store.read("docs/dst/kept.md").unwrap(), "KEPT");
        assert!(!f.store.dir_is_empty("docs/dst"));
    }

    #[test]
    fn an_empty_directory_is_told_apart_from_one_holding_a_dotfile() {
        let f = Fixture::new("empty");
        f.store.create_dir_all("docs/.closed").unwrap();
        assert!(f.store.dir_is_empty("docs/.closed"));

        // A dotfile is an entry. A listing that filtered dot names
        // would call this empty and the remove would then fail.
        std::fs::write(f.base.join("store/docs/.closed/.keep"), "").unwrap();
        assert!(!f.store.dir_is_empty("docs/.closed"));
        assert!(f.store.remove_dir("docs/.closed").is_err());

        std::fs::remove_file(f.base.join("store/docs/.closed/.keep")).unwrap();
        assert!(f.store.dir_is_empty("docs/.closed"));
        f.store.remove_dir("docs/.closed").unwrap();

        // A path that leaves the store is never empty and never
        // removed. The directory outside must be EMPTY, or both
        // assertions pass on ENOTEMPTY and prove nothing: an ambient
        // remove_dir would be refused for holding a file, not for
        // leaving the store, and an ambient read_dir would report the
        // file rather than the refusal.
        let victim = f.base.join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        assert!(!f.store.dir_is_empty("../victim"));
        assert!(f.store.remove_dir("../victim").is_err());
        assert!(
            victim.is_dir(),
            "an empty directory outside the store was removed"
        );

        // The same directory by an absolute path. A guard written on
        // '..' alone answers this one wrong: an absolute path names
        // the same directory and carries no parent component.
        let abs = victim.to_string_lossy().into_owned();
        assert!(
            !f.store.dir_is_empty(&abs),
            "an absolute path outside the store was called empty"
        );
        assert!(
            f.store.remove_dir(&abs).is_err(),
            "an absolute path outside the store was removed"
        );
        assert!(
            victim.is_dir(),
            "the directory named absolutely was removed"
        );

        // The store's own empty directory is still told apart, so the
        // assertion above is about the escape and not about emptiness.
        f.store.create_dir_all("docs/inside").unwrap();
        assert!(f.store.dir_is_empty("docs/inside"));
        f.store.remove_dir("docs/inside").unwrap();
        assert!(!f.base.join("store/docs/inside").exists());
        assert!(f.base.join("store/docs").is_dir(), "the parent went too");
        assert!(f.outside_is_intact());
    }

    /// A refusal and a fault must not read the same to a consumer.
    ///
    /// The error carried only a string, so a directory the store
    /// refuses and a directory it cannot read were the same value. A
    /// consumer that treated the first as an empty store then treated
    /// a mode-000 directory as empty too, and answered zero documents
    /// with a success status.
    #[cfg(unix)]
    #[test]
    fn a_refusal_and_a_permissions_failure_carry_different_kinds() {
        let f = Fixture::new("kinds");

        // A path that leaves the store. cap-std refuses it.
        let escaped = f.store.scan("../outside").unwrap_err();
        assert!(
            escaped.refused_by_confinement(),
            "an escape did not read as a refusal: {escaped}"
        );

        // A directory inside the store that cannot be read.
        f.store.create_dir_all("docs/locked").unwrap();
        let locked = f.base.join("store/docs/locked");
        let mut perms = std::fs::metadata(&locked).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o000);
        std::fs::set_permissions(&locked, perms).unwrap();

        // Same kind as the escape. Only the errno separates them, so
        // a consumer keying on the kind treats a locked directory as
        // an empty one.
        let denied = f.store.scan("docs/locked").unwrap_err();
        assert_eq!(denied.io_kind(), Some(std::io::ErrorKind::PermissionDenied));
        assert!(
            !denied.refused_by_confinement(),
            "a permissions failure read as a refusal: {denied}"
        );

        // A name that is a file, not a directory. A store holds no
        // documents there, and that is not a fault.
        let wrong = f.store.scan("docs/note.md").unwrap_err();
        assert_eq!(wrong.io_kind(), Some(std::io::ErrorKind::NotADirectory));
        assert!(!wrong.refused_by_confinement());

        // An errno-less error of another kind is not a refusal either.
        // The predicate checks the kind as well as the errno, and
        // dropping the kind check left every test green: nothing fed
        // it an errno-less non-PermissionDenied. cap-std produces one
        // when create_dir_all cannot make the whole tree.
        let synthetic = Error::StorePath {
            rel: "x".into(),
            root: "y".into(),
            source: std::io::Error::other("failed to create whole tree"),
        };
        assert!(
            !synthetic.refused_by_confinement(),
            "an errno-less Other read as a refusal"
        );

        let mut perms = std::fs::metadata(&locked).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&locked, perms).unwrap();
    }

    /// A parent component is refused everywhere, whether or not the
    /// path lands back inside.
    ///
    /// Before this rule, the answers disagreed: read followed
    /// docs/../docs/note.md, scan refused docs/../absent but accepted
    /// docs/../docs, and dir_is_empty answered through the climb. A
    /// consumer builds store-relative names by joining stems forward;
    /// a name with '..' in it is never one of ours, so one refusal in
    /// one place replaces per-method lexical tiebreakers.
    #[test]
    fn a_parent_component_is_refused_by_every_operation() {
        let f = Fixture::new("noclimb");
        let inside = "docs/../docs/note.md";
        assert!(f.store.read(inside).is_err(), "read followed a climb");
        assert!(!f.store.is_document(inside), "is_document followed a climb");
        assert!(
            f.store.write(inside, "x").is_err(),
            "write followed a climb"
        );
        assert!(f.store.remove(inside).is_err(), "remove followed a climb");
        assert!(
            f.store
                .rename("docs/note.md", "docs/../docs/moved.md")
                .is_err(),
            "rename followed a climb"
        );
        assert!(
            f.store.scan("docs/../docs").is_err(),
            "scan followed a climb"
        );
        assert!(
            f.store.subdirectories("docs/..").is_empty(),
            "subdirectories listed through a climb"
        );
        assert!(
            !f.store.dir_is_empty("docs/.."),
            "dir_is_empty answered through a climb"
        );
        assert!(
            f.store.remove_dir("docs/../docs").is_err(),
            "remove_dir followed a climb"
        );
        assert!(
            f.store.create_dir_all("docs/../made").is_err(),
            "create_dir_all followed a climb"
        );

        // The source end of a move, separately: the first version
        // climbed only the destination, and the source guard survived
        // its own removal.
        assert!(
            f.store
                .rename("docs/../docs/note.md", "docs/moved.md")
                .is_err(),
            "rename followed a climb in its source"
        );
        assert!(
            f.store.is_document("docs/note.md"),
            "the source moved anyway"
        );

        // present_but_irregular was never probed at all, and a climb
        // resolving to a directory flipped it to true with the guard
        // gone.
        assert!(
            !f.store.present_but_irregular("docs/../docs"),
            "present_but_irregular answered through a climb"
        );

        // An EMPTY directory beyond the climb, or the OS answer for a
        // non-empty target masks the missing guard: remove_dir fails
        // on ENOTEMPTY and dir_is_empty answers false, both for the
        // wrong reason.
        f.store.create_dir_all("docs/hollow").unwrap();
        assert!(
            !f.store.dir_is_empty("docs/../docs/hollow"),
            "dir_is_empty answered through a climb to an empty directory"
        );
        assert!(
            f.store.remove_dir("docs/../docs/hollow").is_err(),
            "remove_dir followed a climb to an empty directory"
        );
        assert!(
            f.store.dir_is_empty("docs/hollow"),
            "the empty directory went"
        );

        // The document is untouched by all of it.
        assert_eq!(f.store.read("docs/note.md").unwrap(), "a note");
    }

    // -- legitimate use --

    #[test]
    fn an_ordinary_document_round_trips() {
        let f = Fixture::new("roundtrip");
        assert_eq!(f.store.read("docs/note.md").unwrap(), "a note");

        f.store.write("docs/note.md", "edited").unwrap();
        assert_eq!(f.store.read("docs/note.md").unwrap(), "edited");

        f.store.write("docs/fresh.md", "new").unwrap();
        assert_eq!(f.store.read("docs/fresh.md").unwrap(), "new");

        f.store.remove("docs/fresh.md").unwrap();
        assert!(!f.store.is_document("docs/fresh.md"));
    }

    #[test]
    fn a_write_leaves_no_temporary_file() {
        let f = Fixture::new("notemp");
        f.store.write("docs/note.md", "edited").unwrap();
        let leftovers: Vec<String> = std::fs::read_dir(f.base.join("store/docs"))
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(ToString::to_string))
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_document_in_a_subdirectory_works() {
        // Tisket keeps issues under one directory for each project.
        let f = Fixture::new("subdir");
        f.store.create_dir_all("docs/project").unwrap();
        f.store.write("docs/project/issue.md", "an issue").unwrap();
        assert_eq!(f.store.read("docs/project/issue.md").unwrap(), "an issue");
        assert_eq!(f.store.subdirectories("docs"), vec!["project".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn a_store_root_behind_a_link_still_opens() {
        // A person may keep a store behind a link and name it. That
        // is their own authority, and it must keep working.
        let f = Fixture::new("rootlink");
        let linked_root = f.base.join("by-link");
        std::os::unix::fs::symlink(f.base.join("store"), &linked_root).unwrap();

        let store = StoreDir::open(&linked_root).unwrap();
        assert_eq!(store.read("docs/note.md").unwrap(), "a note");
    }

    #[test]
    fn a_scan_sorts_and_reports_nothing_extra() {
        let f = Fixture::new("scan");
        f.store.write("docs/beta.md", "b").unwrap();
        f.store.write("docs/alpha.md", "a").unwrap();
        f.store.write("docs/notes.txt", "ignored").unwrap();

        let scan = f.store.scan("docs").unwrap();
        let stems: Vec<&str> = scan.entries.iter().map(|e| e.stem.as_str()).collect();
        assert_eq!(stems, vec!["alpha", "beta", "note"]);
        assert!(scan.skipped.is_empty(), "{:?}", scan.skipped);
    }

    // -- failure behaviour --

    #[test]
    fn a_missing_document_directory_holds_no_documents() {
        let f = Fixture::new("nodir");
        let scan = f.store.scan("absent").unwrap();
        assert!(scan.entries.is_empty());
        assert!(scan.skipped.is_empty());
    }

    #[test]
    fn a_missing_store_root_is_an_error_not_a_panic() {
        let missing = std::env::temp_dir().join("mdstore-confined-absent-root");
        let _ = std::fs::remove_dir_all(&missing);
        assert!(StoreDir::open(&missing).is_err());
    }

    #[test]
    fn a_store_root_that_is_a_file_is_an_error() {
        let f = Fixture::new("rootfile");
        assert!(StoreDir::open(&f.base.join("store/docs/note.md")).is_err());
    }

    #[test]
    fn one_unreadable_document_leaves_the_rest_readable() {
        let f = Fixture::new("badbytes");
        std::fs::write(f.base.join("store/docs/bad.md"), [0xff, 0xfe]).unwrap();

        assert!(f.store.read("docs/bad.md").is_err());
        assert_eq!(f.store.read("docs/note.md").unwrap(), "a note");
        // The scan still lists both: the bytes are a read-time
        // problem, not a dirent-type one.
        let scan = f.store.scan("docs").unwrap();
        assert_eq!(scan.entries.len(), 2);
    }

    /// A write replaces the file with a new one. The new file used to
    /// take the default mode, so a document kept private became
    /// readable by every account on the machine.
    #[cfg(unix)]
    #[test]
    fn a_write_keeps_the_mode_of_the_file_it_replaces() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fixture::new("keepmode");
        let path = f.base.join("store/docs/note.md");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        f.store.write("docs/note.md", "changed").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "mode {mode:o}");
        assert_eq!(f.store.read("docs/note.md").unwrap(), "changed");
    }

    /// The umask narrows the create mode, so a group-writable document
    /// keeps its group write bit only because the mode is set again
    /// after the create. A umask of 0 would hide a regression here.
    #[cfg(unix)]
    #[test]
    fn a_write_keeps_a_mode_the_umask_would_narrow() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fixture::new("umask");
        let path = f.base.join("store/docs/note.md");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();

        f.store.write("docs/note.md", "changed").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o666, "mode {mode:o}");
    }

    /// The staged file is created with the kept mode, before any
    /// contents or chmod, so no other account can open it under the
    /// default mode.
    #[cfg(unix)]
    #[test]
    fn the_staged_file_is_created_with_the_kept_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fixture::new("createmode");
        let perms = cap_std::fs::Permissions::from_std(std::fs::Permissions::from_mode(0o600));

        drop(
            f.store
                .dir
                .open_with("docs/staged.tmp", &staged_options(Some(&perms)))
                .unwrap(),
        );

        let staged = f.base.join("store/docs/staged.tmp");
        let mode = std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "mode {mode:o}");
    }

    /// A symlink's own mode is 0777 on Linux and 0755 on macOS. A write
    /// over a link must not pass that mode to the new file, or the
    /// document turns executable, and on Linux world-writable.
    #[cfg(unix)]
    #[test]
    fn a_write_over_a_symlink_does_not_take_the_link_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fixture::new("linkmode");
        let link = f.base.join("store/docs/link.md");
        std::os::unix::fs::symlink("note.md", &link).unwrap();

        f.store.write("docs/link.md", "changed").unwrap();

        let meta = std::fs::symlink_metadata(&link).unwrap();
        assert!(meta.is_file());
        let mode = meta.permissions().mode() & 0o7777;
        assert_eq!(mode & 0o111, 0, "mode {mode:o}");
        assert_eq!(mode & 0o002, 0, "mode {mode:o}");
    }

    /// The writer owns the new file, so a setuid or setgid bit on the
    /// old one is not carried over.
    #[cfg(unix)]
    #[test]
    fn a_write_drops_the_setuid_and_setgid_bits() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fixture::new("setid");
        let path = f.base.join("store/docs/note.md");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o6640)).unwrap();

        // Empty contents make no write(2) call, so the kernel does not
        // clear the bits and only the mask can.
        f.store.write("docs/note.md", "").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o640, "mode {mode:o}");
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    fn store(tag: &str) -> (PathBuf, StoreDir) {
        let base = std::env::temp_dir().join(format!("mdstore-lock-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("doc.md"), "").unwrap();
        let store = StoreDir::open(&base).unwrap();
        (base, store)
    }

    /// Two writers each read the document, add a line, and write it
    /// back. Without the lock one writer's line is lost when the other
    /// writes a copy it read before that line landed.
    #[test]
    fn locked_read_modify_write_loses_no_line() {
        let (_base, store) = store("rmw");
        let writers: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|who| {
                // Each writer opens the store on its own, as a second
                // process would.
                let store = StoreDir::open(store.root()).unwrap();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        let _lock = store.lock().unwrap();
                        let mut text = store.read("doc.md").unwrap();
                        std::thread::yield_now();
                        text.push_str(&format!("{who}{i}\n"));
                        store.write("doc.md", &text).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let lines = store.read("doc.md").unwrap().lines().count();
        assert_eq!(lines, 200, "every writer's line survives");
    }

    /// A second lock on the same thread would wait on the first
    /// forever. It is refused instead.
    #[test]
    fn a_nested_lock_on_one_thread_is_refused() {
        let (_base, store) = store("nested");
        let _held = store.lock().unwrap();
        let again = StoreDir::open(store.root()).unwrap();
        assert!(matches!(again.lock(), Err(Error::LockHeld { .. })));
    }

    /// Clones of one handle share its open directory. Two threads that
    /// lock through clones still exclude each other, so each lock must
    /// open the directory again rather than duplicate the shared one.
    #[test]
    fn clones_of_one_handle_exclude_each_other() {
        let (_base, store) = store("clones");
        let writers: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|who| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        let _lock = store.lock().unwrap();
                        let mut text = store.read("doc.md").unwrap();
                        std::thread::yield_now();
                        text.push_str(&format!("{who}{i}\n"));
                        store.write("doc.md", &text).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let lines = store.read("doc.md").unwrap().lines().count();
        assert_eq!(lines, 200, "every writer's line survives");
    }

    /// Dropping the guard releases the lock, for this thread and for
    /// another one.
    #[test]
    fn dropping_the_guard_releases_the_lock() {
        let (_base, store) = store("release");
        drop(store.lock().unwrap());
        drop(store.lock().unwrap());
        let other = StoreDir::open(store.root()).unwrap();
        std::thread::spawn(move || drop(other.lock().unwrap()))
            .join()
            .unwrap();
    }

    /// The lock leaves nothing behind in the store.
    #[test]
    fn the_lock_creates_no_file() {
        let (base, store) = store("nofile");
        let before: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        let held = store.lock().unwrap();
        let during: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        drop(held);
        assert_eq!(before, during);
    }
}
