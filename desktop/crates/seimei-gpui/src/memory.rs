//! Allocator tuning, bounded GPUI image cache, and idle/window-close memory trimming.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{App, AppContext, Entity, ImageCache, ImageCacheError, ImageCacheItem, RenderImage, Resource, Window};

// mimalloc v3 `mi_option_e` indices (`libmimalloc-sys` binds only a subset of constants).
const MI_OPTION_PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;
const MI_OPTION_ALLOW_THP: libmimalloc_sys::mi_option_t = 43;

const IMAGE_CACHE_MAX_ENTRIES: usize = 48;
const IMAGE_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

static PENDING_DROPPED_IMAGES: OnceLock<Mutex<Vec<Arc<RenderImage>>>> = OnceLock::new();

/// Disables transparent huge pages and delays on mimalloc purging so freed slices return to the OS promptly.
/// Must run single-threaded at the start of `main()` before worker pools spawn.
pub fn configure_allocator() {
    // SAFETY: called once single-threaded at process startup before spawning worker threads.
    unsafe {
        libmimalloc_sys::mi_option_set_enabled(MI_OPTION_ALLOW_THP, false);
        libmimalloc_sys::mi_option_set(MI_OPTION_PURGE_DELAY, 0);
    }
}

/// Forces mimalloc and (on glibc Linux) the C allocator to release unused heap pages to the OS.
pub fn trim_heaps() {
    // SAFETY: `mi_collect(true)` is thread-safe and reclaims unused pages across mimalloc heaps.
    unsafe {
        libmimalloc_sys::mi_collect(true);
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim(0)` is thread-safe in glibc and releases free top-of-heap C pages.
    unsafe {
        let _ = libc::malloc_trim(0);
    }
}

/// Queues an evicted `RenderImage` so its GPU atlas tile is released on the next render or window close.
pub fn queue_drop_render_image(image: Arc<RenderImage>) {
    let slot = PENDING_DROPPED_IMAGES.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut queue) = slot.lock() {
        queue.push(image);
    }
}

/// Queues several evicted `RenderImage`s for GPU atlas release.
pub fn queue_drop_render_images(images: impl IntoIterator<Item = Arc<RenderImage>>) {
    let slot = PENDING_DROPPED_IMAGES.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut queue) = slot.lock() {
        queue.extend(images);
    }
}

/// Releases all queued `RenderImage` atlas tiles from `window`.
pub fn drain_dropped_render_images(window: &mut Window, cx: &mut App) {
    let Some(slot) = PENDING_DROPPED_IMAGES.get() else {
        return;
    };
    let drained = match slot.lock() {
        Ok(mut queue) if !queue.is_empty() => std::mem::take(&mut *queue),
        _ => return,
    };
    for image in drained {
        cx.drop_image(image, Some(window));
    }
}

/// Clears process-wide and thread-local UI caches and drops their GPU atlas tiles before closing a window to tray.
pub fn clear_window_caches(window: &mut Window, cx: &mut App) {
    for image in crate::components::charts::clear_caches() {
        cx.drop_image(image, Some(window));
    }
    for image in crate::components::markdown::clear_caches() {
        cx.drop_image(image, Some(window));
    }
    drain_dropped_render_images(window, cx);
    crate::views::chat::clear_caches();
    crate::views::agents::clear_caches();
    crate::views::config_editor::clear_form_input_cache();
    crate::smooth_scroll::clear_caches();
    crate::shapes::clear_caches();
}

fn resource_hash(resource: &Resource) -> u64 {
    let mut h = DefaultHasher::new();
    resource.hash(&mut h);
    h.finish()
}

fn render_image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count()).filter_map(|i| image.as_bytes(i).map(|b| b.len())).sum()
}

struct CachedEntry {
    item: ImageCacheItem,
    last_used: u64,
    bytes: usize,
    measured: bool,
}

/// Bounded LRU GPUI `ImageCache` that evicts decoded RGBA images and frees their GPU atlas tiles.
pub struct LruImageCache {
    clock: u64,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    entries: HashMap<u64, CachedEntry>,
}

impl LruImageCache {
    pub fn new(cx: &mut App) -> Entity<Self> {
        Self::with_limits(IMAGE_CACHE_MAX_ENTRIES, IMAGE_CACHE_MAX_BYTES, cx)
    }

    pub fn with_limits(max_entries: usize, max_bytes: usize, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_| Self {
            clock: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            entries: HashMap::new(),
        });
        cx.observe_release(&entity, |cache, cx| {
            for (_, entry) in std::mem::take(&mut cache.entries) {
                if let Some(Ok(image)) = entry.item.get() {
                    cx.drop_image(image, None);
                }
            }
            cache.total_bytes = 0;
        })
        .detach();
        entity
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        for (_, entry) in std::mem::take(&mut self.entries) {
            if let Some(Ok(image)) = entry.item.get() {
                cx.drop_image(image, Some(window));
            }
        }
        self.total_bytes = 0;
    }

    fn evict_if_needed(&mut self, keep_key: u64, window: &mut Window, cx: &mut App) {
        while let Some(victim_key) =
            next_eviction_victim(&self.entries, self.total_bytes, self.max_entries, self.max_bytes, keep_key)
        {
            if let Some(entry) = self.entries.remove(&victim_key) {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
                if let Some(Ok(image)) = entry.item.get() {
                    cx.drop_image(image, Some(window));
                }
            }
        }
    }
}

trait LruStamp {
    fn last_used(&self) -> u64;
}

impl LruStamp for CachedEntry {
    fn last_used(&self) -> u64 {
        self.last_used
    }
}

fn next_eviction_victim<T: LruStamp>(
    entries: &HashMap<u64, T>,
    total_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    keep_key: u64,
) -> Option<u64> {
    if entries.len() <= max_entries && total_bytes <= max_bytes {
        return None;
    }
    entries.iter().filter(|(k, _)| **k != keep_key).min_by_key(|(_, e)| e.last_used()).map(|(k, _)| *k)
}

impl ImageCache for LruImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = resource_hash(resource);
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;

        let entry = self.entries.entry(key).or_insert_with(|| CachedEntry {
            item: ImageCacheItem::new(resource, cx),
            last_used: stamp,
            bytes: 0,
            measured: false,
        });
        entry.last_used = stamp;
        let out = entry.item.use_image(window);

        if !entry.measured {
            match &out {
                Some(Ok(img)) => {
                    let sz = render_image_bytes(img);
                    entry.bytes = sz;
                    entry.measured = true;
                    self.total_bytes = self.total_bytes.saturating_add(sz);
                }
                Some(Err(_)) => {
                    entry.measured = true;
                }
                None => {}
            }
        }

        self.evict_if_needed(key, window, cx);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Frame, Rgba, RgbaImage};

    #[test]
    fn configure_allocator_disables_thp_and_sets_zero_purge_delay() {
        configure_allocator();
        // SAFETY: reading configured mimalloc options is safe in test after configuration.
        unsafe {
            assert!(!libmimalloc_sys::mi_option_is_enabled(MI_OPTION_ALLOW_THP));
            assert_eq!(libmimalloc_sys::mi_option_get(MI_OPTION_PURGE_DELAY), 0);
        }
        trim_heaps();
    }

    #[test]
    fn render_image_bytes_counts_all_frames() {
        let f1 = Frame::new(RgbaImage::from_pixel(10, 20, Rgba([0, 0, 0, 255])));
        let f2 = Frame::new(RgbaImage::from_pixel(10, 20, Rgba([255, 255, 255, 255])));
        let img = RenderImage::new(vec![f1, f2]);
        assert_eq!(render_image_bytes(&img), 10 * 20 * 4 * 2);
    }

    #[test]
    fn dropped_render_image_queue_buffers_evictions() {
        let img = Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(2, 2))]));
        queue_drop_render_image(img.clone());
        let slot = PENDING_DROPPED_IMAGES.get().expect("queue initialized");
        let drained = std::mem::take(&mut *slot.lock().unwrap());
        assert!(drained.iter().any(|x| x.id == img.id));
    }

    #[test]
    fn lru_eviction_respects_entry_and_byte_caps_and_keeps_active_key() {
        struct Stub(u64);
        impl LruStamp for Stub {
            fn last_used(&self) -> u64 {
                self.0
            }
        }

        let mut map = HashMap::new();
        map.insert(1, Stub(10));
        map.insert(2, Stub(5));
        map.insert(3, Stub(20));

        // Under both limits -> no eviction.
        assert_eq!(next_eviction_victim(&map, 100, 3, 200, 3), None);
        // Over entry cap -> evicts oldest non-kept key (2).
        assert_eq!(next_eviction_victim(&map, 100, 2, 200, 3), Some(2));
        // Oldest is the active kept key (2) -> evicts next oldest (1).
        assert_eq!(next_eviction_victim(&map, 100, 2, 200, 2), Some(1));
        // Over byte cap -> evicts oldest non-kept key (2).
        assert_eq!(next_eviction_victim(&map, 500, 10, 200, 3), Some(2));
    }
}
