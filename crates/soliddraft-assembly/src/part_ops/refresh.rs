//! Opposite-hand files follow their sources: when a source changed, its opposite hand is
//! made again, keeping its identity. One with edits of its own is left as it is, and so is
//! one whose source cannot be found; both are named.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use soliddraft_document::reference::slashed;
use soliddraft_document::{ContentHash, DocKind, DocRef, DocumentId, Identity};
use soliddraft_model::Document as PartDocument;

use super::mirror::{Making, MirrorChoice, Wanted, relative_to};
use super::{DiskFiles, Publish, invalid};
use crate::document::{AssemblyDocument, EditError};
use crate::file::AssemblyPackage;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::{ComponentId, OccurrencePath};
use crate::schema::{Assembly, OppositePart};

/// What following the sources did.
#[derive(Debug, Default)]
pub(crate) struct Followed {
    /// The documents made again.
    pub documents: Vec<DocumentId>,
    /// What the user should know.
    pub notes: Vec<String>,
    /// The files made again that are not on a disk: held for the session.
    pub files: Vec<(PathBuf, Vec<u8>)>,
}

/// Files made beside one that is held for the session, not on a disk.
#[derive(Default)]
struct HeldFiles(Vec<(PathBuf, Vec<u8>)>);

impl Publish for HeldFiles {
    fn publish(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        self.0.push((path.to_path_buf(), bytes.to_vec()));
        Ok(())
    }

    fn withdraw(&mut self, path: &Path, _bytes: &[u8]) {
        self.0.retain(|(p, _)| p != path);
    }
}

fn name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

fn identify(bytes: &[u8]) -> Result<Identity, EditError> {
    soliddraft_document::identify(std::io::Cursor::new(bytes)).map_err(|e| invalid(e.to_string()))
}

impl AssemblyDocument {
    /// Makes again every opposite-hand file under this assembly whose source changed.
    pub(crate) fn follow_opposite_hands(&mut self) -> Followed {
        let mut done = Followed::default();
        if self.kernel_source().is_err() {
            return done;
        }
        let holder = self.path().map(Path::to_path_buf);
        let sources: Vec<DocRef> = self.assembly.sources.iter().map(|s| s.document.clone()).collect();
        let mut seen = HashSet::new();
        for r in &sources {
            self.follow_file(holder.as_deref(), r, &mut seen, &mut done);
        }
        done
    }

    /// Follows the source of what `r`, held by the file `holder`, names, after those of
    /// everything it places. A file that is not found is the Update's to report.
    fn follow_file(&mut self, holder: Option<&Path>, r: &DocRef, seen: &mut HashSet<DocumentId>, done: &mut Followed) {
        if r.kind == DocKind::Mesh || !r.id.is_some_and(|id| seen.insert(id)) {
            return;
        }
        let Some((file, bytes)) = self.located(holder, r) else { return };
        let result = match r.kind {
            DocKind::Part => self.follow_part(&file, &bytes, done),
            _ => {
                let Ok(package) = AssemblyPackage::from_bytes(bytes.clone()) else { return };
                let truth = package.assembly().clone();
                for s in &truth.sources {
                    self.follow_file(Some(&file), &s.document, seen, done);
                }
                self.follow_assembly(&file, &bytes, &truth, done)
            }
        };
        match result {
            Ok(Some(id)) => done.documents.push(id),
            Ok(None) => {}
            Err(e) => done.notes.push(format!("{} was not updated from its source: {e}", name(&file))),
        }
    }

    /// The source an opposite hand in `file` records, where it is now, when it is at
    /// another revision than the one recorded.
    fn changed_source(
        &self,
        file: &Path,
        kind: DocKind,
        document: DocumentId,
        path: &str,
        revision: &ContentHash,
    ) -> Result<Option<(PathBuf, Vec<u8>, DocRef)>, EditError> {
        let mut r = DocRef::new(document, kind, path, revision.clone());
        let Some((source, bytes)) = self.located(Some(file), &r) else {
            return Err(invalid(format!("{path} cannot be found")));
        };
        let now = identify(&bytes)?;
        if now.revision == *revision {
            return Ok(None);
        }
        r.pinned = now.revision;
        r.path = relative_to(file, Some(&source), &r);
        Ok(Some((source, bytes, r)))
    }

    /// Puts `bytes` in place of the opposite hand in `file`, on the disk or among the
    /// documents held for the session.
    fn write_again(&mut self, file: &Path, was: &[u8], bytes: Vec<u8>, done: &mut Followed) -> Result<(), EditError> {
        let (old, now) = (identify(was)?, identify(&bytes)?);
        if let Some(revisions) = &self.options.revisions {
            revisions.record(now.id, &now.revision, &bytes);
        }
        if file.is_file() {
            soliddraft_document::save_atomic(file, &bytes).map_err(|e| invalid(e.to_string()))?;
        } else {
            done.files.push((file.to_path_buf(), bytes));
        }
        for open in self.options.open.iter_mut().filter(|d| d.id == now.id && d.revision == old.revision) {
            open.revision = now.revision.clone();
        }
        Ok(())
    }

    fn follow_part(&mut self, file: &Path, bytes: &[u8], done: &mut Followed) -> Result<Option<DocumentId>, EditError> {
        let part = soliddraft_model::file::PartIdentity::read(bytes).map_err(|e| invalid(e.to_string()))?;
        let Some(of) = part.opposite_of() else { return Ok(None) };
        let changed = self.changed_source(file, DocKind::Part, of.document, &of.path, &of.revision)?;
        let Some((_, source, r)) = changed else { return Ok(None) };
        if part.edited_since_made() {
            return Err(invalid("it has edits of its own"));
        }
        let id = identify(bytes)?.id;
        let kernel = self.kernel_source()?.kernel().clone();
        let mut made = PartDocument::opposite_hand(&source, kernel, r.path, Some(id)).map_err(invalid)?;
        // Written again where it is, it stays the file it was.
        if let Some(called) = soliddraft_document::stated_name(std::io::Cursor::new(bytes)) {
            made.set_saved_as(&called.name);
        }
        let made = made.to_bytes().map_err(|e| invalid(e.to_string()))?;
        self.write_again(file, bytes, made, done)?;
        Ok(Some(id))
    }

    fn follow_assembly(
        &mut self,
        file: &Path,
        bytes: &[u8],
        truth: &Assembly,
        done: &mut Followed,
    ) -> Result<Option<DocumentId>, EditError> {
        let Some(of) = &truth.opposite_of else { return Ok(None) };
        let changed = self.changed_source(file, DocKind::Assembly, of.document, &of.path, &of.revision)?;
        let Some((source, source_bytes, mut r)) = changed else { return Ok(None) };
        if truth.without_opposite_hash() != of.generated {
            return Err(invalid("it has edits of its own"));
        }
        let id = identify(bytes)?.id;
        let package = AssemblyPackage::from_bytes(source_bytes).map_err(|e| invalid(e.to_string()))?;
        let mut from = AssemblyDocument::open_package(package, Some(&source), self.options.clone())
            .map_err(|e| invalid(e.to_string()))?;
        from.finish_loading();
        // The configuration, pose and choices the mirrored instance had, put on the source.
        r.configuration = of.configuration.clone();
        if let Some(wanted) = &of.configuration {
            let gone = || invalid("its source no longer has the configuration it was mirrored in");
            let id = wanted.0.parse::<u32>().map_err(|_| gone())?;
            if !from.assembly.configurations.iter().any(|c| c.id == id) {
                return Err(gone());
            }
            let shown = from.activate_configuration(id)?;
            // Made now it would be recorded as made from the source as it is, half of it old.
            if !shown.unread.is_empty() {
                return Err(invalid(format!("{} cannot be read", shown.unread.join(", "))));
            }
            done.notes.extend(shown.messages().into_iter().map(|said| format!("{}: {said}", name(file))));
        }
        if let Some((_, why)) = from.doubts().into_iter().next() {
            return Err(invalid(why));
        }
        let (kept, gone): (Vec<OppositePart>, Vec<OppositePart>) =
            of.parts.iter().cloned().partition(|p| !from.is_gone(&p.path));
        from.pose(&kept);
        let inner: BTreeMap<OccurrencePath, MirrorChoice> =
            kept.iter().filter_map(|p| Some((p.path.clone(), MirrorChoice::Same { flip: Some(p.same?) }))).collect();
        // The pose is in the source's own words now, so the record keeps it from here.
        let mut parts: BTreeMap<OccurrencePath, OppositePart> =
            from.kept_parts(OccurrenceIndex::ROOT, &inner).into_iter().map(|p| (p.path.clone(), p)).collect();
        for p in kept {
            parts.insert(p.path.clone(), p);
        }
        let on_disk = file.is_file();
        let (mut disk, mut held) = (DiskFiles, HeldFiles::default());
        let mut making = Making::new(if on_disk { &mut disk as &mut dyn Publish } else { &mut held });
        // Each part stays the opposite hand it was, whatever was done to that since.
        for s in &truth.sources {
            if let Some((placed, bytes)) = self.located(Some(file), &s.document)
                && let Some(wanted) = Wanted::read(&bytes, s.document.kind)
            {
                making.settled.insert(placed.clone());
                making.chosen.push((wanted, placed));
            }
        }
        r.path = slashed(&std::path::absolute(&source).unwrap_or(source));
        let parts = parts.into_values().collect();
        let called = soliddraft_document::stated_name(std::io::Cursor::new(bytes));
        let row = OccurrenceIndex::ROOT;
        let made = from.opposite_assembly(row, &r, file, &inner, &mut making, Some(id), parts, called);
        let made = match made {
            Ok(made) => made,
            Err(e) => {
                making.withdraw();
                return Err(e);
            }
        };
        done.notes.extend(making.into_notes());
        done.files.extend(held.0);
        self.write_again(file, bytes, made, done)?;
        let mut named: Vec<String> = gone.iter().map(|p| truth.part_name(&p.path)).collect();
        named.dedup();
        if !named.is_empty() {
            done.notes.push(format!(
                "The source of {} no longer has {}, so its place there is not kept",
                name(file),
                named.join(", ")
            ));
        }
        Ok(Some(id))
    }

    /// Whether this assembly no longer has the occurrence at `path`. What is inside a
    /// suppressed sub-assembly is not read, and is taken to be there.
    fn is_gone(&self, path: &OccurrencePath) -> bool {
        for depth in 1..=path.steps().len() {
            let row = self.table.find(&OccurrencePath(path.steps()[..depth].to_vec()));
            match row.map(|row| self.table.flags(row)) {
                None => return true,
                Some(flags) if flags.has(Flags::REMOVED) => return true,
                Some(flags) if flags.has(Flags::SUPPRESSED) => return false,
                Some(_) => {}
            }
        }
        false
    }

    /// Puts each occurrence in the pose `parts` keeps for it.
    fn pose(&mut self, parts: &[OppositePart]) {
        for p in parts {
            match p.path.steps() {
                [step] if step.member.is_none() => {
                    let Some(c) = self.assembly.component_mut(step.component) else { continue };
                    c.placement = p.placement.unwrap_or(c.placement);
                    c.hidden = p.hidden.unwrap_or(c.hidden);
                    c.suppressed = p.suppressed.unwrap_or(c.suppressed);
                    c.rigid = p.flexible.map_or(c.rigid, |flexible| !flexible);
                }
                _ => {
                    let o = self.assembly.override_mut(&p.path);
                    o.placement = p.placement.or(o.placement);
                    o.hidden = p.hidden.or(o.hidden);
                    o.suppressed = p.suppressed.or(o.suppressed);
                    o.flexible = p.flexible.or(o.flexible);
                }
            }
        }
        self.assembly.prune_overrides();
        self.reflatten();
        self.finish_loading();
    }
}

impl Assembly {
    /// What the user calls the component `path` starts at, here.
    fn part_name(&self, path: &OccurrencePath) -> String {
        let id: Option<ComponentId> = path.steps().first().map(|s| s.component);
        let component = id.and_then(|id| self.component(id));
        let file = |c: &crate::schema::Component| Some(name(Path::new(&self.source(c.source)?.document.path)));
        component.and_then(|c| c.name.clone().or_else(|| file(c))).unwrap_or_else(|| "a part".into())
    }
}
