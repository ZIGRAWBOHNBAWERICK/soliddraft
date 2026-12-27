//! What of a cage is under the pointer or inside a box drawn over it.

use std::collections::BTreeSet;

use egui::{Pos2, Rect};
use glam::{DVec3, Vec3};

use super::{FormEditor, Item, Picks, View, edge};
use crate::handle::off_line;
use crate::viewport::camera::Camera;
use crate::viewport::pick::{blocked, ray_triangle};

/// How near the pointer has to be to a point and to an edge.
const POINT_REACH: f32 = 9.0;
const EDGE_REACH: f32 = 6.0;

/// An edge of the cage in this view.
pub(super) struct SeenEdge {
    pub(super) item: Item,
    /// Its points, by position in the cage.
    pub(super) ends: [u32; 2],
    /// A face beside it faces the viewer.
    pub(super) front: bool,
}

/// A cage as a camera sees it.
pub(super) struct Seen {
    /// Where each point is on the screen, if it is in front of the camera.
    pub(super) points: Vec<Option<Pos2>>,
    pub(super) front_points: Vec<bool>,
    pub(super) front_faces: Vec<bool>,
    pub(super) edges: Vec<SeenEdge>,
    places: Vec<Vec3>,
    camera: Camera,
    rect: Rect,
}

impl Seen {
    pub(super) fn new(form: &FormEditor, camera: &Camera, rect: Rect) -> Seen {
        let cage = &form.cage;
        let places: Vec<Vec3> = (0..cage.points().len()).map(|p| form.place(p as u32).as_vec3()).collect();
        let (eye, forward) = (camera.eye().as_dvec3(), camera.forward().as_dvec3());
        let front_faces: Vec<bool> = (0..cage.faces().len())
            .map(|f| {
                let middle = cage.faces()[f].iter().map(|p| form.place(*p)).sum::<DVec3>() / 4.0;
                let sight = if camera.orthographic { forward } else { middle - eye };
                form.facing(f).dot(sight) < 0.0
            })
            .collect();
        let mut front_points = vec![false; places.len()];
        let mut edges: Vec<SeenEdge> = Vec::with_capacity(cage.faces().len() * 2);
        let mut at = std::collections::HashMap::new();
        for (face, front) in cage.faces().iter().zip(&front_faces) {
            for k in 0..4 {
                let (a, b) = (face[k], face[(k + 1) % 4]);
                front_points[a as usize] |= front;
                let index = *at.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    let ids = [a, b].map(|p| cage.point_ids()[p as usize]);
                    edges.push(SeenEdge { item: edge(ids[0], ids[1]), ends: [a, b], front: false });
                    edges.len() - 1
                });
                edges[index].front |= front;
            }
        }
        let points = places.iter().map(|p| camera.project(*p, rect)).collect();
        Seen { points, front_points, front_faces, edges, places, camera: camera.clone(), rect }
    }

    pub(super) fn line(&self, ends: [u32; 2]) -> Option<[Pos2; 2]> {
        let [a, b] = ends.map(|p| self.points[p as usize]);
        Some([a?, b?])
    }

    /// Whether a face that faces the viewer, and has none of the points `own`, hides a place.
    fn hidden(&self, form: &FormEditor, place: Vec3, own: &[u32]) -> bool {
        let Some(at) = self.camera.project(place, self.rect) else { return true };
        let (from, along) = self.camera.ray(at, self.rect);
        let depth = (place - from).dot(along) * (1.0 - 1e-4);
        let faces = form.cage.faces().iter().zip(&self.front_faces);
        let before: Vec<[Vec3; 3]> = faces
            .filter(|(face, front)| **front && !face.iter().any(|p| own.contains(p)))
            .flat_map(|(face, _)| self.triangles(*face))
            .collect();
        blocked(&before, from, along, depth)
    }

    fn triangles(&self, face: [u32; 4]) -> [[Vec3; 3]; 2] {
        let [a, b, c, d] = face.map(|p| self.places[p as usize]);
        [[a, b, c], [a, c, d]]
    }

    /// The point, else the edge, else the face at `at`, of those the viewer sees.
    pub(super) fn item_at(&self, form: &FormEditor, at: Pos2) -> Option<Item> {
        if form.view == View::Smooth {
            return self.smooth_face(form, at);
        }
        let mut points: Vec<(f32, u32)> = (0..self.points.len() as u32)
            .filter(|p| self.front_points[*p as usize])
            .filter_map(|p| Some((self.points[p as usize]?.distance(at), p)))
            .filter(|(off, _)| *off <= POINT_REACH)
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, point)) = points.iter().find(|(_, p)| !self.hidden(form, self.places[*p as usize], &[*p])) {
            return Some(Item::Point(form.cage.point_ids()[*point as usize]));
        }
        self.edge_at(form, at).map(|(edge, _)| edge.item).or_else(|| self.face_at(form, at))
    }

    /// The edge at `at`, and how far along it from its first end.
    pub(super) fn edge_at(&self, form: &FormEditor, at: Pos2) -> Option<(&SeenEdge, f32)> {
        let mut edges: Vec<(f32, f32, &SeenEdge)> = self
            .edges
            .iter()
            .filter(|edge| edge.front)
            .filter_map(|edge| {
                let [a, b] = self.line(edge.ends)?;
                let along = b - a;
                let t = ((at - a).dot(along) / along.length_sq().max(1e-6)).clamp(0.0, 1.0);
                Some((off_line(at, a, b), t, edge))
            })
            .filter(|(off, ..)| *off <= EDGE_REACH)
            .collect();
        edges.sort_by(|a, b| a.0.total_cmp(&b.0));
        edges.into_iter().find_map(|(_, t, edge)| {
            let [a, b] = edge.ends.map(|p| self.places[p as usize]);
            (!self.hidden(form, a.lerp(b, t), &edge.ends)).then_some((edge, t))
        })
    }

    fn face_at(&self, form: &FormEditor, at: Pos2) -> Option<Item> {
        let (from, along) = self.camera.ray(at, self.rect);
        let faces = form.cage.faces().iter().enumerate().filter(|(f, _)| self.front_faces[*f]);
        let hits = faces.flat_map(|(f, face)| {
            self.triangles(*face)
                .into_iter()
                .filter_map(move |[a, b, c]| Some((ray_triangle(from, along, a, b, c)?, f)))
        });
        let (_, face) = hits.min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(Item::Face(form.cage.face_ids()[face]))
    }

    /// The cage face whose smooth face is at `at`.
    fn smooth_face(&self, form: &FormEditor, at: Pos2) -> Option<Item> {
        let shown = form.shown.as_ref()?;
        let (from, along) = self.camera.ray(at, self.rect);
        let corners = &shown.smooth.positions;
        let triangles = shown.smooth.indices.as_chunks::<3>().0.iter().zip(shown.faces.iter());
        let hits = triangles.filter_map(|(t, face)| {
            let [a, b, c] = t.map(|i| corners[i as usize]);
            Some((ray_triangle(from, along, a, b, c)?, *face))
        });
        hits.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, face)| Item::Face(face))
    }

    /// What a box takes: each face with all its corners inside, and the points inside that no
    /// such face has. It goes right through the shape.
    pub(super) fn inside(&self, form: &FormEditor, area: Rect) -> Picks {
        let within = |p: &u32| self.points[*p as usize].is_some_and(|at| area.contains(at));
        let cage = &form.cage;
        let faces: Vec<usize> = (0..cage.faces().len()).filter(|f| cage.faces()[*f].iter().all(within)).collect();
        let held: BTreeSet<u32> = faces.iter().flat_map(|f| cage.faces()[*f]).collect();
        let points = (0..self.points.len() as u32).filter(|p| within(p) && !held.contains(p));
        let points = points.map(|p| Item::Point(cage.point_ids()[p as usize]));
        faces.iter().map(|f| Item::Face(cage.face_ids()[*f])).chain(points).collect()
    }
}
