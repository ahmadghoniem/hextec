//! What hextec changes in Hex: speech runs on a server you manage yourself,
//! so Hex records, sends, pastes, and keeps History, and leaves models,
//! vocabulary, and cleanup to the server.
//!
//! Every choice sits behind [`FORK`], which is off in tests, so Hex's own
//! tests keep describing Hex and its fixes merge with few conflicts.

use crate::app_settings::AppSettings;
use crate::labs::{Feature, Group};

/// Whether hextec's choices apply: in every build, never in tests.
pub const FORK: bool = !cfg!(test);

/// The server a fresh install dictates to.
pub const DEFAULT_SERVER: &str = "http://127.0.0.1:52625/v1";
pub const DEFAULT_MODEL: &str = "local";

/// Whether hextec keeps a Labs feature. The others are never listed and never
/// run; their saved switches stay as they are.
pub fn keeps(feature: Feature) -> bool {
    !FORK || kept(feature)
}

fn kept(feature: Feature) -> bool {
    feature.group() == Group::Annotate
        || matches!(
            feature,
            Feature::RemoteDictation
                | Feature::TechWords
                | Feature::KeepRecordings
                | Feature::CopyDictationAudio
                | Feature::HistoryStats
                | Feature::HistoryStatsStrip
                | Feature::LocalOcr
                | Feature::ShareShortcut
        )
}

/// Whether Labs shows a card for it. Remote dictation is what hextec is for,
/// so it is always on and has no switch.
pub fn lists(feature: Feature) -> bool {
    !FORK || feature != Feature::RemoteDictation
}

/// Whether the server takes care of speech, so the settings for Hex's own
/// models, vocabulary, and cleanup have nothing to act on.
pub fn server_manages_speech(settings: &AppSettings) -> bool {
    FORK && crate::app_settings::remote_transcription_enabled(settings)
}

/// Whether the settings row or search entry `key` is hidden: one of those, or
/// the button that deletes all history, which is too easy to press by accident
/// (`hex history clear --yes` still does it).
pub fn hides_setting(settings: &AppSettings, key: &str) -> bool {
    if key == "history-clear-row" {
        return FORK;
    }
    matches!(
        key,
        "transcription"
            | "transcription-language"
            | "chinese-script"
            | "auto-languages"
            | "vocabulary"
            | "screen-vocabulary"
            | "learn-from-corrections"
            | "speech-engine"
            | "clean-up-what-i-say"
    ) && server_manages_speech(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_a_server_cannot_do_and_drops_the_model_labs() {
        for feature in [
            Feature::RemoteDictation,
            Feature::KeepRecordings,
            Feature::TechWords,
            Feature::Capture,
        ] {
            assert!(kept(feature), "{}", feature.name());
        }
        for feature in [
            Feature::ParakeetUltra,
            Feature::UnloadIdle,
            Feature::FillerWords,
            Feature::SpokenSymbols,
            Feature::SpokenFormatting,
            Feature::Signature,
            Feature::YoloMode,
        ] {
            assert!(!kept(feature), "{}", feature.name());
        }
    }
}
