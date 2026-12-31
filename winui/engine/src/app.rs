use anyhow::{Context, Result, anyhow, ensure};
use chrono::{Offset, TimeDelta, Utc};
use chrono_tz::{TZ_VARIANTS, Tz};
use rusty_agenda_engine::{
    calendar::{self, Preview},
    plan::{
        Book, Hours, Instant, Meeting, Priority, Schedule, Span, Task, Window, ceil_minute, clock,
        display, local, parse_clock, parse_wall, wall_at,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Write,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetDriveTypeW,
    },
    System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
};

#[derive(Default)]
pub struct Engine {
    state: Option<Agenda>,
}

struct Agenda {
    book: Book,
    schedule: Schedule,
    saved: Option<Vec<u8>>,
    pending: Option<Preview>,
    preview_id: u64,
}

#[derive(Deserialize)]
struct HoursInput {
    open: String,
    close: String,
    weekdays: [bool; 7],
}

impl HoursInput {
    fn parse(self) -> Result<Hours> {
        let hours = Hours {
            open: parse_clock(&self.open)?,
            close: parse_clock(&self.close)?,
            weekdays: self.weekdays,
        };
        hours.validate()?;
        Ok(hours)
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Load,
    Now {
        zone: Tz,
    },
    Window {
        zone: Tz,
        from: String,
        days: u16,
        hours: HoursInput,
    },
    Task {
        id: Option<u64>,
        title: String,
        minutes: u16,
        priority: Priority,
        ready: String,
        due: String,
        only: bool,
        done: bool,
        hours: HoursInput,
    },
    Meeting {
        id: Option<u64>,
        title: String,
        start: String,
        end: String,
        all_day: bool,
        duration: Option<u16>,
    },
    Complete {
        id: u64,
        done: bool,
    },
    Remove {
        id: u64,
    },
    Preview {
        paths: Vec<PathBuf>,
    },
    Apply {
        preview_id: u64,
        selected: BTreeSet<usize>,
    },
    Discard {
        preview_id: u64,
    },
    Export {
        path: PathBuf,
    },
}

fn stored() -> Result<Option<Vec<u8>>> {
    match fs::read(crate::data_dir()?.join("agenda.json")) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

const UNAVAILABLE: u32 = FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT;

// Keep ancestors open without delete sharing while the calendar parser reopens
// the checked filename, or the exporter creates its new file.
fn calendar_folders(path: &Path) -> Result<Vec<File>> {
    ensure!(
        crate::store::local(path)
            && path.as_os_str().as_encoded_bytes().get(2) == Some(&b'\\')
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ics"))
            && !path.components().any(|part| part == Component::ParentDir)
            && path.components().count() <= 132,
        "Select a local .ics file."
    );
    let drive = [u16::from(path.as_os_str().as_encoded_bytes()[0]), 58, 92, 0];
    ensure!(
        matches!(
            unsafe { GetDriveTypeW(drive.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK
        ),
        "Choose a local drive."
    );
    let parents: Vec<_> = path.ancestors().skip(1).collect();
    parents
        .into_iter()
        .rev()
        .map(|parent| {
            let dir = File::options()
                .access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(parent)?;
            let info = dir.metadata()?;
            ensure!(
                info.is_dir() && info.file_attributes() & UNAVAILABLE == 0,
                "Choose an available calendar outside linked folders."
            );
            Ok(dir)
        })
        .collect()
}

fn read_calendar(path: &Path, book: &Book) -> Result<Preview> {
    let _folders = calendar_folders(path)?;
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file.metadata()?;
    ensure!(
        info.is_file()
            && info.file_attributes() & UNAVAILABLE == 0
            && info.len() <= 8 * 1024 * 1024,
        "Choose an available, regular ICS file of 8 MiB or less."
    );
    std::panic::catch_unwind(|| calendar::read(path, book))
        .map_err(|_| anyhow!("The calendar could not be parsed."))?
}

fn optional(zone: Tz, value: &str, old: Option<Instant>) -> Result<Option<Instant>> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    if old.is_some_and(|instant| display(instant, zone) == value.trim()) {
        return Ok(old);
    }
    Ok(Some(local(zone, parse_wall(value)?)?))
}

fn meeting_time(at: Instant, zone: Tz, all_day: bool) -> String {
    if all_day {
        at.with_timezone(&zone).date_naive().to_string()
    } else {
        display(at, zone)
    }
}

fn period(span: Span, zone: Tz) -> String {
    let first = span.start.with_timezone(&zone).format("%:z").to_string();
    let last = span.end.with_timezone(&zone).format("%:z").to_string();
    let label = span.label(zone);
    if first == last {
        label
    } else {
        format!("{label} · UTC{first} → UTC{last}")
    }
}

fn hours_json(hours: Hours) -> Value {
    json!({"open": clock(hours.open), "close": clock(hours.close), "weekdays": hours.weekdays})
}

fn interval(span: Span) -> [i64; 2] {
    [span.start.timestamp(), span.end.timestamp()]
}

fn offsets(bounds: Span, zone: Tz) -> Vec<(i64, i32)> {
    let offset = |at: Instant| at.with_timezone(&zone).offset().fix().local_minus_utc();
    let mut current = offset(bounds.start);
    let mut changes = vec![(bounds.start.timestamp(), current)];
    let mut at = bounds.start;
    while at < bounds.end {
        let next = (at + TimeDelta::hours(1)).min(bounds.end);
        if offset(next) != current {
            let mut transition = next;
            while transition.signed_duration_since(at).num_seconds() > 1 {
                let middle = at + TimeDelta::seconds((transition - at).num_seconds() / 2);
                if offset(middle) == current {
                    at = middle;
                } else {
                    transition = middle;
                }
            }
            current = offset(transition);
            changes.push((transition.timestamp(), current));
        }
        at = next;
    }
    changes
}

fn snapshot(book: &Book, plan: &Schedule, old: Option<&Schedule>) -> Result<Value> {
    let w = &book.window;
    let zone = w.zone;
    let bounds = w.bounds()?;
    let displaced = old.map(|prior| plan.displaced(prior)).unwrap_or_default();
    let moved = plan
        .placed
        .iter()
        .filter(|(id, span)| {
            old.and_then(|previous| previous.placed.get(id))
                .is_some_and(|earlier| earlier != *span)
        })
        .count();
    let days = plan
        .days
        .iter()
        .map(|day| {
            let default_start = day
                .free
                .first()
                .map(|s| ceil_minute(s.start))
                .or_else(|| local(zone, wall_at(day.date, w.hours.open).max(w.from)).ok())
                .unwrap_or(day.bounds.start);
            json!({
                "date": day.date, "label": day.date.format("%A, %b %d").to_string(),
                "bounds": interval(day.bounds), "offsets": offsets(day.bounds, zone),
                "work": day.work.map(|span| period(span, zone)),
                "available": day.work.map(interval),
                "free": day.free.iter().map(|s| s.minutes()).sum::<i64>(),
                "gaps": day.free.iter().map(|span| period(*span, zone)).collect::<Vec<_>>(),
                "ids": day.blocks.iter().map(|b| b.id).collect::<Vec<_>>(),
                "new_start": display(default_start, zone),
                "new_end": display(default_start + TimeDelta::minutes(30), zone),
            })
        })
        .collect::<Vec<_>>();
    let tasks = book.tasks.iter().map(|(id, task)| json!({
        "id": id, "title": task.title, "minutes": task.minutes, "priority": task.priority,
        "ready": task.ready.map(|at| display(at, zone)), "due": task.due.map(|at| display(at, zone)),
        "hours": hours_json(task.hours), "done": task.done, "displaced": displaced.contains(id),
        "when": plan.placed.get(id).map(|span| period(*span, zone)),
        "span": plan.placed.get(id).copied().map(interval),
        "missed": plan.missed.get(id)
    })).collect::<Vec<_>>();
    let mut meetings: Vec<_> = book.meetings.iter().collect();
    meetings.sort_by_key(|(_, meeting)| meeting.span.start);
    let meetings = meetings
        .into_iter()
        .map(|(id, m)| {
            json!({
                "id": id, "title": m.title, "all_day": m.all_day,
                "start": meeting_time(m.span.start, zone, m.all_day),
                "end": meeting_time(m.span.end, zone, m.all_day),
                "span": interval(m.span), "minutes": m.span.minutes(),
                "when": period(m.span, zone), "conflict": plan.conflicts.contains(id),
                "in_range": m.span.overlaps(bounds), "imported": m.source.is_some(),
            })
        })
        .collect::<Vec<_>>();
    let mut response = json!({
        "window": { "zone": zone, "from": w.from.format("%Y-%m-%d %H:%M").to_string(),
            "last": w.last(), "days": w.days, "hours": hours_json(w.hours) },
        "days": days, "tasks": tasks, "meetings": meetings, "warnings": plan.warnings,
        "placed": plan.placed.len(), "missed": plan.missed.len(), "conflicts": plan.conflicts.len(),
        "displaced": displaced.len(), "moved": moved
    });
    if old.is_none() {
        response["zones"] = json!(&TZ_VARIANTS[..]);
    }
    Ok(response)
}

impl Agenda {
    fn load() -> Result<Self> {
        let saved = stored()?;
        let book = if let Some(bytes) = &saved {
            serde_json::from_slice(bytes).context("Could not read the saved agenda")?
        } else {
            let zone = iana_time_zone::get_timezone()
                .ok()
                .and_then(|z| z.parse().ok())
                .unwrap_or(Tz::UTC);
            Book::new(zone, Utc::now())
        };
        let schedule = book.schedule()?;
        Ok(Self {
            book,
            schedule,
            saved,
            pending: None,
            preview_id: 0,
        })
    }

    fn revised(&mut self, command: Command) -> Result<Book> {
        let mut book = self.book.clone();
        let tz = book.window.zone;
        match command {
            Command::Window {
                zone,
                from,
                days,
                hours,
            } => {
                ensure!(
                    zone == tz || (book.tasks.is_empty() && book.meetings.is_empty()),
                    "The time zone is fixed while tasks or meetings exist."
                );
                book.window = Window {
                    zone,
                    from: parse_wall(&from)?,
                    days,
                    hours: hours.parse()?,
                };
            }
            Command::Task {
                id,
                title,
                minutes,
                priority,
                ready,
                due,
                only,
                done,
                hours,
            } => {
                let original = id
                    .map(|id| self.book.tasks.get(&id).context("Task no longer exists."))
                    .transpose()?;
                let ready = optional(tz, &ready, original.and_then(|task| task.ready))?;
                let due = if only {
                    Some(
                        ready.context("Set an earliest start first.")?
                            + TimeDelta::minutes(minutes.into()),
                    )
                } else {
                    optional(tz, &due, original.and_then(|task| task.due))?
                };
                let id = id.unwrap_or_else(|| book.id());
                book.tasks.insert(
                    id,
                    Task {
                        title: title.trim().into(),
                        minutes,
                        priority,
                        ready,
                        due,
                        hours: hours.parse()?,
                        done,
                    },
                );
            }
            Command::Meeting {
                id,
                title,
                start,
                end,
                all_day,
                duration,
            } => {
                let original = id
                    .map(|id| {
                        self.book
                            .meetings
                            .get(&id)
                            .context("Meeting no longer exists.")
                    })
                    .transpose()?;
                let parse = |text: &str, previous: Option<Instant>| -> Result<Instant> {
                    if let Some(old) = previous
                        && original.is_some_and(|m| m.all_day == all_day)
                        && meeting_time(old, tz, all_day) == text.trim()
                    {
                        return Ok(old);
                    }
                    let wall = if all_day {
                        parse_wall(&format!("{} 00:00", text.trim()))?
                    } else {
                        parse_wall(text)?
                    };
                    local(tz, wall)
                };
                let start = parse(&start, original.map(|m| m.span.start))?;
                let end = if let Some(minutes) = duration {
                    ensure!(
                        !all_day && (1..=1440).contains(&minutes),
                        "Choose a duration for a timed meeting."
                    );
                    start + TimeDelta::minutes(minutes.into())
                } else {
                    parse(&end, original.map(|m| m.span.end))?
                };
                let span = Span { start, end };
                let id = id.unwrap_or_else(|| book.id());
                book.meetings.insert(
                    id,
                    Meeting {
                        title: title.trim().into(),
                        span,
                        all_day,
                        source: original.and_then(|m| m.source.clone()),
                    },
                );
            }
            Command::Complete { id, done } => {
                book.tasks
                    .get_mut(&id)
                    .context("Task no longer exists.")?
                    .done = done;
            }
            Command::Remove { id } => {
                ensure!(
                    book.tasks.remove(&id).is_some() || book.meetings.remove(&id).is_some(),
                    "Record no longer exists."
                );
            }
            Command::Apply {
                preview_id,
                selected,
            } => {
                ensure!(
                    preview_id == self.preview_id,
                    "Review the new calendar selection before applying it."
                );
                let preview = self
                    .pending
                    .as_mut()
                    .context("Preview the calendar again.")?;
                ensure!(
                    !selected.is_empty() && selected.iter().all(|&i| i < preview.changes.len()),
                    "Select changes from this preview."
                );
                for (index, change) in preview.changes.iter_mut().enumerate() {
                    change.selected = selected.contains(&index);
                }
                preview.apply(&mut book);
            }
            _ => return Err(anyhow!("Expected an agenda edit.")),
        }
        book.validate()?;
        Ok(book)
    }

    fn handle(&mut self, command: Command) -> Result<Value> {
        match command {
            Command::Load => snapshot(&self.book, &self.schedule, None),
            Command::Now { zone } => Ok(json!(display(ceil_minute(Utc::now()), zone))),
            Command::Preview { paths } => {
                self.pending = None;
                let [path] = paths.as_slice() else {
                    return Err(anyhow!("Select one local .ics file at a time."));
                };
                let preview = read_calendar(path, &self.book)?;
                self.preview_id += 1;
                let changes = preview.changes.iter().map(|c| json!({
                    "title": c.meeting.title, "when": period(c.meeting.span, self.book.window.zone),
                    "replace": c.existing.is_some(),
                    "previous": c.existing.and_then(|id| self.book.meetings.get(&id))
                        .map(|m| format!("{} · {}", m.title, period(m.span, self.book.window.zone))),
                })).collect::<Vec<_>>();
                let response = json!({"preview_id": self.preview_id, "changes": changes, "unchanged": preview.unchanged,
                    "ignored": preview.ignored, "outside": preview.outside, "warnings": preview.warnings});
                self.pending = Some(preview);
                Ok(response)
            }
            Command::Discard { preview_id } => {
                if self.preview_id == preview_id {
                    self.pending = None;
                }
                Ok(json!(true))
            }
            Command::Export { path } => {
                let _folders = calendar_folders(&path)?;
                let body = calendar::export(&self.book, &self.schedule, Utc::now())?;
                let mut file = fs::File::create_new(path)
                    .context("Choose a new file. Existing files are not replaced.")?;
                file.write_all(body.as_bytes())?;
                file.sync_all()?;
                Ok(json!(true))
            }
            change => {
                let next = self.revised(change)?;
                let schedule = next.schedule()?;
                let response = snapshot(&next, &schedule, Some(&self.schedule))?;
                let bytes = serde_json::to_vec(&next)?;
                ensure!(
                    stored()? == self.saved,
                    "Agenda changed in another window. Reopen it before editing."
                );
                crate::store::save(&crate::data_dir()?.join("agenda.json"), &bytes)?;
                self.book = next;
                self.schedule = schedule;
                self.saved = Some(bytes);
                self.pending = None;
                Ok(response)
            }
        }
    }
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let command = serde_json::from_value(request.clone())?;
        if self.state.is_none() {
            self.state = Some(Agenda::load()?);
        }
        self.state
            .as_mut()
            .context("Could not open the agenda.")?
            .handle(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_agenda_engine::calendar::Change;
    use rusty_agenda_engine::plan::Source;

    fn test_agenda() -> Agenda {
        let book = Book::new(
            chrono_tz::America::New_York,
            parse_wall("2027-03-12 12:00").unwrap().and_utc(),
        );
        Agenda {
            schedule: book.schedule().unwrap(),
            book,
            saved: None,
            pending: None,
            preview_id: 0,
        }
    }

    fn daily() -> HoursInput {
        HoursInput {
            open: "00:00".into(),
            close: "24:00".into(),
            weekdays: [true; 7],
        }
    }

    #[test]
    fn all_day_meeting_crosses_dst_and_zone_is_locked_by_records() {
        let mut state = test_agenda();
        state.book = state
            .revised(Command::Meeting {
                id: None,
                title: "Off".into(),
                start: "2027-03-14".into(),
                end: "2027-03-15".into(),
                all_day: true,
                duration: None,
            })
            .unwrap();
        assert_eq!(state.book.meetings[&1].span.minutes(), 23 * 60);
        assert!(
            state
                .revised(Command::Window {
                    zone: Tz::UTC,
                    from: "2027-03-14 00:00".into(),
                    days: 7,
                    hours: daily()
                })
                .is_err()
        );
    }

    #[test]
    fn duration_crosses_clock_change_and_ribbon_tracks_real_day_length() {
        let mut state = test_agenda();
        let book = state
            .revised(Command::Meeting {
                id: None,
                title: "Clock change".into(),
                start: "2027-03-14 01:45".into(),
                end: String::new(),
                all_day: false,
                duration: Some(30),
            })
            .unwrap();
        let data = snapshot(&book, &book.schedule().unwrap(), None).unwrap();
        let day = &data["days"][2];
        assert_eq!(
            day["bounds"][1].as_i64().unwrap() - day["bounds"][0].as_i64().unwrap(),
            23 * 3600
        );
        assert_eq!(
            day["offsets"][1][0],
            parse_wall("2027-03-14 07:00")
                .unwrap()
                .and_utc()
                .timestamp()
        );
        assert_eq!(data["meetings"][0]["end"], "2027-03-14 03:15");
    }

    #[test]
    fn invalid_calendar_handoff_rejects_before_access() {
        let mut state = test_agenda();
        state.pending = Some(Preview::default());
        for paths in [
            vec![],
            vec![r"C:\a.ics", r"C:\b.ics"],
            vec![r"relative.ics"],
            vec![r"\\server\share\file.ics"],
            vec![r"C:\example\..\other.ics"],
            vec![r"C:\fake.txt"],
        ] {
            let err = state
                .handle(Command::Preview {
                    paths: paths.into_iter().map(PathBuf::from).collect(),
                })
                .unwrap_err();
            assert!(err.to_string().contains("local .ics"));
            assert!(state.pending.is_none());
        }
    }

    #[test]
    fn only_the_reviewed_calendar_can_be_applied_and_sources_are_untouched() -> Result<()> {
        let mut state = test_agenda();
        let dir = tempfile::Builder::new()
            .prefix("agenda-")
            .tempdir_in(std::env::current_dir()?)?;
        let path = dir.path().join("synthetic.ics");
        let input = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:synthetic\r\nSUMMARY:Review\r\nDTSTART:20270312T140000Z\r\nDTEND:20270312T150000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        fs::write(&path, input)?;
        let preview = || Command::Preview {
            paths: vec![path.clone()],
        };
        let first = state.handle(preview())?["preview_id"].as_u64().unwrap();
        let second = state.handle(preview())?["preview_id"].as_u64().unwrap();
        state.handle(Command::Discard { preview_id: first })?;
        let apply = |preview_id| Command::Apply {
            preview_id,
            selected: [0].into(),
        };
        assert!(state.revised(apply(first)).is_err());
        assert_eq!(state.revised(apply(second))?.meetings[&1].title, "Review");
        state.handle(Command::Discard { preview_id: second })?;
        assert!(state.revised(apply(second)).is_err());
        assert!(state.book.meetings.is_empty());
        assert!(
            state
                .handle(Command::Export { path: path.clone() })
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path)?, input);
        File::create(&path)?.set_len(8 * 1024 * 1024 + 1)?;
        assert!(
            state
                .handle(preview())
                .unwrap_err()
                .to_string()
                .contains("8 MiB")
        );
        Ok(())
    }

    #[test]
    fn applying_selected_changes_only_displaces_locked_task() {
        let mut state = test_agenda();
        state.book = state
            .revised(Command::Task {
                id: None,
                title: "Focus".into(),
                minutes: 60,
                priority: Priority::High,
                ready: "2027-03-12 09:00".into(),
                due: String::new(),
                only: true,
                done: false,
                hours: daily(),
            })
            .unwrap();
        state.schedule = state.book.schedule().unwrap();
        let span = state.schedule.placed[&1];
        let changes = ["ignored", "chosen"]
            .into_iter()
            .map(|uid| Change {
                existing: None,
                selected: true,
                meeting: Meeting {
                    title: uid.to_owned(),
                    span,
                    all_day: false,
                    source: Some(Source {
                        uid: uid.to_owned(),
                        occurrence: None,
                    }),
                },
            })
            .collect();
        state.pending = Some(Preview {
            changes,
            ..Preview::default()
        });
        let book = state
            .revised(Command::Apply {
                preview_id: 0,
                selected: [1].into(),
            })
            .unwrap();
        assert_eq!(book.meetings.len(), 1);
        assert_eq!(book.meetings[&2].title, "chosen");
        let data = snapshot(&book, &book.schedule().unwrap(), Some(&state.schedule)).unwrap();
        assert_eq!(data["tasks"][0]["displaced"], true);
        assert!(state.book.meetings.is_empty());
    }
}
