use crate::{
    hotkey::{Hotkey, PRESETS},
    ui::{self, wide},
};
use std::{io, ptr::null};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub enum Command {
    Capture,
    Open,
    Folder,
    SetHotkey(&'static str),
    ToggleSave,
    Config,
    Exit,
}

pub struct Tray(HWND);

fn copy_text(dest: &mut [u16], text: &str) {
    for (out, ch) in dest.iter_mut().zip(text.encode_utf16()) {
        *out = ch;
    }
    if let Some(last) = dest.last_mut() {
        *last = 0;
    }
}

impl Tray {
    pub fn new(hwnd: HWND) -> io::Result<Self> {
        let tray = Self(hwnd);
        tray.add()?;
        Ok(tray)
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.0,
            uID: 1,
            ..Default::default()
        }
    }

    pub fn add(&self) -> io::Result<()> {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = ui::TRAY;
        copy_text(&mut data.szTip, "fastshot · Capturar región");
        unsafe {
            // LoadIconW devuelve un recurso compartido, administrado por Windows.
            data.hIcon = LoadIconW(GetModuleHandleW(null()), 1usize as _);
            if data.hIcon.is_null() {
                return Err(io::Error::last_os_error());
            }
            ui::check(Shell_NotifyIconW(NIM_ADD, &data), "Crear icono de bandeja")
        }
    }

    pub fn warn(&self, error: impl std::fmt::Display) {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_WARNING | NIIF_NOSOUND;
        copy_text(&mut data.szInfoTitle, "fastshot");
        copy_text(&mut data.szInfo, &error.to_string());
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    pub fn menu(
        &self,
        current: Option<Hotkey>,
        save: bool,
        has_last: bool,
    ) -> io::Result<Option<Command>> {
        let menu = Menu::new()?;
        let key = current.map_or_else(|| "Sin atajo".into(), |v| v.to_string());
        menu.append(1, &format!("Capturar región\t{key}"), MF_STRING)?;
        menu.append(
            2,
            "Abrir última captura en fastview",
            if has_last { MF_ENABLED } else { MF_GRAYED },
        )?;
        menu.append(3, "Abrir carpeta de capturas", MF_STRING)?;
        menu.append(0, "", MF_SEPARATOR)?;
        let keys = Menu::new()?;
        for (i, preset) in PRESETS.iter().enumerate() {
            let label = if *preset == "PrintScreen" {
                "Impr Pant"
            } else {
                preset
            };
            keys.append(
                10 + i,
                label,
                if *preset == key {
                    MF_CHECKED
                } else {
                    MF_STRING
                },
            )?;
        }
        menu.append(keys.0 as usize, "Atajo global", MF_POPUP)?;
        std::mem::forget(keys); // El menú raíz destruye los submenús incorporados.
        menu.append(
            4,
            "Guardar copia en disco",
            if save { MF_CHECKED } else { MF_STRING },
        )?;
        menu.append(5, "Abrir configuración (config.toml)", MF_STRING)?;
        menu.append(0, "", MF_SEPARATOR)?;
        menu.append(6, "Salir", MF_STRING)?;
        let mut point = POINT::default();
        let cmd = unsafe {
            ui::check(GetCursorPos(&mut point), "Localizar la bandeja")?;
            SetMenuDefaultItem(menu.0, 1, 0);
            SetForegroundWindow(self.0);
            let id = TrackPopupMenu(
                menu.0,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RIGHTALIGN,
                point.x,
                point.y,
                0,
                self.0,
                null(),
            );
            PostMessageW(self.0, WM_NULL, 0, 0);
            id
        };
        Ok(match cmd {
            1 => Some(Command::Capture),
            2 => Some(Command::Open),
            3 => Some(Command::Folder),
            4 => Some(Command::ToggleSave),
            5 => Some(Command::Config),
            6 => Some(Command::Exit),
            10.. => PRESETS
                .get(cmd as usize - 10)
                .copied()
                .map(Command::SetHotkey),
            _ => None,
        })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }
}

struct Menu(HMENU);
impl Menu {
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn append(&self, id: usize, text: &str, flags: MENU_ITEM_FLAGS) -> io::Result<()> {
        unsafe {
            ui::check(
                AppendMenuW(self.0, flags, id, wide(text).as_ptr()),
                "Preparar menú",
            )
        }
    }
}
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
