//! The pictures drawings show, loaded for painting.
//!
//! A drawing names its picture by hash; this holds the decoded pixels of the ones in view. A
//! picture is read from the store and decoded once, on a worker (never while painting), and kept
//! until it is not asked for; the read wakes each window that painted while it ran. One that is not
//! in the store (it may be on its way from another Mac) is asked for again a little later, so it
//! appears by itself when it arrives. One whose bytes are not what its name says is marked damaged
//! and left alone.
//!
//! The host lives in the egui context, so painting reaches it from wherever it has the context,
//! and a snapshot (which paints in a context of its own) finds the pictures it was handed instead.

use super::ingest;
use crate::service::notify::{Notify, Waiters};
use crate::service::work_queue;
use crate::store::SharedStore;
use eframe::egui::{self, ColorImage};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a picture that was not in the store waits before the store is looked in again.
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// What a picture is, as far as painting is concerned.
#[derive(Clone)]
pub enum AssetImage {
    /// Being read from the store and decoded.
    Loading,
    /// Not in the store (yet).
    Missing,
    /// In the store but not a picture it can show.
    Corrupt,
    Ready(Arc<ColorImage>),
}

struct Slot {
    image: AssetImage,
    since: Instant,
    /// The windows that painted it while it was loading.
    waiting: Waiters,
}

pub struct AssetHost {
    store: SharedStore,
    slots: Mutex<HashMap<String, Slot>>,
}

impl AssetHost {
    pub fn new(store: SharedStore) -> Arc<Self> {
        Arc::new(Self {
            store,
            slots: Mutex::new(HashMap::new()),
        })
    }

    /// The picture named `id`, started loading if nothing has asked for it. Never blocks.
    pub fn image(self: &Arc<Self>, id: &str, ctx: &egui::Context) -> AssetImage {
        let Ok(mut slots) = self.slots.lock() else {
            return AssetImage::Missing;
        };
        let start = match slots.get(id) {
            None => true,
            Some(slot) => {
                matches!(slot.image, AssetImage::Missing) && slot.since.elapsed() >= RETRY_AFTER
            }
        };
        if start {
            slots.insert(
                id.to_owned(),
                Slot {
                    image: AssetImage::Loading,
                    since: Instant::now(),
                    waiting: Waiters::default(),
                },
            );
            let (host, id) = (Arc::clone(self), id.to_owned());
            work_queue::ASSETS.submit(move || host.load(&id));
        }
        let Some(slot) = slots.get_mut(id) else {
            return AssetImage::Missing;
        };
        match slot.image {
            AssetImage::Loading => slot.waiting.add(Notify::from(ctx)),
            // It may arrive from another Mac: look again then.
            AssetImage::Missing => {
                ctx.request_repaint_after(RETRY_AFTER.saturating_sub(slot.since.elapsed()));
            }
            AssetImage::Corrupt | AssetImage::Ready(_) => {}
        }
        slot.image.clone()
    }

    /// The pixels of a picture that is already loaded, without asking for it to be.
    pub fn ready(&self, id: &str) -> Option<Arc<ColorImage>> {
        match &self.slots.lock().ok()?.get(id)?.image {
            AssetImage::Ready(image) => Some(Arc::clone(image)),
            _ => None,
        }
    }

    /// Records the pixels of a picture just added, so showing it needs no read and no decode.
    pub fn insert_ready(&self, id: &str, image: ColorImage) {
        self.put(id, AssetImage::Ready(Arc::new(image)));
    }

    /// Sets what the picture is, and wakes the windows that painted it while it was loading.
    fn put(&self, id: &str, image: AssetImage) {
        let waiting = {
            let Ok(mut slots) = self.slots.lock() else {
                return;
            };
            let slot = Slot {
                image,
                since: Instant::now(),
                waiting: Waiters::default(),
            };
            slots
                .insert(id.to_owned(), slot)
                .map(|old| old.waiting)
                .unwrap_or_default()
        };
        waiting.notify();
    }

    fn load(&self, id: &str) {
        let found = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.asset(id).ok())
            .flatten();
        let image = match found {
            None => AssetImage::Missing,
            Some(asset) => ingest::verified_bytes(&asset)
                .and_then(|bytes| ingest::pixels(&bytes))
                .map_or(AssetImage::Corrupt, |pixels| {
                    AssetImage::Ready(Arc::new(pixels))
                }),
        };
        self.put(id, image);
    }
}

/// The picture a snapshot was handed: decoded pixels frozen on the UI thread, so painting it
/// needs no store and no worker.
#[derive(Clone, Default)]
pub struct FrozenAssets(pub Arc<HashMap<String, Arc<ColorImage>>>);

const HOST_ID: &str = "asset-host";
const FROZEN_ID: &str = "frozen-assets";

/// Puts the host in the context, for painting to find.
pub fn install(ctx: &egui::Context, host: Arc<AssetHost>) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(HOST_ID), host));
}

/// The host in the context, if there is one.
pub fn host(ctx: &egui::Context) -> Option<Arc<AssetHost>> {
    ctx.data(|data| data.get_temp::<Arc<AssetHost>>(egui::Id::unique(HOST_ID)))
}

/// Gives a context (a snapshot's) the pictures to paint instead of a host.
pub fn freeze(ctx: &egui::Context, frozen: FrozenAssets) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(FROZEN_ID), frozen));
}

/// The picture named `id` as the context shows it: from what it was handed, else from the host,
/// else missing.
pub fn lookup(ctx: &egui::Context, id: &str) -> AssetImage {
    if let Some(frozen) =
        ctx.data(|data| data.get_temp::<FrozenAssets>(egui::Id::unique(FROZEN_ID)))
    {
        return frozen.0.get(id).map_or(AssetImage::Missing, |image| {
            AssetImage::Ready(Arc::clone(image))
        });
    }
    host(ctx).map_or(AssetImage::Missing, |host| host.image(id, ctx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::annotation::asset::StoredAsset;
    use crate::service::work_queue::wait_until;
    use crate::store::Store;

    fn shared() -> SharedStore {
        Arc::new(Mutex::new(Store::open_in_memory().unwrap()))
    }

    fn stored(seed: u8) -> StoredAsset {
        let image =
            image::RgbaImage::from_fn(12, 8, |x, y| image::Rgba([seed, x as u8, y as u8, 255]));
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            image.as_raw(),
            12,
            8,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        ingest::ingest(&png).unwrap().stored()
    }

    fn wait(host: &Arc<AssetHost>, ctx: &egui::Context, id: &str) -> AssetImage {
        let mut loaded = None;
        wait_until("the picture never loaded", || {
            let image = host.image(id, ctx);
            if !matches!(image, AssetImage::Loading) {
                loaded = Some(image);
            }
            loaded.is_some()
        });
        loaded.expect("loaded")
    }

    #[test]
    fn a_stored_picture_loads_off_the_calling_thread_and_is_kept_decoded() {
        let store = shared();
        let asset = stored(1);
        store.lock().unwrap().put_asset(&asset).unwrap();
        let host = AssetHost::new(store);
        let ctx = egui::Context::default();
        assert!(matches!(host.image(&asset.id, &ctx), AssetImage::Loading));
        let AssetImage::Ready(pixels) = wait(&host, &ctx, &asset.id) else {
            panic!("not ready");
        };
        assert_eq!(pixels.size, [12, 8]);
        assert!(Arc::ptr_eq(&pixels, &host.ready(&asset.id).unwrap()));
        // Asked again, it is the same decode.
        let AssetImage::Ready(again) = host.image(&asset.id, &ctx) else {
            panic!();
        };
        assert!(Arc::ptr_eq(&pixels, &again));
    }

    /// A picture painted while it was read is painted again when the read ends, in the window
    /// that painted it, however long after that window's frame.
    #[test]
    fn a_read_wakes_the_window_that_painted_the_picture() {
        let store = shared();
        let asset = stored(5);
        store.lock().unwrap().put_asset(&asset).unwrap();
        let host = AssetHost::new(store.clone());
        let ctx = egui::Context::default();
        let window = egui::ViewportId::from_hash_of("tab window");
        let frame = |body: &mut dyn FnMut(&egui::Context)| {
            let input = egui::RawInput {
                viewport_id: window,
                viewports: std::iter::once((window, egui::ViewportInfo::default())).collect(),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| body(ui.ctx()))
                .textures_delta
                .clear();
        };
        // The read waits for the store until the window has drawn all it wanted to.
        let held = store.lock().unwrap();
        frame(&mut |ctx| {
            assert!(matches!(host.image(&asset.id, ctx), AssetImage::Loading));
        });
        for _ in 0..10 {
            if !ctx.has_requested_repaint_for(&window) {
                break;
            }
            frame(&mut |_| {});
        }
        assert!(!ctx.has_requested_repaint_for(&window), "settled");
        drop(held);

        wait_until("the read never woke the window", || {
            ctx.has_requested_repaint_for(&window)
        });
        assert!(host.ready(&asset.id).is_some());
    }

    #[test]
    fn a_picture_not_stored_is_missing_and_appears_once_it_arrives() {
        let store = shared();
        let asset = stored(2);
        let host = AssetHost::new(store.clone());
        let ctx = egui::Context::default();
        assert!(matches!(wait(&host, &ctx, &asset.id), AssetImage::Missing));
        store.lock().unwrap().put_asset_from_cloud(&asset).unwrap();
        // It is looked for again after a moment, not on every frame.
        assert!(matches!(host.image(&asset.id, &ctx), AssetImage::Missing));
        std::thread::sleep(RETRY_AFTER + Duration::from_millis(100));
        let _ = host.image(&asset.id, &ctx);
        assert!(matches!(wait(&host, &ctx, &asset.id), AssetImage::Ready(_)));
    }

    #[test]
    fn a_stored_row_that_is_not_its_name_is_damaged_not_shown() {
        let store = shared();
        let mut asset = stored(3);
        let real = asset.id.clone();
        // A row whose bytes do not hash to its id (as damage on disk would leave it).
        asset.data = stored(4).data;
        store.lock().unwrap().put_asset_from_cloud(&asset).unwrap();
        let host = AssetHost::new(store);
        let ctx = egui::Context::default();
        assert!(matches!(wait(&host, &ctx, &real), AssetImage::Corrupt));
        assert!(host.ready(&real).is_none());
    }

    #[test]
    fn a_just_added_picture_needs_no_read() {
        let host = AssetHost::new(shared());
        host.insert_ready("x", ColorImage::example());
        assert!(host.ready("x").is_some());
        assert!(host.ready("y").is_none());
    }

    #[test]
    fn a_context_with_frozen_pictures_never_asks_the_host() {
        let ctx = egui::Context::default();
        assert!(
            matches!(lookup(&ctx, "a"), AssetImage::Missing),
            "no host, no pictures"
        );
        let host = AssetHost::new(shared());
        install(&ctx, host);
        let picture = Arc::new(ColorImage::example());
        freeze(
            &ctx,
            FrozenAssets(Arc::new(HashMap::from([("a".to_owned(), picture)]))),
        );
        assert!(matches!(lookup(&ctx, "a"), AssetImage::Ready(_)));
        assert!(matches!(lookup(&ctx, "b"), AssetImage::Missing));
    }
}
