// Copyright (C) 2026-2027 Jun Mizutani
use settings_example::ui::Ui;
#[test]
fn normalize_every_crlf() {
    let mut ui = Ui::default();
    ui.apply(42);
    ui.show_error("A\r\nB\r\nC  ");
    assert_eq!(ui.error, "A\nB\nC");
    assert_eq!(ui.value, None);
}
