//! Popup de modos. Solo invalida su propio HWND al cambiar el estado visual.
use crate::{
    targets::Monitor,
    ui::{self, Frame, Surface, Window},
};
use std::{cell::Cell, io, ptr::null};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE},
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Region,
    Window,
    Screen,
}

impl Mode {
    pub fn from_key(key: WPARAM) -> Option<Self> {
        match key as u16 {
            0x31 | VK_NUMPAD1 => Some(Self::Region),
            0x32 | VK_NUMPAD2 => Some(Self::Window),
            0x33 | VK_NUMPAD3 => Some(Self::Screen),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Select(Mode),
    All,
    Cancel,
}

impl Button {
    fn tip(self) -> &'static str {
        match self {
            Self::Select(Mode::Region) => "Región  ·  1",
            Self::Select(Mode::Window) => "Ventana  ·  2",
            Self::Select(Mode::Screen) => "Pantalla completa  ·  3",
            Self::All => "Todas las pantallas",
            Self::Cancel => "Cancelar  ·  Esc",
        }
    }
}

struct Layout {
    position: RECT,
    dpi: u32,
    buttons: Vec<(Button, RECT)>,
}

impl Layout {
    fn new(monitor: Monitor, multiple: bool) -> Self {
        let Monitor { area, dpi } = monitor;
        let s = |v| ui::scale(v, dpi);
        let mut buttons = Vec::with_capacity(5);
        let mut x = 60;
        for mode in [Mode::Region, Mode::Window, Mode::Screen] {
            buttons.push((Button::Select(mode), ui::rect(s(x), s(7), s(40), s(38))));
            x += 44;
        }
        if multiple {
            buttons.push((Button::All, ui::rect(s(x), s(7), s(62), s(38))));
            x += 66;
        }
        buttons.push((Button::Cancel, ui::rect(s(x + 12), s(7), s(36), s(38))));
        let width = s(x + 55);
        let position = ui::rect(
            area.x + (area.width - width) / 2,
            area.y + s(18),
            width,
            s(52),
        );
        Self {
            position,
            dpi,
            buttons,
        }
    }

    fn hit(&self, p: POINT) -> Option<Button> {
        let local = POINT {
            x: p.x - self.position.left,
            y: p.y - self.position.top,
        };
        self.buttons
            .iter()
            .find(|(_, r)| unsafe { PtInRect(r, local) != 0 })
            .map(|(b, _)| *b)
    }
}

struct BarFrame {
    surface: Surface,
    glyph: Surface,
    layout: Layout,
    mode: Cell<Mode>,
    hovered: Cell<Option<Button>>,
}

impl BarFrame {
    fn new(layout: Layout, mode: Mode) -> io::Result<Self> {
        let r = layout.position;
        let side = ui::scale(28, layout.dpi) * SUPERSAMPLE;
        Ok(Self {
            surface: Surface::new(r.right - r.left, r.bottom - r.top)?,
            glyph: Surface::new(side, side)?,
            layout,
            mode: Cell::new(mode),
            hovered: Cell::new(None),
        })
    }
}

impl Frame for BarFrame {
    fn paint(&self, _: RECT) -> io::Result<HDC> {
        let canvas = &self.surface;
        let r = self.layout.position;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let dpi = self.layout.dpi;
        let s = |v| ui::scale(v, dpi);
        let edge = ui::rgb(64, 72, 82);
        canvas.fill(ui::rect(0, 0, w, h), edge)?;
        canvas.rounded(ui::rect(1, 1, w - 2, h - 2), s(12), ui::PANEL)?;
        self.icon(None, s(26), h / 2, ui::ACCENT, ui::PANEL)?;
        for x in [s(50), w - s(51)] {
            canvas.fill(ui::rect(x, s(13), s(1), s(26)), edge)?;
        }
        for &(button, rect) in &self.layout.buttons {
            let active = button == Button::Select(self.mode.get());
            let over = Some(button) == self.hovered.get();
            let color = match (active, over) {
                (true, true) => Some(ui::rgb(143, 235, 222)),
                (true, false) => Some(ui::ACCENT),
                (false, true) if button == Button::Cancel => Some(ui::rgb(127, 50, 59)),
                (false, true) => Some(ui::rgb(50, 60, 72)),
                _ => None,
            };
            if let Some(c) = color {
                canvas.rounded(rect, s(8), c)?;
            }
            let ink = if active {
                ui::rgb(13, 40, 42)
            } else {
                ui::WHITE
            };
            if button == Button::All {
                canvas.text(rect, "Todas", s(14), ink, true)?;
            } else {
                self.icon(
                    Some(button),
                    (rect.left + rect.right) / 2,
                    h / 2,
                    ink,
                    color.unwrap_or(ui::PANEL),
                )?;
            }
        }
        Ok(canvas.dc())
    }
}

// Suavizar solo los glifos con una pequeña DIB local y reutilizable.
const SUPERSAMPLE: i32 = 3;

impl BarFrame {
    fn icon(
        &self,
        button: Option<Button>,
        cx: i32,
        cy: i32,
        color: COLORREF,
        background: COLORREF,
    ) -> io::Result<()> {
        let side = ui::scale(28, self.layout.dpi);
        let size = side * SUPERSAMPLE;
        let src = &self.glyph;
        src.fill(ui::rect(0, 0, size, size), background)?;
        draw_glyph(
            src,
            button,
            size / 2,
            self.layout.dpi * SUPERSAMPLE as u32,
            color,
        )?;
        unsafe {
            let dc = self.surface.dc();
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
            ui::check(
                StretchBlt(
                    dc,
                    cx - side / 2,
                    cy - side / 2,
                    side,
                    side,
                    src.dc(),
                    0,
                    0,
                    size,
                    size,
                    SRCCOPY,
                ),
                "Presentar icono",
            )
        }
    }
}

fn draw_glyph(
    canvas: &Surface,
    button: Option<Button>,
    center: i32,
    dpi: u32,
    color: COLORREF,
) -> io::Result<()> {
    let (cx, cy) = (center, center);
    let s = |v: i32| ui::scale(v.abs(), dpi) * v.signum();
    canvas.stroke(color, s(2), |dc| {
        let line = |coords: &[(i32, i32)]| {
            let mut points = [POINT::default(); 12];
            let path = points
                .get_mut(..coords.len())
                .ok_or_else(|| io::Error::other("Trazo demasiado largo"))?;
            for (p, &(x, y)) in path.iter_mut().zip(coords) {
                *p = POINT {
                    x: cx + s(x),
                    y: cy + s(y),
                };
            }
            unsafe {
                ui::check(
                    Polyline(dc, path.as_ptr(), path.len() as i32),
                    "Trazar icono",
                )
            }
        };
        let panel = |top, bottom| unsafe {
            ui::check(
                RoundRect(
                    dc,
                    cx - s(10),
                    cy + s(top),
                    cx + s(10),
                    cy + s(bottom),
                    s(4),
                    s(4),
                ),
                "Dibujar icono",
            )
        };
        match button {
            None => {
                line(&[
                    (-11, -5),
                    (-6, -5),
                    (-4, -9),
                    (4, -9),
                    (6, -5),
                    (11, -5),
                    (11, 8),
                    (-11, 8),
                    (-11, -5),
                ])?;
                unsafe {
                    ui::check(
                        Ellipse(dc, cx - s(4), cy - s(3), cx + s(4), cy + s(5)),
                        "Dibujar objetivo",
                    )?;
                }
            }
            Some(Button::Select(Mode::Region)) => {
                for dx in [-1, 1] {
                    for dy in [-1, 1] {
                        line(&[(5 * dx, 8 * dy), (10 * dx, 8 * dy), (10 * dx, 3 * dy)])?;
                    }
                    line(&[(-1, 8 * dx), (1, 8 * dx)])?;
                }
            }
            Some(Button::Select(Mode::Window)) => {
                panel(-9, 9)?;
                line(&[(-9, -3), (9, -3)])?;
                line(&[(-6, -6), (-5, -6)])?;
            }
            Some(Button::Select(Mode::Screen)) => {
                panel(-9, 5)?;
                line(&[(0, 5), (0, 9)])?;
                line(&[(-5, 9), (5, 9)])?;
            }
            Some(Button::Cancel) => {
                line(&[(-6, -6), (6, 6)])?;
                line(&[(6, -6), (-6, 6)])?;
            }
            Some(Button::All) => {}
        }
        Ok(())
    })
}

pub struct ModeBar {
    tip: Window,
    window: Window<BarFrame>,
    monitor: Option<Monitor>,
    pressed: Option<Button>,
}

impl ModeBar {
    pub fn new(owner: HWND) -> io::Result<Self> {
        let style = WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let window = Window::owned(w!("fastshot.ModeBar"), IDC_HAND, style, owner)?;
        let tip = Window::owned(
            w!("fastshot.ModeTip"),
            IDC_ARROW,
            style | WS_EX_TRANSPARENT,
            window.hwnd,
        )?;
        Ok(Self {
            tip,
            window,
            monitor: None,
            pressed: None,
        })
    }

    pub fn owns(&self, hwnd: HWND) -> bool {
        hwnd == self.window.hwnd || hwnd == self.tip.hwnd
    }

    pub fn show(&mut self, monitor: Monitor, multiple: bool, mode: Mode) -> io::Result<()> {
        if self.monitor == Some(monitor) {
            if let Some(frame) = self.window.buffer()
                && frame.mode.replace(mode) != mode
            {
                self.invalidate()?;
            }
            return Ok(());
        }
        self.hide();
        let layout = Layout::new(monitor, multiple);
        let position = layout.position;
        self.window.popup(
            position,
            BarFrame::new(layout, mode)?,
            ui::scale(13, monitor.dpi),
        )?;
        self.monitor = Some(monitor);
        Ok(())
    }

    pub fn hide(&mut self) {
        self.tip.hide();
        self.window.hide();
        self.monitor = None;
        self.pressed = None;
    }

    fn invalidate(&self) -> io::Result<()> {
        unsafe {
            ui::check(
                InvalidateRect(self.window.hwnd, null(), 0),
                "Actualizar barra",
            )
        }
    }

    pub fn handle(&mut self, msg: &MSG) -> io::Result<Option<Button>> {
        let Some(frame) = self.window.buffer() else {
            return Ok(None);
        };
        if msg.hwnd != self.window.hwnd {
            return Ok(None);
        }
        let hit = frame.layout.hit(msg.pt);
        match msg.message {
            WM_MOUSEMOVE | WM_MOUSELEAVE => {
                let next = if msg.message == WM_MOUSELEAVE {
                    None
                } else {
                    hit
                };
                if frame.hovered.replace(next) != next {
                    self.tip.hide();
                    self.invalidate()?;
                    if next.is_some() {
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE | TME_HOVER,
                            hwndTrack: msg.hwnd,
                            dwHoverTime: 280,
                        };
                        unsafe {
                            TrackMouseEvent(&mut track);
                        }
                    }
                }
                if msg.message == WM_MOUSELEAVE {
                    self.pressed = None;
                }
            }
            WM_MOUSEHOVER => {
                if let Some(button) = hit
                    && frame.hovered.get() == hit
                {
                    let layout = &frame.layout;
                    if let Some((_, r)) = layout.buttons.iter().find(|(b, _)| *b == button) {
                        let s = |v| ui::scale(v, layout.dpi);
                        let text = button.tip();
                        let (w, h) = (s(20 + text.chars().count() as i32 * 8), s(30));
                        let surface = Surface::new(w, h)?;
                        let bounds = ui::rect(0, 0, w, h);
                        surface.fill(bounds, ui::rgb(36, 42, 51))?;
                        surface.text(bounds, text, s(13), ui::WHITE, true)?;
                        let center = layout.position.left + (r.left + r.right) / 2;
                        self.tip.popup(
                            ui::rect(center - w / 2, layout.position.bottom + s(7), w, h),
                            surface,
                            s(7),
                        )?;
                    }
                }
            }
            WM_LBUTTONDOWN => {
                self.tip.hide();
                self.pressed = hit;
            }
            WM_LBUTTONUP if self.pressed.take() == hit => return Ok(hit),
            _ => {}
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Region;

    #[test]
    fn mode_keys_and_hover_reuse_the_same_gdi_surfaces() {
        use windows_sys::Win32::System::Threading::{
            GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources,
        };
        let _guard = ui::GDI_TEST.lock().unwrap();
        let monitor = Monitor {
            area: Region {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            dpi: 96,
        };
        let mut frame = BarFrame::new(Layout::new(monitor, true), Mode::default()).unwrap();
        assert_eq!(frame.mode.get(), Mode::Region);
        let bounds = frame.layout.position;
        let dc = frame.paint(bounds).unwrap();
        let objects = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let before = objects();
        for n in 0..20 {
            for (key, mode) in [
                (0x31, Mode::Region),
                (0x32, Mode::Window),
                (0x33, Mode::Screen),
            ] {
                assert_eq!(Mode::from_key(key), Some(mode));
                frame.mode.set(mode);
                frame.hovered.set((n % 2 == 0).then_some(Button::Cancel));
                assert_eq!(frame.paint(bounds).unwrap(), dc);
            }
        }
        assert_eq!(Mode::from_key(VK_ESCAPE as usize), None);
        let row = (bounds.right - bounds.left) as usize;
        let pixels = frame.surface.pixels().unwrap();
        let offset = 4 * (26 * row + 151);
        assert_eq!(&pixels[offset..offset + 3], &[206, 218, 110]);
        assert_eq!(objects(), before);
    }

    #[test]
    fn bar_is_centered_on_negative_monitor_and_all_requires_multiple_displays() {
        let area = Region {
            x: -1366,
            y: -768,
            width: 1366,
            height: 768,
        };
        for dpi in [96, 144, 192] {
            for multiple in [false, true] {
                let layout = Layout::new(Monitor { area, dpi }, multiple);
                let p = layout.position;
                assert!((p.left + p.right - (2 * area.x + area.width)).abs() <= 1);
                assert_eq!(p.top, area.y + ui::scale(18, dpi));
                assert_eq!(
                    layout.buttons.iter().any(|(b, _)| *b == Button::All),
                    multiple
                );
                for (b, r) in &layout.buttons {
                    let hit = layout.hit(POINT {
                        x: p.left + (r.left + r.right) / 2,
                        y: p.top + (r.top + r.bottom) / 2,
                    });
                    assert_eq!(hit, Some(*b));
                }
            }
        }
    }
}
