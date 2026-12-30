//! Preferences, AI: a card for each service and a line for each agent.

use super::agents::{AGENTS, Light, Lights};
use super::{Act, Ai, Card, Standing};
use crate::icons::{self, Icon};
use crate::preferences::{Change, Preferences};
use crate::theme;
use egui::{Align, Align2, Button, Color32, CornerRadius, Key, Layout, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use soliddraft_assistant::choice::Fixed;
use soliddraft_assistant::key::{ApiKey, KeySource};
use soliddraft_assistant::{Model, ProviderKind};
use std::collections::BTreeMap;

/// The page's controls, for search: id and label.
pub(crate) const CONTROLS: [(&str, &str); 8] = [
    ("anthropic", "Connect Claude: Anthropic API key"),
    ("openai", "Connect ChatGPT: OpenAI API key"),
    ("gemini", "Connect Gemini: Google API key"),
    ("opencode", "Connect OpenCode Go and Zen: API key"),
    ("openrouter", "Connect OpenRouter: API key"),
    ("other", "Connect another AI service, Ollama or LM Studio"),
    ("model", "AI model the assistant uses"),
    ("agents", "Use your own agent: Claude Code, Codex, Gemini CLI, OpenCode, Cursor, Claude Desktop"),
];

/// Programs that run models on the person's own computer, and where they answer.
const LOCAL: [(&str, &str); 2] = [("Ollama", "http://localhost:11434/v1"), ("LM Studio", "http://localhost:1234/v1")];

/// What the page shows, and what is being typed on it.
#[derive(Default)]
pub struct Page {
    cards: BTreeMap<ProviderKind, Card>,
    models: BTreeMap<ProviderKind, Model>,
    in_use: Option<ProviderKind>,
    site: Option<(String, String)>,
    /// Whether agents may come in now: because the person said so, or for this run.
    agents: bool,
    agents_trouble: Option<String>,
    /// The port of a run that was started to let agents in.
    one_run: Option<u16>,
    /// What the environment decides in place of the person.
    fixed: Fixed,
    lights: Lights,
    /// The card that is open for its key.
    open: Option<ProviderKind>,
    key: String,
    address: String,
    /// The key field takes the keyboard when a card opens.
    focus: bool,
    /// What is typed in the open list of models.
    typed: String,
    copied: Option<(&'static str, f64)>,
    /// The page scrolls to the agents.
    jump: bool,
}

impl Page {
    /// Brings the page up to date with the app.
    pub fn follow(&mut self, ai: &Ai, lights: Lights, serving: bool) {
        let connected = |cards: &BTreeMap<_, Card>, k| cards.get(&k).is_some_and(Card::connected);
        // A card that has just connected closes.
        if let Some(open) = self.open
            && connected(&ai.cards, open)
            && !connected(&self.cards, open)
        {
            self.open = None;
            self.key.clear();
        }
        self.cards.clone_from(&ai.cards);
        self.models.clone_from(&ai.settings.models);
        self.in_use = ai.in_use();
        self.site.clone_from(&ai.site);
        self.agents = ai.settings.agents || serving;
        self.one_run = ai.one_run.filter(|_| serving && !ai.settings.agents);
        self.fixed.clone_from(&ai.fixed);
        if let (Some(kind), Some(id)) = (self.in_use, &ai.fixed.model) {
            self.models.insert(kind, Model::known(kind, id));
        }
        self.agents_trouble.clone_from(&ai.agents_trouble);
        self.lights = lights;
    }
}

/// Where a control was drawn, for browser checks.
fn drawn(name: String, response: &egui::Response) {
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(name, response.rect);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (name, response);
}

pub(crate) fn show(p: &mut Preferences, ui: &mut Ui) {
    let lit = p.highlight.clone();
    let mut acts = Vec::new();
    // Room for the scroll bar beside the cards.
    ui.set_max_width(ui.available_width() - 10.0);
    ui.heading("AI");
    ui.add_space(2.0);
    muted(ui, "Connect an AI with a key from its website. The assistant uses the one you choose here.");
    let page = &mut p.ai;
    // The agents are below the fold.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        muted(ui, "Already use Claude Code, Codex or Cursor?");
        let jump = ui.link(RichText::new("Use your own agent ↓").size(theme::text::LABEL));
        drawn("Use your own agent".into(), &jump);
        page.jump |= jump.clicked();
    });
    ui.add_space(8.0);
    let free = !page.fixed.service;
    if let Some(said) = page.fixed.says() {
        ui.horizontal(|ui| trouble(ui, &said));
        ui.add_space(6.0);
    }
    if let Some((name, model)) = page.site.clone() {
        site_card(ui, page.in_use == Some(ProviderKind::Site), free, &name, &model, &mut acts);
    }
    for kind in ProviderKind::ALL {
        let lit = lit.as_deref() == Some(kind.id());
        service_card(ui, page, kind, lit, &mut acts);
        ui.add_space(6.0);
    }
    muted(
        ui,
        if cfg!(target_arch = "wasm32") {
            "Each key goes straight to its own service, never to this site's server."
        } else {
            "Your keys stay in this computer's keychain. Each goes only to its own service."
        },
    );
    ui.add_space(14.0);
    agents(ui, page, lit.as_deref() == Some("agents"), &mut acts);
    p.changes_of(acts.into_iter().map(Change::Ai));
}

fn muted(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(theme::text::LABEL).color(theme::muted())).wrap());
}

/// Text at the left of a column of its own, so what follows lines up from row to row.
fn column(ui: &mut Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(vec2(width, 24.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(width);
        ui.label(text);
    });
}

fn frame(lit: bool, chosen: bool) -> egui::Frame {
    let line = if lit || chosen { theme::accent() } else { theme::line() };
    egui::Frame::new()
        .fill(theme::panel())
        .stroke(Stroke::new(if lit { 2.0 } else { 1.0 }, line))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 9))
}

/// A service's mark on a tile. The marks are SolidDraft's own drawings, since most of the
/// services keep their logos for uses they have agreed to.
fn tile(ui: &mut Ui, kind: ProviderKind, connected: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    let (fill, ink) =
        if connected { (theme::accent_soft(), theme::selection_ink()) } else { (theme::chip(), theme::ink()) };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(7), fill, Stroke::new(1.0, theme::line_faint()), StrokeKind::Inside);
    let line = Stroke::new(1.7, ink);
    let at = |x: f32, y: f32| rect.center() + vec2(x, y);
    let arc = |radius: f32, from: f32, to: f32| {
        let point = |i: i32| {
            let angle = (from + (to - from) * i as f32 / 24.0).to_radians();
            at(radius * angle.cos(), radius * angle.sin())
        };
        painter.line((0..=24).map(point).collect(), line);
    };
    match kind {
        // An open C around a point.
        ProviderKind::Anthropic => {
            arc(7.5, 45.0, 315.0);
            painter.circle_filled(rect.center(), 2.3, ink);
        }
        // A speech bubble.
        ProviderKind::OpenAi => {
            let bubble = [(-8.0, -7.0), (8.0, -7.0), (8.0, 4.0), (-1.0, 4.0), (-5.0, 8.0), (-5.0, 4.0), (-8.0, 4.0)];
            painter.add(egui::Shape::closed_line(bubble.map(|(x, y)| at(x, y)).to_vec(), line));
            painter.line_segment([at(-4.0, -3.0), at(4.0, -3.0)], line);
            painter.line_segment([at(-4.0, 0.5), at(1.0, 0.5)], line);
        }
        // Twins.
        ProviderKind::Gemini => {
            painter.circle_stroke(at(-3.2, 0.0), 5.6, line);
            painter.circle_stroke(at(3.2, 0.0), 5.6, line);
        }
        // The brackets of code.
        ProviderKind::OpenCode => {
            for side in [-1.0, 1.0] {
                painter.line([(3.5, -6.5), (9.0, 0.0), (3.5, 6.5)].map(|(x, y)| at(side * x, y)).to_vec(), line);
            }
        }
        // One way in, three ways out.
        ProviderKind::OpenRouter => {
            for y in [-6.5, 0.0, 6.5] {
                painter.line_segment([at(-6.0, 0.0), at(6.0, y)], line);
                painter.circle_filled(at(6.5, y), 2.2, ink);
            }
            painter.circle_filled(at(-6.5, 0.0), 2.8, ink);
        }
        // A computer.
        ProviderKind::Other => {
            let screen = egui::Rect::from_min_max(at(-8.0, -7.0), at(8.0, 3.5));
            painter.rect_stroke(screen, CornerRadius::same(2), line, StrokeKind::Middle);
            painter.line_segment([at(0.0, 3.5), at(0.0, 7.5)], line);
            painter.line_segment([at(-4.5, 7.5), at(4.5, 7.5)], line);
        }
        // A globe.
        ProviderKind::Site => {
            painter.circle_stroke(rect.center(), 7.5, line);
            painter.line_segment([at(-7.5, 0.0), at(7.5, 0.0)], line);
            painter.line_segment([at(0.0, -7.5), at(0.0, 7.5)], line);
        }
    }
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 14.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// What a service is, for someone who has not connected it.
fn about(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Anthropic => "From Anthropic",
        ProviderKind::OpenAi => "From OpenAI",
        ProviderKind::Gemini => "From Google",
        ProviderKind::OpenCode if cfg!(target_arch = "wasm32") => {
            "OpenCode doesn't answer web pages. Use it in the desktop app."
        }
        ProviderKind::OpenCode => "Go and Zen: many models with one key",
        ProviderKind::OpenRouter => "Hundreds of models with one key",
        ProviderKind::Other => "Another service, or a model on your own computer",
        ProviderKind::Site => "",
    }
}

fn site_card(ui: &mut Ui, chosen: bool, free: bool, name: &str, model: &str, acts: &mut Vec<Act>) {
    frame(false, chosen).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            tile(ui, ProviderKind::Site, true);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(ProviderKind::Site.label()).font(theme::font_semibold(theme::text::HEADING)));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    dot(ui, theme::ok());
                    muted(ui, &format!("Ready to use · {name} {model}, provided by this site"));
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                use_button(ui, ProviderKind::Site, chosen, free, acts);
            });
        });
    });
    ui.add_space(6.0);
}

/// Says that a service is in use, or puts it in use when the person is `free` to choose.
fn use_button(ui: &mut Ui, kind: ProviderKind, chosen: bool, free: bool, acts: &mut Vec<Act>) {
    if chosen {
        let (rect, pill) = ui.allocate_exact_size(vec2(62.0, 26.0), Sense::hover());
        pill.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{kind} is in use")));
        ui.painter().rect_filled(rect, CornerRadius::same(13), theme::accent());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "In use",
            theme::font_medium(theme::text::LABEL),
            theme::on_accent(),
        );
        return;
    }
    let button = ui.add_enabled(free, Button::new("Use this one"));
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, free, format!("Use {kind}")));
    drawn(format!("Use {kind}"), &button);
    if button.clicked() {
        acts.push(Act::Use(kind));
    }
}

fn service_card(ui: &mut Ui, page: &mut Page, kind: ProviderKind, lit: bool, acts: &mut Vec<Act>) {
    let card = page.cards.get(&kind).cloned().unwrap_or_default();
    let chosen = card.connected() && page.in_use == Some(kind);
    let open = page.open == Some(kind) && !card.connected();
    let shut = cfg!(target_arch = "wasm32") && kind.desktop_only();
    let shown = frame(lit, chosen).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            tile(ui, kind, card.connected());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(kind.label()).font(theme::font_semibold(theme::text::HEADING)));
                match &card.access {
                    Some((source, tail)) => {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let trouble = matches!(card.standing, Standing::Trouble(_));
                            dot(ui, if trouble { theme::warn() } else { theme::ok() });
                            muted(ui, &connected(*source, card.at.as_deref(), tail));
                        });
                    }
                    None => muted(ui, about(kind)),
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if card.connected() {
                    let off = ui.add(Button::new("Disconnect"));
                    off.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Disconnect {kind}"))
                    });
                    drawn(format!("Disconnect {kind}"), &off);
                    if off.on_hover_text("Forget the key on this device").clicked() {
                        acts.push(Act::Disconnect(kind));
                    }
                    use_button(ui, kind, chosen, !page.fixed.service, acts);
                    model_picker(ui, page, kind, &card, acts);
                } else if !shut {
                    let checking = card.standing == Standing::Checking;
                    let label = if open || checking { "Cancel" } else { "Connect" };
                    let button = ui.add(Button::new(label).min_size(vec2(76.0, 26.0)));
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{label} {kind}"))
                    });
                    drawn(format!("{label} {kind}"), &button);
                    if button.clicked() {
                        if checking {
                            acts.push(Act::Cancel(kind));
                        }
                        page.open = (!open && !checking).then_some(kind);
                        page.key.clear();
                        page.address.clear();
                        page.focus = true;
                    }
                }
            });
        });
        if open {
            ui.add_space(8.0);
            theme::hline(ui);
            ui.add_space(8.0);
            connect_form(ui, page, kind, &card, acts);
        } else if let Standing::Trouble(said) = &card.standing
            && card.connected()
        {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                trouble(ui, said);
                let again = ui.add(Button::new("Try again"));
                drawn(format!("Try {kind} again"), &again);
                if again.clicked() {
                    acts.push(Act::Check(kind));
                }
            });
        }
        if let Some(said) = card.warning {
            ui.add_space(5.0);
            ui.horizontal(|ui| trouble(ui, said));
        }
    });
    if lit {
        shown.response.scroll_to_me(Some(Align::Center));
    }
}

fn connected(source: KeySource, at: Option<&str>, tail: &str) -> String {
    let at = at.map(|host| format!(" at {host}")).unwrap_or_default();
    match source {
        KeySource::Environment(kind) => format!("Connected{at} · key from {}", kind.key_var()),
        KeySource::NotNeeded => format!("Connected{at} · no key needed"),
        KeySource::Session => format!("Connected{at} until you close it · key {tail}"),
        KeySource::Device => format!("Connected{at} · key {tail}"),
    }
}

fn trouble(ui: &mut Ui, said: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    icons::paint(ui.painter(), Icon::Warning, rect, theme::warn());
    let width = (ui.available_width() - 90.0).max(120.0);
    ui.scope(|ui| {
        ui.set_max_width(width);
        ui.add(egui::Label::new(RichText::new(said).size(theme::text::BODY).color(theme::ink())).wrap());
    });
}

/// The two steps to connect a service: get a key, paste it. Pasting is enough.
fn connect_form(ui: &mut Ui, page: &mut Page, kind: ProviderKind, card: &Card, acts: &mut Vec<Act>) {
    let checking = card.standing == Standing::Checking;
    let other = kind == ProviderKind::Other;
    let step = |ui: &mut Ui, text: &str| {
        column(ui, 150.0, RichText::new(text).color(theme::ink()));
    };
    let mut go = false;
    if other {
        ui.horizontal(|ui| {
            step(ui, "1. Its address");
            let hint = "https://… or localhost:11434/v1";
            let field = egui::TextEdit::singleline(&mut page.address).hint_text(hint).desired_width(260.0);
            let field = ui.add_enabled(!checking, crate::look::outlined(field));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Address"));
            drawn("Address".into(), &field);
            if std::mem::take(&mut page.focus) {
                field.request_focus();
            }
            go |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            for (name, address) in LOCAL {
                let pick = ui.add_enabled(!checking, Button::new(name));
                drawn(name.into(), &pick);
                if pick.on_hover_text("Models on this computer").clicked() {
                    page.address = address.into();
                    go = true;
                }
            }
        });
    } else if let Some(url) = kind.key_page() {
        ui.horizontal(|ui| {
            step(ui, "1. Get a key");
            let link = ui.add(Button::new(format!("Open {}  ↗", url.trim_start_matches("https://"))));
            drawn(format!("Get a key from {kind}"), &link);
            if link.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        });
    }
    ui.horizontal(|ui| {
        step(ui, if other { "2. Its key, if it has one" } else { "2. Paste it here" });
        let hint = if other { "" } else { "It connects as soon as you paste it" };
        let field = egui::TextEdit::singleline(&mut page.key).password(true).hint_text(hint).desired_width(330.0);
        let field = ui.add_enabled(!checking, crate::look::outlined(field));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, format!("{kind} key")));
        drawn(format!("{kind} key"), &field);
        if std::mem::take(&mut page.focus) {
            field.request_focus();
        }
        let pasted = field.changed() && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        go |= pasted || (entered && !page.key.trim().is_empty());
        if other || !page.key.trim().is_empty() {
            let button = ui.add_enabled(!checking, Button::new("Connect"));
            drawn("Check key".into(), &button);
            go |= button.clicked();
        }
    });
    if cfg!(target_arch = "wasm32") {
        muted(
            ui,
            "This browser keeps the key, unencrypted, until you disconnect. Don't connect on a computer you share.",
        );
    }
    if go && !checking {
        acts.push(Act::Connect { kind, key: ApiKey::new(page.key.clone()), address: page.address.clone() });
    }
    match &card.standing {
        Standing::Checking => {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(theme::text::HEADING));
                muted(ui, &format!("Asking {} …", if other { "it" } else { kind.label() }));
            });
        }
        Standing::Trouble(said) => {
            ui.add_space(4.0);
            ui.horizontal(|ui| trouble(ui, said));
        }
        Standing::Quiet => {}
    }
}

/// The model in use on a service, and a list of the others to choose from.
fn model_picker(ui: &mut Ui, page: &mut Page, kind: ProviderKind, card: &Card, acts: &mut Vec<Act>) {
    let model = page.models.get(&kind).cloned().unwrap_or_else(|| kind.default_model());
    let fixed = page.in_use == Some(kind) && page.fixed.model.is_some();
    let checking = card.standing == Standing::Checking;
    let name = match model.name.as_str() {
        "" => "Name a model",
        name => name,
    };
    let button = Button::new(RichText::new(format!("{name}      ")).size(theme::text::BODY))
        .truncate()
        .min_size(vec2(60.0, 26.0));
    let button = ui.scope(|ui| {
        ui.set_max_width(210.0);
        if checking {
            ui.add(egui::Spinner::new().size(theme::text::LABEL));
        }
        ui.add(button)
    });
    let button = button.inner;
    down(ui, &button, theme::ink());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{kind} model: {name}")));
    drawn(format!("{kind} model"), &button);
    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(300.0);
        if fixed {
            muted(ui, "SOLIDDRAFT_MODEL decides the model on this computer.");
        } else if let Some(chosen) = choose_model(ui, kind, card, &model.id, &mut page.typed) {
            acts.extend(chosen);
            page.typed.clear();
            ui.close();
        }
    });
}

/// The models of a service to choose from, or a field for a name when it lists none. Returns
/// what to do once one is chosen.
pub(super) fn choose_model(
    ui: &mut Ui,
    kind: ProviderKind,
    card: &Card,
    chosen: &str,
    typed: &mut String,
) -> Option<Vec<Act>> {
    match card.models.as_deref() {
        None if matches!(card.standing, Standing::Trouble(_)) => {
            muted(ui, "The list didn't come. The service's card in Preferences, AI says why.");
            None
        }
        None => {
            muted(ui, "The list is on its way.");
            None
        }
        Some([]) if kind == ProviderKind::Other => {
            muted(ui, "This service doesn't list its models. Type the name of one.");
            let field = ui.add(crate::look::outlined(egui::TextEdit::singleline(typed).desired_width(f32::INFINITY)));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Model name"));
            field.request_focus();
            let name = Some(typed.trim()).filter(|name| !name.is_empty() && ui.input(|i| i.key_pressed(Key::Enter)))?;
            // Nobody has said that it exists, so it is tried at once.
            Some(vec![Act::Model(kind, Model::known(kind, name)), Act::Check(kind)])
        }
        Some([]) => {
            muted(ui, "This key opens no model the assistant can use. Try a key from another account.");
            None
        }
        Some(models) => model_list(ui, models, chosen, typed).map(|model| vec![Act::Model(kind, model)]),
    }
}

/// The arrow at the end of a button that opens a list.
pub(super) fn down(ui: &Ui, button: &egui::Response, ink: Color32) {
    let at = egui::pos2(button.rect.right() - 13.0, button.rect.center().y);
    icons::paint(ui.painter(), Icon::ChevronDown, egui::Rect::from_center_size(at, vec2(11.0, 11.0)), ink);
}

/// A list of models with a search field once it is long. Returns the one clicked.
fn model_list(ui: &mut Ui, models: &[Model], chosen: &str, filter: &mut String) -> Option<Model> {
    if models.len() > 8 {
        let field = ui.add(crate::look::outlined(
            egui::TextEdit::singleline(filter).hint_text("Find a model").desired_width(f32::INFINITY),
        ));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Find a model"));
        field.request_focus();
        ui.add_space(4.0);
    }
    let words: Vec<String> = filter.to_lowercase().split_whitespace().map(str::to_owned).collect();
    let fits = |m: &&Model| words.iter().all(|w| m.name.to_lowercase().contains(w) || m.id.contains(w.as_str()));
    let mut picked = None;
    egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() - 120.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for model in models.iter().filter(fits) {
            let row = Button::selectable(model.id == chosen, &model.name).min_size(vec2(ui.available_width(), 24.0));
            let row = ui.add(row);
            drawn(format!("Model: {}", model.id), &row);
            if row.clicked() {
                picked = Some(model.clone());
            }
        }
    });
    picked
}

fn agents(ui: &mut Ui, page: &mut Page, lit: bool, acts: &mut Vec<Act>) {
    let title = ui.label(RichText::new("Use your own agent").font(theme::font_semibold(theme::text::HEADING)));
    if std::mem::take(&mut page.jump) || lit {
        title.scroll_to_me(Some(Align::Min));
    }
    ui.add_space(2.0);
    if cfg!(target_arch = "wasm32") {
        muted(
            ui,
            "Claude Code, Codex, Gemini CLI, OpenCode, Cursor and Claude Desktop can work on the part that is open, in \
             the desktop app. A web page can't let other programs in.",
        );
        ui.add_space(4.0);
        let get = ui.button("Get the desktop app  ↗");
        drawn("Get the desktop app".into(), &get);
        if get.clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab("https://github.com/ZIGRAWBOHNBAWERICK/soliddraft/releases"));
        }
        return;
    }
    muted(
        ui,
        "An agent you already have can work on the part that is open here. Copy its line, and its light turns on when it connects.",
    );
    ui.add_space(6.0);
    frame(lit, false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let mut on = page.agents;
            let switch = crate::look::tick(ui, &mut on, "Let agents use the open app");
            drawn("Let agents use the open app".into(), &switch);
            if switch.changed() {
                acts.push(Act::Agents(on));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let here = here(&page.lights);
                match &here[..] {
                    _ if !page.agents => {}
                    [] => muted(ui, "Waiting for an agent"),
                    names => {
                        let verb = if names.len() == 1 { "is" } else { "are" };
                        ui.label(
                            RichText::new(format!("{} {verb} connected", names.join(", "))).size(theme::text::LABEL),
                        );
                        dot(ui, theme::ok());
                    }
                }
            });
        });
        if let Some(port) = page.one_run {
            let said = "On for this run, which was started to let agents in. A line copied now leads to port";
            muted(ui, &format!("{said} {port}, so it works in runs started the same way."));
        }
        if let Some(said) = &page.agents_trouble {
            ui.horizontal(|ui| trouble(ui, said));
        }
        if page.agents && !page.lights.turned_away.is_empty() {
            let who = page.lights.turned_away.join(", ");
            let said = format!("{who} came without SolidDraft's key. Give it the address from a line below.");
            ui.horizontal(|ui| trouble(ui, &said));
        }
        let now = ui.input(|i| i.time);
        for (agent, light) in AGENTS.iter().zip(page.lights.agents) {
            ui.add_space(4.0);
            theme::hline(ui);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.set_min_height(26.0);
                let light = if page.agents { light } else { Light::Off };
                let color = match light {
                    Light::On => theme::ok(),
                    Light::TurnedAway => theme::warn(),
                    Light::Off | Light::Left(_) => theme::line_strong(),
                };
                dot(ui, color);
                column(ui, 116.0, RichText::new(agent.name).font(theme::font_medium(theme::text::BODY)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copied = page.copied.is_some_and(|(name, at)| name == agent.name && now - at < 2.0);
                    let copy = ui.add(Button::new(if copied { "Copied" } else { "Copy" }).min_size(vec2(64.0, 26.0)));
                    copy.widget_info(|| {
                        let says = if copied { "Copied" } else { "Copy" };
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{says} for {}", agent.name))
                    });
                    let mut take = copy.clicked().then(|| agent.text());
                    if let Some(whole) = agent.whole_file() {
                        let file = ui.add(Button::new("Copy new file").min_size(vec2(0.0, 26.0)));
                        file.widget_info(|| {
                            let says = format!("Copy a new file for {}", agent.name);
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, says)
                        });
                        take = take.or_else(|| file.clicked().then(|| whole.clone()));
                        file.on_hover_text(format!("For a file with no servers in it yet:\n{whole}"));
                    }
                    if let Some(text) = take {
                        ui.ctx().copy_text(text);
                        page.copied = Some((agent.name, now));
                        if !page.agents {
                            acts.push(Act::Agents(true));
                        }
                    }
                    if copied {
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                    }
                    copy.on_hover_text(agent.text());
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| match light {
                        Light::On => muted(ui, "Connected"),
                        Light::Left(1) => muted(ui, "Was here a minute ago"),
                        Light::Left(minutes) => muted(ui, &format!("Was here {minutes} minutes ago")),
                        Light::TurnedAway => muted(ui, "Came without SolidDraft's key. Copy its line again"),
                        Light::Off => muted(ui, agent.how),
                    });
                });
            });
        }
    });
}

/// The names of the agents that are here now.
fn here(lights: &Lights) -> Vec<String> {
    let known = AGENTS.iter().zip(lights.agents).filter(|(_, l)| *l == Light::On).map(|(a, _)| a.name.to_owned());
    known.chain(lights.others.iter().cloned()).collect()
}
