use std::io::Write;

use docfoo_kg::query::StageEvent;
use serde_json::json;

pub const CAPABILITY: &str = "kg.query.progress.v1";
pub const PREFIX: &str = "DOCFOO_QUERY_PROGRESS ";
pub const SCHEMA: &str = "docfoo.kg.query-progress/1";

pub struct QueryProgress<W: Write> {
    writer: W,
    enabled: bool,
    phase: Option<&'static str>,
    seq: u32,
}

impl<W: Write> QueryProgress<W> {
    pub fn new(writer: W, enabled: bool) -> Self {
        Self {
            writer,
            enabled,
            phase: None,
            seq: 0,
        }
    }

    pub fn starting(&mut self) {
        self.emit("starting");
    }

    pub fn stage(&mut self, event: &StageEvent) {
        match event {
            StageEvent::Depth { .. } => self.emit("searching"),
            StageEvent::Gate { fired: true, .. } => self.emit("routing"),
            StageEvent::Seeds { .. } | StageEvent::Votes { .. } | StageEvent::Descent { .. } => {
                self.emit("selecting")
            }
            StageEvent::Hop { .. } | StageEvent::Traversal { .. } => self.emit("traversing"),
            StageEvent::Scored { .. }
            | StageEvent::Delivered { .. }
            | StageEvent::Reorder { .. }
            | StageEvent::EvidenceSummary { .. } => self.emit("preparing"),
            StageEvent::Synthesis { phase: "start", .. } => self.emit("waiting"),
            StageEvent::Synthesis { phase: "end", .. } | StageEvent::Done { .. } => {
                self.emit("finalizing")
            }
            _ => {}
        }
    }

    /// Called only for actual synthesis text deltas, not reasoning or timers.
    pub fn text_delta(&mut self, delta: &str) {
        if !delta.is_empty() && self.phase == Some("waiting") {
            self.emit("writing");
        }
    }

    fn emit(&mut self, phase: &'static str) {
        if !self.enabled || self.phase == Some(phase) {
            return;
        }
        self.phase = Some(phase);
        self.seq += 1;
        let frame = json!({"schema": SCHEMA, "seq": self.seq, "phase": phase});
        // Progress is best-effort; a closed stderr must not lose the answer.
        let _ = writeln!(self.writer, "{PREFIX}{frame}");
        let _ = self.writer.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_flushed_deduplicated_and_contain_no_payload_text() {
        let mut bytes = Vec::new();
        {
            let mut progress = QueryProgress::new(&mut bytes, true);
            progress.starting();
            progress.stage(&StageEvent::Depth { depth: "deep" });
            progress.stage(&StageEvent::Gate {
                fired: true,
                forced: false,
                rule: "PRIVATE_QUERY".into(),
                s1: 0.0,
                floor: None,
                ratio: None,
                n: 0,
                concept_routing: true,
            });
            progress.stage(&StageEvent::Concepts {
                used: false,
                model: "PRIVATE_MODEL".into(),
                candidates: 0,
                picks: vec![],
                secs: 0.0,
                error: Some("PRIVATE_ERROR".into()),
            });
            progress.stage(&StageEvent::Synthesis {
                phase: "start",
                chars: None,
            });
            progress.text_delta("");
            progress.text_delta("PRIVATE_ANSWER");
            progress.text_delta("MORE_PRIVATE_ANSWER");
            progress.stage(&StageEvent::Synthesis {
                phase: "end",
                chars: Some(20),
            });
            progress.stage(&StageEvent::Done { total_secs: 1.0 });
        }
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("PRIVATE"));
        let frames: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line.strip_prefix(PREFIX).unwrap()).unwrap())
            .collect();
        assert_eq!(
            frames
                .iter()
                .map(|f| f["phase"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "starting",
                "searching",
                "routing",
                "waiting",
                "writing",
                "finalizing"
            ]
        );
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(frame["schema"], SCHEMA);
            assert_eq!(frame["seq"], i + 1);
            assert_eq!(frame.as_object().unwrap().len(), 3);
        }
    }

    #[test]
    fn opt_out_or_quiet_produces_nothing() {
        let mut bytes = Vec::new();
        let mut progress = QueryProgress::new(&mut bytes, false);
        progress.starting();
        progress.stage(&StageEvent::Synthesis {
            phase: "start",
            chars: None,
        });
        progress.text_delta("answer");
        assert!(bytes.is_empty());
    }
}
