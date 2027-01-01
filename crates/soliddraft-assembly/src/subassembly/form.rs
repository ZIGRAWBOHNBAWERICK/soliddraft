//! Preparing and committing a formation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use soliddraft_document::resolve::{Location, Resolution};
use soliddraft_document::{ContentHash, DocKind, DocRef, DocumentId};

use crate::cuts::files::{FileChange, save_all, take_back};
use crate::document::{AssemblyDocument, ChainError, ChainLink, Edited};
use crate::file::AssemblyPackage;
use crate::load::LoadError;
use crate::mates::bodies::{Scope, locals};
use crate::mates::{Mate, MateEntry};
use crate::occurrence::FlattenError;
use crate::path::{ComponentId, OccurrencePath, SourceId, Step};
use crate::schema::Assembly;
use crate::subassembly::{FormCode, FormRefusal, FormRequest, FormStatus, Migration, MovedMate, MovedOccurrence};

/// A formation ready to commit: both candidate truths, checked and solved, with what they
/// were prepared on. Committing checks that nothing it was prepared on has changed.
pub struct FormPlan {
    /// The root's revision it was prepared on.
    root_revision: ContentHash,
    /// Each selected source's reference, the revision its file had then, and where it
    /// was: the new file's bytes reference that place.
    sources: Vec<(DocRef, Option<ContentHash>, PathBuf)>,
    /// The file holding those sources: the root, or the sub-assembly they sit in.
    holder: Option<PathBuf>,
    destination: PathBuf,
    child_bytes: Vec<u8>,
    candidate: AssemblyDocument,
    /// The components and sources the root's undo step restores.
    components: Vec<ComponentId>,
    changed_sources: Vec<SourceId>,
    /// The sub-assembly files the formation rewrote, deepest first, and what they were.
    file_changes: Vec<FileChange>,
    /// Whether the formation happened inside a sub-assembly rather than at the root.
    nested: bool,
    migration: Migration,
    status: FormStatus,
}

impl FormPlan {
    /// Where every reference goes.
    pub fn migration(&self) -> &Migration {
        &self.migration
    }

    /// How the root and the new file solve.
    pub fn status(&self) -> &FormStatus {
        &self.status
    }

    /// The new file.
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// The root's truth once formed.
    pub fn root(&self) -> &Assembly {
        self.candidate.assembly()
    }
}

/// A committed formation.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Formed {
    /// The new file.
    pub path: PathBuf,
    /// Where every reference went.
    pub migration: Migration,
    /// How the root and the new file solve.
    pub status: FormStatus,
}

fn invalid(message: impl Into<String>) -> FormRefusal {
    FormRefusal::new(FormCode::Invalid, message)
}

fn unsupported(message: impl Into<String>) -> FormRefusal {
    FormRefusal::new(FormCode::Unsupported, message)
}

fn load_refusal(e: LoadError) -> FormRefusal {
    match e {
        LoadError::Flatten(FlattenError::Cycle(at)) => {
            FormRefusal::new(FormCode::Cycle, format!("the assembly would contain itself through {at}"))
                .caused_by(at.to_string())
        }
        e => FormRefusal::new(FormCode::MissingReference, e.to_string()),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl AssemblyDocument {
    /// The revision `r`'s file has now and where it was found, or a refusal naming it
    /// when it cannot be found. `holder` is the file that holds the reference.
    fn resolved(&self, r: &DocRef, holder: Option<&Path>) -> Result<(Option<ContentHash>, Option<PathBuf>), FormRefusal> {
        match self.resolver_at(holder).resolve(r) {
            Resolution::Found(t) => {
                let file = match &t.location {
                    Location::File(p) => Some(p.clone()),
                    Location::Open(d) => d.path.clone(),
                };
                Ok((t.revision().cloned(), file))
            }
            Resolution::Missing(_) => Err(FormRefusal::new(
                FormCode::MissingReference,
                format!("{} cannot be found; the copy the assembly shows cannot stand in for it", r.path),
            )
            .caused_by(r.path.clone())),
        }
    }

    /// Prepares forming the parts `request` names into a new file: makes and checks both
    /// candidate truths, reads their structures and solves them. Changes nothing.
    pub fn prepare_form(&mut self, request: &FormRequest) -> Result<FormPlan, FormRefusal> {
        self.cancel_drag();
        self.finish_loading();
        let root_path = self
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| invalid("Save the assembly first: the new file is placed relative to it"))?;
        let root_truth = self.assembly().clone();
        let (paths, prefix) = selected_paths(self, request)?;
        let links = if prefix.is_root() {
            Vec::new()
        } else {
            self.subassembly_chain(&root_truth, &prefix).map_err(chain_refusal)?
        };
        let container = links.last();
        let truth = container.map(|link| link.truth.clone()).unwrap_or_else(|| root_truth.clone());
        let selected = selection(self, &truth, &paths, request)?;
        let destination = soliddraft_document::kind::saved_path(&request.path, DocKind::Assembly);
        if DocKind::of_path(&request.path) != Some(DocKind::Assembly) {
            return Err(invalid("the new file's name must end in .dwasm"));
        }
        let taken = || {
            FormRefusal::new(FormCode::DestinationExists, format!("{} already exists", destination.display()))
                .caused_by(file_name(&destination))
        };
        let destination_absolute = std::path::absolute(&destination).ok();
        if destination.exists()
            || destination_absolute == std::path::absolute(&root_path).ok()
            || links
                .iter()
                .any(|link| destination_absolute.as_ref() == std::path::absolute(&link.file).ok().as_ref())
        {
            return Err(taken());
        }
        let chosen: BTreeSet<ComponentId> = selected.iter().copied().collect();
        let mut source_ids: Vec<SourceId> = Vec::new();
        for c in &selected {
            let source = truth.component(*c).expect("checked").source;
            if !source_ids.contains(&source) {
                source_ids.push(source);
            }
        }
        source_ids.sort();
        let holder = container.map(|link| link.file.clone());
        let resolved_holder = holder.as_deref().or(Some(root_path.as_path()));
        let mut sources = Vec::new();
        let mut found = Vec::new();
        for s in &source_ids {
            let r = truth.source(*s).expect("checked").document.clone();
            let (now, file) = self.resolved(&r, resolved_holder)?;
            let at = located(file.unwrap_or_else(|| r.stored_path(resolved_holder.unwrap_or(&root_path))));
            found.push(at.clone());
            sources.push((r, now, at));
        }
        let names: BTreeMap<ComponentId, OccurrencePath> = paths
            .iter()
            .filter_map(|p| p.steps().last().map(|s| (s.component, p.clone())))
            .collect();
        check_carried(self, &truth, &chosen, &names, container.is_none().then_some(request.paths.as_slice()))?;

        // The new file's frame and the parts' placements in it.
        let origin = request
            .origin
            .steps()
            .last()
            .map(|step| step.component)
            .ok_or_else(|| invalid("the origin is one of the selected parts"))?;
        let frame = truth.component(origin).expect("checked").placement;
        let child_id = DocumentId::new();
        let mut child =
            Assembly::new(destination.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        // Each reference keeps its id, configuration and pin, and points where the
        // container found the document, which may not be where its stored path says.
        for (s, target) in source_ids.iter().zip(&found) {
            let mut source = truth.source(*s).expect("checked").clone();
            source.document.set_path(&destination, target);
            child.sources.push(source);
        }
        for c in &selected {
            let mut component = truth.component(*c).expect("checked").clone();
            component.placement = frame.inverse().compose(&component.placement);
            child.components.push(component);
        }

        // The container: the parts go, and the new file comes in their place under ids from
        // the container's own counter. Its revision is known once its mates are in.
        let mut container_new = truth.clone();
        container_new.components.retain(|c| !chosen.contains(&c.id));
        container_new.sources.retain(|s| container_new.components.iter().any(|c| c.source == s.id));
        let source = SourceId(container_new.take_id());
        let component = ComponentId(container_new.take_id());
        let holder_path = OccurrencePath::root().child(Step::component(component));
        let owner_before = container.map(|link| link.id).unwrap_or_else(|| self.id());

        // Mates: inside, across, or untouched.
        let mut moved_mates = Vec::new();
        let mut kept_mates = Vec::new();
        for entry in &truth.mates {
            let MateEntry::Known(mate) = entry else {
                return Err(unsupported("the assembly holds a mate this version cannot carry into a new file"));
            };
            let ends: Vec<OccurrencePath> = match mate {
                Mate::Origin { component, .. } => vec![OccurrencePath::root().child(Step::component(*component))],
                _ => mate.ends().iter().map(|e| e.path.clone()).collect(),
            };
            let inside =
                ends.iter().filter(|p| p.steps().first().is_some_and(|s| chosen.contains(&s.component))).count();
            let mut record = MovedMate {
                id: mate.id(),
                name: mate.name().to_owned(),
                owner_before,
                owner_after: owner_before,
                endpoints_before: if matches!(mate, Mate::Origin { .. }) { Vec::new() } else { ends.clone() },
                endpoints_after: Vec::new(),
            };
            match (mate, inside) {
                (_, 0) => {
                    record.endpoints_after = record.endpoints_before.clone();
                    kept_mates.push(entry.clone());
                }
                (Mate::Origin { name, .. }, _) => {
                    let where_ = if container.is_none() { "the root's origin" } else { "the sub-assembly's origin" };
                    return Err(unsupported(format!(
                        "{name} holds a selected part on {where_}; it cannot move into a new file"
                    ))
                    .caused_by(name.clone()));
                }
                (_, n) if n == ends.len() => {
                    if let Some(distance) = mate.expression().filter(|d| !d.references().is_empty()) {
                        let name = mate.name();
                        let where_ = if container.is_none() { "the root" } else { "the sub-assembly" };
                        return Err(unsupported(format!(
                            "{name} reads {}, a value of {where_}; the new file could not read it",
                            distance.text()
                        ))
                        .caused_by(name.to_owned()));
                    }
                    record.owner_after = child_id;
                    record.endpoints_after = ends.clone();
                    child.mates.push(entry.clone());
                }
                (_, _) => {
                    let mut crossing = mate.clone();
                    for path in crossing.paths_mut() {
                        if path.steps().first().is_some_and(|s| chosen.contains(&s.component)) {
                            *path = OccurrencePath([holder_path.steps(), path.steps()].concat());
                        }
                        record.endpoints_after.push(path.clone());
                    }
                    kept_mates.push(MateEntry::Known(crossing));
                }
            }
            moved_mates.push(record);
        }
        child.next_id = child
            .sources
            .iter()
            .map(|s| s.id.0)
            .chain(child.components.iter().map(|c| c.id.0))
            .chain(child.known_mates().map(|m| m.id().0))
            .max()
            .unwrap_or(0)
            + 1;
        child.normalize();
        child.validate().map_err(|e| invalid(e.0))?;
        let child_revision = child.semantic_hash();

        let reference_base = container.map(|link| link.file.clone()).unwrap_or_else(|| root_path.clone());
        let mut child_ref = DocRef::new(child_id, DocKind::Assembly, "", child_revision.clone());
        child_ref.set_path(&reference_base, &destination);
        container_new.sources.push(crate::schema::Source { id: source, document: child_ref });
        container_new.components.push(crate::schema::Component {
            rigid: true,
            // What held a part in place now holds the sub-assembly that carries it.
            fixed: selected.iter().any(|c| truth.component(*c).is_some_and(|c| c.fixed)),
            ..crate::schema::Component::new(component, source, frame)
        });
        container_new.mates = kept_mates;
        crate::mates::controller::prune(&mut container_new);
        container_new.normalize();
        container_new.validate().map_err(|e| invalid(e.0))?;

        // The display copies of what the new file places.
        let copies: Vec<_> = self
            .copies()
            .into_iter()
            .filter(|c| child.sources.iter().any(|s| s.document.id == Some(c.document)))
            .collect();
        let child_bytes = child.to_bytes(child_id, None, &copies).map_err(|e| invalid(e.to_string()))?;
        let child_package = AssemblyPackage::from_bytes(child_bytes.clone()).map_err(|e| invalid(e.to_string()))?;

        let mut file_changes = Vec::new();
        let mut packages: Vec<AssemblyPackage> = Vec::new();
        let mut root_truth = root_truth.clone();
        let mut root_remaps: Vec<(OccurrencePath, OccurrencePath)> = Vec::new();
        let mut root_mate_records: Vec<MovedMate> = Vec::new();
        if container.is_some() {
            packages.push(child_package.clone());
            let mut local_remaps: Vec<(OccurrencePath, OccurrencePath)> = selected
                .iter()
                .map(|c| {
                    let old = OccurrencePath::from(*c);
                    let new = OccurrencePath([holder_path.steps(), &[Step::component(*c)]].concat());
                    (old, new)
                })
                .collect();
            local_remaps.sort_by_key(|(old, _)| std::cmp::Reverse(old.steps().len()));
            let mut child_doc = child_id;
            let mut child_revision_now = child_revision.clone();
            let mut top_id = links[0].id;
            let mut top_revision = links[0].revision.clone();
            for i in (0..links.len()).rev() {
                let link = &links[i];
                let mut truth_i = if i == links.len() - 1 {
                    container_new.clone()
                } else {
                    let mut parent = link.truth.clone();
                    for s in &mut parent.sources {
                        if s.document.id == Some(child_doc) {
                            s.document.pinned = child_revision_now.clone();
                        }
                    }
                    let placing: Vec<ComponentId> = parent
                        .components
                        .iter()
                        .filter(|c| {
                            parent.source(c.source).is_some_and(|s| s.document.id == Some(child_doc))
                        })
                        .map(|c| c.id)
                        .collect();
                    let remaps = combine_remaps(&placing, &local_remaps);
                    rewrite_paths(&mut parent, &remaps);
                    local_remaps = remaps;
                    parent
                };
                if !truth_i.mates.is_empty() && i != links.len() - 1 {
                    truth_i.normalize();
                }
                truth_i.normalize();
                truth_i.validate().map_err(|e| unsupported(format!("{}: {}", link.file.display(), e.0)))?;
                let (bytes, revision, package) = self
                    .written_subassembly(&link.file, link.id, &truth_i, packages.clone(), link.called.clone())
                    .map_err(|e| unsupported(e.to_string()))?;
                if let Some(store) = &self.options.revisions {
                    store.record(link.id, &revision, &bytes);
                    store.record(link.id, &link.revision, &link.bytes);
                }
                file_changes.push(FileChange {
                    document: link.id,
                    path: link.file.clone(),
                    before: Some(link.bytes.clone()),
                    after: Some(bytes),
                    on_disk: true,
                });
                packages.push(package);
                child_doc = link.id;
                child_revision_now = revision;
                if i == 0 {
                    top_id = link.id;
                    top_revision = child_revision_now.clone();
                }
            }
            for s in &mut root_truth.sources {
                if s.document.id == Some(top_id) {
                    s.document.pinned = top_revision.clone();
                }
            }
            let placing: Vec<ComponentId> = root_truth
                .components
                .iter()
                .filter(|c| root_truth.source(c.source).is_some_and(|s| s.document.id == Some(top_id)))
                .map(|c| c.id)
                .collect();
            root_remaps = combine_remaps(&placing, &local_remaps);
            for entry in &mut root_truth.mates {
                let MateEntry::Known(mate) = entry else {
                    return Err(unsupported("the assembly holds a mate this version cannot carry into a new file"));
                };
                let before_mate: Vec<OccurrencePath> = match mate {
                    Mate::Origin { .. } => Vec::new(),
                    _ => mate.ends().iter().map(|e| e.path.clone()).collect(),
                };
                let mut after_mate = Vec::new();
                for path in mate.paths_mut() {
                    *path = mapped_path(&root_remaps, path);
                    after_mate.push(path.clone());
                }
                root_mate_records.push(MovedMate {
                    id: mate.id(),
                    name: mate.name().to_owned(),
                    owner_before: self.id(),
                    owner_after: self.id(),
                    endpoints_before: before_mate,
                    endpoints_after: after_mate,
                });
            }
            rewrite_paths(&mut root_truth, &root_remaps);
            root_truth.normalize();
            root_truth.validate().map_err(|e| unsupported(e.0))?;
        } else {
            root_truth = container_new.clone();
        }

        // Both structures, read and solved before anything is written.
        let candidate = self
            .candidate(
                self.path().map(Path::to_path_buf),
                self.id(),
                if container.is_some() { root_truth.clone() } else { container_new.clone() },
                packages.clone(),
            )
            .map_err(load_refusal)?;
        let mut alone =
            self.candidate(Some(destination.clone()), child_id, child.clone(), vec![child_package]).map_err(load_refusal)?;
        let root_status = {
            let problem = self
                .gather(&Scope::new(candidate.assembly(), candidate.table(), candidate.store()))
                .map_err(|r| unsupported(r.to_string()))?;
            let solved = self.solve_problem(problem).map_err(|r| unsupported(r.to_string()))?;
            let scope = Scope::new(candidate.assembly(), candidate.table(), candidate.store());
            if let Some(k) = locals(&scope, &solved.placements).first() {
                return Err(unsupported(format!("the root's mates would move {} once formed", k.path)));
            }
            solved.status
        };
        let child_status = {
            std::mem::swap(&mut alone.proofs, &mut self.proofs);
            let solved = alone.solve_truth(&child);
            std::mem::swap(&mut alone.proofs, &mut self.proofs);
            let solved = solved.map_err(|r| unsupported(r.to_string()))?;
            if let Some(k) = locals(&Scope::new(&child, alone.table(), alone.store()), &solved.placements).first() {
                return Err(unsupported(format!("the new file's mates would move {}", k.path)));
            }
            solved.status
        };

        let occurrences = paths
            .iter()
            .map(|p| MovedOccurrence {
                from: p.clone(),
                to: if container.is_some() {
                    mapped_path(&root_remaps, p)
                } else {
                    OccurrencePath([holder_path.steps(), p.steps()].concat())
                },
                child: p.steps().last().map(|step| OccurrencePath::root().child(*step)).unwrap_or_else(|| p.clone()),
            })
            .collect();
        let mut mates = moved_mates;
        mates.extend(root_mate_records);
        let mut changed_sources = source_ids.clone();
        let mut components = selected.clone();
        if container.is_none() {
            changed_sources.push(source);
            components.push(component);
        } else {
            changed_sources.clear();
            components.clear();
        }
        Ok(FormPlan {
            root_revision: self.revision(),
            sources,
            holder,
            destination,
            child_bytes,
            candidate,
            components,
            changed_sources,
            file_changes,
            nested: container.is_some(),
            migration: Migration {
                root: self.id(),
                child: child_id,
                child_revision,
                component,
                source,
                sources: source_ids,
                occurrences,
                mates,
            },
            status: FormStatus { root: root_status, child: child_status },
        })
    }

    /// Commits a prepared formation: checks nothing it was prepared on has changed,
    /// publishes the new file without replacing any, then makes the formed root the
    /// accepted one in one undo step labelled "Form subassembly". The root's own file is
    /// not written until it is saved.
    pub fn commit_form(&mut self, plan: FormPlan) -> Result<Formed, FormRefusal> {
        self.commit_form_with(plan, Fault::None)
    }

    /// [`AssemblyDocument::commit_form`] with a publication failure made on purpose: test
    /// setup for the paths a full disk or a crash would take, never a command.
    #[doc(hidden)]
    pub fn commit_form_with(&mut self, plan: FormPlan, fault: Fault) -> Result<Formed, FormRefusal> {
        self.cancel_drag();
        self.finish_loading();
        let FormPlan {
            root_revision,
            sources,
            holder,
            destination,
            child_bytes,
            candidate,
            components,
            changed_sources,
            file_changes,
            nested,
            migration,
            status,
        } = plan;
        let now = self.revision();
        if now != root_revision {
            return Err(FormRefusal {
                expected: Some(root_revision.to_string()),
                actual: Some(now.to_string()),
                ..FormRefusal::new(FormCode::StaleRevision, "the assembly changed after the formation was prepared")
                    .caused_by(self.id().to_string())
            });
        }
        // The new file's bytes name each source where it was: one found elsewhere now, even
        // at the same revision, would leave the new file pointing at nothing.
        let resolved_holder = holder.as_deref().or(self.path());
        for (r, then, was) in &sources {
            let (current, file) = self.resolved(r, resolved_holder)?;
            let base = resolved_holder.unwrap_or(Path::new(""));
            let at = located(file.unwrap_or_else(|| r.stored_path(base)));
            if at != *was {
                return Err(FormRefusal {
                    expected: Some(was.display().to_string()),
                    actual: Some(at.display().to_string()),
                    ..FormRefusal::new(
                        FormCode::StaleRevision,
                        format!("{} moved after the formation was prepared; prepare it again", r.path),
                    )
                    .caused_by(r.path.clone())
                });
            }
            if current != *then {
                let show = |h: &Option<ContentHash>| h.as_ref().map(ToString::to_string).unwrap_or_default();
                return Err(FormRefusal {
                    expected: Some(show(then)),
                    actual: Some(show(&current)),
                    ..FormRefusal::new(
                        FormCode::StaleRevision,
                        format!("{} changed after the formation was prepared", r.path),
                    )
                    .caused_by(r.path.clone())
                });
            }
        }
        if nested {
            for change in &file_changes {
                let holds = match &change.before {
                    Some(before) => std::fs::read(&change.path).ok().as_deref() == Some(before.as_slice()),
                    None => !change.path.exists(),
                };
                if !holds {
                    return Err(FormRefusal::new(
                        FormCode::StaleRevision,
                        format!("{} changed after the formation was prepared", change.path.display()),
                    )
                    .caused_by(file_name(&change.path)));
                }
            }
        }
        let failed = |at: &str| {
            FormRefusal::new(FormCode::Io, format!("cannot write {}: {at}", destination.display()))
                .caused_by(file_name(&destination))
        };
        publish(&destination, &child_bytes, fault == Fault::Staging)?;
        match fault {
            Fault::AfterPublication => {
                withdraw(&destination, &child_bytes);
                return Err(failed("the root could not take the new file"));
            }
            Fault::Exit => std::process::exit(FAULT_EXIT),
            Fault::None | Fault::Staging => {}
        }
        if nested
            && let Err(error) = save_all(&file_changes)
        {
            withdraw(&destination, &child_bytes);
            return Err(FormRefusal::new(FormCode::Io, error.to_string()).caused_by(file_name(&destination)));
        }
        let before = if nested {
            self.whole_truth()
        } else {
            self.structural_image(&components, &changed_sources)
        };
        let edited = if nested {
            Edited { files: file_changes.clone(), ..Edited::of(before) }
        } else {
            Edited::of(before)
        };
        if let Err(refusal) = self.adopt("Form subassembly", candidate, edited) {
            withdraw(&destination, &child_bytes);
            if nested {
                take_back(&file_changes);
            }
            return Err(unsupported(refusal.to_string()));
        }
        let open = self.options.open.clone();
        self.refresh_references(open);
        Ok(Formed { path: destination, migration, status })
    }

    /// Prepares and commits a formation.
    pub fn form_subassembly(&mut self, request: &FormRequest) -> Result<Formed, FormRefusal> {
        let plan = self.prepare_form(request)?;
        self.commit_form(plan)
    }
}

/// A publication failure made on purpose, for tests.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// None: the ordinary commit.
    None,
    /// The new file's write stops halfway, before anything is published.
    Staging,
    /// The new file is published, then the root's change fails.
    AfterPublication,
    /// The process ends right after the new file is published, before the root changes.
    Exit,
}

/// The status a [`Fault::Exit`] ends the process with.
#[doc(hidden)]
pub const FAULT_EXIT: i32 = 86;

/// Takes back a file this formation published, only while it is still exactly what was
/// written: another document is never removed.
fn withdraw(path: &Path, bytes: &[u8]) {
    if std::fs::read(path).is_ok_and(|now| now == bytes) {
        let _ = std::fs::remove_file(path);
    }
}

/// A file's place, absolute, to compare one resolution with another.
fn located(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// Writes the new file, never over another; `interrupted` stops the write halfway.
fn publish(path: &Path, bytes: &[u8], interrupted: bool) -> Result<(), FormRefusal> {
    let write =
        if interrupted { soliddraft_document::save::save_new_interrupted } else { soliddraft_document::save_new };
    write(path, bytes).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            FormRefusal::new(FormCode::DestinationExists, format!("{} already exists", path.display()))
                .caused_by(file_name(path))
        } else {
            FormRefusal::new(FormCode::Io, format!("cannot write {}: {e}", path.display())).caused_by(file_name(path))
        }
    })
}

/// The selected paths and the sub-assembly occurrence that holds them, if not the root.
fn selected_paths(
    doc: &AssemblyDocument,
    request: &FormRequest,
) -> Result<(Vec<OccurrencePath>, OccurrencePath), FormRefusal> {
    let names = |path: &OccurrencePath| doc.listed_names([path]).remove(0);
    if request.paths.is_empty() {
        return Err(invalid("select the parts to form into a sub-assembly"));
    }
    let mut prefix: Option<OccurrencePath> = None;
    for path in &request.paths {
        let steps = path.steps();
        let Some((last, before)) = steps.split_last() else {
            return Err(invalid(format!("{} is not a part", names(path))).caused_by(path.to_string()));
        };
        if last.member.is_some() {
            return Err(invalid(format!(
                "{} is a copy in a pattern. Choose the part itself, or the part in its sub-assembly.",
                names(path)
            ))
            .caused_by(path.to_string()));
        }
        let here = OccurrencePath(before.to_vec());
        match &prefix {
            None => prefix = Some(here),
            Some(first) if *first != here => {
                return Err(invalid(format!(
                    "{} is in another sub-assembly. Choose parts from one sub-assembly, or parts placed in this assembly itself.",
                    names(path)
                ))
                .caused_by(path.to_string()));
            }
            Some(_) => {}
        }
    }
    Ok((request.paths.clone(), prefix.unwrap_or_else(OccurrencePath::root)))
}

/// The selected components, in order, each a part placed directly in `truth`.
fn selection(
    doc: &AssemblyDocument,
    truth: &Assembly,
    paths: &[OccurrencePath],
    request: &FormRequest,
) -> Result<Vec<ComponentId>, FormRefusal> {
    let names = |path: &OccurrencePath| doc.listed_names([path]).remove(0);
    let mut out = Vec::new();
    for path in paths {
        let Some(c) = path.steps().last().map(|step| step.component) else {
            return Err(invalid(format!("{} is not a part", names(path))).caused_by(path.to_string()));
        };
        if out.contains(&c) {
            return Err(invalid(format!("{} is selected twice", names(path))).caused_by(path.to_string()));
        }
        let component = truth
            .component(c)
            .ok_or_else(|| invalid(format!("the assembly has no component {c}")).caused_by(path.to_string()))?;
        let source = truth.source(component.source).ok_or_else(|| invalid(format!("component {c} has no source")))?;
        if source.document.kind != DocKind::Part {
            return Err(unsupported(format!("{} is a sub-assembly. Choose parts only.", names(path)))
                .caused_by(path.to_string()));
        }
        out.push(c);
    }
    if !paths.contains(&request.origin) {
        return Err(invalid("the origin is one of the selected parts").caused_by(request.origin.to_string()));
    }
    Ok(out)
}

/// Refuses what the new file could not carry whole: anything but default visibility,
/// colour and quality, patterns, overrides and configurations on the selected parts. Each
/// refusal names the part as the tree does and says what to do about it.
fn check_carried(
    doc: &AssemblyDocument,
    truth: &Assembly,
    chosen: &BTreeSet<ComponentId>,
    names: &BTreeMap<ComponentId, OccurrencePath>,
    settings: Option<&[OccurrencePath]>,
) -> Result<(), FormRefusal> {
    let path_of = |c: &ComponentId| names.get(c).cloned().unwrap_or_else(|| OccurrencePath::from(*c));
    let refuse = |c: &ComponentId, what: &str| {
        let name = doc.listed_names([&path_of(c)]).remove(0);
        Err(unsupported(format!("{name} {what}")).caused_by(path_of(c).to_string()))
    };
    for c in chosen {
        let component = truth.component(*c).expect("checked");
        if component.hidden || component.suppressed {
            return refuse(c, "is hidden or suppressed. Show it first.");
        }
        if truth.patterns.iter().any(|p| p.seeds.contains(c) || p.rule.follows() == Some(*c)) {
            return refuse(c, "belongs to a pattern. Delete the pattern first.");
        }
        let lost = |m: &crate::mates::Mate| truth.unresolved_mates.contains(&m.id()) && m.components().contains(c);
        if truth.known_mates().any(lost) {
            return refuse(c, "has a mate that needs fixing. Fix or delete the mate first.");
        }
        let under = |p: &OccurrencePath| p.steps().first().is_some_and(|s| s.component == *c);
        if truth.overrides.iter().any(|o| under(&o.path)) {
            return refuse(c, "has settings of its own in this assembly. Clear them first.");
        }
        if truth.appearances.iter().any(|a| under(&a.path)) {
            return refuse(c, "has a colour given in this assembly. Clear the colour first.");
        }
        if truth.collision.iter().any(|a| under(&a.path)) {
            return refuse(c, "has a collision shape chosen in this assembly. Clear it first.");
        }
        if truth.cuts.iter().any(|cut| under(&cut.start.path) || cut.parts.iter().any(under)) {
            return refuse(c, "has an assembly cut or hole series. Delete it first.");
        }
        if truth.simulation.paths().any(under) {
            return refuse(c, "has simulation values given in this assembly. Clear them first.");
        }
        if truth.explode.iter().any(|s| s.occurrences.iter().any(under)) {
            return refuse(c, "is moved by the exploded view. Delete its explode steps first.");
        }
        if !truth.configurations.is_unused() {
            return refuse(c, "is in an assembly with configurations. Delete the configurations first.");
        }
    }
    if let Some(paths) = settings {
        for p in paths {
            if doc
                .settings()
                .overrides
                .iter()
                .any(|o| o.path.parse::<OccurrencePath>().is_ok_and(|q| q.steps().starts_with(p.steps())))
            {
                let name = doc.listed_names([p]).remove(0);
                let why = format!("{name} is shown at a quality of its own. Set it back to the assembly's first.");
                return Err(unsupported(why).caused_by(p.to_string()));
            }
        }
    }
    Ok(())
}

fn chain_refusal(error: ChainError) -> FormRefusal {
    match error {
        ChainError::Invalid(message) => invalid(message),
        ChainError::Missing(path) => FormRefusal::new(
            FormCode::MissingReference,
            format!("{path} cannot be found; the copy the assembly shows cannot stand in for it"),
        )
        .caused_by(path),
        ChainError::Stale(file) => FormRefusal::new(
            FormCode::StaleRevision,
            format!("{} changed; update the assembly first", file.display()),
        )
        .caused_by(file_name(&file)),
        ChainError::NotAssembly(path) => unsupported(format!("{path} is not a sub-assembly")),
    }
}

/// Maps a root path through the moved occurrences.
fn mapped_path(remaps: &[(OccurrencePath, OccurrencePath)], path: &OccurrencePath) -> OccurrencePath {
    for (old, new) in remaps {
        if path.steps().starts_with(old.steps()) {
            let rest = &path.steps()[old.steps().len()..];
            return OccurrencePath([new.steps(), rest].concat());
        }
    }
    path.clone()
}

/// Rewrites every occurrence path the truth keeps: overrides, colours, collision shapes,
/// cuts, the exploded view, simulation values, configurations, display states and quality.
fn rewrite_paths(truth: &mut Assembly, remaps: &[(OccurrencePath, OccurrencePath)]) {
    let map = |p: &OccurrencePath| mapped_path(remaps, p);
    for o in &mut truth.overrides {
        o.path = map(&o.path);
    }
    for a in &mut truth.appearances {
        a.path = map(&a.path);
    }
    for c in &mut truth.collision {
        c.path = map(&c.path);
    }
    for cut in &mut truth.cuts {
        cut.start.path = map(&cut.start.path);
        for p in &mut cut.parts {
            *p = map(p);
        }
        if let Some(records) = &mut cut.written {
            for record in records {
                record.path = map(&record.path);
            }
        }
    }
    for step in &mut truth.explode {
        for p in &mut step.occurrences {
            *p = map(p);
        }
    }
    truth.simulation.map_occurrences(&|p| Some(map(p)));
    for configuration in truth.configurations.iter_mut() {
        let Some(state) = configuration.state.as_mut() else { continue };
        for o in &mut state.overrides {
            o.path = map(&o.path);
        }
        for step in &mut state.explode {
            for p in &mut step.occurrences {
                *p = map(p);
            }
        }
    }
    for view in truth.viewport_states.views_mut() {
        for (path, _) in &mut view.hidden {
            *path = map(path);
        }
        for (path, _) in &mut view.appearances {
            *path = map(path);
        }
    }
    for overlay in &mut truth.settings.overrides {
        if let Ok(path) = overlay.path.parse::<OccurrencePath>() {
            overlay.path = map(&path).to_string();
        }
    }
    truth.settings.overrides.sort_by(|a, b| a.path.cmp(&b.path));
}

fn combine_remaps(
    prefixes: &[ComponentId],
    inner: &[(OccurrencePath, OccurrencePath)],
) -> Vec<(OccurrencePath, OccurrencePath)> {
    let mut out = Vec::new();
    for component in prefixes {
        for (old, new) in inner {
            let head = OccurrencePath::root().child(Step::component(*component));
            out.push((
                OccurrencePath([head.steps(), old.steps()].concat()),
                OccurrencePath([head.steps(), new.steps()].concat()),
            ));
        }
    }
    out.sort_by_key(|(old, _)| std::cmp::Reverse(old.steps().len()));
    out
}
