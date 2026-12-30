use anyhow::{Result, anyhow, ensure};
use chrono::{
    DateTime, Datelike, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone,
    Timelike, Utc,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Instant = DateTime<Utc>;
pub const WEEK: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
pub const MAX_MEETINGS: usize = 4_000;
pub const MAX_TASKS: usize = 500;

pub fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

pub fn parse_clock(text: &str) -> Result<u16> {
    if text.trim() == "24:00" {
        return Ok(1440);
    }
    let t = NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| anyhow!("Use 24-hour times such as 09:30."))?;
    Ok((t.hour() * 60 + t.minute()) as u16)
}

pub fn local(zone: Tz, wall: NaiveDateTime) -> Result<Instant> {
    match zone.from_local_datetime(&wall) {
        LocalResult::Single(dt) => Ok(dt.to_utc()),
        LocalResult::Ambiguous(..) => Err(anyhow!(
            "{wall} occurs twice in {zone}. Choose a unique time."
        )),
        LocalResult::None => Err(anyhow!("{wall} is skipped in {zone}. Choose a valid time.")),
    }
}

pub fn parse_wall(text: &str) -> Result<NaiveDateTime> {
    let wall = NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S"))
        .map_err(|_| anyhow!("Enter date and time as YYYY-MM-DD HH:MM."))?;
    ensure!(
        (1970..=2099).contains(&wall.year()),
        "Use dates from 1970 to 2099."
    );
    Ok(wall)
}

pub fn display(instant: Instant, zone: Tz) -> String {
    let fmt = if instant.second() == 0 {
        "%Y-%m-%d %H:%M"
    } else {
        "%Y-%m-%d %H:%M:%S"
    };
    instant.with_timezone(&zone).format(fmt).to_string()
}

pub fn ceil_minute(instant: Instant) -> Instant {
    let truncated = instant.with_second(0).unwrap().with_nanosecond(0).unwrap();
    if truncated == instant {
        instant
    } else {
        truncated + TimeDelta::minutes(1)
    }
}

pub fn wall_at(date: NaiveDate, minute: u16) -> NaiveDateTime {
    date.and_time(NaiveTime::MIN) + TimeDelta::minutes(minute.into())
}

fn day_start(date: NaiveDate, zone: Tz) -> Result<Instant> {
    let midnight = wall_at(date, 0);
    let start = zone
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| chrono_tz::GapInfo::new(&midnight, &zone)?.end)
        .ok_or_else(|| anyhow!("Unable to resolve {date} in {zone}."))?;
    Ok(start.to_utc())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: Instant,
    pub end: Instant,
}

impl Span {
    pub fn overlaps(self, other: Span) -> bool {
        self.start < other.end && other.start < self.end
    }

    pub fn minutes(self) -> i64 {
        (self.end - self.start).num_minutes()
    }

    pub fn label(self, zone: Tz) -> String {
        let start = self.start.with_timezone(&zone);
        let end = self.end.with_timezone(&zone);
        let end_text = if start.date_naive() == end.date_naive() && end.second() == 0 {
            end.format("%H:%M").to_string()
        } else {
            display(self.end, zone)
        };
        format!("{} – {end_text}", display(self.start, zone))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hours {
    pub open: u16,
    pub close: u16,
    pub weekdays: [bool; 7],
}

impl Hours {
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.open < self.close && self.close <= 1440,
            "Opening time must precede closing time on the same day."
        );
        ensure!(self.weekdays.contains(&true), "Select at least one day.");
        Ok(())
    }

    pub fn includes(self, date: NaiveDate) -> bool {
        self.weekdays[date.weekday().num_days_from_monday() as usize]
    }

    fn span(self, date: NaiveDate, zone: Tz) -> Result<Span> {
        let boundary = |minute| {
            if minute == 0 || minute == 1440 {
                day_start(wall_at(date, minute).date(), zone)
            } else {
                local(zone, wall_at(date, minute))
            }
        };
        Ok(Span {
            start: boundary(self.open)?,
            end: boundary(self.close)?,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Window {
    pub zone: Tz,
    pub from: NaiveDateTime,
    pub days: u16,
    pub hours: Hours,
}

impl Window {
    pub fn validate(&self) -> Result<()> {
        self.hours.validate()?;
        ensure!((1..=31).contains(&self.days), "Use a horizon of 1–31 days.");
        ensure!(
            (1970..=2099).contains(&self.from.year()) && self.last().year() <= 2099,
            "Plan within 1970–2099."
        );
        local(self.zone, self.from)?;
        Ok(())
    }

    pub fn last(&self) -> NaiveDate {
        self.from.date() + TimeDelta::days(i64::from(self.days) - 1)
    }

    pub fn bounds(&self) -> Result<Span> {
        Ok(Span {
            start: day_start(self.from.date(), self.zone)?,
            end: day_start(self.last().succ_opt().unwrap(), self.zone)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Source {
    pub uid: String,
    pub occurrence: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meeting {
    pub title: String,
    pub span: Span,
    pub all_day: bool,
    pub source: Option<Source>,
}

impl Meeting {
    pub fn validate(&self) -> Result<()> {
        check_title(&self.title)?;
        ensure!(
            self.span.start < self.span.end,
            "Meeting end must follow its start."
        );
        ensure!(
            (1969..=2100).contains(&self.span.start.year()) && self.span.end.year() <= 2100,
            "Use meeting dates from 1970 to 2099."
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Priority {
    High,
    Normal,
    Low,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub title: String,
    pub minutes: u16,
    pub priority: Priority,
    pub ready: Option<Instant>,
    pub due: Option<Instant>,
    pub hours: Hours,
    pub done: bool,
}

impl Task {
    pub fn validate(&self) -> Result<()> {
        check_title(&self.title)?;
        ensure!(
            (1..=1440).contains(&self.minutes),
            "Choose a duration of 1–1,440 minutes."
        );
        if let (Some(start), Some(end)) = (self.ready, self.due) {
            ensure!(end > start, "Deadline must follow the earliest start.");
        }
        self.hours.validate()
    }
}

fn check_title(text: &str) -> Result<()> {
    ensure!(!text.trim().is_empty(), "Enter a title.");
    ensure!(
        text.chars().count() <= 200 && !text.contains(char::is_control),
        "Use up to 200 characters on one line."
    );
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Book {
    next_id: u64,
    pub calendar_id: i64,
    pub window: Window,
    pub meetings: BTreeMap<u64, Meeting>,
    pub tasks: BTreeMap<u64, Task>,
}

impl Book {
    pub fn new(zone: Tz, now: Instant) -> Self {
        let rounded = ceil_minute(now).with_timezone(&zone).naive_local();
        let from = if local(zone, rounded).is_ok() {
            rounded
        } else {
            rounded + TimeDelta::hours(2)
        };
        Self {
            next_id: 1,
            calendar_id: now.timestamp_micros(),
            window: Window {
                zone,
                from,
                days: 7,
                hours: Hours {
                    open: 9 * 60,
                    close: 17 * 60,
                    weekdays: [true, true, true, true, true, false, false],
                },
            },
            meetings: BTreeMap::new(),
            tasks: BTreeMap::new(),
        }
    }

    pub fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn validate(&self) -> Result<()> {
        self.window.validate()?;
        ensure!(
            self.tasks.len() <= MAX_TASKS && self.meetings.len() <= MAX_MEETINGS,
            "Limit: {MAX_TASKS} tasks and {MAX_MEETINGS} meetings. Remove old records first."
        );
        ensure!(
            self.next_id > 0
                && self.next_id < u64::MAX - MAX_MEETINGS as u64
                && self
                    .meetings
                    .keys()
                    .chain(self.tasks.keys())
                    .all(|&id| id > 0 && id < self.next_id)
                && self.tasks.keys().all(|id| !self.meetings.contains_key(id)),
            "Invalid record IDs."
        );
        let mut sources = BTreeSet::new();
        for meeting in self.meetings.values() {
            meeting.validate()?;
            if let Some(source) = &meeting.source {
                ensure!(sources.insert(source), "Duplicate calendar occurrence.");
            }
        }
        for task in self.tasks.values() {
            task.validate()?;
        }
        Ok(())
    }

    pub fn schedule(&self) -> Result<Schedule> {
        self.validate()?;
        let mut ordered: Vec<_> = self
            .meetings
            .iter()
            .map(|(&id, m)| Block {
                id,
                span: m.span,
                fixed: true,
            })
            .collect();
        ordered.sort_by_key(|b| b.span.start);
        let mut schedule = Schedule::default();
        let mut active: Option<Block> = None;
        for &block in &ordered {
            if let Some(other) = active
                && other.span.overlaps(block.span)
            {
                schedule.conflicts.extend([other.id, block.id]);
            }
            if active.is_none_or(|a| a.span.end < block.span.end) {
                active = Some(block);
            }
        }
        let w = &self.window;
        let from = local(w.zone, w.from)?;
        for day in 0..w.days {
            let date = w.from.date() + TimeDelta::days(day.into());
            let bounds = Span {
                start: day_start(date, w.zone)?,
                end: day_start(date.succ_opt().unwrap(), w.zone)?,
            };
            let mut work = None;
            if w.hours.includes(date) {
                match w.hours.span(date, w.zone) {
                    Ok(mut span) => {
                        span.start = span.start.max(from);
                        if span.start < span.end {
                            work = Some(span);
                        }
                    }
                    Err(e) => schedule
                        .warnings
                        .push(format!("Skipping work on {date}: {e}")),
                }
            }
            let blocks: Vec<_> = ordered
                .iter()
                .copied()
                .filter(|m| m.span.overlaps(bounds))
                .collect();
            let mut free = Vec::new();
            if let Some(span) = work {
                let mut cursor = span.start;
                for busy in &blocks {
                    if busy.span.start >= span.end {
                        break;
                    }
                    if cursor < busy.span.start {
                        free.push(Span {
                            start: cursor,
                            end: busy.span.start,
                        });
                    }
                    cursor = cursor.max(busy.span.end);
                }
                if cursor < span.end {
                    free.push(Span {
                        start: cursor,
                        end: span.end,
                    });
                }
            }
            schedule.days.push(Day {
                date,
                bounds,
                work,
                blocks,
                free,
            });
        }
        let mut tasks: Vec<_> = self.tasks.iter().filter(|(_, t)| !t.done).collect();
        tasks.sort_by_key(|&(id, t)| {
            (
                t.priority,
                t.due.unwrap_or(Instant::MAX_UTC),
                t.hours.close - t.hours.open,
                std::cmp::Reverse(t.minutes),
                *id,
            )
        });
        for (&id, task) in tasks {
            schedule.place(id, task, w.zone, from);
        }
        for day in &mut schedule.days {
            day.blocks.sort_by_key(|b| b.span.start);
        }
        Ok(schedule)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub id: u64,
    pub fixed: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct Day {
    pub date: NaiveDate,
    pub bounds: Span,
    pub work: Option<Span>,
    pub blocks: Vec<Block>,
    pub free: Vec<Span>,
}

#[derive(Debug, Default)]
pub struct Schedule {
    pub days: Vec<Day>,
    pub conflicts: BTreeSet<u64>,
    pub placed: BTreeMap<u64, Span>,
    pub missed: BTreeMap<u64, String>,
    pub warnings: Vec<String>,
}

impl Schedule {
    fn place(&mut self, id: u64, task: &Task, zone: Tz, from: Instant) {
        let due = task.due.unwrap_or(Instant::MAX_UTC);
        let ready = task.ready.unwrap_or(from).max(from);
        let duration = TimeDelta::minutes(task.minutes.into());
        let mut largest = 0;
        let mut eligible = false;
        let mut skipped = false;
        for day in &mut self.days {
            if day.work.is_none() || !task.hours.includes(day.date) {
                continue;
            }
            let Ok(allowed) = task.hours.span(day.date, zone) else {
                skipped = true;
                continue;
            };
            let earliest = allowed.start.max(ready);
            let latest = allowed.end.min(due);
            if earliest >= latest {
                continue;
            }
            eligible = true;
            for i in 0..day.free.len() {
                let gap = day.free[i];
                let start = ceil_minute(gap.start.max(earliest));
                let limit = gap.end.min(latest);
                largest = largest.max((limit - start).num_minutes());
                let end = start + duration;
                if end > limit {
                    continue;
                }
                let span = Span { start, end };
                day.free.remove(i);
                if end < gap.end {
                    day.free.insert(
                        i,
                        Span {
                            start: end,
                            end: gap.end,
                        },
                    );
                }
                if start > gap.start {
                    day.free.insert(
                        i,
                        Span {
                            start: gap.start,
                            end: start,
                        },
                    );
                }
                day.blocks.push(Block {
                    id,
                    fixed: false,
                    span,
                });
                self.placed.insert(id, span);
                return;
            }
        }
        let reason = if due <= from {
            "Deadline has passed at the start of this plan.".to_owned()
        } else if ready >= self.days.last().unwrap().bounds.end {
            "Earliest start is after this plan.".to_owned()
        } else if skipped {
            "No fit; a daily boundary falls in a repeated or skipped hour.".to_owned()
        } else if !eligible {
            "No eligible workday before the deadline.".to_owned()
        } else {
            format!(
                "Needs {} min together; longest available gap is {largest} min.",
                task.minutes
            )
        };
        self.missed.insert(id, reason);
    }

    pub fn displaced(&self, old: &Self) -> BTreeSet<u64> {
        self.missed
            .keys()
            .filter(|id| old.placed.contains_key(id))
            .copied()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(stamp: &str) -> Instant {
        parse_wall(stamp).unwrap().and_utc()
    }

    fn book() -> Book {
        let mut book = Book::new(Tz::UTC, at("2027-01-04 08:10"));
        book.window.days = 1;
        book
    }

    fn task(book: &mut Book, duration: u16, priority: Priority) -> u64 {
        let id = book.id();
        book.tasks.insert(
            id,
            Task {
                title: format!("Task {id}"),
                minutes: duration,
                priority,
                ready: None,
                due: None,
                hours: Hours {
                    open: 0,
                    close: 1440,
                    weekdays: [true; 7],
                },
                done: false,
            },
        );
        id
    }

    fn meeting(book: &mut Book, start: &str, end: &str) -> u64 {
        let id = book.id();
        book.meetings.insert(
            id,
            Meeting {
                title: "Review".into(),
                all_day: false,
                source: None,
                span: Span {
                    start: at(start),
                    end: at(end),
                },
            },
        );
        id
    }

    #[test]
    fn meeting_edits_displace_then_restore_tasks_and_respect_exact_deadlines() {
        let mut b = book();
        let fixed = meeting(&mut b, "2027-01-04 10:00", "2027-01-04 10:30");
        let work = task(&mut b, 60, Priority::High);
        b.tasks.get_mut(&work).unwrap().due = Some(at("2027-01-04 11:00"));
        let before = b.schedule().unwrap();
        assert_eq!(before.placed[&work].end, at("2027-01-04 10:00"));
        b.meetings.get_mut(&fixed).unwrap().span.start = at("2027-01-04 09:59");
        let after = b.schedule().unwrap();
        assert_eq!(after.displaced(&before), [work].into());
        assert!(after.missed[&work].contains("59 min"));
        b.meetings.get_mut(&fixed).unwrap().span.end = at("2027-01-04 10:00");
        assert_eq!(
            b.schedule().unwrap().placed[&work].start,
            at("2027-01-04 10:00")
        );
    }

    #[test]
    fn priority_due_date_and_ready_time_leave_usable_holes() {
        let mut b = book();
        let low = task(&mut b, 30, Priority::Low);
        let important = task(&mut b, 60, Priority::High);
        let urgent = task(&mut b, 30, Priority::High);
        b.tasks.get_mut(&important).unwrap().hours.open = 10 * 60;
        let due = b.tasks.get_mut(&urgent).unwrap();
        due.ready = Some(at("2027-01-04 09:30"));
        due.due = Some(at("2027-01-04 10:00"));
        let s = b.schedule().unwrap();
        assert_eq!(s.placed[&urgent].start, at("2027-01-04 09:30"));
        assert_eq!(s.placed[&low].start, at("2027-01-04 09:00"));
        assert_eq!(s.placed[&important].start, at("2027-01-04 10:00"));
        b.tasks.get_mut(&urgent).unwrap().done = true;
        assert!(!b.schedule().unwrap().placed.contains_key(&urgent));
    }

    #[test]
    fn limited_capacity_goes_to_priority_then_deadline_across_reload() {
        let mut b = book();
        b.window.hours.close = 10 * 60;
        let low = task(&mut b, 60, Priority::Low);
        let normal = task(&mut b, 60, Priority::Normal);
        let due = task(&mut b, 60, Priority::Normal);
        b.tasks.get_mut(&due).unwrap().due = Some(at("2027-01-04 10:00"));
        let restored: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        let plan = restored.schedule().unwrap();
        assert_eq!(plan.placed.keys().copied().collect::<Vec<_>>(), [due]);
        assert!(plan.missed.contains_key(&normal) && plan.missed.contains_key(&low));
        b.tasks.get_mut(&low).unwrap().priority = Priority::High;
        let changed = b.schedule().unwrap();
        assert!(changed.placed.contains_key(&low));
        assert_eq!(changed.displaced(&plan), [due].into());
    }

    #[test]
    fn nested_conflicts_mark_all_participants_but_not_touching_endpoints() {
        let mut b = book();
        let a = meeting(&mut b, "2027-01-03 23:00", "2027-01-04 13:00");
        let c = meeting(&mut b, "2027-01-04 11:00", "2027-01-04 11:30");
        let d = meeting(&mut b, "2027-01-04 11:30", "2027-01-04 12:00");
        meeting(&mut b, "2027-01-04 13:00", "2027-01-04 14:00:01");
        let work = task(&mut b, 60, Priority::Normal);
        let s = b.schedule().unwrap();
        assert_eq!(s.conflicts, [a, c, d].into());
        assert_eq!(s.placed[&work].start, at("2027-01-04 14:01"));
    }

    #[test]
    fn weekday_and_deadline_limits_survive_a_leap_day() {
        let mut b = book();
        b.window.from = parse_wall("2028-02-28 17:00").unwrap();
        b.window.days = 3;
        let id = task(&mut b, 45, Priority::Normal);
        b.tasks.get_mut(&id).unwrap().hours.weekdays =
            [false, true, false, false, false, false, false];
        assert_eq!(
            b.schedule().unwrap().placed[&id].start,
            at("2028-02-29 09:00")
        );
        b.tasks.get_mut(&id).unwrap().due = Some(at("2028-02-28 17:00"));
        assert!(b.schedule().unwrap().missed[&id].contains("passed"));
        assert!(parse_wall("2027-02-29 08:00").is_err());
    }

    #[test]
    fn ambiguous_or_missing_work_boundaries_are_not_guessed() {
        let mut b = Book::new(chrono_tz::America::New_York, at("2027-03-14 05:00"));
        b.window.days = 1;
        b.window.hours.weekdays.fill(true);
        b.window.hours.open = 150;
        assert_eq!(b.schedule().unwrap().warnings.len(), 1);
        assert!(local(b.window.zone, parse_wall("2027-11-07 01:30").unwrap()).is_err());
        assert!(parse_clock("24:01").is_err());
    }
}
