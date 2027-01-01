//! `alkyon correct`: fixes small mistakes while typing, and words typed in the wrong keyboard
//! language, in a process of its own. It is the session's input method, so apps tell it the text
//! around the cursor of the field in use and let it change that; it never gets the keys, and a
//! password field is left alone. Nothing of the text is kept or passed on, except a word whose
//! fix was taken back, which is left alone from then on.
//!
//! It reads JSON lines: `{"fix", "sentences", "layouts"}` as settings, `{"allow"}` for the app in
//! front, `{"look"}` for colours, `{"flip"}` with the layout in use and `{"keep"}` when Esc was pressed at
//! the words to pick from, `{"code": {"code", "from"}}` for a login code to offer at the cursor (null
//! takes it back) and `{"take"}` when Tab was pressed at it. It answers `{"flipped": layout}`, where
//! null says the app in front doesn't tell its text, `{"offer": shown}`, `{"code_offer": shown}`,
//! `{"code_taken": true}` and `{"busy": true}` when another input method runs.

mod bubble;
mod editor;
mod layout;
mod words;

use bubble::{Bubble, Chip, Look};
use editor::{Edit, Editor, Offer};
use kit::wm::Wm;
use layout::Layout;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::time::{Duration, Instant, SystemTime};
use wayland_client::protocol::{wl_compositor, wl_pointer, wl_registry, wl_seat, wl_shm};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{ContentHint, ContentPurpose};
use wayland_protocols_misc::zwp_input_method_v2::client::{zwp_input_method_manager_v2 as manager, zwp_input_method_v2 as method};
use words::Speller;

/// How long the cursor rests at a word before there is something to pick.
const REST: Duration = Duration::from_millis(600);

/// An app that takes a change this fast is done before the next key.
const QUICK: Duration = Duration::from_millis(45);

/// How long an app is quiet at least before a change that went wrong is put right.
const SETTLE: Duration = Duration::from_millis(40);

/// What an app says of the field in use.
#[derive(Clone, Default)]
struct Field {
    active: bool,
    /// The text around the cursor, the cursor and the selection's other end, in bytes.
    text: Option<(String, usize, usize)>,
    /// A password or something else that isn't to be read.
    secret: bool,
    /// Plain writing, not an address, a number or a terminal.
    plain: bool,
}

struct Typist {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<manager::ZwpInputMethodManagerV2>,
    method: Option<method::ZwpInputMethodV2>,
    /// How many times the compositor said "done", which each change answers to.
    done: u32,
    /// What is being told, and what was when it was last complete.
    next: Field,
    field: Field,
    fix: bool,
    sentences: bool,
    allow: bool,
    layouts: Vec<Layout>,
    editor: Editor,
    speller: Speller,
    seen: Option<SystemTime>,
    compositor: Option<wl_compositor::WlCompositor>,
    /// The word a fix on its way puts there.
    mark: Option<String>,
    shm: Option<wl_shm::WlShm>,
    fit: Option<WpViewporter>,
    fine: Option<WpFractionalScaleManagerV1>,
    pointer: Option<wl_pointer::WlPointer>,
    bubble: Option<Bubble>,
    look: Look,
    /// What can be picked now, and when there may be something.
    offer: Option<Offer>,
    rest: Option<Instant>,
    /// A login code from the phone with who sent it, and whether it is at the cursor now.
    code: Option<(String, String)>,
    code_shown: bool,
    /// When a change that landed in the wrong place is put right.
    mend: Option<Instant>,
    /// When something was last changed, and how long the app took to do it.
    wrote: Instant,
    lag: Option<Duration>,
    /// When what was typed is looked at.
    think: Option<Instant>,
    /// Where the mouse is on the bubble.
    mouse: (f64, f64),
    /// The layout in use when it was last told.
    layout: usize,
    qh: QueueHandle<Typist>,
}

fn say(v: Value) {
    let mut out = std::io::stdout().lock();
    // The shell is gone when nobody reads this.
    if writeln!(out, "{v}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

pub fn run() {
    if let Err(e) = serve() {
        eprintln!("alkyon correct: {e}");
        std::process::exit(1);
    }
}

fn serve() -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let mut queue: EventQueue<Typist> = conn.new_event_queue();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut t = Typist {
        seat: None,
        manager: None,
        method: None,
        done: 0,
        next: Field::default(),
        field: Field::default(),
        fix: false,
        sentences: false,
        allow: false,
        layouts: Vec::new(),
        editor: Editor::default(),
        speller: Speller::load(kit::typing::words().into_iter()),
        seen: kit::typing::changed(),
        compositor: None,
        mark: None,
        shm: None,
        fit: None,
        fine: None,
        pointer: None,
        bubble: None,
        look: Look::default(),
        offer: None,
        rest: None,
        code: None,
        code_shown: false,
        mend: None,
        wrote: Instant::now(),
        lag: None,
        think: None,
        mouse: (0.0, 0.0),
        layout: 0,
        qh: qh.clone(),
    };
    queue.roundtrip(&mut t).map_err(|e| e.to_string())?;
    let (Some(seat), Some(manager)) = (&t.seat, &t.manager) else { return Err("the compositor has no input methods".into()) };
    let method = manager.get_input_method(seat, &qh, ());
    if let (Some(c), Some(m)) = (&t.compositor, &t.shm) {
        t.bubble = Some(Bubble::new(c, m, t.fit.as_ref().zip(t.fine.as_ref()), &method, &qh));
    }
    t.method = Some(method);
    let (mut input, mut buf) = (Vec::new(), [0u8; 4096]);
    let mut stdin = std::io::stdin();
    loop {
        queue.dispatch_pending(&mut t).map_err(|e| e.to_string())?;
        let wait = t.tick();
        conn.flush().map_err(|e| e.to_string())?;
        let Some(guard) = queue.prepare_read() else { continue };
        let fd = |fd: i32| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = [fd(guard.connection_fd().as_raw_fd()), fd(stdin.as_fd().as_raw_fd())];
        // SAFETY: `fds` is a valid array of two and outlives the call, and both descriptors stay open.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) } < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted { continue; }
            return Err(e.to_string());
        }
        if fds[0].revents != 0 {
            guard.read().map_err(|e| e.to_string())?;
            queue.dispatch_pending(&mut t).map_err(|e| e.to_string())?;
        } else {
            drop(guard);
        }
        if fds[1].revents != 0 {
            match stdin.read(&mut buf) {
                // The shell is gone.
                Ok(0) => return Ok(()),
                Ok(n) => input.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
            while let Some(end) = input.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = input.drain(..=end).collect();
                if let Ok(v) = serde_json::from_slice(&line) {
                    t.told(&v);
                }
            }
        }
    }
}

impl Typist {
    fn told(&mut self, v: &Value) {
        if let Some(on) = v["fix"].as_bool() {
            self.fix = on;
            self.sentences = v["sentences"].as_bool().unwrap_or(false);
            let id = |l: &Value| Some((l[0].as_str()?.to_string(), l[1].as_str()?.to_string()));
            self.layouts = v["layouts"].as_array().into_iter().flatten().filter_map(id).filter_map(|id| Layout::load(&id)).collect();
            self.editor.forget();
        }
        if v["look"].is_object() {
            self.look = Look::read(&v["look"]);
            if let Some(b) = &mut self.bubble {
                b.look = self.look.clone();
            }
        }
        if let Some(on) = v["allow"].as_bool()
            && std::mem::replace(&mut self.allow, on) != on {
            self.editor.forget();
            self.close();
            self.show_code();
        }
        if let Some(code) = v.get("code") {
            self.drop_code();
            self.code = code["code"].as_str().map(|c| (c.to_string(), code["from"].as_str().unwrap_or("iPhone").to_string()));
            self.show_code();
        }
        if v["take"].as_bool() == Some(true) {
            self.take_code();
        }
        if v["keep"].as_bool() == Some(true) {
            // Esc puts the code away here; the island still has it.
            if self.code_shown {
                self.drop_code();
            } else {
                self.keep();
            }
        }
        if let Some(current) = v["flip"].as_u64() {
            self.layout = current as usize;
            say(json!({ "flipped": self.flip(current as usize) }));
        }
    }

    /// Puts the login code at the cursor while there is a field to put it in, which may well be
    /// one that isn't read. Apps left unfixed, such as terminals, are left to the island.
    fn show_code(&mut self) {
        let wanted = self.code.is_some() && self.field.active && self.allow && self.bubble.is_some();
        if wanted == self.code_shown {
            return;
        }
        if wanted {
            self.close();
            let (Some((code, from)), Some(b)) = (&self.code, &mut self.bubble) else { return };
            // niri has no keys that come and go, so there it takes a click.
            let key = if kit::wm::which() == Wm::Niri { "click" } else { "Tab" };
            let code = Chip { key: key.into(), text: code.clone(), sure: false, filled: true };
            let from = Chip { key: String::new(), text: format!("from {from}"), sure: false, filled: false };
            b.offer(vec![code, from], &self.qh);
        } else if let Some(b) = &mut self.bubble {
            b.close(&self.qh);
        }
        self.code_shown = wanted;
        say(json!({ "offer": wanted }));
        say(json!({ "code_offer": wanted }));
    }

    fn drop_code(&mut self) {
        self.code = None;
        self.show_code();
    }

    fn take_code(&mut self) {
        if !self.code_shown {
            return;
        }
        let Some((code, _)) = self.code.clone() else { return };
        self.drop_code();
        self.editor.forget();
        self.write(&Edit { delete: 0, after: 0, insert: code });
        say(json!({ "code_taken": true }));
    }

    /// The word at the cursor is meant as it is.
    fn keep(&mut self) {
        let word = self.offer.as_ref().map(|o| o.word().to_string());
        self.close();
        if let Some(word) = word {
            self.leave(&word);
        }
    }

    fn flip(&mut self, current: usize) -> Option<usize> {
        self.close();
        let field = self.field.clone();
        let (text, cursor, anchor) = field.text.filter(|_| field.active && !field.secret)?;
        let (from, to) = (cursor.min(anchor), cursor.max(anchor));
        let selected = (from < to).then(|| &text[from..to]);
        let (edit, layout) = self.editor.flip(&text[..from], selected, &self.layouts, current, &self.speller)?;
        self.write(&edit);
        Some(layout)
    }

    fn write(&mut self, edit: &Edit) {
        self.wrote = Instant::now();
        if let Some((text, cursor, anchor)) = &self.field.text
            && cursor == anchor {
            self.editor.send(&text[..*cursor], edit);
        }
        self.put(edit);
    }

    fn put(&self, edit: &Edit) {
        let Some(method) = &self.method else { return };
        if edit.delete > 0 || edit.after > 0 {
            method.delete_surrounding_text(edit.delete as u32, edit.after as u32);
        }
        if !edit.insert.is_empty() {
            method.commit_string(edit.insert.clone());
        }
        method.commit(self.done);
    }

    /// Draws what moves and offers words once the cursor has rested; says how long until the next
    /// time, in milliseconds, or -1.
    fn tick(&mut self) -> i32 {
        let now = Instant::now();
        if self.think.is_some_and(|at| at <= now) {
            self.think();
        }
        if self.rest.is_some_and(|at| at <= now) {
            self.rest = None;
            self.offer();
        }
        if self.mend.is_some_and(|at| at <= now) {
            self.mend = None;
            let text = self.field.text.as_ref().map(|(t, cursor, _)| t[..*cursor].to_string());
            if let Some(edit) = text.and_then(|t| self.editor.mend(&t)) {
                self.wrote = now;
                self.put(&edit);
            }
        }
        if let Some(b) = &mut self.bubble
            && b.due().is_some_and(|at| at <= now) {
            b.draw(&self.qh);
        }
        let next = [self.rest, self.mend, self.think, self.bubble.as_ref().and_then(Bubble::due)].into_iter().flatten().min();
        next.map_or(-1, |at| at.saturating_duration_since(now).as_millis() as i32 + 1)
    }

    /// Shows the words to pick from for the one at the cursor, if it looks wrong.
    fn offer(&mut self) {
        if self.code_shown {
            return;
        }
        let Some((text, cursor, _)) = &self.field.text else { return };
        let Some(offer) = editor::offer(text, *cursor, &self.speller, &self.layouts, self.layout) else { return };
        let Some(b) = &mut self.bubble else { return };
        // The one the space bar takes says so; the others have numbers.
        let keys = offer.sure.then(|| "space".to_string()).into_iter().chain((1..).map(|n: u8| n.to_string()));
        let chips: Vec<Chip> = offer.picks.iter().zip(keys).enumerate().map(|(i, (w, key))| Chip { key, text: w.clone(), sure: i == 0 && offer.sure, filled: false }).collect();
        b.offer(chips, &self.qh);
        self.offer = Some(offer);
        say(json!({ "offer": true }));
    }

    fn close(&mut self) {
        self.rest = None;
        if self.offer.take().is_some() {
            say(json!({ "offer": false }));
        }
        if let Some(b) = &mut self.bubble
            && !self.code_shown {
            b.close(&self.qh);
        }
    }

    fn take(&mut self, (edit, layout): (Edit, Option<usize>)) {
        self.editor.forget();
        self.write(&edit);
        if let Some(to) = layout {
            say(json!({ "flipped": to }));
        }
    }

    fn leave(&mut self, word: &str) {
        self.speller.leave(word);
        if let Err(e) = kit::typing::leave(word) {
            eprintln!("alkyon correct: {e}");
        }
        self.seen = kit::typing::changed();
    }

    /// Chromium tells what changes only after an answer to what it told before.
    fn answer(&self) {
        if let Some(method) = &self.method {
            method.commit(self.done);
        }
    }

    /// Everything the app has to say has arrived.
    fn complete(&mut self) {
        self.done = self.done.wrapping_add(1);
        let fresh = self.next.active && !self.field.active;
        let same = self.field.text == self.next.text;
        self.field = self.next.clone();
        let offered = if same { None } else { let o = self.offer.clone(); self.close(); o };
        if fresh {
            self.editor.forget();
            let now = kit::typing::changed();
            if now != self.seen {
                self.seen = now;
                self.speller.own(kit::typing::words().into_iter());
            }
        }
        self.think = None;
        // Typed by hand meanwhile: nothing left to offer.
        if let (Some((code, _)), Some((text, _, _))) = (&self.code, &self.field.text)
            && text.contains(code.as_str()) {
            self.code = None;
        }
        self.show_code();
        let Some((text, cursor, anchor)) = self.field.text.clone() else { return self.answer() };
        if !self.fix || !self.allow || !self.field.active || self.field.secret || !self.field.plain || cursor != anchor {
            self.editor.forget();
            return self.answer();
        }
        if let Some(b) = &mut self.bubble {
            b.moved(&text[..cursor], &self.qh);
        }
        let (open, wrong) = (self.editor.open(), self.editor.wrong());
        self.editor.heard(&text[..cursor]);
        if open && !wrong && (!self.editor.open() || self.editor.wrong()) {
            self.lag = Some(self.wrote.elapsed());
        }
        self.mend = self.editor.wrong().then(|| Instant::now() + self.pause().max(SETTLE));
        if self.editor.open() {
            return self.answer();
        }
        if let (Some(word), Some(b)) = (self.mark.take(), &mut self.bubble)
            && !self.code_shown {
            b.mark(&word, &text[..cursor], &self.qh);
        }
        if let Some(offer) = offered
            && let Some(picked) = offer.number(&text, cursor).and_then(|i| offer.take(i, true)) {
            return self.take(picked);
        }
        // Only once something was typed or the cursor moved, not for what a field starts with.
        if !same && !fresh {
            self.rest = Some(Instant::now() + REST);
        }
        self.editor.follow(&text[..cursor]);
        self.answer();
        // An app that is slow, or not known yet, gets a fix once the typing stops for a moment: it
        // would come too late for the place it's meant for.
        match self.pause() {
            Duration::ZERO => self.think(),
            pause => self.think = Some(Instant::now() + pause),
        }
    }

    /// How long the typing has to stop for before this app is changed.
    fn pause(&self) -> Duration {
        match self.lag {
            Some(lag) if lag < QUICK => Duration::ZERO,
            lag => (lag.unwrap_or_default() * 2).clamp(REST, REST * 3),
        }
    }

    /// Looks at what was typed and fixes the word that ended.
    fn think(&mut self) {
        self.think = None;
        let Some((text, cursor, _)) = self.field.text.clone() else { return };
        if self.editor.open() {
            return;
        }
        if let Some(edit) = self.editor.typed(&text[..cursor], &self.speller, self.sentences) {
            self.write(&edit);
            self.rest = None;
            self.mark = self.editor.fixed.take();
        }
        if let Some(word) = self.editor.refused.take() {
            self.leave(&word);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Typist {
    fn event(t: &mut Self, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = e {
            match interface.as_str() {
                "wl_seat" if t.seat.is_none() => t.seat = Some(r.bind(name, 1, qh, ())),
                "wl_compositor" => t.compositor = Some(r.bind(name, version.min(6), qh, ())),
                "wp_viewporter" => t.fit = Some(r.bind(name, 1, qh, ())),
                "wp_fractional_scale_manager_v1" => t.fine = Some(r.bind(name, 1, qh, ())),
                "wl_shm" => t.shm = Some(r.bind(name, 1, qh, ())),
                "zwp_input_method_manager_v2" => t.manager = Some(r.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Typist {
    fn event(t: &mut Self, seat: &wl_seat::WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities } = e {
            let has = capabilities.into_result().is_ok_and(|c| c.contains(wl_seat::Capability::Pointer));
            if has && t.pointer.is_none() {
                t.pointer = Some(seat.get_pointer(qh, ()));
            } else if !has {
                t.pointer = None;
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Typist {
    fn event(t: &mut Self, _: &wl_pointer::WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let Some(b) = &mut t.bubble else { return };
        match e {
            wl_pointer::Event::Enter { surface_x: x, surface_y: y, .. } | wl_pointer::Event::Motion { surface_x: x, surface_y: y, .. } => {
                t.mouse = (x, y);
                let at = b.at(x, y);
                b.point(at, qh);
            }
            wl_pointer::Event::Leave { .. } => b.point(None, qh),
            wl_pointer::Event::Button { state, .. } if matches!(state.into_result(), Ok(wl_pointer::ButtonState::Released)) => {
                let at = b.at(t.mouse.0, t.mouse.1);
                if t.code_shown && at.is_some() {
                    return t.take_code();
                }
                let picked = t.offer.as_ref().zip(at).and_then(|(o, i)| o.take(i, false));
                if let Some(picked) = picked {
                    t.close();
                    t.take(picked);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<manager::ZwpInputMethodManagerV2, ()> for Typist {
    fn event(_: &mut Self, _: &manager::ZwpInputMethodManagerV2, _: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<method::ZwpInputMethodV2, ()> for Typist {
    fn event(t: &mut Self, _: &method::ZwpInputMethodV2, e: method::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            method::Event::Activate => t.next = Field { active: true, plain: true, ..Field::default() },
            method::Event::Deactivate => t.next = Field::default(),
            method::Event::SurroundingText { text, cursor, anchor } => {
                let (cursor, anchor) = (cursor as usize, anchor as usize);
                t.next.text = (text.is_char_boundary(cursor) && text.is_char_boundary(anchor)).then_some((text, cursor, anchor));
            }
            method::Event::ContentType { hint, purpose } => {
                let hint = hint.into_result().unwrap_or(ContentHint::empty());
                let purpose = purpose.into_result().unwrap_or(ContentPurpose::Normal);
                t.next.secret = hint.intersects(ContentHint::HiddenText | ContentHint::SensitiveData) || matches!(purpose, ContentPurpose::Password | ContentPurpose::Pin);
                t.next.plain = purpose == ContentPurpose::Normal && !hint.contains(ContentHint::Lowercase);
            }
            method::Event::Done => t.complete(),
            method::Event::Unavailable => {
                say(json!({ "busy": true }));
                std::process::exit(0);
            }
            _ => {}
        }
    }
}
