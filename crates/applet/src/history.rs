// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional local history. SQLite serializes both panel instances. No raw log
//! record or session identifier crosses the storage boundary.
pub mod export;
mod guidance;
pub use guidance::{Forecast, Risk, budget, pace};
pub mod local;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Busy,
    Full,
    Other,
}
impl Failure {
    pub fn classify(e: &(dyn std::error::Error + 'static)) -> Self {
        use rusqlite::ErrorCode;
        match e
            .downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code())
        {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy,
            Some(ErrorCode::DiskFull) => Self::Full,
            _ if e
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull) =>
            {
                Self::Full
            }
            _ => Self::Other,
        }
    }
}

use collector::{Collector, ProviderId, Snapshot, TokenCounts};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub const DAY: i64 = 86400;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Action {
    #[default]
    Sample,
    Enable(bool),
    Models(bool),
    ForgetNames,
    Keep(i64),
    Clear,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub since: i64,
    pub detail: i64,
    pub days: i64,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            since: 0,
            detail: 0,
            days: 30,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub query: Query,
    pub prefs: Prefs,
    pub previous: BTreeMap<(String, u32), f64>,
    pub forecasts: Vec<Forecast>,
    pub quotas: BTreeMap<(String, u32), Vec<Point>>,
    pub tokens: BTreeMap<String, Vec<TokenCounts>>,
    pub local: local::Report,
    pub has_data: bool,
    pub has_names: bool,
    pub now: i64,
}
impl View {
    pub fn quota_bins(&self, points: &[Point]) -> Vec<Option<f64>> {
        let mut bars = vec![None; self.query.bins()];
        for sample in points {
            bars[self.query.bin(sample.at, self.now)] = Some(sample.used);
        }
        bars
    }
    pub fn selected_model<'a>(&self, selected: &'a str) -> &'a str {
        if self.tokens.contains_key(selected) {
            selected
        } else {
            ""
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub at: i64,
    pub end: i64,
    pub used: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Query {
    pub local: bool,
    pub source: ProviderId,
    pub days: i64,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            local: false,
            source: ProviderId::Codex,
            days: 1,
        }
    }
}
impl Query {
    pub fn bins(self) -> usize {
        match self.days {
            7 => 28,
            30 => 30,
            _ => 24,
        }
    }
    pub fn start(self, now: i64) -> i64 {
        now - now % 60 + 60 - self.days * DAY
    }
    pub fn bin(self, at: i64, now: i64) -> usize {
        (((at - self.start(now)).max(0) * self.bins() as i64 / (self.days * DAY)) as usize)
            .min(self.bins() - 1)
    }
}

fn safe_id(raw: &str) -> &str {
    if raw.is_empty()
        || raw.len() > 96
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        "unknown"
    } else {
        raw
    }
}

type Totals = BTreeMap<(i64, &'static str, String, i64), TokenCounts>;
fn add(
    totals: &mut Totals,
    prefs: Prefs,
    id: ProviderId,
    at: i64,
    model: &str,
    counts: TokenCounts,
) {
    if prefs.since == 0 || at < prefs.since {
        return;
    }
    let minute = at - at % 60;
    *totals
        .entry((minute, id.key(), String::new(), prefs.since))
        .or_default() += counts;
    if prefs.detail > 0 && at >= prefs.detail && safe_id(model) != "unknown" {
        *totals
            .entry((minute, id.key(), safe_id(model).to_owned(), prefs.detail))
            .or_default() += counts;
    }
}
fn record(db: &Connection, s: &Snapshot, prefs: Prefs, totals: Totals) -> Result<()> {
    // Replaying overlapping minutes replaces counters, never sums a snapshot twice.
    let mut stmt = db.prepare(
        "INSERT INTO tokens VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
        ON CONFLICT DO UPDATE SET i=max(i,excluded.i),o=max(o,excluded.o),
        r=max(r,excluded.r),w=max(w,excluded.w)
        WHERE excluded.i>i OR excluded.o>o OR excluded.r>r OR excluded.w>w",
    )?;
    for ((minute, source, model, epoch), t) in totals {
        stmt.execute(params![
            minute,
            source,
            model,
            epoch,
            t.input,
            t.output,
            t.cache_read,
            t.cache_creation
        ])?;
    }
    // A later reading may legitimately be lower. Only exact ties prefer higher usage.
    let mut stmt = db.prepare(
        "INSERT INTO quota VALUES (?1,?2,?3,?4,?5,?6)
        ON CONFLICT DO UPDATE SET used=excluded.used WHERE
        (?7,excluded.used) > (coalesce((SELECT ns FROM quota_precision
        WHERE (at,source,name,minutes,ends)=(?1,?2,?3,?4,?5)),0),quota.used)",
    )?;
    let mut precision = db.prepare("INSERT OR REPLACE INTO quota_precision VALUES(?,?,?,?,?,?)")?;
    for (id, q) in crate::summary::readings(&s.providers, s.taken_at) {
        let at = q.captured_at.timestamp();
        if at < prefs.since || q.captured_at > s.taken_at {
            continue;
        }
        let name = if q.limit_id.is_empty() {
            ""
        } else {
            safe_id(&q.limit_id)
        };
        let minutes = q.window_minutes.unwrap_or_default();
        let ends = q.resets_at.map_or(0, |t| t.timestamp());
        let ns = q.captured_at.timestamp_subsec_nanos();
        if stmt.execute(params![
            at,
            id.key(),
            name,
            minutes,
            ends,
            q.used_percent,
            ns
        ])? > 0
            && ns > 0
        {
            precision.execute(params![at, id.key(), name, minutes, ends, ns])?;
        }
    }
    Ok(())
}

fn read(db: &Connection, query: Query, view: &mut View) -> Result<()> {
    let filter = params![query.source.key(), query.start(view.now), view.now];
    let mut stmt=db.prepare("SELECT name,minutes,at,ends,used FROM quota WHERE source=?1 AND at BETWEEN ?2 AND ?3 ORDER BY at")?;
    let mut rows = stmt.query(filter)?;
    while let Some(row) = rows.next()? {
        view.quotas
            .entry((row.get(0)?, row.get(1)?))
            .or_default()
            .push(Point {
                at: row.get(2)?,
                end: row.get(3)?,
                used: row.get(4)?,
            });
    }
    if view.prefs.since > 0 {
        for (key, points) in &view.quotas {
            if let Some(last) = points.last()
                && last.at >= view.prefs.since
                && budget(*last, key.1, view.now).is_some()
                && let Some(previous) = guidance::previous(db, query.source, key, *last)?
            {
                view.previous.insert(key.clone(), previous);
            }
        }
    }
    let mut stmt = db.prepare(
        "SELECT model,at,i,o,r,w FROM tokens WHERE source=?1 AND at BETWEEN ?2 AND ?3
            AND (model='' OR (SELECT detail FROM prefs WHERE id=1)>0)",
    )?;
    let mut rows = stmt.query(filter)?;
    while let Some(row) = rows.next()? {
        let index = query.bin(row.get(1)?, view.now);
        view.tokens
            .entry(row.get(0)?)
            .or_insert_with(|| vec![TokenCounts::default(); query.bins()])[index] += TokenCounts {
            input: row.get(2)?,
            output: row.get(3)?,
            cache_read: row.get(4)?,
            cache_creation: row.get(5)?,
        };
    }
    Ok(())
}

fn database_path() -> std::io::Result<std::path::PathBuf> {
    Ok(crate::provider_icons::icons_dir()
        .ok_or_else(|| std::io::Error::other("data directory unavailable"))?
        .with_file_name("history")
        .join("usage.sqlite3"))
}

pub fn run(
    action: Action,
    query: Option<Query>,
    collector: &std::sync::Mutex<Collector>,
    s: &Snapshot,
    buffer: &local::Buffer,
) -> Result<View> {
    let path = database_path()?;
    run_at(
        &path,
        chrono::Utc::now().timestamp(),
        (action, query),
        collector,
        s,
        buffer,
        true,
    )
}
fn run_at(
    path: &Path,
    now: i64,
    (action, query): (Action, Option<Query>),
    collector: &std::sync::Mutex<Collector>,
    s: &Snapshot,
    buffer: &local::Buffer,
    forecast: bool,
) -> Result<View> {
    let mut forecasts = Vec::new();
    let mut view = store(path, now, action, query, |db, prefs| {
        let mut totals = Totals::new();
        {
            let c = collector.lock().map_err(|_| "collector unavailable")?;
            c.visit_usage(|id, at, name, tokens| {
                if at <= s.taken_at {
                    add(&mut totals, prefs, id, at.timestamp(), name, tokens);
                }
            });
        }
        local::record(db, prefs, buffer)?;
        record(db, s, prefs, totals)?;
        if forecast && action == Action::Sample {
            forecasts = guidance::forecasts(db, s, now, prefs.since)?;
        }
        Ok(())
    })?;
    view.forecasts = forecasts;
    Ok(view)
}

fn store(
    path: &Path,
    now: i64,
    action: Action,
    query: Option<Query>,
    sample: impl FnOnce(&Connection, Prefs) -> Result<()>,
) -> Result<View> {
    let mut view = View {
        now,
        query: query.unwrap_or_default(),
        ..Default::default()
    };
    if !path.try_exists()? && action != Action::Enable(true) {
        return Ok(view);
    }
    let dir = path.parent().ok_or("no parent")?;
    if dir.is_symlink() || path.is_symlink() {
        return Err("unexpected link".into());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
        return Err("non-private directory".into());
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
        return Err("non-private file".into());
    }
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_millis(250))?;
    db.execute_batch("PRAGMA secure_delete=ON; PRAGMA temp_store=MEMORY;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS prefs(id INTEGER PRIMARY KEY,since INTEGER,detail INTEGER,days INTEGER);
    INSERT OR IGNORE INTO prefs VALUES(1,0,0,30);
    CREATE TABLE IF NOT EXISTS quota(at INTEGER,source TEXT,name TEXT,minutes INTEGER,ends INTEGER,used REAL,PRIMARY KEY(at,source,name,minutes,ends)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS tokens(at INTEGER,source TEXT,model TEXT,epoch INTEGER,i INTEGER,o INTEGER,r INTEGER,w INTEGER,PRIMARY KEY(at,source,model,epoch)) WITHOUT ROWID;")?;
    // A companion table keeps 0.4.4 databases and their six-column inserts compatible.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS quota_precision(
        at INTEGER,source TEXT,name TEXT,minutes INTEGER,ends INTEGER,ns INTEGER NOT NULL,
        PRIMARY KEY(at,source,name,minutes,ends)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS quota_precision_delete AFTER DELETE ON quota BEGIN
        DELETE FROM quota_precision WHERE (at,source,name,minutes,ends) =
        (old.at,old.source,old.name,old.minutes,old.ends); END;",
    )?;
    local::init(&tx)?;
    let mut p = tx.query_row("SELECT since,detail,days FROM prefs WHERE id=1", [], |r| {
        Ok(Prefs {
            since: r.get(0)?,
            detail: r.get(1)?,
            days: r.get(2)?,
        })
    })?;
    // Never import usage from before explicit opt-in, even on a delayed poll.
    let previous = p;
    let start = now + 1;
    match action {
        Action::Enable(true) if p.since == 0 => p.since = start,
        Action::Clear => p = Prefs::default(),
        Action::Enable(false) => {
            p.since = 0;
            p.detail = 0;
        }
        Action::Models(true) if p.since > 0 && p.detail == 0 => p.detail = start,
        Action::Models(false) | Action::ForgetNames => p.detail = 0,
        Action::Keep(days) if matches!(days, 7 | 30 | 90) => p.days = days,
        _ => (),
    }
    if !matches!(p.days, 7 | 30 | 90) {
        return Err("invalid retention".into());
    }
    if action != Action::Sample {
        tx.execute(
            "UPDATE prefs SET since=?,detail=?,days=? WHERE id=1",
            params![p.since, p.detail, p.days],
        )?;
    }
    if action == Action::ForgetNames {
        tx.execute_batch(
            "DELETE FROM tokens WHERE model<>''; DELETE FROM residence WHERE model<>'';",
        )?;
    }
    if action == Action::Clear {
        tx.execute_batch("DELETE FROM quota;DELETE FROM tokens;")?;
    }
    if action == Action::Enable(false) && previous.since > 0 {
        sample(&tx, previous)?;
    } else if p.since > 0 {
        sample(&tx, p)?;
    }
    let cutoff = now - p.days * DAY;
    tx.execute("DELETE FROM tokens WHERE at<?", [cutoff])?;
    tx.execute("DELETE FROM quota WHERE at<?", [cutoff])?;
    view.has_data = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM tokens) OR EXISTS(SELECT 1 FROM quota)",
        [],
        |r| r.get(0),
    )?;
    view.has_data |= local::purge(&tx, cutoff, action == Action::Clear)?;
    view.prefs = p;
    if query.is_some() {
        view.has_names = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tokens WHERE model<>'')
             OR EXISTS(SELECT 1 FROM residence WHERE model<>'')",
            [],
            |r| r.get(0),
        )?;
    }
    if let Some(q) = query {
        if q.local {
            view.local = local::read(&tx, q, now)?;
        } else {
            read(&tx, q, &mut view)?;
        }
    }
    tx.commit()?;
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector::{
        DataSource, ProviderReport, ProviderStatus, ProviderUsage, QuotaWindow, WindowKind,
    };
    const T: i64 = 1800000000;
    fn series(used: [f64; 3]) -> [Point; 3] {
        std::array::from_fn(|i| Point {
            at: T - 1800 + 900 * i as i64,
            end: T + 7 * DAY / 2,
            used: used[i],
        })
    }
    #[test]
    fn guidance_reads_previous_cycle_outside_display_and_confirms_forecast() -> Result<()> {
        let tmp = Temp::new("guide");
        let s = snapshot();
        let q = Some(Query::default());
        let key = (String::new(), 10080);
        store(&tmp.0, T - 9 * DAY, Action::Enable(true), None, empty)?;
        let mut candidates = vec![];
        let view = store(&tmp.0, T, Action::Sample, q, |db, p| {
            let end = T + 3 * DAY;
            for (at, used) in [(T - 1800, 68), (T - 900, 69)] {
                db.execute(
                    "INSERT INTO quota VALUES(?,'codex','',10080,?,?)",
                    params![at, end + 1, used],
                )?;
            }
            for (name, offset, used) in [("", -100, 56), ("", 1, 99), ("other", 0, 4)] {
                db.execute(
                    "INSERT INTO quota VALUES(?,'codex',?,10080,?,?)",
                    params![T - 7 * DAY + offset, name, end - 7 * DAY - 1, used],
                )?;
            }
            record(db, &s, p, Totals::new())?;
            candidates = guidance::forecasts(db, &s, T, p.since)?;
            assert!(guidance::forecasts(db, &s, T + 1801, p.since)?.is_empty());
            assert!(guidance::forecasts(db, &s, T, T - 100)?.is_empty());
            Ok(())
        })?;
        assert_eq!(view.previous[&key], 56.);
        assert_eq!(view.quotas[&key].len(), 3);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].hours, (7, 8));
        assert_eq!(candidates[0].key, "codex::10080");
        let v = store(&tmp.0, T + 1, Action::Keep(7), q, empty)?;
        assert!(v.previous.is_empty());
        Ok(())
    }

    #[test]
    fn budgets_are_bounded_by_reset_and_freshness() {
        let mut last = series([68., 69., 70.])[2];
        last.end = T + 3 * DAY;
        assert_eq!(budget(last, 10080, T), Some(10.));
        assert_eq!(budget(last, 300, T), None);
        assert_eq!(budget(last, 10080, T + 1801), None);
        last.end = T + 20 * DAY;
        assert_eq!(budget(last, 43200, T), Some(1.5));
        assert_eq!(budget(last, 10080, T), None);
        last.end = T + 600;
        assert_eq!(budget(last, 10080, T), Some(30.));
        assert_eq!(budget(last, 10080, T + 600), None);
        last.used = 100.;
        assert_eq!(budget(last, 10080, T), None);
    }
    #[test]
    fn projection_requires_continuous_distinct_fresh_samples() {
        let points = series([68., 69., 70.]);
        let p = pace(&points, 10080, T).unwrap();
        assert_eq!(p.difference, 20.);
        assert_eq!(p.points_hour, Some(4.));
        assert_eq!(p.risk, Risk::High);
        assert_eq!(p.hours, Some((7, 8)));
        assert_eq!(pace(&points[1..], 10080, T).unwrap().risk, Risk::Unknown);
        assert!(pace(&points, 300, T).is_none());
        assert!(pace(&points, 0, T).is_none());
        assert!(pace(&points, 10080, T + 1801).is_none());
        assert_eq!(
            pace(&series([10., 10., 10.]), 10080, T).unwrap().risk,
            Risk::Low
        );
        assert_eq!(
            pace(&series([30., 30., 70.]), 10080, T).unwrap().risk,
            Risk::Uncertain
        );
        assert!(pace(&series([40., 41., 20.]), 10080, T).is_none());
        let mut broken = points;
        broken[2].end += 1;
        assert_eq!(pace(&broken, 10080, T).unwrap().risk, Risk::High);
        broken[2].end += 60;
        assert!(pace(&broken, 10080, T).is_none());
        broken = points;
        broken[0].at -= 3600;
        assert_eq!(pace(&broken, 10080, T).unwrap().risk, Risk::Unknown);
        broken[1].at = T;
        assert!(pace(&broken, 10080, T).is_none());
    }
    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "cosmic-hist-{name}-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap()
            ));
            Self(path.join("usage.sqlite3"))
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_dir(self.0.parent().unwrap());
        }
    }

    fn snapshot() -> Snapshot {
        let t = chrono::DateTime::from_timestamp(T, 0).unwrap();
        let w = QuotaWindow::from_capture(
            WindowKind::Weekly,
            Some(10080),
            70.,
            Some(t + chrono::Duration::days(3)),
            t,
            t,
        );
        Snapshot {
            taken_at: t,
            ollama: collector::OllamaStatus::Disabled,
            gpus: vec![],
            claude: collector::ClaudeUsage {
                current: None,
                today: Default::default(),
            },
            providers: vec![ProviderReport {
                id: ProviderId::Codex,
                name: "Codex",
                source: DataSource::Local,
                status: ProviderStatus::Available(ProviderUsage {
                    plan: None,
                    windows: vec![w],
                }),
            }],
            model_window: collector::ModelWindow {
                start: t,
                end: t,
                estimated: true,
            },
            codex_models: Default::default(),
        }
    }
    fn empty(_: &Connection, _: Prefs) -> Result<()> {
        Ok(())
    }
    fn synthetic(db: &Connection, p: Prefs) -> Result<()> {
        let mut totals = Totals::new();
        let t = TokenCounts {
            input: 30,
            output: 4,
            cache_read: 15,
            cache_creation: 2,
        };
        for (id, name, at) in [
            (ProviderId::Claude, "alpha", T),
            (ProviderId::Codex, "beta", T),
            (ProviderId::Codex, "old", T - DAY),
        ] {
            add(&mut totals, p, id, at, name, t);
        }
        record(db, &snapshot(), p, totals)
    }
    #[test]
    fn no_database_before_consent_and_no_backfill() -> Result<()> {
        let tmp = Temp::new("opt");
        let path = &tmp.0;
        store(path, T, Action::Sample, None, |_, _| panic!())?;
        assert!(!path.exists());
        let view = store(
            path,
            T,
            Action::Enable(true),
            Some(Query::default()),
            synthetic,
        )?;
        assert!(!view.has_data);
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(path.parent().unwrap())?.permissions().mode() & 0o777,
            0o700
        );
        Ok(())
    }
    #[test]
    fn both_panels_replay_same_minute_without_double_counting() -> Result<()> {
        let tmp = Temp::new("panels");
        let path = &tmp.0;
        let q = Query::default();
        store(path, T - 90, Action::Enable(true), None, empty)?;
        for _ in 0..2 {
            let view = store(path, T, Action::Sample, Some(q), synthetic)?;
            assert_eq!(view.quotas.values().next().unwrap().len(), 1);
            assert_eq!(view.tokens.len(), 1);
            let counts = view.tokens[""][23];
            assert_eq!((counts.input, counts.output, counts.cache()), (30, 4, 17));
        }
        let claude = store(
            path,
            T,
            Action::Sample,
            Some(Query {
                source: ProviderId::Claude,
                ..q
            }),
            synthetic,
        )?;
        assert!(claude.quotas.is_empty());
        assert_eq!(claude.tokens[""][23].input, 30);
        assert!(!String::from_utf8_lossy(&fs::read(path)?).contains("beta"));
        Ok(())
    }
    #[test]
    fn model_opt_in_pause_resume_retention_and_clear() -> Result<()> {
        let tmp = Temp::new("models");
        let path = &tmp.0;
        let q = Some(Query::default());
        store(path, T - 120, Action::Enable(true), None, empty)?;
        store(path, T - 60, Action::Models(true), None, empty)?;
        let v = store(path, T, Action::Sample, q, synthetic)?;
        assert_eq!(v.tokens["beta"], v.tokens[""]);
        assert!(!v.tokens.contains_key("old"));
        store(path, T + 30, Action::Enable(false), None, |db, p| {
            assert!(p.since > 0 && p.detail > 0);
            synthetic(db, p)
        })?;
        store(path, T + 31, Action::Sample, None, |_, _| panic!())?;
        let v = store(path, T + 40, Action::Enable(true), q, synthetic)?;
        assert_eq!(v.tokens[""][23].input, 30);
        let v = store(path, T + 8 * DAY, Action::Keep(7), q, empty)?;
        assert!(!v.has_data);
        store(path, T + 9 * DAY, Action::Sample, None, |db, _| {
            db.execute(
                "INSERT INTO quota VALUES(?,'codex','',300,0,10)",
                [T + 9 * DAY],
            )?;
            Ok(())
        })?;
        let v = store(path, T + 9 * DAY, Action::Clear, q, |_, _| panic!())?;
        assert!(!v.has_data);
        assert_eq!(v.prefs.since, 0);
        Ok(())
    }
    #[test]
    fn locked_database_is_recoverable() -> Result<()> {
        let tmp = Temp::new("lock");
        let path = &tmp.0;
        store(path, T - 80, Action::Enable(true), None, empty)?;
        let db = Connection::open(path)?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        let e = store(path, T, Action::Sample, None, synthetic).unwrap_err();
        assert_eq!(Failure::classify(e.as_ref()), Failure::Busy);
        db.execute_batch("ROLLBACK")?;
        assert!(store(path, T, Action::Sample, None, synthetic)?.has_data);
        Ok(())
    }
    #[test]
    fn synthetic_logs_survive_restart_without_content_or_duplicates() -> Result<()> {
        let tmp = Temp::new("e2e");
        let dir = tmp.0.parent().unwrap();
        let projects = dir.join("projects");
        let sessions = dir.join("sessions/2026/01/01");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&projects)?;
        fs::create_dir_all(&sessions)?;
        let t = chrono::Utc::now() - chrono::Duration::minutes(2);
        let stamp = t.to_rfc3339();
        let claude = serde_json::json!({"type":"assistant","timestamp":stamp,"message":{"id":"private-id","model":"test-claude","content":"private-body","usage":{"input_tokens":11,"output_tokens":5}}});
        let codex = serde_json::json!({"type":"event_msg","timestamp":stamp,"payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":25},"last_token_usage":{"input_tokens":20,"cached_input_tokens":4,"output_tokens":5}}}});
        fs::write(
            projects.join("sample.jsonl"),
            format!("{claude}\n{claude}\n"),
        )?;
        fs::write(
            sessions.join("rollout-test.jsonl"),
            format!("{codex}\n{codex}\n"),
        )?;
        store(
            &tmp.0,
            t.timestamp() - 60,
            Action::Enable(true),
            None,
            empty,
        )?;
        for _ in 0..2 {
            let mut c = Collector::with_sources(
                "",
                dir.join("drm"),
                Some(projects.clone()),
                None,
                None,
                Some(dir.to_owned()),
                None,
            );
            let snapshot = c.snapshot_without_ollama();
            let models = c.rolling_models(snapshot.taken_at);
            for (id, count) in [(ProviderId::Claude, 16), (ProviderId::Codex, 21)] {
                assert_eq!(
                    models
                        .iter()
                        .filter(|m| m.provider == id)
                        .map(|m| m.tokens.input_output())
                        .sum::<u64>(),
                    count
                );
            }
            assert!(
                c.rolling_models(snapshot.taken_at + chrono::Duration::hours(6))
                    .is_empty()
            );
            let lock = std::sync::Mutex::new(c);
            for (source, count) in [(ProviderId::Claude, 16), (ProviderId::Codex, 21)] {
                let v = run_at(
                    &tmp.0,
                    snapshot.taken_at.timestamp(),
                    (
                        Action::Sample,
                        Some(Query {
                            source,
                            days: 1,
                            local: false,
                        }),
                    ),
                    &lock,
                    &snapshot,
                    &Default::default(),
                    false,
                )?;
                assert_eq!(
                    v.tokens[""]
                        .iter()
                        .map(TokenCounts::input_output)
                        .sum::<u64>(),
                    count
                );
            }
        }
        let bytes = fs::read(&tmp.0)?;
        let raw = String::from_utf8_lossy(&bytes);
        for excluded in ["private-body", "private-id", "test-claude", "sample.jsonl"] {
            assert!(!raw.contains(excluded));
        }
        fs::remove_dir_all(projects)?;
        fs::remove_dir_all(dir.join("sessions"))?;
        Ok(())
    }
    #[test]
    fn rolling_ranges_separate_providers_limits_and_gaps() -> Result<()> {
        let tmp = Temp::new("periods");
        let path = &tmp.0;
        store(path, T - 60 * DAY, Action::Enable(true), None, empty)?;
        store(path, T, Action::Sample, None, |db, _| {
            for days in [0, 2, 8, 31] {
                db.execute(
                    "INSERT INTO tokens VALUES(?,'claude','',0,11,1,0,0)",
                    [T - days * DAY],
                )?;
                for name in ["standard", "extra"] {
                    db.execute(
                        "INSERT INTO quota VALUES(?,'claude',?,10080,0,30)",
                        params![T - days * DAY, name],
                    )?;
                }
            }
            Ok(())
        })?;
        for (days, n) in [(1, 1), (7, 2), (30, 3)] {
            let q = Query {
                local: false,
                source: ProviderId::Claude,
                days,
            };
            let v = store(path, T, Action::Sample, Some(q), empty)?;
            assert_eq!(v.quotas.len(), 2);
            assert!(v.quotas.values().all(|points| points.len() == n));
            assert_eq!(v.tokens[""].iter().filter(|v| v.input > 0).count(), n);
            assert_eq!(v.tokens[""].len(), q.bins());
        }
        Ok(())
    }
    #[test]
    fn quota_precision_survives_restart_and_old_schema() -> Result<()> {
        for (first, second, expected) in [
            ((0, 70.), (0, 88.), 88.),
            ((0, 88.), (0, 70.), 88.),
            ((1, 88.), (2, 70.), 70.),
            ((2, 70.), (1, 88.), 70.),
        ] {
            let tmp = Temp::new("precision");
            let path = &tmp.0;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(path.parent().unwrap())?;
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(path)?;
            Connection::open(path)?.execute_batch("CREATE TABLE quota(at INTEGER,source TEXT,name TEXT,minutes INTEGER,ends INTEGER,used REAL,PRIMARY KEY(at,source,name,minutes,ends)) WITHOUT ROWID;
            INSERT INTO quota VALUES(1799999999,'codex','',10080,1800259200,12);")?;
            store(path, T - 5, Action::Enable(true), None, empty)?;
            for (ns, used) in [first, second] {
                let mut s = snapshot();
                s.taken_at += chrono::Duration::seconds(1);
                let ProviderStatus::Available(u) = &mut s.providers[0].status else {
                    unreachable!()
                };
                u.windows[0].captured_at += chrono::Duration::nanoseconds(ns);
                u.windows[0].used_percent = used;
                store(path, T + 1, Action::Sample, None, |db, p| {
                    record(db, &s, p, Totals::new())
                })?;
            }
            let v = store(path, T + 2, Action::Sample, Some(Query::default()), empty)?;
            let points = &v.quotas[&(String::new(), 10080)];
            assert_eq!(points.len(), 2);
            assert_eq!((points[0].used, points[1].used), (12., expected));
            store(path, T + 3, Action::Clear, None, empty)?;
            let n: i64 = Connection::open(path)?.query_row(
                "SELECT count(*) FROM quota_precision",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(n, 0);
        }
        Ok(())
    }

    #[test]
    fn hide_then_forget_names_preserves_anonymous_history() -> Result<()> {
        let tmp = Temp::new("forget");
        let path = &tmp.0;
        let q = Some(Query::default());
        store(path, T - 60, Action::Enable(true), None, empty)?;
        store(path, T - 50, Action::Models(true), None, empty)?;
        let v = store(path, T, Action::Sample, q, |db, p| {
            db.execute_batch(
                "INSERT INTO residence VALUES(1800000000,'',31),(1800000000,'atlas',31);",
            )?;
            synthetic(db, p)
        })?;
        assert!(v.includes_names("beta") && !v.includes_names(""));
        let off = store(path, T + 1, Action::Models(false), q, empty)?;
        assert!(off.has_names && !off.tokens.contains_key("beta"));
        assert!(export::with_detail(path, v.prefs.detail, || panic!("stale export")).is_err());
        for format in [export::Format::Csv, export::Format::Json] {
            let text = String::from_utf8(export::render(&off, "beta", format)?)?;
            assert!(!text.contains("beta") && text.contains("input"));
        }
        let local = Some(Query {
            local: true,
            ..Default::default()
        });
        let hidden = store(path, T + 2, Action::Sample, local, empty)?;
        assert_eq!(hidden.local.seconds.len(), 1);
        let back = store(path, T + 3, Action::Models(true), local, empty)?;
        assert_eq!(back.local.seconds["atlas"], 5);
        assert!(export::with_detail(path, v.prefs.detail, || panic!("old epoch")).is_err());
        export::with_detail(path, back.prefs.detail, || Ok(()))?;
        let wiped = store(path, T + 4, Action::ForgetNames, q, synthetic)?;
        assert!(!wiped.has_names && wiped.prefs.since > 0 && wiped.prefs.detail == 0);
        assert_eq!(wiped.tokens[""][23].input, 30);
        assert!(!wiped.quotas.is_empty());
        let again = store(path, T + 5, Action::Models(true), local, synthetic)?;
        assert_eq!(again.local.seconds, BTreeMap::from([(String::new(), 5)]));
        assert!(!again.has_names);
        Ok(())
    }

    #[test]
    fn invalid_identifiers_are_not_stored() {
        for name in ["/home/user/data", "a@b.test", "raw prompt", "a\nb"] {
            assert_eq!(safe_id(name), "unknown");
        }
    }

    #[test]
    fn pause_flushes_pending_local_samples() -> Result<()> {
        let tmp = Temp::new("pause");
        let mut b = local::Buffer::default();
        b.configure(store(&tmp.0, T - 90, Action::Enable(true), None, empty)?.prefs);
        b.observe(
            T,
            &collector::OllamaStatus::Running {
                version: None,
                models: vec![],
            },
        );
        let v = store(
            &tmp.0,
            T + 10,
            Action::Enable(false),
            Some(Query {
                local: true,
                ..Default::default()
            }),
            |db, p| local::record(db, p, &b),
        )?;
        assert_eq!(v.local.loaded, Some(0));
        assert_eq!(v.prefs.since, 0);
        Ok(())
    }

    #[test]
    fn local_history_panels_gaps_and_privacy() -> Result<()> {
        let tmp = Temp::new("local");
        let q = Query {
            local: true,
            ..Default::default()
        };
        let mut b = local::Buffer::default();
        let p = store(&tmp.0, T - 90, Action::Enable(true), None, empty)?.prefs;
        b.configure(p);
        let running = collector::OllamaStatus::Running {
            version: None,
            models: vec![collector::OllamaModel {
                name: "atlas:14b".into(),
                size_bytes: 10,
                size_vram_bytes: 5,
                context_length: None,
                parameter_size: None,
                quantization: None,
                expires_at: None,
            }],
        };
        for at in [T - 3, T + 2, T + 20] {
            b.observe(at, &running);
        }
        b.observe(T + 21, &collector::OllamaStatus::Unreachable);
        b.observe(T + 25, &running);
        for _ in 0..2 {
            let v = store(&tmp.0, T + 26, Action::Sample, Some(q), |db, p| {
                local::record(db, p, &b)
            })?;
            assert_eq!(v.local.loaded, Some(1));
            assert_eq!(v.local.seconds, BTreeMap::from([(String::new(), 5)]));
        }
        b.configure(store(&tmp.0, T + 27, Action::Models(true), None, empty)?.prefs);
        for at in [T + 30, T + 35] {
            b.observe(at, &running);
        }
        let v = store(&tmp.0, T + 36, Action::Sample, Some(q), |db, p| {
            local::record(db, p, &b)
        })?;
        assert_eq!(v.local.seconds["atlas:14b"], 5);
        assert_eq!(v.local.seconds[""], 15);
        let mut other = running.clone();
        for (at, name) in [(T + 50, "org/a:7b"), (T + 55, "org/b:14b")] {
            let collector::OllamaStatus::Running { models, .. } = &mut other else {
                unreachable!()
            };
            models[0].name = name.into();
            b.observe(at, &other);
        }
        let v = store(&tmp.0, T + 56, Action::Sample, Some(q), |db, p| {
            local::record(db, p, &b)
        })?;
        assert_eq!(v.local.seconds[""], 20);
        assert_eq!(v.local.seconds.len(), 2);
        assert!(!v.local.seconds.contains_key("unknown"));
        let v = store(&tmp.0, T + 58, Action::Clear, Some(q), empty)?;
        assert!(!v.has_data && v.local.seconds.is_empty());
        Ok(())
    }
    #[test]
    fn local_history_gpu_and_unload() -> Result<()> {
        let tmp = Temp::new("gpu");
        let q = Query {
            local: true,
            ..Default::default()
        };
        let mut b = local::Buffer::default();
        b.configure(store(&tmp.0, T - 90, Action::Enable(true), None, empty)?.prefs);
        let mut g = collector::GpuMemory {
            card: "card1".into(),
            display_name: None,
            driver: None,
            pci_id: None,
            busy_percent: None,
            vram_used_bytes: 12,
            vram_total_bytes: 16,
        };
        b.gpu(T, &g, "RX".into());
        b.before("model".into(), T, &g);
        b.finish("model", T + 1, false);
        b.gpu(T + 2, &g, "RX".into());
        let v = store(&tmp.0, T + 3, Action::Sample, Some(q), |db, p| {
            local::record(db, p, &b)
        })?;
        assert!(v.local.change.is_none());
        b.before("model".into(), T + 2, &g);
        b.finish("model", T + 3, true);
        g.vram_used_bytes = 3;
        b.gpu(T + 5, &g, "RX".into());
        for _ in 0..2 {
            let v = store(&tmp.0, T + 6, Action::Sample, Some(q), |db, p| {
                local::record(db, p, &b)
            })?;
            let card = &v.local.cards["RX"];
            assert_eq!((card.mean, card.peak), (9, 12));
            assert_eq!(card.series.iter().flatten().count(), 1);
            assert_eq!(v.local.change, Some(("RX".into(), 12, 3)));
        }
        let v = store(&tmp.0, T + 31 * DAY, Action::Sample, Some(q), empty)?;
        assert!(!v.has_data);
        Ok(())
    }

    #[test]
    fn full_database_rolls_back_and_recovers() -> Result<()> {
        let tmp = Temp::new("disk-full");
        let path = &tmp.0;
        store(path, T - 90, Action::Enable(true), None, empty)?;
        let e = store(path, T, Action::Sample, None, |db, p| {
            synthetic(db, p)?;
            let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
            db.pragma_update(None, "max_page_count", pages)?;
            db.execute(
                "INSERT INTO tokens VALUES(?, 'codex', zeroblob(1048576), 0,1,1,1,1)",
                [T],
            )?;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(Failure::classify(e.as_ref()), Failure::Full);
        assert!(!store(path, T, Action::Sample, None, empty)?.has_data);
        assert!(store(path, T + 60, Action::Sample, None, synthetic)?.has_data);
        Ok(())
    }
    #[test]
    fn online_exports_match_filtered_sqlite_and_display() -> Result<()> {
        use export::Format;
        let tmp = Temp::new("export");
        let path = &tmp.0;
        store(path, T - 2 * DAY, Action::Enable(true), None, empty)?;
        store(path, T - 2 * DAY + 1, Action::Models(true), None, empty)?;
        for (source, days, model, expected) in [
            (ProviderId::Claude, 1, "alpha", 30),
            (ProviderId::Codex, 1, "", 30),
            (ProviderId::Codex, 7, "", 60),
            (ProviderId::Codex, 30, "old", 30),
        ] {
            let q = Query {
                source,
                days,
                local: false,
            };
            let view = store(path, T, Action::Sample, Some(q), synthetic)?;
            let json = export::render(&view, model, Format::Json)?;
            let csv = String::from_utf8(export::render(&view, model, Format::Csv)?)?;
            let rows: Vec<serde_json::Value> = serde_json::from_slice(&json)?;
            assert_eq!(rows.len() + 1, csv.lines().count());
            for (r, line) in rows.iter().zip(csv.lines().skip(1)) {
                assert_eq!(r["source"], source.key());
                let fields = line.split(',').collect::<Vec<_>>();
                assert_eq!(fields.len(), 8);
                assert_eq!(fields[3], r["metric"].as_str().unwrap());
                assert_eq!(fields[6], r["value"].to_string());
                assert_eq!(fields[1], r["start_utc"].as_str().unwrap());
                if r["unit"] == "tokens" {
                    assert_eq!(r["item"], model);
                }
            }
            let sum = |m: &str| {
                rows.iter()
                    .filter(|r| r["metric"] == m)
                    .map(|r| r["value"].as_u64().unwrap())
                    .sum::<u64>()
            };
            let mut t = TokenCounts::default();
            for point in &view.tokens[model] {
                t += *point;
            }
            assert_eq!(sum("input"), expected);
            assert_eq!(sum("input") + sum("output"), t.input_output());
            assert_eq!(sum("cache_read") + sum("cache_creation"), t.cache());
            assert_eq!(
                rows.iter().filter(|r| r["metric"] == "quota_used").count(),
                view.quotas.len()
            );
        }
        Ok(())
    }
}
