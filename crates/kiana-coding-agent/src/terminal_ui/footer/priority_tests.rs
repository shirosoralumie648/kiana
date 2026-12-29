use super::*;
use crate::terminal_ui::mouse::{Gesture, Pointer};
use crate::terminal_ui::style::Blue;

#[test]
fn command_hint_yields_to_model_and_permission_on_narrow_screens() {
    for (width, key) in [(60, "Ctrl+P"), (46, "/")] {
        let hints = [
            Shortcut::new("Enter", "send".into()),
            Shortcut::new("Shift+Drag", "select text".into()),
            Shortcut::new(key, "commands".into()),
        ];
        let mut hits = Hits::new(width, 1);
        let row = draw(
            Theme::Plain,
            (width, 0),
            &mut hits,
            &hints,
            vec![
                StatusItem::new("fixture-model-123".into(), Strong, "model"),
                StatusItem::new("workspace auto".into(), Blue, "permissions"),
            ],
            |_| Some("hint"),
            Some,
        );
        assert!(row.contains("Enter send"), "{row}");
        assert!(row.contains("fixture-model-123"), "{row}");
        assert!(row.contains("workspace auto"), "{row}");
        assert!(!row.contains("commands"), "{row}");
        assert!(visible_width(&row) <= width);
        let model_start = row.find("fixture-model-123").unwrap();
        assert_eq!(
            hits.target(Pointer {
                x: model_start,
                y: 0,
                gesture: Gesture::Click
            })
            .map(|(target, _)| *target),
            Some("model")
        );
    }
}
