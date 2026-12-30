// SPDX-License-Identifier: GPL-3.0-or-later
//! Export the displayed snapshot without rereading the database or source logs.
use super::*;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

#[derive(Serialize)]
struct Row {
    source: &'static str,
    start_utc: String,
    end_utc: String,
    metric: &'static str,
    item: String,
    window_minutes: Option<u32>,
    value: serde_json::Number,
    unit: &'static str,
}
fn iso(at: i64) -> String {
    DateTime::<Utc>::from_timestamp(at, 0)
        .expect("valid observation date")
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl View {
    pub fn exportable(&self) -> bool {
        if self.query.local {
            !self.local.cards.is_empty()
                || self.local.loaded.is_some()
                || !self.local.seconds.is_empty()
                || self.local.change.is_some()
        } else {
            !self.quotas.is_empty() || !self.tokens.is_empty()
        }
    }
    fn source_key(&self) -> &'static str {
        if self.query.local {
            "local"
        } else {
            self.query.source.key()
        }
    }
    pub fn includes_names(&self, model: &str) -> bool {
        self.prefs.detail > 0
            && if self.query.local {
                self.local.seconds.keys().any(|k| !k.is_empty())
            } else {
                !self.selected_model(model).is_empty()
            }
    }
    fn rows(&self, model: &str) -> Vec<Row> {
        let model = if self.prefs.detail > 0 { model } else { "" };
        let q = self.query;
        let start = q.start(self.now);
        let end = self.now + 1;
        let width = q.days * DAY / q.bins() as i64;
        let mut rows = vec![];
        let mut add = |bin: Option<usize>, metric, item: &str, window_minutes, value, unit| {
            let (a, b) = bin.map_or((start, end), |i| {
                let a = start + i as i64 * width;
                (a, (a + width).min(end))
            });
            rows.push(Row {
                source: self.source_key(),
                start_utc: iso(a),
                end_utc: iso(b),
                metric,
                item: item.to_owned(),
                window_minutes,
                value,
                unit,
            });
        };
        if q.local {
            for (card, c) in &self.local.cards {
                for (i, v) in c.series.iter().enumerate() {
                    if let Some(v) = v.and_then(serde_json::Number::from_f64) {
                        add(Some(i), "vram_interval_mean", card, None, v, "bytes");
                    }
                }
                for (metric, n) in [
                    ("vram_mean", c.mean),
                    ("vram_peak", c.peak),
                    ("vram_capacity", c.capacity),
                ] {
                    add(None, metric, card, None, n.into(), "bytes");
                }
            }
            if let Some(n) = self.local.loaded {
                add(None, "loaded_peak", "", None, n.into(), "models");
            }
            for (name, n) in &self.local.seconds {
                if name.is_empty() || self.prefs.detail > 0 {
                    add(None, "residency", name, None, (*n).into(), "seconds");
                }
            }
            if let Some((card, pre, post)) = &self.local.change {
                add(
                    None,
                    "last_unload_before",
                    card,
                    None,
                    (*pre).into(),
                    "bytes",
                );
                add(
                    None,
                    "last_unload_after",
                    card,
                    None,
                    (*post).into(),
                    "bytes",
                );
            }
        } else {
            for ((id, minutes), points) in &self.quotas {
                for (i, value) in self.quota_bins(points).into_iter().enumerate() {
                    if let Some(v) = value.and_then(serde_json::Number::from_f64) {
                        add(Some(i), "quota_used", id, Some(*minutes), v, "percent");
                    }
                }
            }
            if let Some(series) = self.tokens.get(model) {
                for (i, t) in series.iter().enumerate().filter(|(_, t)| t.total() > 0) {
                    for (metric, value) in [
                        ("input", t.input),
                        ("output", t.output),
                        ("cache_read", t.cache_read),
                        ("cache_creation", t.cache_creation),
                    ] {
                        add(Some(i), metric, model, None, value.into(), "tokens");
                    }
                }
            }
        }
        rows
    }
}

// Spreadsheet programs can interpret even a quoted cell as a formula.
fn cell(s: &str) -> String {
    let guard =
        if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r', '\n']) {
            "'"
        } else {
            ""
        };
    format!("\"{guard}{}\"", s.replace('"', "\"\""))
}
fn encode(w: &mut impl Write, rows: &[Row], format: Format) -> io::Result<()> {
    match format {
        Format::Json => serde_json::to_writer_pretty(w, rows).map_err(Into::into),
        Format::Csv => {
            write!(
                w,
                "source,start_utc,end_utc,metric,item,window_minutes,value,unit\r\n"
            )?;
            for r in rows {
                write!(
                    w,
                    "{},{},{},{},{},{},{},{}\r\n",
                    r.source,
                    r.start_utc,
                    r.end_utc,
                    r.metric,
                    cell(&r.item),
                    r.window_minutes.map(|v| v.to_string()).unwrap_or_default(),
                    r.value,
                    r.unit
                )?;
            }
            Ok(())
        }
    }
}
fn downloads() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("missing home"))?;
    let dir = collector::host::command("xdg-user-dir")
        .arg("DOWNLOAD")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim_end()))
        .filter(|p| p.is_absolute() && p != &home)
        .unwrap_or_else(|| home.join("Downloads"));
    Ok(dir.join("Reliquat"))
}
// A second panel may have disabled names since this preview was opened.
// Hold the SQLite read transaction until the file is published.
pub(super) fn with_detail(
    path: &std::path::Path,
    epoch: i64,
    write: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    use rusqlite::{Connection, OpenFlags};
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    let tx = db.transaction().map_err(io::Error::other)?;
    let current: i64 = tx
        .query_row("SELECT detail FROM prefs WHERE id=1", [], |row| row.get(0))
        .map_err(io::Error::other)?;
    if current == 0 || current != epoch {
        return Err(io::Error::other("model preference changed"));
    }
    write()
}

pub fn save(v: &View, model: &str, format: Format) -> io::Result<PathBuf> {
    let dir = downloads()?;
    let rows = v.rows(model);
    if rows.is_empty() {
        return Err(io::Error::other("empty selection"));
    }
    let file = dir.join(format!(
        "{}-{}d-{}.{}",
        v.source_key(),
        v.query.days,
        Utc::now().format("%Y%m%dT%H%M%S%.9fZ"),
        format.extension()
    ));
    let write = || publish(&file, |w| encode(w, &rows, format));
    if v.includes_names(model) {
        with_detail(&super::database_path()?, v.prefs.detail, write)?;
    } else {
        write()?;
    }
    Ok(file)
}

fn publish(
    file: &Path,
    write: impl FnOnce(&mut io::BufWriter<fs::File>) -> io::Result<()>,
) -> io::Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| io::Error::other("missing folder"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if dir.is_symlink() || fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "non-private folder",
        ));
    }
    let tmp = file.with_extension("part");
    let mut out = io::BufWriter::new(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?,
    );
    let result = (|| {
        write(&mut out)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        fs::hard_link(&tmp, file)
    })();
    drop(out);
    let _ = fs::remove_file(tmp);
    result
}

#[cfg(test)]
pub(super) fn render(view: &View, model: &str, format: Format) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    encode(&mut bytes, &view.rows(model), format)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn csv_protects_spreadsheets_and_quotes() {
        assert_eq!(cell("  =1+1"), "\"'  =1+1\"");
        assert_eq!(cell("a,\"b\""), "\"a,\"\"b\"\"\"");
    }
    #[test]
    fn local_export_keeps_gaps_and_respects_model_opt_in() -> Result<()> {
        let mut v = View {
            now: 1800000000,
            ..Default::default()
        };
        v.query.local = true;
        let mut series = vec![None; 24];
        series[0] = Some(1024.);
        series[23] = Some(512.);
        v.local.cards.insert(
            "GPU".into(),
            local::Card {
                series,
                mean: 768,
                peak: 1536,
                capacity: 2048,
            },
        );
        v.local.loaded = Some(2);
        v.local.seconds.insert(String::new(), 60);
        v.local.seconds.insert("atlas".into(), 50);
        v.local.change = Some(("GPU".into(), 1536, 512));
        let rows = v.rows("");
        assert!(
            rows.iter()
                .all(|r| r.source == "local" && r.item != "atlas")
        );
        let values = |metric: &str| {
            rows.iter()
                .filter(|r| r.metric == metric)
                .map(|r| r.value.as_f64().unwrap() as u64)
                .collect::<Vec<_>>()
        };
        assert_eq!(values("vram_interval_mean"), [1024, 512]);
        assert_eq!(values("vram_mean"), [768]);
        assert_eq!(values("vram_peak"), [1536]);
        assert_eq!(values("loaded_peak"), [2]);
        assert_eq!(values("residency"), [60]);
        assert_eq!(values("last_unload_before"), [1536]);
        assert_eq!(values("last_unload_after"), [512]);
        v.prefs.detail = 1;
        assert!(
            v.rows("")
                .iter()
                .any(|r| r.item == "atlas" && r.value.as_u64() == Some(50))
        );
        Ok(())
    }
    #[test]
    fn utc_bins_distinguish_repeated_hour_and_keep_last_quota() -> Result<()> {
        let parse = |s| DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        let first = parse("2026-10-25T02:15:00+02:00");
        let next = parse("2026-10-25T02:15:00+01:00");
        let mut view = View {
            now: parse("2026-10-25T04:59:59+01:00"),
            ..Default::default()
        };
        view.quotas.insert(
            ("codex".into(), 300),
            vec![
                Point {
                    at: first,
                    used: 1.,
                    end: next + 4000,
                },
                Point {
                    at: first + 1,
                    used: 2.,
                    end: next + 4000,
                },
                Point {
                    at: next,
                    used: 3.,
                    end: next + 4000,
                },
            ],
        );
        let rows = view.rows("");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].start_utc, "2026-10-25T00:00:00Z");
        assert_eq!(rows[1].start_utc, "2026-10-25T01:00:00Z");
        assert_eq!(rows[0].value.as_f64(), Some(2.));
        assert_eq!(rows[1].value.as_f64(), Some(3.));
        Ok(())
    }
    #[test]
    fn failed_writes_leave_no_partial_file_and_existing_files_survive() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "cosmic-export-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let path = dir.join("sample.json");
        let failed = publish(&path, |w| {
            w.write_all(b"partial")?;
            Err(io::Error::from(io::ErrorKind::StorageFull))
        })
        .unwrap_err();
        assert_eq!(Failure::classify(&failed), Failure::Full);
        assert_eq!(fs::read_dir(&dir)?.count(), 0);
        publish(&path, |w| w.write_all(b"first"))?;
        assert!(publish(&path, |w| w.write_all(b"second")).is_err());
        assert_eq!(fs::read(&path)?, b"first");
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
        fs::remove_file(path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
