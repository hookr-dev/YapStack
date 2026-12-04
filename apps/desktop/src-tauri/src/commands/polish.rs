use serde::Serialize;
use specta::Type;
use yapstack_polish::{is_non_actionable, polish_text as polish, PolishOptions};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PolishedTextDto {
    /// Nothing worth delivering: empty, punctuation or only hesitations.
    NonActionable,
    Text {
        text: String,
    },
}

#[tauri::command]
#[specta::specta]
pub fn polish_text(text: String) -> PolishedTextDto {
    if is_non_actionable(&text) {
        PolishedTextDto::NonActionable
    } else {
        PolishedTextDto::Text {
            text: polish(&text, &PolishOptions::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_pure_hesitations_and_keeps_one_word_replies() {
        assert_eq!(
            polish_text("Um, uh.".into()),
            PolishedTextDto::NonActionable
        );
        assert_eq!(
            polish_text("yes".into()),
            PolishedTextDto::Text { text: "yes".into() }
        );
    }

    #[test]
    fn serializes_as_a_tagged_union() {
        assert_eq!(
            serde_json::to_value(PolishedTextDto::NonActionable).unwrap(),
            serde_json::json!({ "kind": "nonActionable" })
        );
        assert_eq!(
            serde_json::to_value(polish_text("Um, send it.".into())).unwrap(),
            serde_json::json!({ "kind": "text", "text": "Send it." })
        );
    }
}
