// SPDX-License-Identifier: MIT
//! The guest's file system: Windows paths onto the host.
//!
//! - `C:\GAME\` (and relative paths, from the current directory) is the game's install.
//! - `D:\` is the CD drive: the folder `recomp extract` copied the disc's run-time files to
//!   (`<install>/cd`), with the disc's label from `cd/volume-label.txt`.
//! - Names match case-insensitively, `\` and `/` both separate.
//! - Files the game writes (settings, saves) go to the user directory, mirroring the
//!   install's layout; reads look there first.

use crate::host;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

pub const GAME_ROOT: &str = "C:\\GAME";

/// The executable's file name inside [`GAME_ROOT`] (`Clou2.exe`, `Sting.exe`): the shell sets it
/// before the game runs, `GetModuleFileNameA` and the command line report it.
static EXE_NAME: RwLock<String> = RwLock::new(String::new());

/// Sets the executable's file name (the shell, from the install it found).
pub fn set_exe_name(name: &str) {
    *EXE_NAME.write().expect("exe name") = name.to_string();
}

/// The executable's file name, `game.exe` until the shell set it.
pub fn exe_name() -> String {
    let n = EXE_NAME.read().expect("exe name");
    if n.is_empty() {
        "game.exe".to_string()
    } else {
        n.clone()
    }
}

/// The executable's full guest path (`C:\GAME\Clou2.exe`).
pub fn exe_path() -> String {
    format!("{GAME_ROOT}\\{}", exe_name())
}
pub const CD_DRIVE: char = 'D';

#[derive(Debug, Clone, Default)]
pub struct Vfs {
    pub game_dir: PathBuf,
    pub cd_dir: Option<PathBuf>,
    pub user_dir: Option<PathBuf>,
    pub cd_label: String,
    /// The guest's current directory, a full Windows path.
    pub cwd: String,
}

static VFS: RwLock<Option<Vfs>> = RwLock::new(None);

/// Files of the game that the host holds in another form (its saved games): for those it
/// [`keeps`](Keeper::keeps) the game reads and writes bytes that the keeper makes and takes.
/// The paths are full Windows paths.
pub trait Keeper: Sync {
    fn keeps(&self, path: &str) -> bool;
    /// The host's file that holds it, if there is one.
    fn file(&self, path: &str) -> Option<PathBuf>;
    /// The name in a folder that the game knows the host's file `name` by.
    fn listed(&self, folder: &str, name: &str) -> Option<String>;
    /// The file as the game knows it; `None`: there is none.
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    /// What the game has written, once it closes the file.
    fn write(&self, path: &str, data: &[u8]);
    /// Whether there was one to delete.
    fn remove(&self, path: &str) -> bool;
}

static KEEPER: RwLock<Option<&'static dyn Keeper>> = RwLock::new(None);

pub fn set_keeper(keeper: &'static dyn Keeper) {
    *KEEPER.write().expect("vfs keeper") = Some(keeper);
}

/// The keeper of the guest's file `path`, if it has one, and its full path.
pub fn keeper(path: &str) -> Option<(&'static dyn Keeper, String)> {
    let keeper = (*KEEPER.read().expect("vfs keeper"))?;
    let full = absolute(path);
    keeper.keeps(&full).then_some((keeper, full))
}

/// Set up the file system for an install in `game_dir`.
pub fn init(game_dir: &Path, user_dir: Option<PathBuf>) {
    let cd = game_dir.join("cd");
    let cd_dir = host::is_dir(&cd).then_some(cd);
    let cd_label = cd_dir
        .as_ref()
        .and_then(|d| host::read_to_string(&d.join("volume-label.txt")))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    *VFS.write().expect("vfs") = Some(Vfs {
        game_dir: game_dir.to_path_buf(),
        cd_dir,
        user_dir,
        cd_label,
        cwd: GAME_ROOT.to_string(),
    });
}

pub fn get() -> Vfs {
    VFS.read().expect("vfs").clone().unwrap_or_else(|| Vfs {
        cwd: GAME_ROOT.to_string(),
        ..Vfs::default()
    })
}

pub fn set_cwd(dir: &str) -> bool {
    let full = absolute(dir);
    if host_path(&full).is_some_and(|p| host::is_dir(&p)) {
        if let Some(v) = VFS.write().expect("vfs").as_mut() {
            v.cwd = full.trim_end_matches('\\').to_string();
        }
        true
    } else {
        false
    }
}

/// `path` as a full Windows path (drive, backslashes, `.` and `..` resolved).
pub fn absolute(path: &str) -> String {
    let p = path.replace('/', "\\");
    let cwd = get().cwd;
    let full = if p.len() >= 2 && p.as_bytes()[1] == b':' {
        p
    } else if let Some(rest) = p.strip_prefix('\\') {
        format!("{}\\{rest}", cwd.get(..2).unwrap_or("C:"))
    } else {
        format!("{cwd}\\{p}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for (i, c) in full.split('\\').enumerate() {
        match c {
            "" if i > 0 => {}
            "." => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            c => parts.push(c),
        }
    }
    let mut s = parts.join("\\");
    if s.len() == 2 {
        s.push('\\');
    }
    s
}

/// Which host tree a full guest path is in, and the rest of the path.
fn split(full: &str) -> Option<(PathBuf, Vec<String>, bool)> {
    let v = get();
    let up = full.to_ascii_uppercase();
    let rest: &str;
    let (root, is_game) = if up.starts_with(&GAME_ROOT.to_ascii_uppercase())
        && (up.len() == GAME_ROOT.len() || up.as_bytes()[GAME_ROOT.len()] == b'\\')
    {
        rest = &full[GAME_ROOT.len()..];
        (v.game_dir.clone(), true)
    } else if up.starts_with(&format!("{CD_DRIVE}:")) {
        rest = &full[2..];
        (v.cd_dir.clone()?, false)
    } else {
        return None;
    };
    let parts = rest
        .split('\\')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    Some((root, parts, is_game))
}

/// Follow `parts` below `root`, matching each name case-insensitively. The last part may be
/// missing (then it is used as given) when `allow_new`.
fn walk(root: &Path, parts: &[String], allow_new: bool) -> Option<PathBuf> {
    let mut p = root.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        let exact = p.join(part);
        if host::exists(&exact) {
            p = exact;
            continue;
        }
        let found = host::read_dir(&p).and_then(|names| {
            names
                .into_iter()
                .find(|n| n.eq_ignore_ascii_case(part))
                .map(|n| p.join(n))
        });
        match found {
            Some(f) => p = f,
            None if allow_new && i + 1 == parts.len() => p = exact,
            None => return None,
        }
    }
    Some(p)
}

/// The host file a guest path reads from (the user's copy first), if it exists.
pub fn host_path(path: &str) -> Option<PathBuf> {
    let full = absolute(path);
    let (root, parts, is_game) = split(&full)?;
    if is_game {
        if let Some(u) = get().user_dir {
            if let Some(p) = walk(&u, &parts, false) {
                return Some(p);
            }
        }
    }
    walk(&root, &parts, false)
}

/// The host's file or folder behind a guest path, whatever form it has there ([`Keeper`]): for
/// whether it exists, and since when.
pub fn behind(path: &str) -> Option<PathBuf> {
    match keeper(path) {
        Some((keeper, full)) => keeper.file(&full),
        None => host_path(path),
    }
}

/// The files and folders in a guest folder, with the names the game knows them by.
pub fn list(dir: &str) -> Option<Vec<(PathBuf, String)>> {
    let full = absolute(dir);
    let keeper = *KEEPER.read().expect("vfs keeper");
    let folder = host_path(dir)?;
    let mut all: Vec<(PathBuf, String)> = host::read_dir(&folder)?
        .into_iter()
        .filter_map(|n| {
            let name = match keeper {
                Some(k) => k.listed(&full, &n)?,
                None => n.clone(),
            };
            Some((folder.join(n), name))
        })
        .collect();
    all.sort_by(|a, b| a.1.cmp(&b.1));
    all.dedup_by(|a, b| a.1 == b.1);
    Some(all)
}

/// Deletes a guest file; whether there was one.
pub fn remove(path: &str) -> bool {
    match keeper(path) {
        Some((keeper, full)) => keeper.remove(&full),
        None => host_path_for_write(path).is_some_and(|p| host::remove_file(&p)),
    }
}

/// Copies a guest file, in the form each of the two has.
pub fn copy(from: &str, to: &str) -> bool {
    let target = keeper(to);
    let source = keeper(from);
    if source.is_none() && target.is_none() {
        return match (host_path(from), host_path_for_write(to)) {
            (Some(a), Some(b)) => host::copy(&a, &b),
            _ => false,
        };
    }
    let data = match source {
        Some((keeper, full)) => keeper.read(&full),
        None => host_path(from).and_then(|p| host::read(&p).ok()),
    };
    let Some(data) = data else {
        return false;
    };
    match target {
        Some((keeper, full)) => {
            keeper.write(&full, &data);
            true
        }
        None => host_path_for_write(to).is_some_and(|p| host::write(&p, &data)),
    }
}

/// The host file a guest path writes to: in the user directory for the install (created as
/// needed), never on the CD. `None` for paths outside both.
pub fn host_path_for_write(path: &str) -> Option<PathBuf> {
    let full = absolute(path);
    let (root, parts, is_game) = split(&full)?;
    if !is_game {
        return None;
    }
    let base = get().user_dir.unwrap_or(root);
    if let Some(parent) = parts.split_last().map(|(_, p)| p) {
        let mut d = base.clone();
        for part in parent {
            let next = walk(&d, std::slice::from_ref(part), true)?;
            if !host::exists(&next) && !host::create_dir_all(&next) {
                return None;
            }
            d = next;
        }
        let name = parts.last()?;
        return walk(&d, std::slice::from_ref(name), true);
    }
    Some(base)
}

/// The drive type of a root path (`GetDriveTypeA`): 3 fixed, 5 CD-ROM, 1 no such root.
pub fn drive_type(root: &str) -> u32 {
    match root.chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('C') => 3,
        Some(d) if d == CD_DRIVE && get().cd_dir.is_some() => 5,
        _ => 1,
    }
}

/// Drives as a bit mask (`GetLogicalDrives`).
pub fn logical_drives() -> u32 {
    let mut m = 1 << 2; // C:
    if get().cd_dir.is_some() {
        m |= 1 << (CD_DRIVE as u32 - 'A' as u32);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kept file goes to its keeper when the game closes it, and only then.
    #[test]
    fn a_kept_file_is_handed_over_whole() {
        use crate::handles::{close, insert, with, Object};
        use std::sync::Mutex;
        static GIVEN: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());
        struct K;
        impl Keeper for K {
            fn keeps(&self, path: &str) -> bool {
                path.ends_with(".KEPT")
            }
            fn file(&self, _: &str) -> Option<PathBuf> {
                None
            }
            fn listed(&self, _: &str, name: &str) -> Option<String> {
                Some(name.into())
            }
            fn read(&self, _: &str) -> Option<Vec<u8>> {
                None
            }
            fn write(&self, path: &str, data: &[u8]) {
                GIVEN.lock().unwrap().push((path.into(), data.into()));
            }
            fn remove(&self, _: &str) -> bool {
                false
            }
        }
        set_keeper(&K);
        assert!(keeper("C:\\A.TXT").is_none());
        let full = keeper("C:\\A.KEPT").unwrap().1;
        let h = insert(Object::File {
            file: host::File::buffer(Vec::new()),
            path: full.clone().into(),
            kept: Some(full.clone()),
        });
        let write = |data: &[u8]| {
            with(h, |o| match o {
                Object::File { file, .. } => file.write_all(data).unwrap(),
                _ => unreachable!(),
            })
        };
        write(b"one ");
        write(b"two");
        assert!(GIVEN.lock().unwrap().is_empty());
        assert!(close(h));
        assert_eq!(*GIVEN.lock().unwrap(), [(full, b"one two".to_vec())]);
        assert!(!close(h));
        assert_eq!(GIVEN.lock().unwrap().len(), 1);
    }

    #[test]
    fn paths_are_made_absolute() {
        assert_eq!(absolute("C:\\a\\..\\b"), "C:\\b");
        assert_eq!(absolute("D:\\"), "D:\\");
        assert_eq!(absolute("x/y"), format!("{}\\x\\y", get().cwd));
    }
}
