//! Component patterns: making, editing and deleting them, and following a part's holes,
//! pattern or sketch points.

use std::collections::HashSet;

use glam::{DQuat, DVec3};
use soliddraft_model::repeats::{Move, Repeats};

use super::invalid;
use crate::document::{AssemblyDocument, EditError};
use crate::mates::bodies::Scope;
use crate::path::{ComponentId, OccurrencePath, PatternId};
use crate::placement::Placement;
use crate::schema::{Assembly, PatternRule};

/// A feature of a component's part that a pattern can follow.
#[derive(Clone, Debug, PartialEq)]
pub struct FollowSource {
    /// The feature's id.
    pub feature: u32,
    /// Its name in the part's tree.
    pub name: String,
    /// How many places it has, the one the seed sits at included.
    pub places: u32,
}

fn vector(v: soliddraft_kernel_api::Vec3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

fn placement(by: Move) -> Placement {
    match by {
        Move::Shift(v) => Placement::translation(vector(v)),
        Move::Turn { origin, axis, degrees } => {
            let o = vector(origin);
            let r = DQuat::from_axis_angle(vector(axis).normalize_or_zero(), degrees.to_radians());
            Placement::new(r, o - r * o)
        }
    }
}

/// How each place but `start` lies from it.
fn places(repeats: &Repeats, start: u32) -> Vec<Placement> {
    let at = |i: usize| placement(repeats.places[i].0);
    let back = at(start as usize).inverse();
    (0..repeats.places.len()).filter(|i| *i != start as usize).map(|i| at(i).compose(&back)).collect()
}

/// Forgets what the assembly says about members of pattern `id` that it no longer places.
fn forget_members(truth: &mut Assembly, id: PatternId) {
    let pattern = truth.pattern(id).cloned();
    truth.forget_occurrences(&|p: &OccurrencePath| {
        let Some(step) = p.steps().first() else { return false };
        match step.member {
            Some((member_of, i)) if member_of == id => {
                pattern.as_ref().is_none_or(|p| i >= p.rule.len() || p.skips(i) || !p.seeds.contains(&step.component))
            }
            _ => false,
        }
    });
}

impl AssemblyDocument {
    /// The repeating features of the part root component `component` places.
    fn part_repeats(&mut self, component: ComponentId) -> Result<Vec<Repeats>, EditError> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let path = super::root_path(component);
        let source = scope.part_source(&path).map_err(|e| invalid(e.message))?;
        let source = self.rebased_source(&source, &scope.chain(&path));
        let part = self.proof_part(&source).map_err(|e| invalid(e.message))?;
        let part = part.lock().expect("the part lock");
        Ok(part.repeats())
    }

    /// The holes, patterns and sketches of `component`'s part that a pattern can follow.
    pub fn follow_sources(&mut self, component: ComponentId) -> Result<Vec<FollowSource>, EditError> {
        self.finish_loading();
        Ok(self
            .part_repeats(component)?
            .into_iter()
            .map(|r| FollowSource { feature: r.feature.0, places: r.places.len() as u32, name: r.name })
            .collect())
    }

    /// The rule that follows `feature` (its name) of `component`'s part with `seeds`. The
    /// seed sits at place `start`, or at the place nearest the first seed's middle.
    pub fn follow_rule(
        &mut self,
        component: ComponentId,
        feature: &str,
        seeds: &[ComponentId],
        start: Option<u32>,
    ) -> Result<PatternRule, EditError> {
        self.finish_loading();
        let all = self.part_repeats(component)?;
        let names = || all.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
        let repeats = all.iter().find(|r| r.name == feature).ok_or_else(|| match all.is_empty() {
            true => invalid("that part has no holes, pattern or sketch points to follow"),
            false => invalid(format!("that part has no {feature} to follow; it has {}", names())),
        })?;
        let first = *seeds.first().ok_or_else(|| invalid("pick the component to pattern"))?;
        let start = match start {
            Some(start) if (start as usize) < repeats.places.len() => start,
            Some(start) => return Err(invalid(format!("{feature} has no place {start}"))),
            None => {
                let holder = self.assembly.component(component).ok_or(EditError::NoComponent(component))?.placement;
                let middle = self.component_middle(first)?;
                let seed = self.assembly.component(first).ok_or(EditError::NoComponent(first))?.placement;
                let seen = holder.inverse().apply(seed.apply(middle));
                let normal = repeats.normal.map(vector).unwrap_or(DVec3::ZERO);
                let away = |i: &usize| {
                    let d = seen - vector(repeats.places[*i].1);
                    (d - normal * d.dot(normal)).length()
                };
                (0..repeats.places.len()).min_by(|a, b| away(a).total_cmp(&away(b))).unwrap_or(0) as u32
            }
        };
        Ok(PatternRule::Driven { component, feature: repeats.feature.0, start, places: places(repeats, start) })
    }

    /// Makes pattern `id`, or a new one, repeat `seeds` by `rule` without the `skipped`
    /// members. One undo step.
    pub fn put_pattern(
        &mut self,
        id: Option<PatternId>,
        mut seeds: Vec<ComponentId>,
        rule: PatternRule,
        mut skipped: Vec<u32>,
    ) -> Result<PatternId, EditError> {
        self.finish_loading();
        seeds.sort();
        seeds.dedup();
        if seeds.is_empty() {
            return Err(invalid("pick the components to pattern"));
        }
        if let Some(s) = seeds.iter().find(|s| self.assembly.component(**s).is_none()) {
            return Err(EditError::NoComponent(*s));
        }
        skipped.sort();
        skipped.dedup();
        if let Some(i) = skipped.iter().find(|i| **i == 0 || **i >= rule.len()) {
            return Err(invalid(format!("the pattern has no member {i} to leave out; 0 is the original")));
        }
        let mut truth = self.assembly.clone();
        let (label, id) = match id {
            Some(id) => {
                let pattern = truth.patterns.iter_mut().find(|p| p.id == id);
                let pattern = pattern.ok_or_else(|| invalid(format!("the assembly has no pattern {id}")))?;
                (pattern.seeds, pattern.rule, pattern.skipped) = (seeds, rule, skipped);
                ("Edit pattern", id)
            }
            None => {
                let id = truth.add_pattern(seeds, rule);
                truth.patterns.last_mut().expect("just added").skipped = skipped;
                ("Pattern", id)
            }
        };
        forget_members(&mut truth, id);
        self.accept(label, truth)?;
        Ok(id)
    }

    /// Deletes a pattern and its copies. One undo step.
    pub fn delete_pattern(&mut self, id: PatternId) -> Result<(), EditError> {
        self.finish_loading();
        let mut truth = self.assembly.clone();
        if truth.pattern(id).is_none() {
            return Err(invalid(format!("the assembly has no pattern {id}")));
        }
        truth.patterns.retain(|p| p.id != id);
        forget_members(&mut truth, id);
        self.accept("Delete pattern", truth)
    }

    /// Reads again the places of the patterns that follow a part (of `only` these
    /// components, when given), and shows them. A pattern whose feature is gone keeps its
    /// copies where they were.
    pub(crate) fn follow_patterns(&mut self, only: Option<&HashSet<ComponentId>>, notes: &mut Vec<String>) {
        let driven: Vec<(PatternId, ComponentId, u32, u32)> = self
            .assembly
            .patterns
            .iter()
            .filter_map(|p| match &p.rule {
                PatternRule::Driven { component, feature, start, .. } => Some((p.id, *component, *feature, *start)),
                _ => None,
            })
            .filter(|(_, c, ..)| only.is_none_or(|only| only.contains(c)))
            .collect();
        let mut changed = false;
        for (id, component, feature, start) in driven {
            let all = self.part_repeats(component).unwrap_or_default();
            let Some(repeats) = all.iter().find(|r| r.feature.0 == feature) else {
                notes.push(format!(
                    "Pattern {id} no longer finds the feature it follows; its copies stay where they were"
                ));
                continue;
            };
            let start = if (start as usize) < repeats.places.len() { start } else { 0 };
            let rule = PatternRule::Driven { component, feature, start, places: places(repeats, start) };
            let len = rule.len();
            let Some(pattern) = self.assembly.patterns.iter_mut().find(|p| p.id == id) else { continue };
            if pattern.rule != rule {
                pattern.rule = rule;
                pattern.skipped.retain(|i| *i < len);
                forget_members(&mut self.assembly, id);
                changed = true;
            }
        }
        if changed {
            self.reflatten();
        }
    }
}
