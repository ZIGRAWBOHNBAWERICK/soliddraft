//! Inputs for nominal CAD checks. A measurement of the current body never supplies its own target.

use crate::{Document, FaceRef};
use soliddraft_kernel_api::pmi::{Anchor, At, PartNotes, Pmi, PmiItem, PmiKind, SizeKind, Tolerance};
use soliddraft_kernel_api::{BodyId, ExactAxis, ExactAxisPlane, ExactSupport, FaceId, SupportEntity, SupportSource};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InputProblem {
    UnresolvedFace,
    UnresolvedDatum,
    MissingMeasurement,
    MissingNominal,
    AmbiguousNominal,
    UnsupportedPosition,
    UnsupportedWidth,
}

#[derive(Debug, PartialEq)]
pub(crate) struct DimensionInput {
    pub(crate) measured_mm: f64,
    pub(crate) nominal_mm: f64,
}

#[derive(Debug, PartialEq)]
pub(crate) struct PositionInput {
    /// In secondary, tertiary datum order. These are unsigned distances, not signed coordinates.
    pub(crate) measured_distances_mm: [f64; 2],
    /// Stored basic dimensions. A signed target needs additional design intent to select a side.
    pub(crate) basic_distances_mm: [f64; 2],
}

pub(crate) struct StatusInput<'a> {
    doc: &'a Document,
    body: BodyId,
}

impl<'a> StatusInput<'a> {
    pub(crate) fn new(doc: &'a Document, body: BodyId) -> Self {
        Self { doc, body }
    }

    fn faces(&self, refs: &[FaceRef]) -> Result<Vec<FaceId>, InputProblem> {
        let mut resolved = Vec::with_capacity(refs.len());
        for reference in refs {
            let face = self.doc.resolve_face(reference, self.body).map_err(|_| InputProblem::UnresolvedFace)?;
            if !resolved.contains(&face) {
                resolved.push(face);
            }
        }
        if resolved.is_empty() { Err(InputProblem::UnresolvedFace) } else { Ok(resolved) }
    }

    fn anchor(&self, anchor: &Anchor<FaceRef>) -> Result<Anchor<FaceId>, InputProblem> {
        Ok(Anchor { feature: self.faces(&anchor.feature)?, at: anchor.at })
    }

    fn measured<const N: usize>(&self, kind: PmiKind<FaceId>) -> Result<[f64; N], InputProblem> {
        let pmi = Pmi { items: vec![PmiItem { id: "Status measurement".into(), kind }], part: PartNotes::default() };
        let rows = self.doc.kernel().pmi_nominals(self.body, &pmi).map_err(|_| InputProblem::MissingMeasurement)?;
        let [values] = rows.as_slice() else { return Err(InputProblem::MissingMeasurement) };
        values.as_slice().try_into().map_err(|_| InputProblem::MissingMeasurement)
    }

    fn basic(&self, mut matches: impl FnMut(&PmiKind<FaceRef>) -> Option<f64>) -> Result<Option<f64>, InputProblem> {
        let mut found = None;
        for nominal in self.doc.pmi().items.iter().filter_map(|item| matches(&item.kind)) {
            if found.is_some_and(|previous| previous != nominal) {
                return Err(InputProblem::AmbiguousNominal);
            }
            found = Some(nominal);
        }
        Ok(found)
    }

    pub(crate) fn cylinder(
        &self,
        size: SizeKind,
        refs: &[FaceRef],
        nominal_mm: Option<f64>,
    ) -> Result<DimensionInput, InputProblem> {
        let faces = self.faces(refs)?;
        let nominal_mm = match nominal_mm {
            Some(_) => nominal_mm,
            None => self.basic_cylinder(size, &faces)?,
        }
        .ok_or(InputProblem::MissingNominal)?;
        let [measured_mm] = self.measured(PmiKind::Size {
            size,
            features: vec![faces],
            tolerance: Tolerance::None,
            through: false,
            thread: None,
            nominal: None,
        })?;
        Ok(DimensionInput { measured_mm, nominal_mm })
    }

    /// The design size a basic size of the same round face states.
    fn basic_cylinder(&self, size: SizeKind, faces: &[FaceId]) -> Result<Option<f64>, InputProblem> {
        self.basic(|kind| match kind {
            PmiKind::Size {
                size: basic_size, features, tolerance: Tolerance::Basic, nominal, thread: None, ..
            } if *basic_size == size
                && features.iter().any(|refs| self.faces(refs).is_ok_and(|ids| same_faces(&ids, faces))) =>
            {
                *nominal
            }
            _ => None,
        })
    }

    /// The nominal values of an item that states a design size, its own or a basic
    /// dimension's, which are the ones its status is judged by. `measured` fills in for a
    /// value nothing states; empty when none is stated.
    pub(crate) fn stated(&self, kind: &PmiKind<FaceRef>, measured: &[f64]) -> Vec<f64> {
        let own = matches!(kind, PmiKind::Size { nominal: Some(_), .. } | PmiKind::Location { nominal: Some(_), .. });
        let basic = |item: &PmiItem<FaceRef>| {
            use Tolerance::Basic;
            matches!(
                item.kind,
                PmiKind::Size { tolerance: Basic, nominal: Some(_), .. }
                    | PmiKind::Location { tolerance: Basic, nominal: Some(_), .. }
            )
        };
        if !own && !self.doc.pmi().items.iter().any(basic) {
            return Vec::new();
        }
        let round = |size, refs: &[FaceRef]| self.basic_cylinder(size, &self.faces(refs).ok()?).ok().flatten();
        let between = |pair: &[Vec<FaceRef>; 2], at| {
            let [from, to] = pair.each_ref().map(|refs| Some(Anchor { feature: self.faces(refs).ok()?, at }));
            self.basic_distance(&from?, &to?).ok().flatten()
        };
        let found = match kind {
            PmiKind::Size { size, features, thread, nominal, .. } => vec![nominal.or_else(|| {
                let mut each = features.iter().filter(|_| thread.is_none()).map(|refs| round(*size, refs));
                let first = each.next()??;
                each.all(|other| other == Some(first)).then_some(first)
            })],
            PmiKind::Hole { pilot, .. } => vec![round(SizeKind::Diameter, pilot)],
            PmiKind::Location { from, to, nominal, .. } => vec![
                nominal
                    .or_else(|| self.basic_distance(&self.anchor(from).ok()?, &self.anchor(to).ok()?).ok().flatten()),
            ],
            PmiKind::Slot { flats, ends, .. } => vec![between(ends, At::Outer), between(flats, At::Feature), None],
            PmiKind::Width { flats, .. } => vec![between(flats, At::Feature)],
            _ => return Vec::new(),
        };
        if found.len() != measured.len() || found.iter().all(Option::is_none) {
            return Vec::new();
        }
        found.into_iter().zip(measured).map(|(stated, measured)| stated.unwrap_or(*measured)).collect()
    }

    /// The distance a basic dimension states between the ends of the distance `kind`.
    pub(crate) fn stated_distance(&self, kind: &PmiKind<FaceId>) -> Option<f64> {
        let PmiKind::Location { from, to, .. } = kind else { return None };
        self.basic_distance(from, to).ok().flatten()
    }

    pub(crate) fn distance(
        &self,
        from: &Anchor<FaceRef>,
        to: &Anchor<FaceRef>,
        nominal_mm: Option<f64>,
    ) -> Result<DimensionInput, InputProblem> {
        self.dimension_distance(self.anchor(from)?, self.anchor(to)?, nominal_mm)
    }

    pub(crate) fn slot(&self, pair: &[Vec<FaceRef>; 2], width: bool) -> Result<DimensionInput, InputProblem> {
        let at = if width { At::Feature } else { At::Outer };
        let from = Anchor { feature: self.faces(&pair[0])?, at };
        let to = Anchor { feature: self.faces(&pair[1])?, at };
        self.dimension_distance(from, to, None)
    }

    pub(crate) fn width(&self, flats: &[Vec<FaceRef>; 2]) -> Result<DimensionInput, InputProblem> {
        let from = Anchor { feature: self.faces(&flats[0])?, at: At::Feature };
        let to = Anchor { feature: self.faces(&flats[1])?, at: At::Feature };
        let (a, b) = (
            self.plane(&from.feature).ok_or(InputProblem::UnsupportedWidth)?,
            self.plane(&to.feature).ok_or(InputProblem::UnsupportedWidth)?,
        );
        if a.axis != b.axis || a.positive == b.positive {
            return Err(InputProblem::UnsupportedWidth);
        }
        let width = self.dimension_distance(from, to, None)?;
        if width.measured_mm <= 0.0 {
            return Err(InputProblem::UnsupportedWidth);
        }
        Ok(width)
    }

    fn dimension_distance(
        &self,
        from: Anchor<FaceId>,
        to: Anchor<FaceId>,
        nominal_mm: Option<f64>,
    ) -> Result<DimensionInput, InputProblem> {
        let nominal_mm = match nominal_mm {
            Some(_) => nominal_mm,
            None => self.basic_distance(&from, &to)?,
        }
        .ok_or(InputProblem::MissingNominal)?;
        let [measured_mm] = self.measured(location(from, to))?;
        Ok(DimensionInput { measured_mm, nominal_mm })
    }

    fn basic_distance(&self, from: &Anchor<FaceId>, to: &Anchor<FaceId>) -> Result<Option<f64>, InputProblem> {
        self.basic(|kind| {
            let PmiKind::Location { from: basic_from, to: basic_to, tolerance: Tolerance::Basic, nominal } = kind
            else {
                return None;
            };
            let (a, b) = (self.anchor(basic_from).ok()?, self.anchor(basic_to).ok()?);
            let same = |x: &Anchor<FaceId>, y: &Anchor<FaceId>| x.at == y.at && same_faces(&x.feature, &y.feature);
            ((same(&a, from) && same(&b, to)) || (same(&a, to) && same(&b, from))).then_some(*nominal).flatten()
        })
    }

    fn datum(&self, letter: &str) -> Result<(Anchor<FaceId>, ExactAxisPlane), InputProblem> {
        if self.doc.pmi().items.iter().any(|item| matches!(&item.kind, PmiKind::DatumTarget(t) if t.datum == letter)) {
            return Err(InputProblem::UnsupportedPosition);
        }
        let refs = self.doc.pmi().datum_feature(letter).ok_or(InputProblem::UnresolvedDatum)?;
        let faces = self.faces(refs).map_err(|_| InputProblem::UnresolvedDatum)?;
        let plane = self.plane(&faces).ok_or(InputProblem::UnsupportedPosition)?;
        Ok((Anchor { feature: faces, at: At::Feature }, plane))
    }

    fn plane(&self, faces: &[FaceId]) -> Option<ExactAxisPlane> {
        let mut plane = None;
        for face in faces {
            let support = self.doc.kernel().face_support_plane(self.body, *face).ok()?;
            if plane.as_ref().is_some_and(|previous| *previous != support) {
                return None;
            }
            plane = Some(support);
        }
        plane
    }

    pub(crate) fn position(&self, refs: &[FaceRef], frame: [&str; 3]) -> Result<PositionInput, InputProblem> {
        let faces = self.faces(refs)?;
        let (_, primary) = self.datum(frame[0])?;
        let (secondary_anchor, secondary) = self.datum(frame[1])?;
        let (tertiary_anchor, tertiary) = self.datum(frame[2])?;
        if primary.axis == secondary.axis || primary.axis == tertiary.axis || secondary.axis == tertiary.axis {
            return Err(InputProblem::UnsupportedPosition);
        }
        let transverse = [secondary.axis.index(), tertiary.axis.index()];
        let mut first: Option<ExactAxis> = None;
        for face in &faces {
            let support = self
                .doc
                .kernel()
                .entity_support(self.body, SupportEntity::Face(*face))
                .map_err(|_| InputProblem::UnsupportedPosition)?;
            let ExactSupport::Axis(axis) = support else { return Err(InputProblem::UnsupportedPosition) };
            if axis.source != SupportSource::Cylinder || axis.axis != primary.axis {
                return Err(InputProblem::UnsupportedPosition);
            }
            if first.as_ref().is_some_and(|old| transverse.iter().any(|&i| old.through[i] != axis.through[i])) {
                return Err(InputProblem::UnsupportedPosition);
            }
            first.get_or_insert(axis);
        }
        let target = Anchor { feature: faces, at: At::Feature };
        let basic = |anchor| self.basic_distance(anchor, &target)?.ok_or(InputProblem::MissingNominal);
        let basic_distances_mm = [basic(&secondary_anchor)?, basic(&tertiary_anchor)?];
        let [b] = self.measured(location(secondary_anchor, target.clone()))?;
        let [c] = self.measured(location(tertiary_anchor, target))?;
        Ok(PositionInput { measured_distances_mm: [b, c], basic_distances_mm })
    }
}

fn same_faces(a: &[FaceId], b: &[FaceId]) -> bool {
    a.len() == b.len() && a.iter().all(|face| b.contains(face))
}

fn location(from: Anchor<FaceId>, to: Anchor<FaceId>) -> PmiKind<FaceId> {
    PmiKind::Location { from, to, tolerance: Tolerance::None, nominal: None }
}
