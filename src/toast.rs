use crate::{
    capture::{self, Shot},
    config::Config,
    storage,
    ui::{self, Surface, Window, wide},
};
use std::{
    env,
    ffi::OsString,
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, Shell::ShellExecuteW,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub enum Last {
    File(PathBuf),
    Memory(Shot),
}

impl Last {
    pub fn open(&mut self, config: &Config) -> io::Result<()> {
        self.launch(config, false)
    }

    pub fn edit(&mut self, config: &Config) -> io::Result<()> {
        self.launch(config, true)
    }

    pub fn file_path(&self) -> Option<&Path> {
        match self {
            Self::File(path) => Some(path.as_path()),
            Self::Memory(_) => None,
        }
    }

    pub fn to_pin_source(&self) -> io::Result<(Shot, Option<PathBuf>)> {
        match self {
            Self::File(path) => Ok((Shot::load_png(path)?, Some(path.clone()))),
            Self::Memory(shot) => Ok((shot.clone(), None)),
        }
    }

    fn launch(&mut self, config: &Config, edit: bool) -> io::Result<()> {
        if let Self::Memory(shot) = self {
            let path = shot.save(&storage::temp_dir())?;
            *self = Self::File(path);
        }
        if let Self::File(path) = self {
            launch_path(path, config, edit)?;
        }
        Ok(())
    }
}

pub fn launch_path(path: &Path, config: &Config, edit: bool) -> io::Result<()> {
    if !path.is_file() {
        return Err(io::Error::other(
            "La última captura ya no está en su carpeta.",
        ));
    }
    if let Some(viewer) = find_viewer(&config.viewer_path, edit) {
        let mut command = Command::new(viewer);
        if edit {
            command.arg("--edit");
        }
        command.arg(path).spawn()?;
    } else {
        shell_open(path)?;
    }
    Ok(())
}

fn is_fastview(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.to_ascii_lowercase().starts_with("fastview"))
}

fn find_viewer(configured: &Path, only_fastview: bool) -> Option<PathBuf> {
    let explicit = std::path::absolute(configured)
        .ok()
        .filter(|p| p.is_file() && (!only_fastview || is_fastview(p)));
    explicit
        .or_else(|| {
            env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("fastview.exe"))
                .filter(|p| p.is_file())
        })
        .or_else(|| {
            env::split_paths(&env::var_os("PATH")?)
                .filter(|p| p.is_absolute())
                .map(|dir| dir.join("fastview.exe"))
                .find(|p| p.is_file())
        })
}

fn shell_open(path: &Path) -> io::Result<()> {
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            wide(path).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        return Err(io::Error::other(format!(
            "Windows no pudo abrir {} (código {result}).",
            path.display()
        )));
    }
    Ok(())
}

pub fn open_folder(config: &Config, select: Option<&Last>) -> io::Result<()> {
    if let Some(Last::File(path)) = select
        && path.is_file()
    {
        let root =
            env::var_os("SystemRoot").ok_or_else(|| io::Error::other("No se encontró Windows."))?;
        // Las rutas seleccionadas se construyen con nombres PNG de fastshot.
        let mut argument = OsString::from("/select,\"");
        argument.push(path);
        argument.push("\"");
        Command::new(PathBuf::from(root).join("explorer.exe"))
            .raw_arg(argument)
            .spawn()?;
        return Ok(());
    }
    let folder = capture::directory(&config.save_dir)?;
    fs::create_dir_all(&folder)?;
    shell_open(&folder)
}

pub enum Action {
    Open,
    Edit,
    Pin,
    Folder,
}

pub struct Toast {
    window: Window,
    close: RECT,
    folder: RECT,
    pin: RECT,
    edit: RECT,
    timer: usize,
    remaining: Duration,
    started: Option<Instant>,
}

impl Toast {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            window: Window::new(
                w!("fastshot.Toast"),
                IDC_HAND,
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            )?,
            close: RECT::default(),
            folder: RECT::default(),
            pin: RECT::default(),
            edit: RECT::default(),
            timer: 0,
            remaining: Duration::ZERO,
            started: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd
    }
    pub fn visible(&self) -> bool {
        self.window.buffer().is_some()
    }

    pub fn hide(&mut self) {
        unsafe {
            KillTimer(self.hwnd(), self.timer);
        }
        self.window.hide();
        self.started = None;
    }

    fn resume(&mut self) -> io::Result<()> {
        self.timer = self.timer.wrapping_add(1).max(1);
        if unsafe {
            SetTimer(
                self.hwnd(),
                self.timer,
                self.remaining.as_millis() as u32,
                None,
            )
        } == 0
        {
            self.hide();
            return Err(io::Error::last_os_error());
        }
        self.started = Some(Instant::now());
        Ok(())
    }

    pub fn show(
        &mut self,
        shot: &Shot,
        number: u64,
        saved: bool,
        copied: bool,
        seconds: u32,
    ) -> io::Result<()> {
        self.hide();
        let mut point = POINT::default();
        unsafe {
            ui::check(GetCursorPos(&mut point), "Localizar puntero")?;
        }
        let (monitor, dpi) = ui::monitor(point)?;
        let work = monitor.rcWork;
        let s = |v| ui::scale(v, dpi);
        let Card {
            frame,
            bounds,
            close,
            folder,
            pin,
            edit,
        } = render(shot, number, saved, copied, dpi)?;
        self.close = close;
        self.folder = folder;
        self.pin = pin;
        self.edit = edit;
        let position = ui::rect(
            work.right - bounds.right - s(16),
            work.bottom - bounds.bottom - s(16),
            bounds.right,
            bounds.bottom,
        );
        self.window.show(position, frame, false)?;
        self.remaining = Duration::from_secs(seconds.into());
        self.resume()
    }

    pub fn handle(&mut self, msg: &MSG) -> io::Result<Option<Action>> {
        if self.window.buffer().is_none() {
            return Ok(None);
        }
        match msg.message {
            WM_TIMER if msg.wParam == self.timer && self.started.is_some() => self.hide(),
            ui::CANCEL => self.hide(),
            WM_MOUSEMOVE => {
                if let Some(start) = self.started {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd(),
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tracking) } != 0 {
                        unsafe {
                            KillTimer(self.hwnd(), self.timer);
                        }
                        self.remaining = self.remaining.saturating_sub(start.elapsed());
                        self.started = None;
                    }
                }
            }
            WM_MOUSELEAVE if self.started.is_none() => self.resume()?,
            WM_LBUTTONUP => {
                let mut pt = msg.pt;
                unsafe {
                    ui::check(ScreenToClient(self.hwnd(), &mut pt), "Localizar clic")?;
                }
                self.hide();
                if unsafe { PtInRect(&self.close, pt) } != 0 {
                    return Ok(None);
                }
                if unsafe { PtInRect(&self.folder, pt) } != 0 {
                    return Ok(Some(Action::Folder));
                }
                if unsafe { PtInRect(&self.pin, pt) } != 0 {
                    return Ok(Some(Action::Pin));
                }
                if unsafe { PtInRect(&self.edit, pt) } != 0 {
                    return Ok(Some(Action::Edit));
                }
                return Ok(Some(Action::Open));
            }
            _ => {}
        }
        Ok(None)
    }
}

fn thumbnail(frame: &Surface, shot: &Shot, area: RECT) -> io::Result<()> {
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    let ratio = (w as f64 / shot.width as f64).min(h as f64 / shot.height as f64);
    let width = ((shot.width as f64 * ratio).round() as i32).max(1);
    let height = ((shot.height as f64 * ratio).round() as i32).max(1);
    unsafe {
        SetStretchBltMode(frame.dc(), HALFTONE);
        SetBrushOrgEx(frame.dc(), 0, 0, null_mut());
        let rows = StretchDIBits(
            frame.dc(),
            area.left + (w - width) / 2,
            area.top + (h - height) / 2,
            width,
            height,
            0,
            0,
            shot.width,
            shot.height,
            shot.pixels.as_ptr().cast(),
            &ui::bitmap_info(shot.width, -shot.height),
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        if rows == 0 || rows == GDI_ERROR {
            return Err(io::Error::other("No se pudo generar la miniatura."));
        }
    }
    Ok(())
}

struct Card {
    frame: Surface,
    bounds: RECT,
    close: RECT,
    folder: RECT,
    pin: RECT,
    edit: RECT,
}

fn pill(frame: &Surface, rect: RECT, label: &str, dpi: u32) -> io::Result<()> {
    let s = |v| ui::scale(v, dpi);
    let border = s(1).max(1);
    let outer = RECT {
        left: rect.left - border,
        top: rect.top - border,
        right: rect.right + border,
        bottom: rect.bottom + border,
    };
    frame.rounded(outer, s(7), ui::rgb(59, 68, 78))?;
    frame.rounded(rect, s(6), ui::rgb(36, 42, 51))?;
    frame.text(rect, label, s(13), ui::WHITE, true)
}

fn render(shot: &Shot, number: u64, saved: bool, copied: bool, dpi: u32) -> io::Result<Card> {
    let s = |v| ui::scale(v, dpi);
    let area = |x, y, w, h| ui::rect(s(x), s(y), s(w), s(h));
    let bounds = area(0, 0, 404, 124);
    let frame = Surface::new(bounds.right, bounds.bottom)?;
    frame.fill(bounds, ui::PANEL)?;
    frame.frame(bounds, ui::rgb(59, 68, 78))?;
    frame.fill(area(1, 1, 3, 122), ui::ACCENT)?;
    let thumb = area(17, 15, 114, 94);
    frame.fill(thumb, ui::rgb(12, 15, 19))?;
    thumbnail(&frame, shot, thumb)?;
    let title = if saved {
        format!("Captura #{number} guardada")
    } else if copied {
        format!("Copiada · Captura #{number}")
    } else {
        format!("Captura #{number} en memoria")
    };
    frame.text(area(147, 15, 207, 31), &title, s(16), ui::WHITE, false)?;
    frame.text(
        area(147, 45, 224, 24),
        &format!("{} × {} px", shot.width, shot.height),
        s(14),
        ui::rgb(177, 190, 204),
        false,
    )?;
    let folder = area(147, 79, 98, 28);
    frame.text(folder, "Abrir carpeta", s(14), ui::ACCENT, false)?;
    let pin = area(254, 79, 56, 28);
    pill(&frame, pin, "Fijar", dpi)?;
    let edit = area(318, 79, 64, 28);
    pill(&frame, edit, "Editar", dpi)?;
    let close = area(359, 4, 40, 40);
    frame.text(close, "×", s(23), ui::WHITE, true)?;
    Ok(Card {
        frame,
        bounds,
        close,
        folder,
        pin,
        edit,
    })
}

#[cfg(test)]
#[test]
fn preview_scales_image_and_buttons_without_opening_a_window() {
    let _guard = ui::GDI_TEST.lock().unwrap();
    let shot = Shot {
        width: 64,
        height: 36,
        pixels: [175, 60, 30, 0].repeat(64 * 36),
    };
    for dpi in [96, 144, 192] {
        let mut card = render(&shot, 20, dpi == 96, true, dpi).unwrap();
        let s = |v| ui::scale(v, dpi);
        assert_eq!((card.bounds.right, card.bounds.bottom), (s(404), s(124)));
        assert!(card.close.right <= card.bounds.right && card.edit.bottom <= card.bounds.bottom);
        assert!(card.folder.right < card.pin.left);
        assert!(card.pin.right < card.edit.left);
        assert!(card.edit.right <= card.bounds.right);
        assert!(card.close.bottom < card.edit.top);
        let pixels = card.frame.pixels().unwrap();
        let center = (s(62) * card.bounds.right + s(74)) as usize * 4;
        assert_eq!(&pixels[center..center + 3], &[175, 60, 30]);
    }
}

#[cfg(test)]
#[test]
fn fastview_detection_matches_fastview_executables_only() {
    assert!(is_fastview(Path::new(r"C:\tools\fastview.exe")));
    assert!(is_fastview(Path::new(r"D:\bin\FastView-dev.exe")));
    assert!(!is_fastview(Path::new(r"C:\Windows\System32\mspaint.exe")));

    let dir = storage::test_dir("viewer");
    let custom = dir.join("custom_viewer.exe");
    let fastview = dir.join("fastview.exe");
    fs::write(&custom, b"").unwrap();
    fs::write(&fastview, b"").unwrap();
    assert_eq!(find_viewer(&custom, false), Some(custom.clone()));
    assert_ne!(find_viewer(&custom, true), Some(custom));
    assert_eq!(find_viewer(&fastview, true), Some(fastview));
    fs::remove_dir_all(dir).unwrap();
}
