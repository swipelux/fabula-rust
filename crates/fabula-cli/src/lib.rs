//! `fabula`: sets up a brain, runs it, and asks it. A library too, so that a company can build a `fabula` with modules of its own:
//!
//! ```no_run
//! use std::process::ExitCode;
//!
//! fn main() -> ExitCode {
//!     let mut modules = fabula_modules::all();
//!     // modules.push(Box::new(Yours));
//!     fabula_cli::main(&modules)
//! }
//! ```
//!
//! See `examples/own.rs` and `docs/modules.md`.
#![allow(clippy::print_stdout, reason = "it is what a command is for")]

mod ask;
mod elsewhere;
mod eval;
mod manage;
mod run;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::parser::ValueSource;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use fabula_core::{Brain, Clock, Config, Module};
use fabula_modules::files;

/// A company brain that can prove what it says.
#[derive(Parser)]
#[command(
    name = "fabula",
    version,
    about,
    after_help = "Any other word is a tool: `fabula search invoices`, `fabula find acme`, \
`fabula open item_…`. `fabula tools` lists them. With --at they are asked of a Fabula elsewhere."
)]
struct Cli {
    /// The config file.
    #[arg(long, short, global = true, env = "FABULA_CONFIG", default_value = "fabula.toml")]
    config: PathBuf,
    #[command(flatten)]
    elsewhere: elsewhere::Elsewhere,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write a first fabula.toml here.
    Init {
        /// The company's name.
        name: String,
        /// Your own mail address: it tells Fabula whose people are yours.
        email: String,
    },
    /// Try the config: what is on, whether each source can be read, whether each model answers.
    Check {
        /// Only this source.
        source: Option<String>,
        /// Ask each model one short question. It costs a call.
        #[arg(long)]
        models: bool,
    },
    /// Collect, work and answer until stopped.
    Run {
        /// Only answer; collect and work nothing.
        #[arg(long)]
        only_serve: bool,
    },
    /// Collect once, all sources or one, and work through what came in.
    Collect {
        source: Option<String>,
        /// List everything again.
        #[arg(long)]
        full: bool,
        /// Believe a listing that leaves out many items: they are gone.
        #[arg(long, requires = "full")]
        allow_gone: bool,
    },
    /// Work through what waits, and run the jobs that are due.
    Work,
    /// How it goes, and what needs you.
    Status,
    /// The modules, and which are on.
    Modules,
    /// The adapters a source can use; with a name, its settings.
    Adapters { kind: Option<String> },
    /// The tools readers can call.
    Tools,
    /// Try again what failed in a step.
    Retry { step: String },
    /// Do again what an older version of a step made and you kept.
    Rerun {
        step: String,
        /// Do it. Without this, only say how many items it is.
        #[arg(long)]
        yes: bool,
    },
    /// Say that two records are one person or company. Give ids, or keys like domain:acme.example.
    Join {
        a: String,
        b: String,
        /// Who says so.
        #[arg(long = "as", env = "FABULA_AS")]
        who: Option<String>,
    },
    /// Say that two records are not one.
    Part {
        a: String,
        b: String,
        /// Who says so.
        #[arg(long = "as", env = "FABULA_AS")]
        who: Option<String>,
    },
    /// Make a copy now. The module `backup` says where to.
    Backup,
    /// Make the pair of keys for copies: the public one goes into a file for the config, the secret one is shown once.
    BackupKey {
        #[arg(default_value = "backup.pub")]
        public: PathBuf,
    },
    /// Get the database back from a copy. Without --to it only tries whether the copy is whole.
    Restore {
        file: PathBuf,
        /// The file with the secret key.
        #[arg(long)]
        key: PathBuf,
        /// Where to put the database. Nothing may be there yet.
        #[arg(long)]
        to: Option<PathBuf>,
    },
    /// Keys, with which people and agents ask over HTTP.
    #[command(subcommand)]
    Key(manage::Key),
    /// Answer one MCP client on standard input and output.
    Mcp {
        /// As whom: a person or an agent of the config.
        #[arg(long = "as", env = "FABULA_AS")]
        who: Option<String>,
    },
    /// Measure search and reading against questions whose answers are known. See examples/eval.
    Eval {
        questions: PathBuf,
        /// Put the search questions to the tool `ask` too. Each costs a model some calls.
        #[arg(long)]
        ask: bool,
        /// As whom, when a question does not say.
        #[arg(long = "as", env = "FABULA_AS")]
        who: Option<String>,
    },
    /// Hold an adapter against the contract.
    TestAdapter {
        /// A source of the config, which must hold a few items.
        source: String,
    },
    /// What Fabula starts to read one file apart from itself: the file on standard input, its text on standard output.
    #[command(name = files::COMMAND, hide = true)]
    ReadFile { ending: String },
    #[command(external_subcommand)]
    Tool(Vec<String>),
}

/// The whole program, with these modules: reads the command line and does what it says.
pub fn main(modules: &[Box<dyn Module>]) -> ExitCode {
    let given = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&given).unwrap_or_else(|error| error.exit());
    let asks_tools = matches!(cli.command, Command::Tool(_) | Command::Tools);
    if !asks_tools && given.value_source("at") == Some(ValueSource::CommandLine) {
        eprintln!("only tools can be asked elsewhere; run this one beside the database");
        return ExitCode::FAILURE;
    }
    if let Command::ReadFile { ending } = &cli.command {
        return files::answer(ending).map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS);
    }
    if let Ok(program) = std::env::current_exe() {
        files::read_apart(program);
    }
    log(matches!(cli.command, Command::Run { .. }));
    match go(cli, modules) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// To standard error. What runs for long tells the time and what it does; a single command only what is wrong.
fn log(running: bool) {
    // The reader of HTML tells of every mail whose tables are not as they should be.
    let usual = if running { "info,html5ever=error" } else { "warn,adapter=info,html5ever=error" };
    let filter = tracing_subscriber::EnvFilter::try_from_env("FABULA_LOG");
    let filter = filter.unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(usual));
    let log =
        tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_target(false);
    let log = log.with_ansi(std::io::stderr().is_terminal());
    if running { log.init() } else { log.without_time().init() }
}

/// Commands that only look at the database or change it.
const fn asks_nobody(command: &Command) -> bool {
    matches!(
        command,
        Command::Status
            | Command::Key(_)
            | Command::Retry { .. }
            | Command::Rerun { .. }
            | Command::Join { .. }
            | Command::Part { .. }
    )
}

/// False when it ran and found something wrong.
fn go(cli: Cli, modules: &[Box<dyn Module>]) -> Result<bool> {
    match &cli.command {
        Command::Tool(words) => {
            if let Some(desk) = cli.elsewhere.desk()? {
                return desk.ask(words).map(|()| true);
            }
        }
        Command::Tools => {
            if let Some(desk) = cli.elsewhere.desk()? {
                return desk.tools().map(|()| true);
            }
        }
        _ => {}
    }
    if let Command::Init { name, email } = &cli.command {
        return manage::init(&cli.config, name, email).map(|()| true);
    }
    if let Command::Adapters { kind } = &cli.command {
        return manage::adapters(modules, kind.as_deref()).map(|()| true);
    }
    if let Command::BackupKey { public } = &cli.command {
        return manage::backup_key(public).map(|()| true);
    }
    if let Command::Restore { file, key, to } = &cli.command {
        return manage::restore(file, key, to.as_deref()).map(|()| true);
    }
    let mut config = Config::load(&cli.config)?;
    config.asks_nobody = asks_nobody(&cli.command);
    if matches!(cli.command, Command::Modules) {
        return manage::modules(&config, modules).map(|()| true);
    }
    let brain = Brain::open(config, modules, Clock::default())?;
    match cli.command {
        Command::Check { source, models } => manage::check(&brain, source.as_deref(), models),
        Command::Run { only_serve } => run::run(brain, only_serve).map(|()| true),
        Command::Collect { source, full, allow_gone } => run::collect(&brain, source, full, allow_gone),
        Command::Work => run::work(&brain).map(|()| true),
        Command::Status => manage::status(&brain),
        Command::Tools => manage::tools(&brain).map(|()| true),
        Command::Retry { step } => manage::retry(&brain, &step).map(|()| true),
        Command::Rerun { step, yes } => manage::rerun(&brain, &step, yes).map(|()| true),
        Command::Key(key) => manage::key(&brain, &key).map(|()| true),
        Command::Mcp { who } => run::mcp(brain, who.as_deref()).map(|()| true),
        Command::Eval { questions, ask, who } => eval::run(&brain, &questions, who.as_deref(), ask),
        Command::TestAdapter { source } => manage::test_adapter(&brain, &source),
        Command::Tool(words) => ask::ask(&brain, &words).map(|()| true),
        Command::Join { a, b, who } => manage::one_or_two(&brain, &a, &b, who.as_deref(), true),
        Command::Part { a, b, who } => manage::one_or_two(&brain, &a, &b, who.as_deref(), false),
        Command::Backup => run::job(&brain, "backup").map(|()| true),
        Command::Init { .. }
        | Command::Adapters { .. }
        | Command::Modules
        | Command::BackupKey { .. }
        | Command::Restore { .. }
        | Command::ReadFile { .. } => Ok(true),
    }
}
