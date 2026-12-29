//! Ventanas flotantes independientes («Pin to screen») en Win32 GDI nativo.
use std::{
    cell::RefCell,
    io,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

use crate::{
    capture::Shot,
    clipboard,
    config::Config,
    storage, toast,
    ui::{self, PopupMenu, Surface},
};

pub const BORDER_PX: i32 = 2;
pub const MIN_SCALE: f64 = 0.25;
pub const MAX_SCALE: f64 = 4.0;
pub const MIN_OPACITY: u8 = 40;
pub const MAX_OPACITY: u8 = 100;

const MAX_SIDE: i32 = 8192;
const MAX_PIXELS: f64 = 67_108_864.0;
const WHEEL_STEP: f64 = 1.1;
const MK_CONTROL_FLAG: usize = 0x0008;

pub fn clamp_scale(scale: f64) -> f64 {
    if !scale.is_finite() {
        return 1.0;
    }
    scale.clamp(MIN_SCALE, MAX_SCALE)
}

pub fn step_scale(current: f64, wheel_delta: i32) -> f64 {
    let current = clamp_scale(current);
    if wheel_delta == 0 {
        return current;
    }
    let steps = f64::from(wheel_delta) / f64::from(WHEEL_DELTA as i32);
    let next = clamp_scale(current * WHEEL_STEP.powf(steps));
    if (next - 1.0).abs() < 0.015 && (current - 1.0).abs() >= 0.015 {
        1.0
    } else {
        next
    }
}

pub fn scaled_dimensions(orig_w: i32, orig_h: i32, scale: f64) -> (i32, i32) {
    let orig_w = orig_w.max(1);
    let orig_h = orig_h.max(1);
    let scale = clamp_scale(scale);
    let max_w = f64::from(MAX_SIDE) / f64::from(orig_w);
    let max_h = f64::from(MAX_SIDE) / f64::from(orig_h);
    let max_px = (MAX_PIXELS / (f64::from(orig_w) * f64::from(orig_h))).sqrt();
    let effective = scale.min(max_w).min(max_h).min(max_px);
    let w = ((f64::from(orig_w) * effective).round() as i32).clamp(1, MAX_SIDE);
    let h = ((f64::from(orig_h) * effective).round() as i32).clamp(1, MAX_SIDE);
    (w, h)
}

pub fn clamp_opacity(pct: u8) -> u8 {
    pct.clamp(MIN_OPACITY, MAX_OPACITY)
}

pub fn step_opacity(current: u8, wheel_delta: i32) -> u8 {
    let current = clamp_opacity(current);
    if wheel_delta == 0 {
        return current;
    }
    let mut delta_pct = (wheel_delta * 5) / WHEEL_DELTA as i32;
    if delta_pct == 0 {
        delta_pct = wheel_delta.signum();
    }
    clamp_opacity(current.saturating_add_signed(delta_pct.clamp(-60, 60) as i8))
}

pub fn opacity_to_alpha(pct: u8) -> u8 {
    let pct = u32::from(clamp_opacity(pct));
    ((pct * 255 + 50) / 100) as u8
}

fn close_button_rect(total_w: i32, total_h: i32) -> Option<RECT> {
    let inner_w = total_w - BORDER_PX * 2;
    let inner_h = total_h - BORDER_PX * 2;
    if inner_w < 14 || inner_h < 14 {
        return None;
    }
    let margin = if inner_w >= 34 && inner_h >= 34 { 6 } else { 2 };
    let side = (inner_w.min(inner_h) - margin * 2).clamp(10, 24);
    Some(ui::rect(
        total_w - BORDER_PX - margin - side,
        BORDER_PX + margin,
        side,
        side,
    ))
}

struct PinBuffer {
    back: RefCell<Surface>,
}

struct RawWindow(HWND);
impl Drop for RawWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
            DestroyWindow(self.0);
        }
    }
}

enum MenuAction {
    Copy,
    Open,
    Edit,
    Opacity(u8),
    Close,
}

pub struct Pin {
    // `window` debe destruirse antes que `buffer` y `scaled` para desconectar GWLP_USERDATA
    // y destruir el HWND antes de liberar los recursos GDI asociados.
    window: RawWindow,
    buffer: Box<PinBuffer>,
    scaled: Surface,
    shot: Shot,
    file: Option<PathBuf>,
    scale: f64,
    opacity: u8,
    size: SIZE,
    close_rect: Option<RECT>,
    hovered: bool,
    close_hovered: bool,
    pressed_close: bool,
    drag_offset: Option<POINT>,
}

impl Pin {
    fn create(shot: Shot, file: Option<PathBuf>, x: i32, y: i32, scale: f64) -> io::Result<Self> {
        register_class()?;
        let scale = clamp_scale(scale);
        let (scaled, back, size, close_rect) = render_surfaces(&shot, scale, false, false)?;
        let buffer = Box::new(PinBuffer {
            back: RefCell::new(back),
        });
        let hwnd = unsafe {
            let instance = GetModuleHandleW(null());
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                w!("fastshot.Pin"),
                w!("fastshot pin"),
                WS_POPUP,
                x,
                y,
                size.cx,
                size.cy,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            hwnd
        };
        let window = RawWindow(hwnd);
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let prev = SetWindowLongPtrW(
                window.0,
                GWLP_USERDATA,
                std::ptr::from_ref(&*buffer) as isize,
            );
            if prev == 0 && GetLastError() != ERROR_SUCCESS {
                return Err(io::Error::last_os_error());
            }
            ui::check(
                SetLayeredWindowAttributes(window.0, 0, opacity_to_alpha(MAX_OPACITY), LWA_ALPHA),
                "Configurar opacidad de captura fijada",
            )?;
            ui::check(
                SetWindowPos(
                    window.0,
                    HWND_TOPMOST,
                    x,
                    y,
                    size.cx,
                    size.cy,
                    SWP_SHOWWINDOW,
                ),
                "Mostrar captura fijada",
            )?;
            SetForegroundWindow(window.0);
            SetFocus(window.0);
            InvalidateRect(window.0, null(), 0);
            UpdateWindow(window.0);
        }
        Ok(Self {
            window,
            buffer,
            scaled,
            shot,
            file,
            scale,
            opacity: MAX_OPACITY,
            size,
            close_rect,
            hovered: false,
            close_hovered: false,
            pressed_close: false,
            drag_offset: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.window.0
    }

    fn set_opacity(&mut self, pct: u8) -> io::Result<()> {
        let pct = clamp_opacity(pct);
        if pct == self.opacity {
            return Ok(());
        }
        unsafe {
            ui::check(
                SetLayeredWindowAttributes(self.hwnd(), 0, opacity_to_alpha(pct), LWA_ALPHA),
                "Ajustar opacidad",
            )?;
        }
        self.opacity = pct;
        Ok(())
    }

    fn rescale(&mut self, next_scale: f64, anchor_screen: POINT) -> io::Result<()> {
        let next_scale = clamp_scale(next_scale);
        let (next_w, next_h) = scaled_dimensions(self.shot.width, self.shot.height, next_scale);
        let total_w = next_w + BORDER_PX * 2;
        let total_h = next_h + BORDER_PX * 2;
        if (total_w, total_h) == (self.size.cx, self.size.cy) {
            self.scale = next_scale;
            return Ok(());
        }

        let mut win_rect = RECT::default();
        unsafe {
            ui::check(
                GetWindowRect(self.hwnd(), &mut win_rect),
                "Consultar posición de ventana fijada",
            )?;
        }
        let old_w = (win_rect.right - win_rect.left).max(1);
        let old_h = (win_rect.bottom - win_rect.top).max(1);
        let fx = (f64::from(anchor_screen.x - win_rect.left) / f64::from(old_w)).clamp(0.0, 1.0);
        let fy = (f64::from(anchor_screen.y - win_rect.top) / f64::from(old_h)).clamp(0.0, 1.0);
        let new_x = anchor_screen.x - (fx * f64::from(total_w)).round() as i32;
        let new_y = anchor_screen.y - (fy * f64::from(total_h)).round() as i32;

        let new_rect = ui::rect(new_x, new_y, total_w, total_h);
        let mut cursor = POINT::default();
        let hovered = unsafe { GetCursorPos(&mut cursor) != 0 && PtInRect(&new_rect, cursor) != 0 };
        let close_rect = close_button_rect(total_w, total_h);
        let close_hovered = hovered
            && close_rect.is_some_and(|r| {
                let pt = POINT {
                    x: cursor.x - new_x,
                    y: cursor.y - new_y,
                };
                unsafe { PtInRect(&r, pt) != 0 }
            });

        let (scaled, back, size, close_rect) =
            render_surfaces(&self.shot, next_scale, hovered, close_hovered)?;
        {
            let mut slot = self.buffer.back.borrow_mut();
            *slot = back;
        }
        self.scaled = scaled;
        self.scale = next_scale;
        self.size = size;
        self.close_rect = close_rect;
        self.hovered = hovered;
        self.close_hovered = close_hovered;

        unsafe {
            ui::check(
                SetWindowPos(
                    self.hwnd(),
                    HWND_TOPMOST,
                    new_x,
                    new_y,
                    total_w,
                    total_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                ),
                "Redimensionar captura fijada",
            )?;
            if hovered {
                track_leave(self.hwnd());
            }
            InvalidateRect(self.hwnd(), null(), 0);
            UpdateWindow(self.hwnd());
        }
        Ok(())
    }

    fn refresh_hover(&mut self, hovered: bool, close_hovered: bool) -> io::Result<()> {
        if self.hovered == hovered && self.close_hovered == close_hovered {
            return Ok(());
        }
        self.hovered = hovered;
        self.close_hovered = close_hovered;
        let Some(cr) = self.close_rect else {
            return Ok(());
        };
        let dirty = RECT {
            left: (cr.left - 1).max(0),
            top: (cr.top - 1).max(0),
            right: (cr.right + 1).min(self.size.cx),
            bottom: (cr.bottom + 1).min(self.size.cy),
        };
        {
            let back = self.buffer.back.borrow();
            back.copy_from(&self.scaled, dirty)?;
            if self.hovered {
                draw_close(&back, cr, self.close_hovered)?;
            }
        }
        unsafe {
            ui::check(
                InvalidateRect(self.hwnd(), &dirty, 0),
                "Actualizar botón de cierre",
            )?;
        }
        Ok(())
    }

    fn ensure_file(&mut self) -> io::Result<PathBuf> {
        if let Some(path) = &self.file
            && path.is_file()
        {
            return Ok(path.clone());
        }
        let path = self.shot.save(&storage::temp_dir())?;
        self.file = Some(path.clone());
        Ok(path)
    }

    fn show_menu(&self, point: POINT) -> io::Result<Option<MenuAction>> {
        const ID_COPY: usize = 1;
        const ID_OPEN: usize = 2;
        const ID_EDIT: usize = 3;
        const ID_CLOSE: usize = 4;
        const ID_OPACITY_100: usize = 10;
        const ID_OPACITY_80: usize = 11;
        const ID_OPACITY_60: usize = 12;

        let menu = PopupMenu::new()?;
        menu.append(ID_COPY, "Copiar imagen", MF_STRING)?;
        menu.append(ID_OPEN, "Abrir en fastview", MF_STRING)?;
        menu.append(ID_EDIT, "Editar en fastview", MF_STRING)?;

        let opacity_menu = PopupMenu::new()?;
        for (id, pct, label) in [
            (ID_OPACITY_100, 100u8, "100 %"),
            (ID_OPACITY_80, 80u8, "80 %"),
            (ID_OPACITY_60, 60u8, "60 %"),
        ] {
            opacity_menu.append(
                id,
                label,
                if self.opacity == pct {
                    MF_CHECKED
                } else {
                    MF_STRING
                },
            )?;
        }
        menu.append_submenu(opacity_menu, "Opacidad")?;
        menu.append(0, "", MF_SEPARATOR)?;
        menu.append(ID_CLOSE, "Cerrar", MF_STRING)?;

        let cmd = unsafe {
            SetForegroundWindow(self.hwnd());
            let id = TrackPopupMenu(
                menu.0,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                point.x,
                point.y,
                0,
                self.hwnd(),
                null(),
            );
            PostMessageW(self.hwnd(), WM_NULL, 0, 0);
            id
        };
        Ok(match cmd as usize {
            ID_COPY => Some(MenuAction::Copy),
            ID_OPEN => Some(MenuAction::Open),
            ID_EDIT => Some(MenuAction::Edit),
            ID_OPACITY_100 => Some(MenuAction::Opacity(100)),
            ID_OPACITY_80 => Some(MenuAction::Opacity(80)),
            ID_OPACITY_60 => Some(MenuAction::Opacity(60)),
            ID_CLOSE => Some(MenuAction::Close),
            _ => None,
        })
    }
}

pub struct Pins {
    items: Vec<Pin>,
}

impl Pins {
    pub fn new() -> Self {
        Self { items: Vec::new() }
    }

    pub fn owns(&self, hwnd: HWND) -> bool {
        self.items.iter().any(|p| p.hwnd() == hwnd)
    }

    pub fn close(&mut self, hwnd: HWND) {
        self.items.retain(|p| p.hwnd() != hwnd);
    }

    pub fn add(&mut self, shot: Shot, file: Option<PathBuf>) -> io::Result<()> {
        let mut cursor = POINT::default();
        unsafe {
            ui::check(GetCursorPos(&mut cursor), "Localizar puntero")?;
        }
        let (monitor, _) = ui::monitor(cursor)?;
        let work = monitor.rcWork;
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let scale = if shot.width + BORDER_PX * 2 <= work_w && shot.height + BORDER_PX * 2 <= work_h
        {
            1.0
        } else {
            let fw = (work_w - BORDER_PX * 2 - 48).max(32) as f64 / f64::from(shot.width.max(1));
            let fh = (work_h - BORDER_PX * 2 - 48).max(32) as f64 / f64::from(shot.height.max(1));
            clamp_scale(fw.min(fh))
        };
        let (img_w, img_h) = scaled_dimensions(shot.width, shot.height, scale);
        let total_w = img_w + BORDER_PX * 2;
        let total_h = img_h + BORDER_PX * 2;
        let base_x = work.left + (work_w - total_w) / 2;
        let base_y = work.top + (work_h - total_h) / 2;

        let existing: Vec<RECT> = self
            .items
            .iter()
            .filter_map(|p| {
                let mut r = RECT::default();
                unsafe { (GetWindowRect(p.hwnd(), &mut r) != 0).then_some(r) }
            })
            .collect();
        let mut chosen = (base_x, base_y);
        for step in 0..16 {
            let x = (base_x + step * 28).clamp(work.left, (work.right - total_w).max(work.left));
            let y = (base_y + step * 28).clamp(work.top, (work.bottom - total_h).max(work.top));
            if !existing
                .iter()
                .any(|r| (r.left - x).abs() < 12 && (r.top - y).abs() < 12)
            {
                chosen = (x, y);
                break;
            }
        }

        let pin = Pin::create(shot, file, chosen.0, chosen.1, scale)?;
        self.items.push(pin);
        Ok(())
    }

    pub fn accepts(&self, msg: &MSG) -> bool {
        self.owns(msg.hwnd)
            && matches!(
                msg.message,
                WM_MOUSEMOVE
                    | WM_MOUSELEAVE
                    | WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONUP
                    | WM_CONTEXTMENU
                    | WM_MOUSEWHEEL
                    | WM_KEYDOWN
                    | ui::CANCEL
                    | ui::CAPTURE_LOST
            )
    }

    pub fn handle(&mut self, msg: &MSG, config: &Config) -> io::Result<()> {
        let Some(index) = self.items.iter().position(|p| p.hwnd() == msg.hwnd) else {
            return Ok(());
        };
        let hwnd = msg.hwnd;
        match msg.message {
            ui::CANCEL => self.close(hwnd),
            WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => self.close(hwnd),
            ui::CAPTURE_LOST => {
                let pin = &mut self.items[index];
                pin.drag_offset = None;
                pin.pressed_close = false;
            }
            WM_MOUSEMOVE => {
                let pin = &mut self.items[index];
                if let Some(offset) = pin.drag_offset {
                    unsafe {
                        ui::check(
                            SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                msg.pt.x - offset.x,
                                msg.pt.y - offset.y,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            ),
                            "Mover captura fijada",
                        )?;
                    }
                } else {
                    if !pin.hovered {
                        unsafe {
                            track_leave(hwnd);
                        }
                    }
                    let client = screen_to_client(hwnd, msg.pt)?;
                    let in_close = pin
                        .close_rect
                        .is_some_and(|r| unsafe { PtInRect(&r, client) != 0 });
                    pin.refresh_hover(true, in_close)?;
                }
            }
            WM_MOUSELEAVE => {
                let pin = &mut self.items[index];
                pin.pressed_close = false;
                pin.refresh_hover(false, false)?;
            }
            WM_LBUTTONDOWN => {
                let pin = &mut self.items[index];
                unsafe {
                    SetForegroundWindow(hwnd);
                    SetFocus(hwnd);
                }
                let client = screen_to_client(hwnd, msg.pt)?;
                if pin
                    .close_rect
                    .is_some_and(|r| unsafe { PtInRect(&r, client) != 0 })
                {
                    pin.pressed_close = true;
                    unsafe {
                        SetCapture(hwnd);
                    }
                } else {
                    let mut win_rect = RECT::default();
                    unsafe {
                        ui::check(
                            GetWindowRect(hwnd, &mut win_rect),
                            "Leer posición de ventana fijada",
                        )?;
                    }
                    pin.drag_offset = Some(POINT {
                        x: msg.pt.x - win_rect.left,
                        y: msg.pt.y - win_rect.top,
                    });
                    unsafe {
                        SetCapture(hwnd);
                    }
                }
            }
            WM_LBUTTONUP => {
                unsafe {
                    if GetCapture() == hwnd {
                        ReleaseCapture();
                    }
                }
                let pin = &mut self.items[index];
                pin.drag_offset = None;
                if pin.pressed_close {
                    pin.pressed_close = false;
                    let client = screen_to_client(hwnd, msg.pt)?;
                    if pin
                        .close_rect
                        .is_some_and(|r| unsafe { PtInRect(&r, client) != 0 })
                    {
                        self.close(hwnd);
                    }
                }
            }
            WM_MOUSEWHEEL => {
                let delta = ((msg.wParam >> 16) as u16 as i16) as i32;
                let ctrl = (msg.wParam & MK_CONTROL_FLAG) != 0
                    || unsafe { GetKeyState(VK_CONTROL as i32) < 0 };
                let under_cursor = unsafe { WindowFromPoint(msg.pt) };
                let target_index = self
                    .items
                    .iter()
                    .position(|p| p.hwnd() == under_cursor)
                    .unwrap_or(index);
                let pin = &mut self.items[target_index];
                if ctrl {
                    let next = step_opacity(pin.opacity, delta);
                    pin.set_opacity(next)?;
                } else {
                    let next = step_scale(pin.scale, delta);
                    pin.rescale(next, msg.pt)?;
                }
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let point = if msg.message == WM_CONTEXTMENU && msg.lParam == -1 {
                    let mut win_rect = RECT::default();
                    unsafe {
                        ui::check(
                            GetWindowRect(hwnd, &mut win_rect),
                            "Localizar ventana fijada",
                        )?;
                    }
                    POINT {
                        x: (win_rect.left + win_rect.right) / 2,
                        y: (win_rect.top + win_rect.bottom) / 2,
                    }
                } else {
                    msg.pt
                };
                if let Some(action) = self.items[index].show_menu(point)? {
                    match action {
                        MenuAction::Copy => {
                            let pin = &self.items[index];
                            clipboard::copy(hwnd, &pin.shot)?;
                        }
                        MenuAction::Open => {
                            let path = self.items[index].ensure_file()?;
                            toast::launch_path(&path, config, false)?;
                        }
                        MenuAction::Edit => {
                            let path = self.items[index].ensure_file()?;
                            toast::launch_path(&path, config, true)?;
                        }
                        MenuAction::Opacity(pct) => {
                            self.items[index].set_opacity(pct)?;
                        }
                        MenuAction::Close => self.close(hwnd),
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn screen_to_client(hwnd: HWND, mut pt: POINT) -> io::Result<POINT> {
    unsafe {
        ui::check(ScreenToClient(hwnd, &mut pt), "Convertir coordenadas")?;
    }
    Ok(pt)
}

unsafe fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        TrackMouseEvent(&mut track);
    }
}

fn render_surfaces(
    shot: &Shot,
    scale: f64,
    hovered: bool,
    close_hovered: bool,
) -> io::Result<(Surface, Surface, SIZE, Option<RECT>)> {
    let (img_w, img_h) = scaled_dimensions(shot.width, shot.height, scale);
    let total_w = img_w + BORDER_PX * 2;
    let total_h = img_h + BORDER_PX * 2;
    let bounds = ui::rect(0, 0, total_w, total_h);

    let scaled = Surface::new(total_w, total_h)?;
    scaled.fill(bounds, ui::ACCENT)?;
    unsafe {
        SetStretchBltMode(scaled.dc(), HALFTONE);
        SetBrushOrgEx(scaled.dc(), 0, 0, null_mut());
        let rows = StretchDIBits(
            scaled.dc(),
            BORDER_PX,
            BORDER_PX,
            img_w,
            img_h,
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
            return Err(io::Error::other("No se pudo dibujar la captura fijada."));
        }
    }

    let back = Surface::new(total_w, total_h)?;
    back.copy_from(&scaled, bounds)?;
    let close_rect = close_button_rect(total_w, total_h);
    if hovered && let Some(cr) = close_rect {
        draw_close(&back, cr, close_hovered)?;
    }

    Ok((
        scaled,
        back,
        SIZE {
            cx: total_w,
            cy: total_h,
        },
        close_rect,
    ))
}

fn draw_close(surface: &Surface, rect: RECT, active: bool) -> io::Result<()> {
    let side = rect.right - rect.left;
    let bg = if active {
        ui::rgb(165, 52, 62)
    } else {
        ui::PANEL
    };
    surface.rounded(rect, (side / 4).max(3), bg)?;
    let cx = (rect.left + rect.right) / 2;
    let cy = (rect.top + rect.bottom) / 2;
    let arm = (side / 4).max(3);
    surface.stroke(ui::WHITE, if side >= 18 { 2 } else { 1 }, |dc| unsafe {
        for (dx, dy) in [(arm, arm), (arm, -arm)] {
            let pts = [
                POINT {
                    x: cx - dx,
                    y: cy - dy,
                },
                POINT {
                    x: cx + dx,
                    y: cy + dy,
                },
            ];
            ui::check(Polyline(dc, pts.as_ptr(), 2), "Dibujar cierre")?;
        }
        Ok(())
    })
}

fn register_class() -> io::Result<()> {
    unsafe {
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: w!("fastshot.Pin"),
            lpfnWndProc: Some(pin_wnd_proc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS as i32) {
                return Err(err);
            }
        }
        Ok(())
    }
}

unsafe extern "system" fn pin_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let buffer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PinBuffer;
        match msg {
            WM_PAINT if !buffer.is_null() => {
                let mut paint = PAINTSTRUCT::default();
                let dest = BeginPaint(hwnd, &mut paint);
                let r = paint.rcPaint;
                let failed = dest.is_null()
                    || (r.right > r.left
                        && r.bottom > r.top
                        && (*buffer)
                            .back
                            .try_borrow()
                            .map_err(io::Error::other)
                            .and_then(|src| ui::blit(dest, src.dc(), r))
                            .is_err());
                EndPaint(hwnd, &paint);
                if failed {
                    PostMessageW(hwnd, ui::PAINT_FAILED, 0, 0);
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_CLOSE => {
                PostMessageW(hwnd, ui::CANCEL, 0, 0);
                0
            }
            WM_CAPTURECHANGED if !buffer.is_null() => {
                PostMessageW(hwnd, ui::CAPTURE_LOST, 0, 0);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{
        GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources,
    };

    #[test]
    fn scale_and_dimensions_stay_bounded_and_preserve_aspect_ratio() {
        assert_eq!(clamp_scale(0.01), MIN_SCALE);
        assert_eq!(clamp_scale(10.0), MAX_SCALE);
        assert_eq!(clamp_scale(f64::NAN), 1.0);
        assert_eq!(clamp_scale(f64::INFINITY), 1.0);

        let mut s = 1.0;
        for _ in 0..40 {
            s = step_scale(s, WHEEL_DELTA as i32);
        }
        assert_eq!(s, MAX_SCALE);
        for _ in 0..80 {
            s = step_scale(s, -(WHEEL_DELTA as i32));
        }
        assert_eq!(s, MIN_SCALE);

        assert_eq!(scaled_dimensions(200, 100, 0.25), (50, 25));
        assert_eq!(scaled_dimensions(200, 100, 1.0), (200, 100));
        assert_eq!(scaled_dimensions(200, 100, 4.0), (800, 400));

        // Dimensiones grandes se acotan manteniendo la relación de aspecto 4:3.
        let (bw, bh) = scaled_dimensions(4000, 3000, 4.0);
        assert!(bw <= MAX_SIDE && bh <= MAX_SIDE);
        assert!((f64::from(bw) / f64::from(bh) - (4.0 / 3.0)).abs() < 0.01);
    }

    #[test]
    fn opacity_steps_and_alpha_stay_within_bounds() {
        assert_eq!(clamp_opacity(0), MIN_OPACITY);
        assert_eq!(clamp_opacity(255), MAX_OPACITY);
        assert_eq!(opacity_to_alpha(100), 255);
        assert_eq!(opacity_to_alpha(80), 204);
        assert_eq!(opacity_to_alpha(60), 153);
        assert_eq!(opacity_to_alpha(40), 102);

        let mut op = 100u8;
        for _ in 0..30 {
            op = step_opacity(op, -(WHEEL_DELTA as i32));
        }
        assert_eq!(op, MIN_OPACITY);
        for _ in 0..30 {
            op = step_opacity(op, WHEEL_DELTA as i32);
        }
        assert_eq!(op, MAX_OPACITY);
        assert_eq!(step_opacity(60, 30), 61);
        assert_eq!(step_opacity(60, -30), 59);
    }

    #[test]
    fn close_button_scales_gracefully_with_pin_size() {
        let normal = close_button_rect(204, 154).unwrap();
        assert_eq!(normal.right - normal.left, 24);
        assert!(normal.right < 204 - BORDER_PX && normal.top >= BORDER_PX);

        let small = close_button_rect(28, 28).unwrap();
        assert!(small.right <= 28 - BORDER_PX && small.top >= BORDER_PX);
        assert!(close_button_rect(12, 12).is_none());
    }

    #[test]
    fn pin_surfaces_release_all_gdi_objects_via_raii() {
        let _guard = ui::GDI_TEST.lock().unwrap();
        let shot = Shot {
            width: 60,
            height: 40,
            pixels: [180, 90, 40, 0].repeat(60 * 40),
        };
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let render_cycle = || {
            let (_scaled, mut back, size, cr) = render_surfaces(&shot, 1.5, true, true).unwrap();
            let pixels = back.pixels().unwrap();
            assert_eq!(pixels.len(), (size.cx * size.cy * 4) as usize);
            // Borde superior izquierdo debe ser ACCENT (BGR = 206, 218, 110).
            assert_eq!(&pixels[..3], &[206, 218, 110]);
            assert!(cr.is_some());
        };
        render_cycle();
        let before = count();
        for _ in 0..20 {
            render_cycle();
        }
        assert_eq!(count(), before);
    }
}
