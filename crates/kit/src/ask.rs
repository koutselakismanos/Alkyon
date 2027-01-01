//! Quick ask: a short question typed into Spotlight, answered by a small model on this computer
//! (through Ollama) or by the person's own Claude Code. The keys and defaults both Spotlight and
//! Settings read.

/// Who answers: "local" or "claude".
pub const FROM: &str = "ask_from";
/// The Ollama model.
pub const LOCAL: &str = "ask_local";
pub const LOCAL_DEFAULT: &str = "qwen3.5:2b-q4_K_M";
/// The Claude model.
pub const CLAUDE: &str = "ask_claude";
pub const CLAUDE_MODELS: [(&str, &str); 3] = [("haiku", "Fastest"), ("sonnet", "Balanced"), ("opus", "Smartest")];
/// Whether Spotlight offers to answer what reads like a question.
pub const OFFER: &str = "ask_offer";
pub const OFFER_DEFAULT: bool = true;

/// The answerer, with the model it uses.
#[derive(Clone, PartialEq, Debug)]
pub enum Who {
    Local(String),
    Claude(String),
}

impl Who {
    pub fn name(&self) -> &'static str {
        match self {
            Who::Local(_) => "This computer",
            Who::Claude(_) => "Claude",
        }
    }

    /// What `ask_from` holds for this answerer.
    pub fn from_value(&self) -> &'static str {
        match self {
            Who::Local(_) => "local",
            Who::Claude(_) => "claude",
        }
    }
}

/// A name `ollama pull` can take, which can't pass for an option.
pub fn model_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

fn text<'a>(t: &'a toml::Table, key: &str) -> &'a str {
    t.get(key).and_then(toml::Value::as_str).unwrap_or_default()
}

pub fn local(t: &toml::Table) -> Who {
    let model = text(t, LOCAL);
    Who::Local(if model_name(model) { model } else { LOCAL_DEFAULT }.into())
}

pub fn claude(t: &toml::Table) -> Who {
    let model = text(t, CLAUDE);
    Who::Claude(CLAUDE_MODELS.iter().map(|m| m.0).find(|m| *m == model).unwrap_or(CLAUDE_MODELS[0].0).into())
}

/// The answerer picked in Settings.
pub fn who(t: &toml::Table) -> Who {
    if text(t, FROM) == "claude" { claude(t) } else { local(t) }
}

const SETUP_LOCAL: &str = r#"set -e
trap 'printf "\nPress Enter to close. "; read -r _' EXIT
if ! command -v ollama >/dev/null 2>&1; then
    if ! command -v dnf >/dev/null 2>&1; then
        echo "Ollama isn't installed. Get it from https://ollama.com/download, then ask again."
        exit 1
    fi
    sudo dnf -y install ollama-base
fi
sudo systemctl enable --now ollama
i=0
while [ "$i" -lt 20 ] && ! ollama list >/dev/null 2>&1; do
    sleep 0.5
    i=$((i + 1))
done
ollama pull "$1"
echo "Done. You can ask again now."
"#;

const SETUP_CLAUDE: &str = r#"PATH="$PATH:$HOME/.local/bin"
if ! command -v claude >/dev/null 2>&1; then
    curl -fsSL https://claude.ai/install.sh | bash
fi
echo "Sign in, then close this window and ask again."
claude
"#;

/// The command the terminal runs. The model is an argument, never part of the script.
fn command(who: &Who) -> Vec<&str> {
    match who {
        Who::Local(model) => vec!["sh", "-c", SETUP_LOCAL, "sh", model],
        Who::Claude(_) => vec!["sh", "-c", SETUP_CLAUDE],
    }
}

/// Opens a terminal that installs the answerer, or signs in to it.
pub fn setup(who: &Who) -> Vec<String> {
    crate::terminal::with_command(&command(who))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn who_answers_falls_back_to_the_defaults() {
        let default = Who::Local(LOCAL_DEFAULT.into());
        assert_eq!(who(&table("")), default);
        assert_eq!(who(&table("ask_from = 'someone'")), default);
        assert_eq!(who(&table("ask_local = ''")), default);
        assert_eq!(who(&table("ask_local = '--help'")), default);
        assert_eq!(who(&table("ask_local = 'a; rm -rf ~'")), default);
        assert_eq!(who(&table("ask_local = 3")), default);
        assert_eq!(who(&table("ask_local = 'hf.co/me/model:Q4_K'")), Who::Local("hf.co/me/model:Q4_K".into()));
        assert_eq!(who(&table("ask_from = 'claude'")), Who::Claude("haiku".into()));
        assert_eq!(who(&table("ask_from = 'claude'\nask_claude = 'opus'")), Who::Claude("opus".into()));
        assert_eq!(who(&table("ask_from = 'claude'\nask_claude = 'gpt'")), Who::Claude("haiku".into()));
        assert_eq!(default.name(), "This computer");
        assert_eq!(Who::Claude("haiku".into()).name(), "Claude");
    }

    #[test]
    fn setup_keeps_the_model_out_of_the_script() {
        let who = Who::Local("some-model:1b".into());
        let argv = setup(&who);
        assert_eq!(argv.last().unwrap(), "some-model:1b");
        assert_eq!(argv.iter().filter(|a| a.contains("some-model")).count(), 1);
        assert!(argv.iter().any(|a| a.contains(r#"ollama pull "$1""#)));
        assert!(setup(&Who::Claude("opus".into())).last().unwrap().contains("claude.ai/install.sh"));
    }
}
