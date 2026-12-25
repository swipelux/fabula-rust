//! `fabula hook`: what Claude Code and Codex start at each step of an agent. It tells Fabula in which repository the agent works, and hands back
//! what is new on the board there. Of what the agent does, only names of repositories leave this program.
//!
//! It must never hold an agent up. When Fabula does not answer at once, it says nothing and leaves Fabula alone for a minute. What it had to
//! say meanwhile, and what may have been lost, it keeps for the next time.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use fabula_core::http::{Http, Request};
use fabula_core::id;
use fabula_modules::board::place;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How long an agent waits at most.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long Fabula is left alone after it did not answer.
const REST: Duration = Duration::from_secs(60);
/// A Fabula that is slow may count something as told this long after we gave up on it. Until the rest is over nothing else is told.
const LATE: Duration = Duration::from_secs(30);
/// What was kept for a run that never came back is removed after this long. No post stands longer.
const KEPT: Duration = Duration::from_secs(7 * 86_400);
/// The steps at which a client takes words for its agent. At any other, a post would count as told and nobody would see it.
const STEPS: [&str; 6] =
    ["SessionStart", "SubagentStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure"];
/// What an agent writes into files and tells others: words in it say nothing of where it works.
const CONTENTS: [&str; 7] =
    ["content", "old_string", "new_string", "new_source", "description", "text", "edits"];
const FORGES: [&str; 4] = ["github.com", "gitlab.com", "codeberg.org", "bitbucket.org"];
/// What stands in an address of a forge where the owner of a repository would, and is none.
const NO_OWNERS: [&str; 9] = [
    "orgs",
    "users",
    "settings",
    "login",
    "search",
    "apps",
    "user-attachments",
    "marketplace",
    "notifications",
];
/// Arguments that are one path, spaces and all.
const PATHS: [&str; 3] = ["file_path", "notebook_path", "path"];
/// Of one step. A long script names many paths, and each is looked for on the disk.
const MOST_WORDS: usize = 2_000;
const MOST_PLACES: usize = 20;
/// Posts that are named in one asking. Fabula refuses more.
const MOST_POSTS: usize = 50;
/// Of one repository. The first is where it is pushed to.
const MOST_NAMES: usize = 5;

#[derive(Args)]
pub struct Hook {
    /// Where Fabula answers.
    #[arg(long, env = "FABULA_AT", default_value = "http://127.0.0.1:7117")]
    at: String,
    /// The file with the agent's key, from `fabula key add`. ~/.config/fabula/key unless you say.
    #[arg(long, env = "FABULA_KEY_FILE")]
    key_file: Option<PathBuf>,
    /// A word that all runs of one job share: they are not told of each other's posts.
    #[arg(long, env = "FABULA_TEAM", default_value = "")]
    team: String,
}

/// Never fails: a client would tell the agent of an error that is not its own.
pub fn run(hook: &Hook) {
    let mut step = String::new();
    let told = std::io::stdin()
        .read_to_string(&mut step)
        .map_err(anyhow::Error::from)
        .and_then(|_| hook.news(&serde_json::from_str(&step)?));
    match told {
        Ok(Some(answer)) => println!("{answer}"),
        Ok(None) => {}
        Err(error) => eprintln!("the board: {error:#}"),
    }
}

impl Hook {
    /// What to hand to the agent at this step, if there is anything.
    fn news(&self, step: &Value) -> Result<Option<Value>> {
        let word = |name: &str| step[name].as_str().unwrap_or_default();
        let (event, session, helper) = (word("hook_event_name"), word("session_id"), word("agent_id"));
        if !STEPS.contains(&event) {
            return Ok(None);
        }
        let key_file = self.key_file()?;
        let desk = Desk::of(&self.at, &key_file, &format!("{session} {helper}"));
        let new = Owed::by(step);
        // While Fabula rests, only what must not wait is said.
        if desk.rests() && event != "SessionStart" && new.is_nothing() {
            return Ok(None);
        }
        let key = fs::read_to_string(&key_file)
            .with_context(|| format!("{} cannot be read", key_file.display()))?;
        let held = desk.owed();
        let mut owed = held.clone().and(new);
        let begun = seconds();
        let ask = json!({
            "places": places(step),
            "session": session,
            "helper": helper,
            "team": self.team,
            "made": owed.made,
            "ended": owed.ended,
            // A second more, as the first of them may have begun earlier.
            "missed": owed.missed.map(|(first, _)| begun.saturating_sub(first) + 1),
            "missed_until": owed.missed.map_or(0, |(_, last)| begun.saturating_sub(last)),
            "begins": owed.begins,
            "again": owed.again,
        });
        match self.ask(key.trim(), &ask) {
            Ok(said) => {
                if !held.is_nothing() {
                    desk.forget();
                }
                // Asked again, it would refuse again. So this is forgotten, and Fabula is there for the others.
                let text = said.map_err(|refused| anyhow!(refused))?;
                let output = json!({ "hookEventName": event, "additionalContext": text });
                Ok((!text.is_empty()).then(|| json!({ "hookSpecificOutput": output })))
            }
            Err(error) => {
                // It may have been told and got lost on the way here.
                let first = owed.missed.map_or(begun, |(first, _)| first);
                owed.missed = Some((first, seconds() + LATE.as_secs()));
                desk.keep(&owed);
                desk.rest();
                Err(error)
            }
        }
    }

    fn key_file(&self) -> Result<PathBuf> {
        let usual = || Some(home()?.join(".config/fabula/key"));
        self.key_file.clone().or_else(usual).ok_or_else(|| anyhow!("say where the key is: --key-file"))
    }

    /// What Fabula says, or why it refuses. An error when it says nothing of use: then it is as good as away.
    fn ask(&self, key: &str, ask: &Value) -> Result<Result<String, String>> {
        let url = format!("{}/tools/feed", self.at.trim_end_matches('/'));
        let request = Request::post(url, ask.clone()).header("authorization", format!("Bearer {key}"));
        let answer = Http::with_timeout(PATIENCE).once(&request)?;
        let said = answer.json()?;
        let refused = || said["error"].as_str().unwrap_or("Fabula refused to answer").to_owned();
        match answer.status {
            200 => Ok(Ok(said["result"]["text"].as_str().unwrap_or_default().to_owned())),
            400 => Ok(Err(refused())),
            _ => bail!("{}", refused()),
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| !home.as_os_str().is_empty())
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// What Fabula must be told of a run, now or as soon as it answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Owed {
    /// Posts the run made, so that it is not told of its own, and is told who answers.
    made: Vec<String>,
    /// Posts it ended itself.
    ended: Vec<String>,
    /// It has not heard how the board works.
    begins: bool,
    /// Its memory was emptied or summed up, and what it was told may be gone from it.
    again: bool,
    /// From this second to that, what was told may never have come.
    missed: Option<(u64, u64)>,
}

impl Owed {
    fn by(step: &Value) -> Self {
        let (made, ended) = made_and_ended(step);
        let source = step["source"].as_str().unwrap_or_default();
        let starts = step["hook_event_name"] == "SessionStart";
        // One that goes on where it was still has what it was told.
        let begins = starts && source != "resume";
        Self { made, ended, begins, again: starts && matches!(source, "clear" | "compact"), missed: None }
    }

    fn is_nothing(&self) -> bool {
        *self == Self::default()
    }

    fn and(mut self, new: Self) -> Self {
        for (held, new) in [(&mut self.made, new.made), (&mut self.ended, new.ended)] {
            held.extend(new);
            held.truncate(MOST_POSTS);
        }
        self.begins |= new.begins;
        self.again |= new.again;
        self
    }
}

/// Where the hook keeps what it must remember from one step to the next: a folder of the user's own, as the key's may be read-only.
struct Desk {
    folder: Option<PathBuf>,
    run: String,
}

impl Desk {
    fn of(at: &str, key_file: &Path, run: &str) -> Self {
        let cache = std::env::var_os("XDG_CACHE_HOME").filter(|set| !set.is_empty()).map(PathBuf::from);
        let cache = cache.or_else(|| Some(home()?.join(".cache")));
        let name = |parts: &[&str]| id::hash_parts(parts)[..24].to_owned();
        let own = name(&[at, &key_file.to_string_lossy()]);
        Self { folder: cache.map(|cache| cache.join("fabula/hook").join(own)), run: name(&[run]) }
    }

    fn file(&self, name: &str) -> Option<PathBuf> {
        Some(self.folder.as_ref()?.join(name))
    }

    fn rests(&self) -> bool {
        self.file("rest").is_some_and(|mark| age(&mark).is_some_and(|age| age < REST))
    }

    fn rest(&self) {
        self.write("rest", "");
    }

    fn owed(&self) -> Owed {
        let held = self.file(&self.run).and_then(|file| fs::read_to_string(file).ok());
        held.and_then(|held| serde_json::from_str(&held).ok()).unwrap_or_default()
    }

    fn keep(&self, owed: &Owed) {
        self.write(&self.run, &serde_json::to_string(owed).unwrap_or_default());
        let others = self.folder.as_ref().and_then(|folder| fs::read_dir(folder).ok());
        for old in others.into_iter().flatten().flatten().map(|held| held.path()) {
            if age(&old).is_some_and(|age| age > KEPT) {
                let _ = fs::remove_file(old);
            }
        }
    }

    fn forget(&self) {
        let _ = self.file(&self.run).map(fs::remove_file);
    }

    /// Beside itself first, so that a step at the same moment reads all of it or nothing. Where nothing can be written, nothing is kept.
    fn write(&self, name: &str, text: &str) {
        let Some((folder, file)) = self.folder.as_ref().zip(self.file(name)) else { return };
        let part = folder.join(format!("{name}.{}", std::process::id()));
        let written = fs::create_dir_all(folder).and_then(|()| fs::write(&part, text));
        let _ = written.and_then(|()| fs::rename(&part, file));
    }
}

fn age(file: &Path) -> Option<Duration> {
    fs::metadata(file).ok()?.modified().ok()?.elapsed().ok()
}

/// Every id of a post in a text.
fn posts_in(text: &str) -> Vec<String> {
    let after = text.split("post_").skip(1);
    let ids = after.filter_map(|rest| rest.get(..24).filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit())));
    ids.map(|id| format!("post_{id}")).collect()
}

/// The posts this step made, and those it ended.
fn made_and_ended(step: &Value) -> (Vec<String>, Vec<String>) {
    let input = &step["tool_input"];
    let tool = step["tool_name"].as_str().unwrap_or_default();
    let of = |name: &str| input[name].as_str().unwrap_or_default();
    // JSON within JSON has each quote behind a backslash.
    let answer = step["tool_response"].to_string().replace('\\', "");
    // An answer names the post it is to as well. Its own is the `id`; of a command that prints only that, all there is.
    let own = || {
        let named = answer.split("\"id\"").skip(1).filter_map(|rest| {
            let rest = rest.trim_start_matches([' ', ':', '"']);
            rest.starts_with("post_").then(|| posts_in(rest).into_iter().next())?
        });
        let named: Vec<String> = named.collect();
        if named.is_empty() { posts_in(&answer) } else { named }
    };
    if tool.ends_with("board") {
        return match of("do") {
            "post" | "answer" => (own(), Vec::new()),
            "end" => (Vec::new(), posts_in(of("id"))),
            _ => Default::default(),
        };
    }
    if tool.ends_with("retract") {
        return (Vec::new(), posts_in(of("id")));
    }
    let command = of("command");
    let apart = |c: char| c.is_whitespace() || ";|&()".contains(c);
    let words = command.split(apart).filter(|word| !word.is_empty() && *word != "--do");
    let words: Vec<&str> = words.collect();
    // What it asks of the board, one after the other. What else prints ids of others counts as a list.
    let uses = words.windows(2).filter_map(|pair| match (pair[0], pair[1]) {
        ("board", what) => Some(what),
        ("fabula", "open" | "query" | "feed") => Some("list"),
        _ => None,
    });
    let uses: Vec<&str> = uses.collect();
    let ended = if uses.contains(&"end") { posts_in(command) } else { Vec::new() };
    // Its own stand before the first list and after the last.
    let makes = |what: &&&str| matches!(**what, "post" | "answer");
    let before = uses.iter().take_while(makes).count();
    let after = uses.iter().rev().take_while(makes).count();
    let made = match (before, after) {
        (0, 0) => Vec::new(),
        _ if before == uses.len() => own(),
        _ => {
            let ids = own();
            ids.iter().take(before).chain(ids.iter().rev().take(after)).cloned().collect()
        }
    };
    (made, ended)
}

/// The repositories the agent works in at this step: that of its folder, and those its command or its request leads to.
fn places(step: &Value) -> Vec<String> {
    let folder = PathBuf::from(step["cwd"].as_str().unwrap_or_default());
    let mut found = Found::default();
    found.look_at(&folder);
    // From a folder of many repositories, a bare word can be one of them.
    let has_own = !found.places.is_empty();
    let input = step["tool_input"].as_object().into_iter().flatten();
    let given = input.filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)));
    for (name, text) in given.chain(step["prompt"].as_str().map(|text| ("prompt", text))) {
        if PATHS.contains(&name) {
            found.look_at(&folder.join(text));
        } else if !CONTENTS.contains(&name) {
            found.read(&folder, text, has_own);
        }
    }
    found.places.truncate(MOST_PLACES);
    found.places
}

/// `owner/name`, when a word names a repository of a forge: a link, or what the forge's own program is told. Any other word stays here.
fn named(before: &str, word: &str, by_forge: bool) -> Option<String> {
    if by_forge && matches!(before, "--repo" | "-R") {
        return Some(word.to_owned()).filter(|word| word.contains('/'));
    }
    // The host itself and not `gist.` before it: who knows the address of a gist may read it.
    let is_host =
        |before: &str| before.is_empty() || before.ends_with(['/', '@']) || before.ends_with("www.");
    let after_host =
        FORGES.iter().find_map(|host| word.split_once(host)).filter(|(before, _)| is_host(before));
    let by_api = || word.trim_start_matches('/').strip_prefix("repos/").filter(|_| by_forge);
    let rest = after_host.map(|(_, rest)| rest).or_else(by_api)?;
    let mut parts = rest.strip_prefix([':', '/']).unwrap_or(rest).split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty() && !NO_OWNERS.contains(&owner)).then(|| format!("{owner}/{name}"))
}

/// A word as a path, if it can be one.
fn path(folder: &Path, before: &str, word: &str, has_own: bool) -> Option<PathBuf> {
    // `src/lib.rs:12`
    let word = word.split(':').next().filter(|word| !word.is_empty())?;
    if let Some(rest) = word.strip_prefix("~/") {
        return Some(home()?.join(rest));
    }
    // Also within its own repository: there can be another inside.
    let is_path = word.contains('/') || word == ".." || matches!(before, "cd" | "pushd" | "-C");
    let first = word.split('/').next()?;
    let is_one_of_many = || !has_own && !first.starts_with('-') && folder.join(first).is_dir();
    (is_path || is_one_of_many()).then(|| folder.join(word))
}

#[derive(Default)]
struct Found {
    places: Vec<String>,
    /// Folders that were looked at. Most paths of a command share theirs.
    seen: BTreeSet<PathBuf>,
}

impl Found {
    /// Looks through the words of a command or a request.
    fn read(&mut self, folder: &Path, text: &str, has_own: bool) {
        // `Client\ Work`: a space that parts nothing.
        let text = text.replace("\\ ", "\u{1}");
        let apart = |c: char| c.is_whitespace() || "\"'`<>,=".contains(c);
        let mut left = MOST_WORDS;
        // One command after the other: what the forge's program is told says nothing of the next.
        for one in text.split([';', '|', '&', '(', ')', '\n']) {
            let words: Vec<&str> = one.split(apart).filter(|word| !word.is_empty()).take(left).collect();
            left -= words.len();
            let by_forge = words.iter().any(|word| matches!(*word, "gh" | "glab"));
            let mut before = "";
            for word in words {
                if let Some(named) = named(before, word, by_forge) {
                    self.add(place(&named));
                } else if let Some(path) = path(folder, before, &word.replace('\u{1}', " "), has_own) {
                    self.look_at(&path);
                }
                before = word;
            }
        }
        // What stands in quotes can be one path with spaces.
        for quote in ['"', '\''] {
            let quoted =
                text.split(quote).skip(1).step_by(2).filter(|word| word.contains(' ')).take(MOST_PLACES);
            for word in quoted {
                path(folder, "", word, true).iter().for_each(|path| self.look_at(path));
            }
        }
    }

    fn add(&mut self, places: impl IntoIterator<Item = String>) {
        for place in places {
            if !self.places.contains(&place) {
                self.places.push(place);
            }
        }
    }

    /// Adds the repository this path lies in, if it lies in one.
    fn look_at(&mut self, path: &Path) {
        for folder in path.ancestors() {
            if folder.as_os_str().is_empty() || !self.seen.insert(folder.to_owned()) {
                return;
            }
            if folder.join(".git").exists() {
                self.add(names(folder));
                return;
            }
        }
    }
}

/// What a repository is called: by its remotes, as a fork is also the repository it came from. One that has none goes by its folder.
fn names(folder: &Path) -> Vec<String> {
    let held = common(&folder.join(".git"));
    let config = fs::read_to_string(held.join("config")).unwrap_or_default();
    let mut remote = None;
    let mut named: Vec<(usize, String)> = Vec::new();
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            remote = line.strip_prefix("[remote \"").and_then(|rest| rest.split('"').next());
        } else if let Some((remote, (_, url))) =
            remote.zip(line.split_once('=').filter(|(key, _)| key.trim() == "url"))
        {
            // Where it came from, before those of others who work on it.
            let rank = ["origin", "upstream"].iter().position(|usual| *usual == remote).unwrap_or(2);
            named.extend(place(url).map(|place| (rank, place)));
        }
    }
    named.sort_by_key(|(rank, _)| *rank);
    let mut names: Vec<String> = named.into_iter().map(|(_, name)| name).take(MOST_NAMES).collect();
    if names.is_empty() {
        // The folder of a worktree has a name of its own; that of the repository is where the others are.
        let home = held.file_name().filter(|name| *name == ".git").and(held.parent()).unwrap_or(folder);
        names.extend(home.file_name().and_then(|name| place(&name.to_string_lossy())));
    }
    names
}

/// The folder git keeps a repository in. In a worktree and a submodule `.git` is a file that leads there.
fn common(git: &Path) -> PathBuf {
    let led = fs::read_to_string(git).ok();
    let Some(led) = led.as_deref().and_then(|text| text.trim().strip_prefix("gitdir:")) else {
        return git.to_owned();
    };
    let own = git.parent().unwrap_or(git).join(led.trim());
    let shared = fs::read_to_string(own.join("commondir")).ok().map(|text| own.join(text.trim()));
    let shared = shared.unwrap_or(own);
    shared.canonicalize().unwrap_or(shared)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository(at: &Path, remotes: &[(&str, &str)]) {
        fs::create_dir_all(at.join(".git")).unwrap();
        let remotes = remotes.iter().map(|(name, url)| format!("[remote \"{name}\"]\n\turl = {url}\n"));
        let config = format!(
            "[core]\n\turl = no\n{}[branch \"main\"]\n\tremote = origin\n",
            remotes.collect::<String>()
        );
        fs::write(at.join(".git/config"), config).unwrap();
    }

    /// A folder with repositories: a fork with a worktree beside it, one with another inside, one without a remote, one behind a space, and one
    /// that many work on.
    fn workspace() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let fork =
            [("upstream", "https://git.example/acme/dome"), ("origin", "git@git.example:ann/dome.git")];
        repository(&at("dome"), &fork);
        repository(&at("site"), &[("origin", "https://git.example/acme/site.git")]);
        repository(&at("plain"), &[]);
        repository(&at("Client Work/shop"), &[("origin", "https://git.example/acme/shop.git")]);
        repository(&at("repos/lens"), &[("origin", "https://git.example/acme/lens.git")]);
        let mut many: Vec<(&str, &str)> =
            ["a", "b", "c", "d", "e", "f"].map(|name| (name, "https://git.example/x/app")).to_vec();
        let others: Vec<String> = (0..6).map(|n| format!("https://git.example/friend{n}/app")).collect();
        many.iter_mut().zip(&others).for_each(|(remote, url)| remote.1 = url);
        many.push(("origin", "https://git.example/zed/app"));
        repository(&at("app"), &many);
        fs::create_dir_all(at("dome/src")).unwrap();
        fs::create_dir_all(at("dome/.git/worktrees/fix")).unwrap();
        fs::write(at("dome/.git/worktrees/fix/commondir"), "../..\n").unwrap();
        fs::create_dir_all(at("trees/fix-1")).unwrap();
        let led = format!("gitdir: {}\n", at("dome/.git/worktrees/fix").display());
        fs::write(at("trees/fix-1/.git"), led).unwrap();
        // A submodule.
        fs::create_dir_all(at("site/libs/grid")).unwrap();
        fs::write(at("site/libs/grid/.git"), "gitdir: ../../.git/modules/grid\n").unwrap();
        fs::create_dir_all(at("site/.git/modules/grid")).unwrap();
        fs::write(
            at("site/.git/modules/grid/config"),
            "[remote \"origin\"]\n\turl = https://git.example/acme/grid\n",
        )
        .unwrap();
        folder
    }

    fn at(folder: &str, input: &Value) -> Vec<String> {
        places(&json!({ "cwd": folder, "tool_input": input }))
    }

    const DOME: [&str; 2] = ["ann/dome", "acme/dome"];

    #[test]
    fn an_agent_works_where_its_folder_is_and_where_its_command_goes() {
        let held = workspace();
        let path = |name: &str| held.path().join(name).to_string_lossy().into_owned();
        let run = |folder: &str, command: &str| at(&path(folder), &json!({ "command": command }));
        assert_eq!(run("dome/src", "ls"), DOME);
        assert_eq!(run("trees/fix-1", "ls"), DOME, "a worktree is its repository");
        assert_eq!(run("plain", "ls"), ["plain"]);
        assert_eq!(
            run("app", "ls")[0],
            "zed/app",
            "first where it is pushed to, however many others there are"
        );
        // From the folder above, by what is typed.
        assert!(run("", "ls").is_empty());
        for command in
            ["cd dome && ls", "cat dome/src/a.rs:12", "ls 'dome'", &format!("cat {}/a.rs", path("dome/src"))]
        {
            assert_eq!(run("", command), DOME, "{command}");
        }
        assert_eq!(run("", "cat repos/lens/src/a.rs"), ["acme/lens"]);
        assert_eq!(at(&path(""), &json!({ "file_path": path("site/new/page.html") })), ["acme/site"]);
        // From one of them, another only by a path that leads there.
        assert_eq!(run("dome", "ls site"), DOME);
        assert_eq!(run("dome", "ls ../site"), ["ann/dome", "acme/dome", "acme/site"]);
        for command in ["cd libs/grid && git commit", "git -C libs/grid log", "cat libs/grid/a.rs"] {
            assert_eq!(run("site", command), ["acme/site", "acme/grid"], "one inside the other: {command}");
        }
        assert_eq!(run("site", "sed s/a/b/ page/a.html"), ["acme/site"]);
    }

    #[test]
    fn a_space_in_a_path_parts_nothing() {
        let held = workspace();
        let path = |name: &str| held.path().join(name).to_string_lossy().into_owned();
        let shop = path("Client Work/shop/page.js");
        let both = ["ann/dome", "acme/dome", "acme/shop"];
        assert_eq!(at(&path("dome"), &json!({ "file_path": shop })), both);
        for command in
            [format!("cat \"{shop}\""), format!("cat '{shop}'"), format!("cat {}", shop.replace(' ', "\\ "))]
        {
            assert_eq!(at(&path("dome"), &json!({ "command": command })), both, "{command}");
        }
    }

    #[test]
    fn a_repository_can_be_named_and_no_other_word_leaves_the_program() {
        let held = workspace();
        let folder = held.path().to_string_lossy().into_owned();
        for command in [
            "gh pr view 7 --repo Acme/Site",
            "gh pr list --repo=acme/site",
            "gh pr list -R acme/site",
            "gh api -X GET repos/acme/site/pulls",
            "open https://github.com/acme/site/pull/7",
            "git clone git@github.com:acme/site.git",
        ] {
            assert_eq!(at(&folder, &json!({ "command": command })), ["acme/site"], "{command}");
        }
        let key = format!("grep -R ghp_{} .", "a1".repeat(18));
        for command in [
            "grep -R hunter2 .",
            "rsync -R salaries.csv there",
            "rsync -R plans/sale.md there",
            "cat /repos/dome/payroll.xlsx",
            "gh pr checkout 12 && cp -R private/payroll-2026 /tmp/x",
            "open https://gist.github.com/ann/0123456789abcdef",
            "open https://github.com/search/advanced?q=hunter2",
            "gh pr view --repo secret",
            &key,
        ] {
            assert!(at(&folder, &json!({ "command": command })).is_empty(), "{command}");
        }
        let written = json!({ "file_path": "/nowhere/a.md", "content": "see https://github.com/acme/site" });
        assert!(at(&folder, &written).is_empty());
        let asked = json!({ "cwd": folder, "prompt": "Shorten the dome project's readme" });
        assert_eq!(places(&asked), DOME, "what a person asks for names where the work will be");
    }

    #[test]
    fn a_post_is_known_as_its_own_whichever_way_it_was_made() {
        let (id, other) = ("post_0123456789abcdef01234567", "post_ffffffffffffffffffffffff");
        let tool = |input: Value, answer: &Value| {
            made_and_ended(&json!({ "tool_name": "mcp__fabula__board", "tool_input": input,
                                    "tool_response": [{ "type": "text", "text": answer.to_string() }] }))
        };
        let own = (vec![id.to_owned()], Vec::new());
        let ended = (Vec::new(), vec![id.to_owned()]);
        let nothing = (Vec::new(), Vec::new());
        assert_eq!(tool(json!({ "do": "post" }), &json!({ "result": { "id": id, "until": "2026" } })), own);
        let answered = json!({ "result": { "answers_to": other, "id": id } });
        assert_eq!(tool(json!({ "do": "answer", "id": other }), &answered), own, "not the post it answers");
        assert_eq!(tool(json!({ "do": "end", "id": id }), &json!({ "result": { "ended": id } })), ended);
        assert_eq!(tool(json!({ "do": "list" }), &json!({ "result": [{ "id": other }] })), nothing);
        let command = |command: &str, said: &str| {
            made_and_ended(
                &json!({ "tool_name": "Bash", "tool_input": { "command": command }, "tool_response": { "stdout": said } }),
            )
        };
        assert_eq!(command("fabula board post --text x", &format!("{{\n  \"id\": \"{id}\"\n}}")), own);
        assert_eq!(command("fabula board --do post --text x | jq -r .id", id), own);
        assert_eq!(command(&format!("fabula board end --id {id} --text done"), "{}"), ended);
        assert_eq!(command("fabula board list", &format!("[{{ \"id\": \"{other}\" }}]")), nothing);
        assert_eq!(command("cat notes.md", id), nothing);
        let both = format!("{{ \"id\": \"{id}\" }} [{{ \"id\": \"{other}\" }}]");
        assert_eq!(command("fabula board post --text x; fabula board list", &both), own);
        assert_eq!(
            command("fabula board list --places a/b && fabula board post --text x", &both),
            (vec![other.to_owned()], vec![])
        );
        assert_eq!(command("fabula feed; fabula board list", &both), nothing);
    }
}
