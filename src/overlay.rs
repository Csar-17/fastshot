use std::{cell::Cell, io};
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

use crate::{
    capture::{Desktop, Region, Shot},
    mode_bar::{Button, Mode, ModeBar},
    targets::{self, Monitor, Windows},
    ui::{self, Frame, Surface, Window},
};

enum Press {
    Drag(POINT),
    Target(Region),
}

pub struct Overlay {
    // Las ventanas propiedad del overlay se destruyen antes que su dueño.
    bar: ModeBar,
    window: Window<OverlayFrame>,
    mode: Mode,
    press: Option<Press>,
    monitors: Vec<Monitor>,
    windows: Option<Windows>,
}

impl Overlay {
    pub fn new() -> io::Result<Self> {
        let window = Window::new(w!("fastshot.Overlay"), IDC_CROSS, WS_EX_TOPMOST)?;
        Ok(Self {
            bar: ModeBar::new(window.hwnd)?,
            window,
            mode: Mode::Region,
            press: None,
            monitors: Vec::new(),
            windows: None,
        })
    }

    fn hwnd(&self) -> HWND {
        self.window.hwnd
    }

    pub fn active(&self) -> bool {
        self.window.buffer().is_some()
    }

    pub fn accepts(&self, msg: &MSG) -> bool {
        (msg.hwnd == self.hwnd() || self.bar.owns(msg.hwnd))
            && matches!(
                msg.message,
                WM_LBUTTONDOWN
                    | WM_MOUSEMOVE
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_KEYDOWN
                    | WM_SYSKEYDOWN
                    | WM_MOUSELEAVE
                    | WM_MOUSEHOVER
                    | ui::CANCEL
            )
    }

    pub fn start(&mut self) -> io::Result<()> {
        if self.active() {
            return Ok(());
        }
        self.mode = Mode::Region;
        self.monitors = targets::monitors()?;
        let frame = OverlayFrame::new(Desktop::freeze()?)?;
        let area = frame.desktop.area;
        self.window.show(area.bounds(), frame, true)?;
        let mut origin = POINT::default();
        let mut client = RECT::default();
        let mut cursor = POINT::default();
        unsafe {
            ui::check(
                ClientToScreen(self.hwnd(), &mut origin),
                "Comprobar origen del overlay",
            )?;
            ui::check(
                GetClientRect(self.hwnd(), &mut client),
                "Comprobar tamaño del overlay",
            )?;
            ui::check(GetCursorPos(&mut cursor), "Localizar el puntero")?;
        }
        if (origin.x, origin.y, client.right, client.bottom)
            != (area.x, area.y, area.width, area.height)
        {
            return Err(io::Error::other(
                "El escritorio cambió de tamaño o posición. Vuelve a capturar.",
            ));
        }
        self.preview(cursor)
    }

    fn reset(&mut self) -> Option<Desktop> {
        self.bar.hide();
        let frame = self.window.hide();
        unsafe {
            if GetCapture() == self.hwnd() {
                ReleaseCapture();
            }
        }
        self.press = None;
        self.monitors.clear();
        self.windows = None;
        frame.map(|f| f.desktop)
    }

    pub fn cancel(&mut self) {
        self.reset();
    }

    fn finish(&mut self, target: Option<Region>) -> io::Result<Option<Shot>> {
        match (self.reset(), target) {
            (Some(desktop), Some(area)) => desktop.crop(area),
            _ => Ok(None),
        }
    }

    fn change_mode(&mut self, mode: Mode, point: POINT) -> io::Result<()> {
        if self.press.is_some() {
            return Ok(());
        }
        if mode == Mode::Window
            && self.windows.is_none()
            && let Some(frame) = self.window.buffer()
        {
            self.windows = Some(Windows::collect(frame.desktop.area)?);
        }
        self.mode = mode;
        self.preview(point)
    }

    fn target(&self, point: POINT, monitor: Monitor) -> Option<Region> {
        match self.mode {
            Mode::Region => None,
            Mode::Window => self.windows.as_ref()?.at(point),
            Mode::Screen => Some(monitor.area),
        }
    }

    fn preview(&mut self, point: POINT) -> io::Result<()> {
        let Some(monitor) = targets::monitor_at(&self.monitors, point) else {
            return Ok(());
        };
        self.bar.show(monitor, self.monitors.len() > 1, self.mode)?;
        if let Some(frame) = self.window.buffer() {
            let next = self
                .target(point, monitor)
                .map(|area| Selection::highlight(frame.desktop.area, area, monitor.dpi));
            self.invalidate(frame, next)?;
        }
        Ok(())
    }

    fn invalidate(&self, frame: &OverlayFrame, next: Option<Selection>) -> io::Result<()> {
        if let Some(dirty) = frame.update(next) {
            unsafe {
                ui::check(
                    InvalidateRect(self.hwnd(), &dirty, 0),
                    "Invalidar selección",
                )?;
            }
        }
        Ok(())
    }

    fn drag(&self, start: POINT, pointer: POINT) -> io::Result<()> {
        let Some(frame) = self.window.buffer() else {
            return Ok(());
        };
        let Some(monitor) = targets::monitor_at(&self.monitors, pointer) else {
            return Ok(());
        };
        let screen = frame.desktop.area;
        let next = screen.selection(start, pointer).map(|region| {
            Selection::new(screen, region, pointer, monitor.area.bounds(), monitor.dpi)
        });
        self.invalidate(frame, next)
    }

    fn begin(&mut self, point: POINT) -> io::Result<()> {
        let press = if self.mode == Mode::Region {
            Press::Drag(point)
        } else {
            let Some(target) =
                targets::monitor_at(&self.monitors, point).and_then(|m| self.target(point, m))
            else {
                return Ok(());
            };
            Press::Target(target)
        };
        self.bar.hide();
        self.press = Some(press);
        unsafe {
            SetCapture(self.hwnd());
            if GetCapture() != self.hwnd() {
                return Err(io::Error::other("No se pudo retener el puntero."));
            }
        }
        Ok(())
    }

    pub fn handle(&mut self, msg: &MSG) -> io::Result<Option<Shot>> {
        let Some(screen) = self.window.buffer().map(|f| f.desktop.area) else {
            return Ok(None);
        };
        // Tanto las teclas como los clics de la barra usan MSG.pt en píxeles de pantalla.
        match msg.message {
            WM_RBUTTONDOWN | ui::CANCEL => self.cancel(),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if msg.wParam == VK_ESCAPE as usize {
                    self.cancel();
                } else if let Some(mode) = Mode::from_key(msg.wParam) {
                    self.change_mode(mode, msg.pt)?;
                }
            }
            _ if self.bar.owns(msg.hwnd) => match self.bar.handle(msg)? {
                Some(Button::Select(mode)) => self.change_mode(mode, msg.pt)?,
                Some(Button::All) => return self.finish(Some(screen)),
                Some(Button::Cancel) => self.cancel(),
                None => {}
            },
            WM_MOUSEMOVE => match self.press {
                Some(Press::Drag(start)) => self.drag(start, msg.pt)?,
                Some(Press::Target(_)) => {}
                None => self.preview(msg.pt)?,
            },
            WM_LBUTTONDOWN => self.begin(msg.pt)?,
            WM_LBUTTONUP => {
                let area = match self.press.take() {
                    Some(Press::Drag(start)) => screen.selection(start, msg.pt),
                    Some(Press::Target(region)) => Some(region),
                    None => return Ok(None),
                };
                return self.finish(area);
            }
            _ => {}
        }
        Ok(None)
    }
}

/// Ambas regiones están en coordenadas del cliente, idénticas a las de la DIB.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    area: Region,
    label: Region,
    font_height: i32,
}

impl Selection {
    // El rótulo se ancla al objetivo. Mover el ratón dentro de la misma
    // ventana o pantalla no cambia la geometría ni invalida el lienzo.
    fn highlight(screen: Region, region: Region, dpi: u32) -> Self {
        let area = region.relative_to(screen);
        let s = |v| ui::scale(v, dpi);
        let (width, height) = (s(166), s(32));
        let gap = s(12);
        let label = if area.width >= width + 2 * gap && area.height >= height + 2 * gap {
            Region {
                x: area.x + area.width - width - gap,
                y: area.y + area.height - height - gap,
                width,
                height,
            }
        } else {
            Region {
                width: 0,
                height: 0,
                ..area
            }
        };
        Self {
            area,
            label,
            font_height: s(15),
        }
    }

    fn new(screen: Region, region: Region, pointer: POINT, limits: RECT, dpi: u32) -> Self {
        // El escalado solo afecta a la etiqueta, nunca a la selección.
        let scale = |v| ui::scale(v, dpi);
        let (width, height) = (scale(166), scale(32));
        let x = (pointer.x + scale(14)).clamp(limits.left, (limits.right - width).max(limits.left));
        let y = if pointer.y + height + scale(18) < limits.bottom {
            pointer.y + scale(18)
        } else {
            (pointer.y - height - scale(12)).max(limits.top)
        };
        Self {
            area: region.relative_to(screen),
            label: Region {
                x,
                y,
                width,
                height,
            }
            .relative_to(screen),
            font_height: scale(15),
        }
    }

    fn bounds(self) -> RECT {
        union(self.area.bounds(), self.label.bounds())
    }
}

fn union(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn intersection(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

struct OverlayFrame {
    desktop: Desktop,
    dark: Surface,
    back: Surface,
    selection: Cell<Option<Selection>>,
}

impl OverlayFrame {
    fn new(desktop: Desktop) -> io::Result<Self> {
        let Region { width, height, .. } = desktop.area;
        let dark = Surface::new(width, height)?;
        let back = Surface::new(width, height)?;
        dim(&desktop.surface, &dark, ui::rect(0, 0, width, height))?;
        Ok(Self {
            desktop,
            dark,
            back,
            selection: Cell::new(None),
        })
    }

    /// Windows acumula las invalidaciones sucesivas. El siguiente WM_PAINT
    /// usa la geometría más reciente aunque se hayan omitido posiciones.
    fn update(&self, next: Option<Selection>) -> Option<RECT> {
        let old = self.selection.replace(next);
        if old == next {
            return None;
        }
        let bounds = match (old, next) {
            (Some(a), Some(b)) => union(a.bounds(), b.bounds()),
            (Some(s), None) | (None, Some(s)) => s.bounds(),
            (None, None) => return None,
        };
        let screen = self.desktop.area;
        const MARGIN: i32 = 12;
        Some(RECT {
            left: (bounds.left - MARGIN).max(0),
            top: (bounds.top - MARGIN).max(0),
            right: (bounds.right + MARGIN).min(screen.width),
            bottom: (bounds.bottom + MARGIN).min(screen.height),
        })
    }

    fn compose(&self, dirty: RECT, selection: Selection) -> io::Result<()> {
        let area = selection.area.bounds();
        if let Some(bright) = intersection(dirty, area) {
            // Solo las franjas exteriores necesitan fondo oscuro. Así no se
            // copia dos veces el interior al seleccionar casi todo el monitor.
            for strip in [
                RECT {
                    bottom: bright.top,
                    ..dirty
                },
                RECT {
                    top: bright.bottom,
                    ..dirty
                },
                RECT {
                    left: dirty.left,
                    right: bright.left,
                    ..bright
                },
                RECT {
                    left: bright.right,
                    right: dirty.right,
                    ..bright
                },
            ] {
                self.back.copy_from(&self.dark, strip)?;
            }
            self.back.copy_from(&self.desktop.surface, bright)?;
            self.back.frame(area, ui::ACCENT)?;
        } else {
            self.back.copy_from(&self.dark, dirty)?;
        }
        let label = selection.label.bounds();
        if intersection(dirty, label).is_some() {
            self.back.fill(label, ui::PANEL)?;
            let Region { width, height, .. } = selection.area;
            self.back.text(
                label,
                &format!("{width} × {height} px"),
                selection.font_height,
                ui::WHITE,
                true,
            )?;
        }
        Ok(())
    }
}

impl Frame for OverlayFrame {
    fn paint(&self, dirty: RECT) -> io::Result<HDC> {
        match self.selection.get() {
            Some(selection) => self
                .back
                .clipped(dirty, || self.compose(dirty, selection))?,
            None => self.back.copy_from(&self.dark, dirty)?,
        }
        Ok(self.back.dc())
    }
}

fn dim(source: &Surface, frame: &Surface, r: RECT) -> io::Result<()> {
    let (x, y, w, h) = (r.left, r.top, r.right - r.left, r.bottom - r.top);
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 132,
        AlphaFormat: 0,
    };
    unsafe {
        ui::check(PatBlt(frame.dc(), x, y, w, h, BLACKNESS), "Preparar fondo")?;
        ui::check(
            AlphaBlend(frame.dc(), x, y, w, h, source.dc(), x, y, w, h, blend),
            "Oscurecer escritorio",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{
        GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources,
    };

    fn scene() -> OverlayFrame {
        let area = Region {
            x: -640,
            y: -360,
            width: 640,
            height: 360,
        };
        let surface = Surface::new(area.width, area.height).unwrap();
        surface
            .fill(ui::rect(0, 0, 640, 360), ui::rgb(240, 160, 80))
            .unwrap();
        OverlayFrame::new(Desktop { area, surface }).unwrap()
    }

    fn selection(screen: Region, x: i32, y: i32) -> Selection {
        let a = POINT {
            x: screen.x + 64,
            y: screen.y + 48,
        };
        let b = POINT {
            x: screen.x + x,
            y: screen.y + y,
        };
        Selection::new(
            screen,
            screen.selection(a, b).unwrap(),
            b,
            screen.bounds(),
            96,
        )
    }

    #[test]
    fn mixed_dpi_scales_only_label_on_left_monitor() {
        let screen = Region {
            x: -1366,
            y: 0,
            width: 3286,
            height: 1080,
        };
        let pointer = POINT { x: -40, y: 720 };
        let region = screen.selection(POINT { x: 300, y: 20 }, pointer).unwrap();
        for dpi in [96, 144, 192] {
            let s = Selection::new(screen, region, pointer, ui::rect(-1366, 0, 1366, 768), dpi);
            assert_eq!(
                s.area,
                Region {
                    x: 1326,
                    y: 20,
                    width: 340,
                    height: 700
                }
            );
            assert_eq!(s.label.width, ui::scale(166, dpi));
            assert_eq!(s.label.bounds().right, 1366);
            assert!(s.label.bounds().bottom <= 768);
        }
    }

    #[test]
    fn fixed_target_does_not_repaint_until_the_target_changes() {
        let _guard = ui::GDI_TEST.lock().unwrap();
        let frame = scene();
        let screen = frame.desktop.area;
        let handles = (frame.desktop.surface.dc(), frame.dark.dc(), frame.back.dc());
        let window = Region {
            x: -508,
            y: -311,
            width: 324,
            height: 186,
        };
        let next = Selection::highlight(screen, window, 144);
        assert_eq!((next.area.x, next.area.y), (132, 49));
        assert!(frame.update(Some(next)).is_some());
        for _ in 0..1000 {
            assert!(
                frame
                    .update(Some(Selection::highlight(screen, window, 144)))
                    .is_none()
            );
        }
        let display = Selection::highlight(screen, screen, 144);
        let dirty = frame.update(Some(display)).unwrap();
        frame.paint(dirty).unwrap();
        let clear = frame.update(None).unwrap();
        frame.paint(clear).unwrap();
        assert_eq!(
            handles,
            (frame.desktop.surface.dc(), frame.dark.dc(), frame.back.dc())
        );
        let shot = frame.desktop.crop(window).unwrap().unwrap();
        assert_eq!((shot.width, shot.height), (window.width, window.height));
        assert!(
            shot.pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3] == [80, 160, 240])
        );
    }

    #[test]
    fn dirty_union_covers_both_labels_and_clears_small_selection() {
        let _guard = ui::GDI_TEST.lock().unwrap();
        let frame = scene();
        let a = selection(frame.desktop.area, 250, 200);
        let b = selection(frame.desktop.area, 24, 16);
        let coords = |r: RECT| (r.left, r.top, r.right, r.bottom);
        assert_eq!(coords(frame.update(Some(a)).unwrap()), (52, 36, 442, 262));
        assert!(frame.update(Some(a)).is_none());
        assert_eq!(coords(frame.update(Some(b)).unwrap()), (12, 4, 442, 262));
        assert_eq!(coords(frame.update(None).unwrap()), (12, 4, 216, 78));
        assert!(frame.update(None).is_none());
        let edge = selection(frame.desktop.area, 639, 359);
        assert_eq!(
            coords(frame.update(Some(edge)).unwrap()),
            (52, 36, 640, 360)
        );
    }

    #[test]
    fn coalesced_moves_and_partial_repaint_match_full_composition() {
        let _guard = ui::GDI_TEST.lock().unwrap();
        let mut frame = scene();
        let screen = frame.desktop.area;
        let full = ui::rect(0, 0, 640, 360);
        frame.paint(full).unwrap();
        let old = selection(screen, 480, 310);
        let first = frame.update(Some(old)).unwrap();
        frame.paint(first).unwrap();
        let a = frame.update(Some(selection(screen, 20, 12))).unwrap();
        let b = frame.update(Some(selection(screen, 300, 160))).unwrap();
        frame.paint(union(a, b)).unwrap();
        let partial = frame.back.pixels().unwrap().to_vec();
        frame.paint(full).unwrap();
        assert!(frame.back.pixels().unwrap() == partial);
        // Una franja vertical cruza el borde y la etiqueta. El resto debe
        // conservar su valor testigo incluso al dibujar texto parcialmente.
        frame.back.fill(full, ui::rgb(1, 2, 3)).unwrap();
        let strip = ui::rect(298, 0, 84, 360);
        frame.paint(strip).unwrap();
        let painted = frame.back.pixels().unwrap();
        for (y, line) in painted.as_chunks::<{ 640 * 4 }>().0.iter().enumerate() {
            let expected = &partial[y * 640 * 4..][..640 * 4];
            let (left, right) = (strip.left as usize * 4, strip.right as usize * 4);
            assert!(line[left..right] == expected[left..right], "fila {y}");
            for part in [&line[..left], &line[right..]] {
                assert!(
                    part.as_chunks::<4>()
                        .0
                        .iter()
                        .all(|px| px[..3] == [3, 2, 1])
                );
            }
        }
        frame.paint(full).unwrap();
        let dirty = frame.update(None).unwrap();
        frame.paint(dirty).unwrap();
        assert!(frame.back.pixels().unwrap() == frame.dark.pixels().unwrap());
    }

    #[test]
    fn repeated_gdi_drawing_releases_objects_without_changing_source() {
        let _guard = ui::GDI_TEST.lock().unwrap();
        let draw = || {
            let mut frame = scene();
            let s = selection(frame.desktop.area, 260, 160);
            let dirty = frame.update(Some(s)).unwrap();
            frame.paint(dirty).unwrap();
            let pixel = |x: usize, y: usize| (y * 640 + x) * 4;
            let data = frame.back.pixels().unwrap();
            assert!(data[pixel(55, 50)] < 80);
            assert_eq!(&data[pixel(64, 48)..][..3], &[206, 218, 110]);
            assert_eq!(&data[pixel(65, 49)..][..3], &[80, 160, 240]);
            assert_eq!(
                &frame.desktop.surface.pixels().unwrap()[..3],
                &[80, 160, 240]
            );
        };
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        draw();
        let before = count();
        for _ in 0..20 {
            draw();
        }
        assert_eq!(count(), before);
    }
}
