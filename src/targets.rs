//! Geometría en píxeles físicos de pantalla durante una captura congelada.
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::WindowsAndMessaging::*,
};

use crate::{capture::Region, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub area: Region,
    pub dpi: u32,
}

pub fn monitors() -> io::Result<Vec<Monitor>> {
    unsafe extern "system" fn collect(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        // EnumDisplayMonitors llama al callback de forma síncrona en este hilo.
        let list = unsafe { &mut *(data as *mut Vec<Monitor>) };
        if let Ok((info, dpi)) = ui::monitor_info(handle) {
            let r = info.rcMonitor;
            let area = Region {
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
            };
            if !list.iter().any(|m| m.area == area) {
                list.push(Monitor { area, dpi });
            }
        }
        1
    }
    let mut list = Vec::new();
    unsafe {
        ui::check(
            EnumDisplayMonitors(null_mut(), null(), Some(collect), (&raw mut list) as LPARAM),
            "Enumerar monitores",
        )?;
    }
    if list.is_empty() {
        return Err(io::Error::other("No se encontraron monitores."));
    }
    Ok(list)
}

pub fn monitor_at(list: &[Monitor], point: POINT) -> Option<Monitor> {
    list.iter().copied().find(|m| m.area.contains(point))
}

struct Target {
    hwnd: HWND,
    area: Region,
}

pub struct Windows {
    desktop: Region,
    visible: Vec<Target>,
}

impl Windows {
    /// Una lista por captura, solo si se pidió el modo Ventana. El orden Z
    /// permite resolver el punto aunque el popup tape todo el escritorio.
    pub fn collect(desktop: Region) -> io::Result<Self> {
        unsafe extern "system" fn collect_one(hwnd: HWND, data: LPARAM) -> i32 {
            let list = unsafe { &mut *(data as *mut Windows) };
            if let Some(area) = window_bounds(hwnd).and_then(|r| list.desktop.clip(r)) {
                list.visible.push(Target { hwnd, area });
            }
            1
        }
        let mut list = Self {
            desktop,
            visible: Vec::new(),
        };
        unsafe {
            ui::check(
                EnumWindows(Some(collect_one), (&raw mut list) as LPARAM),
                "Enumerar ventanas",
            )?;
        }
        Ok(list)
    }

    pub fn at(&self, point: POINT) -> Option<Region> {
        let root = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
        self.hit(point, root)
    }

    fn hit(&self, point: POINT, root: HWND) -> Option<Region> {
        let mut under_overlay = None;
        for target in &self.visible {
            if target.area.contains(point) {
                if target.hwnd == root {
                    return Some(target.area);
                }
                under_overlay.get_or_insert(target.area);
            }
        }
        under_overlay
    }
}

fn window_bounds(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0
            || pid == std::process::id()
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || hwnd == GetShellWindow()
        {
            return None;
        }
        let styles = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if styles & WS_EX_TRANSPARENT != 0 && styles & WS_EX_LAYERED != 0 {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) >= 0
            && cloaked != 0
        {
            return None;
        }
        let mut r = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        ) < 0
            && GetWindowRect(hwnd, &mut r) == 0
        {
            return None;
        }
        Some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_at_uses_physical_coordinates_and_exclusive_edges() {
        let left = Monitor {
            area: Region {
                x: -1366,
                y: -100,
                width: 1366,
                height: 768,
            },
            dpi: 144,
        };
        let main = Monitor {
            area: Region {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            dpi: 96,
        };
        let above = Monitor {
            area: Region {
                x: 0,
                y: -900,
                width: 1600,
                height: 900,
            },
            dpi: 192,
        };
        let find = |x, y| monitor_at(&[left, main, above], POINT { x, y });
        assert_eq!(find(-1366, -100), Some(left));
        assert_eq!(find(-1, 667), Some(left));
        assert_eq!(find(-1, 668), None);
        assert_eq!(find(0, -1), Some(above));
        assert_eq!(find(0, 0), Some(main));
        assert_eq!(find(1919, 1079), Some(main));
        assert_eq!(find(1920, 0), None);
    }

    #[test]
    fn visible_window_clips_to_virtual_screen_including_negative_origin() {
        let desk = Region {
            x: -1366,
            y: -768,
            width: 3286,
            height: 1848,
        };
        assert_eq!(
            desk.clip(ui::rect(-1500, -900, 1700, 1100)),
            Some(Region {
                x: -1366,
                y: -768,
                width: 1566,
                height: 968
            })
        );
        assert_eq!(
            desk.clip(ui::rect(1900, 1060, 100, 100)),
            Some(Region {
                x: 1900,
                y: 1060,
                width: 20,
                height: 20
            })
        );
        assert_eq!(desk.clip(ui::rect(-1900, 20, 534, 10)), None);
        assert_eq!(desk.clip(ui::rect(-2000, -2000, 5000, 5000)), Some(desk));
    }

    #[test]
    fn overlay_hit_falls_through_to_frontmost_matching_window() {
        let desktop = Region {
            x: -400,
            y: 0,
            width: 1200,
            height: 800,
        };
        let front = Region {
            x: -180,
            y: 26,
            width: 340,
            height: 228,
        };
        let back = Region {
            x: -200,
            y: 20,
            width: 500,
            height: 460,
        };
        let windows = Windows {
            desktop,
            visible: vec![
                Target {
                    hwnd: 1usize as HWND,
                    area: front,
                },
                Target {
                    hwnd: 2usize as HWND,
                    area: back,
                },
            ],
        };
        assert_eq!(
            windows.hit(POINT { x: -10, y: 50 }, 3usize as HWND),
            Some(front)
        );
        assert_eq!(
            windows.hit(POINT { x: -195, y: 120 }, null_mut()),
            Some(back)
        );
        assert_eq!(windows.hit(POINT { x: 700, y: 0 }, null_mut()), None);
    }
}
