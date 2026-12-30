// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use collector::{GpuMemory, OllamaStatus};

#[derive(Default, Debug, Clone)]
pub struct Report {
    pub cards: BTreeMap<String, Card>,
    pub loaded: Option<usize>,
    pub seconds: BTreeMap<String, u64>,
    pub change: Option<(String, u64, u64)>,
}
#[derive(Default, Debug, Clone)]
pub struct Card {
    pub series: Vec<Option<f64>>,
    pub mean: u64,
    pub peak: u64,
    pub capacity: u64,
}

type Observation = (i64, Option<(usize, Vec<String>)>);
#[derive(Clone, Default)]
pub struct Buffer {
    pub prefs: Prefs,
    gpu: Vec<(i64, String, u64, u64)>,
    models: Vec<Observation>,
    pending: BTreeMap<String, (i64, String, u64)>,
    completed: Vec<(i64, i64, String, u64)>,
    changes: Vec<(i64, i64, String, u64, u64)>,
}

impl Buffer {
    pub fn configure(&mut self, p: Prefs) {
        if self.prefs.since != p.since {
            *self = Self::default();
        }
        if p.detail == 0 || p.detail != self.prefs.detail {
            for (_, names) in self.models.iter_mut().filter_map(|(_, v)| v.as_mut()) {
                names.clear();
            }
        }
        self.prefs = p;
    }
    pub fn observe(&mut self, at: i64, status: &OllamaStatus) {
        if self.prefs.since == 0 {
            return;
        }
        self.models.retain(|(t, _)| (0..180).contains(&(at - *t)));
        let v = match status {
            OllamaStatus::Running { models, .. } => {
                let names = if self.prefs.detail > 0 && at >= self.prefs.detail {
                    models
                        .iter()
                        .map(|m| safe_id(&m.name))
                        .filter(|&id| id != "unknown")
                        .map(str::to_owned)
                        .collect()
                } else {
                    vec![]
                };
                Some((models.len(), names))
            }
            _ => None,
        };
        self.models.push((at, v));
    }
    pub fn before(&mut self, name: String, at: i64, g: &GpuMemory) {
        if self.prefs.since > 0 && at >= self.prefs.since {
            self.pending
                .insert(name, (at, g.card.clone(), g.vram_used_bytes));
        }
    }
    pub fn finish(&mut self, name: &str, at: i64, ok: bool) {
        if let Some((start, card, used)) = self.pending.remove(name)
            && ok
            && (0..30).contains(&(at - start))
        {
            self.completed.push((start, at, card, used));
        }
    }
    pub fn gpu(&mut self, at: i64, g: &GpuMemory, label: String) {
        if self.prefs.since == 0 {
            return;
        }
        self.gpu.retain(|(t, ..)| (0..180).contains(&(at - *t)));
        self.gpu
            .push((at, label.clone(), g.vram_used_bytes, g.vram_total_bytes));
        self.changes
            .retain(|(_, t, ..)| (0..180).contains(&(at - *t)));
        self.completed.retain(|(start, end, card, before)| {
            if at - *end > 15 {
                return false;
            }
            if card == &g.card && at > *end {
                self.changes
                    .push((*start, at, label.clone(), *before, g.vram_used_bytes));
                false
            } else {
                true
            }
        });
    }
}

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS gpu(at INTEGER,card TEXT,total INTEGER,n INTEGER,bytes INTEGER,peak INTEGER,PRIMARY KEY(at,card)) WITHOUT ROWID;
 CREATE TABLE IF NOT EXISTS loaded(at INTEGER PRIMARY KEY,n INTEGER);
 CREATE TABLE IF NOT EXISTS residence(at INTEGER,model TEXT,mask INTEGER,PRIMARY KEY(at,model)) WITHOUT ROWID;
 CREATE TABLE IF NOT EXISTS unload(at INTEGER,card TEXT,pre INTEGER,post INTEGER,PRIMARY KEY(at,card)) WITHOUT ROWID;")?;
    Ok(())
}
pub(super) fn purge(db: &Connection, cutoff: i64, clear: bool) -> Result<bool> {
    let mut any = false;
    for table in ["gpu", "loaded", "residence", "unload"] {
        if clear {
            db.execute(&format!("DELETE FROM {table}"), [])?;
        } else {
            db.execute(&format!("DELETE FROM {table} WHERE at<?"), [cutoff])?;
            any |= db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
                r.get::<_, bool>(0)
            })?;
        }
    }
    Ok(any)
}

pub(super) fn record(db: &Connection, p: Prefs, b: &Buffer) -> Result<()> {
    if p.since == 0 || p.since != b.prefs.since {
        return Ok(());
    }
    let mut cards = BTreeMap::new();
    for (at, label, used, total) in &b.gpu {
        if *at < p.since {
            continue;
        }
        let v = cards
            .entry((at - at % 60, label, total))
            .or_insert((0, 0u64, 0u64));
        v.0 += 1;
        v.1 += used;
        v.2 = v.2.max(*used);
    }
    // Two panels can sample the same minute. Keep the more complete mean and both peaks.
    for ((minute, label, total), (n, sum, peak)) in cards {
        db.execute(
            "INSERT INTO gpu VALUES(?,?,?,?,?,?) ON CONFLICT DO UPDATE SET
 bytes=CASE WHEN excluded.n>n THEN excluded.bytes ELSE bytes END,
 n=max(n,excluded.n),peak=max(peak,excluded.peak)",
            params![minute, label, total, n, sum, peak],
        )?;
    }
    let mut masks = BTreeMap::new();
    let mut loaded = BTreeMap::new();
    let mut last: Option<(i64, usize, &Vec<String>)> = None;
    for (at, value) in &b.models {
        let Some((count, names)) = value else {
            last = None;
            continue;
        };
        if *at < p.since {
            continue;
        }
        let n = loaded.entry(at - at % 60).or_insert(0);
        *n = (*n).max(*count);
        // Union of seconds bounded by adjacent successful polls, even across panels.
        if let Some((prev, old, prior)) = last
            && (1..=10).contains(&(at - prev))
            && *count > 0
            && old > 0
        {
            for second in prev..*at {
                let mut mark = |model: String| {
                    *masks.entry((second - second % 60, model)).or_insert(0i64) |=
                        1i64 << (second % 60)
                };
                mark(String::new());
                if p.detail > 0 && p.detail == b.prefs.detail && prev >= p.detail {
                    for name in names {
                        if prior.contains(name) {
                            mark(name.clone());
                        }
                    }
                }
            }
        }
        last = Some((*at, *count, names));
    }
    for (at, count) in loaded {
        db.execute(
            "INSERT INTO loaded VALUES(?,?) ON CONFLICT DO UPDATE SET n=max(n,excluded.n)",
            params![at, count],
        )?;
    }
    for ((at, model), mask) in masks {
        db.execute(
            "INSERT INTO residence VALUES(?,?,?) ON CONFLICT DO UPDATE SET mask=mask|excluded.mask",
            params![at, model, mask],
        )?;
    }
    for (start, at, label, pre, post) in &b.changes {
        if *start >= p.since {
            db.execute(
                "INSERT OR IGNORE INTO unload VALUES(?,?,?,?)",
                params![at, label, pre, post],
            )?;
        }
    }
    Ok(())
}

pub(super) fn read(db: &Connection, q: Query, now: i64) -> Result<Report> {
    let mut out = Report::default();
    let range = [q.start(now), now];
    let mut stmt=db.prepare("SELECT card,(at-?1)*?3/?4,sum(bytes),sum(n),max(peak),max(total) FROM gpu WHERE at BETWEEN ?1 AND ?2 GROUP BY 1,2")?;
    let mut rows = stmt.query(params![range[0], now, q.bins(), q.days * DAY])?;
    let mut totals = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let label: String = row.get(0)?;
        let card = out.cards.entry(label.clone()).or_insert_with(|| Card {
            series: vec![None; q.bins()],
            ..Default::default()
        });
        let sum: u64 = row.get(2)?;
        let count: u64 = row.get(3)?;
        let v = totals.entry(label).or_insert((0, 0));
        v.0 += sum;
        v.1 += count;
        card.mean = v.0 / v.1;
        card.peak = card.peak.max(row.get(4)?);
        card.capacity = row.get(5)?;
        card.series[row.get::<_, usize>(1)?] = Some(sum as f64 / count as f64);
    }
    out.loaded = db.query_row(
        "SELECT max(n) FROM loaded WHERE at BETWEEN ? AND ?",
        range,
        |r| r.get(0),
    )?;
    let mut stmt = db.prepare(
        "SELECT model,mask FROM residence WHERE at BETWEEN ? AND ?
             AND (model='' OR (SELECT detail FROM prefs WHERE id=1)>0)",
    )?;
    let mut rows = stmt.query(range)?;
    while let Some(row) = rows.next()? {
        *out.seconds.entry(row.get(0)?).or_default() +=
            u64::from(row.get::<_, u64>(1)?.count_ones());
    }
    use rusqlite::OptionalExtension;
    out.change = db
        .query_row(
            "SELECT card,pre,post FROM unload WHERE at BETWEEN ? AND ? ORDER BY at DESC LIMIT 1",
            range,
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(out)
}
