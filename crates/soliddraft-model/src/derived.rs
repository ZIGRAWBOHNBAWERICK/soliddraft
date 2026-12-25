//! Names of faces made from other faces: the copies of a pattern or a mirror, and the walls,
//! rounds and rims of a shell, an offset or a thickened face.
//!
//! Such a face is known by the name of the face it was made from ([`NamedFace::of`]), so its
//! name holds whatever other faces the body gains or loses. It has a number too, by the order of
//! those names, which people read and which parts saved before the names were kept refer to.
//!
//! A face merged from several carries all of their names, and a face made from it has one for each.
//!
//! Earlier builds, 0.11.2 among them, had one name for all the faces of an imported mesh. They took
//! the copies of those faces for one as well, and gave most other faces made from them no name.
//! They also had one name for all that was made of the origins of one face. A number they saved
//! must find the faces it found then, so each name here is matched to the one name they had for
//! it. The first of those they told apart keeps their number; the others share it, and are numbered
//! after all of theirs.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use soliddraft_kernel_api::{EdgeId, EdgeInfo, FaceId, FaceInfo, FaceRole, HistoryRecord, OpTag, Origin, Topology};

use crate::feature::FeatureId;
use crate::reference::{Before, Generator, NameMap, NamedFace, SourceFace, SourceFaces, makers};

/// The group of all the faces of one imported mesh.
pub(crate) const MESH: &str = "mesh";

/// A face's name by its number among its feature's.
type Numbered = (FeatureId, Generator, u32);

/// Faces that had one origin in the earlier builds.
type Group = (FeatureId, Box<str>);

/// What those builds ranked a face by: the names of its source faces, and its role.
type Rank = (Vec<Option<Numbered>>, FaceRole);

/// The two origins of an edge, as the earlier builds knew them.
type Pair = [String; 2];

/// The faces a feature makes others from, with their names.
pub(crate) struct Sources<'a> {
    topology: Option<&'a Topology>,
    faces: HashMap<FaceId, &'a FaceInfo>,
    makers: HashMap<&'a Origin, (FeatureId, usize, &'a NamedFace)>,
    /// The import a tag belongs to, for imports of a mesh.
    meshes: HashMap<&'a OpTag, FeatureId>,
    /// The features with a face whose name in the earlier builds was not its alone.
    shared: HashSet<FeatureId>,
    /// The first face of each group, which stood for all of them.
    firsts: HashMap<Group, FaceId>,
    /// How many edges the earlier builds knew by the same two origins.
    pairs: OnceCell<HashMap<Pair, usize>>,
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
            shared: HashSet::new(),
            firsts: HashMap::new(),
            pairs: OnceCell::new(),
        };
        let mut grouped = false;
        for (feature, name, before) in before {
            sources.shared.insert(feature);
            grouped |= before.group.is_some();
            if before.group.as_deref() == Some(MESH) {
                sources.meshes.insert(&name.origin.tag, feature);
            }
        }
        if grouped {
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

    /// Whether the body has a face the earlier builds had no origin of its own for.
    fn any_grouped(&self) -> bool {
        !self.firsts.is_empty()
    }

    /// The group this origin was in, or `None` for one the earlier builds told from all others.
    fn group(&self, origin: &Origin) -> Option<Group> {
        match self.makers.get(origin) {
            Some((feature, _, name)) => Some((*feature, name.before.as_ref()?.group.clone()?)),
            // A piece of a mesh face that lost its name has no other.
            None => {
                let feature = self.meshes.get(&origin.tag)?;
                matches!(origin.role, FaceRole::Imported { .. }).then(|| (*feature, MESH.into()))
            }
        }
    }

    /// An origin as the earlier builds knew it.
    fn known(&self, origin: &Origin) -> String {
        self.group(origin).map_or_else(|| format!("{origin:?}"), |(feature, group)| format!("{} {group}", feature.0))
    }

    /// The origin at `place` among those of `face`.
    fn origin(&self, face: FaceId, place: u32) -> Option<&'a Origin> {
        self.faces.get(&face)?.origins.get(place as usize)
    }

    /// The name `face` has now.
    fn name(&self, face: FaceId) -> Option<SourceFace> {
        let origins = self.faces.get(&face)?.origins.iter();
        let (feature, _, name) = origins
            .filter_map(|origin| self.makers.get(origin))
            .min_by_key(|(feature, place, name)| (!name.kept(), *feature, *place))?;
        Some(name.as_source(*feature))
    }

    /// The name the origin at `place` gives `face`, and where it comes among the face's names.
    fn named(&self, face: FaceId, place: u32) -> (Option<SourceFace>, Place) {
        match self.origin(face, place).and_then(|origin| self.makers.get(origin)) {
            Some((feature, at, name)) => (Some(name.as_source(*feature)), (!name.kept(), *feature, *at)),
            None => (self.name(face), (true, FeatureId(u32::MAX), 0)),
        }
    }

    /// The name the earlier builds gave `face`.
    fn number(&self, face: FaceId) -> Option<Numbered> {
        let named = self.faces.get(&face)?.origins.iter().filter_map(|origin| {
            let (feature, place, name) = self.makers.get(origin)?;
            let number = name.earlier()?;
            // The names of a feature with shared ones are in the order of their numbers.
            let order =
                if self.shared.contains(feature) { (Some(&name.generator), number as usize) } else { (None, *place) };
            Some(((*feature, order), (*feature, name.generator.clone(), number)))
        });
        named.min_by(|a, b| a.0.cmp(&b.0)).map(|(_, name)| name)
    }

    /// The face the earlier builds took for the source of what was made from the origin at `place`
    /// of `face`, and the group that origin was in when it had no own one.
    fn stood(&self, face: FaceId, place: u32) -> (FaceId, Option<Group>) {
        let group = self.origin(face, place).and_then(|origin| self.group(origin));
        (group.as_ref().map_or(face, |group| self.firsts[group]), group)
    }

    fn edge(&self, edge: EdgeId) -> Option<&'a EdgeInfo> {
        self.topology?.edge(edge)
    }

    fn pair(&self, edge: &EdgeInfo) -> Option<Pair> {
        let mut pair = edge.construction_origins.as_ref()?.each_ref().map(|origin| self.known(origin));
        pair.sort();
        Some(pair)
    }

    /// The two origins the earlier builds knew `edge` by, when they knew another by the same.
    /// They named nothing after such an edge.
    fn alike(&self, edge: &EdgeInfo) -> Option<Pair> {
        if !self.any_grouped() {
            return None;
        }
        let pairs = self.pairs.get_or_init(|| {
            let mut pairs = HashMap::new();
            for pair in self.topology.into_iter().flat_map(|t| &t.edges).filter_map(|edge| self.pair(edge)) {
                *pairs.entry(pair).or_default() += 1;
            }
            pairs
        });
        self.pair(edge).filter(|pair| pair[0] == pair[1] || pairs[pair] > 1)
    }
}

/// Where a name comes among those of its face: earlier builds' own first, then by feature.
type Place = (bool, FeatureId, usize);

/// A name to give.
struct Made {
    generator: Generator,
    role: FaceRole,
    of: SourceFaces,
    place: Place,
    /// Its rank in the earlier builds, if it had one.
    rank: Option<Rank>,
    /// What it was taken for, when it had no origin of its own.
    group: Option<Box<str>>,
    /// How many faces the feature's record lists it for.
    listed: u32,
}

/// Numbers the faces `tag` made. The earlier builds gave a name `each` time their record listed it,
/// or once.
fn numbered(tag: &OpTag, made: &[Made], each: bool) -> Vec<NamedFace> {
    let mut ranked: BTreeMap<(&Generator, &Rank), Vec<&Made>> = BTreeMap::new();
    let mut later: Vec<(&Made, Option<u32>)> = Vec::new();
    for face in made {
        match &face.rank {
            Some(rank) => ranked.entry((&face.generator, rank)).or_default().push(face),
            None if face.listed > 0 => later.push((face, None)),
            None => {}
        }
    }
    let mut counts: HashMap<&Generator, u32> = HashMap::new();
    let mut next = |generator, many: u32| {
        let count = counts.entry(generator).or_default();
        *count += many;
        *count - many
    };
    let name = |face: &Made, ordinal: u32, before: Option<Before>| NamedFace {
        of: face.of.clone(),
        before,
        ..NamedFace::new(Origin { tag: tag.clone(), role: face.role.clone() }, face.generator.clone(), ordinal)
    };
    let mut out = Vec::with_capacity(made.len());
    for ((generator, _), mut faces) in ranked {
        let listed: u32 = faces.iter().map(|face| face.listed).sum();
        if listed == 0 {
            continue;
        }
        let number = next(generator, if each { listed } else { 1 });
        faces.sort_by_key(|face| (face.group.is_some(), face.place));
        let shared = faces.len() > 1;
        let mut faces = faces.into_iter().peekable();
        // A number that was one face's alone stays it, whatever that face came from.
        if let Some(first) = faces.next_if(|face| !shared || face.group.is_none()) {
            let before = Before { group: first.group.clone(), ordinal: Some(number) };
            out.push(name(first, number, (shared || first.group.is_some()).then_some(before)));
        }
        later.extend(faces.map(|face| (face, Some(number))));
    }
    later.sort_by_key(|(face, _)| (&face.generator, &face.of, &face.role));
    for (face, number) in later {
        let before = Before { group: face.group.clone(), ordinal: number };
        out.push(name(face, next(&face.generator, 1), Some(before)));
    }
    out
}

/// The roles of the faces `record` made, and how many faces it lists each for. It leaves out a face
/// that is one with an older face, such as a copy flush with its original. Most need no name then,
/// since the older face has one, and never had a number. A mesh had one name for all its faces,
/// which found that face too, so these are read from the body, `result`.
fn roles<'a>(record: &'a HistoryRecord, result: Option<&'a Topology>) -> BTreeMap<&'a FaceRole, u32> {
    let mut roles: BTreeMap<&FaceRole, u32> = BTreeMap::new();
    for made in &record.face_roles {
        *roles.entry(&made.role).or_default() += 1;
    }
    for origin in result.into_iter().flat_map(|t| &t.faces).flat_map(|face| &face.origins) {
        if origin.tag == record.tag {
            roles.entry(&origin.role).or_default();
        }
    }
    roles
}

/// Names the copies a pattern or a mirror made of a whole body. `result` is the body they are in.
pub(crate) fn copies(
    record: &HistoryRecord,
    sources: &Sources,
    result: impl FnOnce() -> Option<Topology>,
) -> Vec<NamedFace> {
    let result = sources.any_grouped().then(result).flatten();
    let made = roles(record, result.as_ref()).into_iter().filter_map(|(role, listed)| {
        let FaceRole::Copy { instance, face, origin } = *role else { return None };
        let (stood, group) = sources.stood(face, origin);
        let (of, place) = sources.named(face, origin);
        Some(Made {
            generator: Generator::Copy { instance },
            role: role.clone(),
            of: Vec::from_iter(of).into(),
            place,
            rank: Some((vec![sources.number(stood)], FaceRole::Copy { instance, face: stood, origin: 0 })),
            group: group.map(|(feature, group)| format!("copy {instance} of {} {group}", feature.0).into()),
            listed,
        })
    });
    numbered(&record.tag, &made.collect::<Vec<_>>(), false)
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
    let made = roles(record, result.as_ref()).into_iter().filter_map(|(role, listed)| {
        if let FaceRole::Offset { face, origin } = *role {
            let (stood, group) = sources.stood(face, origin);
            let (of, place) = sources.named(face, origin);
            return Some(Made {
                generator: if shell { Generator::ShellWall } else { Generator::OffsetFace },
                role: role.clone(),
                of: vec![of?].into(),
                place,
                rank: sources
                    .number(stood)
                    .map(|number| (vec![Some(number)], FaceRole::Offset { face: stood, origin: 0 })),
                group: group.map(|(feature, group)| format!("wall of {} {group}", feature.0).into()),
                listed,
            });
        }
        let (generator, faces, alike) = match *role {
            FaceRole::ShellRound { edge } | FaceRole::Rim { edge } => {
                let edge = sources.edge(edge)?;
                let generator = match role {
                    FaceRole::Rim { .. } => Generator::ThickenRim,
                    _ if shell => Generator::ShellRound,
                    _ => Generator::OffsetRound,
                };
                (generator, edge.faces.clone(), sources.alike(edge).map(|pair| pair.join(" and ")))
            }
            FaceRole::ShellCorner { vertex } => {
                let edges = &sources.topology?.vertex(vertex)?.edges;
                let faces: Option<Vec<_>> = edges.iter().map(|edge| Some(sources.edge(*edge)?.faces.clone())).collect();
                (if shell { Generator::ShellCorner } else { Generator::OffsetCorner }, faces?.concat(), None)
            }
            _ => return None,
        };
        let sorted = |mut names: Vec<_>| {
            names.sort();
            names.dedup();
            names
        };
        let of = sorted(faces.iter().map(|face| sources.name(*face)).collect::<Option<_>>()?);
        let numbers: Option<Vec<_>> = faces.iter().map(|face| sources.number(*face)).collect();
        let rank = numbers.filter(|_| alike.is_none()).map(|mut numbers| {
            numbers.sort();
            numbers.dedup();
            (numbers.into_iter().map(Some).collect(), role.clone())
        });
        // Without a rank it was known by the origins around it, if by anything.
        let around = || {
            let known = faces.iter().filter_map(|face| sources.faces.get(face)?.origins.first());
            format!("{:?}", known.map(|origin| sources.known(origin)).collect::<BTreeSet<_>>())
        };
        let group = rank.is_none().then(|| format!("{generator:?} of {}", alike.unwrap_or_else(around)).into());
        Some(Made {
            generator,
            role: role.clone(),
            of: of.into(),
            place: (false, FeatureId(0), 0),
            rank,
            group,
            listed,
        })
    });
    numbered(&record.tag, &made.collect::<Vec<_>>(), true)
}
