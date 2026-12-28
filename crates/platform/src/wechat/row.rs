//! The client draws its conversation list itself. Keep only a short-lived fingerprint of
//! each numbered unread row between events. A move in the list isn't a new message.
use crate::image::Pixels;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

pub(super) const WIDTH: i32 = 266;
pub(super) const HEIGHT: i32 = 80 + 20 * 65;
const LEFT: i32 = 116;
const FACE: i32 = 36;

pub struct Card {
    pub face: Pixels,
    pub lines: Pixels,
    /// The tray thumbnail includes the client's own numeric badge outside the avatar.
    pub tray: bool,
}

pub(super) struct List<'a> {
    pixels: &'a Pixels,
    scale: f32,
    end: i32,
}

#[derive(PartialEq, Debug)]
pub(super) struct Marks {
    layout: (u32, i32),
    rows: Vec<(i32, u64)>,
}

impl Marks {
    pub(super) fn positions(&self) -> impl Iterator<Item = i32> + '_ {
        self.rows.iter().map(|&(y, _)| y)
    }

    /// Missing baseline, changed layout, ambiguous sender or old unread: show no details.
    pub(super) fn new_row(&self, before: &Self) -> Option<i32> {
        if self.layout != before.layout {
            return None;
        }
        let mut fresh = self.rows.iter().filter(|(_, key)| !before.rows.iter().any(|(_, old)| old == key));
        let y = fresh.next()?.0;
        fresh.next().is_none().then_some(y)
    }
}

pub(super) fn distance(a: &[u8], b: &[u8]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

impl<'a> List<'a> {
    fn unit(&self, x: i32) -> i32 {
        (x as f32 * self.scale).round() as i32
    }

    fn pixel(&self, x: i32, y: i32) -> &[u8] {
        let at = (y as usize * self.pixels.w as usize + x as usize) * 4;
        &self.pixels.bgra[at..at + 4]
    }

    // Require the active green Chats tab, a flat list header and the Weixin 4.x rail.
    // Refuse other pages, reduced layouts, empty DWM buffers and unfamiliar scaling.
    pub(super) fn read(pixels: &'a Pixels, dpi: u32) -> Option<Self> {
        let mut list = Self { pixels, scale: dpi as f32 / 96.0, end: WIDTH };
        if !(96..=384).contains(&dpi) || (pixels.w as i32) < list.unit(WIDTH) || (pixels.h as i32) < list.unit(145) {
            return None;
        }
        let at = |x, y| list.pixel(list.unit(x), list.unit(y));
        let green = (89..140)
            .flat_map(|y| (16..44).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = at(x, y);
                p[1].saturating_sub(p[2]) > 70 && p[1].saturating_sub(p[0]) > 32
            })
            .count();
        if green < 48 || distance(at(49, 40), at(68, 40)) < 2 {
            return None;
        }
        let header = at(68, 40);
        if (72..198).any(|x| distance(at(x, 40), header) > 4) {
            return None;
        }
        if let Some(edge) = (198..WIDTH).find(|&x| distance(at(x, 40), header) > 4) {
            list.end = edge - 10;
        }
        Some(list)
    }

    fn numbered(&self, y: i32) -> bool {
        // A muted chat has a small red dot. Count only the larger red badge with
        // light digits at the top-right of the avatar. At 100% scaling a thin digit
        // can consist entirely of anti-aliased pixels, without a single white pixel.
        let (mut red, mut ink, mut above) = (0, 0, 0);
        for j in 5..21 {
            for i in 99..117 {
                let p = self.pixel(self.unit(i), self.unit(y + j));
                if p[2] > 226 && (48..=107).contains(&p[1]) && p[1].abs_diff(p[0]) < 25 {
                    red += 1;
                    above += i32::from(j < 13);
                }
                if (103..=112).contains(&i) && (8..=17).contains(&j) && p[2] >= 215 && p[0].min(p[1]) >= 150 {
                    ink += 1;
                }
            }
        }
        red >= 76 && above >= 38 && ink >= 2
    }

    pub(super) fn marks(&self) -> Marks {
        let mut rows = vec![];
        for y in (80..HEIGHT).step_by(65) {
            if self.unit(y + 57) >= self.pixels.h as i32 {
                break;
            }
            if !self.numbered(y) {
                continue;
            }
            // Always omit clocks, the current row position and the rest of the window.
            let mut key = DefaultHasher::new();
            for (x0, x1, y0, y1) in [(100, 116, 5, 21), (77, 102, 20, 45), (LEFT, self.end - 44, 13, 33), (LEFT, self.end, 34, 54)] {
                for dy in y0..y1 {
                    let start = (self.unit(y + dy) as usize * self.pixels.w as usize + self.unit(x0) as usize) * 4;
                    let len = (self.unit(x1) - self.unit(x0)) as usize * 4;
                    self.pixels.bgra[start..start + len].hash(&mut key);
                }
            }
            rows.push((y, key.finish()));
        }
        Marks { layout: (self.pixels.w, self.end), rows }
    }

    /// Copy only the avatar and two lines. Preserve the client's glyphs and emoji
    /// instead of guessing at names or message text with OCR.
    pub(super) fn card(&self, y: i32, dark: bool) -> Option<Card> {
        if y < 80 || self.unit(y + 57) >= self.pixels.h as i32 || !self.numbered(y) {
            return None;
        }
        let background = self.pixel(self.unit(68), self.unit(y + 30));
        let face_size = self.unit(FACE) as u32;
        let mut face = Pixels { w: face_size, h: face_size, bgra: Vec::with_capacity((face_size * face_size * 4) as usize) };
        for v in 0..face_size {
            for u in 0..face_size {
                let pixel = self.pixel(self.unit(72) + u as i32, self.unit(y + 14) + v as i32);
                face.bgra.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        let x0 = self.unit(LEFT);
        let y0 = self.unit(y + 13);
        let w = self.unit(self.end) - x0;
        let h = self.unit(y + 54) - y0;
        let mut lines = Pixels { w: w as u32, h: h as u32, bgra: vec![0; (w * h * 4) as usize] };
        for (top, bottom, end, opacity) in [(13, 33, self.end - 44, 255), (34, 54, self.end, 204)] {
            let mut peak = 0;
            let mut ink = 0;
            let start = self.unit(y + top);
            let stop = self.unit(y + bottom);
            let right = self.unit(end);
            for j in start..stop {
                for i in x0..right {
                    let d = distance(self.pixel(i, j), background);
                    peak = peak.max(d);
                    ink += i32::from(d > 24);
                }
            }
            if peak < 32 || ink < 3 {
                return None;
            }
            for j in start..stop {
                for i in x0..right {
                    let p = self.pixel(i, j);
                    let d = distance(p, background);
                    if d <= 5 {
                        continue;
                    }
                    let a = (d as u32 * opacity / peak as u32) as u8;
                    let tone = if dark { a } else { a / 12 };
                    let index = (((j - y0) * w + i - x0) * 4) as usize;
                    lines.bgra[index..index + 4].copy_from_slice(&[tone, tone, tone, a]);
                }
            }
        }
        Some(Card { face, lines, tray: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Entirely fabricated blocks of colour. No fixture comes from a user's window.
    fn block(p: &mut Pixels, x: u32, y: u32, w: u32, h: u32, bgra: [u8; 4]) {
        for j in y..y + h {
            for i in x..x + w {
                let n = ((j * p.w + i) * 4) as usize;
                p.bgra[n..n + 4].copy_from_slice(&bgra);
            }
        }
    }

    fn sample() -> Pixels {
        let mut p = Pixels { w: 266, h: 330, bgra: vec![228; 266 * 330 * 4] };
        block(&mut p, 0, 0, 60, 330, [210, 210, 210, 255]);
        block(&mut p, 20, 94, 18, 15, [90, 192, 5, 255]);
        p
    }

    fn sender(p: &mut Pixels, top: u32, shade: u8) {
        block(p, 72, top + 14, 36, 36, [55, 85, shade, 255]);
        block(p, 118, top + 17, 45, 12, [30, 30, 30, 255]);
        block(p, 118, top + 38, 90, 11, [130, 130, 130, 255]);
        block(p, 101, top + 7, 14, 14, [81, 81, 250, 255]);
        block(p, 107, top + 9, 2, 9, [255; 4]);
    }

    fn marks(p: &Pixels) -> Marks {
        List::read(p, 96).unwrap().marks()
    }

    #[test]
    fn click_matches_sender_after_reorder_and_ignores_count_and_body() {
        let mut p = sample();
        sender(&mut p, 80, 201);
        let card = List::read(&p, 96).unwrap().card(80, false).unwrap();
        let target = crate::wechat::Target::new(crate::wechat::Source { hwnd: 7, pid: 3 }, &card).unwrap();
        let mut q = sample();
        sender(&mut q, 80, 55);
        sender(&mut q, 145, 201);
        block(&mut q, 118, 183, 86, 9, [75, 75, 75, 255]);
        block(&mut q, 110, 156, 2, 6, [255; 4]);
        let find = |p: &Pixels| target.locate(&List::read(p, 96).unwrap());
        assert_eq!(find(&q), Some(145));
        sender(&mut q, 210, 201);
        assert_eq!(find(&q), None);
        block(&mut q, 118, 227, 36, 12, [228; 4]);
        assert_eq!(find(&q), Some(145)); // same avatar, different name
        block(&mut q, 100, 150, 16, 18, [228; 4]);
        assert_eq!(find(&q), None); // already read
    }

    #[test]
    fn tray_badge_matches_only_the_correct_list_contact() {
        let mut p = sample();
        sender(&mut p, 80, 60);
        sender(&mut p, 210, 218);
        let mut face = Pixels { w: 46, h: 46, bgra: vec![0; 46 * 46 * 4] };
        block(&mut face, 1, 6, 36, 36, [55, 85, 218, 255]);
        block(&mut face, 29, 2, 15, 15, [71, 71, 255, 255]);
        let mut lines = Pixels { w: 65, h: 41, bgra: vec![0; 65 * 41 * 4] };
        block(&mut lines, 3, 15, 45, 12, [255; 4]);
        let target = crate::wechat::Target::new(crate::wechat::Source { hwnd: 9, pid: 4 }, &Card { face, lines, tray: true }).unwrap();
        let find = |p: &Pixels| target.locate(&List::read(p, 96).unwrap());
        assert_eq!(find(&p), Some(210));
        block(&mut p, 72, 224, 36, 36, [199, 99, 55, 255]);
        assert_eq!(find(&p), None);
    }

    #[test]
    fn small_antialiased_digit_and_single_character_message() {
        let mut p = sample();
        let old = marks(&p);
        sender(&mut p, 145, 93);
        block(&mut p, 107, 154, 2, 9, [81, 81, 250, 255]);
        block(&mut p, 108, 154, 1, 8, [188, 188, 252, 255]);
        block(&mut p, 118, 183, 90, 11, [228; 4]);
        block(&mut p, 120, 184, 1, 8, [155, 155, 155, 255]);
        let list = List::read(&p, 96).unwrap();
        assert_eq!(list.marks().new_row(&old), Some(145));
        assert!(list.card(145, true).is_some());
    }

    #[test]
    fn ignore_muted_dot_and_require_text_on_both_lines() {
        let mut p = sample();
        block(&mut p, 104, 90, 8, 8, [81, 81, 250, 255]);
        assert!(marks(&p).rows.is_empty());
        sender(&mut p, 80, 99);
        block(&mut p, 118, 118, 90, 11, [228; 4]);
        assert!(List::read(&p, 96).unwrap().card(80, true).is_none());
    }

    #[test]
    fn new_message_after_pins_no_replay_on_moves_or_clock_updates() {
        let mut p = sample();
        sender(&mut p, 80, 88);
        let old = marks(&p);
        let mut q = sample();
        sender(&mut q, 145, 88);
        block(&mut q, 232, 160, 18, 12, [10, 10, 10, 255]);
        assert_eq!(marks(&q).new_row(&old), None);
        sender(&mut q, 210, 151);
        let next = marks(&q);
        assert_eq!(next.new_row(&old), Some(210));
        assert_eq!(next.new_row(&next), None);
        block(&mut q, 152, 249, 9, 6, [199; 4]);
        assert_eq!(marks(&q).new_row(&next), Some(210));
        assert_eq!(marks(&q).new_row(&marks(&sample())), None);
    }

    #[test]
    fn card_contains_only_one_avatar_and_two_transparent_text_lines() {
        let mut p = sample();
        sender(&mut p, 145, 205);
        let list = List::read(&p, 96).unwrap();
        let dark = list.card(145, true).unwrap();
        assert_eq!((dark.face.w, dark.face.h, dark.lines.w, dark.lines.h), (36, 36, 150, 41));
        assert_eq!(&dark.face.bgra[..4], &[55, 85, 205, 255]);
        assert_eq!(&dark.lines.bgra[..4], &[0; 4]);
        let light = list.card(145, false).unwrap();
        assert!(dark.lines.bgra.as_chunks::<4>().0.iter().any(|c| c[0] > 210 && c[3] == 255));
        assert!(light.lines.bgra.as_chunks::<4>().0.iter().any(|c| c[0] < 32 && c[3] == 255));
        assert!(list.card(80, true).is_none());
    }

    #[test]
    fn refuse_blank_frames_wrong_pages_and_unexpected_geometry() {
        let mut p = sample();
        assert!(List::read(&p, 0).is_none());
        assert!(List::read(&p, 144).is_none());
        block(&mut p, 20, 94, 18, 15, [130; 4]);
        assert!(List::read(&p, 96).is_none());
        p.bgra.fill(0);
        assert!(List::read(&p, 96).is_none());
    }
}
