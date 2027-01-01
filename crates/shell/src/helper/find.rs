//! The Claude Code and Codex projects on this computer, and which of them a spoken sentence means.

use kit::fuzzy::fold;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Claude,
    Codex,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Claude => "Claude",
            Tool::Codex => "Codex",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Tool::Claude => "claude",
            Tool::Codex => "codex",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Doing {
    Nothing,
    Working,
    /// It has a question or wants a permission, in the window it runs in.
    Waiting,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Project {
    pub tool: Tool,
    pub dir: PathBuf,
    pub name: String,
    /// Its latest conversation.
    pub talk: String,
    pub title: String,
    /// When that was last written to, in seconds.
    pub stamp: i64,
    pub doing: Doing,
    /// The conversation is open somewhere else, so writing into it would mix two up.
    pub open: bool,
}

/// Most projects that are looked at, the latest first.
const MOST: usize = 40;
/// A Codex conversation written to this recently counts as open: Codex doesn't say.
const FRESH: i64 = 90;

fn now() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Where the tool's command is. Their installers use folders that a login session's PATH can lack.
pub fn program(tool: Tool) -> Option<PathBuf> {
    let name = tool.command();
    let home = gtk::glib::home_dir();
    gtk::glib::find_program_in_path(name).or_else(|| {
        let mut dirs: Vec<PathBuf> = [".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin", ".volta/bin", ".cargo/bin", ".local/share/pnpm", ".local/share/mise/shims"].iter().map(|d| home.join(d)).collect();
        if let Ok(list) = std::fs::read_dir(home.join(".nvm/versions/node")) {
            dirs.extend(list.flatten().map(|e| e.path().join("bin")));
        }
        dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
    })
}

pub fn any_tool() -> bool {
    [Tool::Claude, Tool::Codex].into_iter().any(|t| program(t).is_some())
}

/// The start of a command line that runs `program` with its own folder on PATH, where the
/// node that runs it may be.
pub fn through(program: &Path) -> Vec<OsString> {
    let mut path = OsString::from("PATH=");
    path.push(program.parent().unwrap_or(Path::new("/usr/bin")));
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin".into()));
    vec!["env".into(), path, program.into()]
}

fn command(program: &Path) -> Command {
    let argv = through(program);
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]);
    c
}

/// What people call the project in `dir`: its folder, or the repository a Claude worktree is of.
fn name_of(dir: &Path) -> String {
    let text = dir.to_string_lossy();
    let main = text.split("/.claude/worktrees/").next().unwrap_or(&text);
    Path::new(main).file_name().map_or_else(|| "Home".into(), |n| n.to_string_lossy().into_owned())
}

/// Every project, the latest first. `ours` are processes of the helper's own, which don't count
/// as open somewhere else. Reads files and starts programs, so not for the main thread.
pub fn all(ours: &[u32]) -> Vec<Project> {
    let codex = std::thread::spawn(|| program(Tool::Codex).map(|p| codex(&p)).unwrap_or_default());
    let mut list = program(Tool::Claude).map(|p| claude(&p, ours)).unwrap_or_default();
    list.extend(codex.join().unwrap_or_default());
    list.retain(|p| p.dir.is_dir());
    list.sort_by_key(|p| std::cmp::Reverse(p.stamp));
    list
}

fn claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| gtk::glib::home_dir().join(".claude"))
}

/// The Claude sessions running now that have a question or wait for a permission.
pub fn waiting(ours: &[u32]) -> usize {
    // Nothing runs without a file in there, and looking is far cheaper than asking.
    if !std::fs::read_dir(claude_dir().join("sessions")).is_ok_and(|mut d| d.next().is_some()) {
        return 0;
    }
    let Some(program) = program(Tool::Claude) else { return 0 };
    sessions(&program).iter().filter(|s| !is_ours(s, ours) && doing(s) == Doing::Waiting).count()
}

fn sessions(program: &Path) -> Vec<Value> {
    let Ok(out) = command(program).args(["agents", "--json"]).stdin(Stdio::null()).stderr(Stdio::null()).output() else { return Vec::new() };
    serde_json::from_slice(&out.stdout).unwrap_or_default()
}

fn is_ours(session: &Value, ours: &[u32]) -> bool {
    session["pid"].as_u64().is_some_and(|p| ours.iter().any(|o| u64::from(*o) == p))
}

fn doing(session: &Value) -> Doing {
    match (session["status"].as_str(), session["state"].as_str()) {
        (Some("waiting"), _) | (_, Some("blocked")) => Doing::Waiting,
        (Some("busy"), _) => Doing::Working,
        (None, Some("working")) => Doing::Working,
        _ => Doing::Nothing,
    }
}

fn stamp(path: &Path) -> i64 {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

fn claude(program: &Path, ours: &[u32]) -> Vec<Project> {
    let mut found: Vec<(i64, PathBuf)> = std::fs::read_dir(claude_dir().join("projects")).map(|dirs| {
        dirs.flatten().filter_map(|d| {
            let files = std::fs::read_dir(d.path()).ok()?;
            files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "jsonl")).map(|p| (stamp(&p), p)).max()
        }).collect()
    }).unwrap_or_default();
    found.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    found.truncate(MOST);
    let mut list: Vec<Project> = Vec::new();
    for (at, path) in found {
        let Some((dir, title)) = read_talk(&path) else { continue };
        // The folder of a conversation can be a part of one already here.
        if list.iter().any(|p| p.dir == dir) {
            continue;
        }
        let talk = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        list.push(Project { tool: Tool::Claude, name: name_of(&dir), dir, talk, title, stamp: at, doing: Doing::Nothing, open: false });
    }
    for s in sessions(program).iter().filter(|s| !is_ours(s, ours)) {
        let Some(dir) = s["cwd"].as_str().map(PathBuf::from) else { continue };
        let (id, name) = (s["sessionId"].as_str().unwrap_or_default(), s["name"].as_str().unwrap_or_default());
        let at = match list.iter().position(|p| p.dir == dir) {
            Some(at) => at,
            None => {
                // Just opened: nothing has been said in it yet.
                list.push(Project { tool: Tool::Claude, name: name_of(&dir), dir, talk: String::new(), title: name.into(), stamp: s["startedAt"].as_i64().unwrap_or(0) / 1000, doing: Doing::Nothing, open: false });
                list.len() - 1
            }
        };
        let p = &mut list[at];
        p.open |= s["pid"].is_u64() && id == p.talk;
        // Of several, the one that needs someone counts most.
        p.doing = match (p.doing, doing(s)) {
            (Doing::Waiting, _) | (_, Doing::Waiting) => Doing::Waiting,
            (Doing::Working, _) | (_, Doing::Working) => Doing::Working,
            _ => Doing::Nothing,
        };
    }
    list
}

/// Where a Claude conversation took place, from its beginning, and what it's about, from its end.
fn read_talk(path: &Path) -> Option<(PathBuf, String)> {
    const PART: u64 = 256 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = Vec::new();
    Read::by_ref(&mut file).take(PART).read_to_end(&mut head).ok()?;
    let size = file.metadata().ok()?.len();
    let mut tail = Vec::new();
    if size > PART {
        file.seek(SeekFrom::Start(size.saturating_sub(PART).max(PART))).ok()?;
        file.take(PART).read_to_end(&mut tail).ok()?;
    }
    talk_says(&String::from_utf8_lossy(&head), &String::from_utf8_lossy(&tail))
}

fn talk_says(head: &str, tail: &str) -> Option<(PathBuf, String)> {
    let mut dir = None;
    // A title someone gave beats one made up, which beats the last thing asked.
    let mut title = (0, String::new());
    for line in head.lines().chain(tail.lines()) {
        let titled = ["custom-title", "ai-title", "last-prompt", "\"summary\""].iter().any(|t| line.contains(t));
        if !titled && (dir.is_some() || !line.contains("\"cwd\"")) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if dir.is_none() {
            dir = v["cwd"].as_str().filter(|d| d.starts_with('/')).map(PathBuf::from);
        }
        let (weight, key) = match v["type"].as_str() {
            Some("custom-title") => (3, "customTitle"),
            Some("ai-title") => (2, "aiTitle"),
            Some("summary") => (2, "summary"),
            Some("last-prompt") => (1, "lastPrompt"),
            _ => continue,
        };
        if let Some(text) = v[key].as_str().and_then(|t| t.trim().lines().next()).filter(|t| !t.is_empty())
            && weight >= title.0
        {
            title = (weight, text.chars().take(120).collect());
        }
    }
    dir.map(|d| (d, title.1))
}

/// Asks Codex itself, through the interface it has for other programs.
fn codex(program: &Path) -> Vec<Project> {
    let Ok(mut child) = command(program).arg("app-server").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return Vec::new() };
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else { return Vec::new() };
    let ask = [
        super::link::hello(),
        json!({ "method": "initialized", "params": {} }),
        json!({ "method": "thread/list", "id": 1, "params": { "limit": 60, "sortKey": "updated_at", "sourceKinds": ["cli", "vscode", "exec", "appServer"] } }),
    ];
    for line in ask {
        let _ = writeln!(input, "{line}");
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && v["id"] == 1
            {
                let _ = tx.send(v);
                return;
            }
        }
    });
    let answer = rx.recv_timeout(Duration::from_secs(6)).unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    codex_list(&answer, now())
}

fn codex_list(answer: &Value, now: i64) -> Vec<Project> {
    let mut list: Vec<Project> = Vec::new();
    for t in answer["result"]["data"].as_array().into_iter().flatten() {
        let (Some(id), Some(dir)) = (t["id"].as_str(), t["cwd"].as_str().map(PathBuf::from)) else { continue };
        if t["parentThreadId"].is_string() || list.iter().any(|p| p.dir == dir) {
            continue;
        }
        let stamp = t["updatedAt"].as_i64().unwrap_or(0);
        let title = t["name"].as_str().or(t["preview"].as_str()).unwrap_or_default().trim().lines().next().unwrap_or_default().chars().take(120).collect();
        list.push(Project { tool: Tool::Codex, name: name_of(&dir), dir, talk: id.into(), title, stamp, doing: Doing::Nothing, open: now - stamp < FRESH });
    }
    list
}

// --- Which project is meant ---

#[derive(Debug, PartialEq)]
pub enum Meant {
    One(usize),
    /// Several fit as well as each other.
    Some(Vec<usize>),
    None,
}

/// Greek letters as the Latin ones they sound like: a project's name said in a Greek sentence is
/// written down in Greek.
fn latin(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in fold(text).chars() {
        out.push_str(match c {
            'α' | 'ά' => "a", 'β' => "v", 'γ' => "g", 'δ' => "d", 'ε' | 'έ' => "e", 'ζ' => "z", 'η' | 'ή' => "i", 'θ' => "th",
            'ι' | 'ί' | 'ϊ' | 'ΐ' => "i", 'κ' => "k", 'λ' => "l", 'μ' => "m", 'ν' => "n", 'ξ' => "x", 'ο' | 'ό' => "o", 'π' => "p",
            'ρ' => "r", 'σ' | 'ς' => "s", 'τ' => "t", 'υ' | 'ύ' | 'ϋ' | 'ΰ' => "y", 'φ' => "f", 'χ' => "ch", 'ψ' => "ps", 'ω' | 'ώ' => "o",
            c => { out.push(c); continue }
        });
    }
    out
}

fn words(text: &str) -> Vec<String> {
    latin(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// A project's name as the words it's said with: "ChargerBoard_v2" is charger, board, v2.
fn name_words(name: &str) -> Vec<String> {
    let mut spaced = String::new();
    let mut before = ' ';
    for c in name.chars() {
        if c.is_uppercase() && before.is_lowercase() {
            spaced.push(' ');
        }
        spaced.push(c);
        before = c;
    }
    words(&spaced)
}

/// How alike two words are, from 0 to 1, by the letters to change to get from one to the other.
fn alike(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (row[j + 1] + 1).min(row[j] + 1).min(corner + usize::from(x != y));
            corner = std::mem::replace(&mut row[j + 1], next);
        }
    }
    1.0 - row[b.len()] as f64 / a.len().max(b.len()) as f64
}

/// Words in a project's name that say nothing about which one it is.
const PLAIN: [&str; 14] = ["project", "projects", "the", "app", "test", "code", "main", "new", "my", "src", "claude", "codex", "repo", "work"];

/// From 0 to 100, how surely `said` names a project called `name`.
fn named(said: &[String], name: &str) -> f64 {
    let parts = name_words(name);
    let whole = parts.concat();
    let mut best: f64 = 0.0;
    for n in 1..=parts.len() + 1 {
        for run in said.windows(n) {
            let near = alike(&run.concat(), &whole);
            // Short names have to be said exactly, or any short word would be one.
            let least = if whole.len() < 5 { 1.0 } else { 0.78 };
            if near >= least {
                best = best.max(100.0 * near);
            }
        }
    }
    // A part of it, as people shorten names.
    let telling: Vec<&String> = parts.iter().filter(|p| p.len() >= 4 && !PLAIN.contains(&p.as_str())).collect();
    let heard = telling.iter().filter(|p| said.iter().any(|w| alike(w, p) >= 0.84)).count();
    if heard > 0 {
        best = best.max(58.0 + 30.0 * heard as f64 / telling.len() as f64);
    }
    best
}

/// The tool a sentence asks for, by its name.
fn tool_in(said: &[String]) -> Option<Tool> {
    for (i, w) in said.iter().enumerate() {
        // "Cloud" and "codecs" are what speech to text often makes of them.
        let asked = i > 0 && ["ask", "tell", "have", "let", "with", "in"].contains(&said[i - 1].as_str());
        match w.as_str() {
            "claude" | "claud" | "clod" => return Some(Tool::Claude),
            "cloud" if asked => return Some(Tool::Claude),
            "codex" | "codecs" | "kodex" | "kontex" => return Some(Tool::Codex),
            _ => {}
        }
    }
    None
}

pub fn meant(text: &str, projects: &[Project]) -> Meant {
    let said = words(text);
    let tool = tool_in(&said);
    let mut fit: Vec<(f64, usize)> = projects.iter().enumerate()
        .filter(|(_, p)| tool.is_none_or(|t| t == p.tool))
        .map(|(i, p)| (named(&said, &p.name), i))
        .filter(|(s, _)| *s >= 50.0)
        .collect();
    fit.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some(&(best, first)) = fit.first() else { return Meant::None };
    let close: Vec<usize> = fit.iter().filter(|(s, _)| best - s < 8.0).map(|(_, i)| *i).collect();
    if close.len() == 1 { Meant::One(first) } else { Meant::Some(close) }
}

/// The one project `text` is for, if that is plain from the words alone: it names one and no other,
/// and nothing in it asks for more than one step.
pub fn plainly(text: &str, projects: &[Project]) -> Option<usize> {
    let said = words(text);
    if said.iter().any(|w| ["then", "and", "all", "both", "every", "each", "projects", "meta", "ystera", "kai", "ola"].contains(&w.as_str())) {
        return None;
    }
    let tool = tool_in(&said);
    let mut fit = projects.iter().enumerate().filter(|(_, p)| tool.is_none_or(|t| t == p.tool) && named(&said, &p.name) >= 50.0).map(|(i, _)| i);
    let one = fit.next()?;
    fit.next().is_none().then_some(one)
}

/// Whether `text` only wants to know something. What isn't surely a question counts as a request,
/// which waits a moment before it's sent.
pub fn asks(text: &str) -> bool {
    let said = words(text);
    let has = |list: &[&str], w: &str| list.contains(&w);
    const SOFT: [&str; 7] = ["hey", "ok", "okay", "please", "and", "so", "now"];
    const ABOUT: [&str; 20] = ["if", "whether", "what", "how", "why", "when", "where", "which", "who", "is", "are", "does", "did", "has", "about", "an", "ti", "pos", "giati", "pote"];
    let mut rest = said.iter().map(String::as_str).skip_while(|w| has(&SOFT, w)).peekable();
    let Some(first) = rest.peek().copied() else { return false };
    // Something to do after the question makes the whole of it a request.
    if said.iter().any(|w| has(&["then", "meta", "ystera"], w)) {
        return false;
    }
    if has(&["ask", "rota", "rotise"], first) {
        // "Ask X if it's done" wants to know; "ask X to finish it" wants it done.
        // In Greek the word for that is "na", and "to" is the article.
        let does = if first == "ask" { "to" } else { "na" };
        return rest.find(|w| *w == does || has(&ABOUT, w)).is_some_and(|w| w != does);
    }
    if has(&["can", "could", "would", "will", "boreis", "mporeis"], first) {
        return false;
    }
    if has(&["what", "how", "why", "when", "where", "which", "who", "is", "are", "does", "did", "has", "have", "ti", "pos", "giati", "pote", "pou", "poio", "poia", "einai", "echei"], first) {
        // "Have Codex write it" isn't a question, "have they finished?" is.
        return first != "have" || text.trim_end().ends_with(['?', ';', '\u{37e}']);
    }
    crate::ask::is_question(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tool: Tool, name: &str) -> Project {
        Project { tool, dir: PathBuf::from("/w").join(name), name: name.into(), talk: "t".into(), title: String::new(), stamp: 0, doing: Doing::Nothing, open: false }
    }

    #[test]
    fn a_project_is_found_by_the_name_people_say() {
        let all = [project(Tool::Claude, "charger-board"), project(Tool::Codex, "MotorDriver"), project(Tool::Claude, "alkyon"), project(Tool::Claude, "zen")];
        for (said, at) in [
            ("ask the charger project if the board is ready", 0),
            ("How is charger board going?", 0),
            ("tell the motor driver to add a test", 1),
            ("have Codex fix motordriver", 1),
            ("what is left in Alcyon", 2),
            ("Ρώτα το Αλκυών αν τελείωσε", 2),
            ("is zen archived", 3),
        ] {
            assert_eq!(meant(said, &all), Meant::One(at), "{said}");
        }
        assert_eq!(meant("what should I cook", &all), Meant::None);
        assert_eq!(meant("ten men", &all), Meant::None, "a short name has to be said exactly");
    }

    #[test]
    fn only_one_plain_step_goes_without_the_lead() {
        let all = [project(Tool::Claude, "charger-board"), project(Tool::Codex, "motor-driver")];
        assert_eq!(plainly("is the charger board done?", &all), Some(0));
        for more in ["which pin does the motor driver use on the charger board", "ask charger board and then fix it", "ask the charger board, then tell me", "what are all projects doing"] {
            assert_eq!(plainly(more, &all), None, "{more}");
        }
        assert_eq!(plainly("what should I do next", &all), None);
    }

    #[test]
    fn two_that_fit_are_both_offered_unless_the_tool_is_named() {
        let all = [project(Tool::Claude, "charger"), project(Tool::Codex, "charger"), project(Tool::Claude, "other")];
        assert_eq!(meant("is the charger done", &all), Meant::Some(vec![0, 1]));
        assert_eq!(meant("ask Codex if the charger is done", &all), Meant::One(1));
        assert_eq!(meant("ask cloud if the charger is done", &all), Meant::One(0));
    }

    #[test]
    fn only_what_is_surely_a_question_is_sent_as_one() {
        for q in ["ask the charger project if the board is ready", "how is the charger going", "Is alkyon done?", "ask alkyon what is left", "ρώτα το alkyon αν τελείωσε", "τι γίνεται με το alkyon", "have they finished?"] {
            assert!(asks(q), "{q}");
        }
        for r in ["ask the charger project to add a test", "have Codex write the firmware test", "can you fix the build in alkyon", "tell alkyon to stop", "fix the build", "ask alkyon if it's ready, then have Codex write the test", "πες στο alkyon να σταματήσει", "ρώτα το alkyon να φτιάξει το τεστ", ""] {
            assert!(!asks(r), "{r}");
        }
    }

    #[test]
    fn a_conversation_tells_its_folder_and_best_title() {
        let head = "{\"type\":\"mode\"}\n{\"type\":\"user\",\"cwd\":\"/home/m/charger\",\"message\":{}}\n{\"type\":\"user\",\"cwd\":\"/home/m/charger/sub\"}\n{\"type\":\"last-prompt\",\"lastPrompt\":\"route it\"}\n";
        assert_eq!(talk_says(head, ""), Some(("/home/m/charger".into(), "route it".into())));
        let tail = "cut off\"}\n{\"type\":\"ai-title\",\"aiTitle\":\"Route the board\"}\n{\"type\":\"last-prompt\",\"lastPrompt\":\"go on\"}\n";
        assert_eq!(talk_says(head, tail).unwrap().1, "Route the board");
        assert_eq!(talk_says("{\"type\":\"mode\"}", ""), None);
    }

    #[test]
    fn codex_conversations_become_one_project_for_each_folder() {
        let v = json!({ "id": 1, "result": { "data": [
            { "id": "a", "cwd": "/w/motor", "name": null, "preview": "start it\nnow", "updatedAt": 990 },
            { "id": "b", "cwd": "/w/motor", "preview": "older", "updatedAt": 500 },
            { "id": "c", "cwd": "/w/other", "name": "Other", "updatedAt": 400 },
            { "id": "d", "cwd": "/w/third", "parentThreadId": "c", "updatedAt": 400 },
        ] } });
        let list = codex_list(&v, 1000);
        assert_eq!(list.iter().map(|p| (p.talk.as_str(), p.title.as_str(), p.open)).collect::<Vec<_>>(), [("a", "start it", true), ("c", "Other", false)]);
        assert!(codex_list(&Value::Null, 0).is_empty());
    }

    #[test]
    fn a_worktree_goes_by_its_repository() {
        assert_eq!(name_of(Path::new("/w/alkyon/.claude/worktrees/brave-fox")), "alkyon");
        assert_eq!(name_of(Path::new("/w/alkyon")), "alkyon");
    }

    #[test]
    fn what_a_session_does_is_read_from_its_status() {
        assert_eq!(doing(&json!({ "status": "waiting", "waitingFor": "permission prompt" })), Doing::Waiting);
        assert_eq!(doing(&json!({ "state": "blocked" })), Doing::Waiting);
        assert_eq!(doing(&json!({ "status": "busy", "state": "working" })), Doing::Working);
        assert_eq!(doing(&json!({ "status": "idle", "state": "done" })), Doing::Nothing);
    }
}
