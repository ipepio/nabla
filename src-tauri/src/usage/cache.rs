//! In-memory counters only. No raw lines, messages, credentials or open files.
use super::now_secs;
use crate::file_revision::{anchor, identity};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) struct Sample {
    pub provider: String,
    pub model: String,
    pub at: Option<u64>,
    pub tokens: u64,
    pub cost: f64,
}

#[derive(Default)]
struct Counters {
    identity: String,
    modified: Option<SystemTime>,
    size: u64,
    offset: u64,
    anchor: String,
    samples: Vec<Sample>,
    tail: Option<Sample>,
}

fn entry_epoch_secs(entry: &Value, msg: &Value) -> Option<u64> {
    if let Some(ms) = msg.get("timestamp").and_then(Value::as_u64) {
        return Some(if ms > 10_000_000_000 { ms / 1000 } else { ms });
    }
    if let Some(s) = entry.get("timestamp").and_then(Value::as_str)
        && let Ok(n) = s.parse::<u64>()
    {
        return Some(if n > 10_000_000_000 { n / 1000 } else { n });
    }
    None
}

fn sample(line: &str) -> Option<Sample> {
    if !line.contains("\"usage\"") {
        return None;
    }
    let val: Value = serde_json::from_str(line).ok()?;
    let msg = if val["type"] == "message" {
        &val["message"]
    } else {
        &val
    };
    if msg["role"] != "assistant" {
        return None;
    }
    let usage = msg.get("usage")?;
    let tokens = usage["totalTokens"].as_u64().unwrap_or_else(|| {
        ["input", "output", "cacheRead", "cacheWrite"]
            .iter()
            .filter_map(|key| usage[*key].as_u64())
            .fold(0, u64::saturating_add)
    });
    let cost = usage["cost"]["total"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .unwrap_or_default();
    if tokens == 0 && cost == 0.0 {
        return None;
    }
    Some(Sample {
        provider: msg["provider"].as_str().unwrap_or("unknown").into(),
        model: msg["model"].as_str().unwrap_or("unknown").into(),
        at: entry_epoch_secs(&val, msg),
        tokens,
        cost,
    })
}

impl Counters {
    /// A partial final line is provisional: parse it again only after growth.
    fn update(&mut self, path: &Path, cutoff: u64) -> io::Result<Option<(u64, usize)>> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let modified = meta.modified().ok();
        let time = modified
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or_else(now_secs);
        if time < cutoff {
            return Ok(None);
        }
        let size = meta.len();
        let id = identity(&meta, 0);
        let intact = self.identity == id
            && size >= self.size
            && self.anchor == anchor(&mut file, self.size)?;
        if intact && size == self.size && modified.is_some() && self.modified == modified {
            return Ok(Some((time, 0)));
        }
        if !intact || size == self.size {
            self.samples.clear();
            self.offset = 0;
        }
        self.tail = None;
        self.identity = id;
        self.modified = modified;
        self.size = size;
        self.anchor = anchor(&mut file, size)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file.take(size - self.offset));
        let mut line = Vec::new();
        let mut parsed = 0;
        while reader.read_until(b'\n', &mut line)? > 0 {
            parsed += 1;
            let item = std::str::from_utf8(&line).ok().and_then(sample);
            if line.last() != Some(&b'\n') {
                self.tail = item;
                break;
            }
            self.offset += line.len() as u64;
            if let Some(item) = item {
                self.samples.push(item);
            }
            line.clear();
        }
        Ok(Some((time, parsed)))
    }
}

pub(super) fn visit(files: Vec<PathBuf>, cutoff: u64, mut visit: impl FnMut(&Sample, u64)) {
    static CACHE: LazyLock<Mutex<HashMap<PathBuf, Counters>>> = LazyLock::new(Default::default);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // Evict deleted/archived files. Rolling windows are recomputed from numeric
    // samples even when no new bytes arrive.
    let mut old = std::mem::take(&mut *cache);
    for path in files.into_iter().collect::<HashSet<_>>() {
        let mut counters = old.remove(&path).unwrap_or_default();
        if let Ok(Some((time, _))) = counters.update(&path, cutoff) {
            for s in counters.samples.iter().chain(&counters.tail) {
                visit(s, s.at.unwrap_or(time));
            }
            cache.insert(path, counters);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn cached_usage_only_parses_new_lines_and_recovers_after_rewrite() {
        let path = std::env::temp_dir().join(format!("nabla-usage-tail-{}", std::process::id()));
        let mut writer = File::create(&path).unwrap();
        let row = r#"{"role":"assistant","usage":{"totalTokens":13}}"#;
        for _ in 0..1000 {
            writeln!(writer, "{row}").unwrap();
        }
        let mut counters = Counters::default();
        let sync = |c: &mut Counters| c.update(&path, 0).unwrap().unwrap().1;
        assert_eq!(sync(&mut counters), 1000);
        assert_eq!(sync(&mut counters), 0);
        write!(writer, "{}", &row[..10]).unwrap();
        assert_eq!(sync(&mut counters), 1);
        assert_eq!(counters.samples.len(), 1000);
        writeln!(writer, "{}", &row[10..]).unwrap();
        assert_eq!(sync(&mut counters), 1);
        assert_eq!(counters.samples.len(), 1001);
        drop(writer);
        std::fs::write(&path, row).unwrap();
        assert_eq!(sync(&mut counters), 1);
        assert!(counters.samples.is_empty());
        assert_eq!(counters.tail.as_ref().unwrap().tokens, 13);
        let _ = std::fs::remove_file(path);
    }
}
