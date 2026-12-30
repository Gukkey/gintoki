use std::path::{Path, PathBuf};

fn safe_key(key: &str) -> String {
    key.chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

pub fn icon_path_for_key(key: &str) -> PathBuf {
    crate::storage::icons_dir().join(format!("{}.png", safe_key(key)))
}

pub fn cover_path_for_key(key: &str) -> PathBuf {
    crate::storage::icons_dir().join(format!("{}_cover.jpg", safe_key(key)))
}

/// Download a Discord app icon (`https://cdn.discordapp.com/app-icons/{id}/{hash}.png?size=128`).
pub fn download_discord_icon(discord_id: &str, icon_hash: &str, dest: &Path) -> anyhow::Result<()> {
    if dest.exists() {
        return Ok(());
    }
    let url = format!(
        "https://cdn.discordapp.com/app-icons/{}/{}.png?size=128",
        discord_id, icon_hash
    );
    download_to_file(&url, dest)
}

/// Download a Steam portrait library cover.
pub fn download_steam_cover(steam_id: &str, dest: &Path) -> anyhow::Result<()> {
    if dest.exists() {
        return Ok(());
    }
    let url = format!(
        "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{}/library_600x900_2x.jpg",
        steam_id
    );
    download_to_file(&url, dest)
}

fn download_to_file(url: &str, dest: &Path) -> anyhow::Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        let resp = client.get(url).send().await?;
        if !resp.status().is_success() {
            anyhow::bail!("image download failed ({}): {}", resp.status(), url);
        }
        let bytes = resp.bytes().await?;
        if bytes.len() < 64 {
            anyhow::bail!("image response too small");
        }
        // Validate it decodes as an image before saving
        let img = image::load_from_memory(&bytes)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Re-encode to ensure consistent format for GPUI
        if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg")) {
            img.to_rgb8().save(dest)?;
        } else {
            img.to_rgba8().save(dest)?;
        }
        Ok::<_, anyhow::Error>(())
    })
}

/// Extracts the embedded icon from an executable on Windows and saves it as a PNG.
#[cfg(windows)]
pub fn extract_exe_icon(exe_path: &Path, dest: &Path) -> anyhow::Result<()> {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDIBits,
        GetObjectW, HBITMAP, HDC,
    };
    use windows_sys::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};

    if dest.exists() {
        return Ok(());
    }
    if !exe_path.exists() {
        anyhow::bail!("executable not found: {}", exe_path.display());
    }

    let wide_path: Vec<u16> = exe_path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut shfi: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let res = unsafe {
        SHGetFileInfoW(
            wide_path.as_ptr(),
            0,
            &mut shfi,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res == 0 || shfi.hIcon.is_null() {
        anyhow::bail!("SHGetFileInfoW failed to extract icon");
    }
    let hicon: HICON = shfi.hIcon;

    let result = (|| -> anyhow::Result<()> {
        let mut info: ICONINFO = unsafe { std::mem::zeroed() };
        if unsafe { GetIconInfo(hicon, &mut info) } == 0 {
            anyhow::bail!("GetIconInfo failed");
        }
        let color_bmp: HBITMAP = info.hbmColor;
        let mask_bmp: HBITMAP = info.hbmMask;

        let cleanup = |c: HBITMAP, m: HBITMAP| unsafe {
            if !c.is_null() {
                DeleteObject(c as _);
            }
            if !m.is_null() {
                DeleteObject(m as _);
            }
        };

        if color_bmp.is_null() {
            cleanup(color_bmp, mask_bmp);
            anyhow::bail!("icon has no color bitmap");
        }

        let mut bm: BITMAP = unsafe { std::mem::zeroed() };
        let got = unsafe {
            GetObjectW(
                color_bmp as _,
                std::mem::size_of::<BITMAP>() as i32,
                &mut bm as *mut _ as *mut _,
            )
        };
        if got == 0 {
            cleanup(color_bmp, mask_bmp);
            anyhow::bail!("GetObjectW failed");
        }
        let w = bm.bmWidth as u32;
        let h = bm.bmHeight as u32;
        if w == 0 || h == 0 || w > 512 || h > 512 {
            cleanup(color_bmp, mask_bmp);
            anyhow::bail!("invalid icon dimensions {}x{}", w, h);
        }

        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        bmi.bmiHeader.biHeight = -(h as i32); // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB as u32;

        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let hdc: HDC = std::ptr::null_mut();
        let lines = unsafe {
            GetDIBits(
                hdc,
                color_bmp,
                0,
                h,
                pixels.as_mut_ptr() as *mut _,
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            cleanup(color_bmp, mask_bmp);
            anyhow::bail!("GetDIBits failed");
        }

        // Check if alpha channel is present
        let has_alpha = pixels.chunks_exact(4).any(|p| p[3] != 0);
        let mut rgba = vec![0u8; (w * h * 4) as usize];

        if has_alpha {
            for i in 0..(w * h) as usize {
                let b = pixels[i * 4];
                let g = pixels[i * 4 + 1];
                let r = pixels[i * 4 + 2];
                let a = pixels[i * 4 + 3];
                rgba[i * 4] = r;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = b;
                rgba[i * 4 + 3] = a;
            }
        } else {
            // Read 1bpp mask bitmap if available
            let mut mask_pixels = vec![0u8; (w * h * 4) as usize];
            let mut mask_ok = false;
            if !mask_bmp.is_null() {
                let mut mbm: BITMAP = unsafe { std::mem::zeroed() };
                if unsafe {
                    GetObjectW(
                        mask_bmp as _,
                        std::mem::size_of::<BITMAP>() as i32,
                        &mut mbm as *mut _ as *mut _,
                    )
                } != 0
                {
                    let mh = mbm.bmHeight as u32;
                    let actual_h = if mh == h * 2 { h } else { mh.min(h) };
                    let mut mbmi: BITMAPINFO = unsafe { std::mem::zeroed() };
                    mbmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                    mbmi.bmiHeader.biWidth = w as i32;
                    mbmi.bmiHeader.biHeight = -(actual_h as i32);
                    mbmi.bmiHeader.biPlanes = 1;
                    mbmi.bmiHeader.biBitCount = 32;
                    mbmi.bmiHeader.biCompression = BI_RGB as u32;
                    let mut mbuf = vec![0u8; (w * actual_h * 4) as usize];
                    if unsafe {
                        GetDIBits(
                            hdc,
                            mask_bmp,
                            0,
                            actual_h,
                            mbuf.as_mut_ptr() as *mut _,
                            &mut mbmi,
                            DIB_RGB_COLORS,
                        )
                    } != 0
                    {
                        for y in 0..h.min(actual_h) {
                            for x in 0..w {
                                let idx = ((y * w + x) * 4) as usize;
                                // In AND mask, 0 = opaque, non-zero = transparent
                                let is_transparent = mbuf[idx] != 0 || mbuf[idx + 1] != 0 || mbuf[idx + 2] != 0;
                                let pidx = ((y * w + x) * 4) as usize;
                                mask_pixels[pidx + 3] = if is_transparent { 0 } else { 255 };
                            }
                        }
                        mask_ok = true;
                    }
                }
            }
            for i in 0..(w * h) as usize {
                let b = pixels[i * 4];
                let g = pixels[i * 4 + 1];
                let r = pixels[i * 4 + 2];
                let a = if mask_ok { mask_pixels[i * 4 + 3] } else { 255 };
                rgba[i * 4] = r;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = b;
                rgba[i * 4 + 3] = a;
            }
        }

        cleanup(color_bmp, mask_bmp);

        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let img = image::RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| anyhow::anyhow!("failed to construct image buffer"))?;
        img.save(dest)?;
        Ok(())
    })();

    unsafe {
        DestroyIcon(hicon);
    }
    result
}

#[cfg(not(windows))]
pub fn extract_exe_icon(_exe_path: &Path, _dest: &Path) -> anyhow::Result<()> {
    anyhow::bail!("exe icon extraction only supported on Windows")
}

/// Builds an HICON of the given size from PNG bytes.
#[cfg(windows)]
pub fn hicon_from_png(png_bytes: &[u8], size: u32) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleBitmap, GetDC,
        ReleaseDC, SetDIBits,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    let img = match image::load_from_memory(png_bytes) {
        Ok(i) => i.to_rgba8(),
        Err(_) => return std::ptr::null_mut(),
    };
    let resized = image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3);
    let (w, h) = resized.dimensions();

    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let p = resized.get_pixel(x, y);
            let idx = ((y * w + x) * 4) as usize;
            bgra[idx] = p[2];
            bgra[idx + 1] = p[1];
            bgra[idx + 2] = p[0];
            bgra[idx + 3] = p[3];
        }
    }

    unsafe {
        let hdc = GetDC(std::ptr::null_mut());
        let color_bmp = CreateCompatibleBitmap(hdc, w as i32, h as i32);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        bmi.bmiHeader.biHeight = -(h as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB as u32;
        SetDIBits(hdc, color_bmp, 0, h, bgra.as_ptr() as *const _, &bmi, 0);
        let mask_bmp = CreateBitmap(w as i32, h as i32, 1, 1, std::ptr::null());
        let mut icon_info: ICONINFO = std::mem::zeroed();
        icon_info.fIcon = 1;
        icon_info.hbmMask = mask_bmp;
        icon_info.hbmColor = color_bmp;
        let hicon = CreateIconIndirect(&icon_info);
        ReleaseDC(std::ptr::null_mut(), hdc);
        windows_sys::Win32::Graphics::Gdi::DeleteObject(color_bmp as _);
        windows_sys::Win32::Graphics::Gdi::DeleteObject(mask_bmp as _);
        hicon
    }
}

/// Builds a 32x32 HICON from PNG bytes for use in the system tray.
#[cfg(windows)]
pub fn create_tray_icon_from_png(png_bytes: &[u8]) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    hicon_from_png(png_bytes, 32)
}

/// Finds the primary executable inside a game folder.
pub fn find_primary_exe(folder: &Path) -> Option<PathBuf> {
    if !folder.is_dir() {
        return None;
    }
    let folder_name = folder.file_name()?.to_string_lossy().to_lowercase();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
                if stem.contains("unins") || stem.contains("setup") || stem.contains("redist") || stem.contains("crash") {
                    continue;
                }
                candidates.push(p);
            }
        }
    }
    if candidates.is_empty() {
        // Check one level deep (e.g. bin/, game/)
        if let Ok(entries) = std::fs::read_dir(folder) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    if let Ok(sub_entries) = std::fs::read_dir(&p) {
                        for sub in sub_entries.flatten() {
                            let sp = sub.path();
                            if sp.is_file() && sp.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                                let stem = sp.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
                                if !stem.contains("unins") && !stem.contains("setup") && !stem.contains("crash") {
                                    candidates.push(sp);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // Prefer exe whose name matches folder name or is largest
    candidates.sort_by(|a, b| {
        let a_stem = a.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        let b_stem = b.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        let a_match = a_stem.contains(&folder_name) || folder_name.contains(&a_stem);
        let b_match = b_stem.contains(&folder_name) || folder_name.contains(&b_stem);
        if a_match != b_match {
            return b_match.cmp(&a_match);
        }
        let a_size = std::fs::metadata(a).map(|m| m.len()).unwrap_or(0);
        let b_size = std::fs::metadata(b).map(|m| m.len()).unwrap_or(0);
        b_size.cmp(&a_size)
    });
    candidates.into_iter().next()
}

/// Sets the native Windows window icon (titlebar + taskbar) from a PNG file.
#[cfg(windows)]
pub fn set_window_icon_from_png(hwnd: isize, png_bytes: &[u8]) -> anyhow::Result<()> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ICON_BIG, ICON_SMALL, SendMessageW, WM_SETICON};

    let big = hicon_from_png(png_bytes, 48);
    let small = hicon_from_png(png_bytes, 16);
    if big.is_null() || small.is_null() {
        anyhow::bail!("CreateIconIndirect failed");
    }
    let hwnd = hwnd as HWND;
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, big as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, small as LPARAM);
    }
    Ok(())
}
