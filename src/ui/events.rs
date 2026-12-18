//! Incremental, strict JSON-lines reader (report §§3.5 and 7).
use super::documents::{self as doc, Report, Result, Run};
use crate::report::wire::{self, read};

#[derive(Debug)]
pub enum Event {
    Header {
        newer: bool,
    },
    JobStarted(String),
    RunStarted {
        position: Option<String>,
        run: String,
        test: Option<String>,
        role: String,
    },
    RunFinished {
        run: String,
        summary: Box<Run>,
    },
    Progress {
        done: u32,
        total: u32,
    },
    Finished {
        dropped: u64,
    },
    Report(Box<Report>),
    NewerReport,
    Ignored,
}

#[derive(Debug, Default)]
pub struct Reader {
    header: bool,
    pub newer: bool,
    pub final_seen: bool,
    pub gaps: u64,
    pub dropped: u64,
    next: u128,
    finished: bool,
}
impl Reader {
    pub fn line(&mut self, bytes: &[u8]) -> Result<Event> {
        if self.final_seen {
            return Err("data after final report".into());
        }
        if !self.header && bytes.len() > wire::EVENT_BOUND {
            return Err("header exceeds event bound".into());
        }
        let v = read::read_json(bytes).map_err(|e| e.to_string())?;
        if !self.header {
            let schema = read::read_u32(doc::member(&v, "schema")?).map_err(|e| e.to_string())?;
            if schema == 0
                || doc::text(doc::member(&v, "document")?)? != "event_stream"
                || !matches!(doc::text(doc::member(&v, "platform")?)?, "unix" | "windows")
            {
                return Err("expected event stream header".into());
            }
            self.newer = schema > 1;
            if !self.newer {
                let command = doc::text(doc::member(&v, "command")?)?;
                if !crate::report::JobKind::ALL
                    .iter()
                    .any(|kind| kind.command_token() == command)
                {
                    return Err("unknown stream command".into());
                }
                let version = doc::text(doc::member(&v, "cpf_version")?)?;
                if version.len() > 32
                    || !version.is_ascii()
                    || doc::member(&v, "output")?.as_bool().is_none()
                {
                    return Err("invalid stream header".into());
                }
            }
            self.header = true;
            return Ok(Event::Header { newer: self.newer });
        }
        if self.newer && v.get("event").and_then(serde_json::Value::as_str) != Some("report") {
            return Ok(Event::Ignored);
        }
        let event = doc::text(doc::member(&v, "event")?)?;
        if event == "report" {
            let report = doc::member(&v, "report")?;
            let schema =
                read::read_u32(doc::member(report, "schema")?).map_err(|e| e.to_string())?;
            if schema == 0
                || doc::text(doc::member(report, "document")?)? != "job_report"
                || !matches!(
                    doc::text(doc::member(report, "platform")?)?,
                    "unix" | "windows"
                )
            {
                return Err("invalid report envelope".into());
            }
            if matches!(schema, 1 | 2) && !self.newer {
                match doc::text(doc::member(report, "outcome")?)? {
                    "finished" if !self.finished => {
                        return Err("final report before job_finished".into());
                    }
                    "refused" if self.next != 0 => return Err("refusal after job events".into()),
                    _ => {}
                }
            }
            let parsed = if matches!(schema, 1 | 2) {
                Event::Report(Box::new(Report::parse(report)?))
            } else {
                Event::NewerReport
            };
            if !self.newer && self.finished && self.gaps != self.dropped {
                return Err("stream gap/drop mismatch".into());
            }
            self.final_seen = true;
            return Ok(parsed);
        }
        if self.newer {
            return Ok(Event::Ignored);
        }
        if bytes.len() > wire::EVENT_BOUND {
            return Err("event exceeds 9 KiB".into());
        }
        if self.finished {
            return Err("event after job_finished".into());
        }
        read::validate_stream_event(&v).map_err(|e| e.to_string())?;
        let seq = read::read_u64(doc::member(&v, "seq")?).map_err(|e| e.to_string())?;
        let position = u128::from(seq);
        if position < self.next {
            return Err("event sequence is not increasing".into());
        }
        self.gaps = self
            .gaps
            .checked_add((position - self.next) as u64)
            .ok_or("sequence overflow")?;
        self.next = position + 1;
        let string = |key| doc::text(doc::member(&v, key)?).map(str::to_owned);
        Ok(match event {
            "job_started" => Event::JobStarted(string("job")?),
            "run_started" => Event::RunStarted {
                position: v
                    .get("persistent")
                    .map(|p| format!("{}/{}", p["position"].as_u64().unwrap() + 1, p["total"])),
                run: string("run")?,
                test: v["role"]["test"].as_str().map(str::to_owned),
                role: doc::text(&v["role"]["kind"])?.into(),
            },
            "run_finished" => Event::RunFinished {
                run: string("run")?,
                summary: Box::new(Run::from_summary(&v["summary"])),
            },
            "progress" => {
                let done = read::read_u32(&v["done"]).map_err(|e| e.to_string())?;
                let total = read::read_u32(&v["total"]).map_err(|e| e.to_string())?;
                if done > total {
                    return Err("progress exceeds total".into());
                }
                Event::Progress { done, total }
            }
            "job_finished" => {
                self.finished = true;
                self.dropped = read::read_u64(&v["dropped"]).map_err(|e| e.to_string())?;
                Event::Finished {
                    dropped: self.dropped,
                }
            }
            _ => Event::Ignored,
        })
    }
    pub fn cut(&self) -> bool {
        !self.final_seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &[u8] = include_bytes!("../report/wire/fixtures/header.json");
    const FINAL: &[u8] = include_bytes!("../report/wire/fixtures/final_refusal.json");

    #[test]
    fn fixture_stream_and_refusal() {
        let mut reader = Reader::default();
        reader.line(HEADER).unwrap();
        for line in [
            include_bytes!("../report/wire/fixtures/job_started.json").as_slice(),
            include_bytes!("../report/wire/fixtures/run_started.json").as_slice(),
            include_bytes!("../report/wire/fixtures/run_finished.json").as_slice(),
            include_bytes!("../report/wire/fixtures/progress.json").as_slice(),
            include_bytes!("../report/wire/fixtures/job_finished.json").as_slice(),
        ] {
            reader.line(line).unwrap();
        }
        // The shared vectors have one missing non-terminal sequence number.
        assert_eq!(reader.gaps, 1);
        let report =
            read::read_json(include_bytes!("../report/wire/fixtures/passing.json")).unwrap();
        let final_line =
            serde_json::to_vec(&serde_json::json!({"event":"report","report":report})).unwrap();
        assert_eq!(
            reader.line(&final_line).unwrap_err(),
            "stream gap/drop mismatch"
        );
        let mut refusal = Reader::default();
        refusal.line(HEADER).unwrap();
        assert!(matches!(refusal.line(FINAL).unwrap(), Event::Report(_)));
        assert!(!refusal.cut());
    }

    #[test]
    fn encoder_header_and_canonical_events() {
        let header =
            wire::encode_event_header("unix", crate::report::JobKind::Test, "0.1.0", false)
                .unwrap();
        let mut reader = Reader::default();
        reader.line(&header).unwrap();
        reader
            .line(include_bytes!("../report/wire/fixtures/job_started.json"))
            .unwrap();
        reader
            .line(include_bytes!("../report/wire/fixtures/run_started.json"))
            .unwrap();
        let mut finished =
            read::read_json(include_bytes!("../report/wire/fixtures/run_finished.json")).unwrap();
        finished["seq"] = "2".into();
        reader
            .line(&serde_json::to_vec(&finished).unwrap())
            .unwrap();
        reader
            .line(br#"{"event":"progress","seq":"3","done":1,"total":1,"future":true}"#)
            .unwrap();
        let job = crate::storage::job::JobId::parse("20260101000000000-0123456789abcdef").unwrap();
        reader
            .line(&wire::job_finished(4, &job, crate::report::JobVerdict::Passed, None, 0).unwrap())
            .unwrap();
        let final_report =
            read::read_json(include_bytes!("../report/wire/fixtures/passing.json")).unwrap();
        reader
            .line(
                &serde_json::to_vec(&serde_json::json!({"event":"report","report":final_report}))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(reader.gaps, 0);
        assert!(!reader.cut());
        assert!(reader.line(FINAL).is_err());
    }

    #[test]
    fn strict_members_integers_and_unknown_tokens() {
        for line in [
            r#"{"event":"progress","seq":"0","done":0,"done":1,"total":1}"#,
            r#"{"event":"progress","seq":"01","done":0,"total":1}"#,
            r#"{"event":"progress","seq":0,"done":0,"total":1}"#,
            r#"{"event":"progress","seq":"18446744073709551616","done":0,"total":1}"#,
            r#"{"event":"progress","seq":"0","done":4294967296,"total":1}"#,
            r#"{"event":"progress","seq":"0","done":1e0,"total":1}"#,
            r#"{"event":"progress","seq":"0","done":-1,"total":1}"#,
            r#"{"event":"progress","seq":"0","done":0}"#,
            r#"{"event":"future","seq":"0"}"#,
        ] {
            let mut r = Reader::default();
            r.line(HEADER).unwrap();
            assert!(r.line(line.as_bytes()).is_err(), "{line}");
        }
    }

    #[test]
    fn gaps_cut_newer_stream_and_newer_report() {
        let mut r = Reader::default();
        r.line(HEADER).unwrap();
        r.line(br#"{"event":"progress","seq":"2","done":0,"total":1}"#)
            .unwrap();
        assert_eq!(r.gaps, 2);
        assert!(r.cut());
        let mut newer = Reader::default();
        newer
            .line(br#"{"schema":2,"document":"event_stream","platform":"unix"}"#)
            .unwrap();
        assert!(matches!(
            newer.line(br#"{"event":"unknown"}"#).unwrap(),
            Event::Ignored
        ));
        assert!(matches!(newer.line(FINAL).unwrap(), Event::Report(_)));
        let mut newer = Reader::default();
        newer.line(HEADER).unwrap();
        assert!(matches!(
            newer
                .line(br#"{"event":"report","report":{"schema":3,"document":"job_report","platform":"unix"}}"#)
                .unwrap(),
            Event::NewerReport
        ));
        assert!(!newer.cut());
    }

    #[test]
    fn iteration_and_shrink_vectors_are_parsed() {
        for bytes in [
            include_bytes!("../report/wire/fixtures/iteration_events.json").as_slice(),
            include_bytes!("../report/wire/fixtures/shrink_events.json").as_slice(),
        ] {
            let mut r = Reader::default();
            r.line(HEADER).unwrap();
            let v = read::read_json(bytes).unwrap();
            for e in v.as_array().unwrap() {
                r.line(&serde_json::to_vec(e).unwrap()).unwrap();
            }
        }
    }
    #[test]
    fn gap_equation_accepts_drops_and_final_report_and_checks_duplicate_nested_members() {
        let mut reader = Reader::default();
        reader.line(HEADER).unwrap();
        for line in [
            include_bytes!("../report/wire/fixtures/job_started.json").as_slice(),
            include_bytes!("../report/wire/fixtures/run_started.json").as_slice(),
            include_bytes!("../report/wire/fixtures/run_finished.json").as_slice(),
            include_bytes!("../report/wire/fixtures/progress.json").as_slice(),
        ] {
            reader.line(line).unwrap();
        }
        let mut finish =
            read::read_json(include_bytes!("../report/wire/fixtures/job_finished.json")).unwrap();
        finish["dropped"] = "1".into();
        reader.line(&serde_json::to_vec(&finish).unwrap()).unwrap();
        let report =
            read::read_json(include_bytes!("../report/wire/fixtures/passing.json")).unwrap();
        let envelope =
            serde_json::to_vec(&serde_json::json!({"event":"report","report":report})).unwrap();
        assert!(matches!(reader.line(&envelope).unwrap(), Event::Report(_)));
        assert_eq!(reader.dropped, 1);
        assert_eq!(reader.gaps, 1);
        assert!(!reader.cut());
        let mut reader = Reader::default();
        reader.line(HEADER).unwrap();
        assert!(
            reader
                .line(br#"{"event":"report","report":{"schema":1,"schema":1}}"#)
                .is_err()
        );
        let mut reader = Reader::default();
        reader.line(HEADER).unwrap();
        reader
            .line(br#"{"event":"progress","seq":"18446744073709551615","done":0,"total":1}"#)
            .unwrap();
        assert_eq!(reader.gaps, u64::MAX);
    }
}
