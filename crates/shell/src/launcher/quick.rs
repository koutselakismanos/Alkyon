//! Quick ask in Spotlight: the reply on screen, its rows and how it's drawn.

use super::{Act, INSET, Item, Kind, Launcher, Line, Look, MAX_PANEL, Mode, PAD, State, WIDTH, encode};
use crate::ask::{self, Trouble};
use crate::draw::{self, Face};
use gtk::{glib, graphene, pango, prelude::*};
use kit::ask::Who;
use kit::motion;
use kit::palette::Palette;
use std::rc::Rc;

const TEXT_X: f64 = INSET + 14.0;
const ABOVE: f64 = 6.0;
const BELOW: f64 = 12.0;

#[derive(PartialEq)]
enum Stage {
    Thinking,
    Writing,
    Done,
    Trouble(Trouble),
}

struct Reply {
    question: String,
    /// As it came, Markdown and all.
    text: String,
    stage: Stage,
    task: Option<glib::JoinHandle<()>>,
}

impl Reply {
    /// Stops the answer being written, which kills its process.
    fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    /// What the answer's line says.
    fn shown(&self, who: &Who) -> String {
        match &self.stage {
            Stage::Thinking => "Thinking…".into(),
            Stage::Writing | Stage::Done => ask::plain(&self.text),
            Stage::Trouble(Trouble::Failed(why)) => format!("Couldn't get an answer. {why}"),
            Stage::Trouble(trouble) => match (who, trouble) {
                (Who::Local(_), _) => "Nothing on this computer can answer yet.",
                (Who::Claude(_), Trouble::SignedOut) => "Claude needs you to sign in.",
                (Who::Claude(_), _) => "Claude Code isn't installed on this computer.",
            }.into(),
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) struct Ask {
    who: Who,
    offer: bool,
    warmed: bool,
    reply: Option<Reply>,
}

impl Default for Ask {
    fn default() -> Self {
        Ask { who: kit::ask::who(&toml::Table::new()), offer: kit::ask::OFFER_DEFAULT, warmed: false, reply: None }
    }
}

impl Ask {
    /// Read as Spotlight opens.
    pub(super) fn read(&mut self, table: &toml::Table) {
        self.who = kit::ask::who(table);
        self.offer = kit::prefs::flag(table, kit::ask::OFFER, kit::ask::OFFER_DEFAULT);
        self.warmed = false;
    }

    /// Spotlight is closing: the text stays for the fade, its process doesn't.
    pub(super) fn stop(&mut self) {
        if let Some(reply) = &mut self.reply {
            reply.stop();
        }
    }

    pub(super) fn forget(&mut self) {
        self.reply = None;
    }

    pub(super) fn answering(&self) -> bool {
        self.reply.is_some()
    }

    pub(super) fn thinking(&self) -> bool {
        self.reply.as_ref().is_some_and(|r| r.stage == Stage::Thinking)
    }
}

fn row(title: &str, detail: &str, symbol: &'static str, act: Act, score: i32) -> Item {
    Item { kind: Kind::Ask, act, title: title.into(), detail: detail.into(), sub: None, look: Look::Symbol(symbol.into()), score }
}

impl State {
    /// What's typed or shown changed: a reply to something else goes, and the local model
    /// starts loading as the Ask mode is entered.
    pub(super) fn ask_follow(&mut self, mode: Mode, query: &str) {
        if self.ask.reply.as_ref().is_some_and(|r| mode != Mode::Ask || r.question != query) {
            self.ask.reply = None;
        }
        if mode == Mode::Ask && self.open && !self.ask.warmed && let Who::Local(model) = &self.ask.who {
            ask::warm(model);
            self.ask.warmed = true;
        }
    }

    fn ask_row(&self, query: &str, score: i32) -> Item {
        let detail = match self.ask.who {
            Who::Local(_) => "Ask this computer",
            Who::Claude(_) => "Ask Claude",
        };
        row(query, detail, "chat_bubble", Act::Ask(query.into(), None), score)
    }

    /// The offer among everything else: high for a question, just above the web search for
    /// other longer text.
    pub(super) fn ask_offer(&self, query: &str) -> Option<Item> {
        if !self.ask.offer {
            return None;
        }
        let score = if ask::is_question(query) { 1900 } else if query.split_whitespace().count() >= 3 { -900 } else { return None };
        Some(self.ask_row(query, score))
    }

    /// The Ask mode's rows.
    pub(super) fn ask_items(&self, query: &str) -> Vec<Item> {
        if query.is_empty() {
            return Vec::new();
        }
        let Some(reply) = &self.ask.reply else { return vec![self.ask_row(query, 0)] };
        match &reply.stage {
            Stage::Thinking | Stage::Writing => Vec::new(),
            Stage::Done => vec![
                row("Copy answer", "", "content_copy", Act::Copy(ask::plain(&reply.text)), 1),
                row("Continue in Claude", "Opens in the browser", "open_in_new", Act::Open(format!("https://claude.ai/new?q={}", encode(query))), 0),
            ],
            Stage::Trouble(trouble) => {
                let table = crate::config::table();
                let q = || query.to_string();
                let (other, instead) = match self.ask.who {
                    Who::Local(_) => (kit::ask::claude(&table), "Ask Claude instead"),
                    Who::Claude(_) => (kit::ask::local(&table), "Ask this computer instead"),
                };
                let first = match (&self.ask.who, trouble) {
                    (_, Trouble::Failed(_)) => row("Try again", "", "refresh", Act::Ask(q(), None), 1),
                    (who @ Who::Local(model), _) => row("Set up on this computer", if model == kit::ask::LOCAL_DEFAULT { "1.9 GB download" } else { model }, "download", Act::Spawn(kit::ask::setup(who)), 1),
                    (who, Trouble::SignedOut) => row("Sign in to Claude", "", "login", Act::Spawn(kit::ask::setup(who)), 1),
                    (who, _) => row("Set up Claude", "", "download", Act::Spawn(kit::ask::setup(who)), 1),
                };
                vec![first, row(instead, "", "chat_bubble", Act::Ask(q(), Some(other)), 0)]
            }
        }
    }

    /// Puts the answerer's name and the answer above the rows.
    pub(super) fn ask_lines(&self, lines: &mut Vec<Line>) {
        if self.ask.reply.is_some() {
            lines.splice(0..0, [Line::Head(self.ask.who.name().into()), Line::Answer(self.answer_height())]);
        }
    }

    /// The answer wrapped to the panel. Measuring and drawing both use it.
    fn answer_layout(&self, text: &str) -> pango::Layout {
        let layout = draw::layout(&self.canvas, &self.app.cfg, text, 15.0, Face::Text(420));
        layout.set_width(((WIDTH - 2.0 * TEXT_X) * pango::SCALE as f64) as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_line_spacing(1.25);
        layout
    }

    fn answer_height(&self) -> f64 {
        let Some(reply) = &self.ask.reply else { return 0.0 };
        ABOVE + self.answer_layout(&reply.shown(&self.ask.who)).pixel_size().1 as f64 + BELOW
    }

    pub(super) fn draw_answer(&self, s: &gtk::Snapshot, pal: &Palette, now: i64, top: f64) {
        let Some(reply) = &self.ask.reply else { return };
        let ink = match reply.stage {
            Stage::Writing | Stage::Done => pal.ink_main,
            _ => pal.ink_meta,
        };
        // "Thinking…" breathes softly.
        let breathing = reply.stage == Stage::Thinking && !motion::reduced();
        if breathing {
            s.push_opacity(0.75 + 0.25 * (now as f64 / 1e6 * std::f64::consts::TAU / 1.6).cos());
        }
        s.save();
        s.translate(&graphene::Point::new((PAD + TEXT_X) as f32, (top + ABOVE) as f32));
        s.append_layout(&self.answer_layout(&reply.shown(&self.ask.who)), &ink.rgba());
        s.restore();
        if breathing {
            s.pop();
        }
    }
}

impl Launcher {
    /// Asks, keeping Spotlight open. `who` switches the answerer first.
    pub(super) fn quick_ask(&self, question: String, who: Option<Who>) {
        let field = {
            let mut s = self.0.borrow_mut();
            if let Some(who) = who {
                if let Err(e) = kit::prefs::set(kit::ask::FROM, toml::Value::String(who.from_value().into())) {
                    eprintln!("alkyon: could not save who answers: {e}");
                }
                s.ask.who = who;
            }
            s.ask.reply = None;
            // The question itself loads the model.
            s.ask.warmed = true;
            s.mode = Mode::Ask;
            s.field.clone()
        };
        // Searches at once, so it must not find the state borrowed.
        if field.text().trim() != question {
            field.set_text(&question);
            field.set_position(-1);
        }
        let weak = Rc::downgrade(&self.0);
        let hearing = weak.clone();
        let mut s = self.0.borrow_mut();
        let (who, asked) = (s.ask.who.clone(), question.clone());
        let task = glib::spawn_future_local(async move {
            let end = ask::answer(who, asked, move |piece| {
                if let Some(state) = hearing.upgrade() {
                    Launcher(state).quick_heard(piece);
                }
            }).await;
            let Some(state) = weak.upgrade() else { return };
            {
                let mut s = state.borrow_mut();
                let Some(reply) = &mut s.ask.reply else { return };
                reply.task = None;
                reply.stage = match end {
                    Ok(()) => Stage::Done,
                    Err(trouble) => Stage::Trouble(trouble),
                };
            }
            Launcher(state).search();
        });
        s.ask.reply = Some(Reply { question, text: String::new(), stage: Stage::Thinking, task: Some(task) });
        s.scroll.set(0.0);
        drop(s);
        self.search();
    }

    /// More of the answer: only its line and the panel's height change.
    fn quick_heard(&self, piece: &str) {
        {
            let mut s = self.0.borrow_mut();
            let Some(reply) = &mut s.ask.reply else { return };
            reply.text.push_str(piece);
            if !ask::plain(&reply.text).is_empty() {
                reply.stage = Stage::Writing;
            }
            let height = s.answer_height();
            if let Some(line) = s.lines.iter_mut().find(|l| matches!(l, Line::Answer(_))) {
                *line = Line::Answer(height);
            }
            let panel = (s.content() + 2.0 * INSET).min(MAX_PANEL);
            if (panel - s.panel.target()).abs() > 0.5 {
                s.panel.go(panel, glib::monotonic_time(), 180, motion::STANDARD);
            }
        }
        self.kick();
    }
}
