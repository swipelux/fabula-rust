use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result};
use fabula_core::collect::Run;
use fabula_core::{Brain, Stop};
use tokio::runtime::Runtime;

use crate::ask::who;

/// Collects and works on threads of its own, and answers over HTTP, until Ctrl-C.
pub fn run(brain: Brain, only_serve: bool) -> Result<()> {
    let brain = Arc::new(brain);
    let stop = Stop::default();
    let runtime = Runtime::new()?;
    let listen = brain.config.server.listen.clone();
    let listener = runtime.block_on(tokio::net::TcpListener::bind(&listen)).with_context(|| {
        format!("{listen} cannot be listened on; another Fabula may run, or set server.listen")
    })?;
    if !brain.registry.web_files.is_empty() {
        println!(
            "The page for people is at http://{listen}/. `fabula key add <name>` makes a key to open it."
        );
    }
    println!("Fabula answers agents at http://{listen}/mcp. Stop with Ctrl-C.");
    let worker = (!only_serve).then(|| {
        let (brain, stop) = (brain.clone(), stop.clone());
        thread::spawn(move || brain.run(&stop))
    });
    let until = told_to_stop();
    let served = runtime.block_on(fabula_server::serve(brain, listener, until));
    println!("Stopping; what is under way is finished first.");
    stop.stop();
    if let Some(worker) = worker {
        let _ = worker.join();
    }
    Ok(served?)
}

/// Ends when someone presses Ctrl-C, or when what started us (systemd, launchd, a container) tells us to stop.
async fn told_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

pub fn mcp(brain: Brain, name: Option<&str>) -> Result<()> {
    let who = who(&brain, name)?;
    Runtime::new()?.block_on(fabula_server::serve_stdio(Arc::new(brain), who)).map_err(anyhow::Error::msg)
}

/// False when a source could not be read to its end.
pub fn collect(brain: &Brain, source: Option<String>, full: bool, allow_gone: bool) -> Result<bool> {
    let stop = Stop::default();
    let all = brain.config.sources.iter().filter(|(_, source)| source.enabled).map(|(name, _)| name.clone());
    let names = source.map_or_else(|| all.collect(), |name| vec![name]);
    if names.is_empty() {
        println!("The config has no source yet. `fabula adapters` lists what one can read.");
    }
    let mut well = true;
    for name in names {
        match brain.collect(&name, full, allow_gone, &stop) {
            Ok(runs) => {
                for run in &runs {
                    println!("{name}/{}: {}", called(run), told(run));
                    well &= run.error.is_none() && run.doubted == 0 && run.failed == 0;
                }
            }
            Err(error) => {
                println!("{name}: {error}");
                // So that `fabula status` tells it too, when nobody reads what this prints.
                brain.log_unstarted(&name, &error);
                well = false;
            }
        }
    }
    work(brain)?;
    Ok(well)
}

/// A channel by its name, and a part of a repository by its own.
fn called(run: &Run) -> &str {
    run.title.as_deref().filter(|title| !run.stream.contains(title)).unwrap_or(&run.stream)
}

fn told(run: &Run) -> String {
    let mut told =
        format!("{} new, {} changed, {} the same, {} gone", run.new, run.changed, run.same, run.gone);
    if run.failed > 0 {
        told += &format!(", {} could not be read", run.failed);
    }
    if run.doubted > 0 {
        told += &format!("; {} were not listed, too many to believe: see `fabula status`", run.doubted);
    }
    if let Some(error) = &run.error {
        told += &format!("; it stopped early: {error}");
    }
    told
}

pub fn work(brain: &Brain) -> Result<()> {
    let stop = Stop::default();
    let done = brain.work(&stop)?;
    println!("{done} steps done");
    for job in brain.due_jobs()? {
        println!("{}: {}", job.name(), brain.run_job(&*job, &stop)?);
    }
    Ok(())
}

/// Runs one job now, whether it is due or not.
pub fn job(brain: &Brain, name: &str) -> Result<()> {
    let job = brain.registry.jobs.iter().find(|job| job.name() == name).cloned();
    let job = job.with_context(|| format!("the module `{name}` is off; turn it on under [modules]"))?;
    println!("{name}: {}", brain.run_job(&*job, &Stop::default())?);
    Ok(())
}
