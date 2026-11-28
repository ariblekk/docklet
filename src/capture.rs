use std::path::Path;

// --------------------------------------------------------------- screenshot

/// WebView2 never answers WM_PRINT, so PW_RENDERFULLCONTENT (ask DWM for the
/// composited frame) is the only PrintWindow flavour that returns content.
#[cfg(windows)]
fn capture(window: &tauri::WebviewWindow, path: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetWindowDC, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    // windows-sys files the printing entry points under Xps, odd but harmless
    use windows_sys::Win32::Storage::Xps::PrintWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

    const PW_RENDERFULLCONTENT: u32 = 2;

    let hwnd: HWND = window.hwnd().map_err(|e| e.to_string())?.0 as *mut _;
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return Err("GetWindowRect failed".into());
    }
    let (w, h) = ((rect.right - rect.left).max(1), (rect.bottom - rect.top).max(1));

    unsafe {
        let screen = GetWindowDC(hwnd);
        if screen.is_null() {
            return Err("GetWindowDC failed".into());
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        if PrintWindow(hwnd, mem, PW_RENDERFULLCONTENT) == 0 {
            eprintln!("PrintWindow refused the window; the picture may be blank");
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down rows, matching the buffer we hand to the png encoder
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let lines = GetDIBits(mem, bmp, 0, h as u32, buf.as_mut_ptr() as *mut _, &mut info, DIB_RGB_COLORS);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(hwnd, screen);
        if lines == 0 {
            return Err("GetDIBits failed".into());
        }
        // BGRA -> RGBA; WebView2 leaves alpha at 0, which would make a blank png
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        if let Some(dir) = Path::new(path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        image::save_buffer(path, &buf, w as u32, h as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
pub fn take_shot(window: &tauri::WebviewWindow, path: &str) {
    let _ = window.set_always_on_bottom(true);
    if let Err(e) = capture(window, path) {
        eprintln!("screenshot failed: {e}");
    }
}

#[cfg(not(windows))]
pub fn take_shot(_: &tauri::WebviewWindow, _: &str) {
    eprintln!("screenshot capture is only implemented for Windows");
}

