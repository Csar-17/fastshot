use image::{
    ExtendedColorType, ImageEncoder,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::{
    env,
    ffi::OsString,
    io::{self, BufWriter, Write},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{POINT, RECT, SYSTEMTIME},
        Graphics::Gdi::{BitBlt, CAPTUREBLT, SRCCOPY},
        System::{Com::CoTaskMemFree, SystemInformation::GetLocalTime},
        UI::{
            Shell::{
                FOLDERID_Pictures, FOLDERID_Screenshots, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
            },
            WindowsAndMessaging::*,
        },
    },
    core::GUID,
};

use crate::{
    storage,
    ui::{self, Screen, Surface},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Region {
    pub fn bounds(self) -> RECT {
        ui::rect(self.x, self.y, self.width, self.height)
    }

    pub fn contains(self, point: POINT) -> bool {
        (self.x..self.x + self.width).contains(&point.x)
            && (self.y..self.y + self.height).contains(&point.y)
    }

    pub fn clip(self, rect: RECT) -> Option<Self> {
        let x = rect.left.max(self.x);
        let y = rect.top.max(self.y);
        let width = rect.right.min(self.x + self.width).saturating_sub(x);
        let height = rect.bottom.min(self.y + self.height).saturating_sub(y);
        (width > 0 && height > 0).then_some(Self {
            x,
            y,
            width,
            height,
        })
    }

    /// El cliente del popup sin bordes y la DIB de arriba abajo empiezan
    /// en el mismo píxel físico: el origen del escritorio virtual.
    pub fn relative_to(self, desktop: Region) -> Self {
        Self {
            x: self.x - desktop.x,
            y: self.y - desktop.y,
            ..self
        }
    }

    /// Coordenadas físicas del escritorio, con límite inferior derecho exclusivo.
    pub fn selection(self, a: POINT, b: POINT) -> Option<Self> {
        self.clip(RECT {
            left: a.x.min(b.x),
            top: a.y.min(b.y),
            right: a.x.max(b.x),
            bottom: a.y.max(b.y),
        })
        .filter(|r| r.width >= 4 && r.height >= 4)
    }
}

pub struct Desktop {
    pub area: Region,
    pub surface: Surface,
}

impl Desktop {
    pub fn freeze() -> io::Result<Self> {
        let area = unsafe {
            Region {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        };
        let screen = Screen::get()?;
        let surface = Surface::new(area.width, area.height)?;
        unsafe {
            ui::check(
                BitBlt(
                    surface.dc(),
                    0,
                    0,
                    area.width,
                    area.height,
                    screen.0,
                    area.x,
                    area.y,
                    SRCCOPY | CAPTUREBLT,
                ),
                "Capturar el escritorio",
            )?;
        }
        Ok(Self { area, surface })
    }

    pub fn crop(mut self, region: Region) -> io::Result<Option<Shot>> {
        let Some(region) = self.area.clip(region.bounds()) else {
            return Ok(None);
        };
        Shot::crop(self.surface.pixels()?, self.area, region).map(Some)
    }
}

/// BGRX de 32 bits, de arriba abajo. Solo conserva la zona elegida.
#[derive(Clone)]
pub struct Shot {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

impl Shot {
    fn crop(source: &[u8], desktop: Region, region: Region) -> io::Result<Self> {
        let region = region.relative_to(desktop);
        let stride = desktop.width as usize * 4;
        let start = region.y as usize * stride + region.x as usize * 4;
        let row = region.width as usize * 4;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(row * region.height as usize)
            .map_err(io::Error::other)?;
        for y in 0..region.height as usize {
            let i = start + y * stride;
            pixels.extend_from_slice(&source[i..i + row]);
        }
        Ok(Self {
            width: region.width,
            height: region.height,
            pixels,
        })
    }

    fn write_png(&self, output: impl Write) -> io::Result<()> {
        let mut rgb = Vec::new();
        rgb.try_reserve_exact(self.pixels.len() / 4 * 3)
            .map_err(io::Error::other)?;
        for px in self.pixels.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        let mut writer = BufWriter::new(output);
        PngEncoder::new_with_quality(&mut writer, CompressionType::Fast, FilterType::Sub)
            .write_image(
                &rgb,
                self.width as u32,
                self.height as u32,
                ExtendedColorType::Rgb8,
            )
            .map_err(io::Error::other)?;
        writer.flush()
    }

    pub fn save(&self, dir: &Path) -> io::Result<PathBuf> {
        let mut time = SYSTEMTIME::default();
        unsafe {
            GetLocalTime(&mut time);
        }
        self.save_at(dir, time)
    }

    pub fn load_png(path: &Path) -> io::Result<Self> {
        if !path.is_file() {
            return Err(io::Error::other(
                "La última captura ya no está en su carpeta.",
            ));
        }
        let rgba = image::open(path).map_err(io::Error::other)?.to_rgba8();
        let (width, height) = rgba.dimensions();
        let raw = rgba.into_raw();
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(raw.len())
            .map_err(io::Error::other)?;
        for px in raw.as_chunks::<4>().0 {
            pixels.extend_from_slice(&[px[2], px[1], px[0], 0]);
        }
        Ok(Self {
            width: i32::try_from(width).map_err(io::Error::other)?,
            height: i32::try_from(height).map_err(io::Error::other)?,
            pixels,
        })
    }

    fn save_at(&self, dir: &Path, time: SYSTEMTIME) -> io::Result<PathBuf> {
        let name = format!(
            "fastshot_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        );
        storage::publish(
            dir,
            |out| self.write_png(out),
            |index| {
                if index == 0 {
                    dir.join(format!("{name}.png"))
                } else {
                    dir.join(format!("{name}-{index}.png"))
                }
            },
            false,
        )
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut ptr = null_mut();
    unsafe {
        let hr = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, null_mut(), &mut ptr);
        let result = if hr >= 0 && !ptr.is_null() {
            let mut len = 0;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            Some(PathBuf::from(OsString::from_wide(
                std::slice::from_raw_parts(ptr, len),
            )))
        } else {
            None
        };
        CoTaskMemFree(ptr.cast());
        result
    }
}

pub fn directory(configured: &Path) -> io::Result<PathBuf> {
    if !configured.as_os_str().is_empty() {
        return std::path::absolute(configured);
    }
    known_folder(&FOLDERID_Screenshots)
        .or_else(|| known_folder(&FOLDERID_Pictures).map(|p| p.join("Screenshots")))
        .or_else(|| {
            env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("Pictures").join("Screenshots"))
        })
        .ok_or_else(|| io::Error::other("No se pudo localizar la carpeta de capturas."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    const DESK: Region = Region {
        x: -1920,
        y: -200,
        width: 4480,
        height: 1640,
    };
    fn pt(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn normalizes_drag_in_all_directions_across_monitors() {
        let r = Region {
            x: -90,
            y: -50,
            width: 190,
            height: 105,
        };
        for (a, b) in [(pt(-90, -50), pt(100, 55)), (pt(100, -50), pt(-90, 55))] {
            assert_eq!(DESK.selection(a, b), Some(r));
            assert_eq!(DESK.selection(b, a), Some(r));
        }
        assert_eq!(DESK.selection(pt(-3000, -3000), pt(3000, 3000)), Some(DESK));
    }

    #[test]
    fn virtual_desktop_offsets_match_cropped_pixels_on_both_sides_and_above() {
        let left = Region {
            x: -1366,
            y: 0,
            width: 1366 + 1920,
            height: 1080,
        };
        let right = Region { x: 0, ..left };
        let above = Region {
            x: 0,
            y: -768,
            width: 1920,
            height: 768 + 1080,
        };

        // Coordenadas de pantalla y posición esperada dentro del HBITMAP.
        for (desktop, x, y, col, row) in [
            (left, -1366, 12, 0, 12),
            (left, -4, 200, 1362, 200), // cruza x = 0
            (left, 0, 80, 1366, 80),
            (right, 1916, 72, 1916, 72), // cruza x = 1920
            (right, 3278, 762, 3278, 762),
            (above, 40, -768, 40, 0),
            (above, 80, -3, 80, 765), // cruza y = 0
        ] {
            let region = desktop.selection(pt(x + 8, y + 6), pt(x, y)).unwrap();
            assert_eq!(
                region.relative_to(desktop),
                Region {
                    x: col,
                    y: row,
                    width: 8,
                    height: 6
                }
            );
            let offset = |cx, cy| ((cy * desktop.width + cx) * 4) as usize;
            let mut source = vec![0; offset(0, desktop.height)];
            source[offset(col, row)] = 21;
            source[offset(col + 7, row + 5)] = 78;
            let shot = Shot::crop(&source, desktop, region).unwrap();
            assert_eq!((shot.width, shot.height), (8, 6));
            assert_eq!(shot.pixels[0], 21);
            assert_eq!(shot.pixels[47 * 4], 78);
        }
    }

    #[test]
    fn requires_at_least_four_pixels_in_both_axes_after_clipping() {
        let a = pt(-1920, -200);
        for b in [a, pt(-1917, 20), pt(-1700, -197), pt(-2000, -300)] {
            assert_eq!(DESK.selection(a, b), None);
        }
        assert!(DESK.selection(a, pt(-1916, -196)).is_some());
    }

    #[test]
    fn crop_preserves_exact_rows_and_png_colors() {
        let d = Region {
            x: -3,
            y: -4,
            width: 8,
            height: 6,
        };
        let r = d.selection(pt(-1, -3), pt(3, 1)).unwrap();
        let bytes: Vec<_> = (0..48u8).flat_map(|i| [i, 7, 200, 0]).collect();
        let shot = Shot::crop(&bytes, d, r).unwrap();
        let mut png = Vec::new();
        shot.write_png(&mut png).unwrap();
        let image = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(image.dimensions(), (4, 4));
        assert_eq!(image.get_pixel(0, 0).0, [200, 7, 10]);
        assert_eq!(image.get_pixel(3, 3).0, [200, 7, 37]);

        let dir = storage::test_dir("roundtrip-png");
        let saved = shot.save(&dir).unwrap();
        let loaded = Shot::load_png(&saved).unwrap();
        assert_eq!((loaded.width, loaded.height), (shot.width, shot.height));
        assert_eq!(loaded.pixels, shot.pixels);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unique_names_do_not_overwrite_existing_files() {
        let dir = storage::test_dir("collision");
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 2,
            wDay: 1,
            wHour: 9,
            wMinute: 8,
            wSecond: 7,
            ..Default::default()
        };
        let base = dir.join("fastshot_2026-02-01_09-08-07.png");
        let shot = Shot {
            width: 4,
            height: 4,
            pixels: vec![0; 64],
        };
        assert_eq!(shot.save_at(&dir, time).unwrap(), base);
        fs::write(&base, b"original").unwrap();
        for n in 1..=2 {
            assert_eq!(
                shot.save_at(&dir, time).unwrap(),
                dir.join(format!("fastshot_2026-02-01_09-08-07-{n}.png"))
            );
        }
        assert_eq!(fs::read(base).unwrap(), b"original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }
}
