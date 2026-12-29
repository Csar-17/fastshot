//! Recursos Win32 del hilo de interfaz. WM_PAINT solo accede al fotograma
//! de su propia ventana, sin tomar prestado el estado mutable de App.
use std::{
    cell::RefCell,
    ffi::{OsStr, c_void},
    io,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

pub const CAPTURE: u32 = WM_APP + 1;
pub const CANCEL: u32 = WM_APP + 2;
pub const TRAY: u32 = WM_APP + 3;
pub const RESTORE_TRAY: u32 = WM_APP + 4;
pub const PAINT_FAILED: u32 = WM_APP + 5;
pub const TRAY_EVENT: u32 = WM_APP + 6;
pub const CAPTURE_LOST: u32 = WM_APP + 7;
pub const CONTROL: PCWSTR = w!("fastshot.Control.v1");
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
// GetGuiResources cuenta todo el proceso, incluso si las pruebas usan hilos distintos.
#[cfg(test)]
pub static GDI_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub const ACCENT: COLORREF = rgb(110, 218, 206);
pub const PANEL: COLORREF = rgb(24, 27, 33);
pub const WHITE: COLORREF = rgb(239, 245, 247);

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

pub fn check(ok: i32, action: &str) -> io::Result<()> {
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{action}: {}",
            io::Error::last_os_error()
        )))
    }
}

pub fn rect(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

pub fn scale(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}

pub fn monitor(point: POINT) -> io::Result<(MONITORINFO, u32)> {
    monitor_info(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
}

pub fn monitor_info(monitor: HMONITOR) -> io::Result<(MONITORINFO, u32)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut x, mut y) = (96, 96);
    unsafe {
        check(GetMonitorInfoW(monitor, &mut info), "Obtener monitor")?;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) < 0 {
            x = 96;
        }
    }
    Ok((info, x))
}

pub struct Screen(pub HDC);
impl Screen {
    pub fn get() -> io::Result<Self> {
        let dc = unsafe { GetDC(null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(dc))
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(null_mut(), self.0);
        }
    }
}

struct OwnedObject(HGDIOBJ);
impl OwnedObject {
    fn font(height: i32) -> io::Result<Self> {
        unsafe {
            Self::new(CreateFontW(
                -height,
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                w!("Segoe UI"),
            ))
        }
    }

    fn new(handle: HGDIOBJ) -> io::Result<Self> {
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }
}
impl Drop for OwnedObject {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}

struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.0);
        }
    }
}

struct Selected {
    dc: HDC,
    old: HGDIOBJ,
}
impl Selected {
    fn new(dc: HDC, object: &OwnedObject) -> io::Result<Self> {
        Self::select(dc, object.0)
    }
    fn select(dc: HDC, object: HGDIOBJ) -> io::Result<Self> {
        let old = unsafe { SelectObject(dc, object) };
        if old.is_null() || old as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { dc, old })
    }
}
impl Drop for Selected {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
        }
    }
}

pub fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub(crate) fn blit(dest: HDC, source: HDC, r: RECT) -> io::Result<()> {
    let (x, y) = (r.left, r.top);
    if r.right <= x || r.bottom <= y {
        return Ok(());
    }
    unsafe {
        check(
            BitBlt(dest, x, y, r.right - x, r.bottom - y, source, x, y, SRCCOPY),
            "Copiar región",
        )
    }
}

pub struct Surface {
    // Rust destruye los campos en este orden: restaurar, liberar DC y bitmap.
    _selection: Selected,
    dc: MemoryDc,
    _bitmap: OwnedObject,
    pixels: *mut c_void,
    len: usize,
    font: RefCell<Option<(i32, OwnedObject)>>,
}

impl Surface {
    pub fn new(width: i32, height: i32) -> io::Result<Self> {
        let size = i64::from(width) * i64::from(height);
        if width <= 0 || height <= 0 || size > i32::MAX as i64 / 4 {
            return Err(io::Error::other("Dimensiones GDI no válidas."));
        }
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let dc = MemoryDc(dc);
            let mut pixels = null_mut();
            let bitmap = OwnedObject::new(CreateDIBSection(
                dc.0,
                &bitmap_info(width, -height),
                DIB_RGB_COLORS,
                &mut pixels,
                null_mut(),
                0,
            ))?;
            if pixels.is_null() {
                return Err(io::Error::other("GDI no asignó el mapa de bits."));
            }
            let selection = Selected::new(dc.0, &bitmap)?;
            Ok(Self {
                _selection: selection,
                dc,
                _bitmap: bitmap,
                pixels,
                len: size as usize * 4,
                font: RefCell::new(None),
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc.0
    }

    pub fn copy_from(&self, source: &Surface, r: RECT) -> io::Result<()> {
        blit(self.dc(), source.dc(), r)
    }

    /// La región de BeginPaint solo se aplica al DC de destino. El DC de
    /// memoria necesita su propio recorte para el marco y el texto.
    pub fn clipped(&self, r: RECT, draw: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        struct Saved(HDC, i32);
        impl Drop for Saved {
            fn drop(&mut self) {
                unsafe {
                    RestoreDC(self.0, self.1);
                }
            }
        }
        unsafe {
            let index = SaveDC(self.dc());
            check(index, "Guardar estado GDI")?;
            let _saved = Saved(self.dc(), index);
            check(
                IntersectClipRect(self.dc(), r.left, r.top, r.right, r.bottom),
                "Limitar repintado",
            )?;
            draw()
        }
    }

    pub fn pixels(&mut self) -> io::Result<&[u8]> {
        // La sección DIB de 32 bits no tiene relleno entre filas. Esperar todas
        // las operaciones GDI del hilo antes de acceder a la memoria de la CPU.
        unsafe {
            check(GdiFlush(), "Sincronizar GDI")?;
            Ok(std::slice::from_raw_parts(self.pixels.cast(), self.len))
        }
    }

    pub fn fill(&self, area: RECT, color: COLORREF) -> io::Result<()> {
        // DC_BRUSH lo administra Windows. Solo se cambia el color del DC.
        unsafe {
            SetDCBrushColor(self.dc(), color);
            check(
                FillRect(self.dc(), &area, GetStockObject(DC_BRUSH)),
                "Pintar fondo",
            )
        }
    }

    pub fn frame(&self, area: RECT, color: COLORREF) -> io::Result<()> {
        unsafe {
            SetDCBrushColor(self.dc(), color);
            check(
                FrameRect(self.dc(), &area, GetStockObject(DC_BRUSH)),
                "Dibujar marco",
            )
        }
    }

    pub fn rounded(&self, r: RECT, radius: i32, color: COLORREF) -> io::Result<()> {
        unsafe {
            let dc = self.dc();
            let _pen = Selected::select(dc, GetStockObject(NULL_PEN))?;
            let _brush = Selected::select(dc, GetStockObject(DC_BRUSH))?;
            SetDCBrushColor(dc, color);
            check(
                RoundRect(
                    dc,
                    r.left,
                    r.top,
                    r.right + 1,
                    r.bottom + 1,
                    radius * 2,
                    radius * 2,
                ),
                "Dibujar botón",
            )
        }
    }

    pub fn stroke(
        &self,
        color: COLORREF,
        width: i32,
        draw: impl FnOnce(HDC) -> io::Result<()>,
    ) -> io::Result<()> {
        unsafe {
            let pen = OwnedObject::new(CreatePen(PS_SOLID, width, color))?;
            let _pen = Selected::new(self.dc(), &pen)?;
            let _brush = Selected::select(self.dc(), GetStockObject(NULL_BRUSH))?;
            draw(self.dc())
        }
    }

    pub fn text(
        &self,
        mut area: RECT,
        text: &str,
        height: i32,
        color: COLORREF,
        centered: bool,
    ) -> io::Result<()> {
        unsafe {
            let mut cache = self.font.try_borrow_mut().map_err(io::Error::other)?;
            let font = match cache.as_ref() {
                Some((size, font)) if *size == height => font,
                _ => &cache.insert((height, OwnedObject::font(height)?)).1,
            };
            let _selection = Selected::new(self.dc(), font)?;
            SetBkMode(self.dc(), TRANSPARENT as i32);
            SetTextColor(self.dc(), color);
            let flags = DT_SINGLELINE
                | DT_VCENTER
                | DT_NOPREFIX
                | DT_END_ELLIPSIS
                | if centered { DT_CENTER } else { DT_LEFT };
            check(
                DrawTextW(self.dc(), wide(text).as_ptr(), -1, &mut area, flags),
                "Dibujar texto",
            )
        }
    }
}

/// El toast ya está compuesto. El overlay compone al recibir WM_PAINT.
pub trait Frame {
    fn paint(&self, dirty: RECT) -> io::Result<HDC>;
}

impl Frame for Surface {
    fn paint(&self, _: RECT) -> io::Result<HDC> {
        Ok(self.dc())
    }
}

pub struct Window<T: Frame = Surface> {
    pub hwnd: HWND,
    buffer: Option<Box<T>>,
}

impl<T: Frame> Window<T> {
    pub fn new(class: PCWSTR, cursor: PCWSTR, style: WINDOW_EX_STYLE) -> io::Result<Self> {
        Self::owned(class, cursor, style, null_mut())
    }

    pub fn owned(
        class: PCWSTR,
        cursor: PCWSTR,
        style: WINDOW_EX_STYLE,
        owner: HWND,
    ) -> io::Result<Self> {
        unsafe {
            TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                hInstance: instance,
                lpszClassName: class,
                lpfnWndProc: Some(wnd_proc::<T>),
                hCursor: LoadCursorW(null_mut(), cursor),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                return Err(io::Error::last_os_error());
            }
            let hwnd = CreateWindowExW(
                style | WS_EX_TOOLWINDOW,
                class,
                w!("fastshot"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                owner,
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { hwnd, buffer: None })
        }
    }

    pub fn show(&mut self, area: RECT, buffer: T, activate: bool) -> io::Result<()> {
        self.present(area, buffer, activate, true)
    }

    pub fn popup(&mut self, area: RECT, buffer: T, radius: i32) -> io::Result<()> {
        self.hide();
        unsafe {
            let mask = OwnedObject::new(CreateRoundRectRgn(
                0,
                0,
                area.right - area.left + 1,
                area.bottom - area.top + 1,
                2 * radius,
                2 * radius,
            ))?;
            check(SetWindowRgn(self.hwnd, mask.0, 0), "Redondear ventana")?;
            // SetWindowRgn asume la propiedad de la región si tiene éxito.
            std::mem::forget(mask);
        }
        self.present(area, buffer, false, false)
    }

    fn present(
        &mut self,
        area: RECT,
        buffer: T,
        activate: bool,
        immediate: bool,
    ) -> io::Result<()> {
        self.hide();
        let frame = self.buffer.insert(Box::new(buffer));
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let previous = SetWindowLongPtrW(
                self.hwnd,
                GWLP_USERDATA,
                std::ptr::from_ref(&**frame) as isize,
            );
            if previous == 0 && GetLastError() != ERROR_SUCCESS {
                let error = io::Error::last_os_error();
                self.buffer = None;
                return Err(error);
            }
            let flags = SWP_SHOWWINDOW | if activate { 0 } else { SWP_NOACTIVATE };
            if SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                flags,
            ) == 0
            {
                let err = io::Error::last_os_error();
                self.hide();
                return Err(err);
            }
            if activate {
                SetForegroundWindow(self.hwnd);
            }
            InvalidateRect(self.hwnd, null(), 0);
            if immediate {
                UpdateWindow(self.hwnd);
            }
        }
        Ok(())
    }

    pub fn buffer(&self) -> Option<&T> {
        self.buffer.as_deref()
    }

    pub fn hide(&mut self) -> Option<Box<T>> {
        if self.buffer.is_some() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.buffer.take()
    }
}
impl<T: Frame> Drop for Window<T> {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn wnd_proc<T: Frame>(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        // La clase usa siempre el mismo T. El Box no se mueve durante la
        // presentación y hide desconecta el puntero antes de liberar los DC.
        let frame = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const T;
        match msg {
            WM_PAINT if !frame.is_null() => {
                let mut paint = PAINTSTRUCT::default();
                let dest = BeginPaint(hwnd, &mut paint);
                let r = paint.rcPaint;
                let failed = dest.is_null()
                    || (r.right > r.left
                        && r.bottom > r.top
                        && (*frame)
                            .paint(r)
                            .and_then(|src| blit(dest, src, r))
                            .is_err());
                EndPaint(hwnd, &paint);
                if failed {
                    PostMessageW(hwnd, PAINT_FAILED, 0, 0);
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_MOUSEACTIVATE
                if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE != 0 =>
            {
                MA_NOACTIVATE as LRESULT
            }
            WM_KILLFOCUS
                if wp != 0
                    && GetAncestor(wp as HWND, GA_ROOTOWNER) == GetAncestor(hwnd, GA_ROOTOWNER) =>
            {
                0
            }
            TRAY => {
                PostMessageW(hwnd, TRAY_EVENT, wp, lp);
                0
            }
            WM_CLOSE => {
                PostMessageW(hwnd, CANCEL, 0, 0);
                0
            }
            WM_KILLFOCUS | WM_CAPTURECHANGED | WM_CANCELMODE | WM_DISPLAYCHANGE
                if !frame.is_null() =>
            {
                PostMessageW(hwnd, CANCEL, 0, 0);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ if msg != 0 && TASKBAR_CREATED.get() == Some(&msg) => {
                PostMessageW(hwnd, RESTORE_TRAY, 0, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub struct PopupMenu(pub HMENU);

impl PopupMenu {
    pub fn new() -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    pub fn append(&self, id: usize, text: &str, flags: MENU_ITEM_FLAGS) -> io::Result<()> {
        unsafe {
            check(
                AppendMenuW(self.0, flags, id, wide(text).as_ptr()),
                "Preparar menú",
            )
        }
    }

    pub fn append_submenu(&self, submenu: PopupMenu, text: &str) -> io::Result<()> {
        self.append(submenu.0 as usize, text, MF_POPUP)?;
        // El menú raíz destruye los submenús incorporados.
        std::mem::forget(submenu);
        Ok(())
    }
}

impl Drop for PopupMenu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
