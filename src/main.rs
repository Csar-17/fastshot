#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod clipboard;
mod config;
mod hotkey;
mod mode_bar;
mod overlay;
mod pin;
mod storage;
mod targets;
mod toast;
mod tray;
mod ui;

use crate::{
    config::Config,
    hotkey::Registration,
    overlay::Overlay,
    pin::Pins,
    toast::{Last, Toast},
    tray::{Command as MenuCommand, Tray},
    ui::Window,
};
use std::{
    env, io,
    path::PathBuf,
    process::Command,
    ptr::{null, null_mut},
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::DwmFlush,
        System::{Com::*, Threading::CreateMutexW},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

struct Instance(HANDLE);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

fn main() {
    if let Err(err) = run() {
        unsafe {
            MessageBoxW(
                null_mut(),
                ui::wide(err.to_string()).as_ptr(),
                w!("fastshot"),
                MB_ICONERROR | MB_OK,
            );
        }
    }
}

fn forward_capture() -> io::Result<()> {
    // El primer proceso puede haber creado el mutex y estar preparando la ventana.
    for _ in 0..40 {
        unsafe {
            let hwnd = FindWindowW(ui::CONTROL, null());
            if !hwnd.is_null() {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                AllowSetForegroundWindow(pid);
                return ui::check(
                    PostMessageW(hwnd, ui::CAPTURE, 0, 0),
                    "Enviar solicitud de captura",
                );
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
    Err(io::Error::other(
        "La otra instancia de fastshot no responde.",
    ))
}

fn run() -> io::Result<()> {
    let capture = env::args_os().skip(1).any(|a| a == "--capture");
    let _instance = unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0
            && AreDpiAwarenessContextsEqual(
                GetThreadDpiAwarenessContext(),
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            ) == 0
        {
            return Err(io::Error::other(
                "No se pudo activar el escalado DPI por monitor V2.",
            ));
        }
        let mutex = CreateMutexW(null(), 0, w!("Local\\fastshot-single-instance"));
        if mutex.is_null() {
            return Err(io::Error::last_os_error());
        }
        let existing = GetLastError() == ERROR_ALREADY_EXISTS;
        let instance = Instance(mutex);
        if existing {
            return if capture { forward_capture() } else { Ok(()) };
        }
        instance
    };
    let _com = unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
        Apartment
    };

    let control: Window = Window::new(ui::CONTROL, IDC_ARROW, 0)?;
    let mut app = App::new(control.hwnd)?;
    if capture {
        unsafe {
            ui::check(
                PostMessageW(control.hwnd, ui::CAPTURE, 0, 0),
                "Iniciar captura",
            )?;
        }
    }
    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
            -1 => return Err(io::Error::last_os_error()),
            0 => {
                app.cleanup_on_exit();
                return Ok(());
            }
            _ => {}
        }
        if let Err(err) = app.handle(&msg) {
            app.overlay.cancel();
            app.tray.warn(err);
        }
    }
}

struct App {
    hwnd: HWND,
    tray: Tray,
    overlay: Overlay,
    toast: Toast,
    pins: Pins,
    config: Config,
    hotkey: Option<Registration>,
    last: Option<Last>,
    count: u64,
}

impl App {
    fn new(hwnd: HWND) -> io::Result<Self> {
        storage::cleanup_temp_dir(&storage::temp_dir(), storage::DEFAULT_TEMP_MAX_AGE);
        let tray = Tray::new(hwnd)?;
        let path = config::path()?;
        let config = match Config::load(&path) {
            Ok(value) => value,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let value = Config::default();
                if let Err(err) = value.save(&path) {
                    tray.warn(format!("No se pudo crear config.toml: {err}"));
                }
                value
            }
            Err(e) => {
                tray.warn(format!(
                    "Revisa config.toml. El guardado queda desactivado. {e}"
                ));
                Config {
                    save_to_disk: false,
                    ..Config::default()
                }
            }
        };
        let hotkey = match config
            .hotkey
            .parse()
            .and_then(|key| Registration::new(hwnd, key, None))
        {
            Ok(value) => Some(value),
            Err(e) => {
                tray.warn(e);
                None
            }
        };
        Ok(Self {
            hwnd,
            tray,
            overlay: Overlay::new()?,
            toast: Toast::new()?,
            pins: Pins::new(),
            config,
            hotkey,
            last: None,
            count: 0,
        })
    }

    fn cleanup_on_exit(&self) {
        let active = if self.toast.visible() {
            self.last.as_ref().and_then(Last::file_path)
        } else {
            None
        };
        storage::cleanup_temp_dir_except(
            &storage::temp_dir(),
            storage::DEFAULT_TEMP_MAX_AGE,
            active,
        );
    }

    fn pin_last(&mut self) -> io::Result<()> {
        if let Some(last) = &self.last {
            let (shot, file) = last.to_pin_source()?;
            self.pins.add(shot, file)?;
        }
        Ok(())
    }

    fn start(&mut self) -> io::Result<()> {
        if self.overlay.active() {
            return Ok(());
        }
        if self.toast.visible() {
            self.toast.hide();
            unsafe {
                DwmFlush();
            }
        }
        self.overlay.start()
    }

    fn finish(&mut self, shot: capture::Shot) -> io::Result<()> {
        let copied = match clipboard::copy(self.hwnd, &shot) {
            Ok(()) => true,
            Err(e) => {
                self.tray
                    .warn(format!("No se pudo copiar al portapapeles: {e}"));
                false
            }
        };
        let mut saved = None;
        if self.config.save_to_disk {
            match capture::directory(&self.config.save_dir).and_then(|dir| shot.save(&dir)) {
                Ok(path) => saved = Some(path),
                Err(e) => self.tray.warn(format!("No se pudo guardar el PNG: {e}")),
            }
        }
        self.count += 1;
        let preview = self.toast.show(
            &shot,
            self.count,
            saved.is_some(),
            copied,
            self.config.toast_duration_secs,
        );
        self.last = Some(match saved {
            Some(path) => Last::File(path),
            None => Last::Memory(shot),
        });
        preview
    }

    fn save_config(&mut self, next: Config) -> io::Result<()> {
        let path = config::path()?;
        // No reemplazar ediciones externas o un archivo inválido con los valores de emergencia.
        match Config::load(&path) {
            Ok(disk) if disk != self.config => {
                return Err(io::Error::other(
                    "config.toml cambió. Reinicia fastshot para aplicarlo.",
                ));
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(io::Error::other(format!("Revisa config.toml: {e}")));
            }
            _ => {}
        }
        next.save(&path)?;
        self.config = next;
        Ok(())
    }

    fn command(&mut self, command: MenuCommand) -> io::Result<()> {
        match command {
            MenuCommand::Capture => self.start()?,
            MenuCommand::Open => {
                if let Some(last) = &mut self.last {
                    last.open(&self.config)?;
                }
            }
            MenuCommand::Pin => self.pin_last()?,
            MenuCommand::Folder => toast::open_folder(&self.config, None)?,
            MenuCommand::SetHotkey(name) => {
                let key = name.parse()?;
                if self.hotkey.as_ref().is_some_and(|reg| reg.hotkey == key) {
                    return Ok(());
                }
                let reg = Registration::new(self.hwnd, key, self.hotkey.as_ref())?;
                self.save_config(Config {
                    hotkey: key.to_string(),
                    ..self.config.clone()
                })?;
                self.hotkey = Some(reg);
            }
            MenuCommand::ToggleSave => self.save_config(Config {
                save_to_disk: !self.config.save_to_disk,
                ..self.config.clone()
            })?,
            MenuCommand::Config => {
                let path = config::path()?;
                if !path.try_exists()? {
                    self.config.save(&path)?;
                }
                let root = env::var_os("SystemRoot")
                    .ok_or_else(|| io::Error::other("No se encontró Windows."))?;
                Command::new(PathBuf::from(root).join("System32").join("notepad.exe"))
                    .arg(path)
                    .spawn()?;
            }
            MenuCommand::Exit => unsafe { PostQuitMessage(0) },
        }
        Ok(())
    }

    fn handle(&mut self, msg: &MSG) -> io::Result<()> {
        // Las acciones se ejecutan fuera de WndProc para permitir llamadas
        // reentrantes (menús, cambios de foco y mensajes de pintura síncronos).
        let id = msg.message;
        if msg.hwnd == self.hwnd {
            match id {
                ui::CAPTURE => return self.start(),
                WM_HOTKEY if self.hotkey.as_ref().is_some_and(|r| r.matches(msg.wParam)) => {
                    return self.start();
                }
                ui::CANCEL => return self.command(MenuCommand::Exit),
                ui::RESTORE_TRAY => return self.tray.add(),
                ui::TRAY_EVENT => {
                    match msg.lParam as u32 {
                        WM_LBUTTONUP => self.start()?,
                        WM_RBUTTONUP | WM_CONTEXTMENU => {
                            let active = self.hotkey.as_ref().map(|reg| reg.hotkey);
                            if let Some(cmd) = self.tray.menu(
                                active,
                                self.config.save_to_disk,
                                self.last.is_some(),
                            )? {
                                self.command(cmd)?;
                            }
                        }
                        _ => {}
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        if id == ui::PAINT_FAILED {
            if self.pins.owns(msg.hwnd) {
                self.pins.close(msg.hwnd);
            } else {
                self.toast.hide();
            }
            return Err(io::Error::other("Windows no pudo pintar la ventana."));
        }
        if self.overlay.accepts(msg) {
            if let Some(shot) = self.overlay.handle(msg)? {
                self.finish(shot)?;
            }
            return Ok(());
        }
        if self.pins.accepts(msg) {
            self.pins.handle(msg, &self.config)?;
            return Ok(());
        }
        if msg.hwnd == self.toast.hwnd()
            && matches!(
                id,
                WM_MOUSEMOVE
                    | WM_LBUTTONUP
                    | WM_TIMER
                    | windows_sys::Win32::UI::Controls::WM_MOUSELEAVE
                    | ui::CANCEL
            )
        {
            match self.toast.handle(msg)? {
                Some(toast::Action::Open) => self.command(MenuCommand::Open)?,
                Some(toast::Action::Edit) => {
                    if let Some(last) = &mut self.last {
                        last.edit(&self.config)?;
                    }
                }
                Some(toast::Action::Pin) => self.pin_last()?,
                Some(toast::Action::Folder) => {
                    toast::open_folder(&self.config, self.last.as_ref())?
                }
                None => {}
            }
            return Ok(());
        }
        unsafe {
            TranslateMessage(msg);
            DispatchMessageW(msg);
        }
        Ok(())
    }
}
