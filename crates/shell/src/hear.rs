//! `alkyon hear`: listens to the microphone and writes down what is said, in a process of its own,
//! so the speech model's memory goes with it and a fault in it can't take the shell down. The
//! sound stays in memory and is dropped with each take.
//!
//! It reads `start N live`, `start N quiet`, `finish` and `cancel`, a line each, and answers with
//! JSON lines that carry the take's number: `level`, `words` (so far), `text` (the end) or `error`.

mod engine;

use engine::Engine;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const RATE: usize = 16_000;
/// How long it goes on listening after the end, for the sound still on its way.
const LINGER: Duration = Duration::from_millis(250);
/// A take ends by itself here.
const LONGEST: usize = 10 * 60 * RATE;
/// The least new sound worth reading again for the words so far.
const STEP: usize = RATE * 7 / 10;

#[derive(Default)]
struct Take {
    number: u64,
    live: bool,
    sound: Vec<f32>,
    /// The sound is complete.
    done: bool,
    cancelled: bool,
    error: Option<String>,
}

type Shared = Arc<(Mutex<Option<Take>>, Condvar)>;

fn say(v: Value) {
    let mut out = std::io::stdout().lock();
    // The shell is gone when nobody reads this.
    if writeln!(out, "{v}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

pub fn run() {
    let take: Shared = Arc::default();
    let reader = take.clone();
    std::thread::spawn(move || write_down(&reader));
    let mut finish: Option<Arc<std::sync::atomic::AtomicBool>> = None;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["start", number, how] => {
                let Ok(number) = number.parse() else { continue };
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                if let Some(old) = finish.replace(stop.clone()) {
                    old.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                *take.0.lock().unwrap() = Some(Take { number, live: *how == "live", ..Take::default() });
                take.1.notify_all();
                let take = take.clone();
                std::thread::spawn(move || listen(&take, number, &stop));
            }
            ["finish"] => {
                if let Some(stop) = &finish {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            ["cancel"] => {
                if let Some(stop) = finish.take() {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(t) = take.0.lock().unwrap().as_mut() {
                    t.cancelled = true;
                    t.sound = Vec::new();
                }
                take.1.notify_all();
            }
            _ => {}
        }
    }
    // Not through exit handlers: the engine may be at work on another thread.
    // SAFETY: _exit takes a plain number and doesn't return.
    unsafe { libc::_exit(0) }
}

fn listen(shared: &Shared, number: u64, stop: &std::sync::atomic::AtomicBool) {
    let mut ending: Option<Instant> = None;
    let mut told = Instant::now();
    let mut loudest = 0.0f32;
    let heard = crate::audio::microphone(RATE as u32, |block| {
        if ending.is_none() && stop.load(std::sync::atomic::Ordering::Relaxed) {
            ending = Some(Instant::now());
        }
        let block: Vec<f32> = block.iter().map(|s| f32::from(*s) / 32768.0).collect();
        loudest = loudest.max(loudness(&block));
        if told.elapsed() >= Duration::from_millis(60) {
            say(json!({ "take": number, "level": loudest }));
            (told, loudest) = (Instant::now(), 0.0);
        }
        let mut now = shared.0.lock().unwrap();
        let Some(t) = now.as_mut().filter(|t| t.number == number && !t.cancelled) else { return false };
        t.sound.extend_from_slice(&block);
        let more = ending.is_none_or(|e| e.elapsed() < LINGER) && t.sound.len() < LONGEST;
        drop(now);
        shared.1.notify_all();
        more
    });
    if let Some(t) = shared.0.lock().unwrap().as_mut().filter(|t| t.number == number) {
        t.done = true;
        // What was said before the microphone went is still worth having.
        t.error = heard.err().filter(|_| t.sound.is_empty());
    }
    shared.1.notify_all();
}

/// Loads the model, then writes down one take after the other.
fn write_down(shared: &Shared) {
    let engine = Engine::load(&kit::speech::engine(), &kit::speech::model());
    let mut last = 0;
    loop {
        let (number, live) = {
            let guard = shared.1.wait_while(shared.0.lock().unwrap(), |t| t.as_ref().is_none_or(|t| t.number == last)).unwrap();
            guard.as_ref().map_or((0, false), |t| (t.number, t.live))
        };
        last = number;
        match &engine {
            Ok(engine) => one(shared, engine, number, live),
            Err(e) => say(json!({ "take": number, "error": e })),
        }
    }
}

fn one(shared: &Shared, engine: &Engine, number: u64, live: bool) {
    let mut text = String::new();
    // Where the sound not written down for good begins, and how much was there at the last look.
    let (mut from, mut seen) = (0, 0);
    let mut pace = Duration::ZERO;
    loop {
        let (sound, done) = {
            let wanted = |t: &Option<Take>| t.as_ref().is_none_or(|t| t.number != number || t.cancelled || t.done || t.sound.len() >= seen + STEP);
            let guard = shared.1.wait_while(shared.0.lock().unwrap(), |t| !wanted(t)).unwrap();
            let Some(t) = guard.as_ref().filter(|t| t.number == number && !t.cancelled) else { return };
            if let Some(e) = &t.error {
                say(json!({ "take": number, "error": e }));
                return;
            }
            seen = t.sound.len();
            (t.sound[from..].to_vec(), t.done)
        };
        if let Some(at) = cut(&sound) {
            join(&mut text, &read(engine, &sound[..at]));
            from += at;
            // What is left may be worth a cut of its own.
            seen = from;
            say(json!({ "take": number, "words": text }));
            continue;
        }
        if done {
            join(&mut text, &read(engine, &sound));
            say(json!({ "take": number, "text": text }));
            return;
        }
        // A word or less is mostly misread.
        if live && sound.len() > RATE * 12 / 10 {
            let began = Instant::now();
            let mut words = text.clone();
            join(&mut words, &read(engine, &sound));
            say(json!({ "take": number, "words": words }));
            // At least half of the time goes to other things.
            pace = pace.max(Duration::from_millis(1)).mul_f32(0.5) + began.elapsed().mul_f32(0.5);
            let guard = shared.0.lock().unwrap();
            drop(shared.1.wait_timeout_while(guard, pace, |t| t.as_ref().is_some_and(|t| t.number == number && !t.cancelled && !t.done)));
        }
    }
}

fn read(engine: &Engine, sound: &[f32]) -> String {
    match level(sound) {
        Some(sound) => clean(&engine.read(&sound)),
        None => String::new(),
    }
}

fn loudness(sound: &[f32]) -> f32 {
    if sound.is_empty() { 0.0 } else { (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32).sqrt() }
}

/// The sound brought to an even loudness, as the model reads quiet speech badly; `None` when
/// there is nothing but silence in it, which it would make words up for.
fn level(sound: &[f32]) -> Option<Vec<f32>> {
    const SILENT: f32 = 0.0025;
    let loudest = sound.chunks(RATE / 10).map(loudness).fold(0.0, f32::max);
    if loudest < SILENT {
        return None;
    }
    let peak = sound.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    let gain = (0.6 / peak).clamp(0.5, 20.0);
    Some(sound.iter().map(|s| s * gain).collect())
}

/// Where to part sound that goes on. At a clear pause between sentences from 4 seconds on: someone who changes
/// language does it there, and the model can drop one of two languages it reads at once. At a
/// short one from 12 seconds on, and at the quietest place at 20, as it reads no more than that
/// well, and only when it ends between words.
fn cut(sound: &[f32]) -> Option<usize> {
    let end = sound.len().min(20 * RATE);
    let usual = loudness(&sound[..end]);
    let quiet = |from: usize, pause: usize| {
        let places = (from..end.saturating_sub(pause)).step_by(RATE / 20).map(move |i| (i + pause / 2, loudness(&sound[i..i + pause])));
        places.min_by(|a, b| a.1.total_cmp(&b.1))
    };
    if let Some((at, _)) = quiet(4 * RATE, RATE * 4 / 10).filter(|p| p.1 < usual * 0.1) {
        return Some(at);
    }
    let (at, quietest) = quiet(5 * RATE, RATE * 3 / 10).filter(|_| sound.len() >= 12 * RATE)?;
    (quietest < usual * 0.15 || sound.len() >= 20 * RATE).then_some(at)
}

fn join(text: &mut String, more: &str) {
    if !text.is_empty() && !more.is_empty() {
        text.push(' ');
    }
    text.push_str(more);
}

/// The model's text without its marks for what it couldn't read, and on one line: what is typed
/// must never press Enter.
fn clean(text: &str) -> String {
    text.replace("<unk>", "").split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds of a tone, or of silence at 0.
    fn tone(secs: f32, loud: f32) -> Vec<f32> {
        (0..(secs * RATE as f32) as usize).map(|i| (i as f32 * 0.3).sin() * loud).collect()
    }

    #[test]
    fn long_sound_is_parted_in_a_pause() {
        assert_eq!(cut(&tone(11.0, 0.3)), None, "short enough");
        assert_eq!(cut(&tone(15.0, 0.3)), None, "no pause yet");
        let paused = [tone(8.0, 0.3), tone(0.6, 0.0), tone(6.0, 0.3)].concat();
        let at = cut(&paused).unwrap() as f32 / RATE as f32;
        assert!((8.0..8.6).contains(&at), "{at}");
        assert!(cut(&tone(21.0, 0.3)).is_some(), "parted without one in the end");
        let at = cut(&[tone(5.0, 0.3), tone(0.9, 0.0), tone(1.0, 0.3)].concat()).unwrap() as f32 / RATE as f32;
        assert!((5.2..5.7).contains(&at), "a clear pause parts it sooner: {at}");
        assert_eq!(cut(&[tone(2.0, 0.3), tone(0.9, 0.0), tone(1.0, 0.3)].concat()), None, "too short for that");
    }

    #[test]
    fn silence_is_not_read_and_quiet_speech_is_raised() {
        assert!(level(&tone(2.0, 0.001)).is_none());
        assert!(level(&[]).is_none());
        let raised = level(&tone(2.0, 0.04)).unwrap();
        assert!(raised.iter().fold(0.0f32, |p, s| p.max(s.abs())) > 0.5);
    }

    #[test]
    fn what_is_typed_never_presses_enter() {
        assert_eq!(clean(" rm -rf\n\r\x1b[A <unk> it\t"), "rm -rf [A it");
        let mut text = clean("Καλημέρα.");
        join(&mut text, "");
        join(&mut text, "Hi");
        assert_eq!(text, "Καλημέρα. Hi");
    }
}
