//! Display-only substitutes for tiny pinned icons. The tray host always keeps the
//! real frame, including notification dots and changes used by WeChat detection.
use crate::image::{self, Pixels};
use std::path::{Component, Path, Prefix};
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

pub fn small(p: &Pixels) -> bool {
    p.w == p.h && (12..=32).contains(&p.w)
}

fn local_drive(path: &Path) -> Option<char> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else { return None };
    let Prefix::Disk(letter) = prefix.kind() else { return None };
    (parts.next() == Some(Component::RootDir) && path.extension()?.eq_ignore_ascii_case("exe")).then_some(letter as char)
}

/// Called on a picture worker. Only read the default icon resource of this
/// running owner on a fixed local drive. Do not resolve shortcuts or shell items.
pub fn load(hwnd: isize, frame: &Pixels) -> Option<Pixels> {
    if !small(frame) {
        return None;
    }
    let path = crate::util::process_path(super::window_pid(hwnd))?;
    let drive = local_drive(Path::new(&path))?;
    const FIXED: u32 = 3;
    if unsafe { GetDriveTypeW(&HSTRING::from(format!("{drive}:\\"))) } != FIXED {
        return None;
    }
    let mono = ink(frame);
    let size = if mono.is_some() { 256 } else { 64 };
    let resource = unsafe {
        let mut icon = HICON::default();
        SHDefExtractIconW(&HSTRING::from(path), 0, 0, Some(&mut icon), None, size).ok().ok()?;
        if icon.is_invalid() {
            return None;
        }
        let pixels = image::from_hicon(icon);
        let _ = DestroyIcon(icon);
        pixels?
    };
    matching(frame, resource, mono)
}

/// Only entirely black or entirely white glyphs qualify. Even a small coloured
/// status marker must prevent converting an app icon to monochrome.
fn ink(p: &Pixels) -> Option<bool> {
    let px = p.bgra.as_chunks::<4>().0;
    if !px.iter().any(|q| q[3] > 128) || !px.iter().any(|q| q[3] < 16) {
        return None;
    }
    [false, true].into_iter().find(|&white| px.iter().all(|q| q[..3].iter().all(|&c| c.abs_diff(if white { q[3] } else { 0 }) <= 2)))
}

fn matching(frame: &Pixels, mut resource: Pixels, mono: Option<bool>) -> Option<Pixels> {
    if resource.w <= frame.w || resource.w != resource.h {
        return None;
    }
    if close(frame, &resource, 12) {
        return Some(resource);
    }
    // Some tray glyphs are the dark foreground of a much larger, padded
    // app tile. Discard its light background and translucent drop shadow.
    let white = mono?;
    for q in resource.bgra.as_chunks_mut::<4>().0 {
        let [b, g, r, a] = q.map(i32::from);
        let luma = (b + 2 * g + r) * 255 / (4 * a.max(1));
        let alpha = if a >= 220 { ((180 - luma) * 255 / 60).clamp(0, 255) as u8 } else { 0 };
        *q = if white { [alpha; 4] } else { [0, 0, 0, alpha] };
    }
    let glyph = image::trim(resource);
    (glyph.w > frame.w && close(frame, &glyph, 20)).then_some(glyph)
}

/// Test the actual large drawing reduced to the tray resolution. Limit the
/// worst pixel as well as the average so a small badge cannot be averaged away.
fn close(frame: &Pixels, candidate: &Pixels, mean: u32) -> bool {
    let reduced = candidate.shrink(frame.w, frame.h);
    let mut error = 0;
    for (a, b) in frame.bgra.as_chunks::<4>().0.iter().zip(reduced.bgra.as_chunks::<4>().0) {
        let delta = (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap();
        if delta > 60 {
            return false;
        }
        error += delta as u32;
    }
    error <= mean * frame.w * frame.h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(size: u32, color: [u8; 4]) -> Pixels {
        Pixels { w: size, h: size, bgra: color.repeat((size * size) as usize) }
    }

    #[test]
    fn only_absolute_drive_executables() {
        assert_eq!(local_drive(Path::new(r"C:\Apps\example.EXE")), Some('C'));
        for path in [r"\\server\share\a.exe", r"\\?\UNC\host\app.exe", r"\\.\C:\a.exe", r"C:a.exe", r"C:\a.lnk", "app.exe"] {
            assert_eq!(local_drive(Path::new(path)), None);
        }
    }

    #[test]
    fn rejects_a_different_logo_or_a_single_badge_pixel() {
        let large = solid(64, [30, 180, 55, 255]);
        let mut small = solid(16, [31, 178, 55, 255]);
        assert_eq!(matching(&small, large.clone(), None), Some(large.clone()));
        assert!(matching(&small, solid(64, [40, 144, 55, 255]), None).is_none());
        small.bgra[12..16].copy_from_slice(&[0, 0, 255, 255]);
        assert!(matching(&small, large, None).is_none());
    }

    #[test]
    fn monochrome_retains_tray_colour_and_checks_the_shape() {
        let mut tile = solid(64, [255; 4]);
        for y in 8..56 {
            for x in 8..56 {
                if x < 20 || y >= 44 {
                    tile.bgra[(y * 64 + x) * 4..][..4].copy_from_slice(&[40, 40, 40, 255]);
                }
            }
        }
        for white in [false, true] {
            let mut frame = solid(16, [0; 4]);
            for (i, q) in frame.bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if i % 16 < 4 || i / 16 >= 12 {
                    *q = if white { [255; 4] } else { [0, 0, 0, 255] };
                }
            }
            assert_eq!(ink(&frame), Some(white));
            let hd = matching(&frame, tile.clone(), ink(&frame)).unwrap();
            assert_eq!(hd.w, 48);
            assert_eq!(hd.shrink(16, 16), frame);
            frame.bgra[3] = 0;
            assert!(matching(&frame, tile.clone(), ink(&frame)).is_none());
            frame.bgra[..4].copy_from_slice(&[0, 0, 200, 255]);
            assert_eq!(ink(&frame), None);
        }
    }
}
