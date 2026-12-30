// SPDX-License-Identifier: GPL-3.0-or-later

//! Pure logic of the Ollama controls of the popup: which rows to show.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use collector::{GpuMemory, InstalledModel, OllamaStatus, primary_gpu};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Load,
    Unload,
}

/// Why an action failed. Clone, so that it can travel in a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Unreachable,
    Timeout,
    Other(String),
}

impl From<&collector::Error> for Failure {
    fn from(error: &collector::Error) -> Self {
        match error {
            collector::Error::OllamaUnreachable => Failure::Unreachable,
            collector::Error::OllamaTimeout => Failure::Timeout,
            collector::Error::OllamaHttp { status, message } => {
                if message.is_empty() {
                    Failure::Other(format!("HTTP {status}"))
                } else {
                    Failure::Other(message.clone())
                }
            }
            other => Failure::Other(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowState {
    Loaded {
        vram_bytes: u64,
        expires_at: Option<DateTime<Utc>>,
    },
    Installed {
        size_bytes: u64,
        exceeds_free_vram: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub name: String,
    pub state: RowState,
    pub pending: Option<Action>,
}

/// Margin added to the size on disk of a model to estimate the memory it
/// needs once loaded, in percent: the context and the runtime buffers come on
/// top of the weights (observed: 8.6 GiB on disk, 11.0 GiB loaded).
pub const VRAM_MARGIN_PERCENT: u64 = 30;

/// Estimated memory needed by a model of this size on disk.
pub fn estimated_vram(size_bytes: u64) -> u64 {
    let margin = u128::from(size_bytes) * u128::from(VRAM_MARGIN_PERCENT) / 100;
    u64::try_from(u128::from(size_bytes) + margin).unwrap_or(u64::MAX)
}

/// Free VRAM of the primary GPU. `None` without GPU.
pub fn free_vram(gpus: &[GpuMemory]) -> Option<u64> {
    primary_gpu(gpus)
        .filter(|g| g.vram_total_bytes > 0)
        .and_then(|gpu| gpu.vram_total_bytes.checked_sub(gpu.vram_used_bytes))
}

/// Rows of the Ollama section: loaded models first, then the installed
/// ones that are not loaded.
pub fn rows(
    installed: Option<&[InstalledModel]>,
    status: &OllamaStatus,
    pending: &BTreeMap<String, Action>,
    gpus: &[GpuMemory],
) -> Vec<ModelRow> {
    let free = free_vram(gpus);
    let mut out = Vec::new();
    let mut loaded_names: Vec<&str> = Vec::new();
    let running = matches!(status, OllamaStatus::Running { .. });
    if let OllamaStatus::Running { models, .. } = status {
        for model in models {
            loaded_names.push(&model.name);
            out.push(ModelRow {
                name: model.name.clone(),
                state: RowState::Loaded {
                    vram_bytes: model.size_vram_bytes,
                    expires_at: model.expires_at,
                },
                pending: pending.get(&model.name).copied(),
            });
        }
    }
    for model in installed.unwrap_or_default() {
        if loaded_names.contains(&model.name.as_str()) {
            continue;
        }
        let exceeds_free_vram =
            running && free.is_some_and(|free| estimated_vram(model.size_bytes) > free);
        out.push(ModelRow {
            name: model.name.clone(),
            state: RowState::Installed {
                size_bytes: model.size_bytes,
                exceeds_free_vram,
            },
            pending: pending.get(&model.name).copied(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector::OllamaModel;

    fn loaded(name: &str, vram: u64) -> OllamaModel {
        OllamaModel {
            name: name.into(),
            size_bytes: vram,
            size_vram_bytes: vram,
            context_length: None,
            parameter_size: None,
            quantization: None,
            expires_at: None,
        }
    }

    fn installed(name: &str, size: u64) -> InstalledModel {
        InstalledModel {
            name: name.into(),
            size_bytes: size,
            parameter_size: None,
            quantization: None,
            modified_at: None,
        }
    }

    fn gpu(used: u64, total: u64) -> GpuMemory {
        GpuMemory {
            card: "card0".into(),
            driver: None,
            display_name: None,
            pci_id: None,
            vram_used_bytes: used,
            vram_total_bytes: total,
            busy_percent: None,
        }
    }

    fn running(models: Vec<OllamaModel>) -> OllamaStatus {
        OllamaStatus::Running {
            version: None,
            models,
        }
    }

    #[test]
    fn loaded_first_then_installed_without_duplicates() {
        let list = [installed("a", 1), installed("b", 2), installed("c", 3)];
        let status = running(vec![loaded("b", 2)]);
        let out = rows(Some(&list), &status, &BTreeMap::new(), &[]);
        let names: Vec<&str> = out.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["b", "a", "c"]);
        assert!(matches!(out[0].state, RowState::Loaded { .. }));
        assert!(matches!(out[1].state, RowState::Installed { .. }));
    }

    #[test]
    fn loaded_models_keep_their_order() {
        let status = running(vec![loaded("z", 1), loaded("a", 1)]);
        let out = rows(None, &status, &BTreeMap::new(), &[]);
        let names: Vec<&str> = out.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["z", "a"]);
    }

    #[test]
    fn estimated_vram_adds_the_margin() {
        assert_eq!(VRAM_MARGIN_PERCENT, 30);
        assert_eq!(estimated_vram(0), 0);
        assert_eq!(estimated_vram(100), 130);
        assert_eq!(estimated_vram(u64::MAX), u64::MAX);
    }

    #[test]
    fn exceeds_free_vram_compares_the_estimate() {
        // Estimates: 130 and 65.
        let list = [installed("big", 100), installed("small", 50)];
        let exceeds = |free: u64| -> Vec<bool> {
            let gpus = [gpu(1000 - free, 1000)];
            rows(Some(&list), &running(vec![]), &BTreeMap::new(), &gpus)
                .into_iter()
                .map(|row| match row.state {
                    RowState::Installed {
                        exceeds_free_vram, ..
                    } => exceeds_free_vram,
                    RowState::Loaded { .. } => panic!("nothing is loaded"),
                })
                .collect()
        };
        // The estimate just fits.
        assert_eq!(exceeds(130), [false, false]);
        assert_eq!(exceeds(129), [true, false]);
        // The size on disk fits, the estimate does not.
        assert_eq!(exceeds(100), [true, false]);
        assert_eq!(exceeds(64), [true, true]);
    }

    #[test]
    fn no_gpu_never_exceeds() {
        let list = [installed("big", u64::MAX)];
        let out = rows(Some(&list), &running(vec![]), &BTreeMap::new(), &[]);
        assert!(matches!(
            out[0].state,
            RowState::Installed {
                exceeds_free_vram: false,
                ..
            }
        ));
    }

    #[test]
    fn unreachable_shows_installed_only() {
        let list = [installed("a", u64::MAX)];
        let gpus = [gpu(100, 100)];
        let out = rows(
            Some(&list),
            &OllamaStatus::Unreachable,
            &BTreeMap::new(),
            &gpus,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].state,
            RowState::Installed {
                size_bytes: u64::MAX,
                exceeds_free_vram: false
            }
        );
    }

    #[test]
    fn pending_is_attached_by_name() {
        let list = [installed("a", 1), installed("b", 1)];
        let status = running(vec![loaded("c", 1)]);
        let mut pending = BTreeMap::new();
        pending.insert("a".to_string(), Action::Load);
        pending.insert("c".to_string(), Action::Unload);
        let out = rows(Some(&list), &status, &pending, &[]);
        assert_eq!(out[0].pending, Some(Action::Unload));
        assert_eq!(out[1].pending, Some(Action::Load));
        assert_eq!(out[2].pending, None);
    }

    #[test]
    fn no_installed_list_shows_loaded_only() {
        let status = running(vec![loaded("a", 1)]);
        let out = rows(None, &status, &BTreeMap::new(), &[]);
        assert_eq!(out.len(), 1);
        assert!(rows(None, &OllamaStatus::Unreachable, &BTreeMap::new(), &[]).is_empty());
    }

    #[test]
    fn free_vram_rejects_inconsistent_counters() {
        assert_eq!(free_vram(&[]), None);
        assert_eq!(free_vram(&[gpu(30, 100)]), Some(70));
        assert_eq!(free_vram(&[gpu(150, 100)]), None);
        assert_eq!(free_vram(&[gpu(0, 10), gpu(20, 100)]), Some(80));
    }

    #[test]
    fn failure_from_error() {
        use collector::Error;
        assert_eq!(
            Failure::from(&Error::OllamaUnreachable),
            Failure::Unreachable
        );
        assert_eq!(Failure::from(&Error::OllamaTimeout), Failure::Timeout);
        assert_eq!(
            Failure::from(&Error::OllamaHttp {
                status: 404,
                message: "not found".into()
            }),
            Failure::Other("not found".into())
        );
        assert_eq!(
            Failure::from(&Error::OllamaHttp {
                status: 500,
                message: String::new()
            }),
            Failure::Other("HTTP 500".into())
        );
        assert!(matches!(
            Failure::from(&Error::Config("x".into())),
            Failure::Other(_)
        ));
    }
}
