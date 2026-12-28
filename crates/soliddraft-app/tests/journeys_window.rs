//! Whole journeys through what the window does: Preferences, saved settings, shortcuts, the
//! camera, sections, what shows, the tree, kept copies, recent files and display units.

use egui::{Key, Modifiers, Pos2, Rect, Vec2, pos2, vec2};
use glam::Vec3;
use soliddraft_app::commands::{KeyChord, ShortcutPreset, Shortcuts};
use soliddraft_app::document::{
    AxisKind, Command, DisplayMesh, Document, ExtrudeParams, PlaneKind, ProfileKind, Selection, SketchPlane, ViewItem,
};
use soliddraft_app::file;
use soliddraft_app::graphics::{CurvedSurfaces, Graphics, GraphicsPreset, SectionHatch};
use soliddraft_app::navigation::view_keys;
use soliddraft_app::navigation::{
    Action, Button, Chord, EventKind, Mods, NavEvent, NavigationSettings, Router, ZoomAnchor,
};
use soliddraft_app::preferences::{self, Change, Preferences};
use soliddraft_app::recovery::Recovery;
use soliddraft_app::section::{SectionPlane, State as Section};
use soliddraft_app::settings::{self, DocumentSettings, GridStyle, InstallKind, ReferenceDisplay};
use soliddraft_app::state::{AppAction, AppState, DisplayUnit};
use soliddraft_app::theme::{Appearance, Background, BuiltIn, Selection as ThemeChoice};
use soliddraft_app::tree_visibility;
use soliddraft_app::viewport::camera::{Camera, Framing, StandardView};
use soliddraft_app::viewport::scenes::Scene;
use soliddraft_app::viewport::{PickFilter, apply_navigation};
use soliddraft_document::recovery::file_name;
use soliddraft_document::{AutosavePolicy, DocKind};
use soliddraft_sketch::{P2, Sketch};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

static CONFIG: Mutex<()> = Mutex::new(());

/// An empty folder with the settings and the recent list pointed into it.
fn config(name: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let guard = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("soliddraft-window-journeys-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    file::set_config_dir(Some(dir.join("config")));
    (guard, dir)
}

/// Adds a block on the Top plane from a sketch, its middle at (x, y) and its foot at z = 0.
fn add_block(doc: &mut Document, middle: (f64, f64), size: (f64, f64, f64)) -> u64 {
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
    let id = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(middle.0, middle.1), size.0, size.1).unwrap();
    doc.apply(Command::EditSketch { id, sketch }).unwrap();
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams { sketch: Some(id), depth: size.2, ..Default::default() },
        via_assistant: false,
    })
    .unwrap();
    doc.selection = None;
    id
}

/// One block: x 15 to 25, y 5 to 11, z 0 to 4.
fn block() -> Document {
    let mut doc = Document::new("Block", soliddraft_app::startup::kernel());
    add_block(&mut doc, (20.0, 8.0), (10.0, 6.0, 4.0));
    doc
}

/// The block and a second body: x -12 to -8, y 2 to 4, z 0 to 9.
fn two_bodies() -> Document {
    let mut doc = block();
    doc.new_body();
    add_block(&mut doc, (-10.0, 3.0), (4.0, 2.0, 9.0));
    doc
}

/// The flat face that looks along the direction.
fn face_towards(doc: &Document, towards: [f64; 3]) -> Selection {
    doc.faces
        .iter()
        .map(|face| Selection::Face(face.id))
        .find(|&face| {
            doc.selection_plane(face).is_some_and(|plane| {
                let n = plane.normal;
                n.x * towards[0] + n.y * towards[1] + n.z * towards[2] > 0.999
            })
        })
        .expect("the block has a face on each side")
}

/// What the app holds after it took the window's changes.
#[derive(Clone, Debug, PartialEq)]
struct Held {
    navigation: NavigationSettings,
    display: ReferenceDisplay,
    grid: GridStyle,
    shortcuts: Shortcuts,
    autosave: AutosavePolicy,
    graphics: Graphics,
    appearance: Arc<Appearance>,
}

impl Held {
    /// Every setting away from its default.
    fn start() -> Self {
        let mut navigation = NavigationSettings::new(InstallKind::Existing);
        navigation.select_preset("solidworks").unwrap();
        navigation.set_override("solidworks", "orbit", drag(Button::Right)).unwrap();
        navigation.set_override("fusion", "pan", drag(Button::Right)).unwrap();
        navigation.wheel.invert = true;
        navigation.wheel.speed = 1.5;
        navigation.camera.orbit_sensitivity = 2.0;
        navigation.camera.pan_sensitivity = 0.5;
        navigation.camera.zoom_anchor = ZoomAnchor::Center;
        navigation.camera.transition_seconds = 0.5;
        navigation.keyboard_profile = "solidworks".into();
        let mut shortcuts = Shortcuts::for_preset(ShortcutPreset::Soliddraft);
        shortcuts.assign("view_right", spare_key()).unwrap();
        let mut appearance = Appearance::default();
        appearance.selected = ThemeChoice::BuiltIn(BuiltIn::GruvboxDark);
        Self {
            navigation,
            display: ReferenceDisplay {
                show_grid: false,
                show_floor: false,
                show_origin_planes: false,
                keep_origin_planes: true,
                always_show_origin_axes: false,
            },
            grid: GridStyle {
                strength: 0.5,
                follow_zoom: false,
                gap: 20.0,
                fixed_mm: 2.5,
                major_every: 4,
                color: Some(egui::Color32::from_rgb(10, 20, 30)),
            },
            shortcuts,
            autosave: AutosavePolicy { enabled: false, interval_seconds: 45, edits: 7 },
            graphics: Graphics { samples: 2, show_frame_rate: true, tint_preview: false, ..Default::default() },
            appearance: Arc::new(appearance),
        }
    }

    /// The window opened on these settings.
    fn window(&self) -> Preferences {
        let mut p = Preferences::new(&self.navigation, self.display, self.grid)
            .with_shortcuts(&self.shortcuts)
            .with_autosave(self.autosave)
            .with_appearance(self.appearance.clone());
        p.graphics = self.graphics;
        p.apply_now();
        p.take_changes();
        p
    }

    fn take(&mut self, p: &mut Preferences) {
        for change in p.take_changes() {
            match change {
                Change::Navigation(s) => self.navigation = s,
                Change::Display(d) => self.display = d,
                Change::Grid { style, .. } => self.grid = style,
                Change::Shortcuts(s) => self.shortcuts = s,
                Change::Autosave(a) => self.autosave = a,
                Change::Appearance { appearance, .. } => self.appearance = appearance,
                Change::Graphics(_) => {}
                other => panic!("nothing asked for {other:?}"),
            }
        }
        // The page changes the graphics in place.
        self.graphics = p.graphics;
    }
}

fn drag(button: Button) -> Chord {
    Chord { event: EventKind::Drag, buttons: vec![button], required: Mods::NONE, ..Default::default() }
}

/// A key press no command has.
fn spare_key() -> KeyChord {
    KeyChord::new(Modifiers { ctrl: true, alt: true, shift: true, ..Modifiers::NONE }, Key::F9)
}

type Edit = (&'static str, fn(&mut Preferences));

/// One change of each setting on each page, all to a value [`Held::start`] does not have.
const EDITS: &[Edit] = &[
    (preferences::MOUSE, |p| p.choose_preset("fusion").unwrap()),
    (preferences::MOUSE, |p| p.customize("orbit", drag(Button::Middle)).unwrap()),
    (preferences::ORBIT_ZOOM, |p| p.edit(|s| s.wheel.invert = false)),
    (preferences::ORBIT_ZOOM, |p| p.edit(|s| s.wheel.speed = 0.5)),
    (preferences::ORBIT_ZOOM, |p| p.edit(|s| s.camera.orbit_sensitivity = 0.7)),
    (preferences::ORBIT_ZOOM, |p| p.edit(|s| s.camera.pan_sensitivity = 1.7)),
    (preferences::ORBIT_ZOOM, |p| p.edit(|s| s.camera.zoom_anchor = ZoomAnchor::Cursor)),
    (preferences::ORBIT_ZOOM, |p| p.edit(|s| s.camera.transition_seconds = 0.1)),
    (preferences::VIEW_KEYS, |p| {
        p.choose_view_keys(view_keys::SOLIDDRAFT).unwrap();
    }),
    (preferences::GRID_AND_PLANES, |p| p.edit_display(|d| d.show_grid = true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_display(|d| d.show_floor = true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_display(|d| d.show_origin_planes = true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_display(|d| d.keep_origin_planes = false)),
    (preferences::GRID_AND_PLANES, |p| p.edit_display(|d| d.always_show_origin_axes = true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_grid(GridStyle { strength: 0.9, ..p.grid }, true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_grid(GridStyle { follow_zoom: true, ..p.grid }, true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_grid(GridStyle { gap: 30.0, ..p.grid }, true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_grid(GridStyle { fixed_mm: 0.1, ..p.grid }, true)),
    (preferences::GRID_AND_PLANES, |p| p.edit_grid(GridStyle { major_every: 9, ..p.grid }, true)),
    // Still being dragged.
    (preferences::GRID_AND_PLANES, |p| p.edit_grid(GridStyle { color: None, ..p.grid }, false)),
    (preferences::SHORTCUTS, |p| p.clear_shortcut("view_right")),
    (preferences::SHORTCUTS, |p| p.reset_shortcut("view_right")),
    (preferences::SHORTCUTS, |p| {
        p.assign_shortcut("view_right", KeyChord::plain(Key::T)).unwrap_err();
        assert!(p.swap_shortcut());
    }),
    (preferences::SHORTCUTS, |p| p.reset_all_shortcuts(ShortcutPreset::Fusion)),
    (preferences::GRAPHICS, |p| p.graphics.preset = GraphicsPreset::Quality),
    (preferences::GRAPHICS, |p| p.graphics.curved_surfaces = Some(CurvedSurfaces::Fine)),
    (preferences::GRAPHICS, |p| p.graphics.samples = 8),
    (preferences::GRAPHICS, |p| p.graphics.still_supersampling = true),
    (preferences::GRAPHICS, |p| p.graphics.show_view_angles = true),
    (preferences::GRAPHICS, |p| p.graphics.show_vertex_markers = true),
    (preferences::GRAPHICS, |p| p.graphics.quick_measurement = true),
    (preferences::GRAPHICS, |p| p.graphics.show_frame_rate = false),
    (preferences::GRAPHICS, |p| p.graphics.frame_rate_details = true),
    (preferences::GRAPHICS, |p| p.graphics.cosmetic_threads = false),
    (preferences::GRAPHICS, |p| p.graphics.sketch_halo = true),
    (preferences::GRAPHICS, |p| p.graphics.section_hatch = SectionHatch::Crosshatch),
    (preferences::GRAPHICS, |p| p.graphics.tint_preview = true),
    (preferences::GRAPHICS, |p| p.graphics.red_removal = false),
    (preferences::GRAPHICS, |p| p.graphics.hidden_selected_edges = true),
    (preferences::GRAPHICS, |p| p.graphics.xray_references = true),
    (preferences::GRAPHICS, |p| p.graphics.view_aligned_grid = true),
    (preferences::AUTOSAVE, |p| p.edit_autosave(AutosavePolicy { enabled: true, ..p.autosave }, true)),
    (preferences::AUTOSAVE, |p| p.edit_autosave(AutosavePolicy { interval_seconds: 300, ..p.autosave }, true)),
    (preferences::AUTOSAVE, |p| p.edit_autosave(AutosavePolicy { edits: 0, ..p.autosave }, true)),
];

#[test]
fn cancel_takes_back_each_preference_apply_keeps_it_and_restore_resets_its_page() {
    let start = Held::start();
    for (i, (page, edit)) in EDITS.iter().enumerate() {
        let what = format!("edit {i} on {page}");
        // Cancel alone.
        let (mut held, mut p) = (start.clone(), start.window());
        p.open_page(page);
        edit(&mut p);
        held.take(&mut p);
        let edited = held.clone();
        assert_ne!(edited, start, "{what} does nothing");
        assert!(!p.close_requested);
        p.cancel_and_close();
        held.take(&mut p);
        assert_eq!(held, start, "{what} was not taken back");
        assert!(p.close_requested, "{what}: Cancel closes");

        // Apply, every other edit of the page, then Cancel: back to what was applied.
        let (mut held, mut p) = (start.clone(), start.window());
        p.open_page(page);
        edit(&mut p);
        p.apply_now();
        held.take(&mut p);
        assert_eq!(held, edited, "{what}: Apply changes nothing more");
        assert!(!p.close_requested, "{what}: Apply leaves the window open");
        p.restore_page_defaults();
        held.take(&mut p);
        p.cancel_and_close();
        held.take(&mut p);
        assert_eq!(held, edited, "{what}: Cancel after Apply went too far");
    }

    // A value let go outside the slider is still handed over by OK.
    let (mut held, mut p) = (start.clone(), start.window());
    let policy = AutosavePolicy { enabled: true, interval_seconds: 90, edits: 3 };
    p.edit_autosave(policy, false);
    held.take(&mut p);
    assert_eq!(held.autosave, start.autosave, "nothing is saved during the drag");
    p.confirm_and_close();
    held.take(&mut p);
    assert_eq!(held, Held { autosave: policy, ..start });
    assert!(p.close_requested);

    restoring_resets_one_page();
}

/// Restore defaults puts back the open page and no other.
fn restoring_resets_one_page() {
    let start = Held::start();
    let after = |page: &str| {
        let (mut held, mut p) = (start.clone(), start.window());
        p.open_page(page);
        p.restore_page_defaults();
        held.take(&mut p);
        held
    };
    let fresh = NavigationSettings::new(InstallKind::Existing);

    // The chosen preset stays and loses its own changes; Fusion keeps its changed row.
    let mut navigation = start.navigation.clone();
    navigation.overrides.remove("solidworks");
    assert!(navigation.overrides.contains_key("fusion"));
    assert_eq!(after(preferences::MOUSE), Held { navigation, ..start.clone() });

    let mut navigation = start.navigation.clone();
    navigation.wheel = fresh.wheel;
    navigation.camera = fresh.camera;
    assert_eq!(after(preferences::ORBIT_ZOOM), Held { navigation, ..start.clone() });

    let mut navigation = start.navigation.clone();
    navigation.keyboard_profile = view_keys::SOLIDDRAFT.to_owned();
    assert_eq!(after(preferences::VIEW_KEYS), Held { navigation, ..start.clone() });

    let (display, grid) = (ReferenceDisplay::default(), GridStyle::default());
    assert_eq!(after(preferences::GRID_AND_PLANES), Held { display, grid, ..start.clone() });
    assert_eq!(after(preferences::GRAPHICS), Held { graphics: Graphics::default(), ..start.clone() });
    assert_eq!(after(preferences::AUTOSAVE), Held { autosave: AutosavePolicy::default(), ..start.clone() });
    assert_eq!(after(preferences::APPEARANCE), Held { appearance: Default::default(), ..start.clone() });

    let shortcuts = after(preferences::SHORTCUTS);
    assert_eq!(shortcuts.shortcuts, Shortcuts::for_preset(ShortcutPreset::Soliddraft));
    assert_eq!(shortcuts.navigation.wheel, start.navigation.wheel);

    // Cancel after the Appearance page's reset brings the dark theme back.
    let (mut held, mut p) = (start.clone(), start.window());
    p.open_page(preferences::APPEARANCE);
    p.restore_page_defaults();
    p.cancel_and_close();
    held.take(&mut p);
    assert_eq!(held, start);
}

#[test]
fn each_setting_saved_is_read_again_beside_the_others() {
    let (_guard, dir) = config("settings");
    let start = Held::start();
    settings::save_navigation(&start.navigation).unwrap();
    settings::save_reference_display(&start.display).unwrap();
    settings::save_grid_style(&start.grid).unwrap();
    settings::save_shortcuts(&start.shortcuts).unwrap();
    settings::save_graphics(&start.graphics).unwrap();
    let scene = Scene::ALL[Scene::ALL.len() - 1];
    settings::save_scene(scene).unwrap();
    // The gallery's own order, whatever order they were chosen in.
    settings::save_scene_favourites(&[Scene::ALL[2], Scene::ALL[0]]).unwrap();
    let mut appearance = Appearance::default();
    appearance.selected = ThemeChoice::BuiltIn(BuiltIn::HighContrast);
    appearance.background = Background::Color;
    settings::save_theme_preferences(&appearance).unwrap();
    let documents = DocumentSettings {
        autosave: start.autosave,
        recovery_folder: Some(dir.join("kept")),
        update_assemblies: false,
        ..Default::default()
    };
    settings::save_documents(&documents).unwrap();

    assert_eq!(settings::navigation(InstallKind::Existing), start.navigation);
    let view = settings::view();
    assert_eq!((view.references, view.grid, view.scene), (start.display, start.grid, scene));
    assert_eq!(settings::scene_favourites(), [Scene::ALL[0], Scene::ALL[2]]);
    assert_eq!(settings::shortcuts(), start.shortcuts);
    assert_eq!(settings::graphics(), start.graphics);
    assert_eq!(settings::theme_preferences(), appearance);
    assert_eq!(settings::documents(), documents);
    assert_eq!(settings::documents().recovery_folder(), Some(dir.join("kept")));

    // One switch at a time, so two that are mixed up show.
    let off = start.display;
    for display in [
        ReferenceDisplay { show_grid: true, ..off },
        ReferenceDisplay { show_floor: true, ..off },
        ReferenceDisplay { show_origin_planes: true, ..off },
        ReferenceDisplay { keep_origin_planes: false, ..off },
        ReferenceDisplay { always_show_origin_axes: true, ..off },
    ] {
        settings::save_reference_display(&display).unwrap();
        assert_eq!(settings::view().references, display);
        assert_eq!(settings::view().grid, start.grid);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn shortcuts_are_assigned_swapped_cleared_and_reset() {
    let (front, right, top) = ("view_front", "view_right", "view_top");
    let [f, r, t] = [Key::F, Key::R, Key::T].map(KeyChord::plain);
    let mut held = Held::start();
    held.shortcuts = Shortcuts::for_preset(ShortcutPreset::Soliddraft);
    let mut p = held.window();
    p.open_page(preferences::SHORTCUTS);
    let keys = |p: &Preferences| [front, right, top].map(|id| p.shortcuts.primary_chord(id));
    assert_eq!(keys(&p), [Some(f), Some(r), Some(t)], "the first letter of each view");

    // A key in use is not taken without asking.
    let conflict = p.assign_shortcut(right, t).unwrap_err();
    assert_eq!((conflict.command, conflict.chord, conflict.with.as_slice()), (right, t, [top].as_slice()));
    assert_eq!(keys(&p), [Some(f), Some(r), Some(t)]);
    p.cancel_shortcut_conflict();
    assert!(!p.swap_shortcut(), "nothing is left to swap");
    assert_eq!(keys(&p), [Some(f), Some(r), Some(t)]);
    assert!(p.take_changes().is_empty(), "nothing changed so far");

    p.assign_shortcut(right, t).unwrap_err();
    assert!(p.swap_shortcut());
    assert_eq!(keys(&p), [Some(f), Some(t), Some(r)], "the two trade keys");
    assert_eq!([front, right, top].map(|id| p.shortcuts.is_modified(id)), [false, true, true]);

    // Its own key is held by the other: reset asks, and the swap puts both back.
    p.reset_shortcut(right);
    assert_eq!(keys(&p), [Some(f), Some(t), Some(r)]);
    assert!(p.swap_shortcut());
    assert_eq!(keys(&p), [Some(f), Some(r), Some(t)]);
    assert_eq!([front, right, top].map(|id| p.shortcuts.is_modified(id)), [false; 3]);

    // Cleared: no key, no text, and the key is free for another command.
    p.clear_shortcut(right);
    assert_eq!(keys(&p), [Some(f), None, Some(t)]);
    assert_eq!(p.shortcuts.shortcut_text(right), None);
    p.assign_shortcut(top, r).unwrap();
    assert_eq!(keys(&p), [Some(f), None, Some(r)]);

    // With no key of its own to give back, a swap leaves the other command without one.
    p.assign_shortcut(right, f).unwrap_err();
    assert!(p.swap_shortcut());
    assert_eq!(keys(&p), [None, Some(f), Some(r)]);

    p.assign_shortcut(front, spare_key()).unwrap();
    assert_eq!(KeyChord::parse(&spare_key().text()), Some(spare_key()), "the text names the same key");
    assert_eq!(keys(&p), [Some(spare_key()), Some(f), Some(r)]);

    // The app holds what the window shows after every step.
    held.take(&mut p);
    assert_eq!(held.shortcuts, p.shortcuts);
    for preset in ShortcutPreset::ALL {
        p.assign_shortcut(front, spare_key()).unwrap();
        p.reset_all_shortcuts(preset);
        held.take(&mut p);
        assert_eq!(held.shortcuts, Shortcuts::for_preset(preset));
        assert_eq!(held.navigation.keyboard_profile, preset.id());
    }
}

/// Runs a turn to its end.
fn settle(camera: &mut Camera) {
    for _ in 0..1000 {
        if !camera.tick(0.05) {
            return;
        }
    }
    panic!("the view never comes to rest");
}

fn near(a: Vec3, b: Vec3, tolerance: f32) -> bool {
    (a - b).length() < tolerance
}

/// A window three times as wide as high, away from the screen's corner.
const WIDE: Rect = Rect { min: pos2(100.0, 50.0), max: pos2(1300.0, 450.0) };

/// The block's corners.
fn corners() -> impl Iterator<Item = Vec3> {
    [15.0, 25.0]
        .into_iter()
        .flat_map(|x| [5.0, 11.0].into_iter().flat_map(move |y| [0.0, 4.0].map(|z| Vec3::new(x, y, z))))
}

const BLOCK: (Vec3, Vec3) = (Vec3::new(15.0, 5.0, 0.0), Vec3::new(25.0, 11.0, 4.0));

#[test]
fn every_view_looks_from_its_side_and_fits_the_part() {
    let (third, half) = (3.0_f32.sqrt().recip(), 2.0_f32.sqrt().recip());
    // Where the eye is, what points right on the screen and what points up.
    let cases = [
        (StandardView::Front, Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (StandardView::Back, Vec3::Y, Vec3::NEG_X, Vec3::Z),
        (StandardView::Left, Vec3::NEG_X, Vec3::NEG_Y, Vec3::Z),
        (StandardView::Right, Vec3::X, Vec3::Y, Vec3::Z),
        (StandardView::Top, Vec3::Z, Vec3::X, Vec3::Y),
        (StandardView::Bottom, Vec3::NEG_Z, Vec3::X, Vec3::NEG_Y),
        // Up is square to the eye's direction (1, -1, 1) and to the right (1, 1, 0).
        (
            StandardView::Isometric,
            Vec3::new(third, -third, third),
            Vec3::new(half, half, 0.0),
            Vec3::new(-1.0, 1.0, 2.0) / 6.0_f32.sqrt(),
        ),
    ];
    for (view, eye, right, up) in cases {
        for orthographic in [false, true] {
            let mut camera = Camera::default();
            camera.orthographic = orthographic;
            camera.set_view(view);
            assert!(near(camera.heading(), eye, 1e-3), "{view:?} heads for its side at once");
            camera.fit(Some(BLOCK));
            settle(&mut camera);
            assert_eq!(camera.view_name, view.label());
            assert!(near(camera.direction(), eye, 2e-3), "{view:?} from {}", camera.direction());
            assert!(near(camera.right(), right, 2e-3), "{view:?} right {}", camera.right());
            assert!(near(camera.up(), up, 2e-3), "{view:?} up {}", camera.up());
            // The middle of the block is (20, 8, 2).
            let middle = camera.project(Vec3::new(20.0, 8.0, 2.0), WIDE).unwrap();
            assert!((middle - WIDE.center()).length() < 1.0, "{view:?} middle at {middle:?}");
            for corner in corners() {
                let at = camera.project(corner, WIDE).unwrap();
                assert!(WIDE.contains(at), "{view:?} cuts {corner} off at {at:?}");
            }
            // The ball round a 10 by 6 by 4 block is sqrt(152) across: the view holds it with
            // less than a quarter to spare.
            let shown = camera.mm_per_point(WIDE.height()) * WIDE.height() / 152.0_f32.sqrt();
            assert!((1.0..1.25).contains(&shown), "{view:?} shows {shown} balls");
        }
    }

    // Normal to a direction from any view, and nothing for no direction.
    for normal in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z, Vec3::new(0.6, 0.0, -0.8)] {
        let mut camera = Camera::default();
        camera.look_along(normal * 7.0);
        settle(&mut camera);
        assert!(near(camera.direction(), normal, 0.02), "normal to {normal} looks from {}", camera.direction());
        camera.look_along(Vec3::ZERO);
        assert!(!camera.tick(0.05), "no direction asks for no turn");
    }

    view_keys_turn_to_faces_and_views();
}

#[test]
fn fit_shows_the_whole_part_in_a_tall_window() {
    // A third as wide as high, as beside two open panels on an upright screen.
    let tall = Rect::from_min_size(pos2(20.0, 30.0), vec2(400.0, 1200.0));
    let mut camera = Camera::default();
    camera.set_view(StandardView::Front);
    camera.set_framing(Framing { top: 8.0, bottom: 84.0, height: tall.height(), width: tall.width() });
    camera.fit_framed(Some(BLOCK));
    settle(&mut camera);
    for corner in corners() {
        let at = camera.project(corner, tall).unwrap();
        assert!(tall.contains(at), "{corner} is cut off at {at:?}");
    }
}

#[test]
fn pan_zoom_and_orbit_follow_the_pointer() {
    let start = |orthographic| {
        let mut camera = Camera::default();
        camera.orthographic = orthographic;
        camera.distance = 80.0;
        camera.target = Vec3::new(20.0, 8.0, 2.0);
        camera.set_view(StandardView::Front);
        settle(&mut camera);
        camera
    };
    // On the plane through the target: 9 to the right and 4 up in the front view.
    let point = Vec3::new(29.0, 8.0, 6.0);
    for orthographic in [false, true] {
        let before = start(orthographic);
        let at = before.project(point, WIDE).unwrap();
        assert!(at.x > WIDE.center().x && at.y < WIDE.center().y, "right and up on the screen");
        let ndc = ((at.x - WIDE.center().x) / (WIDE.width() / 2.0), (WIDE.center().y - at.y) / (WIDE.height() / 2.0));
        for factor in [2.0, 0.5] {
            let mut camera = before.clone();
            camera.zoom(factor, Some(ndc), WIDE.aspect_ratio());
            let now = camera.project(point, WIDE).unwrap();
            assert!(
                (now - at).length() < 0.5,
                "zoom {factor}: the point under the pointer went from {at:?} to {now:?}"
            );
            let scale = before.mm_per_point(WIDE.height()) / camera.mm_per_point(WIDE.height());
            assert!((scale - factor).abs() < 1e-3, "zoom {factor} magnifies {scale} times");
            let mut centred = before.clone();
            centred.zoom(factor, None, WIDE.aspect_ratio());
            assert!(near(centred.target, before.target, 1e-4), "no pointer keeps the middle");
        }
        for by in [vec2(30.0, 0.0), vec2(0.0, -20.0), vec2(-45.0, 25.0)] {
            let mut camera = before.clone();
            camera.pan(by.x, by.y, WIDE.height());
            let now = camera.project(point, WIDE).unwrap();
            assert!((now - at - by).length() < 0.5, "a pan by {by:?} moved the part by {:?}", now - at);
        }
        // A point before the target goes with the hand, one behind it goes the other way.
        for (by, axis) in [(vec2(25.0, 0.0), 0), (vec2(-25.0, 0.0), 0), (vec2(0.0, 25.0), 1), (vec2(0.0, -25.0), 1)] {
            let mut camera = before.clone();
            camera.orbit(by.x, by.y);
            for (side, sign) in [(10.0, 1.0), (-10.0, -1.0)] {
                let p = before.target + before.direction() * side;
                let moved: Vec2 = camera.project(p, WIDE).unwrap() - before.project(p, WIDE).unwrap();
                assert!(moved[axis] * by[axis] * sign > 0.0, "orbit {by:?} moved a point at {side} by {moved:?}");
                assert!(moved[1 - axis].abs() < 0.5, "orbit {by:?} also moved it by {moved:?}");
            }
        }
    }

    // The same through the mouse, scaled by the user's settings.
    let mut nav = NavigationSettings::new(InstallKind::Existing);
    nav.select_preset("solidworks").unwrap();
    let before = start(true);
    let press = pos2(300.0, 200.0);
    let drag = |nav: &NavigationSettings, held: Modifiers, by: Vec2| {
        let (mut router, mut camera) = (Router::new(nav, false), before.clone());
        for event in [
            NavEvent::Modifiers(held),
            NavEvent::Press { button: Button::Middle, pos: press, inside: true, time: 0.0 },
            NavEvent::Move(press + by),
        ] {
            let routed = router.handle(event);
            assert!(!apply_navigation(&mut camera, &routed, &router, nav, WIDE, Some(press)));
        }
        camera
    };
    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    for (pan, orbit) in [(1.0, 1.0), (0.5, 2.0), (2.0, 0.5)] {
        let mut set = nav.clone();
        set.camera.pan_sensitivity = pan;
        set.camera.orbit_sensitivity = orbit;
        let by = vec2(40.0, -24.0);
        let moved = drag(&set, ctrl, by).project(point, WIDE).unwrap() - before.project(point, WIDE).unwrap();
        assert!((moved - by * pan).length() < 0.5, "pan at {pan} moved by {moved:?}");
        let turn = |set: &NavigationSettings| drag(set, Modifiers::NONE, by).yaw - before.yaw;
        assert!((turn(&set) / turn(&nav) - orbit).abs() < 1e-3, "orbit at {orbit}");
    }

    let wheel = |nav: &NavigationSettings, pointer: Option<Pos2>| {
        let (mut router, mut camera) = (Router::new(nav, false), before.clone());
        let routed = router.handle(NavEvent::Wheel { lines: 2.0 });
        apply_navigation(&mut camera, &routed, &router, nav, WIDE, pointer);
        camera
    };
    let at = before.project(point, WIDE).unwrap();
    let magnified = |camera: &Camera| before.distance / camera.distance;
    let plain = wheel(&nav, Some(at));
    assert!((magnified(&plain) - 1.0).abs() > 0.05, "the wheel zooms");
    assert!((plain.project(point, WIDE).unwrap() - at).length() < 0.5, "about the pointer");
    let mut set = nav.clone();
    set.wheel.invert = true;
    let inverted = magnified(&wheel(&set, Some(at)));
    assert!((inverted * magnified(&plain) - 1.0).abs() < 1e-3, "the other way by as much");
    let mut set = nav.clone();
    set.wheel.speed = 2.0;
    let fast = magnified(&wheel(&set, Some(at)));
    assert!((fast - magnified(&plain).powi(2)).abs() < 1e-3, "twice the speed is two turns");
    let mut set = nav.clone();
    set.camera.zoom_anchor = ZoomAnchor::Center;
    assert!(near(wheel(&set, Some(at)).target, before.target, 1e-4), "about the middle");
    assert!(near(wheel(&nav, Some(pos2(50.0, 20.0))).target, before.target, 1e-4), "a pointer outside the view");
}

/// The view keys turn to a picked face, then to its other side, and to each standard view.
fn view_keys_turn_to_faces_and_views() {
    let mut state = AppState::new(block());
    for towards in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        state.doc.selection = Some(face_towards(&state.doc, towards));
        let n = Vec3::from_array(towards.map(|v| v as f32));
        state.viewport.camera = Camera::default();
        for (press, side) in [1.0, -1.0, 1.0].into_iter().enumerate() {
            view_keys::run(&mut state, Action::NormalToggle);
            settle(&mut state.viewport.camera);
            let from = state.viewport.camera.direction();
            assert!(near(from, n * side, 0.02), "press {press} on {n} looks from {from}");
        }
        for _ in 0..2 {
            view_keys::run(&mut state, Action::NormalOrNearest);
            settle(&mut state.viewport.camera);
            assert!(near(state.viewport.camera.direction(), n, 0.02), "this key stays on the face's side");
        }
    }

    state.doc.selection = None;
    state.take_actions();
    // Seen from a little beside each side, the nearest view is that side's.
    for view in [
        StandardView::Front,
        StandardView::Back,
        StandardView::Left,
        StandardView::Right,
        StandardView::Top,
        StandardView::Bottom,
    ] {
        state.viewport.camera.look_along(Camera::direction_of(view) + Vec3::new(0.2, 0.3, 0.1));
        view_keys::run(&mut state, Action::NormalOrNearest);
        let asked = state.take_actions();
        assert!(matches!(asked.as_slice(), [AppAction::SetView(v)] if *v == view), "near {view:?}");
    }
    for (action, view) in [
        (Action::Front, StandardView::Front),
        (Action::Back, StandardView::Back),
        (Action::Left, StandardView::Left),
        (Action::Right, StandardView::Right),
        (Action::Top, StandardView::Top),
        (Action::Bottom, StandardView::Bottom),
        (Action::Isometric, StandardView::Isometric),
        (Action::DefaultView, StandardView::Isometric),
    ] {
        view_keys::run(&mut state, action);
        let asked = state.take_actions();
        assert!(matches!(asked.as_slice(), [AppAction::SetView(v)] if *v == view), "{action:?}");
    }
}

/// The section's mesh once its cut is made.
fn cut(section: &mut Section, doc: &Document) -> Arc<DisplayMesh> {
    let ctx = egui::Context::default();
    let started = Instant::now();
    loop {
        section.refresh(doc, &ctx);
        if let Some(mesh) = section.mesh(doc) {
            return mesh;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "the section never came");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn volume(mesh: &DisplayMesh) -> f64 {
    let corner = |i: u32| mesh.positions[i as usize];
    let six: f64 = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&[a, b, c]| f64::from(corner(a).dot(corner(b).cross(corner(c)))))
        .sum();
    six.abs() / 6.0
}

#[test]
fn a_section_keeps_the_right_side_of_each_plane() {
    let mut doc = block();
    let mut section = Section::default();
    // Turned on over each plane, it starts through the middle (20, 8, 2).
    for (plane, middle) in [(SectionPlane::XY, 2.0), (SectionPlane::YZ, 20.0), (SectionPlane::ZX, 8.0)] {
        section.plane = plane;
        section.toggle(&doc);
        assert!(section.enabled);
        assert!((section.offset - middle).abs() < 1e-4, "{plane:?} starts at {}", section.offset);
        section.toggle(&doc);
        assert!(!section.enabled && section.mesh(&doc).is_none(), "off shows no section");
    }

    // A picked face after those starts on the face itself, not at the last plane's distance.
    let [top, right, left] = [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]].map(|n| face_towards(&doc, n));
    let on = |selection: Selection| match selection {
        Selection::Face(face) => SectionPlane::Face(face),
        other => panic!("{other:?} is no face"),
    };
    doc.selection = Some(top);
    section.toggle(&doc);
    assert_eq!(section.plane, on(top));
    assert!(section.offset.abs() < 1e-9, "the last offset is gone");
    doc.selection = None;

    // The plane, its offset, the axis it is square to, and what stays below the plane.
    // The block is x 15 to 25, y 5 to 11, z 0 to 4: 240 in all.
    let cases = [
        (SectionPlane::XY, 1.0, 2, (0.0, 1.0), 10.0 * 6.0 * 1.0),
        (SectionPlane::YZ, 18.0, 0, (15.0, 18.0), 3.0 * 6.0 * 4.0),
        (SectionPlane::ZX, 9.0, 1, (5.0, 9.0), 10.0 * 4.0 * 4.0),
        // One millimetre into the top, four into the right and four into the left.
        (on(top), -1.0, 2, (0.0, 3.0), 10.0 * 6.0 * 3.0),
        (on(right), -4.0, 0, (15.0, 21.0), 6.0 * 6.0 * 4.0),
        (on(left), -4.0, 0, (19.0, 25.0), 6.0 * 6.0 * 4.0),
    ];
    let whole: [(f32, f32); 3] = [(15.0, 25.0), (5.0, 11.0), (0.0, 4.0)];
    for (plane, offset, axis, kept, below) in cases {
        for flip in [false, true] {
            section.plane = plane;
            section.offset = offset;
            section.flip = flip;
            let mesh = cut(&mut section, &doc);
            // Flipped, the rest stays: the ends that were cut away and the plane.
            let (from, to) = whole[axis];
            let rest = if kept.0 - from < 0.01 { (kept.1, to) } else { (from, kept.0) };
            let expected = if flip { rest } else { kept };
            let (lo, hi) = mesh.bounds().unwrap();
            assert!(
                (lo[axis] - expected.0).abs() < 1e-3 && (hi[axis] - expected.1).abs() < 1e-3,
                "{plane:?} at {offset}, flip {flip}: {} to {}, not {expected:?}",
                lo[axis],
                hi[axis]
            );
            let expected = if flip { 240.0 - below } else { below };
            assert!((volume(&mesh) - expected).abs() < 0.05, "{plane:?}, flip {flip}: {}", volume(&mesh));
        }
    }

    // Both bodies are cut. The second is 4 by 2 by 9 on the other side of the origin.
    let doc = two_bodies();
    let mut section = Section::default();
    section.toggle(&doc);
    for (plane, offset, flip, expected) in [
        (SectionPlane::XY, 5.0, false, 240.0 + 4.0 * 2.0 * 5.0),
        (SectionPlane::XY, 5.0, true, 4.0 * 2.0 * 4.0),
        (SectionPlane::YZ, 0.0, false, 72.0),
        (SectionPlane::YZ, 0.0, true, 240.0),
        (SectionPlane::ZX, 3.0, false, 4.0 * 1.0 * 9.0),
    ] {
        section.plane = plane;
        section.offset = offset;
        section.flip = flip;
        let found = volume(&cut(&mut section, &doc));
        assert!((found - expected).abs() < 0.05, "{plane:?} at {offset}, flip {flip}: {found}");
    }
}

#[test]
fn hiding_and_picking_reach_only_what_was_chosen() {
    let mut state = AppState::new(two_bodies());
    state.viewport.references = ReferenceDisplay::default();
    let bodies = state.doc.model().live_bodies();
    assert_eq!(bodies.len(), 2);
    for (i, &(key, body)) in bodies.iter().enumerate() {
        tree_visibility::toggle(&mut state, ViewItem::Body(key));
        let hidden = tree_visibility::visible(&state).hidden_bodies;
        assert!(hidden.len() == 1 && hidden.contains(&body), "body {i} alone is hidden");
        assert!(!tree_visibility::shown(&state, ViewItem::Body(key)));
        assert!(tree_visibility::shown(&state, ViewItem::Body(bodies[1 - i].0)));
        tree_visibility::toggle(&mut state, ViewItem::Body(key));
        assert!(tree_visibility::visible(&state).hidden_bodies.is_empty());
    }
    // A part with bodies shows no plane until asked for, and every axis until told not to.
    assert_eq!(tree_visibility::visible(&state).planes, [false; 3]);
    assert_eq!(tree_visibility::visible(&state).axes, [true; 3]);
    for i in 0..3 {
        let only = [0, 1, 2].map(|j| i == j);
        tree_visibility::toggle(&mut state, ViewItem::Plane(PlaneKind::ALL[i]));
        tree_visibility::toggle(&mut state, ViewItem::Axis(AxisKind::ALL[i]));
        assert_eq!(tree_visibility::visible(&state).planes, only);
        assert_eq!(tree_visibility::visible(&state).axes, only.map(|hidden| !hidden));
        tree_visibility::toggle(&mut state, ViewItem::Plane(PlaneKind::ALL[i]));
        tree_visibility::toggle(&mut state, ViewItem::Axis(AxisKind::ALL[i]));
        assert_eq!(tree_visibility::visible(&state).planes, [false; 3]);
        assert_eq!(tree_visibility::visible(&state).axes, [true; 3]);
        // No choice of its own: the plane follows the settings again.
        state.doc.set_view_choice(ViewItem::Plane(PlaneKind::ALL[i]), None);
    }
    state.viewport.references.keep_origin_planes = true;
    assert_eq!(tree_visibility::visible(&state).planes, [true; 3]);
    state.viewport.references.show_origin_planes = false;
    assert_eq!(tree_visibility::visible(&state).planes, [false; 3], "kept on, but switched off");

    let sketches: Vec<_> = state.doc.features.iter().filter(|f| f.is_sketch()).map(|f| f.id).collect();
    assert_eq!(sketches.len(), 2);
    let before = tree_visibility::visible(&state).sketches;
    for &sketch in &sketches {
        let was = before.contains(&sketch);
        tree_visibility::toggle(&mut state, ViewItem::Feature(sketch));
        let now = tree_visibility::visible(&state).sketches;
        for other in &sketches {
            assert_eq!(now.contains(other), if *other == sketch { !was } else { before.contains(other) });
        }
        tree_visibility::toggle(&mut state, ViewItem::Feature(sketch));
    }

    // What a click takes under each filter: the thing itself, else its body, else nothing.
    let face = face_towards(&state.doc, [0.0, 0.0, 1.0]);
    let edge = Selection::Edge(state.doc.edges[0].id);
    for faces in [false, true] {
        for edges in [false, true] {
            for bodies in [false, true] {
                let filter = PickFilter { faces, edges, bodies };
                let body = bodies.then_some(Selection::Body);
                assert_eq!(filter.selection(Some(face)), if faces { Some(face) } else { body }, "{filter:?}");
                assert_eq!(filter.selection(Some(edge)), if edges { Some(edge) } else { body }, "{filter:?}");
                assert_eq!(filter.selection(Some(Selection::Body)), body, "{filter:?}");
                assert_eq!(filter.selection(None), None);
            }
        }
    }
}

#[test]
fn the_tree_renames_reorders_suppresses_and_rolls_back_with_undo() {
    let mut doc = Document::new("Steps", soliddraft_app::startup::kernel());
    // Three blocks on one middle, each narrower and taller than the last.
    for (width, height, depth) in [(10.0, 6.0, 4.0), (8.0, 5.0, 7.0), (4.0, 3.0, 9.0)] {
        doc.apply(Command::AddExtrude {
            params: ExtrudeParams { profile: ProfileKind::Rectangle { width, height }, depth, ..Default::default() },
            via_assistant: false,
        })
        .unwrap();
    }
    let ids: Vec<_> = doc.features.iter().map(|f| f.id).collect();
    let [a, b, c] = ids[..] else { panic!("three features, not {}", ids.len()) };
    // Each block adds only what stands above the one before: 240, then 8 x 5 x 3, then 4 x 3 x 2.
    let all = 240.0 + 120.0 + 24.0;
    // The command, its name in Undo, the order after it, and the volume; none is no body.
    let cases = [
        (Command::Rename { id: b, name: "Middle step".into() }, "Rename", [a, b, c], Some(all)),
        (Command::Suppress { id: a, suppressed: true }, "Suppress", [a, b, c], Some(8.0 * 5.0 * 7.0 + 24.0)),
        (Command::Suppress { id: b, suppressed: true }, "Suppress", [a, b, c], Some(240.0 + 4.0 * 3.0 * 5.0)),
        (Command::Suppress { id: c, suppressed: true }, "Suppress", [a, b, c], Some(240.0 + 120.0)),
        (Command::Reorder { id: c, index: 0 }, "Reorder", [c, a, b], Some(all)),
        (Command::Reorder { id: a, index: 1 }, "Reorder", [b, a, c], Some(all)),
        (Command::Reorder { id: a, index: 2 }, "Reorder", [b, c, a], Some(all)),
        (Command::Rollback(Some(0)), "Roll back", [a, b, c], None),
        (Command::Rollback(Some(1)), "Roll back", [a, b, c], Some(240.0)),
        (Command::Rollback(Some(2)), "Roll back", [a, b, c], Some(240.0 + 120.0)),
    ];
    let seen = |doc: &Document| {
        let order: Vec<_> = doc.features.iter().map(|f| f.id).collect();
        let volume = doc.display_body().map(|b| doc.kernel().mass_properties(b).unwrap().volume.without_mark());
        (order, volume)
    };
    let same = |doc: &Document, order: [u64; 3], volume: Option<f64>, what: &str| {
        let (found, weight) = seen(doc);
        assert_eq!(found, order, "{what}");
        match (weight, volume) {
            (Some(w), Some(v)) => assert!((w - v).abs() < 1e-6, "{what}: {w}, not {v}"),
            (w, v) => assert_eq!(w, v, "{what}"),
        }
    };
    let first_name = doc.feature(b).unwrap().name.clone();
    for (command, label, order, volume) in cases {
        let what = format!("{command:?}");
        doc.apply(command.clone()).unwrap();
        same(&doc, order, volume, &what);
        if let Command::Suppress { id, .. } = command {
            for f in &doc.features {
                assert_eq!(f.suppressed, f.id == id, "{what} suppresses that one alone");
            }
        }
        if matches!(command, Command::Rename { .. }) {
            assert_eq!(doc.feature(b).unwrap().name, "Middle step");
            assert!(doc.features.iter().filter(|f| f.name == "Middle step").count() == 1);
        }
        assert_eq!(doc.undo_label(), Some(label), "{what}");
        assert_eq!(doc.redo_label(), None, "{what}: a new change ends redo");
        assert_eq!(doc.undo().unwrap(), label);
        same(&doc, [a, b, c], Some(all), &format!("{what} undone"));
        assert_eq!(doc.feature(b).unwrap().name, first_name);
        assert!(doc.features.iter().all(|f| !f.suppressed));
        assert_eq!(doc.redo_label(), Some(label));
        assert_ne!(doc.undo_label(), Some(label), "what is left to undo is the block before");
        assert_eq!(doc.redo().unwrap(), label);
        same(&doc, order, volume, &format!("{what} redone"));
        doc.undo().unwrap();
    }

    // Moved first, then rolled back behind it: only the 4 x 3 x 9 block is built.
    doc.apply(Command::Reorder { id: c, index: 0 }).unwrap();
    doc.apply(Command::Rollback(Some(1))).unwrap();
    same(&doc, [c, a, b], Some(108.0), "the moved block alone");
    doc.apply(Command::Rollback(None)).unwrap();
    same(&doc, [c, a, b], Some(all), "rolled to the end");
    doc.apply(Command::Suppress { id: a, suppressed: true }).unwrap();
    doc.apply(Command::Suppress { id: a, suppressed: false }).unwrap();
    assert_eq!(doc.undo_label(), Some("Unsuppress"));
    same(&doc, [c, a, b], Some(all), "built again");
}

#[test]
fn copies_are_written_when_due_and_offered_newest_first() {
    let (_guard, dir) = config("recovery");
    let edit = |doc: &mut Document, depth: f64| {
        doc.apply(Command::AddExtrude { params: ExtrudeParams { depth, ..Default::default() }, via_assistant: false })
            .unwrap();
    };
    // On or off, seconds, edits; then the edits made, the time since the first, and whether
    // a copy is there.
    for (case, (enabled, interval_seconds, edits, made, after_ms, expected)) in [
        (true, 60, 3, 2, 59_000, false),
        (true, 60, 3, 3, 0, true),
        (true, 60, 3, 1, 60_000, true),
        (true, 60, 0, 4, 59_000, false),
        (true, 60, 0, 1, 60_000, true),
        (true, 60, 1, 0, 90_000, false),
        (false, 60, 1, 3, 90_000, false),
    ]
    .into_iter()
    .enumerate()
    {
        let root = dir.join(format!("due-{case}"));
        std::fs::create_dir_all(&root).unwrap();
        let mut session = Recovery::start(&root, AutosavePolicy { enabled, interval_seconds, edits }).unwrap();
        let mut doc = Document::new("Due", soliddraft_app::startup::kernel());
        let start = Instant::now();
        session.tick(&doc, None, "test", start);
        for i in 0..made {
            edit(&mut doc, 3.0 + f64::from(i));
            session.tick(&doc, None, "test", start);
        }
        session.tick(&doc, None, "test", start + Duration::from_millis(after_ms));
        session.flush();
        let copy = session.folder().join(file_name(doc.model().id(), DocKind::Part));
        assert_eq!(copy.exists(), expected, "case {case}");
        assert!(session.failures.is_empty(), "{:?}", session.failures);
        session.close();
    }

    // Three sessions end without quitting, one after the other.
    let root = dir.join("crashes");
    std::fs::create_dir_all(&root).unwrap();
    let policy = AutosavePolicy { enabled: true, interval_seconds: 3600, edits: 1 };
    for (i, name) in ["First", "Second", "Third"].into_iter().enumerate() {
        let mut session = Recovery::start(&root, policy).unwrap();
        assert_eq!(session.offers.len(), i, "the earlier copies wait for an answer");
        let mut doc = Document::new(name, soliddraft_app::startup::kernel());
        // The first has one block, the second two, the third three.
        for depth in 0..=i {
            edit(&mut doc, 5.0 + depth as f64);
        }
        session.tick(&doc, None, "test", Instant::now());
        session.flush();
        drop(session);
        std::thread::sleep(Duration::from_millis(5));
    }
    let names = |session: &Recovery| session.offers.iter().map(|c| c.record.name.clone()).collect::<Vec<_>>();
    let mut session = Recovery::start(&root, policy).unwrap();
    assert!(session.show && session.has_offers());
    assert_eq!(names(&session), ["Third", "Second", "First"]);
    // The middle one is thrown away, file and all.
    let unwanted = session.offers[1].file.clone();
    session.discard(&unwanted).unwrap();
    assert!(!unwanted.exists());
    assert_eq!(names(&session), ["Third", "First"]);
    // Quitting without an answer keeps the other two for the next start.
    session.close();
    let mut session = Recovery::start(&root, policy).unwrap();
    assert_eq!(names(&session), ["Third", "First"]);
    let wanted = session.offers[1].file.clone();
    let (record, back) = session
        .restore(&wanted, |record, bytes| {
            file::open_bytes(&record.name, bytes, soliddraft_app::startup::kernel(), None)
        })
        .unwrap();
    assert_eq!((record.name.as_str(), back.features.len()), ("First", 1));
    assert_eq!(names(&session), ["Third"], "a restored copy is no longer offered");
    session.close();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recent_files_are_listed_once_and_newest_first() {
    let (_guard, dir) = config("recent");
    let names = || -> Vec<String> {
        file::recent().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
    };
    let path = |i: usize| dir.join(format!("part {i}.dwprt"));
    let named = |list: &[usize]| list.iter().map(|i| format!("part {i}.dwprt")).collect::<Vec<_>>();
    assert!(names().is_empty(), "a fresh install has none");
    let remember = |part: &Path| {
        std::fs::write(part, b"part").unwrap();
        file::remember(part);
    };
    remember(&path(0));
    assert_eq!(names(), named(&[0]));
    for i in 1..10 {
        remember(&path(i));
    }
    // Eight are kept: the two oldest went.
    assert_eq!(names(), named(&[9, 8, 7, 6, 5, 4, 3, 2]));
    for (again, expected) in [
        (9, [9, 8, 7, 6, 5, 4, 3, 2]),
        (5, [5, 9, 8, 7, 6, 4, 3, 2]),
        (2, [2, 5, 9, 8, 7, 6, 4, 3]),
        (0, [0, 2, 5, 9, 8, 7, 6, 4]),
    ] {
        file::remember(&path(again));
        assert_eq!(names(), named(&expected), "part {again} opened again");
    }
    std::fs::remove_file(path(9)).unwrap();
    assert_eq!(names(), named(&[0, 2, 5, 8, 7, 6, 4]), "a deleted file is not offered");
    file::finish_recent();
    assert_eq!(names(), named(&[0, 2, 5, 8, 7, 6, 4]), "the same from the disk");
    let row = soliddraft_app::recent::from_file(&path(5));
    assert_eq!((row.name.as_str(), row.title()), ("part 5.dwprt", "part 5"));
    assert_eq!(row.location, dir.display().to_string());
    file::forget_all();
    file::finish_recent();
    assert!(names().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lengths_read_the_same_in_every_display_unit() {
    // 9144 mm is 10 yards, 30 feet and 360 inches.
    let cases = [
        (DisplayUnit::Mm, "mm", "Millimeters", 9144.0),
        (DisplayUnit::Cm, "cm", "Centimeters", 914.4),
        (DisplayUnit::M, "m", "Meters", 9.144),
        (DisplayUnit::In, "in", "Inches", 360.0),
        (DisplayUnit::Ft, "ft", "Feet", 30.0),
        (DisplayUnit::Yd, "yd", "Yards", 10.0),
    ];
    for unit in DisplayUnit::ALL {
        let mut listed = cases.iter().filter(|case| case.0 == unit);
        let (_, short, name, value) = *listed.next().expect("a unit without a case");
        assert_eq!((unit.short(), unit.name()), (short, name));
        assert!((unit.from_mm(9144.0) - value).abs() < 1e-9, "{unit:?}");
        assert!((unit.from_mm(-9144.0) + value).abs() < 1e-9, "{unit:?} below zero");
        assert!((unit.from_mm(9144.0) * unit.mm_per_unit() - 9144.0).abs() < 1e-9, "{unit:?} back again");
    }
    assert_eq!(DisplayUnit::ALL.len(), cases.len());
}
