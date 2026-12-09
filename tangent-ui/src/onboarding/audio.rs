//! Native macOS studio stem audio player for Tangent's first-run onboarding.
//!
//! Plays the locked `v6` real-instrument stems embedded directly in the binary
//! (`assets/audio/onboarding-*.m4a`) via macOS `AVAudioPlayer`:
//! - Beat 0 (Arrival): `onboarding-hero.m4a` (22.8s, 104 BPM)
//! - Beats 1-3 (Import / Tone / Home): `onboarding-loop.m4a` (18.46s, 8-bar seamless loop)
//! - Beat 4 (Handoff): `onboarding-handoff.m4a` (3.8s Fmaj9 resolution chord)
//! - Micro-SFX (`Detect`, `Theme`, `Unlock`): polyphonic one-shot overlays
//!
//! Zero temporary files, zero network calls, zero extra Cargo dependencies.
//! All failures degrade silently (audio is enhancement, never a blocker).

use super::AudioStemCue;

/// Embedded `v6` onboarding audio stems.
pub const STEM_HERO: &[u8] = include_bytes!("../../assets/audio/onboarding-hero.m4a");
pub const STEM_LOOP: &[u8] = include_bytes!("../../assets/audio/onboarding-loop.m4a");
pub const STEM_HANDOFF: &[u8] = include_bytes!("../../assets/audio/onboarding-handoff.m4a");
pub const SFX_DETECT: &[u8] = include_bytes!("../../assets/audio/onboarding-sfx-detect.m4a");
pub const SFX_THEME: &[u8] = include_bytes!("../../assets/audio/onboarding-sfx-theme.m4a");
pub const SFX_UNLOCK: &[u8] = include_bytes!("../../assets/audio/onboarding-sfx-unlock.m4a");

/// One-shot micro-SFX cues triggered by onboarding interactions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingSfx {
    Detect,
    Theme,
    Unlock,
}

impl OnboardingSfx {
    pub const fn bytes(self) -> &'static [u8] {
        match self {
            Self::Detect => SFX_DETECT,
            Self::Theme => SFX_THEME,
            Self::Unlock => SFX_UNLOCK,
        }
    }
}

/// Process-local onboarding audio engine.
#[derive(Default)]
pub struct OnboardingAudioEngine {
    active_cue: Option<AudioStemCue>,
    #[cfg(target_os = "macos")]
    platform: macos::PlatformAudio,
}

impl OnboardingAudioEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_cue(&self) -> Option<AudioStemCue> {
        self.active_cue
    }

    /// Transition playback to match the controller's derived `AudioStemCue`.
    /// Idempotent: repeating the same cue is a no-op.
    pub fn sync_cue(&mut self, cue: AudioStemCue) {
        if self.active_cue == Some(cue) {
            return;
        }
        self.active_cue = Some(cue);
        #[cfg(target_os = "macos")]
        self.platform.transition(cue);
    }

    /// Play a one-shot micro-SFX if sound is not muted.
    pub fn play_sfx(&mut self, sfx: OnboardingSfx, muted: bool) {
        if muted {
            return;
        }
        #[cfg(target_os = "macos")]
        self.platform.play_sfx(sfx);
    }

    /// Stop all active players and release native AVAudioPlayer handles.
    pub fn stop_all(&mut self) {
        self.active_cue = Some(AudioStemCue::Silent);
        #[cfg(target_os = "macos")]
        self.platform.stop_all();
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};

    use super::{
        AudioStemCue, OnboardingSfx, STEM_HANDOFF, STEM_HERO, STEM_LOOP,
    };

    const MUSIC_VOLUME: f32 = 0.82;
    const SFX_VOLUME: f32 = 0.72;
    const CROSSFADE_SECS: f64 = 0.65;

    #[derive(Default)]
    pub(super) struct PlatformAudio {
        current_music: Option<Retained<AnyObject>>,
        fading_music: Option<Retained<AnyObject>>,
        sfx_player: Option<Retained<AnyObject>>,
    }

    impl Drop for PlatformAudio {
        fn drop(&mut self) {
            self.stop_all();
        }
    }

    impl PlatformAudio {
        pub(super) fn transition(&mut self, cue: AudioStemCue) {
            // Drop any previously-faded player before starting a new transition.
            if let Some(old) = self.fading_music.take() {
                stop_player(&old);
            }

            match cue {
                AudioStemCue::Silent => {
                    if let Some(curr) = self.current_music.take() {
                        fade_and_release(curr, &mut self.fading_music, 0.25);
                    }
                }
                AudioStemCue::Hero => {
                    if let Some(curr) = self.current_music.take() {
                        fade_and_release(curr, &mut self.fading_music, 0.35);
                    }
                    if let Some(player) = make_player(STEM_HERO, 0, MUSIC_VOLUME) {
                        play_player(&player);
                        self.current_music = Some(player);
                    }
                }
                AudioStemCue::Loop => {
                    if let Some(curr) = self.current_music.take() {
                        fade_and_release(curr, &mut self.fading_music, CROSSFADE_SECS);
                    }
                    if let Some(player) = make_player(STEM_LOOP, -1, 0.0) {
                        play_player(&player);
                        set_volume_fade(&player, MUSIC_VOLUME, CROSSFADE_SECS);
                        self.current_music = Some(player);
                    }
                }
                AudioStemCue::Handoff => {
                    if let Some(curr) = self.current_music.take() {
                        fade_and_release(curr, &mut self.fading_music, 0.45);
                    }
                    if let Some(player) = make_player(STEM_HANDOFF, 0, MUSIC_VOLUME) {
                        play_player(&player);
                        self.current_music = Some(player);
                    }
                }
            }
        }

        pub(super) fn play_sfx(&mut self, sfx: OnboardingSfx) {
            if let Some(old) = self.sfx_player.take() {
                stop_player(&old);
            }
            if let Some(player) = make_player(sfx.bytes(), 0, SFX_VOLUME) {
                play_player(&player);
                self.sfx_player = Some(player);
            }
        }

        pub(super) fn stop_all(&mut self) {
            if let Some(p) = self.current_music.take() {
                stop_player(&p);
            }
            if let Some(p) = self.fading_music.take() {
                stop_player(&p);
            }
            if let Some(p) = self.sfx_player.take() {
                stop_player(&p);
            }
        }
    }

    fn make_player(bytes: &'static [u8], loops: isize, initial_volume: f32) -> Option<Retained<AnyObject>> {
        let ns_data_cls = AnyClass::get(c"NSData")?;
        let av_player_cls = AnyClass::get(c"AVAudioPlayer")?;

        // SAFETY: `bytes` has `'static` lifetime so `dataWithBytesNoCopy:length:freeWhenDone:NO`
        // never dangles and avoids copying the embedded M4A buffer.
        let ns_data: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                ns_data_cls,
                dataWithBytesNoCopy: bytes.as_ptr() as *mut c_void,
                length: bytes.len(),
                freeWhenDone: false
            ]
        };
        let ns_data = ns_data?;

        let mut error: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: standard Objective-C `[[AVAudioPlayer alloc] initWithData:error:]`.
        let player: Option<Retained<AnyObject>> = unsafe {
            let alloc: *mut AnyObject = msg_send![av_player_cls, alloc];
            if alloc.is_null() {
                None
            } else {
                let init: *mut AnyObject = msg_send![
                    alloc,
                    initWithData: &*ns_data,
                    error: &mut error
                ];
                Retained::from_raw(init)
            }
        };
        let player = player?;

        unsafe {
            let _: () = msg_send![&*player, setNumberOfLoops: loops];
            let _: () = msg_send![&*player, setVolume: initial_volume];
            let _: bool = msg_send![&*player, prepareToPlay];
        }
        Some(player)
    }

    fn play_player(player: &AnyObject) {
        unsafe {
            let _: bool = msg_send![player, play];
        }
    }

    fn set_volume_fade(player: &AnyObject, volume: f32, duration_secs: f64) {
        unsafe {
            let _: () = msg_send![player, setVolume: volume, fadeDuration: duration_secs];
        }
    }

    fn fade_and_release(
        player: Retained<AnyObject>,
        slot: &mut Option<Retained<AnyObject>>,
        duration_secs: f64,
    ) {
        set_volume_fade(&player, 0.0, duration_secs);
        *slot = Some(player);
    }

    fn stop_player(player: &AnyObject) {
        unsafe {
            let _: () = msg_send![player, stop];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_v6_stems_are_non_empty_m4a_containers() {
        for (name, bytes) in [
            ("hero", STEM_HERO),
            ("loop", STEM_LOOP),
            ("handoff", STEM_HANDOFF),
            ("sfx-detect", SFX_DETECT),
            ("sfx-theme", SFX_THEME),
            ("sfx-unlock", SFX_UNLOCK),
        ] {
            assert!(bytes.len() > 4096, "{name} stem unexpectedly small: {}", bytes.len());
            // ISO BMFF / M4A container carries 'ftyp' at byte offset 4.
            assert_eq!(&bytes[4..8], b"ftyp", "{name} stem is not a valid M4A container");
        }
    }
}
