use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{hotkey::PRESETS, storage};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub hotkey: String,
    pub save_to_disk: bool,
    pub save_dir: PathBuf,
    pub viewer_path: PathBuf,
    pub toast_duration_secs: u32,
    pub open_mode: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: PRESETS[0].into(),
            save_to_disk: true,
            save_dir: PathBuf::new(),
            viewer_path: PathBuf::new(),
            toast_duration_secs: 5,
            open_mode: "toast_click".into(),
        }
    }
}

pub fn path() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    if exe.with_file_name("portable").is_file() {
        Ok(exe.with_file_name("config.toml"))
    } else {
        let root = env::var_os("APPDATA")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| io::Error::other("No se encontró APPDATA."))?;
        Ok(PathBuf::from(root).join("fastshot").join("config.toml"))
    }
}

impl Config {
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = fs::read_to_string(path)?;
        let value: Self =
            toml::from_str(text.trim_start_matches('\u{feff}')).map_err(io::Error::other)?;
        if value.toast_duration_secs == 0 || value.toast_duration_secs > 2_147_483 {
            return Err(io::Error::other(
                "toast_duration_secs debe estar entre 1 y 2147483.",
            ));
        }
        if value.open_mode != "toast_click" {
            return Err(io::Error::other(
                "El único open_mode admitido es «toast_click».",
            ));
        }
        for path in [&value.save_dir, &value.viewer_path] {
            if path.as_os_str().as_encoded_bytes().contains(&0) {
                return Err(io::Error::other("Ruta con carácter nulo en config.toml."));
            }
        }
        Ok(value)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Ruta de configuración inválida."))?;
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        storage::publish(
            parent,
            |f| f.write_all(text.as_bytes()),
            |_| path.to_owned(),
            true,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip_and_atomic_replacement() {
        let dir = storage::test_dir("config");
        let path = dir.join("config.toml");
        let mut value = Config::default();
        value.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), value);
        value.viewer_path = r"C:\Mis programas\fastview.exe".into();
        value.save_dir = r"D:\Imágenes\Capturas".into();
        value.save_to_disk = false;
        value.hotkey = "PrintScreen".into();
        value.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), value);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn partial_config_uses_defaults_and_invalid_config_is_preserved() {
        let dir = storage::test_dir("partial");
        let path = dir.join("config.toml");
        fs::write(&path, "save_to_disk = false").unwrap();
        let value = Config::load(&path).unwrap();
        assert!(!value.save_to_disk);
        assert_eq!(value.hotkey, PRESETS[0]);
        assert_eq!(value.toast_duration_secs, 5);
        for bad in [
            "[",
            "toast_duration_secs = 0",
            "open_mode = 'always'",
            "save_to_disk = 1",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(Config::load(&path).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
