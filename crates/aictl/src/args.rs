// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-line argument parsing.

use std::path::PathBuf;

/// Output options shared by the text and JSON modes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Options {
    pub json: bool,
    pub all_gpus: bool,
    /// Configuration file given with `--config`; `None` means the default one.
    pub config: Option<PathBuf>,
}

/// What the program was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Run(Options),
    /// `--models`: list the installed Ollama models.
    Models {
        json: bool,
    },
    /// `--load <model>`: load a model into Ollama.
    Load(String),
    /// `--unload <model>`: unload a model from Ollama.
    Unload(String),
    Help,
    Version,
}

/// Parses the arguments (without the program name).
///
/// `--help` and `--version` are exclusive modes: combined with anything else
/// they are an error. `--json`, `--all-gpus` and `--config <path>` may be
/// combined and repeated (the last `--config` wins). `--models`, `--load <model>`
/// and `--unload <model>` are exclusive with each other and with `--all-gpus`
/// and `--config`; only `--models` accepts `--json`.
pub fn parse_args(args: &[String]) -> Result<Mode, String> {
    let mut options = Options::default();
    let mut exclusive: Option<Mode> = None;
    let mut action: Option<Mode> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" => match iter.next() {
                Some(path) => options.config = Some(PathBuf::from(path)),
                None => return Err("--config needs a path".to_string()),
            },
            "--models" | "--load" | "--unload" => {
                let mode = match arg.as_str() {
                    "--models" => Mode::Models { json: false },
                    flag => match iter.next() {
                        Some(model) if flag == "--load" => Mode::Load(model.clone()),
                        Some(model) => Mode::Unload(model.clone()),
                        None => return Err(format!("{flag} needs a model name")),
                    },
                };
                if action.replace(mode).is_some() {
                    return Err("--models, --load and --unload cannot be combined".to_string());
                }
            }
            "--json" => options.json = true,
            "--all-gpus" => options.all_gpus = true,
            "--help" | "-h" => exclusive = Some(Mode::Help),
            "--version" | "-V" => exclusive = Some(Mode::Version),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if let Some(mode) = action {
        if exclusive.is_some() {
            return Err("--help and --version cannot be combined with other arguments".to_string());
        }
        if options.all_gpus || options.config.is_some() {
            return Err(
                "--models, --load and --unload cannot be combined with --all-gpus or --config"
                    .to_string(),
            );
        }
        return match mode {
            Mode::Models { .. } => Ok(Mode::Models { json: options.json }),
            _ if options.json => Err("--json is only valid with --models".to_string()),
            other => Ok(other),
        };
    }
    match exclusive {
        None => Ok(Mode::Run(options)),
        Some(mode) if args.len() == 1 => Ok(mode),
        Some(_) => Err("--help and --version cannot be combined with other arguments".to_string()),
    }
}

pub const HELP: &str = "\
aictl - inspect local AI usage (Ollama, GPU VRAM, Claude Code)

USAGE:
    aictl [OPTIONS]
    aictl --models [--json]
    aictl --load <model>
    aictl --unload <model>

OPTIONS:
        --json       Print the snapshot as JSON (always lists every GPU)
        --all-gpus   Show every GPU in text output (default: primary GPU only)
        --config <path>
                     Configuration file enabling or disabling providers
                     (default: $XDG_CONFIG_HOME/reliquat/config.toml)
        --models     List the models installed in Ollama (name, size, ...)
        --load <model>
                     Load a model into Ollama (modifies Ollama's state)
        --unload <model>
                     Unload a model from Ollama (modifies Ollama's state)
    -h, --help       Print this help
    -V, --version    Print the version

Claude Code subscription limits come from the status line script
`reliquat-statusline`; without it Claude Code shows as not detected.
";

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Mode, String> {
        let v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        parse_args(&v)
    }

    fn run(json: bool, all_gpus: bool) -> Result<Mode, String> {
        Ok(Mode::Run(Options {
            json,
            all_gpus,
            config: None,
        }))
    }

    #[test]
    fn modes() {
        assert_eq!(p(&[]), run(false, false));
        assert_eq!(p(&["--json"]), run(true, false));
        assert_eq!(p(&["--all-gpus"]), run(false, true));
        assert_eq!(p(&["--help"]), Ok(Mode::Help));
        assert_eq!(p(&["-h"]), Ok(Mode::Help));
        assert_eq!(p(&["--version"]), Ok(Mode::Version));
        assert_eq!(p(&["-V"]), Ok(Mode::Version));
    }

    #[test]
    fn combinations_any_order_and_repeats() {
        assert_eq!(p(&["--json", "--all-gpus"]), run(true, true));
        assert_eq!(p(&["--all-gpus", "--json"]), run(true, true));
        assert_eq!(p(&["--all-gpus", "--all-gpus"]), run(false, true));
        assert_eq!(p(&["--json", "--json"]), run(true, false));
    }

    #[test]
    fn exclusive_modes_reject_others() {
        assert!(p(&["--help", "--json"]).is_err());
        assert!(p(&["--json", "--help"]).is_err());
        assert!(p(&["--version", "--all-gpus"]).is_err());
        assert!(p(&["-V", "-h"]).is_err());
        assert!(p(&["--help", "--help"]).is_err());
    }

    #[test]
    fn config_option() {
        let with = |json, path: &str| {
            Ok(Mode::Run(Options {
                json,
                all_gpus: false,
                config: Some(PathBuf::from(path)),
            }))
        };
        assert_eq!(p(&["--config", "a.toml"]), with(false, "a.toml"));
        assert_eq!(p(&["--json", "--config", "a"]), with(true, "a"));
        assert_eq!(p(&["--config", "a", "--config", "b"]), with(false, "b"));
        assert!(p(&["--config"]).unwrap_err().contains("--config"));
        assert!(p(&["--help", "--config", "a"]).is_err());
    }

    #[test]
    fn ollama_control_modes() {
        assert_eq!(p(&["--models"]), Ok(Mode::Models { json: false }));
        assert_eq!(p(&["--models", "--json"]), Ok(Mode::Models { json: true }));
        assert_eq!(p(&["--json", "--models"]), Ok(Mode::Models { json: true }));
        assert_eq!(p(&["--load", "m:1"]), Ok(Mode::Load("m:1".into())));
        assert_eq!(p(&["--unload", "m:1"]), Ok(Mode::Unload("m:1".into())));
        assert!(p(&["--load"]).unwrap_err().contains("--load"));
        assert!(p(&["--unload"]).unwrap_err().contains("--unload"));
    }

    #[test]
    fn ollama_control_exclusions() {
        assert!(p(&["--models", "--load", "m"]).is_err());
        assert!(p(&["--load", "a", "--unload", "b"]).is_err());
        assert!(p(&["--load", "a", "--load", "b"]).is_err());
        assert!(p(&["--models", "--models"]).is_err());
        assert!(p(&["--models", "--all-gpus"]).is_err());
        assert!(p(&["--load", "m", "--config", "a"]).is_err());
        assert!(p(&["--load", "m", "--json"]).is_err());
        assert!(p(&["--json", "--unload", "m"]).is_err());
        assert!(p(&["--models", "--help"]).is_err());
        assert!(p(&["--version", "--models"]).is_err());
    }

    #[test]
    fn unknown_and_extra() {
        assert!(p(&["--nope"]).unwrap_err().contains("--nope"));
        assert!(p(&["--json", "x"]).is_err());
        assert!(p(&["--all-gpus", "x"]).is_err());
    }
}
