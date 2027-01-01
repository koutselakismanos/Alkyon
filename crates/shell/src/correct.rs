//! `digit correct`: fixes small mistakes while typing, and words typed in the wrong keyboard
//! language, in a process of its own. It is the session's input method, so apps tell it the text
//! around the cursor of the field in use and let it change that; it never gets the keys, and a
//! password field is left alone. Nothing of the text is kept or passed on, except a word whose
//! fix was taken back, which is left alone from then on.
//!
//! It reads JSON lines: `{"fix", "sentences", "layouts"}` as settings, `{"allow"}` for the app in
//! front and `{"flip"}` with the layout in use. It answers `{"flipped": layout}`, where null says
//! the app in front doesn't tell its text, and `{"busy": true}` when another input method runs.

mod editor;
mod layout;
mod words;

use editor::{Edit, Editor};
use layout::Layout;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::time::SystemTime;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{ContentHint, ContentPurpose};
use wayland_protocols_misc::zwp_input_method_v2::client::{zwp_input_method_manager_v2 as manager, zwp_input_method_v2 as method};
use words::Speller;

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
        eprintln!("digit correct: {e}");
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
    };
    queue.roundtrip(&mut t).map_err(|e| e.to_string())?;
    let (Some(seat), Some(manager)) = (&t.seat, &t.manager) else { return Err("the compositor has no input methods".into()) };
    t.method = Some(manager.get_input_method(seat, &qh, ()));
    let (mut input, mut buf) = (Vec::new(), [0u8; 4096]);
    let mut stdin = std::io::stdin();
    loop {
        queue.dispatch_pending(&mut t).map_err(|e| e.to_string())?;
        conn.flush().map_err(|e| e.to_string())?;
        let Some(guard) = queue.prepare_read() else { continue };
        let fd = |fd: i32| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = [fd(guard.connection_fd().as_raw_fd()), fd(stdin.as_fd().as_raw_fd())];
        // SAFETY: `fds` is a valid array of two and outlives the call, and both descriptors stay open.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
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
        if let Some(on) = v["allow"].as_bool()
            && std::mem::replace(&mut self.allow, on) != on {
            self.editor.forget();
        }
        if let Some(current) = v["flip"].as_u64() {
            say(json!({ "flipped": self.flip(current as usize) }));
        }
    }

    fn flip(&mut self, current: usize) -> Option<usize> {
        let field = self.field.clone();
        let (text, cursor, anchor) = field.text.filter(|_| field.active && !field.secret)?;
        let (from, to) = (cursor.min(anchor), cursor.max(anchor));
        let selected = (from < to).then(|| &text[from..to]);
        let (edit, layout) = self.editor.flip(&text[..from], selected, &self.layouts, current, &self.speller)?;
        self.write(&edit);
        Some(layout)
    }

    fn write(&self, edit: &Edit) {
        let Some(method) = &self.method else { return };
        if edit.delete > 0 {
            method.delete_surrounding_text(edit.delete as u32, 0);
        }
        if !edit.insert.is_empty() {
            method.commit_string(edit.insert.clone());
        }
        method.commit(self.done);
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
        self.field = self.next.clone();
        if fresh {
            self.editor.forget();
            let now = kit::typing::changed();
            if now != self.seen {
                self.seen = now;
                self.speller.own(kit::typing::words().into_iter());
            }
        }
        let Some((text, cursor, anchor)) = &self.field.text else { return self.answer() };
        if !self.fix || !self.allow || !self.field.active || self.field.secret || !self.field.plain || cursor != anchor {
            self.editor.forget();
            return self.answer();
        }
        let edit = self.editor.typed(&text[..*cursor], &self.speller, self.sentences);
        match edit {
            Some(edit) => self.write(&edit),
            None => self.answer(),
        }
        if let Some(word) = self.editor.refused.take() {
            self.speller.leave(&word);
            if let Err(e) = kit::typing::leave(&word) {
                eprintln!("digit correct: {e}");
            }
            self.seen = kit::typing::changed();
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Typist {
    fn event(t: &mut Self, r: &wl_registry::WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, .. } = e {
            match interface.as_str() {
                "wl_seat" if t.seat.is_none() => t.seat = Some(r.bind(name, 1, qh, ())),
                "zwp_input_method_manager_v2" => t.manager = Some(r.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Typist {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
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
