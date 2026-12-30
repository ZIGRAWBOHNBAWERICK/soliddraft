//! Autosave, crash recovery and backups, driven the way the app drives them each frame,
//! without a window. A crash is a session dropped without `close`: its folder and
//! copies stay, and its lock is released as the operating system releases it when a
//! process dies.

use soliddraft_app::document::{Command, Document, ExtrudeParams, PlaneKind, ProfileKind};
use soliddraft_app::drawing::document::DrawingDoc;
use soliddraft_app::file;
use soliddraft_app::recovery::Recovery;
use soliddraft_document::recovery::file_name;
use soliddraft_document::{AutosavePolicy, DocKind, Standing};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const KERNEL: &str = "catallax test";

/// One config folder for the whole test binary: saves read the backup settings and
/// write the recent list there.
fn config() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("soliddraft-recovery-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        file::set_config_dir(Some(dir.clone()));
        dir
    })
}

fn folder(name: &str) -> PathBuf {
    config();
    let dir = std::env::temp_dir().join(format!("soliddraft-recovery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn block(depth: f64) -> Command {
    Command::AddExtrude {
        params: ExtrudeParams {
            sketch: None,
            profile: ProfileKind::Rectangle { width: 40.0, height: 30.0 },
            plane: PlaneKind::Top,
            depth,
            flip: false,
            end: Default::default(),
            draft: None,
            ..Default::default()
        },
        via_assistant: false,
    }
}

fn part() -> Document {
    let mut doc = Document::new("Bracket", soliddraft_app::startup::kernel());
    doc.apply(block(10.0)).unwrap();
    doc
}

fn sessions(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("session-"))
        .collect();
    found.sort();
    found
}

fn restore_then_quit(kind: DocKind, refused: bool) {
    use egui_kittest::Harness;
    use soliddraft_app::app::{Automation, SolidDraftApp};
    use soliddraft_app::state::AppAction;
    use soliddraft_document::manifest::{Entry, Manifest, Section, write_package};
    use soliddraft_document::recovery::Record;
    use std::io::{Cursor, Read};

    let root = folder(&format!("restore-{kind:?}-{refused}"));
    let doc = part();
    let drawing = DrawingDoc::new(soliddraft_drawing::fixture::bracket_a3());
    let bytes = match kind {
        DocKind::Part => doc.model().to_bytes().unwrap(),
        DocKind::Drawing => drawing.to_bytes(KERNEL, false).unwrap(),
        _ => unreachable!(),
    };
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let manifest: Manifest = serde_json::from_reader(zip.by_name("manifest.json").unwrap()).unwrap();
    let record = Record::new(manifest.id, kind, "Future work", None, manifest.semantic_hash.clone());
    let mut entries = Vec::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        if entry.name().unwrap() == "manifest.json" {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.push(Entry::new(entry.name().unwrap().into_owned(), bytes));
    }
    let mut manifest = manifest;
    if refused {
        manifest.sections.push(Section::required("future.json"));
        entries.push(Entry::new("future.json", b"{}".as_slice()));
    }
    let bytes = write_package(&manifest, &entries).unwrap();
    let ended = root.join("session-1-ended");
    std::fs::create_dir_all(&ended).unwrap();
    std::fs::write(ended.join("session.lock"), b"").unwrap();
    let original = soliddraft_document::recovery::encode(&record, &bytes).unwrap();
    std::fs::write(ended.join(file_name(record.id, kind)), &original).unwrap();

    let mut app = Harness::builder().build_eframe(move |cc| SolidDraftApp::new(cc, doc, Automation::default()));
    app.state_mut().start_recovery(&root, AutosavePolicy::default());
    app.run_steps(2);
    let before = app.state().state.doc.model().semantic_hash();
    let offer = app.state().state.recovery.as_ref().unwrap().offers[0].file.clone();
    app.state_mut().state.push(AppAction::RestoreRecovery(offer));
    app.run_steps(2);
    if refused {
        let note = &app.state().state.note.as_ref().unwrap().text;
        assert!(note.contains("needs a newer SolidDraft"), "{note}");
        assert_eq!(app.state().state.doc.model().semantic_hash(), before);
        assert!(app.state().state.drawing.session.is_none());
    } else {
        assert!(app.state().state.recovery.as_ref().unwrap().offers.is_empty());
        let saved = root.join(format!("restored.{}", kind.extension()));
        let action = match kind {
            DocKind::Part => AppAction::SaveAs(Some(saved.clone())),
            DocKind::Drawing => AppAction::Drawing(soliddraft_app::drawing::DrawingAction::Save(Some(saved.clone()))),
            _ => unreachable!(),
        };
        app.state_mut().state.push(action);
        app.run_steps(2);
        assert_eq!(soliddraft_document::identify_file(&saved).unwrap().id, record.id);
    }
    app.state_mut().state.recovery.take().unwrap().close();
    drop(app);

    let next = Recovery::start(&root, AutosavePolicy::default()).unwrap();
    assert_eq!(next.offers.len(), usize::from(refused), "only refused Restore survives normal quit and restart");
    if refused {
        assert_eq!(std::fs::read(&next.offers[0].file).unwrap(), original);
    }
    next.close();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn refused_part_restore_survives_quit() {
    restore_then_quit(DocKind::Part, true);
}

#[test]
fn refused_drawing_restore_survives_quit() {
    restore_then_quit(DocKind::Drawing, true);
}

#[test]
fn restored_documents_can_be_saved_without_another_offer() {
    for kind in [DocKind::Part, DocKind::Drawing] {
        restore_then_quit(kind, false);
    }
}

#[test]
fn unchanged_dirty_document_retries_after_a_failed_recovery_write() {
    let root = folder("retry");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 10, edits: 1 };
    let mut session = Recovery::start(&root, policy).unwrap();
    let doc = part();
    let copy = session.folder().join(file_name(doc.model().id(), DocKind::Part));
    std::fs::create_dir(&copy).unwrap();
    let t0 = Instant::now();
    assert_eq!(
        session.tick(&[(&doc, None)], None, None, KERNEL, t0),
        Some(Duration::from_secs(1)),
        "wake for the pending write result"
    );
    session.flush();
    // The flush records the failed write on the real clock and the retry waits from then,
    // so the later ticks count from that moment: a slow write must not make them early.
    let failed = Instant::now();
    std::fs::remove_dir(&copy).unwrap();
    session.tick(&[(&doc, None)], None, None, KERNEL, failed + Duration::from_secs(1));
    session.tick(&[(&doc, None)], None, None, KERNEL, failed + Duration::from_secs(11));
    session.flush();
    assert!(copy.is_file(), "the same dirty revision needs a retry without an edit");
    assert_eq!(
        session.tick(&[(&doc, None)], None, None, KERNEL, failed + Duration::from_secs(12)),
        None,
        "a persisted unchanged document should stop polling"
    );
    session.close();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_crash_leaves_copies_that_the_next_start_restores() {
    let root = folder("crash");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 60, edits: 0 };
    let mut session = Recovery::start(&root, policy).unwrap();
    assert!(session.offers.is_empty() && !session.show, "nothing to recover on a first start");
    let doc = part();
    let mut drawing = DrawingDoc::new(soliddraft_drawing::fixture::bracket_a3());
    drawing.touch();
    let t0 = Instant::now();
    assert_eq!(session.tick(&[(&doc, None)], None, Some(&drawing), KERNEL, t0), Some(Duration::from_secs(60)));
    session.tick(&[(&doc, None)], None, Some(&drawing), KERNEL, t0 + Duration::from_secs(30));
    session.flush();
    assert!(!session.folder().join(file_name(doc.model().id(), DocKind::Part)).exists(), "not due yet");
    session.tick(&[(&doc, None)], None, Some(&drawing), KERNEL, t0 + Duration::from_secs(60));
    session.flush();
    assert!(session.folder().join(file_name(doc.model().id(), DocKind::Part)).exists());
    assert!(session.folder().join(file_name(drawing.id, DocKind::Drawing)).exists());
    drop(session);

    let mut next = Recovery::start(&root, policy).unwrap();
    assert!(next.show, "the window opens for the offers");
    assert_eq!(next.offers.len(), 2);
    assert!(next.offers.iter().all(|c| c.standing() == Standing::NeverSaved));
    assert_eq!(sessions(&root), [next.folder().to_path_buf()], "the ended session's folder is gone");

    let offer = next.offers.iter().find(|c| c.record.kind == DocKind::Part).unwrap().clone();
    assert_eq!(offer.record.name, "Bracket");
    let (record, back) = next
        .restore(&offer.file, |record, bytes| {
            file::open_bytes(&record.name, bytes, soliddraft_app::startup::kernel(), None)
        })
        .unwrap();
    assert_eq!(back.model().id(), doc.model().id());
    assert_eq!(back.model().semantic_hash(), doc.model().semantic_hash());
    assert_eq!(back.features.len(), 1);
    assert!(back.display_body().is_some(), "the part rebuilds from its copy");
    next.restored(record.id, DocKind::Part, back.edits);

    let offer = next.offers.iter().find(|c| c.record.kind == DocKind::Drawing).unwrap().clone();
    let (_, restored) = next.restore(&offer.file, |_, bytes| DrawingDoc::from_bytes(bytes)).unwrap();
    assert_eq!(restored.id, drawing.id);
    assert_eq!(restored.drawing.semantic_hash().unwrap(), drawing.drawing.semantic_hash().unwrap());
    assert!(next.offers.is_empty());

    // The restored documents' copies belong to this session now: a second crash keeps them.
    drop(next);
    let third = Recovery::start(&root, policy).unwrap();
    assert_eq!(third.offers.len(), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn copies_follow_saves_and_only_newer_ones_are_offered() {
    let root = folder("saves");
    let user = folder("saves-user").join("bracket.dwprt");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 3600, edits: 2 };
    let mut doc = part();
    file::save(&mut doc, &user).unwrap();
    let mut session = Recovery::start(&root, policy).unwrap();
    let copy = session.folder().join(file_name(doc.model().id(), DocKind::Part));
    let t0 = Instant::now();
    assert_eq!(session.tick(&[(&doc, None)], None, None, KERNEL, t0), None, "a saved part waits for nothing");

    // Two edits write a copy before the interval.
    doc.apply(block(5.0)).unwrap();
    session.tick(&[(&doc, None)], None, None, KERNEL, t0);
    session.flush();
    assert!(!copy.exists(), "one edit");
    doc.undo().unwrap();
    session.tick(&[(&doc, None)], None, None, KERNEL, t0);
    session.flush();
    assert!(copy.exists(), "the second edit");

    // Saving deletes the copy.
    file::save(&mut doc, &user).unwrap();
    session.tick(&[(&doc, None)], None, None, KERNEL, t0);
    session.flush();
    assert!(!copy.exists());
    let saved = std::fs::read(&user).unwrap();

    // Two edits in one frame write a copy, then a crash.
    doc.redo().unwrap();
    doc.apply(block(8.0)).unwrap();
    session.tick(&[(&doc, None)], None, None, KERNEL, t0);
    session.flush();
    assert!(copy.exists());
    assert_eq!(std::fs::read(&user).unwrap(), saved, "autosave never writes the user's file");
    drop(session);

    let next = Recovery::start(&root, policy).unwrap();
    assert_eq!(next.offers.len(), 1);
    assert_eq!(next.offers[0].standing(), Standing::Newer);
    assert_eq!(next.offers[0].record.path.as_deref(), Some(user.as_path()));
    drop(next);

    // Once the file holds the same work, the copy is no longer offered.
    file::save(&mut doc, &user).unwrap();
    let last = Recovery::start(&root, policy).unwrap();
    assert!(last.offers.is_empty() && !last.show);
    last.close();
    assert!(sessions(&root).is_empty(), "a clean close leaves nothing");
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(user.parent().unwrap());
}

#[test]
fn a_newer_saved_branch_does_not_discard_divergent_recovery_on_restart() {
    let root = folder("newer-divergent-file");
    let user_folder = folder("newer-divergent-user");
    let user = user_folder.join("bracket.dwprt");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 60, edits: 1 };
    let mut a = part();
    file::save(&mut a, &user).unwrap();
    let mut b = file::open(&user, soliddraft_app::startup::kernel(), None).unwrap();
    assert_eq!(a.model().id(), b.model().id());
    let mut first = Recovery::start(&root, policy).unwrap();
    let other = Recovery::start(&root, policy).unwrap();
    a.apply(block(5.0)).unwrap();
    first.tick(&[(&a, None)], None, None, KERNEL, Instant::now());
    first.flush();
    let source = first.folder().join(file_name(a.model().id(), DocKind::Part));
    let bytes = std::fs::read(&source).unwrap();
    let revision = a.model().semantic_hash();
    drop(first);

    b.apply(block(9.0)).unwrap();
    file::save(&mut b, &user).unwrap();
    assert_ne!(b.model().semantic_hash(), revision);
    let written = soliddraft_document::recovery::read(&source).unwrap().0.written_ms;
    let later = std::time::SystemTime::UNIX_EPOCH + Duration::from_millis(written + 60_000);
    std::fs::OpenOptions::new().write(true).open(&user).unwrap().set_modified(later).unwrap();
    other.close();

    for _ in 0..2 {
        let next = Recovery::start(&root, policy).unwrap();
        assert_eq!(next.offers.len(), 1, "a later save of branch B must not delete unsaved branch A");
        assert_eq!(next.offers[0].record.revision, revision);
        assert_eq!(std::fs::read(&next.offers[0].file).unwrap(), bytes);
        next.close();
    }
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(user_folder).unwrap();
}

#[test]
fn queued_recovery_keeps_the_part_and_drawing_at_the_enqueued_revision() {
    let root = folder("snapshot");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 3600, edits: 1 };
    let mut session = Recovery::start(&root, policy).unwrap();
    let mut doc = part();
    let mut drawing = DrawingDoc::new(soliddraft_drawing::fixture::bracket_a3());
    drawing.touch();
    let part_revision = doc.model().semantic_hash();
    let drawing_revision = drawing.drawing.semantic_hash().unwrap();
    session.tick(&[(&doc, None)], None, Some(&drawing), KERNEL, Instant::now());

    // Editing while the writer owns the queued snapshot must not change that copy.
    doc.apply(block(20.0)).unwrap();
    drawing.drawing.meta.title = "Edited after enqueue".into();
    drawing.touch();
    session.flush();
    assert!(session.failures.is_empty(), "{:?}", session.failures);
    drop(session);

    let mut recovered = Recovery::start(&root, policy).unwrap();
    let part_copy = recovered.offers.iter().find(|c| c.record.kind == DocKind::Part).unwrap().clone();
    let (_, back) = recovered
        .restore(&part_copy.file, |_, bytes| {
            file::open_bytes("Bracket", bytes, soliddraft_app::startup::kernel(), None)
        })
        .unwrap();
    assert_eq!(back.model().semantic_hash(), part_revision);
    assert_ne!(back.model().semantic_hash(), doc.model().semantic_hash());
    let drawing_copy = recovered.offers.iter().find(|c| c.record.kind == DocKind::Drawing).unwrap().clone();
    let (_, back) = recovered.restore(&drawing_copy.file, |_, bytes| DrawingDoc::from_bytes(bytes)).unwrap();
    assert_eq!(back.drawing.semantic_hash().unwrap(), drawing_revision);
    assert_ne!(back.drawing.semantic_hash().unwrap(), drawing.drawing.semantic_hash().unwrap());
    recovered.close();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn damaged_copies_are_reported_and_skipped_and_running_sessions_are_left_alone() {
    let root = folder("damaged");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 };
    // A session that crashed while its disk filled up.
    let ended = root.join("session-1-1");
    std::fs::create_dir_all(&ended).unwrap();
    std::fs::write(ended.join("session.lock"), b"").unwrap();
    std::fs::write(ended.join("3f0c2a4e-7b1d-4c55-9a0e-2d6f8e1b9c47.dwprt.recovery"), b"PK\x03\x04cut").unwrap();
    // A session that is still running, with a copy of its own.
    let mut running = Recovery::start(&root, policy).unwrap();
    assert_eq!(running.problems.len(), 1, "{:?}", running.problems);
    assert!(running.problems[0].contains("damaged"), "{}", running.problems[0]);
    assert!(running.offers.is_empty() && running.show);
    let kept: Vec<_> = std::fs::read_dir(root.join("damaged")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(kept.len(), 1, "kept aside");
    assert_eq!(std::fs::read(&kept[0]).unwrap(), b"PK\x03\x04cut");
    let doc = part();
    running.tick(&[(&doc, None)], None, None, KERNEL, Instant::now());
    running.flush();

    let second = Recovery::start(&root, policy).unwrap();
    assert!(second.offers.is_empty(), "a running session's copies are not offered");
    assert!(second.problems.is_empty(), "a damaged copy is reported once");
    assert!(running.folder().join(file_name(doc.model().id(), DocKind::Part)).exists());
    second.close();
    running.close();
    assert!(sessions(&root).is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn saves_keep_backups_and_part_files_carry_thumbnails() {
    let dir = folder("backups");
    let path = dir.join("bracket.dwprt");
    let mut doc = part();
    file::save(&mut doc, &path).unwrap();
    assert!(!dir.join("bracket.dwprt.1.bak").exists(), "a new file has no earlier version");
    let first = std::fs::read(&path).unwrap();
    doc.apply(block(4.0)).unwrap();
    let png = [0x89, b'P', b'N', b'G'];
    let extras = file::Extras { thumbnail: Some(&png[..]), ..Default::default() };
    assert_eq!(file::save_with(&mut doc, &path, &extras).unwrap(), None);
    assert_eq!(std::fs::read(dir.join("bracket.dwprt.1.bak")).unwrap(), first, "the previous version");
    assert_eq!(soliddraft_document::thumbnail(&path).unwrap().as_deref(), Some(png.as_slice()));
    assert_eq!(soliddraft_document::thumbnail(&dir.join("bracket.dwprt.1.bak")).unwrap(), None);
    let back = file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
    assert_eq!(back.features.len(), 2, "a part with a thumbnail opens");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn journals_are_offered_without_autosave_copies_and_survive_later() {
    let root = folder("journals");
    let journal = soliddraft_document::journal::Session::start(&root.join("journals")).unwrap();
    let path = journal.path().to_owned();
    let _doc = part();
    drop(journal);
    let policy = AutosavePolicy { enabled: false, ..Default::default() };
    let recovery = Recovery::start(&root, policy).unwrap();
    assert!(recovery.offers.is_empty(), "a crash report does not depend on an autosave copy");
    assert!(recovery.show, "the recovery window must open for the journal alone");
    assert_eq!(recovery.journals, std::slice::from_ref(&path));
    recovery.close();
    let mut next = Recovery::start(&root, policy).unwrap();
    assert_eq!(next.journals, std::slice::from_ref(&path), "Later and a normal exit retain crash reports");
    next.discard(&path).unwrap();
    assert!(!path.exists());
    assert!(next.journals.is_empty());
    next.close();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_part_that_waits_in_its_tab_keeps_its_copy() {
    let root = folder("tabs");
    let policy = AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 };
    let mut session = Recovery::start(&root, policy).unwrap();
    let (front, waiting) = (part(), part());
    let copy = |doc: &Document| session_copy(&root, doc);
    session.tick(&[(&front, None), (&waiting, None)], None, None, KERNEL, Instant::now());
    session.tick(&[(&front, None), (&waiting, None)], None, None, KERNEL, Instant::now() + Duration::from_secs(2));
    session.flush();
    assert!(copy(&front) && copy(&waiting), "each unsaved part has a copy, in front or not");
    // Closed, it needs none, and the other keeps its own.
    session.tick(&[(&waiting, None)], None, None, KERNEL, Instant::now() + Duration::from_secs(3));
    session.flush();
    assert!(!copy(&front) && copy(&waiting));
}

/// Whether a session under `root` holds a copy of `doc`.
fn session_copy(root: &Path, doc: &Document) -> bool {
    let name = file_name(doc.model().id(), DocKind::Part);
    let sessions = std::fs::read_dir(root).unwrap().filter_map(Result::ok);
    sessions.map(|session| session.path().join(&name)).any(|copy| copy.exists())
}
