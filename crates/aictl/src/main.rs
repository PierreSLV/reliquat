// SPDX-License-Identifier: GPL-3.0-or-later

//! `aictl`: prints a snapshot of the local AI usage.

mod args;
mod render;

use std::io::{self, Write};
use std::process::ExitCode;

use args::{HELP, Mode, Options, parse_args};
use collector::{Collector, Config, codex_usage, config, ollama};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = match parse_args(&args) {
        Ok(mode) => mode,
        Err(msg) => {
            // Ignore stderr write errors: nothing more can be done.
            let _ = write!(io::stderr().lock(), "aictl: {msg}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    if matches!(mode, Mode::Models { .. } | Mode::Load(_) | Mode::Unload(_)) {
        let Ok(cfg) = Config::read_default() else {
            eprintln!("aictl: invalid configuration");
            return ExitCode::FAILURE;
        };
        if !cfg.local.ollama || (!matches!(mode, Mode::Models { .. }) && !cfg.control()) {
            eprintln!("aictl: Ollama disabled or read-only");
            return ExitCode::FAILURE;
        }
    }
    let result = match mode {
        Mode::Help => write!(io::stdout().lock(), "{HELP}"),
        Mode::Version => writeln!(io::stdout().lock(), "aictl {}", env!("CARGO_PKG_VERSION")),
        Mode::Models { json } => return finish_ollama(models_output(json)),
        Mode::Load(model) => {
            return finish_ollama(
                ollama::load(ollama::DEFAULT_BASE_URL, &model)
                    .map(|()| format!("Model {model} loaded.")),
            );
        }
        Mode::Unload(model) => {
            return finish_ollama(
                ollama::unload(ollama::DEFAULT_BASE_URL, &model)
                    .map(|()| format!("Model {model} unloaded.")),
            );
        }
        Mode::Run(options) if options.json => json_output(&options),
        Mode::Run(options) => take_snapshot(&options).and_then(|(snapshot, cfg)| {
            write!(
                io::stdout().lock(),
                "{}",
                render::render_configured(&snapshot, options.all_gpus, &cfg)
            )
        }),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // A closed pipe (e.g. `| head -1`) is a normal way to stop.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr().lock(), "aictl: {e}");
            ExitCode::FAILURE
        }
    }
}

fn take_snapshot(options: &Options) -> io::Result<(collector::Snapshot, Config)> {
    let cfg = match options.config.as_deref() {
        Some(f) => config::load(f),
        None => Config::read_default(),
    }
    .map_err(io::Error::other)?;
    let mut collector = Collector::new();
    collector.set_config(cfg);
    // The opt-in Codex poller shares its retry schedule with the panels.
    if collector.config().online(collector::ProviderId::Codex)
        && let Some(mut poller) = codex_usage::default_poller()
    {
        let _ = poller.poll(chrono::Utc::now());
    }
    Ok((collector.snapshot(), collector.config().clone()))
}

fn json_output(options: &Options) -> io::Result<()> {
    let (snapshot, _) = take_snapshot(options)?;
    let json = serde_json::to_string_pretty(&snapshot).map_err(io::Error::other)?;
    writeln!(io::stdout().lock(), "{json}")
}

/// Prints the text and returns success, or prints the error on stderr and
/// returns exit code 1.
fn finish_ollama(result: Result<String, collector::Error>) -> ExitCode {
    match result {
        Ok(text) => match writeln!(io::stdout().lock(), "{text}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(io::stderr().lock(), "aictl: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            let _ = writeln!(io::stderr().lock(), "aictl: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Output of `--models`: JSON array or one line per model.
fn models_output(json: bool) -> Result<String, collector::Error> {
    let models = ollama::list_installed(ollama::DEFAULT_BASE_URL)?;
    if json {
        Ok(serde_json::to_string_pretty(&models).unwrap_or_else(|_| "[]".to_string()))
    } else {
        Ok(render::render_models(&models))
    }
}
