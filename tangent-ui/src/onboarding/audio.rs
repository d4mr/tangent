//! Embedded first-run score. Muting leaves the playhead running so the
//! reveal stays in time. Audio failure never blocks interaction.

use super::AudioStemCue;

pub const STEM_HERO: &[u8] = include_bytes!("../../assets/audio/onboarding-hero.m4a");
pub const STEM_LOOP: &[u8] = include_bytes!("../../assets/audio/onboarding-loop.m4a");
pub const STEM_HANDOFF: &[u8] = include_bytes!("../../assets/audio/onboarding-handoff.m4a");
const SFX_THEME: &[u8] = include_bytes!("../../assets/audio/onboarding-sfx-theme.m4a");

/// Window-owned onboarding audio engine.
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
    pub fn sync_cue(&mut self, cue: AudioStemCue, muted: bool) {
        #[cfg(target_os = "macos")]
        self.platform.set_muted(muted);
        if self.active_cue == Some(cue) {
            return;
        }
        self.active_cue = Some(cue);
        #[cfg(target_os = "macos")]
        self.platform.transition(cue);
    }

    pub fn set_paused(&mut self, paused: bool) {
        #[cfg(target_os = "macos")]
        self.platform.set_paused(paused);
    }

    /// Play a one-shot micro-SFX if sound is not muted.
    pub fn play_theme(&mut self, muted: bool) {
        if muted {
            return;
        }
        #[cfg(target_os = "macos")]
        self.platform.play_theme();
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

    use super::{AudioStemCue, SFX_THEME, STEM_HANDOFF, STEM_HERO, STEM_LOOP};

    const MUSIC_VOLUME: f32 = 0.82;
    const SFX_VOLUME: f32 = 0.72;
    const CROSSFADE_SECS: f64 = 0.65;

    #[derive(Default)]
    pub(super) struct PlatformAudio {
        muted: bool,
        paused: bool,
        resume_music: bool,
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
        // Preserve playhead and user mute state across focus changes.
        // A completed one-shot must never start over when focus returns.
        pub(super) fn set_paused(&mut self, paused: bool) {
            if self.paused == paused {
                return;
            }
            self.paused = paused;
            if paused {
                for p in [self.sfx_player.take(), self.fading_music.take()]
                    .into_iter()
                    .flatten()
                {
                    stop_player(&p);
                }
                self.resume_music = false;
                if let Some(player) = &self.current_music {
                    unsafe {
                        self.resume_music = msg_send![&**player, isPlaying];
                        let _: () = msg_send![&**player, pause];
                    }
                }
            } else if self.resume_music {
                self.resume_music = false;
                if let Some(player) = &self.current_music {
                    play_player(player);
                }
            }
        }

        pub(super) fn set_muted(&mut self, muted: bool) {
            if self.muted == muted {
                return;
            }
            self.muted = muted;
            if let Some(p) = &self.current_music {
                set_volume_fade(p, if muted { 0.0 } else { MUSIC_VOLUME }, 0.10);
            }
            if muted {
                if let Some(p) = self.sfx_player.take() {
                    stop_player(&p);
                }
                if let Some(p) = self.fading_music.take() {
                    stop_player(&p);
                }
            }
        }

        pub(super) fn transition(&mut self, cue: AudioStemCue) {
            let volume = if self.muted { 0.0 } else { MUSIC_VOLUME };
            // Drop any previously-faded player before starting a new transition.
            if let Some(old) = self.fading_music.take() {
                stop_player(&old);
            }

            self.resume_music = false;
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
                    if let Some(player) = make_player(STEM_HERO, 0, volume) {
                        if self.paused {
                            self.resume_music = true;
                        } else {
                            play_player(&player);
                        }
                        self.current_music = Some(player);
                    }
                }
                AudioStemCue::Loop => {
                    if let Some(curr) = self.current_music.take() {
                        fade_and_release(curr, &mut self.fading_music, CROSSFADE_SECS);
                    }
                    if let Some(player) = make_player(STEM_LOOP, -1, 0.0) {
                        if self.paused {
                            self.resume_music = true;
                        } else {
                            play_player(&player);
                        }
                        set_volume_fade(&player, volume, CROSSFADE_SECS);
                        self.current_music = Some(player);
                    }
                }
                AudioStemCue::Handoff => {
                    if let Some(curr) = self.current_music.take() {
                        fade_and_release(curr, &mut self.fading_music, 0.45);
                    }
                    if let Some(player) = make_player(STEM_HANDOFF, 0, volume) {
                        if self.paused {
                            self.resume_music = true;
                        } else {
                            play_player(&player);
                        }
                        self.current_music = Some(player);
                    }
                }
            }
        }

        pub(super) fn play_theme(&mut self) {
            if self.paused {
                return;
            }
            if let Some(old) = self.sfx_player.take() {
                stop_player(&old);
            }
            if let Some(player) = make_player(SFX_THEME, 0, SFX_VOLUME) {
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

    fn make_player(
        bytes: &'static [u8],
        loops: isize,
        initial_volume: f32,
    ) -> Option<Retained<AnyObject>> {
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
            let ready: bool = msg_send![&*player, prepareToPlay];
            if !ready {
                return None;
            }
        }
        Some(player)
    }

    #[test]
    #[ignore = "requires a macOS audio output"]
    fn native_stems_prepare_and_play_muted() {
        for bytes in [STEM_HERO, STEM_LOOP, STEM_HANDOFF, SFX_THEME] {
            let p = make_player(bytes, 0, 0.0).expect("AVAudioPlayer prepared");
            play_player(&p);
            let playing: bool = unsafe { msg_send![&*p, isPlaying] };
            assert!(playing);
            stop_player(&p);
        }
    }

    #[test]
    #[ignore = "requires a macOS audio output"]
    fn losing_focus_pauses_music_and_retiring_players() {
        let mut audio = PlatformAudio::default();
        audio.set_muted(true);
        audio.transition(AudioStemCue::Hero);
        audio.transition(AudioStemCue::Loop);
        audio.set_paused(true);
        audio.set_paused(true);
        assert!(audio.fading_music.is_none());
        let playing = |audio: &PlatformAudio| -> bool {
            let player = audio.current_music.as_ref().unwrap();
            unsafe { msg_send![&**player, isPlaying] }
        };
        assert!(!playing(&audio));
        audio.set_paused(false);
        assert!(playing(&audio));
        assert!(audio.muted);
        audio.set_paused(true);
        audio.transition(AudioStemCue::Silent);
        audio.set_paused(false);
        assert!(audio.current_music.is_none());
    }

    fn play_player(player: &AnyObject) {
        unsafe {
            let playing: bool = msg_send![player, play];
            if !playing {
                log::debug!("Could not start onboarding audio");
            }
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
        // The only indefinite player is the setup loop. Retiring it must
        // also stop decoding after the current traversal.
        unsafe {
            let _: () = msg_send![&*player, setNumberOfLoops: 0isize];
        }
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
    fn embedded_stems_are_non_empty_m4a_containers() {
        for (name, bytes) in [
            ("hero", STEM_HERO),
            ("loop", STEM_LOOP),
            ("handoff", STEM_HANDOFF),
            ("sfx-theme", SFX_THEME),
        ] {
            assert!(
                bytes.len() > 4096,
                "{name} stem unexpectedly small: {}",
                bytes.len()
            );
            // ISO BMFF / M4A container carries 'ftyp' at byte offset 4.
            assert_eq!(
                &bytes[4..8],
                b"ftyp",
                "{name} stem is not a valid M4A container"
            );
        }
    }
}
