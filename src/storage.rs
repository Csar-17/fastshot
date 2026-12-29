//! Escribe en el mismo volumen y publica el archivo completo de una vez.
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};

use crate::ui::wide;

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
}
