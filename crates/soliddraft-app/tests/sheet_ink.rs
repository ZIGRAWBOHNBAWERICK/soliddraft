//! The sheet is paper in every theme. A drawing with every kind of item on it is drawn
//! by the real app under each built-in theme, and the paper must come out the same,
//! pixel for pixel: an item that takes a colour from the theme fails here.
//!
//! One thing is held still for the comparison. egui keeps one font atlas for the window
//! and weights the edges of its glyphs for the theme, heavier in a dark one. The colour
//! of the text does not change with it.
//!
//! Skips itself when no GPU adapter is available (plain CI runners).

use egui::{Color32, Rect, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::drawing::DrawingAction;
use soliddraft_app::state::AppAction;
use soliddraft_app::theme::{self, Appearance, BuiltIn, Selection};
use soliddraft_drawing::display::{self, PAPER, Role};
use soliddraft_drawing::file::{FileMeta, to_bytes_with};
use soliddraft_drawing::{
    Annotation, AnnotationId, AnnotationKind, DanglingView, Drawing, HoleRow, Polygon, RevisionRow, Table, fixture,
    library,
};
use soliddraft_kernel_api::Point2;

fn gpu_available() -> bool {
    let _ = env_logger::try_init();
    let instance = egui_wgpu::wgpu::Instance::default();
    !pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all())).is_empty()
}

/// The sample bracket drawing with what it lacks added: a hatch, a balloon, a revision
/// table, a hole table and a view that is out of date. It already has hidden lines,
/// dimensions, a changed value, a dangling one, notes, a centre mark and a title block.
fn every_kind_of_item() -> Drawing {
    let mut drawing = fixture::bracket_a3();
    let sheet = &mut drawing.sheets[0];
    let square = [(-20.0, -4.0), (20.0, -4.0), (20.0, 4.0), (-20.0, 4.0)];
    sheet.views[0].geometry.hatch =
        vec![Polygon { outer: square.map(|(u, v)| Point2::new(u, v)).to_vec(), ..Default::default() }];

    let mut balloon: Annotation = sheet.annotations[0].clone();
    balloon.id = AnnotationId(900);
    balloon.body = AnnotationKind::Balloon { item: 3, number: String::new(), occurrence: String::new() };
    balloon.anchors.truncate(1);
    balloon.placement = Point2::new(60.0, 40.0);
    sheet.annotations.push(balloon);

    let mut revisions = Table::revision(Point2::new(230.0, 285.0));
    revisions.revisions.push(RevisionRow {
        revision: "B".into(),
        description: "Wider slot".into(),
        ..Default::default()
    });
    let hole = HoleRow { coordinates: Point2::new(30.0, 23.0), centre: Point2::new(30.0, 23.0), diameter: 9.0 };
    sheet.tables = vec![revisions, Table::hole(Point2::new(180.0, 110.0), sheet.views[1].id, vec![hole])];

    let stale = &mut sheet.views[2];
    stale.geometry.display_only = true;
    stale.geometry.source_digest = "older".into();
    let id = stale.id;
    drawing.refused_views.push(DanglingView { view: id, name: "Left view".into(), cause: "The part moved on".into() });
    drawing
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (theme::luminance(a), theme::luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn the_sheet_keeps_its_ink_under_every_theme() {
    if !gpu_available() {
        eprintln!("no GPU adapter; skipping the sheet ink test");
        return;
    }
    let dir = std::env::temp_dir().join(format!("soliddraft-sheet-ink-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let path = dir.join("every-item.dwdrw");
    let meta = FileMeta::new("fixture", Default::default());
    std::fs::write(&path, to_bytes_with(&every_kind_of_item(), &meta, false).unwrap()).unwrap();

    let mut harness =
        Harness::builder().with_size(vec2(1440.0, 900.0)).with_pixels_per_point(1.0).wgpu().build_eframe(|cc| {
            SolidDraftApp::new(cc, soliddraft_app::command_tools::board_bracket(), Automation::default())
        });
    harness.state_mut().state.push(AppAction::Drawing(DrawingAction::OpenFile(path)));
    harness.run_steps(8);
    // The fixture's part is nowhere to be found, which the banner over the sheet goes on saying.
    harness.state_mut().state.drawing.repair = None;
    let session = harness.state_mut().state.drawing.session.as_mut().expect("the drawing opens");
    session.show_grid = true;

    // Every role is on the sheet, so the comparison below covers each.
    let format = library::template(session.sheet().template.as_str());
    let stale = session.doc.stale_views();
    let list = display::layout(
        &session.doc.drawing,
        0,
        &display::Context { format, style: format.style_file(), stale: &stale, sheet_index: 0, sheet_count: 1 },
    );
    for role in [
        Role::Visible,
        Role::Hidden,
        Role::Centre,
        Role::Dimension,
        Role::Border,
        Role::Thin,
        Role::Text,
        Role::Label,
        Role::Hatch,
        Role::Error,
        Role::Changed,
        Role::Stale,
    ] {
        assert!(list.items.iter().any(|item| item.role() == role), "no {role:?} item to check");
    }

    let white = Color32::from_rgb(PAPER[0], PAPER[1], PAPER[2]);
    let mut first: Option<image::RgbaImage> = None;
    for builtin in BuiltIn::ALL {
        let mut appearance = Appearance::default();
        appearance.selected = Selection::BuiltIn(builtin);
        let ctx = harness.ctx.clone();
        harness.state_mut().state.set_appearance(&ctx, std::sync::Arc::new(appearance), false).unwrap();
        ctx.all_styles_mut(|style| style.visuals.text_options = egui::Visuals::light().text_options);
        harness.run_steps(6);
        assert_eq!(theme::active_theme_id(), builtin.tokens().id);

        // What floats over the sheet follows the theme and still reads there.
        let marked = contrast(theme::paper_accent(), white);
        assert!(marked >= 4.5, "{builtin:?}: a mark on the paper is {marked:.2}:1");
        // The banner over the sheet.
        let p = theme::palette();
        for (ground, name) in [(p.warn_soft, "warning"), (p.error_soft, "error")] {
            let ratio = contrast(p.ink, ground);
            assert!(ratio >= 4.5, "{builtin:?}: the {name} banner's words are {ratio:.2}:1");
        }

        let mut image = harness.render().expect("the sheet renders");
        // The banner has the theme's colours, so what it covers is left out.
        let banner = harness
            .query_all_by_label_contains(" cannot be found. There is no file at ")
            .next()
            .expect("the banner")
            .rect();
        let banner = banner.expand(2.0);
        for (x, y) in (banner.left() as u32..banner.right() as u32)
            .flat_map(|x| (banner.top() as u32..banner.bottom() as u32).map(move |y| (x, y)))
        {
            image.put_pixel(x, y, image::Rgba([255; 4]));
        }
        image.save(dir.join(format!("{}.png", builtin.tokens().id))).unwrap();
        let session = harness.state().state.drawing.session.as_ref().unwrap();
        let (width, height) = (420.0, 297.0);
        let paper = Rect::from_two_pos(
            session.camera.to_screen(session.canvas_rect, Point2::new(0.0, height)),
            session.camera.to_screen(session.canvas_rect, Point2::new(width, 0.0)),
        )
        // The edge itself is blended with the desk around it.
        .shrink(2.0);
        let sheet = image::imageops::crop_imm(
            &image,
            paper.left().ceil() as u32,
            paper.top().ceil() as u32,
            paper.width() as u32,
            paper.height() as u32,
        )
        .to_image();
        let Some(first) = &first else {
            assert!(sheet.pixels().filter(|p| p.0[..3] == [0, 0, 0]).count() > 500, "the ink is black");
            first = Some(sheet);
            continue;
        };
        let differ: Vec<_> =
            sheet.enumerate_pixels().filter(|(x, y, pixel)| first.get_pixel(*x, *y) != *pixel).collect();
        assert!(
            differ.is_empty(),
            "{builtin:?}: {} pixels of the sheet follow the theme, the first at {:?}; frames in {}",
            differ.len(),
            differ.first(),
            dir.display()
        );
    }
}
