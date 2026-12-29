//! Only the pinned bar uses this cache. A different tray frame is shown
//! immediately, even if a worker is still loading the previous frame.
use smooth_compose::Bitmap;
use smooth_platform::{image::Pixels, tray};
use std::rc::Rc;
use std::sync::Arc;

pub struct Request {
    key: String,
    uid: u32,
    pub hwnd: isize,
    pub image: Arc<Pixels>,
}

impl Request {
    fn owner(&self, icon: &tray::Icon) -> bool {
        self.hwnd == icon.hwnd && self.uid == icon.uid && self.key == icon.pin_key
    }

    fn matches(&self, icon: &tray::Icon) -> bool {
        self.owner(icon) && icon.image.as_ref() == Some(&self.image)
    }
}

struct Entry {
    request: Arc<Request>,
    bitmap: Option<Rc<Bitmap>>,
}

#[derive(Default)]
pub struct Cache(Vec<Entry>);

impl Cache {
    pub fn sync(&mut self, icons: &[tray::Icon], pins: &[String], size: u32, mut enqueue: impl FnMut(Arc<Request>)) {
        let active: Vec<_> = pins.iter().filter_map(|key| icons.iter().find(|i| i.available() && i.pin_key == *key)).collect();
        self.0.retain(|entry| active.iter().any(|i| entry.request.owner(i)));
        for icon in active {
            let Some(image) = icon.image.as_ref().filter(|p| p.w < size && tray::art::small(p)) else { continue };
            // Remember misses as well. A constantly animating icon must not
            // make the loader re-open its executable with every new frame.
            let mut variants = self.0.iter().filter(|e| e.request.owner(icon));
            if variants.clone().take(3).count() == 3 || variants.any(|e| e.request.matches(icon)) {
                continue;
            }
            let request = Arc::new(Request { key: icon.pin_key.clone(), hwnd: icon.hwnd, uid: icon.uid, image: image.clone() });
            self.0.push(Entry { request: request.clone(), bitmap: None });
            enqueue(request);
        }
    }

    pub fn ready(&mut self, request: &Arc<Request>, pixels: Pixels) -> bool {
        let Some(entry) = self.0.iter_mut().find(|e| Arc::ptr_eq(&e.request, request)) else { return false };
        entry.bitmap = Some(Bitmap::new(pixels.w, pixels.h, pixels.bgra));
        true
    }

    pub fn get(&self, icon: &tray::Icon) -> Option<Rc<Bitmap>> {
        self.0.iter().find(|e| e.request.matches(icon))?.bitmap.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(value: u8) -> tray::Icon {
        let mut i = tray::Icon::default();
        i.pin_key = "pin".into();
        i.hwnd = 42;
        i.image = Some(Arc::new(Pixels { w: 16, h: 16, bgra: vec![value; 1024] }));
        i
    }

    fn hd() -> Pixels {
        Pixels { w: 64, h: 64, bgra: vec![255; 64 * 64 * 4] }
    }

    #[test]
    fn late_result_never_hides_a_badge_and_blink_recovers_without_reloading() {
        let (mut cache, mut jobs) = (Cache::default(), vec![]);
        let pins = ["pin".into()];
        cache.sync(&[icon(1)], &pins, 31, |r| jobs.push(r));
        cache.sync(&[icon(2)], &pins, 31, |r| jobs.push(r));
        assert!(cache.ready(&jobs[0], hd()));
        assert!(cache.get(&icon(2)).is_none());
        cache.sync(&[icon(1)], &pins, 31, |r| jobs.push(r));
        assert_eq!(cache.get(&icon(1)).unwrap().w, 64);
        assert_eq!(jobs.len(), 2);
        let mut next = icon(1);
        next.hwnd += 1;
        cache.sync(&[next.clone()], &pins, 31, |r| jobs.push(r));
        assert!(!cache.ready(&jobs[0], hd()));
        assert!(cache.get(&next).is_none());
        cache.sync(&[next], &[], 31, |_| panic!());
        assert!(!cache.ready(&jobs[2], hd()));
    }

    #[test]
    fn skip_unpinned_hidden_and_large_frames_and_bound_animated_misses() {
        let (mut cache, mut jobs) = (Cache::default(), vec![]);
        let pins = ["pin".into()];
        cache.sync(&[icon(1)], &[], 31, |_| panic!());
        cache.sync(&[icon(1)], &pins, 16, |_| panic!());
        let mut i = icon(1);
        i.hidden = true;
        cache.sync(&[i.clone()], &pins, 31, |_| panic!());
        i.hidden = false;
        i.image = Some(Arc::new(hd()));
        cache.sync(&[i], &pins, 31, |_| panic!());
        for v in 0..32 {
            cache.sync(&[icon(v)], &pins, 31, |r| jobs.push(r));
        }
        assert_eq!(jobs.len(), 3);
    }
}
