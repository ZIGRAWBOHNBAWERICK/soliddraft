//! Which mates place two parts against each other, for the app to name beside a reference
//! from one part to the other: changing one of them can move what the reference took.

use std::collections::{BTreeMap, BTreeSet};

use crate::document::AssemblyDocument;
use crate::mates::Mate;
use crate::mates::bodies::Scope;
use crate::path::{ComponentId, OccurrencePath};
use crate::schema::Assembly;

/// What a mate ties: a component that can move, or the assembly itself, which an Origin mate
/// holds to and every fixed component is part of.
type Node = Option<ComponentId>;

fn node(assembly: &Assembly, component: ComponentId) -> Node {
    Some(component).filter(|c| !assembly.component(*c).is_some_and(|c| c.fixed))
}

impl AssemblyDocument {
    /// The names of the mates that can move the part at `part` against the one at
    /// `source`, the root's own path for the assembly's planes and axes. In the assembly
    /// that holds both these are the mates on a chain from one to the other, or those on
    /// either when no chain joins them; in a sub-assembly that holds only one, the mates on
    /// that one, named with the sub-assembly. A mate that ties only what is fixed moves
    /// nothing and is not one of them.
    pub fn mates_between(&self, part: &OccurrencePath, source: &OccurrencePath) -> Vec<String> {
        let (a, b) = (part.steps(), source.steps());
        let shared = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let Some(from) = a.get(shared) else { return Vec::new() };
        let mut out = Vec::new();
        let mut within = OccurrencePath::root();
        for step in &a[..shared] {
            within = within.child(*step);
        }
        let names = |mates: Vec<&Mate>, holder: &OccurrencePath| -> Vec<String> {
            let place = self.table().find(holder).filter(|_| !holder.is_root()).map(|row| self.listed_label(row));
            mates
                .into_iter()
                .map(|m| place.as_ref().map_or_else(|| m.name().to_owned(), |p| format!("{} in {p}", m.name())))
                .collect()
        };
        if let Some(assembly) = self.assembly_at(&within) {
            let to = b.get(shared).and_then(|s| node(assembly, s.component));
            out.extend(names(chain(assembly, node(assembly, from.component), to), &within));
        }
        for steps in [a, b] {
            let mut holder = within.clone();
            for pair in steps[shared.min(steps.len())..].windows(2) {
                holder = holder.child(pair[0]);
                if let Some(assembly) = self.assembly_at(&holder)
                    && let Some(part) = node(assembly, pair[1].component)
                {
                    let on = |m: &&Mate| m.components().contains(&part);
                    out.extend(names(solved(assembly).filter(on).collect(), &holder));
                }
            }
        }
        out
    }

    /// Whether nothing moves the parts at `a` and `b` against each other until one is floated:
    /// from the assembly that holds both down, each is fixed at every level it could move at.
    /// The root's own path stands for the assembly's planes and axes.
    pub fn held_together(&self, a: &OccurrencePath, b: &OccurrencePath) -> bool {
        let scope = Scope::new(self.assembly(), self.table(), self.store());
        let shared = a.steps().iter().zip(b.steps()).take_while(|(x, y)| x == y).count();
        [a, b].into_iter().all(|path| {
            let levels = shared + 1..=scope.mover(path).steps().len();
            levels.into_iter().all(|k| scope.fixed(&OccurrencePath(path.steps()[..k].to_vec())))
        })
    }

    /// The assembly placed at `path`, or the root's own.
    fn assembly_at(&self, path: &OccurrencePath) -> Option<&Assembly> {
        if path.is_root() {
            return Some(self.assembly());
        }
        let row = self.table().find(path)?;
        self.store().get(self.table().definition(row)).assembly.as_deref()
    }
}

/// The mates a solve reads: not those that lost a face.
fn solved(assembly: &Assembly) -> impl Iterator<Item = &Mate> {
    assembly.known_mates().filter(|m| !assembly.unresolved_mates.contains(&m.id()))
}

impl Mate {
    /// What the mate ties in its own assembly, each once.
    fn ties(&self, assembly: &Assembly) -> BTreeSet<Node> {
        let ground = matches!(self, Mate::Origin { .. }).then_some(None);
        self.components().into_iter().map(|c| node(assembly, c)).chain(ground).collect()
    }
}

/// The mates on a chain between `a` and `b`, or the assembly itself for `None`; those on
/// either of them when no chain joins the two; none when both are the assembly.
///
/// A chain is a path that passes no component twice. Join `a` and `b` by one more edge:
/// the mates on such paths are those in the biconnected block that holds it (R. Tarjan,
/// Depth-first search and linear graph algorithms, 1972). However many mates tie a
/// neighbour to one end, it is beyond a cut vertex and in another block.
fn chain(assembly: &Assembly, a: Node, b: Node) -> Vec<&Mate> {
    if a == b {
        return Vec::new();
    }
    let mates: Vec<(&Mate, BTreeSet<Node>)> = solved(assembly).map(|m| (m, m.ties(assembly))).collect();
    // The graph's vertices: the mates, then the components they tie. An edge joins a mate
    // to each of its components.
    let mut of: BTreeMap<Node, usize> = BTreeMap::new();
    for node in [a, b].into_iter().chain(mates.iter().flat_map(|(_, nodes)| nodes.iter().copied())) {
        let next = mates.len() + of.len();
        of.entry(node).or_insert(next);
    }
    let mut beside: Vec<Vec<usize>> = vec![Vec::new(); mates.len() + of.len()];
    for (m, (_, nodes)) in mates.iter().enumerate() {
        for node in nodes {
            beside[m].push(of[node]);
            beside[of[node]].push(m);
        }
    }
    let block = block_of_edge(&beside, of[&a], of[&b]);
    let on_chain: Vec<&Mate> =
        mates.iter().enumerate().filter(|(m, _)| block.contains(m)).map(|(_, (mate, _))| *mate).collect();
    if !on_chain.is_empty() {
        return on_chain;
    }
    let on_either = |nodes: &BTreeSet<Node>| [a, b].iter().any(|end| end.is_some() && nodes.contains(end));
    mates.into_iter().filter(|(_, nodes)| on_either(nodes)).map(|(mate, _)| mate).collect()
}

/// The vertices, `from` left out, of the biconnected block that holds an edge added from
/// `from` to `to`: a depth-first search that takes that edge first and drops every block
/// it closes on the way back.
fn block_of_edge(beside: &[Vec<usize>], from: usize, to: usize) -> BTreeSet<usize> {
    const UNSEEN: usize = usize::MAX;
    let mut order = vec![UNSEEN; beside.len()];
    let mut low = vec![UNSEEN; beside.len()];
    (order[from], order[to], low[to]) = (0, 1, 1);
    let mut kept = vec![to];
    // Each open vertex with its parent and the next neighbour to look at.
    let mut open = vec![(to, from, 0)];
    let mut count = 2;
    while let Some((v, parent, next)) = open.last_mut() {
        let (v, parent) = (*v, *parent);
        if let Some(&w) = beside[v].get(*next) {
            *next += 1;
            if order[w] == UNSEEN {
                (order[w], low[w]) = (count, count);
                count += 1;
                kept.push(w);
                open.push((w, v, 0));
            } else if w != parent {
                low[v] = low[v].min(order[w]);
            }
            continue;
        }
        open.pop();
        if parent == from {
            break;
        }
        low[parent] = low[parent].min(low[v]);
        if low[v] >= order[parent] {
            // Nothing beyond `parent` leads back past it, so what is beyond is another block.
            let at = kept.iter().rposition(|k| *k == v).expect("an open vertex is kept");
            kept.truncate(at);
        }
    }
    kept.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vertices of `edges` on a path from 0 to 1 that repeats none, by trying them all.
    fn by_hand(edges: &[(usize, usize)], n: usize) -> BTreeSet<usize> {
        fn walk(at: usize, path: &mut Vec<usize>, edges: &[(usize, usize)], out: &mut BTreeSet<usize>) {
            if at == 1 {
                out.extend(path.iter().copied());
                return;
            }
            for &(a, b) in edges {
                for (p, q) in [(a, b), (b, a)] {
                    if p == at && !path.contains(&q) {
                        path.push(q);
                        walk(q, path, edges, out);
                        path.pop();
                    }
                }
            }
        }
        let mut out = BTreeSet::from([1]);
        walk(0, &mut vec![0], edges, &mut out);
        out.remove(&0);
        assert!(out.iter().all(|v| *v < n));
        out
    }

    #[test]
    fn the_block_holds_just_the_simple_paths() {
        // Every graph on six vertices with some of these eleven edges: chains, loops, loops
        // that hang on one vertex, and vertices nothing reaches.
        let all = [(0, 2), (2, 1), (0, 3), (3, 4), (4, 1), (2, 3), (4, 5), (5, 3), (2, 5), (0, 4), (1, 5)];
        for chosen in 0u32..1 << all.len() {
            let edges: Vec<(usize, usize)> =
                all.iter().enumerate().filter(|(i, _)| chosen >> i & 1 == 1).map(|(_, e)| *e).collect();
            let mut beside = vec![Vec::new(); 6];
            for &(a, b) in &edges {
                beside[a].push(b);
                beside[b].push(a);
            }
            assert_eq!(block_of_edge(&beside, 0, 1), by_hand(&edges, 6), "{edges:?}");
        }
    }
}
