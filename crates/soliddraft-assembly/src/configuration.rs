//! Configurations and exploded views of an assembly.
//!
//! A **configuration** is a named state of the assembly: which components are hidden or
//! suppressed, where each sits, which configuration of its part or sub-assembly each shows,
//! the overrides below them, its mates' distances and angles, the values that drive them
//! and its exploded view. The truth always holds the active configuration's state, so
//! everything that reads the truth (loading, mates, interference, saving) sees the active
//! one and needs to know nothing else. Every other configuration keeps its own state in
//! its row ([`Configuration::state`]). Activating one swaps the two: the truth's state goes
//! into the row that was active, and the chosen row's state into the truth.
//!
//! A component inserted while one configuration is active is absent from the other rows'
//! states, so it keeps whatever state it has when one of them is activated. Values a
//! configuration does not know keep theirs the same way. Deleting a component takes it out
//! of every configuration.
//!
//! An **exploded view** is a list of steps, each moving some occurrences along a direction
//! by a distance, applied in order. It is for display: exploding the assembly moves what
//! the viewport, picking and drawings show and never changes a placement. The steps belong
//! to the configuration, so each configuration has its own.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::{Deref, DerefMut};

use glam::DVec3;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use soliddraft_document::ConfigurationId;
use soliddraft_model::ValueTable;

use crate::mates::{MateEntry, MateId, MateValue};
use crate::path::{ComponentId, OccurrencePath, PatternId, SourceId};
use crate::placement::Placement;
use crate::schema::{Assembly, DrivenPlace, Invalid, Override, Pattern, PatternRule, Source};

/// The most root components an assembly with configurations may have: each configuration
/// keeps every component's state.
pub const MAX_CONFIGURED_COMPONENTS: usize = 1024;

/// The most configurations one assembly may have.
pub const MAX_CONFIGURATIONS: usize = 64;

/// The name the first configuration gets: the state the assembly had before it had any.
pub const DEFAULT_NAME: &str = "Default";

/// One named configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    /// Stable id, from the assembly's counter of configured ids.
    pub id: u32,
    /// The name; unique within the assembly.
    pub name: String,
    /// The configuration's state while another is active. The active configuration has
    /// none: its state is the truth itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Box<ConfigState>>,
}

impl Configuration {
    /// True for the active configuration.
    pub fn is_active(&self) -> bool {
        self.state.is_none()
    }
}

/// An assembly's configurations, as its file lists them. Before configurations were
/// defined the list was reserved and kept as read, so a file may hold rows this version
/// cannot read. Then every row is kept as read, in order, and the assembly has no
/// configurations of its own to show or change: adding one is refused, so a save writes
/// the rows back as they came.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Configurations {
    rows: Vec<Configuration>,
    reserved: Vec<Value>,
}

impl Configurations {
    /// The rows written by another version, kept as read; empty when every row is this
    /// version's.
    pub fn reserved(&self) -> &[Value] {
        &self.reserved
    }

    /// True when the file lists no configuration rows of either kind.
    pub fn is_unused(&self) -> bool {
        self.rows.is_empty() && self.reserved.is_empty()
    }
}

impl Deref for Configurations {
    type Target = Vec<Configuration>;

    fn deref(&self) -> &Vec<Configuration> {
        &self.rows
    }
}

impl DerefMut for Configurations {
    fn deref_mut(&mut self) -> &mut Vec<Configuration> {
        &mut self.rows
    }
}

impl<'a> IntoIterator for &'a Configurations {
    type Item = &'a Configuration;
    type IntoIter = std::slice::Iter<'a, Configuration>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter()
    }
}

impl<'a> IntoIterator for &'a mut Configurations {
    type Item = &'a mut Configuration;
    type IntoIter = std::slice::IterMut<'a, Configuration>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter_mut()
    }
}

impl Serialize for Configurations {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.reserved.is_empty() { self.rows.serialize(serializer) } else { self.reserved.serialize(serializer) }
    }
}

impl<'de> Deserialize<'de> for Configurations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let read = Vec::<Value>::deserialize(deserializer)?;
        let rows: Result<Vec<Configuration>, _> = read.iter().cloned().map(serde_json::from_value).collect();
        Ok(match rows {
            Ok(rows) => Configurations { rows, reserved: Vec::new() },
            Err(_) => Configurations { rows: Vec::new(), reserved: read },
        })
    }
}

/// What a configuration holds of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigState {
    /// Every root component's placement and flags, by id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentState>,
    /// The overrides below the root's components.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
    /// The values; a value is matched by id.
    #[serde(default, skip_serializing_if = "ValueTable::is_empty")]
    pub values: ValueTable,
    /// The exploded view's steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explode: Vec<ExplodeStep>,
    /// The distances and angles of the root's mates, by mate id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mates: Vec<MateState>,
    /// The places of the patterns that follow a part, which depend on the configuration
    /// that part is shown in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<PatternState>,
    /// The mates waiting to be fixed; absent in a file of a version that did not keep
    /// them, which leaves them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_mates: Option<Vec<MateId>>,
}

/// What a pattern that follows a part places in a configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatternState {
    /// The pattern.
    pub id: PatternId,
    /// Its places.
    pub places: Vec<DrivenPlace>,
    /// The members left out, those only this configuration places among them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<u32>,
}

/// A mate's distance, limits or angle in a configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MateState {
    /// The mate.
    pub id: MateId,
    /// What it is set to.
    pub value: MateValue,
}

/// The configuration of its part or sub-assembly a component shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shows {
    /// The source that placed it so, taken again so that switching back gives the same
    /// assembly.
    pub source: SourceId,
    /// The configuration; absent for the one the file was saved in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<ConfigurationId>,
}

/// A root component's state in a configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentState {
    /// The component.
    pub id: ComponentId,
    /// Its placement.
    #[serde(default, skip_serializing_if = "Placement::is_identity")]
    pub placement: Placement,
    /// Hidden in this configuration.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Suppressed in this configuration.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suppressed: bool,
    /// What it shows; absent in a file of a version that did not keep it, which leaves
    /// what the component shows as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shows: Option<Shows>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One step of an exploded view: every occurrence in `occurrences`, with everything under
/// it, moves `distance` millimetres along `direction`, in the root's frame, after the
/// steps before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplodeStep {
    /// Stable id, from the assembly's counter of configured ids.
    pub id: u32,
    /// What moves.
    pub occurrences: Vec<OccurrencePath>,
    /// Which way, in the root's frame; need not be a unit vector.
    pub direction: [f64; 3],
    /// How far, in millimetres.
    pub distance: f64,
}

impl ExplodeStep {
    /// The translation the step applies.
    pub fn offset(&self) -> DVec3 {
        DVec3::from_array(self.direction).normalize_or_zero() * self.distance
    }

    fn check(&self, assembly: &Assembly, state: Option<&ConfigState>) -> Result<(), String> {
        let d = DVec3::from_array(self.direction);
        if !d.is_finite() || d.length() < 1e-12 {
            return Err(format!("explode step {} needs a direction", self.id));
        }
        if !self.distance.is_finite() || self.distance.abs() > 1e7 {
            return Err(format!("explode step {} needs a finite distance", self.id));
        }
        if self.occurrences.is_empty() {
            return Err(format!("explode step {} moves nothing", self.id));
        }
        for p in &self.occurrences {
            if !names_occurrence_in(assembly, state, p) {
                return Err(format!("explode step {} moves {p}, which is not in the assembly", self.id));
            }
        }
        Ok(())
    }
}

/// True when the first step of `path` names a component or a pattern member of
/// `assembly`. Deeper steps are checked when the structure is read.
pub(crate) fn names_occurrence(assembly: &Assembly, path: &OccurrencePath) -> bool {
    names_occurrence_in(assembly, None, path)
}

/// [`names_occurrence`] as the configuration holding `state` places its patterns' members;
/// `None` for the truth itself.
fn names_occurrence_in(assembly: &Assembly, state: Option<&ConfigState>, path: &OccurrencePath) -> bool {
    let Some(first) = path.steps().first() else { return false };
    if assembly.component(first.component).is_none() {
        return false;
    }
    match first.member {
        None => true,
        Some((pid, index)) => assembly.pattern(pid).is_some_and(|p| {
            let p = state.map_or(Cow::Borrowed(p), |s| Cow::Owned(s.pattern(p)));
            p.seeds.contains(&first.component) && p.places(index)
        }),
    }
}

/// The truth of `assembly` as its configuration `id` (the configuration's number, as a
/// placement above names it) shows it: the truth itself for the active one, else with
/// that configuration's state put in. Refuses a configuration the assembly does not have.
pub(crate) fn configured_truth(assembly: &Assembly, id: &ConfigurationId) -> Result<Assembly, String> {
    let wanted = id.0.parse::<u32>().ok();
    let found = assembly
        .configurations
        .iter()
        .find(|c| Some(c.id) == wanted)
        .ok_or_else(|| format!("{} has no configuration {}", assembly.name, id.0))?;
    let mut out = assembly.clone();
    if let Some(state) = &found.state {
        state.apply(&mut out).map_err(|e| e.0)?;
    }
    Ok(out)
}

impl ConfigState {
    /// The state the truth holds now.
    pub fn capture(assembly: &Assembly) -> ConfigState {
        ConfigState {
            components: assembly
                .components
                .iter()
                .map(|c| ComponentState {
                    id: c.id,
                    placement: c.placement,
                    hidden: c.hidden,
                    suppressed: c.suppressed,
                    shows: assembly
                        .source(c.source)
                        .map(|s| Shows { source: s.id, configuration: s.document.configuration.clone() }),
                })
                .collect(),
            overrides: assembly.overrides.clone(),
            values: assembly.values.clone(),
            explode: assembly.explode.clone(),
            mates: assembly.known_mates().filter_map(|m| Some(MateState { id: m.id(), value: m.value()? })).collect(),
            patterns: assembly
                .patterns
                .iter()
                .filter_map(|p| match &p.rule {
                    PatternRule::Driven { places, .. } => {
                        Some(PatternState { id: p.id, places: places.clone(), skipped: p.skipped.clone() })
                    }
                    _ => None,
                })
                .collect(),
            unresolved_mates: Some(assembly.unresolved_mates.clone()),
        }
    }

    /// `pattern` as this configuration has it. A member both place is left out as the
    /// pattern says now; one only this configuration places, as it was left.
    pub(crate) fn pattern(&self, pattern: &Pattern) -> Pattern {
        let mut out = pattern.clone();
        if let Some(kept) = self.patterns.iter().find(|k| k.id == pattern.id)
            && let PatternRule::Driven { places, .. } = &mut out.rule
        {
            places.clone_from(&kept.places);
            let here = |i: &u32| kept.places.iter().any(|p| p.number == *i);
            out.skipped.retain(here);
            out.skipped.extend(kept.skipped.iter().copied().filter(|i| here(i) && !pattern.rule.has(*i)));
            out.skipped.sort();
        }
        out
    }

    /// Puts this state into the truth. Components and mates it does not know keep theirs;
    /// values are matched by id, keep reading the ids they read when saved, and are checked
    /// together; others keep theirs; overrides and explode steps that name an occurrence
    /// the assembly no longer has are dropped.
    fn apply(&self, assembly: &mut Assembly) -> Result<(), Invalid> {
        for s in &self.components {
            let Some(c) = assembly.component_mut(s.id) else { continue };
            c.placement = s.placement;
            c.hidden = s.hidden;
            c.suppressed = s.suppressed;
            if let Some(shows) = &s.shows {
                assembly.show(s.id, shows);
            }
        }
        assembly.prune_sources();
        for i in 0..assembly.patterns.len() {
            assembly.patterns[i] = self.pattern(&assembly.patterns[i]);
        }
        if let Some(unresolved) = &self.unresolved_mates {
            let known: HashSet<MateId> = assembly.known_mates().map(|m| m.id()).collect();
            assembly.unresolved_mates = unresolved.iter().copied().filter(|m| known.contains(m)).collect();
        }
        let overrides: Vec<Override> =
            self.overrides.iter().filter(|o| names_occurrence(assembly, &o.path)).cloned().collect();
        assembly.overrides = overrides;
        assembly.values = assembly.values.restored(&self.values).map_err(|e| Invalid(format!("values: {e}")))?;
        for s in &self.mates {
            let found = assembly.mates.iter_mut().find_map(|m| match m {
                MateEntry::Known(m) if m.id() == s.id => Some(m),
                _ => None,
            });
            if let Some(mate) = found {
                let mut value = s.value.clone();
                for expression in value.expressions_mut() {
                    *expression = assembly
                        .values
                        .reworded(&self.values, expression)
                        .map_err(|e| Invalid(format!("mates: {e}")))?;
                }
                mate.set_value(&value);
            }
        }
        let explode: Vec<ExplodeStep> = self
            .explode
            .iter()
            .filter_map(|s| {
                let occurrences: Vec<OccurrencePath> =
                    s.occurrences.iter().filter(|p| names_occurrence(assembly, p)).cloned().collect();
                (!occurrences.is_empty()).then(|| ExplodeStep { occurrences, ..s.clone() })
            })
            .collect();
        assembly.explode = explode;
        Ok(())
    }

    /// Forgets the components in `gone`, and the overrides and explode steps under them.
    pub(crate) fn forget(&mut self, gone: &HashSet<ComponentId>) {
        self.components.retain(|c| !gone.contains(&c.id));
        self.forget_occurrences(&|p| p.steps().first().is_some_and(|s| gone.contains(&s.component)));
    }

    /// Forgets the overrides and explode steps of every occurrence `gone` names.
    pub(crate) fn forget_occurrences(&mut self, gone: &dyn Fn(&OccurrencePath) -> bool) {
        self.overrides.retain(|o| !gone(&o.path));
        for s in &mut self.explode {
            s.occurrences.retain(|p| !gone(p));
        }
        self.explode.retain(|s| !s.occurrences.is_empty());
    }
}

impl Assembly {
    /// Places component `id`'s file in the configuration `shows` names.
    pub(crate) fn show(&mut self, id: ComponentId, shows: &Shows) {
        let Some(mut document) = self.component(id).and_then(|c| self.source(c.source)).map(|s| s.document.clone())
        else {
            return;
        };
        if document.configuration == shows.configuration {
            return;
        }
        document.configuration = shows.configuration.clone();
        let same = |s: &&Source| s.document.id == document.id && s.document.configuration == document.configuration;
        let source = match self.sources.iter().find(same) {
            Some(s) => s.id,
            None => {
                let free = shows.source.0 < self.next_id && self.source(shows.source).is_none();
                let source = if free { shows.source } else { SourceId(self.take_id()) };
                self.sources.push(Source { id: source, document });
                self.sources.sort_by_key(|s| s.id);
                source
            }
        };
        if let Some(c) = self.component_mut(id) {
            c.source = source;
        }
    }

    /// Drops the sources no component places.
    pub(crate) fn prune_sources(&mut self) {
        let placed: HashSet<SourceId> = self.components.iter().map(|c| c.source).collect();
        self.sources.retain(|s| placed.contains(&s.id));
    }

    /// The active configuration, when the assembly has configurations.
    pub fn active_configuration(&self) -> Option<&Configuration> {
        self.configurations.iter().find(|c| c.is_active())
    }

    /// The configuration called `name`.
    pub fn configuration_named(&self, name: &str) -> Option<&Configuration> {
        self.configurations.iter().find(|c| c.name == name)
    }

    /// Adds an inactive configuration called `name` holding the state the truth holds now,
    /// and returns its id. The first one added also adds [`DEFAULT_NAME`], active, for the
    /// state the assembly had before.
    pub fn add_configuration(&mut self, name: &str) -> Result<u32, Invalid> {
        if !self.configurations.reserved().is_empty() {
            return Err(Invalid(
                "the file holds configurations written by another version of SolidDraft; they are kept as saved, \
                 and none can be added beside them"
                    .into(),
            ));
        }
        let name = name.trim();
        check_name(self, name, None)?;
        if self.components.len() > MAX_CONFIGURED_COMPONENTS {
            return Err(Invalid(format!(
                "an assembly with more than {MAX_CONFIGURED_COMPONENTS} components cannot have configurations"
            )));
        }
        if self.configurations.len() >= MAX_CONFIGURATIONS {
            return Err(Invalid(format!("an assembly may have at most {MAX_CONFIGURATIONS} configurations")));
        }
        if self.configurations.is_empty() {
            if name == DEFAULT_NAME {
                return Err(Invalid(format!("{DEFAULT_NAME} is the configuration the assembly has now")));
            }
            let id = self.take_configured_id();
            self.configurations.push(Configuration { id, name: DEFAULT_NAME.into(), state: None });
        }
        let id = self.take_configured_id();
        let state = Some(Box::new(ConfigState::capture(self)));
        self.configurations.push(Configuration { id, name: name.into(), state });
        Ok(id)
    }

    /// Makes the configuration `id` the active one: the truth's state goes into the row
    /// that was active and the chosen row's state into the truth.
    pub fn activate_configuration(&mut self, id: u32) -> Result<(), Invalid> {
        let Some(target) = self.configurations.iter().position(|c| c.id == id) else {
            return Err(Invalid(format!("there is no configuration {id}")));
        };
        if self.configurations[target].is_active() {
            return Ok(());
        }
        let Some(active) = self.configurations.iter().position(Configuration::is_active) else {
            return Err(Invalid("no configuration is active".into()));
        };
        let mut next = self.clone();
        let state = next.configurations[target].state.take().expect("an inactive row has a state");
        next.configurations[active].state = Some(Box::new(ConfigState::capture(self)));
        state.apply(&mut next)?;
        next.normalize();
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Renames configuration `id`.
    pub fn rename_configuration(&mut self, id: u32, name: &str) -> Result<(), Invalid> {
        let name = name.trim();
        check_name(self, name, Some(id))?;
        let row = self
            .configurations
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| Invalid(format!("there is no configuration {id}")))?;
        row.name = name.into();
        Ok(())
    }

    /// Deletes an inactive configuration. When only the active one is left, the assembly
    /// goes back to having none.
    pub fn delete_configuration(&mut self, id: u32) -> Result<(), Invalid> {
        let Some(row) = self.configurations.iter().find(|c| c.id == id) else {
            return Err(Invalid(format!("there is no configuration {id}")));
        };
        if row.is_active() {
            return Err(Invalid(format!("{} is active; activate another configuration first", row.name)));
        }
        self.configurations.retain(|c| c.id != id);
        if self.configurations.len() == 1 {
            self.configurations.clear();
        }
        Ok(())
    }

    /// Forgets the components in `gone` in every configuration and in the exploded view.
    pub(crate) fn forget_configured(&mut self, gone: &HashSet<ComponentId>) {
        for c in &mut self.configurations {
            if let Some(s) = &mut c.state {
                s.forget(gone);
            }
        }
        let mut now = ConfigState { explode: std::mem::take(&mut self.explode), ..Default::default() };
        now.forget(gone);
        self.explode = now.explode;
    }

    /// Gives the members of pattern `id` the numbers `number` says, in everything the
    /// assembly says about them, and forgets what it says about those `number` has none for.
    pub(crate) fn renumber_members(&mut self, id: PatternId, number: &dyn Fn(u32) -> Option<u32>) {
        let member = |p: &OccurrencePath| {
            let (of, index) = p.steps().first()?.member?;
            (of == id).then_some(index)
        };
        self.forget_occurrences(&|p| member(p).is_some_and(|i| number(i).is_none()));
        let renumber = |p: &mut OccurrencePath| {
            if let Some(new) = member(p).and_then(number)
                && let Some(first) = p.0.first_mut()
            {
                first.member = Some((id, new));
            }
        };
        for state in self.configurations.iter_mut().filter_map(|c| c.state.as_mut()) {
            state.overrides.iter_mut().for_each(|o| renumber(&mut o.path));
            state.explode.iter_mut().flat_map(|s| &mut s.occurrences).for_each(renumber);
        }
        self.overrides.iter_mut().for_each(|o| renumber(&mut o.path));
        self.explode.iter_mut().flat_map(|s| &mut s.occurrences).for_each(renumber);
        self.appearances.iter_mut().for_each(|c| renumber(&mut c.path));
        for view in self.viewport_states.views_mut() {
            view.hidden.retain(|(p, _)| member(p).is_none_or(|i| number(i).is_some()));
            view.appearances.retain(|(p, _)| member(p).is_none_or(|i| number(i).is_some()));
            view.hidden.iter_mut().for_each(|(p, _)| renumber(p));
            view.appearances.iter_mut().for_each(|(p, _)| renumber(p));
        }
        self.normalize();
    }

    /// Forgets everything the assembly says about the occurrences `gone` names: overrides,
    /// colours, display states, exploded steps and what other configurations hold.
    pub(crate) fn forget_occurrences(&mut self, gone: &dyn Fn(&OccurrencePath) -> bool) {
        self.forget_where(&|_, p| gone(p));
    }

    /// [`Assembly::forget_occurrences`] where each configuration has its own occurrences:
    /// `gone` is asked with the state of an inactive one, or `None` for the truth. What a
    /// configuration says goes by its own answer; a colour, which all of them share, goes
    /// only when every one of them says so.
    pub(crate) fn forget_where(&mut self, gone: &dyn Fn(Option<&ConfigState>, &OccurrencePath) -> bool) {
        let states = &self.configurations;
        self.appearances.retain(|c| {
            !(gone(None, &c.path) && states.iter().filter_map(|c| c.state.as_deref()).all(|s| gone(Some(s), &c.path)))
        });
        for c in &mut self.configurations {
            if let Some(s) = &mut c.state {
                let held = s.clone();
                s.forget_occurrences(&|p| gone(Some(&held), p));
            }
        }
        let mut now = ConfigState {
            overrides: std::mem::take(&mut self.overrides),
            explode: std::mem::take(&mut self.explode),
            ..Default::default()
        };
        now.forget_occurrences(&|p| gone(None, p));
        (self.overrides, self.explode) = (now.overrides, now.explode);
        let used: Vec<_> = self.appearances.iter().map(|c| c.appearance.clone()).collect();
        self.snapshots.retain_used(std::iter::empty(), used.iter());
    }

    /// Checks the configurations and the exploded view.
    pub(crate) fn validate_configurations(&self) -> Result<(), Invalid> {
        let bad = |m: String| Err(Invalid(m));
        let mut names = HashSet::new();
        for c in &self.configurations {
            if c.name.trim().is_empty() || c.name.trim() != c.name || !names.insert(c.name.as_str()) {
                return bad(format!("configuration {} needs a name of its own", c.id));
            }
            if let Some(s) = &c.state {
                if !s.components.is_sorted_by(|a, b| a.id < b.id) {
                    return bad(format!("configuration {} lists its components out of order", c.name));
                }
                if let Some(x) = s.components.iter().find(|x| self.component(x.id).is_none()) {
                    return bad(format!("configuration {} holds component {}, which does not exist", c.name, x.id));
                }
                if !s.overrides.is_sorted_by(|a, b| a.path < b.path) {
                    return bad(format!("configuration {} lists its overrides out of order", c.name));
                }
                if let Some(o) = s.overrides.iter().find(|o| !names_occurrence_in(self, Some(s), &o.path)) {
                    return bad(format!("configuration {} overrides {}, which is not in the assembly", c.name, o.path));
                }
                let mut steps = HashSet::new();
                for step in &s.explode {
                    step.check(self, Some(s)).map_err(|m| Invalid(format!("configuration {}: {m}", c.name)))?;
                    if !steps.insert(step.id) || step.id >= self.next_configured_id {
                        return bad(format!(
                            "configuration {} has explode step id {} twice or too high",
                            c.name, step.id
                        ));
                    }
                }
            }
        }
        // Configurations and the active exploded view take ids from their own counter.
        let mut ids = HashSet::new();
        for id in self.configured_ids() {
            if !ids.insert(id) {
                return bad(format!("configured id {id} is used twice"));
            }
            if id >= self.next_configured_id {
                return bad(format!("configured id {id} is not below next_configured_id {}", self.next_configured_id));
            }
        }
        let active = self.configurations.iter().filter(|c| c.is_active()).count();
        if !self.configurations.is_empty() && active != 1 {
            return bad(format!("{active} configurations are active; exactly one must be"));
        }
        if self.configurations.len() == 1 {
            return bad("an assembly with configurations has at least two".into());
        }
        for step in &self.explode {
            step.check(self, None).map_err(Invalid)?;
        }
        Ok(())
    }

    /// The ids the configurations and the active exploded view use. A configuration made
    /// from another starts with copies of its explode steps, so a step's id names it within
    /// its configuration; [`Assembly::validate_configurations`] checks those apart.
    pub(crate) fn configured_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.configurations.iter().map(|c| c.id).collect();
        ids.extend(self.explode.iter().map(|s| s.id));
        ids
    }

    /// Puts the configurations' lists in canonical order.
    pub(crate) fn normalize_configurations(&mut self) {
        for c in &mut self.configurations {
            if let Some(s) = &mut c.state {
                s.components.sort_by_key(|x| x.id);
                s.overrides.sort_by(|a, b| a.path.cmp(&b.path));
            }
        }
    }
}

fn check_name(assembly: &Assembly, name: &str, except: Option<u32>) -> Result<(), Invalid> {
    if name.is_empty() || name.chars().count() > 64 {
        return Err(Invalid("a configuration needs a name of 1 to 64 characters".into()));
    }
    if assembly.configurations.iter().any(|c| c.name == name && Some(c.id) != except) {
        return Err(Invalid(format!("there is already a configuration called {name}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_document::{ContentHash, DocKind, DocRef, DocumentId};

    fn sample() -> Assembly {
        let mut a = Assembly::new("Frame");
        let r = DocRef::new(DocumentId::new(), DocKind::Part, "bolt.dwprt", ContentHash::of_bytes(b"bolt"));
        let s = a.add_source(r);
        a.add_component(s, Placement::translation(DVec3::new(10.0, 0.0, 0.0)));
        a.add_component(s, Placement::translation(DVec3::new(0.0, 20.0, 0.0)));
        a
    }

    #[test]
    fn a_configuration_keeps_its_own_suppression_placements_and_values() {
        let mut a = sample();
        a.values.set("gap", "5 mm", || 90).unwrap();
        a.next_id = 91;
        let long = a.add_configuration("Long").unwrap();
        assert_eq!(a.active_configuration().unwrap().name, DEFAULT_NAME);
        a.validate().unwrap();
        // Change the Default: suppress one and move the other.
        a.components[0].suppressed = true;
        a.components[1].placement = Placement::translation(DVec3::new(0.0, 99.0, 0.0));
        a.values.set("gap", "7 mm", || unreachable!()).unwrap();
        a.activate_configuration(long).unwrap();
        a.validate().unwrap();
        assert!(!a.components[0].suppressed, "Long holds the state from before");
        assert_eq!(a.components[1].placement.translation.y, 20.0);
        assert_eq!(a.values.expression(90).unwrap().text(), "5 mm");
        let default = a.configuration_named(DEFAULT_NAME).unwrap().id;
        a.activate_configuration(default).unwrap();
        assert!(a.components[0].suppressed);
        assert_eq!(a.components[1].placement.translation.y, 99.0);
        assert_eq!(a.values.expression(90).unwrap().text(), "7 mm");
        let text = serde_json::to_string(&a).unwrap();
        let back: Assembly = serde_json::from_str(&text).unwrap();
        assert_eq!(back, a);
        back.validate().unwrap();
    }

    #[test]
    fn a_component_added_later_keeps_its_state_and_a_deleted_one_goes() {
        let mut a = sample();
        let other = a.add_configuration("Other").unwrap();
        let s = a.sources[0].id;
        let c = a.add_component(s, Placement::translation(DVec3::new(5.0, 5.0, 5.0)));
        a.activate_configuration(other).unwrap();
        assert_eq!(a.component(c).unwrap().placement.translation.x, 5.0);
        let gone: HashSet<ComponentId> = [a.components[0].id].into();
        a.components.retain(|x| !gone.contains(&x.id));
        a.forget_configured(&gone);
        a.validate().unwrap();
    }

    #[test]
    fn names_are_unique_and_the_active_one_cannot_go() {
        let mut a = sample();
        assert!(a.add_configuration(DEFAULT_NAME).is_err());
        let b = a.add_configuration("B").unwrap();
        assert!(a.add_configuration("B").is_err());
        let d = a.active_configuration().unwrap().id;
        assert!(a.delete_configuration(d).is_err());
        a.rename_configuration(b, "Open").unwrap();
        a.delete_configuration(b).unwrap();
        assert!(a.configurations.is_empty(), "one left goes back to none");
        a.validate().unwrap();
    }

    #[test]
    fn a_configuration_keeps_what_its_values_read_when_a_value_is_renamed() {
        let mut a = sample();
        let (x, y) = (a.take_id(), a.take_id());
        a.values.set("a", "5 mm", || x).unwrap();
        a.values.set("b", "a", || y).unwrap();
        let saved = a.add_configuration("Saved").unwrap();
        // In Default: a becomes c, a new value takes the name a, and b reads c twice.
        a.values.rename("a", "c", std::iter::empty::<&mut soliddraft_model::Expression>()).unwrap();
        let fresh = a.take_id();
        a.values.set("a", "40 mm", || fresh).unwrap();
        a.values.set("b", "c * 2", || unreachable!()).unwrap();
        a.validate().unwrap();
        a.activate_configuration(saved).unwrap();
        a.validate().unwrap();
        let b = a.values.expression(y).unwrap();
        assert_eq!(b.references(), vec![x], "b still reads the value it read when saved");
        assert_eq!(b.text(), "c", "under that value's name now");
        assert_eq!(a.values.length(b).unwrap(), 5.0);
        // And back: Default's b comes back as it was.
        let default = a.configuration_named(DEFAULT_NAME).unwrap().id;
        a.activate_configuration(default).unwrap();
        assert_eq!(a.values.expression(y).unwrap().text(), "c * 2");
        assert_eq!(a.values.expression(y).unwrap().references(), vec![x]);
    }

    #[test]
    fn configurations_may_reverse_which_value_reads_which() {
        let mut a = sample();
        let (x, y) = (a.take_id(), a.take_id());
        a.values.set("x", "5 mm", || x).unwrap();
        a.values.set("y", "x", || y).unwrap();
        let other = a.add_configuration("Other").unwrap();
        a.activate_configuration(other).unwrap();
        // In Other, x reads y instead.
        a.values.set("y", "7 mm", || unreachable!()).unwrap();
        a.values.set("x", "y", || unreachable!()).unwrap();
        let default = a.configuration_named(DEFAULT_NAME).unwrap().id;
        a.activate_configuration(default).unwrap();
        assert_eq!(a.values.expression(y).unwrap().text(), "x");
        a.activate_configuration(other).unwrap();
        assert_eq!(a.values.expression(x).unwrap().text(), "y");
        assert_eq!(a.values.length(a.values.expression(x).unwrap()).unwrap(), 7.0);
        a.validate().unwrap();
    }

    #[test]
    fn explode_steps_are_checked() {
        let mut a = sample();
        let first = a.components[0].id;
        let id = a.take_configured_id();
        a.explode.push(ExplodeStep {
            id,
            occurrences: vec![OccurrencePath::root().child(crate::path::Step::component(first))],
            direction: [0.0, 0.0, 1.0],
            distance: 30.0,
        });
        a.validate().unwrap();
        assert_eq!(a.explode[0].offset(), DVec3::new(0.0, 0.0, 30.0));
        a.explode[0].direction = [0.0; 3];
        assert!(a.validate().is_err());
        a.explode[0].direction = [1.0, 0.0, 0.0];
        a.explode[0].occurrences = vec!["77".parse().unwrap()];
        assert!(a.validate().is_err());
    }
}
