//! Component patterns: making, editing and deleting them, and following a part's holes,
//! pattern or sketch points.

use std::collections::{HashMap, HashSet};

use glam::{DQuat, DVec3};
use soliddraft_document::DocKind;
use soliddraft_model::repeats::{Move, PlaceKey, Repeats};

use super::invalid;
use crate::document::{AssemblyDocument, EditError};
use crate::mates::bodies::Scope;
use crate::path::{ComponentId, OccurrencePath, PatternId};
use crate::placement::Placement;
use crate::schema::{Assembly, DrivenPlace, Pattern, PatternRule};

/// How near two readings of one place are, in millimetres.
const SAME_PLACE: f64 = 1e-6;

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

/// The places of `repeats` under these numbers, one per place; the seed sits at number 0.
fn numbered(repeats: &Repeats, numbers: &[u32]) -> Vec<DrivenPlace> {
    let at = |i: usize| placement(repeats.places[i].by);
    let back = numbers.iter().position(|n| *n == 0).map(|i| at(i).inverse()).unwrap_or_default();
    let mut out: Vec<DrivenPlace> = repeats
        .places
        .iter()
        .zip(numbers)
        .enumerate()
        .map(|(i, (place, &number))| DrivenPlace {
            number,
            by: if number == 0 { Placement::IDENTITY } else { at(i).compose(&back) },
            at: vector(place.at).to_array(),
            order: i as u32,
            key: place.key,
            gone: false,
        })
        .collect();
    out.sort_by_key(|p| p.number);
    out
}

/// A place as the part has it now: which one it is, where, and how many the feature has before it.
#[derive(Clone, Copy)]
struct Read {
    key: Option<PlaceKey>,
    at: DVec3,
    order: u32,
}

impl Read {
    fn again(place: &DrivenPlace) -> Read {
        Read { key: place.key, at: DVec3::from_array(place.at), order: place.order }
    }
}

/// How the places of a feature read again are the ones known.
#[derive(Clone, Copy, PartialEq)]
enum As {
    /// Another part's feature.
    Another,
    /// The same feature of the same part. A hole at the same position is the same hole.
    Same,
    /// The same, with an original that mates hold in its hole. Those follow the hole by its place
    /// in the feature's order, also to where another hole was.
    Held,
}

/// Which of `old` each of `new` is, by its index in `new`. The same feature of the same
/// part knows its places by their keys. Otherwise a place is the one at the same
/// position, or the same copy of a pattern; and as many holes as before, some of them
/// elsewhere, are the same holes moved, in the order the feature has them. The numbers say
/// nothing of that order: the original's hole is number 0 wherever it comes.
fn matched(old: &[DrivenPlace], new: &[Read], known_as: As) -> Vec<Option<usize>> {
    let same = known_as != As::Another;
    let mut found: Vec<Option<usize>> = vec![None; new.len()];
    let mut left: Vec<usize> = (0..old.len()).collect();
    let mut pass = |is: &dyn Fn(&DrivenPlace, &Read) -> bool, left: &mut Vec<usize>| {
        for (n, place) in new.iter().enumerate().filter(|(n, _)| found[*n].is_none()).collect::<Vec<_>>() {
            if let Some(i) = left.iter().position(|o| is(&old[*o], place)) {
                found[n] = Some(left.remove(i));
            }
        }
    };
    // A copy's row and column mean the same in another part; a sketch's ids do not.
    let known = |key: &PlaceKey| same || matches!(key, PlaceKey::Cell(_));
    pass(&|o, now| now.key.as_ref().is_some_and(known) && o.key == now.key, &mut left);
    // Copies of a feature with no holes have no positions of their own.
    let cell = |key: &Option<PlaceKey>| matches!(key, Some(PlaceKey::Cell(_)));
    let by_position = old.iter().all(|o| o.key.is_none()) && new.iter().all(|now| now.key.is_none());
    if !(known_as == As::Held && by_position && old.len() == new.len()) {
        let here = |o: &DrivenPlace, now: &Read| DVec3::from_array(o.at).distance(now.at) <= SAME_PLACE;
        pass(&|o, now| !cell(&o.key) && !cell(&now.key) && here(o, now), &mut left);
    }
    let mut moved: Vec<usize> = (0..new.len()).filter(|n| found[*n].is_none()).collect();
    if same && by_position && moved.len() == left.len() {
        moved.sort_by_key(|n| new[*n].order);
        left.sort_by_key(|o| old[*o].order);
        for (n, o) in moved.into_iter().zip(left) {
            found[n] = Some(o);
        }
    }
    found
}

/// The number each of `new` has among the places a pattern knows. Those the part has now
/// are matched first, then those it did not have; the others take numbers after all.
fn numbers_for(old: &[DrivenPlace], new: &[Read], known_as: As) -> Vec<u32> {
    let (gone, present): (Vec<DrivenPlace>, Vec<DrivenPlace>) = old.iter().cloned().partition(|p| p.gone);
    let mut found: Vec<Option<u32>> =
        matched(&present, new, known_as).into_iter().map(|o| Some(present[o?].number)).collect();
    let unknown: Vec<usize> = (0..new.len()).filter(|n| found[*n].is_none()).collect();
    let rest: Vec<Read> = unknown.iter().map(|n| new[*n]).collect();
    for (n, o) in unknown.into_iter().zip(matched(&gone, &rest, known_as)) {
        found[n] = o.map(|o| gone[o].number);
    }
    let mut next = old.iter().map(|p| p.number).max().unwrap_or(0);
    found
        .into_iter()
        .map(|number| {
            number.unwrap_or_else(|| {
                next += 1;
                next
            })
        })
        .collect()
}

/// Keeps in `places`, as gone, those of `old` that have no number among them.
fn keep_gone(places: &mut Vec<DrivenPlace>, old: &[DrivenPlace]) {
    let gone = old.iter().filter(|o| places.iter().all(|p| p.number != o.number));
    let gone: Vec<DrivenPlace> = gone.map(|o| DrivenPlace { gone: true, ..o.clone() }).collect();
    places.extend(gone);
    places.sort_by_key(|p| p.number);
}

/// `rule`, keeping the places `was` knows and it does not have when both follow the same
/// feature: the pattern made again knows them under numbers after its own, and `skipped`
/// leaves out those that were left out.
fn keeping_places(was: &Pattern, mut rule: PatternRule, skipped: &mut Vec<u32>) -> PatternRule {
    if let (
        PatternRule::Driven { component: c, document: d, feature: f, places: old, .. },
        PatternRule::Driven { component, document, feature, places, .. },
    ) = (&was.rule, &mut rule)
        && (c, d, f) == (component, document, feature)
    {
        let new: Vec<Read> = places.iter().map(Read::again).collect();
        let found = matched(old, &new, As::Same);
        let mut next = places.iter().map(|p| p.number).max().unwrap_or(0);
        for (_, place) in old.iter().enumerate().filter(|(i, _)| !found.contains(&Some(*i))) {
            next += 1;
            if was.skips(place.number) && !skipped.contains(&next) {
                skipped.push(next);
            }
            places.push(DrivenPlace { number: next, gone: true, ..place.clone() });
        }
        skipped.sort();
    }
    rule
}

/// The number each place of `from` has in `to`, two rules that follow a part.
pub(crate) fn same_places(from: &PatternRule, to: &PatternRule) -> HashMap<u32, u32> {
    let (
        PatternRule::Driven { component: c, document: d, feature: f, places: old, .. },
        PatternRule::Driven { component, document, feature, places: new, .. },
    ) = (from, to)
    else {
        return HashMap::new();
    };
    if (c, d, f) != (component, document, feature) {
        return HashMap::new();
    }
    let now: Vec<Read> = new.iter().map(Read::again).collect();
    let found = matched(old, &now, As::Same);
    found.into_iter().zip(new).filter_map(|(o, p)| Some((old[o?].number, p.number))).collect()
}

/// Forgets what the assembly says about members of pattern `id` that it no longer knows:
/// an edit of the pattern left them out or does not make them.
fn forget_members(truth: &mut Assembly, id: PatternId) {
    let pattern = truth.pattern(id).cloned();
    truth.forget_occurrences(&|p: &OccurrencePath| {
        let Some(step) = p.steps().first() else { return false };
        match step.member {
            Some((member_of, i)) if member_of == id => {
                pattern.as_ref().is_none_or(|p| !p.knows(i) || !p.seeds.contains(&step.component))
            }
            _ => false,
        }
    });
}

impl AssemblyDocument {
    /// The features with places of the part root component `component` places, those down to
    /// one place too.
    fn part_repeats(&mut self, component: ComponentId) -> Result<Vec<Repeats>, EditError> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let path = super::root_path(component);
        let source = scope.part_file(&path).map_err(|e| invalid(e.message))?;
        let source = self.rebased_source(&source, &scope.chain(&path));
        let part = self.proof_part(&source).map_err(|e| invalid(e.message))?;
        let part = part.lock().expect("the part lock");
        Ok(part.placed_features())
    }

    /// The holes, patterns and sketches of `component`'s part that a pattern can follow.
    pub fn follow_sources(&mut self, component: ComponentId) -> Result<Vec<FollowSource>, EditError> {
        self.finish_loading();
        Ok(self
            .part_repeats(component)?
            .into_iter()
            .filter(|r| r.places.len() > 1)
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
        let document = self.placed_document(component)?.id.ok_or_else(|| invalid("that part has no document id"))?;
        let all = self.part_repeats(component)?;
        let all: Vec<Repeats> = all.into_iter().filter(|r| r.places.len() > 1).collect();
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
                    let d = seen - vector(repeats.places[*i].at);
                    (d - normal * d.dot(normal)).length()
                };
                (0..repeats.places.len()).min_by(|a, b| away(a).total_cmp(&away(b))).unwrap_or(0) as u32
            }
        };
        let mut next = 0;
        let numbers: Vec<u32> = (0..repeats.places.len() as u32)
            .map(|i| match i == start {
                true => 0,
                false => {
                    next += 1;
                    next
                }
            })
            .collect();
        Ok(PatternRule::Driven {
            component,
            document,
            feature: repeats.feature.0,
            name: repeats.name.clone(),
            places: numbered(repeats, &numbers),
        })
    }

    /// Makes pattern `id`, or a new one, repeat `seeds` by `rule` without the `skipped`
    /// members, numbered as `rule` numbers them. What the assembly says about the other
    /// members of a changed pattern stays with their places. One undo step.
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
        if let Some(i) = skipped.iter().find(|i| **i == 0 || !rule.has(**i)) {
            return Err(invalid(format!("the pattern has no member {i} to leave out; 0 is the original")));
        }
        let mut truth = self.assembly.clone();
        let (label, id) = match id {
            Some(id) => {
                let missing = || invalid(format!("the assembly has no pattern {id}"));
                let was = truth.pattern(id).ok_or_else(missing)?.clone();
                let (mut rule, mut skipped) = (rule, skipped);
                if was.rule != rule {
                    rule = keeping_places(&was, rule, &mut skipped);
                    truth.renumber_members(id, &*was.rule.renumbering(&rule));
                    // What other configurations placed is read again when they are shown.
                    for state in truth.configurations.iter_mut().filter_map(|c| c.state.as_mut()) {
                        state.patterns.retain(|p| p.id != id);
                    }
                }
                let pattern = truth.patterns.iter_mut().find(|p| p.id == id).ok_or_else(missing)?;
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
    /// components, when given), and shows them. A place keeps its number, and one the part
    /// does not have now is kept as gone, with what the assembly says about its member.
    /// A pattern whose feature is gone, or whose original's place is, keeps its copies where
    /// they were and is named in `notes`. True when a pattern changed.
    pub(crate) fn follow_patterns(&mut self, only: Option<&HashSet<ComponentId>>, notes: &mut Vec<String>) -> bool {
        let followed = |rule: &PatternRule| rule.follows().is_some_and(|c| only.is_none_or(|only| only.contains(&c)));
        let mated: HashSet<ComponentId> = self.assembly.known_mates().flat_map(|m| m.components()).collect();
        let held = |p: &Pattern| p.seeds.first().is_some_and(|seed| mated.contains(seed));
        let patterns = self.assembly.patterns.iter().filter(|p| followed(&p.rule));
        let driven: Vec<(PatternId, PatternRule, bool)> = patterns.map(|p| (p.id, p.rule.clone(), held(p))).collect();
        let mut changed = false;
        for (id, was, held) in driven {
            let PatternRule::Driven { component, document, feature, name, places: old } = &was else { continue };
            let Ok(placed) = self.placed_document(*component) else { continue };
            let (Some(now), kind) = (placed.id, placed.kind) else { continue };
            let same = now == *document;
            let all = match self.part_repeats(*component) {
                Ok(all) => all,
                // A part that cannot be read says nothing about the places it has.
                Err(_) if kind == DocKind::Part => {
                    notes.push(format!(
                        "The part pattern {id} follows cannot be read, so its copies stay where they were"
                    ));
                    continue;
                }
                Err(_) => Vec::new(),
            };
            // Another part's feature of the same number is another feature.
            let found = all.iter().find(|r| if same { r.feature.0 == *feature } else { r.name == *name });
            let Some(repeats) = found else {
                notes.push(format!(
                    "Pattern {id} no longer finds {name}, which it follows; its copies stay where they were"
                ));
                continue;
            };
            let read = |(i, p): (usize, &soliddraft_model::repeats::Place)| Read {
                key: p.key,
                at: vector(p.at),
                order: i as u32,
            };
            let new: Vec<Read> = repeats.places.iter().enumerate().map(read).collect();
            let known_as = match (same, held) {
                (false, _) => As::Another,
                (true, false) => As::Same,
                (true, true) => As::Held,
            };
            let numbers = numbers_for(old, &new, known_as);
            if !numbers.contains(&0) {
                notes.push(format!(
                    "{name} no longer has the place the original of pattern {id} sits at; its copies stay where they were"
                ));
                continue;
            }
            let mut places = numbered(repeats, &numbers);
            keep_gone(&mut places, old);
            let rule = PatternRule::Driven {
                component: *component,
                document: now,
                feature: repeats.feature.0,
                name: repeats.name.clone(),
                places,
            };
            let Some(pattern) = self.assembly.patterns.iter_mut().find(|p| p.id == id) else { continue };
            if pattern.rule != rule {
                let lost = |i: &&u32| !pattern.rule.gone(**i) && rule.gone(**i);
                let lost = pattern.skipped.iter().filter(lost).count();
                if lost > 0 {
                    let places = if lost == 1 { "a place" } else { "places" };
                    notes.push(format!("{name} no longer has {places} pattern {id} left out"));
                }
                pattern.rule = rule;
                changed = true;
            }
        }
        if changed {
            self.reflatten();
        }
        changed
    }
}
