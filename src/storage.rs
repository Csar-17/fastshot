//! Escribe en el mismo volumen y publica el archivo completo de una vez.
use std::{
    env,
    ffi::OsStr,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};

use crate::ui::wide;

pub const DEFAULT_TEMP_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub fn temp_dir() -> PathBuf {
    env::temp_dir().join("fastshot")
}

fn is_fastshot_temp_png(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.starts_with("fastshot_") && lower.ends_with(".png") && lower.len() > "fastshot_.png".len()
}

fn is_same_file(
    entry_path: &Path,
    entry_name: &OsStr,
    keep: &Path,
    dir_canon: Option<&Path>,
    keep_parent_canon: Option<&Path>,
    keep_canon: Option<&Path>,
) -> bool {
    if entry_path == keep {
        return true;
    }
    if let (Some(dc), Some(kp)) = (dir_canon, keep_parent_canon)
        && dc == kp
        && let (Some(a), Some(b)) = (
            entry_name.to_str(),
            keep.file_name().and_then(|n| n.to_str()),
        )
    {
        return a.eq_ignore_ascii_case(b);
    }
    if let (Some(ec), Some(kc)) = (fs::canonicalize(entry_path).ok().as_deref(), keep_canon) {
        return ec == kc;
    }
    false
}

/// Elimina únicamente archivos `fastshot_*.png` dentro de `dir` más antiguos que `max_age`.
/// Ignora errores si algún archivo está bloqueado y jamás recorre subcarpetas ni enlaces.
pub fn cleanup_temp_dir(dir: &Path, max_age: Duration) -> usize {
    cleanup_temp_dir_except(dir, max_age, None)
}

pub fn cleanup_temp_dir_except(dir: &Path, max_age: Duration, keep: Option<&Path>) -> usize {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return 0;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let dir_canon = keep.and_then(|_| fs::canonicalize(dir).ok());
    let keep_parent_canon =
        keep.and_then(|p| p.parent().and_then(|parent| fs::canonicalize(parent).ok()));
    let keep_canon = keep.and_then(|p| fs::canonicalize(p).ok());
    let now = SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name();
        if !is_fastshot_temp_png(&name) {
            continue;
        }
        let path = entry.path();
        if let Some(protected) = keep
            && is_same_file(
                &path,
                &name,
                protected,
                dir_canon.as_deref(),
                keep_parent_canon.as_deref(),
                keep_canon.as_deref(),
            )
        {
            continue;
        }
        let Ok(file_meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = file_meta.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age > max_age && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

struct Pending(PathBuf);

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

pub fn publish(
    dir: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    destination: impl Fn(u32) -> PathBuf,
    replace: bool,
) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(dir)?;
    let (mut temp, mut file) = loop {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".fastshot-{}-{seq}.tmp", std::process::id()));
        match File::create_new(&path) {
            Ok(file) => break (Pending(path), file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = write(&mut file);
    drop(file);
    result?;
    let from = wide(&temp.0);
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        0
    };
    for index in 0..=u32::MAX {
        let path = destination(index);
        if unsafe { MoveFileExW(from.as_ptr(), wide(&path).as_ptr(), flags) } != 0 {
            // Ya no nos pertenece el nombre temporal tras el cambio de nombre.
            temp.0.clear();
            return Ok(path);
        }
        let err = io::Error::last_os_error();
        if replace || err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Err(io::Error::other("No se encontró un nombre libre."))
}

#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "fastshot-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn failed_write_neither_replaces_destination_nor_leaves_partial_file() {
        let dir = test_dir("failure");
        let dest = dir.join("capture.png");
        fs::write(&dest, b"previous").unwrap();
        let result = publish(
            &dir,
            |f| {
                f.write_all(b"partial")?;
                Err(io::Error::other("simulated failure"))
            },
            |_| dest.clone(),
            true,
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"previous");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    fn write_with_age(path: &Path, age: Duration, in_future: bool) {
        let mut file = File::create(path).unwrap();
        file.write_all(b"png").unwrap();
        let target = if in_future {
            SystemTime::now() + age
        } else {
            SystemTime::now() - age
        };
        file.set_modified(target).unwrap();
    }

    #[test]
    fn cleanup_deletes_only_old_fastshot_pngs_and_keeps_recent_other_and_subdirs() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = test_dir("cleanup");
        let old_a = dir.join("fastshot_2025-01-01_00-00-00.png");
        let old_b = dir.join("fastshot_2025-01-01_00-00-01-2.png");
        let recent = dir.join("fastshot_2025-01-01_00-00-02.png");
        let future = dir.join("fastshot_2025-01-01_00-00-03.png");
        let other_png = dir.join("other.png");
        let non_png = dir.join("fastshot_notes.txt");
        let empty_stem = dir.join("fastshot_.png");
        let temp_tmp = dir.join(".fastshot-123-0.tmp");
        let locked = dir.join("fastshot_locked.png");
        let subdir = dir.join("fastshot_sub.png");
        let nested = subdir.join("fastshot_nested.png");
        fs::create_dir(&subdir).unwrap();

        let age_25h = Duration::from_secs(25 * 3600);
        let age_23h = Duration::from_secs(23 * 3600);
        write_with_age(&old_a, age_25h, false);
        write_with_age(&old_b, Duration::from_secs(48 * 3600), false);
        write_with_age(&recent, age_23h, false);
        write_with_age(&future, Duration::from_secs(3600), true);
        write_with_age(&other_png, age_25h, false);
        write_with_age(&non_png, age_25h, false);
        write_with_age(&empty_stem, age_25h, false);
        write_with_age(&temp_tmp, age_25h, false);
        write_with_age(&locked, age_25h, false);
        write_with_age(&nested, age_25h, false);

        // Simula archivo abierto sin compartir borrado en Windows.
        let _lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();

        let removed = cleanup_temp_dir(&dir, DEFAULT_TEMP_MAX_AGE);
        assert_eq!(removed, 2);
        assert!(!old_a.exists());
        assert!(!old_b.exists());
        assert!(recent.exists());
        assert!(future.exists());
        assert!(other_png.exists());
        assert!(non_png.exists());
        assert!(empty_stem.exists());
        assert!(temp_tmp.exists());
        assert!(locked.exists());
        assert!(nested.exists());

        drop(_lock);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleanup_respects_active_file_and_ignores_missing_dir() {
        let dir = test_dir("cleanup-keep");
        let missing = dir.join("missing");
        assert_eq!(cleanup_temp_dir(&missing, DEFAULT_TEMP_MAX_AGE), 0);
        assert!(!missing.exists());

        let active = dir.join("fastshot_active.png");
        let expired = dir.join("fastshot_expired.png");
        let age_30h = Duration::from_secs(30 * 3600);
        write_with_age(&active, age_30h, false);
        write_with_age(&expired, age_30h, false);

        let removed = cleanup_temp_dir_except(&dir, DEFAULT_TEMP_MAX_AGE, Some(&active));
        assert_eq!(removed, 1);
        assert!(active.exists());
        assert!(!expired.exists());

        fs::remove_dir_all(dir).unwrap();
    }
}
