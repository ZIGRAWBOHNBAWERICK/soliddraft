//! Plastic part tools in the app: the parting plane, ribs, bosses, lips and snap hooks, and the
//! draft check. What they build and check is [`soliddraft_model::plastic`]'s; this module
//! holds the commands for scripts and agents, the forms and the check's window.

pub mod check;
pub mod form;
pub mod registry;
pub mod tools;

use serde::{Deserialize, Serialize};
use soliddraft_model::FeatureKind as ModelKind;
use soliddraft_model::plastic::{
    BossFeature, LipFeature, PartingFeature, PlasticStart, RibFeature, RibThickness, SnapFeature,
};

use crate::document::fmt_mm;
use crate::icons::Icon;

/// A feature that stands on the parting plane or a face square to its pull.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Plastic {
    Rib(RibFeature),
    Boss(BossFeature),
    Lip(LipFeature),
    Snap(SnapFeature),
}

/// Which of them, before there is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlasticKind {
    Rib,
    Boss,
    Lip,
    Snap,
}

impl PlasticKind {
    /// The command, in the ribbon and for agents.
    pub fn command(self) -> &'static str {
        match self {
            PlasticKind::Rib => "rib",
            PlasticKind::Boss => "boss",
            PlasticKind::Lip => "lip",
            PlasticKind::Snap => "snap_hook",
        }
    }

    /// The kind in lower case.
    pub fn noun(self) -> &'static str {
        match self {
            PlasticKind::Rib => "rib",
            PlasticKind::Boss => "boss",
            PlasticKind::Lip => "lip",
            PlasticKind::Snap => "snap hook",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PlasticKind::Rib => "Rib",
            PlasticKind::Boss => "Boss",
            PlasticKind::Lip => "Lip",
            PlasticKind::Snap => "Snap hook",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            PlasticKind::Rib => Icon::Rib,
            PlasticKind::Boss => Icon::Boss,
            PlasticKind::Lip => Icon::Lip,
            PlasticKind::Snap => Icon::SnapHook,
        }
    }
}

impl Plastic {
    pub fn kind(&self) -> PlasticKind {
        match self {
            Plastic::Rib(_) => PlasticKind::Rib,
            Plastic::Boss(_) => PlasticKind::Boss,
            Plastic::Lip(_) => PlasticKind::Lip,
            Plastic::Snap(_) => PlasticKind::Snap,
        }
    }

    pub fn to_model(&self) -> ModelKind {
        match self {
            Plastic::Rib(r) => ModelKind::Rib(r.clone()),
            Plastic::Boss(b) => ModelKind::Boss(b.clone()),
            Plastic::Lip(l) => ModelKind::Lip(l.clone()),
            Plastic::Snap(s) => ModelKind::Snap(s.clone()),
        }
    }

    pub fn of(kind: &ModelKind) -> Option<Plastic> {
        Some(match kind {
            ModelKind::Rib(r) => Plastic::Rib(r.clone()),
            ModelKind::Boss(b) => Plastic::Boss(b.clone()),
            ModelKind::Lip(l) => Plastic::Lip(l.clone()),
            ModelKind::Snap(s) => Plastic::Snap(s.clone()),
            _ => return None,
        })
    }

    /// Why it cannot be built as it stands, for people.
    pub fn problem(&self) -> Option<String> {
        match self {
            Plastic::Rib(r) => r.problem(),
            Plastic::Boss(b) => b.problem(),
            Plastic::Lip(l) => l.problem(),
            Plastic::Snap(s) => s.problem(),
        }
    }

    pub fn draft_mut(&mut self) -> &mut Option<f64> {
        match self {
            Plastic::Rib(r) => &mut r.draft_deg,
            Plastic::Boss(b) => &mut b.draft_deg,
            Plastic::Lip(l) => &mut l.draft_deg,
            Plastic::Snap(s) => &mut s.draft_deg,
        }
    }

    /// Where it stands, unless it follows a face as a lip does.
    pub fn start(&self) -> Option<&PlasticStart> {
        match self {
            Plastic::Rib(r) => Some(&r.start),
            Plastic::Boss(b) => Some(&b.start),
            Plastic::Lip(_) => None,
            Plastic::Snap(s) => Some(&s.start),
        }
    }

    /// The face it stands on, if it stands on one.
    pub fn face(&self) -> Option<&soliddraft_model::FaceRef> {
        match self {
            Plastic::Rib(r) => r.start.face(),
            Plastic::Boss(b) => b.start.face(),
            Plastic::Lip(l) => Some(&l.face),
            Plastic::Snap(s) => s.start.face(),
        }
    }

    /// Builds it from this parting plane.
    pub fn set_parting(&mut self, parting: soliddraft_model::FeatureId) {
        match self {
            Plastic::Rib(r) => r.parting = parting,
            Plastic::Boss(b) => b.parting = parting,
            Plastic::Lip(l) => l.parting = parting,
            Plastic::Snap(s) => s.parting = parting,
        }
    }

    /// Stands it on another face.
    pub fn set_face(&mut self, face: soliddraft_model::FaceRef) {
        match self {
            Plastic::Rib(r) => r.start = PlasticStart::Face { face },
            Plastic::Boss(b) => b.start = PlasticStart::Face { face },
            Plastic::Lip(l) => l.face = face,
            Plastic::Snap(s) => s.start = PlasticStart::Face { face },
        }
    }

    /// Its size in a line, for the tree.
    pub fn summary(&self) -> String {
        let own = |draft: Option<f64>| draft.map(|d| format!(" · {}° draft", fmt_mm(d))).unwrap_or_default();
        let count = |n: usize| if n == 1 { String::new() } else { format!("{n} × ") };
        match self {
            Plastic::Rib(r) => {
                let thick = match r.thickness {
                    RibThickness::Wall { percent } => format!("{}% of the wall", fmt_mm(percent)),
                    RibThickness::Length { thickness } => format!("{} mm", fmt_mm(thickness)),
                };
                format!("{thick}, {} mm high{}", fmt_mm(r.height), own(r.draft_deg))
            }
            Plastic::Boss(b) => {
                let hole = b.hole.map(|h| format!(", hole Ø{} × {}", fmt_mm(h.diameter), fmt_mm(h.depth)));
                let post = format!("Ø{} × {} mm", fmt_mm(b.diameter), fmt_mm(b.height));
                format!("{}{post}{}{}", count(b.points.len()), hole.unwrap_or_default(), own(b.draft_deg))
            }
            Plastic::Lip(l) => {
                let size = format!("{} × {} mm", fmt_mm(l.width), fmt_mm(l.height));
                format!("{}{size}{}", if l.groove { "Groove for " } else { "" }, own(l.draft_deg))
            }
            Plastic::Snap(s) => {
                let size = format!("{} mm long, {} mm catch", fmt_mm(s.length), fmt_mm(s.catch));
                let what = if s.window { "windows for " } else { "" };
                format!("{}{what}{size}{}", count(s.places.len()), own(s.draft_deg))
            }
        }
    }
}

/// A parting plane's numbers in a line, for the tree.
pub fn parting_summary(p: &PartingFeature) -> String {
    format!("{}° draft, {} mm wall", fmt_mm(p.draft_deg), fmt_mm(p.wall))
}
