//! Graphics preferences: how frames reach the screen, and which wgpu backend a start prefers.
//!
//! Saved locally as `graphics.prefs` by `host::settings::graphics` (this machine's GPU and display,
//! not something to sync).
//! The surface fields apply on the next paint; a backend choice needs a restart.

use super::ladder::Rung;
use eframe::egui_wgpu::SurfaceConfig;
use eframe::wgpu::{Backend, Backends, PresentMode};
use serde::{Deserialize, Serialize};

/// How presents wait on the display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisplaySync {
    /// Show whole frames only, so nothing tears.
    #[default]
    Vsync,
    /// Prefer no wait (`Immediate`, then `Mailbox`, then `Fifo`). The mouse can feel snappier on a
    /// setup whose presents block; may tear, and any animation that asks for a repaint every frame
    /// then runs without a pace, so it uses more power.
    Off,
}

impl DisplaySync {
    /// Whether the VSync switch is on.
    pub fn vsync_on(self) -> bool {
        matches!(self, Self::Vsync)
    }

    pub fn from_vsync(on: bool) -> Self {
        if on { Self::Vsync } else { Self::Off }
    }
}

/// How many frames the GPU may queue ahead. eframe reads the mouse before it waits for a free frame,
/// so each queued one shows the pointer a whole refresh late.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FrameQueue {
    /// Least input lag. Where the API can replace a waiting frame with a newer one, none waits at
    /// all. The default on Windows, where this was measured.
    #[cfg_attr(windows, default)]
    One,
    /// Two frames: higher throughput, more lag (egui-wgpu's default).
    #[cfg_attr(not(windows), default)]
    Two,
}

impl FrameQueue {
    pub const ALL: [Self; 2] = [Self::One, Self::Two];

    fn latency(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Two => 2,
        }
    }
}

/// Which wgpu backends a start should try first. Changing this needs a restart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackendChoice {
    /// The platform ladder (`dx12` → `gl` → `vulkan` on Windows, and so on).
    #[default]
    Automatic,
    #[serde(rename = "dx12")]
    Dx12,
    OpenGl,
    Vulkan,
    Metal,
}

impl BackendChoice {
    /// Choices this build can start with: Automatic, and each API the platform's ladder has a rung
    /// for. A platform with one rung (macOS: Metal) has nothing to choose, so only Automatic.
    pub fn selectable() -> Vec<Self> {
        Self::selectable_in(super::ladder::LADDER)
    }

    fn selectable_in(ladder: &[Rung]) -> Vec<Self> {
        let mut choices = vec![Self::Automatic];
        if ladder.len() > 1 {
            choices.extend(
                [Self::Dx12, Self::OpenGl, Self::Vulkan, Self::Metal]
                    .into_iter()
                    .filter(|choice| {
                        let offered = choice.backends();
                        ladder.iter().any(|rung| Some(rung.backends) == offered)
                    }),
            );
        }
        choices
    }

    /// The wgpu backends to force, or `None` to keep the ladder.
    pub fn backends(self) -> Option<Backends> {
        match self {
            Self::Automatic => None,
            Self::Dx12 => Some(Backends::DX12),
            Self::OpenGl => Some(Backends::GL),
            Self::Vulkan => Some(Backends::VULKAN),
            Self::Metal => Some(Backends::METAL),
        }
    }
}

/// What Settings ▸ Graphics edits and what a start applies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GraphicsPrefs {
    pub display_sync: DisplaySync,
    pub frame_queue: FrameQueue,
    pub backend: BackendChoice,
}

impl GraphicsPrefs {
    /// The egui-wgpu surface config these prefs ask for on `backend`, `None` until one has started.
    pub fn surface_config(self, backend: Option<Backend>) -> SurfaceConfig {
        // A fixed mode is a validation error on a surface without it, so only DX12, which always has
        // `Mailbox`, gets one; the `Auto` modes fall back by themselves.
        let present_mode = match (self.display_sync, self.frame_queue) {
            (DisplaySync::Off, _) => PresentMode::AutoNoVsync,
            (DisplaySync::Vsync, FrameQueue::One) if backend == Some(Backend::Dx12) => {
                PresentMode::Mailbox
            }
            (DisplaySync::Vsync, _) => PresentMode::AutoVsync,
        };
        SurfaceConfig {
            present_mode,
            desired_maximum_frame_latency: Some(self.frame_queue.latency()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_queues_no_frame_on_windows_and_is_egui_wgpus_elsewhere() {
        let prefs = GraphicsPrefs::default();
        assert_eq!(prefs.backend, BackendChoice::Automatic);
        let surface = prefs.surface_config(Some(Backend::Dx12));
        if cfg!(windows) {
            assert_eq!(surface.present_mode, PresentMode::Mailbox);
            assert_eq!(surface.desired_maximum_frame_latency, Some(1));
        } else {
            assert_eq!(surface, SurfaceConfig::HIGH_THROUGHPUT);
        }
    }

    /// A fixed present mode the surface lacks is a validation error, which ends the app.
    #[test]
    fn only_dx12_is_asked_for_a_fixed_present_mode_and_only_to_queue_nothing() {
        let modes = |frame_queue, backend| {
            let prefs = GraphicsPrefs {
                frame_queue,
                ..GraphicsPrefs::default()
            };
            prefs.surface_config(backend).present_mode
        };
        let dx12 = Some(Backend::Dx12);
        assert_eq!(modes(FrameQueue::One, dx12), PresentMode::Mailbox);
        assert_eq!(modes(FrameQueue::Two, dx12), PresentMode::AutoVsync);
        for other in [
            None,
            Some(Backend::Gl),
            Some(Backend::Vulkan),
            Some(Backend::Metal),
        ] {
            assert_eq!(modes(FrameQueue::One, other), PresentMode::AutoVsync);
        }
    }

    #[test]
    fn vsync_off_asks_for_an_automatic_mode_that_the_surface_can_fall_back_from() {
        let prefs = GraphicsPrefs {
            display_sync: DisplaySync::from_vsync(false),
            frame_queue: FrameQueue::One,
            ..GraphicsPrefs::default()
        };
        let surface = prefs.surface_config(Some(Backend::Dx12));
        assert_eq!(surface.present_mode, PresentMode::AutoNoVsync);
        assert_eq!(surface.desired_maximum_frame_latency, Some(1));
        assert!(DisplaySync::from_vsync(true).vsync_on());
    }

    #[test]
    fn the_choices_are_the_ladders_rungs_and_one_rung_leaves_nothing_to_choose() {
        let rung = |backends| Rung {
            name: "any",
            backends,
            gpu_elsewhere: None,
        };
        assert_eq!(
            BackendChoice::selectable_in(&[rung(Backends::METAL)]),
            [BackendChoice::Automatic]
        );
        assert_eq!(
            BackendChoice::selectable_in(&[
                rung(Backends::VULKAN.union(Backends::GL)),
                rung(Backends::GL),
                rung(Backends::VULKAN),
            ]),
            [
                BackendChoice::Automatic,
                BackendChoice::OpenGl,
                BackendChoice::Vulkan
            ]
        );
        // Whatever this platform offers can be put first on its own ladder.
        for choice in BackendChoice::selectable().iter().skip(1) {
            assert!(
                super::super::ladder::LADDER
                    .iter()
                    .any(|rung| Some(rung.backends) == choice.backends())
            );
        }
    }

    #[test]
    fn every_selectable_backend_forces_one_backend_and_automatic_none() {
        for choice in BackendChoice::selectable() {
            assert_eq!(
                choice.backends().is_none(),
                choice == BackendChoice::Automatic
            );
        }
    }

    #[test]
    fn round_trips_through_json() {
        let prefs = GraphicsPrefs {
            display_sync: DisplaySync::Off,
            frame_queue: FrameQueue::One,
            backend: BackendChoice::OpenGl,
        };
        let json = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<GraphicsPrefs>(&json).unwrap(), prefs);
    }
}
