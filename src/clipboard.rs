use std::{io, ptr, thread, time::Duration};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HGLOBAL, HWND},
    Graphics::Gdi::BITMAPINFOHEADER,
    System::{DataExchange::*, Memory::*, Ole::CF_DIB},
};

use crate::{capture::Shot, ui};

struct Block(HGLOBAL);
impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.0);
        }
    }
}

struct Clipboard;
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn open(owner: HWND) -> io::Result<Clipboard> {
    for delay in [0, 5, 10, 20, 40, 80] {
        if delay > 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        if unsafe { OpenClipboard(owner) } != 0 {
            return Ok(Clipboard);
        }
    }
    Err(io::Error::other(
        "Portapapeles ocupado. No se pudo copiar la captura.",
    ))
}

fn dib(shot: &Shot) -> io::Result<Block> {
    // CF_DIB clásico con altura positiva para lectores que esperan filas invertidas.
    let header = ui::bitmap_info(shot.width, shot.height).bmiHeader;
    let stride = shot.width as usize * 4;
    unsafe {
        let memory = GlobalAlloc(
            GMEM_MOVEABLE,
            size_of::<BITMAPINFOHEADER>() + shot.pixels.len(),
        );
        if memory.is_null() {
            return Err(io::Error::last_os_error());
        }
        let block = Block(memory);
        let ptr = GlobalLock(memory).cast::<BITMAPINFOHEADER>();
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        ptr.write(header);
        let dest = ptr.add(1).cast::<u8>();
        for (i, row) in shot.pixels.rchunks_exact(stride).enumerate() {
            ptr::copy_nonoverlapping(row.as_ptr(), dest.add(i * stride), stride);
        }
        GlobalUnlock(memory);
        Ok(block)
    }
}

pub fn copy(owner: HWND, shot: &Shot) -> io::Result<()> {
    let block = dib(shot)?;
    unsafe {
        let _clipboard = open(owner)?;
        ui::check(EmptyClipboard(), "Vaciar portapapeles")?;
        if SetClipboardData(CF_DIB as u32, block.0).is_null() {
            return Err(io::Error::last_os_error());
        }
        // SetClipboardData transfiere la propiedad del bloque a Windows.
        std::mem::forget(block);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_stores_bottom_row_first_without_opening_clipboard() {
        let shot = Shot {
            width: 1,
            height: 2,
            pixels: vec![3, 2, 1, 0, 9, 8, 7, 0],
        };
        let block = dib(&shot).unwrap();
        unsafe {
            let header = GlobalLock(block.0).cast::<BITMAPINFOHEADER>();
            assert!(!header.is_null());
            let info = header.read();
            let data = header.add(1).cast::<[u8; 8]>().read();
            GlobalUnlock(block.0);
            assert_eq!((info.biWidth, info.biHeight, info.biBitCount), (1, 2, 32));
            assert_eq!(data, [9, 8, 7, 0, 3, 2, 1, 0]);
        }
    }
}
