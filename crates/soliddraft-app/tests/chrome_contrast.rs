//! Contrast of the text and the box outlines of every built-in theme.
use egui::Color32;
use soliddraft_app::theme::{self, Appearance, BuiltIn, Mode, Selection};

fn luminance(color: Color32) -> f64 {
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

fn contrast(foreground: Color32, background: Color32) -> f64 {
    let a = luminance(foreground);
    let b = luminance(background);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_reads_on_every_ground_and_a_box_stands_out_from_it() {
    for builtin in BuiltIn::ALL {
        let p = builtin.tokens().palette;
        let grounds =
            [p.chrome, p.ribbon, p.panel, p.panel_header, p.hover, p.chip, p.form_bg, p.selection_bg, p.field_bg];
        let read = |what: &str, text: Color32, ground: Color32| {
            let ratio = contrast(text, ground);
            assert!(ratio >= 4.5, "{builtin:?} {what} {text:?} on {ground:?}: {ratio:.2} to 1");
        };
        for ground in grounds {
            for (what, text) in [("ink", p.ink), ("muted", p.muted), ("accent", p.accent)] {
                read(what, text, ground);
            }
            for (what, text) in [("ok", p.ok), ("warn", p.warn), ("error", p.error)] {
                read(what, text, ground);
            }
        }
        for soft in [p.ok_soft, p.warn_soft, p.error_soft] {
            read("message", p.ink, soft);
        }
        read("hint", p.field_hint, p.field_bg);
        read("selection", p.selection_ink, p.selection_bg);
        read("accent button", p.on_accent, p.accent);
        read("prompt", p.command_prompt, p.command_line);
        for ground in [p.field_bg, p.panel, p.form_bg] {
            let ratio = contrast(p.field_line, ground);
            assert!(ratio >= 3.0, "{builtin:?} box outline on {ground:?}: {ratio:.2} to 1");
        }
    }
}

#[test]
fn themed_text_edits_keep_readable_text_and_hints() {
    let ctx = egui::Context::default();
    theme::install(&ctx, Mode::Light);
    let mut appearance = Appearance::default();
    for builtin in BuiltIn::ALL {
        appearance.selected = Selection::BuiltIn(builtin);
        theme::apply_appearance(&ctx, &appearance);
        let style = ctx.global_style();
        let visuals = &style.visuals;
        let fill = visuals.text_edit_bg_color();
        let hint = visuals.weak_text_color();
        assert_eq!(hint.a(), 255, "{builtin:?} hint cannot fade into the field");
        assert_eq!(visuals.extreme_bg_color, fill, "{builtin:?} has one ground for what is typed");
        assert!(contrast(hint, fill) >= 4.5, "{builtin:?} hint on {fill:?}");
        assert!(contrast(visuals.widgets.inactive.text_color(), fill) >= 4.5, "{builtin:?} text on {fill:?}");
    }
}
