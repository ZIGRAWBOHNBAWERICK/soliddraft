//! Body operations and their starting selections.

use super::SolidDraftApp;
use crate::document::{ChamferParams, DraftParams, FeatureId, FeatureStatus, FilletParams, Reference, Selection};
use crate::state::{EditorParams, NoteKind};
use soliddraft_model::sketch::P2;

#[derive(Clone, Debug, PartialEq)]
pub enum BodyAction {
    StartFillet,
    StartChamfer,
    StartPattern { circular: bool },
    StartMirror,
    StartSlot,
    StartReferencePlane,
    StartDraft,
    DeleteFace,
    MoveFace,
    OffsetFace,
    ReplaceFace,
    StartShell,
    NewBody,
    SelectBody(u32),
    RenameBody,
    StartCombine,
    StartShape(soliddraft_model::ShapeEdit),
    StartOffset,
    StartThicken,
    StartEdgeFlange,
    StartThread,
    StartParting,
    StartPlastic(crate::plastic::PlasticKind),
    StartLattice,
    StartGyroid,
    StartFreeform,
    StartRepair(FeatureId),
}

impl SolidDraftApp {
    /// Brings the whole of an opened freeform shape into view.
    fn fit_form(&mut self) {
        self.state.refresh_form();
        let bounds = self.state.doc.bounds();
        let Some(body) = self.state.form().and_then(|form| form.body()) else { return };
        let corner = |end: usize| glam::DVec3::from(body.map(|ends| ends[end])).as_vec3();
        let (low, high) = bounds.unwrap_or((corner(0), corner(1)));
        self.state.viewport.camera.fit_framed(Some((low.min(corner(0)), high.max(corner(1)))));
    }

    pub(super) fn dispatch_body(&mut self, action: BodyAction) {
        match action {
            BodyAction::StartFillet | BodyAction::StartChamfer => {
                let chamfer = matches!(action, BodyAction::StartChamfer);
                let params = if chamfer {
                    EditorParams::Chamfer(ChamferParams { edges: Vec::new(), distance: 2.0, other_distance: None })
                } else {
                    EditorParams::Fillet(FilletParams { edges: Vec::new(), radius: 4.0, style: Default::default() })
                };
                self.open_editor(None, params);
                // A picked edge or face is the panel's first pick, as if made with it open.
                if let Some(pick @ (Selection::Edge(_) | Selection::Face(_) | Selection::Vertex(_))) =
                    self.state.doc.selection
                    && let Some(editor) = self.state.editor.as_mut()
                {
                    crate::fillet_collect::collect(editor, &self.state.doc, pick);
                }
                self.state.doc.selection = None;
            }
            BodyAction::StartPattern { circular } => {
                let layout = if circular {
                    soliddraft_model::PatternSpec::Circular {
                        axis_origin: soliddraft_kernel_api::Vec3::ZERO,
                        axis_direction: soliddraft_kernel_api::Vec3::Z,
                        count: 4,
                        angle: 90.0,
                    }
                } else {
                    soliddraft_model::PatternSpec::Linear {
                        direction: soliddraft_kernel_api::Vec3::X,
                        spacing: 20.0,
                        count: 3,
                        second: None,
                    }
                };
                self.open_editor(
                    None,
                    EditorParams::Pattern(soliddraft_model::PatternFeature {
                        layout,
                        source: self.state.doc.selection.and_then(|selection| match selection {
                            Selection::Feature(id) => self
                                .state
                                .doc
                                .feature(id)
                                .filter(|f| f.kind.to_model().can_pattern_feature())
                                .map(|_| soliddraft_model::FeatureId(id as u32)),
                            _ => None,
                        }),
                        skipped: Vec::new(),
                    }),
                );
            }
            BodyAction::StartReferencePlane => {
                let source = match self.state.doc.selection {
                    Some(Selection::Feature(id)) if self.state.doc.feature(id).is_some_and(|f| f.kind.is_plane()) => {
                        soliddraft_model::SketchPlane::Feature {
                            feature: soliddraft_model::FeatureId(id as u32),
                            offset: 10.0,
                        }
                    }
                    Some(Selection::Face(id)) => match self.state.doc.face_ref(id) {
                        Some(face) => soliddraft_model::SketchPlane::FaceOffset { face, offset: 10.0 },
                        None => {
                            self.state.note("Choose a planar face or reference plane", NoteKind::Refused);
                            return;
                        }
                    },
                    Some(Selection::Reference(Reference::Plane(plane))) => {
                        soliddraft_model::SketchPlane::Datum { datum: plane.to_model(), offset: 10.0 }
                    }
                    _ => {
                        soliddraft_model::SketchPlane::Datum { datum: soliddraft_model::DatumPlane::Top, offset: 10.0 }
                    }
                };
                self.open_editor(None, EditorParams::ReferencePlane(source));
            }
            BodyAction::StartMirror => {
                let mut plane = match self.state.doc.selection.and_then(|s| match s {
                    Selection::Face(f) => self.state.doc.face_ref(f),
                    _ => None,
                }) {
                    Some(face) => soliddraft_model::PlaneRef::Face { face },
                    None => {
                        soliddraft_model::PlaneRef::Datum { datum: soliddraft_model::DatumPlane::Right, offset: 0.0 }
                    }
                };
                if let Some(Selection::Feature(id)) = self.state.doc.selection
                    && self.state.doc.feature(id).is_some_and(|f| f.kind.is_plane())
                {
                    plane = soliddraft_model::PlaneRef::Feature { feature: soliddraft_model::FeatureId(id as u32) };
                }
                // A selected feature is the one to mirror; nothing or the body is the whole body.
                let sources = match self.state.doc.selection {
                    Some(Selection::Feature(id))
                        if self.state.doc.feature(id).is_some_and(|f| f.kind.to_model().can_mirror_feature()) =>
                    {
                        vec![soliddraft_model::FeatureId(id as u32)]
                    }
                    _ => Vec::new(),
                };
                self.open_editor(
                    None,
                    EditorParams::Mirror(soliddraft_model::MirrorFeature { plane, keep_original: true, sources }),
                );
                self.state.doc.selection = None;
            }
            BodyAction::StartSlot => {
                // On a picked planar face, a 20 mm mounting slot across its middle; else on
                // the Top plane at the origin.
                let picked = self.state.doc.selection.and_then(|s| match s {
                    Selection::Face(f) => {
                        let face = self.state.doc.face_ref(f)?;
                        let plane = self.state.doc.face_plane(f)?;
                        let body = self.state.doc.display_body()?;
                        let centre = self.state.doc.kernel().topology(body).ok()?.face(f)?.centroid - plane.origin;
                        Some((face, P2::new(centre.dot(plane.x_dir), centre.dot(plane.y_dir()))))
                    }
                    _ => None,
                });
                let (plane, middle) = match picked {
                    Some((face, middle)) => (soliddraft_model::PlaneRef::Face { face }, middle),
                    None => (
                        soliddraft_model::PlaneRef::Datum { datum: soliddraft_model::DatumPlane::Top, offset: 0.0 },
                        P2::ZERO,
                    ),
                };
                let (start, end) = (middle - P2::new(10.0, 0.0), middle + P2::new(10.0, 0.0));
                self.open_editor(
                    None,
                    EditorParams::Slot(soliddraft_model::slot::SlotFeature::mounting(plane, start, end, 6.0)),
                );
                self.state.doc.selection = None;
            }
            BodyAction::StartLattice => {
                self.open_editor(None, EditorParams::Lattice(soliddraft_model::LatticeFeature::default()));
                self.state.doc.selection = None;
            }
            BodyAction::StartGyroid => {
                self.open_editor(None, EditorParams::Gyroid(soliddraft_model::GyroidFeature::default()));
                self.state.doc.selection = None;
            }
            BodyAction::StartFreeform => match crate::form::FormEditor::new(&**self.state.doc.kernel()) {
                Ok(form) => {
                    self.open_editor(None, EditorParams::Form(Box::new(form)));
                    self.state.doc.selection = None;
                    self.fit_form();
                }
                Err(why) => self.state.note(why, NoteKind::Error),
            },
            BodyAction::NewBody => self.state.doc.new_body(),
            BodyAction::SelectBody(key) => self.state.doc.select_body(key),
            BodyAction::RenameBody => crate::tree::rename_body(&mut self.state),
            BodyAction::StartCombine => {
                self.state.doc.combine_form = crate::multibody::CombineForm::new(&self.state.doc);
            }
            BodyAction::StartShape(edit) => {
                self.open_editor(None, EditorParams::Shape(edit));
                self.state.doc.selection = None;
            }
            BodyAction::StartOffset => {
                self.open_editor(None, EditorParams::Offset(soliddraft_model::OffsetFeature { distance: 1.0 }));
                self.state.doc.selection = None;
            }
            BodyAction::StartThicken => {
                let faces = match self.state.doc.selection {
                    Some(Selection::Face(face)) => self.state.doc.any_face_ref(face).into_iter().collect(),
                    _ => Vec::new(),
                };
                self.open_editor(
                    None,
                    EditorParams::Thicken(soliddraft_model::ThickenFeature {
                        faces,
                        thickness: 2.0.into(),
                        side: soliddraft_kernel_api::ThickenSide::Front,
                    }),
                );
                self.state.doc.selection = None;
            }
            BodyAction::StartEdgeFlange => {
                let edge = match self.state.doc.selection {
                    Some(Selection::Edge(edge)) => self.state.doc.edge_ref(edge),
                    _ => None,
                };
                self.open_editor(None, EditorParams::EdgeFlange(crate::sheet_metal::form::EdgeFlangeForm::new(edge)));
                self.state.doc.selection = None;
            }
            BodyAction::StartThread => {
                let edge = match self.state.doc.selection {
                    Some(Selection::Edge(edge)) => Some(edge),
                    _ => None,
                };
                let form = crate::shaft_thread::ThreadForm::new(&self.state.doc, edge);
                self.open_editor(None, EditorParams::Thread(form));
                self.state.doc.selection = None;
            }
            BodyAction::StartParting => {
                let source = match self.state.doc.selection {
                    Some(Selection::Feature(id)) if self.state.doc.feature(id).is_some_and(|f| f.kind.is_plane()) => {
                        let feature = soliddraft_model::FeatureId(id as u32);
                        soliddraft_model::SketchPlane::Feature { feature, offset: 0.0 }
                    }
                    Some(Selection::Face(face)) => match self.state.doc.face_ref(face) {
                        Some(face) => soliddraft_model::SketchPlane::FaceOffset { face, offset: 0.0 },
                        None => {
                            self.state.note("Choose a planar face or reference plane", NoteKind::Refused);
                            return;
                        }
                    },
                    Some(Selection::Reference(Reference::Plane(plane))) => {
                        soliddraft_model::SketchPlane::Datum { datum: plane.to_model(), offset: 0.0 }
                    }
                    _ => soliddraft_model::SketchPlane::Datum { datum: soliddraft_model::DatumPlane::Top, offset: 0.0 },
                };
                let parting = soliddraft_model::plastic::PartingFeature::on(source);
                self.open_editor(None, EditorParams::Parting(parting));
                self.state.doc.selection = None;
            }
            BodyAction::StartPlastic(kind) => {
                let Some(mut form) = crate::plastic::form::PlasticForm::new(&self.state.doc, kind) else {
                    self.state.note("Add a parting plane first", NoteKind::Refused);
                    return;
                };
                if let Some(Selection::Face(face)) = self.state.doc.selection {
                    form.pick(&self.state.doc, face, None);
                }
                self.open_editor(None, EditorParams::Plastic(Box::new(form)));
                self.state.doc.selection = None;
            }
            BodyAction::StartShell => {
                let open_faces = match self.state.doc.selection {
                    Some(Selection::Face(face)) => self.state.doc.any_face_ref(face).into_iter().collect(),
                    _ => Vec::new(),
                };
                self.open_editor(
                    None,
                    EditorParams::Shell(soliddraft_model::ShellFeature {
                        open_faces: soliddraft_model::ShellOpenings::Faces(open_faces),
                        thickness: 2.0.into(),
                    }),
                );
                self.state.doc.selection = None;
            }
            BodyAction::StartDraft => {
                let faces = match self.state.doc.selection {
                    Some(Selection::Face(f)) => self.state.doc.any_face_ref(f).into_iter().collect(),
                    _ => Vec::new(),
                };
                self.open_editor(None, EditorParams::Draft(Box::new(DraftParams { faces, ..Default::default() })));
                self.state.doc.selection = None;
            }
            BodyAction::DeleteFace | BodyAction::MoveFace | BodyAction::OffsetFace | BodyAction::ReplaceFace => {
                use soliddraft_model::{DirectFaceFeature, DirectFaceOperation};

                let face = match self.state.doc.selection {
                    Some(Selection::Face(face)) => self.state.doc.any_face_ref(face),
                    _ => None,
                };
                let edit = match action {
                    BodyAction::DeleteFace => DirectFaceOperation::Delete,
                    BodyAction::MoveFace => DirectFaceOperation::Move { translation: Default::default(), turn: None },
                    BodyAction::OffsetFace => DirectFaceOperation::Offset { distance: 1.0 },
                    BodyAction::ReplaceFace => DirectFaceOperation::Replace { support: None, plane: None },
                    _ => unreachable!(),
                };
                self.open_editor(None, EditorParams::DirectFace(DirectFaceFeature { face, edit }));
                self.state.doc.selection = None;
            }
            BodyAction::StartRepair(id) => {
                let Some(FeatureStatus::NeedsRepair(items)) = self.state.doc.feature(id).map(|f| f.status.clone())
                else {
                    return;
                };
                let n = items.len();
                self.open_editor(Some(id), EditorParams::Repair { items, chosen: vec![None; n], active: 0 });
                self.state
                    .note("Choose a replacement plane in the tree, or an edge or face in the viewport", NoteKind::Info);
            }
        }
    }
}
