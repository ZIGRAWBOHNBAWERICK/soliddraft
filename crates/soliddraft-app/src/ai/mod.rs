//! The AI a person connects: which services are connected, trying a key, choosing the one in
//! use and its model, and letting outside agents use the open app.
//!
//! [`Ai`] is the state behind Preferences, AI ([`page`]) and the assistant panel's picker
//! ([`picker`]). A change goes into effect at once: a key that works is kept on this device,
//! the choice is saved, and the assistant goes on with it. No key is ever part of the state;
//! the page sees only its last characters.

pub mod agents;
pub mod page;
pub mod picker;

use crate::chat::ChatState;
use crate::state::{AppState, NoteKind};
use soliddraft_assistant::choice::{Access, Fixed, Given};
use soliddraft_assistant::connect::{self, Found, Why};
use soliddraft_assistant::key::{self, ApiKey, KeySource};
/// For the web app's start, which does not know the assistant's own crate.
pub use soliddraft_assistant::live::allow as allow_services;
use soliddraft_assistant::service::{Place, host, in_the_open, tidy_address};
use soliddraft_assistant::stop::Stop;
use soliddraft_assistant::{AssistantSettings, Model, ProviderKind, http};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Wakes the interface from another thread.
type Wake = Option<Arc<dyn Fn() + Send + Sync>>;

/// Something to do about the AI, from the page or the picker.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Try a key, and connect the service when it is good. `Other` has an address, and may
    /// need no key.
    Connect {
        kind: ProviderKind,
        key: Option<ApiKey>,
        address: String,
    },
    /// Stop trying a key. It is not kept.
    Cancel(ProviderKind),
    /// Ask a connected service again, its model included.
    Check(ProviderKind),
    /// Read a connected service's models.
    Look(ProviderKind),
    Disconnect(ProviderKind),
    /// Make a connected service the one in use.
    Use(ProviderKind),
    /// Use a service with this model.
    Model(ProviderKind, Model),
    /// Let agents on this computer use the open app, or stop.
    Agents(bool),
    /// Open Preferences, AI.
    Open,
}

/// How a service stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Standing {
    /// Nothing to say beyond whether it is connected.
    #[default]
    Quiet,
    /// A key is being tried.
    Checking,
    /// What is wrong, and what to do.
    Trouble(String),
}

/// One service, as the page shows it.
#[derive(Clone, Debug, Default)]
pub struct Card {
    /// Where its key comes from and the key's last characters, when it is connected.
    pub access: Option<(KeySource, String)>,
    /// Where it goes in place of the service's own address, when the environment says so.
    pub at: Option<String>,
    /// What to know about its address.
    pub warning: Option<&'static str>,
    pub standing: Standing,
    /// The models its key opens. `None` until the service has answered; empty when it lists none.
    pub models: Option<Arc<[Model]>>,
}

impl Card {
    pub fn connected(&self) -> bool {
        self.access.is_some()
    }
}

/// What a service said, on its way to the interface. A key it was tried with comes along: it is
/// used, and kept, only once the interface takes it.
struct Reply {
    found: Result<Found, String>,
    why: Why,
    key: Option<ApiKey>,
}

/// A service that has been asked and has not answered.
struct Asking {
    kind: ProviderKind,
    reply: Receiver<Reply>,
    stop: Stop,
}

/// Said on the card of a service on the network that takes its key unencrypted.
const NEAR: &str = "This address isn't encrypted, so others on your network could read the key.";

/// The AI a site lends its visitors.
fn site() -> Option<(String, String)> {
    #[cfg(target_arch = "wasm32")]
    return crate::web::assistant().map(|p| (p.name(), p.model()));
    #[cfg(not(target_arch = "wasm32"))]
    None
}

/// The connected services and the agents.
#[derive(Default)]
pub struct Ai {
    pub settings: AssistantSettings,
    pub cards: BTreeMap<ProviderKind, Card>,
    /// The service whose AI the site lends its visitors, and its model.
    pub site: Option<(String, String)>,
    /// Why agents can't connect although they may.
    pub agents_trouble: Option<String>,
    /// The port asked for when the app was started, which lets agents in for this run.
    pub one_run: Option<u16>,
    /// What the environment decides in place of the person.
    pub fixed: Fixed,
    in_use: Option<ProviderKind>,
    asking: Vec<Asking>,
    /// Keys on their way to the device, and what it says.
    keeping: Vec<(ProviderKind, Receiver<Result<(), String>>)>,
    /// The assistant takes up what a list said about its model once it has answered.
    refresh: bool,
    looked: bool,
}

impl Ai {
    /// The AI as the settings have it.
    pub fn load() -> Self {
        Self { settings: crate::settings::assistant(), site: site(), fixed: Fixed::read(), ..Self::default() }
    }

    /// Reads which services have a key.
    pub fn look(&mut self) {
        self.looked = true;
        for kind in ProviderKind::ALL {
            let access = self.settings.access(kind);
            let keeping = self.keeping.iter().any(|(k, _)| *k == kind);
            let card = self.cards.entry(kind).or_default();
            card.warning = None;
            card.at = None;
            card.access = access.map(|Access { key, source, address }| {
                if kind != ProviderKind::Other && !address.is_empty() {
                    card.at = Some(host(&address));
                }
                if key.is_some() && in_the_open(&address) == Some(Place::Near) {
                    card.warning = Some(NEAR);
                }
                let tail = key.map(|k| k.masked()).unwrap_or_default();
                // One that is on its way to the device counts as there.
                let there = source == KeySource::Session && keeping;
                (if there { KeySource::Device } else { source }, tail)
            });
        }
        self.in_use = self.choose();
    }

    /// The service in use.
    pub fn in_use(&self) -> Option<ProviderKind> {
        self.in_use
    }

    /// Works out the service in use. This reads the keychain, so it runs when something
    /// changed and not in every frame.
    fn choose(&self) -> Option<ProviderKind> {
        if self.settings.provider == Some(ProviderKind::Site) && self.site.is_some() {
            return Some(ProviderKind::Site);
        }
        match soliddraft_assistant::choice::choose(&self.settings) {
            Ok(choice) => Some(choice.kind),
            Err(_) => self.site.as_ref().map(|_| ProviderKind::Site),
        }
    }

    /// Every service that is connected, in the page's order.
    pub fn connected(&self) -> Vec<ProviderKind> {
        ProviderKind::ALL.into_iter().filter(|k| self.cards.get(k).is_some_and(Card::connected)).collect()
    }

    fn card(&mut self, kind: ProviderKind) -> &mut Card {
        self.cards.entry(kind).or_default()
    }

    /// Asks a connected service.
    fn ask_again(&mut self, kind: ProviderKind, why: Why, wake: Wake) {
        if let Some(access) = self.settings.access(kind) {
            self.ask(kind, access.key, access.address, why, wake);
        }
    }

    fn ask(&mut self, kind: ProviderKind, key: Option<ApiKey>, address: String, why: Why, wake: Wake) {
        let wanted = self.settings.models.get(&kind).cloned();
        let (tx, reply) = channel();
        let stop = Stop::default();
        self.stop_asking(kind);
        self.asking.push(Asking { kind, reply, stop: stop.clone() });
        self.card(kind).standing = Standing::Checking;
        http::run(move || async move {
            let asked = connect::connect(kind, key.clone(), &address, wanted, why);
            let Some(found) = stop.or(asked).await else { return };
            let _ = tx.send(Reply { found, why, key });
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    /// Stops asking a service. What it would have said is not heard.
    fn stop_asking(&mut self, kind: ProviderKind) {
        self.asking.retain(|asking| {
            if asking.kind == kind {
                asking.stop.stop();
            }
            asking.kind != kind
        });
    }

    /// Uses an accepted key from now on, and keeps it on the device beside the interface, since
    /// a keychain may ask the person to unlock it first.
    fn keep(&mut self, kind: ProviderKind, key: &ApiKey, wake: Wake) {
        key::accept(kind, key);
        let (tx, kept) = channel();
        self.keeping.retain(|(k, _)| *k != kind);
        self.keeping.push((kind, kept));
        http::run(move || async move {
            let _ = tx.send(key::settle(kind));
            if let Some(wake) = wake {
                wake();
            }
        });
    }
}

impl AppState {
    /// Does what the page or the picker asked.
    pub fn ai(&mut self, act: Act) {
        let wake = self.chat.waker();
        match act {
            Act::Connect { kind, key, address } => {
                // A key pasted on a service's own card goes to that service.
                let other = kind == ProviderKind::Other;
                let address = if other { tidy_address(&address) } else { String::new() };
                let odd = key.as_ref().and_then(|k| connect::at_a_glance(kind, k.expose()));
                let odd = odd.or_else(|| (other && address.is_empty()).then(|| "Type the address first.".to_owned()));
                let odd = odd.or_else(|| key.as_ref().and_then(|_| connect::unsafe_address(&address)));
                match odd {
                    Some(said) => self.ai.card(kind).standing = Standing::Trouble(said),
                    None => self.ai.ask(kind, key, address, Why::Connect, wake),
                }
            }
            Act::Cancel(kind) => {
                self.ai.stop_asking(kind);
                self.ai.card(kind).standing = Standing::Quiet;
            }
            Act::Check(kind) => self.ai.ask_again(kind, Why::Check, wake),
            Act::Look(kind) => self.ai.ask_again(kind, Why::Look, wake),
            Act::Disconnect(kind) => self.ai_disconnect(kind),
            Act::Use(kind) => {
                self.ai.settings.provider = Some(kind);
                self.ai_changed(kind, self.ai.in_use);
            }
            Act::Model(kind, mut model) => {
                model.created = 0;
                self.ai.settings.models.insert(kind, model);
                self.ai.settings.provider = Some(kind);
                self.ai.card(kind).standing = Standing::Quiet;
                self.ai_changed(kind, self.ai.in_use);
            }
            Act::Agents(on) => {
                self.ai.settings.agents = on;
                self.save_ai();
                self.let_agents(on);
            }
            Act::Open => self.push(crate::state::AppAction::ShowProviderSettings),
        }
    }

    fn ai_disconnect(&mut self, kind: ProviderKind) {
        let before = self.ai.in_use;
        self.ai.stop_asking(kind);
        self.ai.keeping.retain(|(k, _)| *k != kind);
        let forgotten = key::forget(kind);
        let settings = &mut self.ai.settings;
        // A key the environment gives can't be deleted from here; the service is left out.
        settings.own.insert(kind, Given::Card);
        settings.models.remove(&kind);
        if kind == ProviderKind::Other {
            settings.address.clear();
            settings.keyless = false;
        }
        if settings.provider == Some(kind) {
            settings.provider = None;
        }
        *self.ai.card(kind) = Card::default();
        self.ai.look();
        if let Err(why) = forgotten {
            let said = format!("This device didn't delete the key: {why}");
            self.ai.card(kind).standing = Standing::Trouble(said);
        }
        self.ai_changed(kind, before);
    }

    fn save_ai(&mut self) {
        if let Err(why) = crate::settings::save_assistant(&self.ai.settings) {
            self.note(format!("The AI choice was not saved: {why}"), NoteKind::Error);
        }
    }

    /// Saves what the person changed about `kind`, and lets the assistant go on with it.
    /// `before` was in use until then. A change to another service disturbs nothing.
    fn ai_changed(&mut self, kind: ProviderKind, before: Option<ProviderKind>) {
        self.save_ai();
        self.ai.in_use = self.ai.choose();
        if self.ai.in_use == before && before != Some(kind) {
            return;
        }
        // An answer still on its way was for the old one.
        self.stop_chat();
        self.relink_ai();
    }

    fn relink_ai(&mut self) {
        self.ai.refresh = false;
        let fresh = ChatState::from_settings(&self.ai.settings);
        self.chat.relink(fresh);
    }

    /// Asks every connected service what its key opens, when the page opens.
    pub fn ai_opened(&mut self) {
        self.ai.look();
        for kind in self.ai.connected() {
            if self.ai.cards[&kind].models.is_none() && self.ai.cards[&kind].standing != Standing::Checking {
                let wake = self.chat.waker();
                self.ai.ask_again(kind, Why::Look, wake);
            }
        }
    }

    /// Takes what the services said since the last frame.
    pub fn poll_ai(&mut self) {
        let mut said = Vec::new();
        self.ai.asking.retain(|asking| match asking.reply.try_recv() {
            Ok(reply) => {
                said.push((asking.kind, reply));
                false
            }
            Err(e) => e == TryRecvError::Empty,
        });
        for (kind, reply) in said {
            self.ai_reply(kind, reply);
        }
        let mut settled = Vec::new();
        self.ai.keeping.retain(|(kind, kept)| match kept.try_recv() {
            Ok(kept) => {
                settled.push((*kind, kept));
                false
            }
            Err(e) => e == TryRecvError::Empty,
        });
        for (kind, kept) in settled {
            self.ai.look();
            // Whatever is wrong with the account matters more.
            if let Err(why) = kept
                && self.ai.card(kind).standing == Standing::Quiet
            {
                let until = if cfg!(target_arch = "wasm32") { "you close this page" } else { "you close SolidDraft" };
                let said = format!("Connected until {until}. This device didn't keep the key: {why}.");
                self.ai.card(kind).standing = Standing::Trouble(said);
            }
        }
        if self.ai.refresh && !self.chat.busy() {
            self.relink_ai();
        }
    }

    fn ai_reply(&mut self, kind: ProviderKind, Reply { found, why, key }: Reply) {
        let found = match found {
            Ok(found) => found,
            Err(said) => {
                self.ai.card(kind).standing = Standing::Trouble(said);
                return;
            }
        };
        let in_use = self.ai.in_use;
        let settings = &mut self.ai.settings;
        let before = settings.clone();
        if let Some(mut model) = found.model {
            model.created = 0;
            // The list says what the model takes, which an id alone does not.
            settings.models.insert(kind, model);
        }
        if why == Why::Connect {
            // From now on the key that was just tried is the one used, whatever others there are.
            settings.own.insert(kind, Given::Card);
            if kind == ProviderKind::Other {
                settings.address = found.address;
                settings.keyless = key.is_none();
            }
            // The first service connected is the one in use; another waits to be chosen. A
            // site's own AI is in use only until then, unless the person chose it.
            let used = in_use.filter(|k| *k != ProviderKind::Site || settings.provider == Some(*k));
            if settings.provider.is_none() || used.is_none() {
                settings.provider = Some(used.unwrap_or(kind));
            }
            if let Some(key) = &key {
                let wake = self.chat.waker();
                self.ai.keep(kind, key, wake);
            }
        }
        self.ai.card(kind).models = Some(found.models.into());
        self.ai.card(kind).standing = found.trouble.map_or(Standing::Quiet, Standing::Trouble);
        self.ai.look();
        if why == Why::Connect {
            self.ai_changed(kind, in_use);
            return;
        }
        if self.ai.settings != before {
            self.save_ai();
        }
        // Nobody asked for a change, so an answer that is running ends first.
        let model = self.ai.settings.models.get(&kind) != before.models.get(&kind);
        self.ai.refresh |= self.ai.in_use == Some(kind) && self.chat.connected_to(kind) && model;
    }

    /// Whether the services' keys have been read, for the panel's picker.
    pub(crate) fn ai_ready(&mut self) {
        if !self.ai.looked {
            self.ai.look();
        }
    }
}
