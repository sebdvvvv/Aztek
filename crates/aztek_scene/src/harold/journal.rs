//! Harold's log for the session: renders started and over, in the render view, a viewport and to files, with what went
//! wrong in them. Kept in memory; the Harold Log window shows it and saves it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use aztek_ops::{ArgType, Args, CmdResult, CommandDef, Commands, FlagDef};
use aztek_render::render::Render;
use aztek_render::scene::Scene;
use serde_json::{json, Value};

use crate::session::Session;

/// The lines kept; the oldest go first.
const MOST: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct Line {
    /// Counts up across the process, so a reader can ask for what is new.
    pub id: u64,
    /// Seconds since 1970.
    pub time: f64,
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Journal {
    pub lines: VecDeque<Line>,
    /// The warnings of the last scene read: an interactive render has the same ones after every edit.
    warned: Vec<String>,
}

impl Journal {
    pub fn note(&mut self, level: Level, text: impl Into<String>) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if self.lines.len() >= MOST {
            self.lines.pop_front();
        }
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64());
        self.lines.push_back(Line { id: NEXT.fetch_add(1, Ordering::Relaxed), time, level, text: text.into() });
    }

    /// A scene's warnings, those the last one didn't have.
    pub fn warnings(&mut self, list: &[String]) {
        for w in list {
            if !self.warned.contains(w) {
                self.note(Level::Warning, w.clone());
            }
        }
        self.warned = list.to_vec();
    }

    /// A render under way; `again` for one that takes the place of the last after an edit, whose end isn't told.
    pub fn started(&mut self, what: &str, again: bool, s: &Scene, seconds: f64) {
        let o = &s.options;
        let verb = if again { "restarted" } else { "started" };
        self.note(Level::Info, format!("{what} {verb}: {} at {} x {}, {} AA samples, {} objects, {} lights, scene read in {seconds:.2} s", s.camera.name, o.width, o.height, o.aa_samples, s.geo.instances.len(), s.lights.len()));
    }

    /// A render over: done, or stopped before it was.
    pub fn ended(&mut self, what: &str, job: &Render) {
        if !job.is_done() {
            self.note(Level::Info, format!("{what} stopped"));
            return;
        }
        let st = job.status();
        self.note(Level::Info, format!("{what} done in {:.2} s: {} passes, {:.1} M rays/s, {:.0} MB", st.elapsed.as_secs_f64(), st.pass, st.rays_per_second / 1e6, st.memory_bytes as f64 / 1048576.0));
    }
}

fn log_cmd(s: &mut Session, a: &Args) -> CmdResult {
    let j = &mut s.extras.harold.journal;
    if a.bool("clear") {
        j.lines.clear();
        // A warning that still holds is news to an empty log.
        j.warned.clear();
        return Ok(json!([]));
    }
    let from = a.get("from").and_then(Value::as_u64).unwrap_or(0);
    let name = |l: Level| match l {
        Level::Info => "info",
        Level::Warning => "warning",
        Level::Error => "error",
    };
    Ok(json!(j.lines.iter().filter(|l| l.id >= from).map(|l| json!({"id": l.id, "time": l.time, "level": name(l.level), "text": l.text})).collect::<Vec<_>>()))
}

pub(super) fn register(c: &mut Commands<Session>) {
    let f = |name: &str, short: &str, ty: ArgType, doc: &str| FlagDef::new(name, short, ty, Value::Null, doc);
    c.register(
        CommandDef::new("haroldLog", "Harold's log for this session, oldest first: each line's id, time (seconds since 1970), level (info, warning or error) and text.", log_cmd)
            .flag(f("from", "f", ArgType::Int, "Only the lines from this id on."))
            .flag(f("clear", "c", ArgType::Bool, "Empties the log."))
            .undoable(false),
    );
}
