use kiana_interactive::workbench::operations;

use std::collections::HashSet;

use operations::i18n::{I18nCatalog, Locale, MessageKey};

#[test]
fn every_message_has_a_unique_id_and_both_translations() {
    let mut ids = HashSet::new();
    for &key in MessageKey::ALL {
        assert!(ids.insert(key.id()), "duplicate {}", key.id());
        let examples = ["a", "b", "c", "d"];
        let args = (0..=examples.len())
            .find_map(|count| {
                (Locale::En.format(key, &examples[..count]) != key.id())
                    .then_some(&examples[..count])
            })
            .expect("English template exists");
        let chinese = Locale::ZhCn.format(key, args);
        assert_ne!(chinese, key.id());
        assert!(!chinese.is_empty());
        assert!(!Locale::En.format(key, args).is_empty());
    }
}

#[test]
fn substitution_is_sanitized_and_never_interpreted_as_a_template() {
    let text = Locale::En.format(
        MessageKey::PortfolioRelation,
        &["{0}{}", "\x1b]0;attack\x07a\u{202e}", "link"],
    );
    assert_eq!(text, "{0}{} → a · link");
    assert_eq!(Locale::En.by_id("unknown\x1b[31m.key", &[]), "unknown.key");
    assert_eq!(Locale::En.text(MessageKey::ReadGap), "work.read_gap");
}

#[test]
fn locale_snapshot_is_atomic_and_unknown_falls_back() {
    let catalog = I18nCatalog::default();
    let before = catalog.locale();
    std::thread::scope(|scope| {
        scope.spawn(|| catalog.switch("zh-CN")).join().unwrap();
    });
    assert_eq!(before.text(MessageKey::FocusNone), "No focus");
    assert_eq!(catalog.locale().text(MessageKey::FocusNone), "无焦点");
    catalog.switch("unknown");
    assert_eq!(catalog.locale(), Locale::En);
}

#[test]
fn pseudo_locale_expands_visible_labels() {
    for key in [
        MessageKey::ApprovalSlash,
        MessageKey::CompileNotSent,
        MessageKey::Offline,
    ] {
        let en = Locale::En.text(key);
        let pseudo = Locale::Pseudo.text(key);
        assert!(pseudo.chars().count() * 10 >= en.chars().count() * 13);
        assert!(pseudo.contains(&en));
    }
}
