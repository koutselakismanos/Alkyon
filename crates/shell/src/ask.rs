//! Quick ask: runs the answerer (curl to Ollama, or Claude Code) and hands on its text as it
//! arrives. The question only ever goes over stdin.

use gtk::{gio, glib, prelude::*};
use kit::ask::Who;
use kit::fuzzy::fold;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(90);
pub const CHAT: &str = "http://127.0.0.1:11434/api/chat";
const LOAD: &str = "http://127.0.0.1:11434/api/generate";
/// Loading and asking must agree on it, or Ollama loads the model a second time.
const CONTEXT: u32 = 2048;

#[derive(Clone, PartialEq, Debug)]
pub enum Trouble {
    Missing,
    SignedOut,
    Failed(String),
}

/// What one line of an answerer's output says.
#[derive(PartialEq, Debug)]
pub enum Said {
    Nothing,
    Text(String),
    /// The end, with the text that line carried: Ollama's last piece, Claude's whole answer.
    Done(String),
    Trouble(Trouble),
}

/// Kills the child when the answer is dropped.
struct Guard(gio::Subprocess);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.force_exit();
    }
}

/// Asks `who`, calling `heard` with each new piece of the answer.
pub async fn answer(who: Who, question: String, heard: impl Fn(&str)) -> Result<(), Trouble> {
    glib::future_with_timeout(LIMIT, run(who, question, heard)).await.unwrap_or_else(|_| Err(Trouble::Failed("It took too long".into())))
}

fn failed(why: &str) -> Trouble {
    Trouble::Failed(why.trim().lines().next().unwrap_or("").chars().take(160).collect())
}

pub fn curl(url: &str) -> [&OsStr; 14] {
    ["curl", "-sS", "-N", "--max-time", "90", "--noproxy", "127.0.0.1", "-H", "Content-Type: application/json", "--data-binary", "@-", "-w", "\\n", url]
        .map(OsStr::new)
}

fn prompt() -> String {
    let today = glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d")).map(|d| d.to_string()).unwrap_or_default();
    format!("You answer quick questions inside a desktop search box. Today is {today}. Reply with the answer first, in one to three short sentences of plain text: no Markdown, no lists, no greeting. You can't look anything up or see this computer. If you are not sure, or the answer needs current information, say so. Answer in the language of the question.")
}

async fn send(child: &gio::Subprocess, body: String) {
    let Some(pipe) = child.stdin_pipe() else { return };
    // A child that has already given up says why on its output.
    let _ = pipe.write_all_future(body.into_bytes(), glib::Priority::DEFAULT).await;
    let _ = pipe.close_future(glib::Priority::DEFAULT).await;
}

async fn run(who: Who, question: String, heard: impl Fn(&str)) -> Result<(), Trouble> {
    // Errors are merged into the output, which is read to the end, so they can't block.
    let flags = gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE;
    let local = matches!(who, Who::Local(_));
    let (child, body) = match &who {
        Who::Local(model) => {
            let body = json!({
                "model": model, "stream": true, "think": false, "keep_alive": "5m",
                "messages": [{ "role": "system", "content": prompt() }, { "role": "user", "content": question }],
                "options": { "num_ctx": CONTEXT, "num_predict": 400, "temperature": 0.2 },
            });
            (crate::child::spawn(&curl(CHAT), flags), body.to_string())
        }
        Who::Claude(model) => {
            let program = glib::find_program_in_path("claude").or_else(|| Some(glib::home_dir().join(".local/bin/claude")).filter(|p| p.is_file())).ok_or(Trouble::Missing)?;
            // An empty directory of its own, so no project's files are loaded.
            let dir = glib::user_cache_dir().join("alkyon");
            std::fs::create_dir_all(&dir).map_err(|e| failed(&e.to_string()))?;
            let system = prompt();
            let mut argv = vec![program.as_os_str()];
            argv.extend(["-p", "--model", model, "--effort", "low", "--tools", "", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands", "--no-session-persistence", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--system-prompt", &system].map(OsStr::new));
            (crate::child::spawn_in(&dir, &argv, flags), question)
        }
    };
    let child = Guard(child.map_err(|e| failed(&e.to_string()))?);
    send(&child.0, body).await;
    let Some(out) = child.0.stdout_pipe() else { return Err(failed("No output")) };
    let lines = gio::DataInputStream::new(&out);
    let mut any = false;
    // The last line that wasn't JSON, which is where an error message lands.
    let mut last = String::new();
    while let Some(line) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await.map_err(|e| failed(&e.to_string()))? {
        match if local { local_line(&line) } else { claude_line(&line) } {
            Said::Nothing => {
                if !line.trim().is_empty() && !line.starts_with('{') {
                    last = line.to_string();
                }
            }
            Said::Text(text) => {
                any |= !text.trim().is_empty();
                heard(&text);
            }
            Said::Done(text) => {
                if (local || !any) && !text.is_empty() {
                    any |= !text.trim().is_empty();
                    heard(&text);
                }
                return if any { Ok(()) } else { Err(failed("No answer came back")) };
            }
            Said::Trouble(trouble) => return Err(trouble),
        }
    }
    let _ = child.0.wait_future().await;
    // curl's 7: nothing is listening.
    if local && child.0.has_exited() && child.0.exit_status() == 7 {
        return Err(Trouble::Missing);
    }
    Err(failed(if last.is_empty() { "The answer was cut short" } else { &last }))
}

/// A line of Ollama's /api/chat stream.
pub fn local_line(line: &str) -> Said {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Said::Nothing };
    if let Some(error) = v["error"].as_str() {
        return Said::Trouble(if error.contains("not found") { Trouble::Missing } else { failed(error) });
    }
    let text = v["message"]["content"].as_str().unwrap_or_default().to_string();
    if v["done"].as_bool() == Some(true) {
        Said::Done(text)
    } else if text.is_empty() {
        Said::Nothing
    } else {
        Said::Text(text)
    }
}

/// A line of `claude -p --output-format stream-json`.
pub fn claude_line(line: &str) -> Said {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Said::Nothing };
    match v["type"].as_str() {
        Some("stream_event") if v["event"]["delta"]["type"] == "text_delta" => Said::Text(v["event"]["delta"]["text"].as_str().unwrap_or_default().into()),
        Some("result") => {
            let result = v["result"].as_str().unwrap_or_default();
            if v["is_error"].as_bool() != Some(true) {
                return Said::Done(result.into());
            }
            let low = result.to_lowercase();
            Said::Trouble(if ["sign in", "log in", "login", "authentic"].iter().any(|w| low.contains(w)) {
                Trouble::SignedOut
            } else if result.trim().is_empty() {
                failed(v["subtype"].as_str().unwrap_or("Claude stopped"))
            } else {
                failed(result)
            })
        }
        _ => Said::Nothing,
    }
}

/// Has Ollama load the model while the question is typed.
pub fn warm(model: &str) {
    let body = json!({ "model": model, "keep_alive": "5m", "options": { "num_ctx": CONTEXT } }).to_string();
    let Ok(child) = crate::child::spawn(&curl(LOAD), gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE) else { return };
    glib::spawn_future_local(async move {
        send(&child, body).await;
        let _ = child.wait_future().await;
    });
}

/// The answer without the Markdown a model slips in anyway.
pub fn plain(text: &str) -> String {
    let kept: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
    kept.join("\n").replace("**", "").replace('`', "").trim().to_string()
}

fn greek_unaccented(word: &str) -> String {
    word.chars()
        .map(|c| match c {
            'ά' => 'α',
            'έ' => 'ε',
            'ή' => 'η',
            'ί' | 'ϊ' | 'ΐ' => 'ι',
            'ό' => 'ο',
            'ύ' | 'ϋ' | 'ΰ' => 'υ',
            'ώ' => 'ω',
            c => c,
        })
        .collect()
}

/// Whether what's typed reads like a question, in English or Greek.
pub fn is_question(text: &str) -> bool {
    const ENGLISH: [&str; 14] = ["who", "what", "when", "where", "why", "how", "which", "is", "are", "can", "does", "do", "should", "will"];
    const GREEK: [&str; 13] = ["ποιος", "ποια", "ποιο", "ποιοι", "τι", "ποτε", "που", "γιατι", "πως", "ποσο", "ποσα", "ποσοι", "ποσες"];
    let text = text.trim();
    let words = text.split_whitespace().count();
    // ';' is how Greek asks.
    if words >= 2 && text.ends_with(['?', ';', '\u{37e}']) {
        return true;
    }
    if words < 3 {
        return false;
    }
    let first = fold(text.split_whitespace().next().unwrap_or(""));
    let first = first.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
    ENGLISH.contains(&first) || GREEK.contains(&greek_unaccented(first).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_lines_give_text_the_end_and_trouble() {
        assert_eq!(local_line(r#"{"message":{"role":"assistant","content":"Hi"},"done":false}"#), Said::Text("Hi".into()));
        assert_eq!(local_line(r#"{"message":{"content":""},"done":true}"#), Said::Done(String::new()));
        assert_eq!(local_line(r#"{"error":"model 'x' not found"}"#), Said::Trouble(Trouble::Missing));
        assert_eq!(local_line(r#"{"error":"out of memory\nmore"}"#), Said::Trouble(Trouble::Failed("out of memory".into())));
        assert_eq!(local_line(""), Said::Nothing);
        assert_eq!(local_line("curl: (7) Failed to connect"), Said::Nothing);
    }

    #[test]
    fn claude_lines_give_text_the_end_and_trouble() {
        assert_eq!(claude_line(r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}"#), Said::Text("Hi".into()));
        assert_eq!(claude_line(r#"{"type":"stream_event","event":{"delta":{"type":"thinking_delta","thinking":"hm"}}}"#), Said::Nothing);
        assert_eq!(claude_line(r#"{"type":"assistant","message":{}}"#), Said::Nothing);
        assert_eq!(claude_line(r#"{"type":"result","is_error":false,"result":"Hi"}"#), Said::Done("Hi".into()));
        for said in ["Not logged in · Please run /login", "Please Sign In", "Failed to authenticate"] {
            let line = json!({ "type": "result", "is_error": true, "result": said }).to_string();
            assert_eq!(claude_line(&line), Said::Trouble(Trouble::SignedOut), "{said}");
        }
        let line = json!({ "type": "result", "is_error": true, "result": format!("{}\nmore", "é".repeat(200)) }).to_string();
        assert_eq!(claude_line(&line), Said::Trouble(Trouble::Failed("é".repeat(160))));
    }

    #[test]
    fn plain_drops_markdown_and_keeps_the_words() {
        assert_eq!(plain("  Use **`ls -a`** here.\n"), "Use ls -a here.");
        assert_eq!(plain("```sh\nls\n```\n"), "ls");
        assert_eq!(plain("2 * 3"), "2 * 3");
    }

    #[test]
    fn questions_are_told_from_searches_in_english_and_greek() {
        for q in ["rust borrow?", "what is rust", "What's the time", "how do I exit vim", "Is it raining", "τι είναι αυτό", "Πού είναι η Αθήνα", "πώς λέγεται αυτό", "τι ώρα;", "τι ώρα\u{37e}", "ΓΙΑΤΊ ΒΡΈΧΕΙ ΤΏΡΑ"] {
            assert!(is_question(q), "{q}");
        }
        for q in ["firefox", "what?", "what is", "open the files", "whatever you like", "τι είναι", "αυτό είναι καλό", ""] {
            assert!(!is_question(q), "{q}");
        }
    }
}
