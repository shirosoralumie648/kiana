use kiana_interactive::workbench::operations;

use std::collections::HashSet;

use operations::{
    a11y::{A11yRenderer, VisibleStatus},
    i18n::Locale,
};

#[test]
fn approval_acceptance_and_diff_have_unique_non_color_status() {
    let renderer = A11yRenderer {
        linear_mode: false,
        no_color: true,
    };
    assert!(!renderer.allows_color());
    let marks: HashSet<_> = VisibleStatus::ALL
        .iter()
        .map(|status| status.encoding().0)
        .collect();
    assert_eq!(marks.len(), VisibleStatus::ALL.len());
    for locale in [Locale::En, Locale::ZhCn, Locale::Pseudo] {
        for status in VisibleStatus::ALL {
            let output = renderer.status(locale, status);
            assert!(output.starts_with(status.encoding().0));
            assert!(!output.contains('\x1b'));
            assert!(output.chars().count() >= 3);
        }
    }
}

#[test]
fn monochrome_region_removes_untrusted_color_even_on_color_terminals() {
    let renderer = A11yRenderer {
        linear_mode: false,
        no_color: true,
    };
    let regions = operations::a11y::WorkbenchRegions {
        main_content: &["\x1b[31m! Risk\x1b[0m"],
        ..Default::default()
    };
    assert_eq!(renderer.render(Locale::En, &regions), "! Risk\n");
}
