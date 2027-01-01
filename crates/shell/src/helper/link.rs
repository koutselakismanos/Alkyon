//! One conversation with Claude Code or Codex, through the interface each has for other programs:
//! a question goes to a copy that can only read, a request goes on in the conversation itself, and
//! what it wants permission for comes here to be answered by the user.

use super::find::{self, Project, Tool};
use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::rc::Rc;

/// Something the tool may only do if the user says so.
#[derive(Clone, Debug, PartialEq)]
pub struct Permit {
    id: Value,
    pub title: String,
    /// All of what it would do, as the answer depends on it.
    pub detail: String,
    input: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A new message begins; what was said before was on the way to it.
    Fresh,
    Text(String),
    Doing(String),
    Permit(Permit),
    /// A permission that is no longer asked for.
    Settled(Value),
    Done(Option<String>),
    SignedOut,
    Trouble(String),
}

impl Permit {
    pub fn is(&self, id: &Value) -> bool {
        self.id == *id
    }
}

pub struct Link {
    tool: Tool,
    child: gio::Subprocess,
    input: gio::OutputStream,
    /// Codex: the conversation's id once it's open, and what to say in it then.
    thread: RefCell<Option<String>>,
    unsaid: RefCell<Option<String>>,
    /// Codex: the files each change under way is about, for its permission.
    changes: RefCell<HashMap<String, String>>,
    count: Cell<i64>,
    over: Cell<bool>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.child.force_exit();
    }
}

const ASKED: &str = "This message comes from the user's desktop helper: they said it aloud or typed it in a small bubble, and it may name this project or you. Speech to text can mishear words. They see only your last message there, so end with the answer or the result first, in one to three short sentences of plain text without Markdown, in the language they used.";
const READS: &str = " They only want to know something: answer from this conversation and by reading files. You can't change anything here.";

pub fn hello() -> Value {
    json!({ "method": "initialize", "id": 0, "params": { "clientInfo": { "name": "alkyon", "title": "Alkyon", "version": env!("CARGO_PKG_VERSION") } } })
}

fn claude_args(project: &Project, asks: bool) -> Vec<OsString> {
    let mut argv: Vec<OsString> = Vec::new();
    let mut add = |list: &[&str]| argv.extend(list.iter().map(OsString::from));
    add(&["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]);
    if !project.talk.is_empty() {
        add(&["--resume", &project.talk]);
    }
    if asks {
        // Not kept: a question leaves no trace in the project's list of conversations.
        add(&["--no-session-persistence", "--permission-mode", "dontAsk", "--tools", "Read,Grep,Glob", "--strict-mcp-config"]);
    } else {
        add(&["--permission-prompt-tool", "stdio", "--disallowedTools", "AskUserQuestion"]);
    }
    if !project.talk.is_empty() && (asks || project.open) {
        add(&["--fork-session"]);
    }
    let system = format!("{ASKED}{}", if asks { READS } else { "" });
    add(&["--append-system-prompt", &system]);
    argv
}

/// Opens (or copies, or begins) the project's conversation in Codex.
fn codex_open(project: &Project, asks: bool) -> Value {
    let mut params = json!({ "cwd": project.dir, "developerInstructions": format!("{ASKED}{}", if asks { READS } else { "" }) });
    if asks {
        params["sandbox"] = "read-only".into();
        params["approvalPolicy"] = "never".into();
    }
    let method = if project.talk.is_empty() {
        if asks { params["ephemeral"] = true.into(); }
        "thread/start"
    } else {
        params["threadId"] = project.talk.clone().into();
        params["excludeTurns"] = true.into();
        if asks || project.open {
            params["ephemeral"] = asks.into();
            "thread/fork"
        } else {
            "thread/resume"
        }
    };
    json!({ "method": method, "id": 1, "params": params })
}

impl Link {
    /// Starts the tool in the project's folder and says `text`. `heard` gets what comes back.
    pub fn open(project: &Project, asks: bool, text: &str, heard: impl Fn(Event) + 'static) -> Result<Rc<Link>, String> {
        let program = find::program(project.tool).ok_or_else(|| format!("{} isn't installed on this computer", match project.tool { Tool::Claude => "Claude Code", Tool::Codex => "Codex" }))?;
        let mut argv = find::through(&program);
        match project.tool {
            Tool::Claude => argv.extend(claude_args(project, asks)),
            Tool::Codex => argv.push("app-server".into()),
        }
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(OsString::as_os_str).collect();
        // Codex logs a lot on its error output, which isn't for anyone here.
        let errors = if project.tool == Tool::Claude { gio::SubprocessFlags::STDERR_MERGE } else { gio::SubprocessFlags::STDERR_SILENCE };
        let child = crate::child::spawn_in(&project.dir, &argv, gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | errors).map_err(|e| e.to_string())?;
        let (Some(input), Some(output)) = (child.stdin_pipe(), child.stdout_pipe()) else { return Err("It couldn't be reached".into()) };
        let link = Rc::new(Link {
            tool: project.tool, child, input,
            thread: RefCell::default(), unsaid: RefCell::default(), changes: RefCell::default(),
            count: Cell::new(1), over: Cell::new(false),
        });
        if project.tool == Tool::Codex {
            link.send(&hello())?;
            link.send(&json!({ "method": "initialized", "params": {} }))?;
            link.send(&codex_open(project, asks))?;
        }
        link.say(text)?;
        let weak = Rc::downgrade(&link);
        glib::spawn_future_local(async move {
            let lines = gio::DataInputStream::new(&output);
            // The last line that wasn't JSON, which is where an error message lands.
            let mut last = String::new();
            while let Ok(Some(line)) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
                let Some(link) = weak.upgrade() else { return };
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    if !line.trim().is_empty() { last = line.chars().take(160).collect(); }
                    continue;
                };
                let events = match link.tool {
                    Tool::Claude => link.claude(&v),
                    Tool::Codex => link.codex(&v),
                };
                drop(link);
                events.into_iter().for_each(&heard);
            }
            let Some(link) = weak.upgrade() else { return };
            link.over.set(true);
            drop(link);
            heard(Event::Trouble(if last.is_empty() { "It stopped before it was done".into() } else { last }));
        });
        Ok(link)
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.identifier().and_then(|i| i.parse().ok())
    }

    /// Whether more can be said in it.
    pub fn alive(&self) -> bool {
        !self.over.get()
    }

    fn send(&self, v: &Value) -> Result<(), String> {
        // What people say is far shorter than what a pipe holds, so this doesn't wait.
        self.input.write_all(format!("{v}\n").as_bytes(), gio::Cancellable::NONE).map(|_| ()).map_err(|_| "It stopped. Try again".to_string())
    }

    pub fn say(&self, text: &str) -> Result<(), String> {
        match self.tool {
            Tool::Claude => self.send(&json!({ "type": "user", "message": { "role": "user", "content": text } })),
            Tool::Codex => match self.thread.borrow().as_ref() {
                Some(thread) => {
                    self.count.set(self.count.get() + 1);
                    self.send(&json!({ "method": "turn/start", "id": self.count.get(), "params": { "threadId": thread, "input": [{ "type": "text", "text": text }] } }))
                }
                None => {
                    *self.unsaid.borrow_mut() = Some(text.into());
                    Ok(())
                }
            },
        }
    }

    pub fn answer(&self, permit: &Permit, yes: bool) -> Result<(), String> {
        match self.tool {
            Tool::Claude => {
                let said = if yes { json!({ "behavior": "allow", "updatedInput": permit.input }) } else { json!({ "behavior": "deny", "message": "The user said no to this." }) };
                self.send(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": permit.id, "response": said } }))
            }
            Tool::Codex => self.send(&json!({ "id": permit.id, "result": { "decision": if yes { "accept" } else { "decline" } } })),
        }
    }

    /// A line of `claude -p --output-format stream-json`.
    fn claude(&self, v: &Value) -> Vec<Event> {
        // What its own helpers say isn't said to the user.
        if v["parent_tool_use_id"].is_string() {
            return Vec::new();
        }
        match v["type"].as_str() {
            Some("stream_event") => {
                let e = &v["event"];
                if e["type"] == "content_block_start" && e["content_block"]["type"] == "text" {
                    vec![Event::Fresh]
                } else if e["delta"]["type"] == "text_delta" {
                    vec![Event::Text(e["delta"]["text"].as_str().unwrap_or_default().into())]
                } else {
                    Vec::new()
                }
            }
            Some("assistant") => v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use").map(|b| Event::Doing(step(b["name"].as_str().unwrap_or_default(), &b["input"]))).collect(),
            Some("control_request") => {
                let (id, r) = (v["request_id"].clone(), &v["request"]);
                if r["subtype"] == "can_use_tool" {
                    let (title, detail) = wants(r["tool_name"].as_str().unwrap_or_default(), &r["input"]);
                    return vec![Event::Permit(Permit { id, title, detail, input: r["input"].clone() })];
                }
                let _ = self.send(&json!({ "type": "control_response", "response": { "subtype": "error", "request_id": id, "error": "Not supported" } }));
                Vec::new()
            }
            Some("control_cancel_request") => vec![Event::Settled(v["request_id"].clone())],
            Some("result") => vec![match crate::ask::claude_line(&v.to_string()) {
                crate::ask::Said::Done(text) => Event::Done(Some(text).filter(|t| !t.trim().is_empty())),
                crate::ask::Said::Trouble(crate::ask::Trouble::SignedOut) => Event::SignedOut,
                crate::ask::Said::Trouble(crate::ask::Trouble::Failed(why)) => Event::Trouble(why),
                _ => Event::Trouble("Claude stopped".into()),
            }],
            _ => Vec::new(),
        }
    }

    /// A message of `codex app-server`.
    fn codex(&self, v: &Value) -> Vec<Event> {
        let p = &v["params"];
        let Some(method) = v["method"].as_str() else {
            if let Some(why) = v["error"]["message"].as_str() {
                return vec![codex_trouble(why)];
            }
            if v["id"] == 1 && let Some(id) = v["result"]["thread"]["id"].as_str() {
                *self.thread.borrow_mut() = Some(id.into());
                let unsaid = self.unsaid.borrow_mut().take();
                if let Some(text) = unsaid && let Err(e) = self.say(&text) {
                    return vec![Event::Trouble(e)];
                }
            }
            return Vec::new();
        };
        let item = &p["item"];
        match method {
            "item/agentMessage/delta" => vec![Event::Text(p["delta"].as_str().unwrap_or_default().into())],
            "item/started" => match item["type"].as_str() {
                Some("agentMessage") => vec![Event::Fresh],
                Some("commandExecution") => vec![Event::Doing("Running a command".into())],
                Some("fileChange") => {
                    let list = item["changes"].as_array().map(|c| c.iter().map(|c| format!("{}\n{}", c["path"].as_str().unwrap_or_default(), c["diff"].as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n")).unwrap_or_default();
                    self.changes.borrow_mut().insert(item["id"].as_str().unwrap_or_default().into(), list);
                    vec![Event::Doing("Changing files".into())]
                }
                Some("webSearch") => vec![Event::Doing("Searching the web".into())],
                Some("mcpToolCall" | "dynamicToolCall") => vec![Event::Doing(format!("Using {}", item["tool"].as_str().unwrap_or("a tool")))],
                _ => Vec::new(),
            },
            "item/commandExecution/requestApproval" => {
                let reason = p["reason"].as_str().filter(|r| !r.is_empty());
                let detail = [reason, p["command"].as_str(), p["networkApprovalContext"]["host"].as_str()].into_iter().flatten().collect::<Vec<_>>().join("\n");
                let title = if p["command"].is_string() { "Run a command?" } else { "Go online?" };
                vec![Event::Permit(Permit { id: v["id"].clone(), title: title.into(), detail, input: Value::Null })]
            }
            "item/fileChange/requestApproval" => {
                let changes = self.changes.borrow().get(p["itemId"].as_str().unwrap_or_default()).cloned().unwrap_or_default();
                let root = p["grantRoot"].as_str().map(|r| format!("And anything else in {r}"));
                let detail = [p["reason"].as_str().map(str::to_string), root, Some(changes)].into_iter().flatten().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
                vec![Event::Permit(Permit { id: v["id"].clone(), title: "Change files?".into(), detail, input: Value::Null })]
            }
            "serverRequest/resolved" => vec![Event::Settled(p["requestId"].clone())],
            "turn/completed" => match p["turn"]["status"].as_str() {
                Some("failed") => vec![codex_trouble(p["turn"]["error"]["message"].as_str().unwrap_or("Codex stopped"))],
                Some("interrupted") => vec![Event::Trouble("It was stopped".into())],
                _ => vec![Event::Done(None)],
            },
            // Anything else it asks for can't be answered here, and it has to hear that to go on.
            _ if !v["id"].is_null() => {
                let _ = self.send(&json!({ "id": v["id"], "error": { "code": -32601, "message": "Not supported by this client" } }));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

fn codex_trouble(why: &str) -> Event {
    let low = why.to_lowercase();
    if ["401", "unauthorized", "log in", "login", "sign in"].iter().any(|w| low.contains(w)) {
        return Event::SignedOut;
    }
    Event::Trouble(why.trim().lines().next().unwrap_or_default().chars().take(160).collect())
}

fn file_in(input: &Value) -> Option<String> {
    let path = input["file_path"].as_str().or(input["notebook_path"].as_str()).or(input["path"].as_str())?;
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned())
}

/// What Claude is at, in a few words.
fn step(tool: &str, input: &Value) -> String {
    match tool {
        "Bash" => input["description"].as_str().filter(|d| !d.is_empty()).map_or_else(|| "Running a command".into(), |d| d.chars().take(80).collect()),
        "Read" => file_in(input).map_or_else(|| "Reading".into(), |f| format!("Reading {f}")),
        "Edit" | "Write" | "NotebookEdit" => file_in(input).map_or_else(|| "Writing".into(), |f| format!("Changing {f}")),
        "Grep" | "Glob" => "Looking through the files".into(),
        "WebSearch" | "WebFetch" => "Looking on the web".into(),
        "Task" | "Agent" => "Handing out a part of it".into(),
        _ => "Working".into(),
    }
}

/// The question to the user for a tool Claude wants to use, and all of what it would do with it.
fn wants(tool: &str, input: &Value) -> (String, String) {
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    match tool {
        "Bash" => ("Run a command?".into(), text("command").into()),
        "Write" => ("Write a file?".into(), format!("{}\n{}", text("file_path"), text("content"))),
        "Edit" => ("Change a file?".into(), format!("{}\n- {}\n+ {}", text("file_path"), text("old_string"), text("new_string"))),
        "Read" => ("Read a file?".into(), text("file_path").into()),
        "WebFetch" => ("Open a web page?".into(), text("url").into()),
        "ExitPlanMode" => ("Go ahead with this plan?".into(), text("plan").into()),
        _ => (format!("Use {}?", tool.trim_start_matches("mcp__").replace("__", " ")), serde_json::to_string_pretty(input).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::find::Doing;

    fn project(tool: Tool, talk: &str, open: bool) -> Project {
        Project { tool, dir: "/w/charger".into(), name: "charger".into(), talk: talk.into(), title: String::new(), stamp: 0, doing: Doing::Nothing, open }
    }

    #[test]
    fn a_question_goes_to_a_copy_that_can_only_read() {
        let args = |p: &Project, asks| claude_args(p, asks).iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let q = args(&project(Tool::Claude, "abc", false), true);
        for a in ["--fork-session", "--no-session-persistence", "Read,Grep,Glob", "dontAsk"] {
            assert!(q.iter().any(|x| x == a), "{a}");
        }
        assert!(!q.iter().any(|x| x == "stdio"));
        let c = codex_open(&project(Tool::Codex, "abc", false), true);
        assert_eq!((c["method"].as_str(), c["params"]["sandbox"].as_str(), c["params"]["ephemeral"].as_bool()), (Some("thread/fork"), Some("read-only"), Some(true)));
    }

    #[test]
    fn a_request_goes_on_in_the_conversation_unless_it_is_open_elsewhere() {
        let has = |p: &Project, a: &str| claude_args(p, false).iter().any(|x| x == a);
        assert!(!has(&project(Tool::Claude, "abc", false), "--fork-session"));
        assert!(has(&project(Tool::Claude, "abc", true), "--fork-session"));
        assert!(!has(&project(Tool::Claude, "", true), "--resume"));
        assert!(has(&project(Tool::Claude, "abc", true), "stdio"));
        assert_eq!(codex_open(&project(Tool::Codex, "abc", false), false)["method"], "thread/resume");
        assert_eq!(codex_open(&project(Tool::Codex, "abc", true), false)["method"], "thread/fork");
        assert_eq!(codex_open(&project(Tool::Codex, "", false), false)["method"], "thread/start");
    }

    #[test]
    fn a_permission_shows_all_of_what_it_is_for() {
        let long = format!("echo {} && rm -rf ~/work", "a".repeat(5000));
        assert_eq!(wants("Bash", &json!({ "command": long })), ("Run a command?".into(), long));
        let (title, detail) = wants("mcp__mail__send", &json!({ "to": "someone" }));
        assert_eq!(title, "Use mail send?");
        assert!(detail.contains("someone"));
    }
}
