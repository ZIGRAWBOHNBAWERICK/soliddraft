//! Names of faces made from other faces: the copies of a pattern or a mirror, and the walls,
//! rounds and rims of a shell, an offset or a thickened face.
//!
//! Such a face is known by the name of the face it was made from ([`NamedFace::of`]), so its
//! name holds whatever other faces the body gains or loses. It has a number too, by the order of
//! those names, which people read and which parts saved before the names were kept refer to.
//!
//! Earlier builds, 0.11.2 among them, had one name for all the faces of an imported mesh. They took
//! the copies of those faces for one as well, and gave most other faces made from them no name.
//! A number they saved must find the face it found then, so faces they told apart keep the
//! numbers those builds gave, and the others are numbered after them.

use std::collections::{BTreeSet, HashMap, HashSet};

use soliddraft_kernel_api::{EdgeId, FaceId, FaceInfo, FaceRole, HistoryRecord, OpTag, Origin, Topology};

use crate::feature::FeatureId;
use crate::reference::{Before, Generator, NameMap, NamedFace, SourceFace, SourceFaces, makers};

/// The group of all the faces of one imported mesh.
pub(crate) const MESH: &str = "mesh";

/// A face's name by its number among its feature's.
type Numbered = (FeatureId, Generator, u32);

/// Faces the earlier builds did not tell apart.
type Group = (FeatureId, Box<str>);

/// What those builds ranked a face by: the names of its source faces, and its role.
type Rank = (Vec<Option<Numbered>>, FaceRole);

/// The faces a feature makes others from, with their names.
pub(crate) struct Sources<'a> {
    topology: Option<&'a Topology>,
    faces: HashMap<FaceId, &'a FaceInfo>,
    makers: HashMap<&'a Origin, (FeatureId, usize, &'a NamedFace)>,
    /// The import a tag belongs to, for imports of a mesh.
    meshes: HashMap<&'a OpTag, FeatureId>,
    /// The features with a face the earlier builds did not tell from another.
    grouped: HashSet<FeatureId>,
    /// The first face of each group, which stood for all of them.
    firsts: HashMap<Group, FaceId>,
}

impl<'a> Sources<'a> {
    pub fn new(topology: Option<&'a Topology>, names: &NameMap<'a>) -> Self {
        let before = names.iter().flat_map(|(feature, made)| made.iter().map(move |name| (*feature, name)));
        let before = before.filter_map(|(feature, name)| Some((feature, name, name.before.as_ref()?)));
        let mut sources = Sources {
            topology,
            faces: topology.into_iter().flat_map(|t| &t.faces).map(|face| (face.id, face)).collect(),
            makers: makers(names),
            meshes: HashMap::new(),
            grouped: HashSet::new(),
            firsts: HashMap::new(),
        };
        for (feature, name, before) in before {
            sources.grouped.insert(feature);
            if &*before.group == MESH {
                sources.meshes.insert(&name.origin.tag, feature);
            }
        }
        if sources.any_grouped() {
            let mut firsts: HashMap<Group, FaceId> = HashMap::new();
            for face in topology.into_iter().flat_map(|t| &t.faces) {
                for group in face.origins.iter().filter_map(|origin| sources.group(origin)) {
                    let first = firsts.entry(group).or_insert(face.id);
                    *first = face.id.min(*first);
                }
            }
            sources.firsts = firsts;
        }
        sources
    }

    fn any_grouped(&self) -> bool {
        !self.grouped.is_empty()
    }

    /// The group a face with this origin was in, or `None` for one the earlier builds told
    /// from all others.
    fn group(&self, origin: &Origin) -> Option<Group> {
        match self.makers.get(origin) {
            Some((feature, _, name)) => name.before.as_ref().map(|before| (*feature, before.group.clone())),
            // A piece of a mesh face that lost its name has no other.
            None => {
                let feature = self.meshes.get(&origin.tag)?;
                matches!(origin.role, FaceRole::Imported { .. }).then(|| (*feature, MESH.into()))
            }
        }
    }

    /// The first of the groups `face` was in, when nothing else told it from the others.
    fn grouped(&self, face: &FaceInfo) -> Option<Group> {
        let mut groups = Vec::with_capacity(face.origins.len());
        for origin in &face.origins {
            groups.push(self.group(origin)?);
        }
        groups.into_iter().next()
    }

    /// The name `face` has now.
    fn name(&self, face: FaceId) -> Option<SourceFace> {
        let origins = self.faces.get(&face)?.origins.iter();
        let (feature, _, name) = origins
            .filter_map(|origin| self.makers.get(origin))
            .min_by_key(|(feature, place, name)| (name.before.is_some(), *feature, *place))?;
        Some(name.as_source(*feature))
    }

    /// The name the earlier builds gave `face`.
    fn number(&self, face: &FaceInfo) -> Option<Numbered> {
        let named = face.origins.iter().filter_map(|origin| {
            let (feature, place, name) = self.makers.get(origin)?;
            let number = name.before.as_ref().map_or(Some(name.ordinal), |before| before.ordinal)?;
            // The names of a feature with such groups are in the order of their numbers.
            let order =
                if self.grouped.contains(feature) { (Some(&name.generator), number as usize) } else { (None, *place) };
            Some(((*feature, order), (*feature, name.generator.clone(), number)))
        });
        named.min_by(|a, b| a.0.cmp(&b.0)).map(|(_, name)| name)
    }

    /// How the earlier builds ranked a face made from `face` alone, and the group it was in
    /// when that is not its own. `role` is its role for a source face.
    fn ranked(&self, face: FaceId, role: impl Fn(FaceId) -> FaceRole) -> (Rank, Option<Group>) {
        let Some(info) = self.faces.get(&face) else { return ((vec![None], role(face)), None) };
        let group = self.grouped(info);
        let stood = group.as_ref().map_or(face, |group| self.firsts[group]);
        ((vec![self.number(self.faces[&stood])], role(stood)), group)
    }

    fn edge_faces(&self, edge: EdgeId) -> Option<Vec<FaceId>> {
        Some(self.topology?.edge(edge)?.faces.clone())
    }
}

/// A face to name.
struct Made {
    generator: Generator,
    role: FaceRole,
    of: SourceFaces,
    /// Its rank in the earlier builds, if it had one.
    rank: Option<Rank>,
    /// What it was taken for, when it was not told from other faces or had no name.
    group: Option<Box<str>>,
}

/// Numbers the faces `tag` made.
fn numbered(tag: &OpTag, made: &[Made]) -> Vec<NamedFace> {
    let (told, mut later): (Vec<&Made>, Vec<&Made>) = made.iter().partition(|face| face.group.is_none());
    let ranks = |faces: &[&'_ Made]| -> Vec<(Generator, Rank)> {
        faces.iter().filter_map(|face| Some((face.generator.clone(), face.rank.clone()?))).collect()
    };
    let own: BTreeSet<(Generator, Rank)> = ranks(&told).into_iter().collect();
    // A group had one number for all its faces.
    let shared: BTreeSet<(Generator, Rank)> = ranks(&later).into_iter().filter(|rank| !own.contains(rank)).collect();
    let mut order: Vec<((Generator, Rank), Option<&Made>)> =
        ranks(&told).into_iter().zip(told.iter().copied().map(Some)).collect();
    order.extend(shared.into_iter().map(|rank| (rank, None)));
    order.sort_by(|a, b| a.0.cmp(&b.0));
    let mut counts: HashMap<Generator, u32> = HashMap::new();
    let mut next = |generator: &Generator| {
        let count = counts.entry(generator.clone()).or_default();
        *count += 1;
        *count - 1
    };
    let name = |face: &Made, ordinal: u32, before: Option<Before>| NamedFace {
        of: face.of.clone(),
        before,
        ..NamedFace::new(Origin { tag: tag.clone(), role: face.role.clone() }, face.generator.clone(), ordinal)
    };
    let mut numbers: HashMap<(Generator, Rank), u32> = HashMap::new();
    let mut out = Vec::with_capacity(made.len());
    for (rank, face) in order {
        let ordinal = next(&rank.0);
        numbers.entry(rank).or_insert(ordinal);
        out.extend(face.map(|face| name(face, ordinal, None)));
    }
    later.sort_by(|a, b| (&a.generator, &a.of, &a.role).cmp(&(&b.generator, &b.of, &b.role)));
    later.dedup_by(|a, b| (&a.generator, &a.role) == (&b.generator, &b.role));
    for face in later {
        let shared = face.rank.clone().map(|rank| numbers[&(face.generator.clone(), rank)]);
        let group = face.group.clone().expect("told apart faces are numbered already");
        out.push(name(face, next(&face.generator), Some(Before { group, ordinal: shared })));
    }
    out
}

/// The roles of the faces `record` made, and whether it lists them. It leaves out a face that is
/// one with an older face, such as a copy flush with its original. Most need no name then, since
/// the older face has one, and never had a number. A mesh had one name for all its faces, which
/// found that face too, so these are read from the body, `result`.
fn roles<'a>(record: &'a HistoryRecord, result: Option<&'a Topology>) -> Vec<(&'a FaceRole, bool)> {
    let listed: BTreeSet<&FaceRole> = record.face_roles.iter().map(|made| &made.role).collect();
    let origins = result.into_iter().flat_map(|t| &t.faces).flat_map(|face| &face.origins);
    let joined: BTreeSet<&FaceRole> =
        origins.filter(|o| o.tag == record.tag && !listed.contains(&o.role)).map(|o| &o.role).collect();
    listed.into_iter().map(|role| (role, true)).chain(joined.into_iter().map(|role| (role, false))).collect()
}

/// Names the copies a pattern or a mirror made of a whole body. `result` is the body they are in.
pub(crate) fn copies(
    record: &HistoryRecord,
    sources: &Sources,
    result: impl FnOnce() -> Option<Topology>,
) -> Vec<NamedFace> {
    let result = sources.any_grouped().then(result).flatten();
    let made: Vec<Made> = roles(record, result.as_ref())
        .into_iter()
        .filter_map(|(role, listed)| {
            let FaceRole::Copy { instance, face } = *role else { return None };
            let (rank, group) = sources.ranked(face, |face| FaceRole::Copy { instance, face });
            (listed || group.is_some()).then(|| Made {
                generator: Generator::Copy { instance },
                role: FaceRole::Copy { instance, face },
                of: Vec::from_iter(sources.name(face)).into(),
                rank: Some(rank),
                group: group.map(|(feature, group)| format!("copy {instance} of {} {group}", feature.0).into()),
            })
        })
        .collect();
    numbered(&record.tag, &made)
}

/// Names the faces that lie at a distance from those they were made from. One with a source
/// face without a name has none: never rank it by a transient kernel handle. `result` is the
/// body they are in.
pub(crate) fn at_distance(
    record: &HistoryRecord,
    sources: &Sources,
    result: impl FnOnce() -> Option<Topology>,
    shell: bool,
) -> Vec<NamedFace> {
    let result = sources.any_grouped().then(result).flatten();
    let made = roles(record, result.as_ref()).into_iter().filter_map(|(made, listed)| {
        let (generator, from) = match *made {
            FaceRole::Offset { face } => (if shell { Generator::ShellWall } else { Generator::OffsetFace }, vec![face]),
            FaceRole::ShellRound { edge } => {
                (if shell { Generator::ShellRound } else { Generator::OffsetRound }, sources.edge_faces(edge)?)
            }
            FaceRole::Rim { edge } => (Generator::ThickenRim, sources.edge_faces(edge)?),
            FaceRole::ShellCorner { vertex } => {
                let edges = &sources.topology?.vertex(vertex)?.edges;
                let faces = edges.iter().map(|edge| sources.edge_faces(*edge)).collect::<Option<Vec<_>>>()?;
                (if shell { Generator::ShellCorner } else { Generator::OffsetCorner }, faces.concat())
            }
            _ => return None,
        };
        let mut of = from.iter().map(|face| sources.name(*face)).collect::<Option<Vec<_>>>()?;
        of.sort();
        of.dedup();
        let one = matches!(made, FaceRole::Offset { .. });
        let role = |face| if one { FaceRole::Offset { face } } else { made.clone() };
        let ranked: Vec<_> = from.iter().map(|face| sources.ranked(*face, role)).collect();
        let mut numbers: Vec<_> = ranked.iter().flat_map(|((numbers, _), _)| numbers.clone()).collect();
        numbers.sort();
        numbers.dedup();
        let named = numbers.iter().all(Option::is_some);
        let told = named && ranked.iter().all(|(_, group)| group.is_none());
        let group = || {
            let each = ranked.iter().map(|((numbers, _), group)| format!("{group:?} {numbers:?}"));
            let each: BTreeSet<String> = each.collect();
            format!("{generator:?} {each:?}").into()
        };
        (listed || ranked.iter().any(|(_, group)| group.is_some())).then(|| Made {
            group: (!told).then(group),
            rank: named.then(|| (numbers.clone(), ranked[0].0.1.clone())),
            generator: generator.clone(),
            role: made.clone(),
            of: of.into(),
        })
    });
    numbered(&record.tag, &made.collect::<Vec<_>>())
}
