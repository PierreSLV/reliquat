// SPDX-License-Identifier: GPL-3.0-or-later

//! Pure text rendering of a snapshot.

use std::fmt::Write;

use chrono::{DateTime, Utc};
use collector::{
    ClaudeUsage, DataSource, GpuMemory, InstalledModel, OllamaModel, OllamaStatus, ProviderReport,
    ProviderStatus, ProviderUsage, Snapshot,
};

const GIB: f64 = (1u64 << 30) as f64;

/// Formats a byte count as GiB with one decimal.
pub fn format_size(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / GIB)
}

/// One line per installed model: name, size, parameters, quantization.
/// No trailing newline.
pub fn render_models(models: &[InstalledModel]) -> String {
    if models.is_empty() {
        return "No installed models.".to_string();
    }
    models
        .iter()
        .map(|m| {
            let mut line = format!("{}  {}", m.name, format_size(m.size_bytes));
            for extra in [&m.parameter_size, &m.quantization].into_iter().flatten() {
                line.push_str("  ");
                line.push_str(extra);
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Formats a duration in seconds: `12s`, `4m 12s`, `2h 15m`, `3d 4h`.
pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86_400 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    }
}

/// Formats a token count compactly: `262`, `164.7k`, `5.4M`.
pub fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// Coarse age for the `captured ... ago` line: `12m`, `2h 5m`, `3d 4h`.
fn format_age(secs: u64) -> String {
    if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format_duration(secs)
    }
}

/// Renders the snapshot as human-readable text, one trailing newline per line.
///
/// Unless `all_gpus` is set, only the primary GPU is listed.
#[cfg(test)]
fn render_text(snapshot: &Snapshot, all_gpus: bool) -> String {
    render_configured(snapshot, all_gpus, &collector::Config::default())
}
pub fn render_configured(snapshot: &Snapshot, all_gpus: bool, cfg: &collector::Config) -> String {
    let mut out = String::new();
    render_ollama(&mut out, &snapshot.ollama, snapshot.taken_at);
    if cfg.local.gpu {
        render_gpus(&mut out, snapshot, all_gpus || cfg.local.all_gpus);
    }
    render_providers(&mut out, &snapshot.providers, snapshot.taken_at);
    if cfg.providers.claude {
        render_claude(&mut out, &snapshot.claude, snapshot.taken_at);
    }
    render_codex_models(&mut out, snapshot);
    out
}

/// Codex tokens per model, over the window shared with the Claude models.
/// Nothing is printed when there is no Codex model.
fn render_codex_models(out: &mut String, snapshot: &Snapshot) {
    if snapshot.codex_models.is_empty() {
        return;
    }
    let w = &snapshot.model_window;
    let source = if w.estimated {
        "local estimate"
    } else {
        "account session"
    };
    let _ = writeln!(out, "Codex models:");
    let _ = writeln!(
        out,
        "  {source}: window {}-{} UTC",
        w.start.format("%H:%M"),
        w.end.format("%H:%M")
    );
    for (model, t) in &snapshot.codex_models {
        let name = if model == collector::codex_tokens::UNKNOWN_MODEL {
            "unknown model"
        } else {
            model
        };
        let _ = writeln!(
            out,
            "    {name}: {} in+out (input {}, output {}), cache {}",
            format_tokens(t.input_output()),
            format_tokens(t.input),
            format_tokens(t.output),
            format_tokens(t.cache())
        );
    }
}

fn render_ollama(out: &mut String, status: &OllamaStatus, now: DateTime<Utc>) {
    match status {
        OllamaStatus::Disabled => (),
        OllamaStatus::Unreachable => {
            let _ = writeln!(out, "Ollama: not running");
        }
        OllamaStatus::Running { version, models } => {
            match version {
                Some(v) => {
                    let _ = writeln!(out, "Ollama: running (version {v})");
                }
                None => {
                    let _ = writeln!(out, "Ollama: running");
                }
            }
            if models.is_empty() {
                let _ = writeln!(out, "  (no model loaded)");
            }
            for m in models {
                let _ = writeln!(out, "  {}", model_line(m, now));
            }
        }
    }
}

fn model_line(m: &OllamaModel, now: DateTime<Utc>) -> String {
    let place = match m.gpu_fraction() {
        None => "GPU ?".to_string(),
        Some(f) if f <= 0.0 => "100% CPU".to_string(),
        Some(f) => format!("{}% GPU", (f * 100.0).round() as u32),
    };
    let mut line = format!("{}  {}  {}", m.name, format_size(m.size_bytes), place);
    if let Some(ctx) = m.context_length {
        let _ = write!(line, "  ctx {ctx}");
    }
    let details: Vec<&str> = [m.parameter_size.as_deref(), m.quantization.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !details.is_empty() {
        let _ = write!(line, "  {}", details.join(" "));
    }
    match m.expires_at {
        None => line.push_str("  expires: never"),
        Some(t) if t <= now => line.push_str("  expired"),
        Some(t) => {
            let _ = write!(
                line,
                "  expires in {}",
                format_duration((t - now).num_seconds().max(0) as u64)
            );
        }
    }
    line
}

fn render_gpus(out: &mut String, snapshot: &Snapshot, all_gpus: bool) {
    let gpus = &snapshot.gpus;
    let Some(primary) = snapshot.primary_gpu() else {
        let _ = writeln!(out, "GPU: none detected");
        return;
    };
    let _ = writeln!(out, "GPU:");
    if !all_gpus {
        let _ = writeln!(out, "{}", gpu_line(primary));
        let hidden = gpus.len() - 1;
        if hidden > 0 {
            let plural = if hidden == 1 { "" } else { "s" };
            let _ = writeln!(out, "  ({hidden} other GPU{plural} hidden, use --all-gpus)");
        }
        return;
    }
    for g in gpus {
        let mut line = gpu_line(g);
        if gpus.len() > 1 && std::ptr::eq(g, primary) {
            line.push_str("  [primary]");
        }
        let _ = writeln!(out, "{line}");
    }
}

fn gpu_line(g: &GpuMemory) -> String {
    let mut ident = g.card.clone();
    let tags: Vec<&str> = [g.driver.as_deref(), g.pci_id.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !tags.is_empty() {
        let _ = write!(ident, " ({})", tags.join(" "));
    }
    let mut line = format!(
        "  {ident}  {} / {} VRAM",
        format_size(g.vram_used_bytes).trim_end_matches(" GiB"),
        format_size(g.vram_total_bytes)
    );
    if g.vram_total_bytes > 0 {
        let pct = g.vram_used_bytes as f64 * 100.0 / g.vram_total_bytes as f64;
        let _ = write!(line, " ({}%)", pct.round() as u64);
    }
    if let Some(b) = g.busy_percent {
        let _ = write!(line, "  busy {b}%");
    }
    line
}

/// Age after which the capture time of the quotas is shown.
const STALE_LIMITS_SECS: i64 = 300;

fn render_providers(out: &mut String, reports: &[ProviderReport], now: DateTime<Utc>) {
    let _ = writeln!(out, "Subscriptions");
    for report in reports {
        match &report.status {
            ProviderStatus::Disabled => {
                let _ = writeln!(out, "  {}: disabled", report.name);
            }
            ProviderStatus::Absent => {
                let _ = writeln!(out, "  {}: not detected", report.name);
            }
            ProviderStatus::NoQuota { plan } => {
                let _ = match plan {
                    Some(plan) => writeln!(out, "  {}: no quota (plan {plan})", report.name),
                    None => writeln!(out, "  {}: no quota", report.name),
                };
            }
            ProviderStatus::Available(usage) => render_usage(out, report, usage, now),
        }
    }
}

fn render_usage(
    out: &mut String,
    report: &ProviderReport,
    usage: &ProviderUsage,
    now: DateTime<Utc>,
) {
    let source = match report.source {
        DataSource::Local => "local",
        DataSource::Cloud => "cloud",
    };
    match &usage.plan {
        Some(plan) => {
            let _ = writeln!(out, "  {} ({source}, {plan})", report.name);
        }
        None => {
            let _ = writeln!(out, "  {} ({source})", report.name);
        }
    }
    for w in &usage.windows {
        // A window that ended has no known figure: a dash, never "0 %".
        if w.expired {
            let _ = writeln!(out, "    {:<5}   — %  window ended, no newer data", w.label);
            continue;
        }
        let pct = w.used_percent.round() as i64;
        let detail = match w.resets_at {
            Some(at) => format!(
                "resets in {}",
                format_duration((at - now).num_seconds().max(0) as u64)
            ),
            None => "reset time unknown".to_string(),
        };
        let _ = writeln!(out, "    {:<5}{pct:>4} %  {detail}", w.label);
        let age = w.age(now).num_seconds();
        if age > STALE_LIMITS_SECS {
            let _ = writeln!(out, "    captured {} ago", format_age(age as u64));
        }
    }
}

fn render_claude(out: &mut String, claude: &ClaudeUsage, now: DateTime<Utc>) {
    let _ = writeln!(out, "Claude Code:");
    match &claude.current {
        None => {
            let _ = writeln!(out, "  local estimate: no active window");
        }
        Some(w) => {
            let remaining = (w.end - now).num_seconds().max(0) as u64;
            let source = if w.estimated {
                "local estimate"
            } else {
                "account session"
            };
            let _ = writeln!(
                out,
                "  {source}: window {}-{} UTC, ends in {}",
                w.start.format("%H:%M"),
                w.end.format("%H:%M"),
                format_duration(remaining)
            );
            let t = &w.tokens;
            let _ = writeln!(
                out,
                "  tokens: {} in+out (input {}, output {}), {} responses",
                format_tokens(t.input_output()),
                format_tokens(t.input),
                format_tokens(t.output),
                w.message_count
            );
            let _ = writeln!(
                out,
                "  cache: {} (write {}, read {})",
                format_tokens(t.cache()),
                format_tokens(t.cache_creation),
                format_tokens(t.cache_read)
            );
            for (model, t) in &w.by_model {
                let _ = writeln!(
                    out,
                    "    {model}: {} in+out",
                    format_tokens(t.input_output())
                );
            }
        }
    }
    let _ = writeln!(
        out,
        "  today: {} in+out, cache {}",
        format_tokens(claude.today.input_output()),
        format_tokens(claude.today.cache())
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn models_listing() {
        use collector::InstalledModel;
        assert_eq!(render_models(&[]), "No installed models.");
        let m = |name: &str, p: Option<&str>| InstalledModel {
            name: name.into(),
            size_bytes: 1 << 30,
            parameter_size: p.map(String::from),
            quantization: p.map(|_| "Q4_K_M".to_string()),
            modified_at: None,
        };
        assert_eq!(
            render_models(&[m("a", Some("8B")), m("b", None)]),
            "a  1.0 GiB  8B  Q4_K_M\nb  1.0 GiB"
        );
    }

    use super::*;
    use chrono::{Duration, TimeZone};
    use collector::{ClaudeUsageWindow, ProviderId, QuotaWindow, TokenCounts, WindowKind};
    use std::collections::BTreeMap;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2030, 1, 1, 10, 45, 0).unwrap()
    }

    fn model(size: u64, vram: u64, exp: Option<DateTime<Utc>>) -> OllamaModel {
        OllamaModel {
            name: "test-model:latest".into(),
            size_bytes: size,
            size_vram_bytes: vram,
            context_length: Some(4096),
            parameter_size: Some("8.0B".into()),
            quantization: Some("Q4_K_M".into()),
            expires_at: exp,
        }
    }

    fn snap(
        ollama: OllamaStatus,
        gpus: Vec<GpuMemory>,
        current: Option<ClaudeUsageWindow>,
    ) -> Snapshot {
        Snapshot {
            taken_at: now(),
            ollama,
            gpus,
            claude: ClaudeUsage {
                current,
                today: TokenCounts {
                    input: 20,
                    ..Default::default()
                },
            },
            providers: vec![],
            model_window: collector::ModelWindow {
                start: now(),
                end: now(),
                estimated: true,
            },
            codex_models: Default::default(),
        }
    }

    fn running(models: Vec<OllamaModel>) -> OllamaStatus {
        OllamaStatus::Running {
            version: Some("0.5.1".into()),
            models,
        }
    }

    const G: u64 = 1 << 30;

    fn text_for(m: OllamaModel) -> String {
        render_text(&snap(running(vec![m]), vec![], None), false)
    }

    #[test]
    fn ollama_full_gpu_expiring() {
        let t = text_for(model(6 * G, 6 * G, Some(now() + Duration::seconds(252))));
        assert!(t.starts_with("Ollama: running (version 0.5.1)\n"));
        assert!(t.contains(
            "  test-model:latest  6.0 GiB  100% GPU  ctx 4096  8.0B Q4_K_M  expires in 4m 12s\n"
        ));
    }

    #[test]
    fn ollama_partial_gpu() {
        let t = text_for(model(4 * G, G, None));
        assert!(t.contains("25% GPU"));
    }

    #[test]
    fn ollama_cpu_and_unknown() {
        assert!(text_for(model(4 * G, 0, None)).contains("100% CPU"));
        assert!(text_for(model(0, 0, None)).contains("GPU ?"));
    }

    #[test]
    fn ollama_never_and_expired() {
        assert!(text_for(model(G, G, None)).contains("expires: never"));
        let t = text_for(model(G, G, Some(now() - Duration::seconds(5))));
        assert!(t.contains("  expired\n"));
    }

    #[test]
    fn ollama_empty_and_unreachable() {
        let t = render_text(&snap(running(vec![]), vec![], None), false);
        assert!(t.contains("  (no model loaded)\n"));
        let t = render_text(&snap(OllamaStatus::Unreachable, vec![], None), false);
        assert!(t.starts_with("Ollama: not running\n"));
    }

    fn gpu(used: u64, total: u64, busy: Option<u8>) -> GpuMemory {
        GpuMemory {
            card: "card1".into(),
            driver: Some("amdgpu".into()),
            display_name: None,
            pci_id: Some("1002:7550".into()),
            vram_used_bytes: used,
            vram_total_bytes: total,
            busy_percent: busy,
        }
    }

    fn gpu_text(g: GpuMemory) -> String {
        render_text(&snap(OllamaStatus::Unreachable, vec![g], None), false)
    }

    #[test]
    fn gpu_with_busy() {
        let t = gpu_text(gpu(4 * G, 16 * G, Some(37)));
        assert!(
            t.contains("GPU:\n  card1 (amdgpu 1002:7550)  4.0 / 16.0 GiB VRAM (25%)  busy 37%\n")
        );
    }

    #[test]
    fn gpu_without_busy_and_zero_total() {
        let t = gpu_text(gpu(4 * G, 16 * G, None));
        assert!(t.contains("VRAM (25%)\n"));
        let t = gpu_text(gpu(0, 0, None));
        assert!(t.contains("0.0 / 0.0 GiB VRAM\n"));
        assert!(!t.contains('%'));
    }

    fn named(card: &str, total: u64) -> GpuMemory {
        GpuMemory {
            card: card.into(),
            ..gpu(G, total, None)
        }
    }

    fn multi_text(gpus: Vec<GpuMemory>, all: bool) -> String {
        render_text(&snap(OllamaStatus::Unreachable, gpus, None), all)
    }

    #[test]
    fn single_gpu_has_no_hint_nor_tag() {
        for all in [false, true] {
            let t = multi_text(vec![named("card0", 16 * G)], all);
            assert!(t.contains("GPU:\n  card0 "));
            assert!(!t.contains("hidden"));
            assert!(!t.contains("[primary]"));
        }
    }

    #[test]
    fn two_gpus_default_shows_primary_only() {
        let t = multi_text(vec![named("card0", G / 2), named("card1", 16 * G)], false);
        assert!(t.contains("  card1 "));
        assert!(!t.contains("card0"));
        assert!(!t.contains("[primary]"));
        assert!(t.contains("  (1 other GPU hidden, use --all-gpus)\n"));
    }

    #[test]
    fn three_gpus_default_pluralizes() {
        let t = multi_text(
            vec![
                named("card0", G / 2),
                named("card1", 16 * G),
                named("card2", G),
            ],
            false,
        );
        assert!(t.contains("  (2 other GPUs hidden, use --all-gpus)\n"));
        assert!(!t.contains("card2 "));
    }

    #[test]
    fn two_gpus_all_marks_primary() {
        let t = multi_text(vec![named("card0", G / 2), named("card1", 16 * G)], true);
        assert!(t.contains("  card0 "));
        let line = t.lines().find(|l| l.contains("card1")).unwrap();
        assert!(line.ends_with("  [primary]"));
        assert!(
            !t.lines()
                .find(|l| l.contains("card0"))
                .unwrap()
                .contains("[primary]")
        );
        assert!(!t.contains("hidden"));
    }

    #[test]
    fn gpu_none() {
        let t = render_text(&snap(OllamaStatus::Unreachable, vec![], None), false);
        assert!(t.contains("GPU: none detected\n"));
    }

    fn window(tokens: TokenCounts, by_model: BTreeMap<String, TokenCounts>) -> ClaudeUsageWindow {
        ClaudeUsageWindow {
            start: Utc.with_ymd_and_hms(2030, 1, 1, 8, 0, 0).unwrap(),
            end: Utc.with_ymd_and_hms(2030, 1, 1, 13, 0, 0).unwrap(),
            is_active: true,
            estimated: true,
            tokens,
            by_model,
            message_count: 2,
            last_activity: now(),
        }
    }

    fn claude_text(w: Option<ClaudeUsageWindow>) -> String {
        render_text(&snap(OllamaStatus::Unreachable, vec![], w), false)
    }

    #[test]
    fn claude_window_two_models() {
        let mut by_model = BTreeMap::new();
        let a = TokenCounts {
            input: 110,
            output: 164_590,
            cache_creation: 481_400,
            cache_read: 5_400_000,
        };
        let b = TokenCounts {
            input: 5,
            ..Default::default()
        };
        by_model.insert("model-a".to_string(), a);
        by_model.insert("model-b".to_string(), b);
        let mut tokens = a;
        tokens += b;
        let t = claude_text(Some(window(tokens, by_model)));
        assert!(t.contains("  local estimate: window 08:00-13:00 UTC, ends in 2h 15m\n"));
        assert!(t.contains(
            "  tokens: 164.7k in+out (input 115, output 164.6k), 2 responses\n  cache: 5.9M (write 481.4k, read 5.4M)\n"
        ));
        assert!(t.contains("    model-a: 164.7k in+out\n    model-b: 5 in+out\n"));
        assert!(t.ends_with("  today: 20 in+out, cache 0\n"));
    }

    #[test]
    fn claude_no_window() {
        let t = claude_text(None);
        assert!(t.contains(
            "Claude Code:\n  local estimate: no active window\n  today: 20 in+out, cache 0\n"
        ));
    }

    fn qw(kind: WindowKind, minutes: u32, pct: f32, resets_in: i64, age: i64) -> QuotaWindow {
        QuotaWindow::from_capture(
            kind,
            Some(minutes),
            pct,
            Some(now() + Duration::seconds(resets_in)),
            now() - Duration::seconds(age),
            now(),
        )
    }

    fn report(id: ProviderId, status: ProviderStatus) -> ProviderReport {
        ProviderReport {
            id,
            name: id.display_name(),
            source: DataSource::Local,
            status,
        }
    }

    fn available(plan: Option<&str>, windows: Vec<QuotaWindow>) -> ProviderStatus {
        ProviderStatus::Available(ProviderUsage {
            plan: plan.map(str::to_string),
            windows,
        })
    }

    fn subs_text(reports: Vec<ProviderReport>) -> String {
        let mut s = snap(OllamaStatus::Unreachable, vec![], None);
        s.providers = reports;
        render_text(&s, false)
    }

    #[test]
    fn subscriptions_available_without_plan() {
        let t = subs_text(vec![report(
            ProviderId::Claude,
            available(
                None,
                vec![
                    qw(WindowKind::Session, 300, 42.0, 7800, 30),
                    qw(WindowKind::Weekly, 10_080, 12.0, 3 * 86_400 + 4 * 3600, 30),
                ],
            ),
        )]);
        assert!(t.contains(
            "Subscriptions\n  Claude Code (local)\n    5 h    42 %  resets in 2h 10m\n    7 d    12 %  resets in 3d 4h\nClaude Code:"
        ));
        assert!(!t.contains("captured"));
    }

    #[test]
    fn subscriptions_with_plan_cloud_and_expired() {
        let mut r = report(
            ProviderId::Codex,
            available(
                Some("plus"),
                vec![
                    qw(WindowKind::Session, 300, 80.0, -10, 30),
                    qw(WindowKind::Weekly, 10_080, 31.0, 5 * 86_400 + 3600, 30),
                ],
            ),
        );
        r.source = DataSource::Cloud;
        let t = subs_text(vec![r]);
        assert!(t.contains(
            "  Codex (cloud, plus)\n    5 h     — %  window ended, no newer data\n    7 d    31 %  resets in 5d 1h\n"
        ));
        assert!(!t.contains(" 0 %"));
    }

    #[test]
    fn subscriptions_without_quota_show_no_percentage() {
        let t = subs_text(vec![
            report(
                ProviderId::Codex,
                ProviderStatus::NoQuota {
                    plan: Some("api".to_string()),
                },
            ),
            report(ProviderId::Claude, ProviderStatus::NoQuota { plan: None }),
        ]);
        assert!(t.contains("  Codex: no quota (plan api)\n"));
        assert!(t.contains("  Claude Code: no quota\n"));
        assert!(!t.contains('%'));
        let v = serde_json::to_value(report(
            ProviderId::Codex,
            ProviderStatus::NoQuota {
                plan: Some("api".to_string()),
            },
        ))
        .unwrap();
        assert_eq!(v["state"], "no_quota");
        assert_eq!(v["plan"], "api");
        assert!(v.get("windows").is_none());
    }

    #[test]
    fn subscriptions_absent_and_disabled() {
        let t = subs_text(vec![
            report(ProviderId::Claude, ProviderStatus::Absent),
            report(ProviderId::Codex, ProviderStatus::Disabled),
        ]);
        assert!(t.contains("Subscriptions\n  Claude Code: not detected\n  Codex: disabled\n"));
    }

    #[test]
    fn subscriptions_captured_threshold_per_window() {
        let t = subs_text(vec![report(
            ProviderId::Claude,
            available(None, vec![qw(WindowKind::Session, 300, 1.0, 600, 300)]),
        )]);
        assert!(!t.contains("captured"));
        let t = subs_text(vec![report(
            ProviderId::Claude,
            available(
                None,
                vec![
                    qw(WindowKind::Session, 300, 1.0, 600, 3000),
                    qw(WindowKind::Weekly, 10_080, 1.0, 600, 720),
                ],
            ),
        )]);
        assert!(t.contains("    captured 50m ago\n"));
        assert!(t.contains("    captured 12m ago\n"));
    }

    #[test]
    fn subscriptions_percent_rounding() {
        let t = subs_text(vec![report(
            ProviderId::Claude,
            available(None, vec![qw(WindowKind::Session, 300, 72.5, 60, 0)]),
        )]);
        assert!(t.contains("73 %"));
    }

    #[test]
    fn provider_report_json_shape() {
        let r = report(
            ProviderId::Codex,
            available(
                Some("plus"),
                vec![qw(WindowKind::Session, 300, 42.0, 600, 0)],
            ),
        );
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["id"], "codex");
        assert_eq!(v["name"], "Codex");
        assert_eq!(v["source"], "local");
        assert_eq!(v["state"], "available");
        assert_eq!(v["plan"], "plus");
        assert_eq!(v["windows"][0]["label"], "5 h");
        let v = serde_json::to_value(report(ProviderId::Codex, ProviderStatus::Absent)).unwrap();
        assert_eq!(v["state"], "absent");
        let v = serde_json::to_value(report(ProviderId::Claude, ProviderStatus::Absent)).unwrap();
        assert_eq!(v["id"], "claude");
        assert_eq!(v["name"], "Claude Code");
    }

    #[test]
    fn tokens_format() {
        assert_eq!(format_tokens(0), "0");
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(1000), "1.0k");
        assert_eq!(format_tokens(164_746), "164.7k");
        assert_eq!(format_tokens(5_370_129), "5.4M");
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0.0 GiB");
        assert_eq!(format_size(G), "1.0 GiB");
        assert_eq!(format_size(G + G / 2), "1.5 GiB");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(12), "12s");
        assert_eq!(format_duration(252), "4m 12s");
        assert_eq!(format_duration(8100), "2h 15m");
        assert_eq!(format_duration(3 * 86_400 + 4 * 3600 + 59), "3d 4h");
        assert_eq!(format_duration(86_400), "1d 0h");
    }

    #[test]
    fn codex_models_block() {
        let mut s = snap(OllamaStatus::Unreachable, vec![], None);
        assert!(!render_text(&s, false).contains("Codex models"));

        s.model_window = collector::ModelWindow {
            start: now() - Duration::hours(5),
            end: now(),
            estimated: false,
        };
        let tc = |input, output, cache_read| TokenCounts {
            input,
            output,
            cache_read,
            ..Default::default()
        };
        s.codex_models = BTreeMap::from([
            ("gpt-test".to_string(), tc(184, 10, 13_696)),
            (
                collector::codex_tokens::UNKNOWN_MODEL.to_string(),
                tc(5, 1, 0),
            ),
        ]);
        let t = render_text(&s, false);
        assert!(t.contains("Codex models:\n  account session: window 05:45-10:45 UTC\n"));
        assert!(t.contains("    gpt-test: 194 in+out (input 184, output 10), cache 13.7k\n"));
        assert!(t.contains("    unknown model: 6 in+out (input 5, output 1), cache 0\n"));
        assert!(!t.contains("    unknown:"));

        s.model_window.estimated = true;
        assert!(render_text(&s, false).contains("  local estimate: window 05:45-10:45 UTC"));
    }
}
