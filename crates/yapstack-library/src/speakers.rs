//! Who said a segment, as a person reads it. The rule matches the app's
//! `resolveSpeakerLabel(seg, undefined, "human")` in
//! `apps/desktop/src/lib/speakers.ts` for a session with no named speakers;
//! `vectors/speaker_labels.json` is the contract both sides test against.
//! Names come with the named-speaker tables (ADR 0007); until then a label is
//! Me, Them or Speaker N.

pub const ME: &str = "Me";

/// The undiarized mic is the user. A diarization cluster on either channel is
/// "Speaker N" (1-based); the undiarized system channel is "Them".
pub fn speaker_label(source: &str, speaker_id: Option<i64>) -> String {
    match (source == "Mic", speaker_id) {
        (true, None) => ME.to_owned(),
        (_, Some(cluster)) => format!("Speaker {}", cluster + 1),
        (false, None) => "Them".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        source: String,
        speaker_id: Option<i64>,
        label: String,
    }

    #[test]
    fn matches_the_shared_vectors() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../vectors/speaker_labels.json")).unwrap();
        assert!(cases.len() >= 6);
        for case in cases {
            assert_eq!(
                speaker_label(&case.source, case.speaker_id),
                case.label,
                "{} / {:?}",
                case.source,
                case.speaker_id
            );
        }
    }
}
