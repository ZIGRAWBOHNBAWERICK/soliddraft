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
use soliddraft_assistant::connect::{self, Found};
use soliddraft_assistant::key::{self, ApiKey, KeySource};
use soliddraft_assistant::service::tidy_address;
use soliddraft_assistant::{AssistantSettings, Model, ProviderKind, http};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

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
    pub standing: Standing,
    /// The models its key opens, once the service has been asked.
    pub models: Arc<[Model]>,
}

impl Card {
    pub fn connected(&self) -> bool {
        self.access.is_some()
    }
}

/// Why a service is asked.
#[derive(Clone, Copy, PartialEq)]
enum Why {
    /// A new key: keep it when it is good.
    Connect,
    /// The person asked to try again.
    Check,
    /// The page or the picker opened. The model itself is not asked, since that can cost.
    Look,
}

/// What a service said, on its way to the interface.
struct Reply {
    found: Result<Found, String>,
    /// What to save when it is good: the address and whether the device kept the key.
    connecting: Option<(String, Result<(), String>)>,
}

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
    /// Asks no service anything until a person connects one: `--no-assistant`, and tests,
    /// which must not spend a key they find on the machine.
    pub quiet: bool,
    in_use: Option<ProviderKind>,
    replies: Vec<(ProviderKind, Receiver<Reply>)>,
    looked: bool,
}

impl Ai {
    /// The AI as the settings have it.
    pub fn load() -> Self {
        Self { settings: crate::settings::assistant(), site: site(), ..Self::default() }
    }

    /// Reads which services have a key.
    pub fn look(&mut self) {
        self.looked = true;
        for kind in ProviderKind::ALL {
            let access = self.settings.access(kind);
            let card = self.cards.entry(kind).or_default();
            card.access = access.map(|a| (a.source, a.key.map(|k| k.masked()).unwrap_or_default()));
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
    fn ask_again(&mut self, kind: ProviderKind, why: Why, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Some(access) = self.settings.access(kind) {
            let address = self.settings.address.clone();
            self.ask(kind, access.key, address, why, wake);
        }
    }

    fn ask(
        &mut self,
        kind: ProviderKind,
        key: Option<ApiKey>,
        address: String,
        why: Why,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        let wanted = self.settings.models.get(&kind).cloned();
        let (tx, rx) = channel();
        self.replies.retain(|(k, _)| *k != kind);
        self.replies.push((kind, rx));
        self.card(kind).standing = Standing::Checking;
        http::run(move || async move {
            let found = connect::connect(kind, key.clone(), &address, wanted, why != Why::Look).await;
            let connecting = (why == Why::Connect && found.is_ok()).then(|| {
                let kept = key.map_or(Ok(()), |key| key::keep(kind, &key));
                (address, kept)
            });
            let _ = tx.send(Reply { found, connecting });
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
                let address = tidy_address(&address);
                let odd = key.as_ref().and_then(|k| connect::at_a_glance(kind, k.expose()));
                let odd = odd.or_else(|| {
                    (kind == ProviderKind::Other && address.is_empty()).then(|| "Type the address first.".to_owned())
                });
                match odd {
                    Some(said) => self.ai.card(kind).standing = Standing::Trouble(said),
                    None => self.ai.ask(kind, key, address, Why::Connect, wake),
                }
            }
            Act::Check(kind) => self.ai.ask_again(kind, Why::Check, wake),
            Act::Look(kind) => self.ai.ask_again(kind, Why::Look, wake),
            Act::Disconnect(kind) => self.ai_disconnect(kind),
            Act::Use(kind) => {
                self.ai.settings.provider = Some(kind);
                self.ai_changed();
            }
            Act::Model(kind, mut model) => {
                model.created = 0;
                self.ai.settings.models.insert(kind, model);
                self.ai.settings.provider = Some(kind);
                self.ai.card(kind).standing = Standing::Quiet;
                self.ai_changed();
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
        self.ai.replies.retain(|(k, _)| *k != kind);
        let forgotten = key::forget(kind);
        let settings = &mut self.ai.settings;
        // A key the environment gives can't be deleted from here; the service is left out.
        settings.off.insert(kind);
        settings.models.remove(&kind);
        if kind == ProviderKind::Other {
            settings.address.clear();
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
        self.ai_changed();
    }

    fn save_ai(&mut self) {
        if let Err(why) = crate::settings::save_assistant(&self.ai.settings) {
            self.note(format!("The AI choice was not saved: {why}"), NoteKind::Error);
        }
    }

    /// Saves the choice and lets the assistant go on with it.
    fn ai_changed(&mut self) {
        self.save_ai();
        // An answer still on its way was for the old one.
        self.stop_chat();
        self.ai.in_use = self.ai.choose();
        let fresh = ChatState::from_settings(&self.ai.settings);
        self.chat.relink(fresh);
    }

    /// Asks every connected service what its key opens, when the page opens.
    pub fn ai_opened(&mut self) {
        self.ai.look();
        if self.ai.quiet {
            return;
        }
        for kind in self.ai.connected() {
            if self.ai.cards[&kind].models.is_empty() && self.ai.cards[&kind].standing != Standing::Checking {
                let wake = self.chat.waker();
                self.ai.ask_again(kind, Why::Look, wake);
            }
        }
    }

    /// Takes what the services said since the last frame.
    pub fn poll_ai(&mut self) {
        let mut arrived = Vec::new();
        self.ai.replies.retain(|(kind, rx)| match rx.try_recv() {
            Ok(reply) => {
                arrived.push((*kind, reply));
                false
            }
            Err(e) => e == TryRecvError::Empty,
        });
        for (kind, reply) in arrived {
            self.ai_reply(kind, reply);
        }
    }

    fn ai_reply(&mut self, kind: ProviderKind, Reply { found, connecting }: Reply) {
        let found = match found {
            Ok(found) => found,
            Err(said) => {
                self.ai.card(kind).standing = Standing::Trouble(said);
                return;
            }
        };
        let mut said = found.trouble;
        let settings = &mut self.ai.settings;
        let before = settings.clone();
        if let Some(mut model) = found.model {
            model.created = 0;
            // The list says what the model takes, which an id alone does not.
            settings.models.insert(kind, model);
        }
        if let Some((address, kept)) = connecting {
            settings.off.remove(&kind);
            if kind == ProviderKind::Other {
                settings.address = address;
            }
            if let Err(why) = kept {
                let until = if cfg!(target_arch = "wasm32") { "you close this page" } else { "you close SolidDraft" };
                said =
                    said.or_else(|| Some(format!("Connected until {until}. This device didn't keep the key: {why}.")));
            }
            // The first service connected is the one in use; another waits to be chosen.
            if settings.provider.is_none() || settings.provider == Some(kind) {
                settings.provider = Some(kind);
            }
        }
        self.ai.card(kind).models = found.models.into();
        self.ai.card(kind).standing = said.map_or(Standing::Quiet, Standing::Trouble);
        self.ai.look();
        if self.ai.settings != before || !self.chat.connected_to(kind) && self.ai.in_use() == Some(kind) {
            self.ai_changed();
        }
    }

    /// Whether the services' keys have been read, for the panel's picker.
    pub(crate) fn ai_ready(&mut self) {
        if !self.ai.looked {
            self.ai.look();
        }
    }
}
