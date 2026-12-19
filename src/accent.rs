//! The accent colour of Windows and the tray icon in that colour.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, HBITMAP,
    ReleaseDC, SetDIBits,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, GetIconInfo, HICON, ICONINFO};
use windows::core::w;

/// Red, green and blue.
pub type Color = [u8; 3];

/// `None` if Windows does not tell.
pub fn color() -> Option<Color> {
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut bytes),
        )
    };
    let [red, green, blue, _] = value.to_le_bytes();
    (status == ERROR_SUCCESS).then_some([red, green, blue])
}

/// A copy of the program icon of the given size with the accent colour as its background.
pub fn tint(icon: HICON, size: i32, accent: Color) -> Option<HICON> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let tinted =
            tint_bitmap(info.hbmColor, size, accent).and_then(|()| CreateIconIndirect(&info).ok());
        for bitmap in [info.hbmColor, info.hbmMask] {
            let _ = DeleteObject(bitmap.into());
        }
        tinted
    }
}

/// `GetIconInfo` has returned a copy, so the bitmap can be changed in place.
unsafe fn tint_bitmap(bitmap: HBITMAP, size: i32, accent: Color) -> Option<()> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let lines = size as u32;
    let mut pixels = vec![[0u8; 4]; (size * size) as usize];
    unsafe {
        let screen = GetDC(None);
        let pointer = pixels.as_mut_ptr().cast();
        let read = GetDIBits(
            screen,
            bitmap,
            0,
            lines,
            Some(pointer),
            &mut info,
            DIB_RGB_COLORS,
        );
        pixels.iter_mut().for_each(|p| *p = tint_pixel(*p, accent));
        let pointer = pixels.as_ptr().cast();
        let written = SetDIBits(
            Some(screen),
            bitmap,
            0,
            lines,
            pointer,
            &info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        (read == size && written == size).then_some(())
    }
}

/// The icon consists of white bars on teal, which has no red. So red tells how much of the bars
/// a pixel shows. The order of the bytes is blue, green, red, alpha.
fn tint_pixel([_, _, bar, alpha]: [u8; 4], accent: Color) -> [u8; 4] {
    let bars = if is_light(accent) { 0 } else { 255 };
    let mix = |accent: u8| {
        let sum = u32::from(accent) * (255 - u32::from(bar)) + bars * u32::from(bar);
        ((sum + 127) / 255) as u8
    };
    let [red, green, blue] = accent;
    [mix(blue), mix(green), mix(red), alpha]
}

/// White bars would be hard to see on it.
fn is_light([red, green, blue]: Color) -> bool {
    (299 * u32::from(red) + 587 * u32::from(green) + 114 * u32::from(blue)) / 1000 > 160
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_becomes_the_accent_color_and_bars_stay() {
        let violet = [136, 23, 152];
        assert_eq!(tint_pixel([128, 128, 0, 255], violet), [152, 23, 136, 255]);
        assert_eq!(tint_pixel([255; 4], violet), [255; 4]);
        // Soft edges keep their transparency.
        assert_eq!(tint_pixel([128, 128, 0, 90], violet), [152, 23, 136, 90]);
        let [_, _, red, _] = tint_pixel([191, 191, 128, 255], violet);
        assert!((190..=200).contains(&red));
    }

    #[test]
    fn bars_are_dark_on_a_light_accent_color() {
        let yellow = [255, 185, 0];
        assert_eq!(tint_pixel([255; 4], yellow), [0, 0, 0, 255]);
        assert_eq!(tint_pixel([128, 128, 0, 255], yellow), [0, 185, 255, 255]);
        for dark in [[0, 120, 212], [136, 23, 152], [0, 0, 0]] {
            assert!(!is_light(dark));
        }
    }
}
