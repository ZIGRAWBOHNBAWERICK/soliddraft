//! A part's material and appearances.
//!
//! Face colours take precedence over body, feature, part and material colours.
//! Persistent face names and body keys keep assignments attached through rebuilds.
//! The part stores copies of the materials and appearances it uses.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use soliddraft_document::{ConfigScope, ConfigurationId, display_state::DisplayStates};
use soliddraft_kernel_api::FaceId;
use soliddraft_materials::{Appearance, AppearanceId, Mass, Material, MaterialId, Snapshots, Unknown, scope};

use crate::document::Document;
use crate::feature::FeatureId;
use crate::reference::{self, FaceRef, Generator, RepairReason, SourceFaces, View};

/// Where an appearance is applied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum AppearanceTarget {
    /// The whole part.
    Part,
    /// A solid body, by its stable model key.
    Body {
        /// The model body key.
        body: u32,
    },
    /// Every face a feature made, through later splits.
    Feature {
        /// The feature.
        feature: FeatureId,
    },
    /// One face, by its persistent name.
    Face {
        /// The face.
        face: FaceRef,
    },
}

impl AppearanceTarget {
    /// True when both name the same place, however their fingerprints were taken: two
    /// references to a face are the same place when they name the same feature,
    /// generator and ordinal.
    pub fn same_place(&self, other: &AppearanceTarget) -> bool {
        match (self, other) {
            (AppearanceTarget::Part, AppearanceTarget::Part) => true,
            (AppearanceTarget::Body { body: a }, AppearanceTarget::Body { body: b }) => a == b,
            (AppearanceTarget::Feature { feature: a }, AppearanceTarget::Feature { feature: b }) => a == b,
            (AppearanceTarget::Face { face: a }, AppearanceTarget::Face { face: b }) => a.same_face(b),
            _ => false,
        }
    }

    /// How specific the target is.
    fn level(&self) -> u8 {
        match self {
            AppearanceTarget::Part => 0,
            AppearanceTarget::Feature { .. } => 1,
            AppearanceTarget::Body { .. } => 2,
            AppearanceTarget::Face { .. } => 3,
        }
    }
}

/// What [`AppearanceTarget::same_place`] compares, so that a place is looked up among thousands.
#[derive(PartialEq, Eq, Hash)]
enum Place<'a> {
    Part,
    Body(u32),
    Feature(FeatureId),
    /// A face told by its number alone.
    Bare(FeatureId, &'a Generator, u32),
    /// The number of a face told by its sources.
    Numbered(FeatureId, &'a Generator, u32),
    Sources(FeatureId, &'a Generator, &'a SourceFaces),
}

impl<'a> Place<'a> {
    /// What a target is known by, or with `seeking`, what the ones at its place are.
    fn of(target: &'a AppearanceTarget, seeking: bool) -> impl Iterator<Item = Place<'a>> {
        let (first, second) = match target {
            AppearanceTarget::Part => (Place::Part, None),
            AppearanceTarget::Body { body } => (Place::Body(*body), None),
            AppearanceTarget::Feature { feature } => (Place::Feature(*feature), None),
            AppearanceTarget::Face { face: FaceRef { feature, generator, ordinal, of, .. } } => {
                let bare = Place::Bare(*feature, generator, *ordinal);
                let numbered = Place::Numbered(*feature, generator, *ordinal);
                match (of.is_empty(), seeking) {
                    (true, false) => (bare, None),
                    (true, true) => (bare, Some(numbered)),
                    (false, false) => (Place::Sources(*feature, generator, of), Some(numbered)),
                    (false, true) => (Place::Sources(*feature, generator, of), Some(bare)),
                }
            }
        };
        std::iter::once(first).chain(second)
    }
}

/// The places in a list of targets, by [`AppearanceTarget::same_place`].
#[derive(Default)]
struct Placed<'a>(HashMap<Place<'a>, Vec<usize>>);

impl<'a> Placed<'a> {
    fn add(&mut self, target: &'a AppearanceTarget, at: usize) {
        Place::of(target, false).for_each(|place| self.0.entry(place).or_default().push(at));
    }

    /// Forgets that `target` is at `at`.
    fn remove(&mut self, target: &'a AppearanceTarget, at: usize) {
        Place::of(target, false).for_each(|place| {
            if let Some(list) = self.0.get_mut(&place) {
                list.retain(|other| *other != at)
            }
        });
    }

    /// Those at the same place as `target`, in order.
    fn at(&self, target: &AppearanceTarget) -> Vec<usize> {
        let mut found: Vec<usize> =
            Place::of(target, true).filter_map(|place| self.0.get(&place)).flatten().copied().collect();
        found.sort_unstable();
        found
    }

    /// Takes those at the same place as `target` that `which` picks.
    fn take(&mut self, target: &'a AppearanceTarget, which: impl Fn(usize) -> bool) -> Vec<usize> {
        let taken: Vec<usize> = self.at(target).into_iter().filter(|at| which(*at)).collect();
        if !taken.is_empty() {
            Place::of(target, true).for_each(|place| {
                if let Some(list) = self.0.get_mut(&place) {
                    list.retain(|at| !which(*at))
                }
            });
        }
        taken
    }
}

/// An appearance put somewhere or, with `None`, taken away.
pub(crate) type Colour<'a> = (&'a AppearanceTarget, Option<&'a Appearance>, &'a ConfigScope);

/// An appearance applied somewhere in the part, in some configurations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppearanceAssignment {
    /// Where.
    #[serde(flatten)]
    pub target: AppearanceTarget,
    /// Which appearance; the part holds its copy.
    pub appearance: AppearanceId,
    /// In which configurations.
    #[serde(flatten)]
    pub scope: ConfigScope,
}

/// A part or body material, in some configurations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialAssignment {
    /// The body key, or the whole part when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<u32>,
    /// Which material; the part holds its copy.
    pub material: MaterialId,
    /// In which configurations.
    #[serde(flatten)]
    pub scope: ConfigScope,
}

/// Visibility and appearance overrides for a part display state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartDisplay {
    /// Stable keys of hidden bodies.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<u32>,
    /// Appearance overrides, stored by value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appearances: Vec<(AppearanceTarget, Appearance)>,
}

impl PartDisplay {
    /// Overrides the appearance of a target in this state, or restores its inherited appearance.
    pub fn paint(&mut self, target: AppearanceTarget, appearance: Option<Appearance>) {
        self.appearances.retain(|(place, _)| !place.same_place(&target));
        if let Some(appearance) = appearance {
            self.appearances.push((target, appearance));
        }
    }
}

/// Everything about a part's materials and appearances that its file holds, as the
/// `material`, `appearances` and `snapshots` keys of `part.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PartMaterials {
    /// The material assignments; at most one per scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material: Vec<MaterialAssignment>,
    /// The appearance assignments, at most one per place and scope, in the order they
    /// were made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appearances: Vec<AppearanceAssignment>,
    /// The copies of every material and appearance the assignments name.
    #[serde(default, skip_serializing_if = "Snapshots::is_empty")]
    pub snapshots: Snapshots,
    /// Named display states and each configuration's selection.
    #[serde(default, skip_serializing_if = "DisplayStates::is_empty")]
    pub display_states: DisplayStates<PartDisplay>,
}

impl PartMaterials {
    /// True when the part has no material and no appearance.
    pub fn is_empty(&self) -> bool {
        self.material.is_empty()
            && self.appearances.is_empty()
            && self.snapshots.is_empty()
            && self.display_states.is_empty()
    }

    /// Applies appearances one after another, each at a place in some configurations, replacing
    /// the one there, or removes it with `None`, and drops the copies nothing uses any more. With
    /// `everywhere` each replaces those at its place in any configuration.
    pub(crate) fn assign(&mut self, colours: &[Colour], everywhere: bool) {
        let before = std::mem::take(&mut self.appearances);
        let scope = |at: usize| before.get(at).map_or_else(|| colours[at - before.len()].2, |a| &a.scope);
        let mut kept: Vec<bool> = vec![true; before.len()];
        let mut placed = Placed::default();
        before.iter().enumerate().for_each(|(at, a)| placed.add(&a.target, at));
        for (at, (target, appearance, own)) in (before.len()..).zip(colours) {
            for replaced in placed.take(target, |other| everywhere || scope(other) == *own) {
                kept[replaced] = false;
            }
            kept.push(appearance.is_some());
            if appearance.is_some() {
                placed.add(target, at);
            }
        }
        drop(placed);
        let (old, new) = kept.split_at(before.len());
        let old: Vec<bool> = old.to_vec();
        let new = colours.iter().zip(new).filter(|(_, kept)| **kept).filter_map(|((target, appearance, scope), _)| {
            let appearance = appearance.as_ref()?.id.clone();
            Some(AppearanceAssignment { target: (*target).clone(), appearance, scope: (*scope).clone() })
        });
        let new: Vec<_> = new.collect();
        let stay = before.into_iter().zip(old).filter_map(|(assignment, kept)| kept.then_some(assignment));
        self.appearances = stay.chain(new).collect();
        self.snapshots.put_appearances(colours.iter().filter_map(|(_, appearance, _)| *appearance));
        self.prune();
    }

    /// Drops the copies no assignment uses.
    pub(crate) fn prune(&mut self) {
        let materials: Vec<MaterialId> = self.material.iter().map(|m| m.material.clone()).collect();
        let appearances: Vec<AppearanceId> = self.appearances.iter().map(|a| a.appearance.clone()).collect();
        self.snapshots.retain_used(&materials, &appearances);
    }

    /// Why the file's materials section is inconsistent, if it is: an assignment
    /// naming a material or appearance the file holds no copy of.
    pub(crate) fn check(&self) -> Result<(), String> {
        self.display_states.check()?;
        for state in self.display_states.states() {
            let mut placed = Placed::default();
            for (i, (target, appearance)) in state.view.appearances.iter().enumerate() {
                if let Some(problem) = appearance.problems().first() {
                    return Err(problem.to_string());
                }
                if !placed.at(target).is_empty() {
                    return Err(format!("Duplicate appearance target in {}", state.name));
                }
                placed.add(target, i);
            }
        }
        for m in &self.material {
            if self.snapshots.material(&m.material).is_none() {
                return Err(format!("the material {} has no copy in the file", m.material));
            }
        }
        for a in &self.appearances {
            if self.snapshots.appearance(&a.appearance).is_none() {
                return Err(format!("the appearance {} has no copy in the file", a.appearance));
            }
        }
        Ok(())
    }
}

/// An appearance assignment whose place is not in the part any more, or not as it was.
/// It stays in the part, and applies again if its face comes back (a feature is
/// unsuppressed, an edit is undone); the properties panel offers to re-point it or
/// remove it.
#[derive(Clone, Debug, PartialEq)]
pub struct LostAppearance {
    /// The assignment itself: a display state's own ones are not among the part's.
    pub assignment: AppearanceAssignment,
    /// Why.
    pub reason: RepairReason,
    /// The problem, for people.
    pub message: String,
}

/// The appearance of every face of the part's body, as a renderer reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct AppearanceTable {
    /// The appearances in use. Index 0 is the part's own: what a face with no
    /// appearance of its own or its feature's shows.
    pub appearances: Vec<Appearance>,
    /// The faces that show another appearance than index 0, and its index.
    pub faces: HashMap<FaceId, u32>,
    /// The appearance a body's faces inherit before feature or face overrides.
    pub bodies: HashMap<u32, u32>,
    /// Assignments that did not apply.
    pub lost: Vec<LostAppearance>,
}

impl AppearanceTable {
    /// The inherited appearance of a body.
    pub fn of_body(&self, body: u32) -> &Appearance {
        &self.appearances[self.bodies.get(&body).copied().unwrap_or(0) as usize]
    }

    /// The appearance a face shows.
    pub fn of(&self, face: FaceId) -> &Appearance {
        &self.appearances[self.faces.get(&face).copied().unwrap_or(0) as usize]
    }
}

fn material_in<'a>(
    m: &'a PartMaterials,
    body: Option<u32>,
    configuration: Option<&ConfigurationId>,
) -> Option<&'a Material> {
    scope::pick(m.material.iter().filter(|a| a.body == body), |a| &a.scope, configuration)
        .and_then(|a| m.snapshots.material(&a.material))
}

fn part_override<'a>(m: &'a PartMaterials, configuration: Option<&ConfigurationId>) -> Option<&'a AppearanceId> {
    scope::pick(m.appearances.iter().filter(|a| a.target == AppearanceTarget::Part), |a| &a.scope, configuration)
        .map(|a| &a.appearance)
}

fn part_appearance_in(m: &PartMaterials, configuration: Option<&ConfigurationId>) -> Appearance {
    part_override(m, configuration)
        .or_else(|| material_in(m, None, configuration).and_then(|mat| mat.default_appearance.as_ref()))
        .and_then(|id| m.snapshots.appearance(id))
        .cloned()
        .unwrap_or_else(Appearance::default_part)
}

/// Where an appearance is in the table, which gets it when it is new. `slots` are the table's own
/// by id: every face of a scan can have a colour of its own.
fn appearance_slot(table: &mut AppearanceTable, slots: &mut Slots, appearance: &Appearance) -> u32 {
    let slots = slots.entry(appearance.id.clone()).or_default();
    if let Some(slot) = slots.iter().find(|slot| table.appearances[**slot as usize] == *appearance) {
        return *slot;
    }
    let slot = table.appearances.len() as u32;
    table.appearances.push(appearance.clone());
    slots.push(slot);
    slot
}

type Slots = HashMap<AppearanceId, Vec<u32>>;

/// Why a part has no mass to show.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum MassError {
    /// The part has no material, or its material no density.
    #[error("{0}")]
    Unknown(Unknown),
    /// The part has no body yet.
    #[error("the part has no body")]
    NoBody,
    /// The kernel could not measure the body.
    #[error("the body could not be measured: {0}")]
    Kernel(String),
}

impl Document {
    /// The part's material and appearance assignments and the copies they use.
    pub fn materials(&self) -> &PartMaterials {
        &self.materials
    }

    /// The part's material in a configuration (`None` for the default one), from the
    /// copy the part holds.
    pub fn material(&self, configuration: Option<&ConfigurationId>) -> Option<&Material> {
        material_in(&self.materials, None, configuration)
    }

    /// The effective material of one solid body, inheriting the part material.
    pub fn body_material(&self, body: u32, configuration: Option<&ConfigurationId>) -> Option<&Material> {
        material_in(&self.materials, Some(body), configuration).or_else(|| self.material(configuration))
    }

    /// What a face with no appearance of its own or its feature's shows: the part's
    /// appearance, else the material's default appearance, else SolidDraft's default.
    pub fn part_appearance(&self, configuration: Option<&ConfigurationId>) -> Appearance {
        part_appearance_in(&self.display_materials(configuration), configuration)
    }

    /// The appearance of every face of the part's body in a configuration, with the
    /// assignments that did not apply.
    pub fn appearance_table(&self, configuration: Option<&ConfigurationId>) -> AppearanceTable {
        self.appearance_table_in(&self.display_materials(configuration), configuration)
    }

    /// The appearance table as it would be with `appearance` applied at `target` in
    /// every configuration (or removed there with `None`), without changing the part.
    /// The properties panel shows a colour or a transparency this way while it is
    /// still being dragged, and applies it once as one undo step.
    pub fn appearance_table_previewing(
        &self,
        configuration: Option<&ConfigurationId>,
        target: &AppearanceTarget,
        appearance: Option<&Appearance>,
    ) -> AppearanceTable {
        let mut m = self.materials.clone();
        let active = m.display_states.selected(configuration).cloned();
        if let Some(mut active) = active {
            active.view.paint(target.clone(), appearance.cloned());
            m.display_states.put(active).expect("the loaded display state is valid");
            m = Self::overlay_display(&m, configuration).into_owned();
        } else {
            m.assign(&[(target, appearance, &ConfigScope::All)], false);
        }
        self.appearance_table_in(&m, configuration)
    }

    fn display_materials(&self, configuration: Option<&ConfigurationId>) -> std::borrow::Cow<'_, PartMaterials> {
        Self::overlay_display(&self.materials, configuration)
    }

    fn overlay_display<'a>(
        base: &'a PartMaterials,
        configuration: Option<&ConfigurationId>,
    ) -> std::borrow::Cow<'a, PartMaterials> {
        let Some(state) = base.display_states.selected(configuration).filter(|s| !s.view.appearances.is_empty()) else {
            return std::borrow::Cow::Borrowed(base);
        };
        let mut resolved = base.clone();
        let shown = state.view.appearances.iter();
        let shown: Vec<Colour> =
            shown.map(|(target, appearance)| (target, Some(appearance), &ConfigScope::All)).collect();
        resolved.assign(&shown, true);
        std::borrow::Cow::Owned(resolved)
    }

    fn appearance_table_in(&self, m: &PartMaterials, configuration: Option<&ConfigurationId>) -> AppearanceTable {
        let mut table = AppearanceTable {
            appearances: vec![part_appearance_in(m, configuration)],
            faces: HashMap::new(),
            bodies: HashMap::new(),
            lost: Vec::new(),
        };
        let mut slots = Slots::from([(table.appearances[0].id.clone(), vec![0])]);
        // The assignment that holds at each place, most specific place last so it wins.
        let mut chosen: Vec<(usize, &AppearanceAssignment)> = Vec::new();
        let mut placed = Placed::default();
        for (i, a) in m.appearances.iter().enumerate() {
            if a.target == AppearanceTarget::Part || !scope::applies(&a.scope, configuration) {
                continue;
            }
            match placed.at(&a.target).first().copied() {
                // Two references to one face can be known by different things, so the place is
                // known by what the one that holds is known by.
                Some(at) if scope::rank(&a.scope) >= scope::rank(&chosen[at].1.scope) => {
                    placed.remove(&chosen[at].1.target, at);
                    placed.add(&a.target, at);
                    chosen[at] = (i, a);
                }
                Some(_) => {}
                None => {
                    placed.add(&a.target, chosen.len());
                    chosen.push((i, a));
                }
            }
        }
        chosen.sort_by_key(|(i, a)| (a.target.level(), *i));
        let has_body_materials =
            part_override(m, configuration).is_none() && m.material.iter().any(|a| a.body.is_some());
        if chosen.is_empty() && !has_body_materials {
            return table;
        }
        let topologies: Vec<_> = self
            .live_bodies()
            .into_iter()
            .filter_map(|(key, id)| self.view_of(id).ok().map(|topology| (key, topology)))
            .collect();
        if has_body_materials {
            for (key, topology) in &topologies {
                let Some(material) = material_in(m, Some(*key), configuration) else { continue };
                let appearance = material.default_appearance.as_ref().and_then(|id| m.snapshots.appearance(id));
                let slot = appearance_slot(
                    &mut table,
                    &mut slots,
                    &appearance.cloned().unwrap_or_else(Appearance::default_part),
                );
                table.bodies.insert(*key, slot);
                table.faces.extend(topology.faces.iter().map(|face| (face.id, slot)));
            }
        }
        let names = self.name_map();
        let views: Vec<View> = topologies.iter().map(|(_, topology)| View::new(topology)).collect();
        for (_, a) in chosen {
            let Some(appearance) = m.snapshots.appearance(&a.appearance) else { continue };
            let faces = match &a.target {
                AppearanceTarget::Part => continue,
                AppearanceTarget::Body { body } => {
                    let Some((_, topology)) = topologies.iter().find(|(key, _)| key == body) else {
                        table.lost.push(LostAppearance {
                            assignment: a.clone(),
                            reason: RepairReason::Missing,
                            message: format!("Body {} is absent from this configuration", body + 1),
                        });
                        continue;
                    };
                    let slot = appearance_slot(&mut table, &mut slots, appearance);
                    table.bodies.insert(*body, slot);
                    table.faces.extend(topology.faces.iter().map(|face| (face.id, slot)));
                    continue;
                }
                AppearanceTarget::Feature { feature } => {
                    if self.feature(*feature).is_none() {
                        table.lost.push(LostAppearance {
                            assignment: a.clone(),
                            reason: RepairReason::Missing,
                            message: format!("{feature} is not in the part any more"),
                        });
                        continue;
                    }
                    views.iter().flat_map(|view| reference::faces_of_feature(*feature, view, &names)).collect()
                }
                AppearanceTarget::Face { face } => {
                    let mut faces = Vec::new();
                    // Of the bodies without it, the one with the most to offer instead says why.
                    let mut failure: Option<(usize, reference::Unresolved)> = None;
                    for view in &views {
                        match reference::resolve_faces(face, view, &names) {
                            Ok(found) => faces.extend(found),
                            Err(error) => {
                                let offers = error.candidates.count(view);
                                if failure.as_ref().is_none_or(|(most, _)| *most < offers) {
                                    failure = Some((offers, error));
                                }
                            }
                        }
                    }
                    if faces.is_empty() {
                        if let Some((_, u)) = failure {
                            let message = if face.label.is_empty() {
                                u.message
                            } else {
                                format!("{}: {}", face.label, u.message)
                            };
                            table.lost.push(LostAppearance { assignment: a.clone(), reason: u.reason, message });
                        }
                        continue;
                    }
                    faces
                }
            };
            let slot = appearance_slot(&mut table, &mut slots, appearance);
            table.faces.extend(faces.into_iter().map(|face| (face, slot)));
        }
        table
    }

    /// The part's mass properties in a configuration, using each live body's density.
    pub fn mass(&self, configuration: Option<&ConfigurationId>) -> Result<Mass, MassError> {
        let bodies = self.live_bodies();
        if bodies.is_empty() {
            return Err(MassError::NoBody);
        }
        let mut masses = Vec::with_capacity(bodies.len());
        for (key, body) in bodies {
            let props = self.kernel.mass_properties(body).map_err(|e| MassError::Kernel(e.to_string()))?;
            let mass = soliddraft_materials::mass::of_body(&props, self.body_material(key, configuration))
                .map_err(MassError::Unknown)?;
            masses.push(mass);
        }
        Ok(soliddraft_materials::mass::combine_in_place(masses))
    }
}
