//! Dictation history (JSON lines, same format as the Python version) and stats.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Result;
use jiff::ToSpan;
use jiff::civil::{Date, DateTime};
use serde::{Deserialize, Serialize};

const TYPING_WPM: f64 = 40.0; // typical typing speed, for the "time saved" estimate
const SPEAKING_WPM: f64 = 150.0; // typical speaking pace, for entries without a duration

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Line {
    time: String,
    #[serde(default)]
    raw: String,
    #[serde(default)]
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub id: usize, // line number in the file
    pub time: String,
    pub raw: String,
    pub text: String,
    pub duration: Option<f64>,
    pub words: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DayCount {
    pub date: String,
    pub words: usize,
    pub dictations: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Stats {
    pub total_words: usize,
    pub total_dictations: usize,
    pub words_today: usize,
    pub words_7d: usize,
    pub avg_wpm: Option<f64>,
    pub streak_days: usize,
    pub minutes_saved: f64,
    pub daily: Vec<DayCount>,
}

pub struct History {
    path: PathBuf,
    lock: Mutex<()>,
}

fn word_count(s: &str) -> usize {
    s.split_whitespace().count()
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

impl History {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn append(&self, raw: &str, text: &str, duration: f64) -> Result<()> {
        let now = jiff::ZonedDateTime::now().datetime();
        let line = Line {
            time: now.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
            raw: raw.into(),
            text: text.into(),
            duration: Some((duration * 100.0).round() / 100.0),
        };
        let _g = self.lock.lock().unwrap();
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(&line)?)?;
        Ok(())
    }

    pub fn entries(&self) -> Vec<Entry> {
        let text = {
            let _g = self.lock.lock().unwrap();
            std::fs::read_to_string(&self.path).unwrap_or_default()
        };
        text.lines()
            .enumerate()
            .filter_map(|(id, l)| {
                let line: Line = serde_json::from_str(l).ok()?;
                let words = word_count(&line.text);
                Some(Entry {
                    id,
                    time: line.time,
                    raw: line.raw,
                    text: line.text,
                    duration: line.duration,
                    words,
                })
            })
            .collect()
    }

    pub fn delete(&self, id: usize) -> Result<bool> {
        let _g = self.lock.lock().unwrap();
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Ok(false);
        };
        let mut lines: Vec<&str> = text.lines().collect();
        if id >= lines.len() {
            return Ok(false);
        }
        lines.remove(id);
        let out: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&self.path, out)?;
        Ok(true)
    }

    pub fn stats(&self, days: usize) -> Stats {
        compute_stats(&self.entries(), jiff::ZonedDateTime::now().date(), days)
    }
}

fn entry_date(e: &Entry) -> Option<Date> {
    e.time.parse::<DateTime>().ok().map(|dt| dt.date())
}

pub fn compute_stats(entries: &[Entry], today: Date, days: usize) -> Stats {
    use std::collections::HashMap;
    let mut per_day: HashMap<Date, (usize, usize)> = HashMap::new();
    for e in entries {
        if let Some(d) = entry_date(e) {
            let slot = per_day.entry(d).or_default();
            slot.0 += e.words;
            slot.1 += 1;
        }
    }

    let timed: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.duration.is_some_and(|d| d > 0.0))
        .collect();
    let timed_words: usize = timed.iter().map(|e| e.words).sum();
    let timed_minutes: f64 = timed.iter().map(|e| e.duration.unwrap()).sum::<f64>() / 60.0;
    let avg_wpm = (timed_minutes > 0.0).then(|| round1(timed_words as f64 / timed_minutes));

    let total_words: usize = entries.iter().map(|e| e.words).sum();
    // Typing time for all words, minus time spent speaking them.
    let untimed_words = total_words - timed_words;
    let speak_minutes = timed_minutes + untimed_words as f64 / SPEAKING_WPM;
    let minutes_saved = (total_words as f64 / TYPING_WPM - speak_minutes).max(0.0);

    let day = |i: i64| today.checked_sub(i.days()).ok();
    let mut streak = 0;
    let mut d = if per_day.contains_key(&today) {
        Some(today)
    } else {
        day(1)
    };
    while let Some(cur) = d.filter(|x| per_day.contains_key(x)) {
        streak += 1;
        d = cur.checked_sub(1.day()).ok();
    }

    let daily = (0..days as i64)
        .rev()
        .filter_map(day)
        .map(|d| {
            let (words, dictations) = per_day.get(&d).copied().unwrap_or_default();
            DayCount {
                date: d.to_string(),
                words,
                dictations,
            }
        })
        .collect();

    Stats {
        total_words,
        total_dictations: entries.len(),
        words_today: per_day.get(&today).map_or(0, |v| v.0),
        words_7d: (0..7)
            .filter_map(day)
            .filter_map(|d| per_day.get(&d))
            .map(|v| v.0)
            .sum(),
        avg_wpm,
        streak_days: streak,
        minutes_saved: round1(minutes_saved),
        daily,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn entry(time: &str, words: usize, duration: Option<f64>) -> Entry {
        let text = vec!["w"; words].join(" ");
        Entry {
            id: 0,
            time: time.into(),
            raw: text.clone(),
            text,
            duration,
            words,
        }
    }

    #[test]
    fn stats_match_python() {
        let today = date(2026, 12, 14);
        let entries = vec![
            entry("2026-12-12T10:00:00", 30, Some(12.0)), // 150 wpm
            entry("2026-12-13T10:00:00", 15, None),
            entry("2026-12-14T09:00:00", 45, Some(18.0)),
            entry("2026-11-01T09:00:00", 10, None), // outside 7d window
        ];
        let s = compute_stats(&entries, today, 3);
        assert_eq!(s.total_words, 100);
        assert_eq!(s.total_dictations, 4);
        assert_eq!(s.words_today, 45);
        assert_eq!(s.words_7d, 90);
        assert_eq!(s.avg_wpm, Some(150.0));
        assert_eq!(s.streak_days, 3);
        // typing 100 words at 40 wpm = 2.5 min; speaking: 0.5 min timed + 25 words/150 = 0.667
        assert_eq!(s.minutes_saved, 1.8);
        assert_eq!(s.daily.len(), 3);
        assert_eq!(
            s.daily[2],
            DayCount {
                date: "2026-12-14".into(),
                words: 45,
                dictations: 1
            }
        );
    }

    #[test]
    fn streak_counts_from_yesterday_if_today_empty() {
        let entries = vec![
            entry("2026-12-12T10:00:00", 1, None),
            entry("2026-12-13T10:00:00", 1, None),
        ];
        assert_eq!(
            compute_stats(&entries, date(2026, 12, 14), 1).streak_days,
            2
        );
        assert_eq!(
            compute_stats(&entries, date(2026, 12, 15), 1).streak_days,
            0
        );
    }

    #[test]
    fn append_read_delete_roundtrip() {
        let path = std::env::temp_dir().join(format!("hl-hist-{}.jsonl", std::process::id()));
        let h = History::new(path.clone());
        h.append("um hello there", "Hello there.", 1.234).unwrap();
        h.append("second", "Second.", 0.5).unwrap();
        let e = h.entries();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].text, "Hello there.");
        assert_eq!(e[0].duration, Some(1.23));
        assert!(h.delete(0).unwrap());
        assert_eq!(h.entries()[0].text, "Second.");
        assert!(!h.delete(5).unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reads_python_era_lines() {
        let path = std::env::temp_dir().join(format!("hl-hist-py-{}.jsonl", std::process::id()));
        std::fs::write(
            &path,
            "{\"time\": \"2026-12-14T15:01:57\", \"raw\": \"a b\", \"text\": \"a b\"}\nnot json\n",
        )
        .unwrap();
        let e = History::new(path.clone()).entries();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].words, 2);
        assert_eq!(e[0].duration, None);
        std::fs::remove_file(path).unwrap();
    }
}
