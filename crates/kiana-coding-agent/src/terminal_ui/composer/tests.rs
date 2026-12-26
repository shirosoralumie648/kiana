use super::*;

fn queue(items: &[&str]) -> Queue {
    let mut q = Queue::default();
    for item in items {
        q.push_for_test("s", item).unwrap();
    }
    q
}

fn first_id(q: &Queue) -> usize {
    q.items.front().unwrap().0
}

#[test]
fn editing_first_item_holds_old_a_and_b_until_a2_is_saved() {
    let mut q = queue(&["A", "B"]);
    let mut draft = q.take(first_id(&q)).unwrap();
    assert_eq!(draft.text, "A");
    assert_eq!(q.next_for_test("s").unwrap(), None);
    draft.text = "A2".into();
    q.push_for_test("s", &draft.text).unwrap();
    assert!(!q.is_editing());
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("A2"));
    q.sent();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("B"));
    q.sent();
    assert_eq!(q.next_for_test("s").unwrap(), None);
}

#[test]
fn cancel_restores_original_a_in_place() {
    let mut q = queue(&["A", "B"]);
    let mut draft = q.take(first_id(&q)).unwrap();
    draft.text = "A2".into();
    q.sync_edit(draft.was_cleared());
    assert!(q.is_editing());
    q.sync_edit(Editor::default().was_cleared());
    assert!(!q.is_editing());
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("A"));
    q.sent();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("B"));
}

#[test]
fn explicit_delete_skips_a_and_sends_b() {
    let mut q = queue(&["A", "B"]);
    let draft = q.take(first_id(&q)).unwrap();
    assert_eq!(draft.text, "A");
    q.delete_edit();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("B"));
    q.sent();
    assert_eq!(q.next_for_test("s").unwrap(), None);
}

#[test]
fn direct_send_finishes_edit_and_continues_with_b() {
    let mut q = queue(&["A", "B"]);
    q.take(first_id(&q)).unwrap();
    q.finish_edit();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("B"));
}

#[test]
fn taking_last_item_lets_earlier_task_run_then_waits() {
    let mut q = queue(&["A", "B"]);
    let b = q.items.back().unwrap().0;
    let mut draft = q.take(b).unwrap();
    assert_eq!(draft.text, "B");
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("A"));
    q.sent();
    assert_eq!(q.next_for_test("s").unwrap(), None);
    draft.text = "B2".into();
    q.push_for_test("s", &draft.text).unwrap();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("B2"));
}

#[test]
fn manual_pause_is_not_automatically_resumed() {
    let mut q = queue(&["A", "B"]);
    q.toggle().unwrap();
    assert_eq!(q.next_for_test("s").unwrap(), None);
    let mut draft = q.take(first_id(&q)).unwrap();
    draft.text = "A2".into();
    q.push_for_test("s", &draft.text).unwrap();
    assert_eq!(q.next_for_test("s").unwrap(), None);
    q.toggle().unwrap();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("A2"));
}

#[test]
fn cancel_and_delete_keep_manual_pause() {
    let mut q = queue(&["A", "B"]);
    q.toggle().unwrap();
    q.take(first_id(&q)).unwrap();
    q.cancel_edit();
    assert_eq!(q.next_for_test("s").unwrap(), None);
    q.take(first_id(&q)).unwrap();
    q.delete_edit();
    assert_eq!(q.next_for_test("s").unwrap(), None);
    q.toggle().unwrap();
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("B"));
}

#[test]
fn destination_check_still_applies_while_editing() {
    let mut q = queue(&["A", "B"]);
    q.take(first_id(&q)).unwrap();
    assert!(q.push_for_test("other", "A2").is_err());
    assert!(q.is_editing());
    assert_eq!(q.next_for_test("other").unwrap(), None);
    q.cancel_edit();
    q.toggle().unwrap();
    let error = q.next_for_test("other").unwrap_err();
    assert!(error.contains("对话、模型或计划模式已改变"));
}

#[test]
fn cleared_draft_cancels_but_manual_empty_needs_explicit_delete() {
    let mut q = queue(&["A", "B"]);
    q.take(first_id(&q)).unwrap();
    let manual = Editor::new("");
    assert!(!manual.was_cleared());
    q.sync_edit(manual.was_cleared());
    assert!(q.is_editing());
    let cleared = Editor::default();
    assert!(cleared.was_cleared());
    q.sync_edit(cleared.was_cleared());
    assert!(!q.is_editing());
    assert_eq!(q.next_for_test("s").unwrap().as_deref(), Some("A"));
}

#[test]
fn only_one_item_can_be_edited_and_visible_count_hides_it() {
    let mut q = queue(&["A", "B", "C"]);
    let b = q.items.iter().nth(1).unwrap().0;
    q.take(b).unwrap();
    assert_eq!(q.visible_count(), 2);
    assert!(q.take(first_id(&q)).is_err());
    assert_eq!(q.last(), Some(Action::Take(q.items.back().unwrap().0)));
    q.cancel_edit();
    assert_eq!(q.visible_count(), 3);
}

#[test]
fn enter_edit_distinguishes_cleared_and_blank_drafts() {
    let mut q = queue(&["A", "B"]);
    q.take(first_id(&q)).unwrap();
    let cleared = Editor::default();
    assert!(!enter_edit(&mut q, Some(&cleared), false));
    assert!(!q.is_editing());
    q.take(first_id(&q)).unwrap();
    let blank = Editor::new("");
    assert!(enter_edit(&mut q, Some(&blank), false));
    assert!(!enter_edit(&mut q, Some(&blank), true));
    assert!(q.is_editing());
}
