use crate::plan::{Book, Instant, MAX_MEETINGS, Meeting, Schedule, Source, Span, Window, local};
use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use chrono_tz::Tz;
use ical::{IcalParser, parser::ical::component::IcalEvent, property::Property};
use rrule::{Frequency, RRule, RRuleSet, Unvalidated};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

const INPUT_LIMIT: u64 = 8 * 1024 * 1024;

pub struct Change {
    pub meeting: Meeting,
    pub existing: Option<u64>,
    pub selected: bool,
}

#[derive(Default)]
pub struct Preview {
    pub changes: Vec<Change>,
    pub warnings: Vec<String>,
    pub unchanged: usize,
    pub ignored: usize,
    pub outside: usize,
}

impl Preview {
    pub fn apply(&self, book: &mut Book) {
        for change in self.changes.iter().filter(|c| c.selected) {
            let id = change.existing.unwrap_or_else(|| book.id());
            book.meetings.insert(id, change.meeting.clone());
        }
    }
}

pub fn read(path: &Path, book: &Book) -> Result<Preview> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("ics")),
        "Choose an .ics calendar file."
    );
    let mut text = String::new();
    File::open(path)?
        .take(INPUT_LIMIT + 1)
        .read_to_string(&mut text)
        .context("Expected UTF-8 calendar text")?;
    ensure!(
        text.len() as u64 <= INPUT_LIMIT,
        "Choose an ICS file of 8 MiB or less."
    );
    parse(&text, book)
}

fn property<'a>(event: &'a IcalEvent, key: &str) -> Option<&'a Property> {
    event.properties.iter().find(|p| p.name == key)
}

fn field<'a>(event: &'a IcalEvent, key: &str) -> Option<&'a str> {
    property(event, key)?.value.as_deref()
}

fn param<'a>(p: &'a Property, key: &str) -> Option<&'a str> {
    p.params
        .as_ref()?
        .iter()
        .find(|(k, _)| k == key)?
        .1
        .first()
        .map(String::as_str)
}

fn title(event: &IcalEvent) -> String {
    let mut output = String::new();
    let mut chars = field(event, "SUMMARY")
        .unwrap_or("Untitled meeting")
        .chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => output.push(' '),
                Some(v) => output.push(v),
                None => output.push('\\'),
            }
        } else {
            output.push(c);
        }
    }
    output.trim().to_string()
}

fn time_zone(name: &str) -> Result<Tz> {
    let mapped = match name.trim_matches('"') {
        "Pacific Standard Time" => "America/Los_Angeles",
        "Mountain Standard Time" => "America/Denver",
        "US Mountain Standard Time" => "America/Phoenix",
        "Central Standard Time" => "America/Chicago",
        "Eastern Standard Time" => "America/New_York",
        "Atlantic Standard Time" => "America/Halifax",
        "Alaskan Standard Time" => "America/Anchorage",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "GMT Standard Time" => "Europe/London",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "India Standard Time" => "Asia/Kolkata",
        "China Standard Time" => "Asia/Shanghai",
        "Singapore Standard Time" => "Asia/Singapore",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "New Zealand Standard Time" => "Pacific/Auckland",
        other => other.trim_start_matches('/'),
    };
    mapped
        .parse()
        .map_err(|_| anyhow!("Unknown time zone: {name}"))
}

#[derive(Clone, Copy)]
struct Stamp {
    at: Instant,
    zone: Tz,
    all_day: bool,
}

fn stamp(p: &Property, value: &str, default: Tz) -> Result<Stamp> {
    if value.len() == 8 || param(p, "VALUE") == Some("DATE") {
        let day = NaiveDate::parse_from_str(value, "%Y%m%d").context("Invalid calendar date")?;
        ensure!(
            (1970..=2100).contains(&day.year()),
            "Calendar date outside 1970–2100."
        );
        return Ok(Stamp {
            at: local(default, day.and_time(NaiveTime::MIN))?,
            zone: default,
            all_day: true,
        });
    }
    let zone = if value.ends_with('Z') {
        Tz::UTC
    } else {
        param(p, "TZID")
            .map(time_zone)
            .transpose()?
            .unwrap_or(default)
    };
    let text = value.strip_suffix('Z').unwrap_or(value);
    let wall = NaiveDateTime::parse_from_str(text, "%Y%m%dT%H%M%S")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y%m%dT%H%M"))
        .context("Invalid calendar date/time")?;
    ensure!(
        (1970..=2100).contains(&wall.year()),
        "Calendar date outside 1970–2100."
    );
    Ok(Stamp {
        at: local(zone, wall)?,
        zone,
        all_day: false,
    })
}

fn read_stamp(p: &Property, default: Tz) -> Result<Stamp> {
    stamp(p, p.value.as_deref().context("Missing date/time")?, default)
}

fn duration(value: &str) -> Result<TimeDelta> {
    let mut text = value
        .trim_start_matches('+')
        .strip_prefix('P')
        .context("Invalid DURATION")?;
    let mut seconds = 0_i64;
    let mut time = false;
    let mut last = 0;
    while !text.is_empty() {
        if !time && let Some(after) = text.strip_prefix('T') {
            ensure!(!after.is_empty(), "Missing DURATION time.");
            time = true;
            text = after;
        }
        let index = text
            .find(|c: char| !c.is_ascii_digit())
            .context("Missing DURATION unit")?;
        let n: i64 = text[..index].parse()?;
        let (order, unit) = match (time, text.as_bytes()[index]) {
            (false, b'W') if last == 0 && index + 1 == text.len() => (1, 604800),
            (false, b'D') => (2, 86400),
            (true, b'H') => (3, 3600),
            (true, b'M') => (4, 60),
            (true, b'S') => (5, 1),
            _ => bail!("Unsupported DURATION."),
        };
        ensure!(order > last && n <= 31_622_400, "Invalid DURATION.");
        last = order;
        seconds += n * unit;
        text = &text[index + 1..];
    }
    ensure!(
        (1..=31_622_400).contains(&seconds),
        "DURATION must be positive and at most 366 days."
    );
    Ok(TimeDelta::seconds(seconds))
}

fn length(event: &IcalEvent, first: Stamp) -> Result<TimeDelta> {
    if let Some(end) = property(event, "DTEND") {
        let end = read_stamp(end, first.zone)?;
        ensure!(
            end.all_day == first.all_day && end.at > first.at,
            "Invalid DTEND."
        );
        if first.all_day {
            return Ok(end.at.with_timezone(&first.zone).date_naive()
                - first.at.with_timezone(&first.zone).date_naive());
        }
        return Ok(end.at - first.at);
    }
    if let Some(text) = field(event, "DURATION") {
        let span = duration(text)?;
        ensure!(
            !first.all_day || span.num_seconds() % 86_400 == 0,
            "All-day duration must be whole days."
        );
        return Ok(span);
    }
    if first.all_day {
        return Ok(TimeDelta::days(1));
    }
    bail!("Missing DTEND or DURATION; no busy interval.")
}

fn identity(event: &IcalEvent, name: &str, first: Instant) -> Result<String> {
    let uid = field(event, "UID")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("no-uid:{}:{name}", first.timestamp()));
    ensure!(
        !uid.is_empty() && uid.len() <= 1024,
        "Invalid calendar UID."
    );
    Ok(uid)
}

fn override_key(event: &IcalEvent, zone: Tz) -> Result<Option<Source>> {
    let Some(prop) = property(event, "RECURRENCE-ID") else {
        return Ok(None);
    };
    ensure!(
        param(prop, "RANGE").is_none(),
        "Range-based exceptions are unsupported."
    );
    let occurrence = read_stamp(prop, zone)?.at.timestamp();
    let uid = field(event, "UID")
        .context("Missing UID on recurrence exception")?
        .to_owned();
    Ok(Some(Source {
        uid,
        occurrence: Some(occurrence),
    }))
}

fn occurrences(
    event: &IcalEvent,
    first: Stamp,
    length: TimeDelta,
    bounds: Span,
) -> Result<BTreeSet<Instant>> {
    let mut dates = BTreeSet::from([first.at]);
    ensure!(
        property(event, "EXRULE").is_none(),
        "EXRULE is unsupported."
    );
    for p in event.properties.iter().filter(|p| p.name == "RRULE") {
        let text = p.value.as_deref().context("Missing RRULE")?;
        ensure!(text.len() <= 1024, "Recurrence rule too long.");
        let rule: RRule<Unvalidated> = text.parse()?;
        ensure!(
            rule.get_freq() <= Frequency::Daily
                && rule.get_by_hour().len() <= 1
                && rule.get_by_minute().len() <= 1
                && rule.get_by_second().len() <= 1,
            "Only daily or slower single-time rules are supported."
        );
        let zone = rrule::Tz::from(first.zone);
        let start = first.at.with_timezone(&zone);
        let rule = rule.validate(start)?;
        let generated = RRuleSet::new(start)
            .rrule(rule)
            .after((bounds.start - length - TimeDelta::days(1)).with_timezone(&zone))
            .before(bounds.end.with_timezone(&zone))
            .all(513);
        ensure!(!generated.limited, "Recurrence expansion limit reached.");
        dates.extend(generated.dates.into_iter().map(|dt| dt.to_utc()));
    }
    for name in ["RDATE", "EXDATE"] {
        for p in event.properties.iter().filter(|p| p.name == name) {
            for value in p
                .value
                .as_deref()
                .context("Missing recurrence date")?
                .split(',')
            {
                let dt = stamp(p, value, first.zone)?.at;
                if name == "RDATE" {
                    dates.insert(dt);
                } else {
                    dates.remove(&dt);
                }
                ensure!(dates.len() <= MAX_MEETINGS, "Too many recurrence dates.");
            }
        }
    }
    Ok(dates)
}

fn expand(
    event: &IcalEvent,
    window: &Window,
    bounds: Span,
    replaced: &BTreeSet<Source>,
) -> Result<Vec<Meeting>> {
    let title = title(event);
    let first = read_stamp(
        property(event, "DTSTART").context("Missing DTSTART")?,
        window.zone,
    )?;
    let length = length(event, first)?;
    let uid = identity(event, &title, first.at)?;
    let exception = override_key(event, window.zone)?;
    let recurring = property(event, "RRULE").is_some() || property(event, "RDATE").is_some();
    let mut entries = Vec::new();
    for start in occurrences(event, first, length, bounds)? {
        let end = if first.all_day {
            let date = start.with_timezone(&window.zone).date_naive() + length;
            local(window.zone, date.and_time(NaiveTime::MIN))?
        } else {
            start + length
        };
        let span = Span { start, end };
        let source = exception.clone().unwrap_or_else(|| Source {
            uid: uid.clone(),
            occurrence: recurring.then(|| start.timestamp()),
        });
        if (recurring && !span.overlaps(bounds))
            || (exception.is_none() && replaced.contains(&source))
        {
            continue;
        }
        let entry = Meeting {
            title: title.clone(),
            span,
            source: Some(source),
            all_day: first.all_day,
        };
        entry.validate()?;
        entries.push(entry);
    }
    Ok(entries)
}

fn parse(text: &str, book: &Book) -> Result<Preview> {
    let mut preview = Preview::default();
    let mut imported = BTreeMap::new();
    let bounds = book.window.bounds()?;
    let mut found = false;
    for calendar in IcalParser::new(text.trim_start_matches('\u{feff}').as_bytes()) {
        let calendar = calendar.context("Malformed ICS calendar")?;
        found = true;
        if calendar
            .properties
            .iter()
            .any(|p| p.name == "METHOD" && p.value.as_deref() == Some("CANCEL"))
        {
            preview.ignored += calendar.events.len();
            continue;
        }
        let overridden = calendar
            .events
            .iter()
            .filter_map(|e| override_key(e, book.window.zone).ok().flatten())
            .collect();
        for event in &calendar.events {
            if field(event, "STATUS").is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED"))
                || field(event, "TRANSP").is_some_and(|s| s.eq_ignore_ascii_case("TRANSPARENT"))
            {
                preview.ignored += 1;
                continue;
            }
            match expand(event, &book.window, bounds, &overridden) {
                Ok(items) => {
                    if items.is_empty() {
                        preview.ignored += 1;
                    }
                    for m in items {
                        imported.insert(m.source.clone().unwrap(), m);
                        ensure!(
                            imported.len() <= MAX_MEETINGS,
                            "Calendar exceeds {MAX_MEETINGS} events; choose a smaller export."
                        );
                    }
                }
                Err(e) => {
                    let label: String = title(event).chars().take(60).collect();
                    preview.warnings.push(format!("{label}: {e}"));
                }
            }
        }
    }
    ensure!(found, "No VCALENDAR found.");
    let existing: BTreeMap<_, _> = book
        .meetings
        .iter()
        .filter_map(|(&id, m)| Some((m.source.as_ref()?, id)))
        .collect();
    for (source, meeting) in imported {
        let id = existing.get(&source).copied();
        if id.is_some_and(|key| book.meetings[&key] == meeting) {
            preview.unchanged += 1;
            continue;
        }
        if !meeting.span.overlaps(bounds) {
            preview.outside += 1;
        }
        preview.changes.push(Change {
            meeting,
            existing: id,
            selected: id.is_none(),
        });
    }
    preview.changes.sort_by_key(|c| c.meeting.span.start);
    Ok(preview)
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\r', "")
        .replace('\n', "\\n")
}

fn line(output: &mut String, text: &str) {
    let mut bytes = 0;
    for ch in text.chars() {
        if bytes + ch.len_utf8() > 75 {
            output.push_str("\r\n ");
            bytes = 1;
        }
        output.push(ch);
        bytes += ch.len_utf8();
    }
    output.push_str("\r\n");
}

fn utc_text(instant: Instant) -> String {
    instant.format("%Y%m%dT%H%M%SZ").to_string()
}

pub fn export(book: &Book, schedule: &Schedule, now: Instant) -> Result<String> {
    let mut out = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Rusty//Agenda//EN\r\nCALSCALE:GREGORIAN\r\n",
    );
    let common = |out: &mut String, id: u64, title: &str| {
        line(
            out,
            &format!("UID:agenda-{}-{id}@rusty-win-tools.local", book.calendar_id),
        );
        line(out, &format!("DTSTAMP:{}", utc_text(now)));
        line(out, &format!("SUMMARY:{}", escape(title)));
    };
    let bounds = book.window.bounds()?;
    let meetings = book
        .meetings
        .iter()
        .filter(|(_, m)| m.span.overlaps(bounds))
        .map(|(&id, m)| (id, &m.title, m.span, m.all_day, "MEETING"));
    let tasks = schedule
        .placed
        .iter()
        .map(|(&id, &span)| (id, &book.tasks[&id].title, span, false, "TASK"));
    for (id, title, span, all_day, category) in meetings.chain(tasks) {
        line(&mut out, "BEGIN:VEVENT");
        common(&mut out, id, title);
        line(&mut out, &format!("CATEGORIES:{category}"));
        for (name, instant) in [("DTSTART", span.start), ("DTEND", span.end)] {
            let date = if all_day {
                format!(
                    "{name};VALUE=DATE:{}",
                    instant.with_timezone(&book.window.zone).format("%Y%m%d")
                )
            } else {
                format!("{name}:{}", utc_text(instant))
            };
            line(&mut out, &date);
        }
        if schedule.conflicts.contains(&id) {
            line(&mut out, "DESCRIPTION:Overlaps another fixed meeting.");
        }
        line(&mut out, "END:VEVENT");
    }
    for (&id, reason) in &schedule.missed {
        let task = &book.tasks[&id];
        line(&mut out, "BEGIN:VTODO");
        common(&mut out, id, &task.title);
        line(&mut out, "STATUS:NEEDS-ACTION");
        line(
            &mut out,
            &format!("DESCRIPTION:{} min. {}", task.minutes, escape(reason)),
        );
        if let Some(due) = task.due {
            line(&mut out, &format!("DUE:{}", utc_text(due)));
        }
        line(&mut out, "END:VTODO");
    }
    line(&mut out, "END:VCALENDAR");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Hours, Priority, Task};
    use chrono::{TimeZone, Utc};

    fn book() -> Book {
        Book::new(
            chrono_tz::America::New_York,
            Utc.with_ymd_and_hms(2027, 3, 12, 12, 0, 0).unwrap(),
        )
    }

    fn calendar(events: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}\r\nEND:VCALENDAR\r\n")
    }

    #[test]
    fn imported_floating_windows_utc_and_all_day_survive_dst_and_reimport() {
        let mut b = book();
        let text = calendar(
            "BEGIN:VEVENT\nUID:a\nSUMMARY:Long\\, plan\n ning\nDTSTART;TZID=Pacific Standard Time:20270312T100000\nDURATION:PT45M\nEND:VEVENT\nBEGIN:VEVENT\nUID:b\nSUMMARY:Off\nDTSTART;VALUE=DATE:20270314\nEND:VEVENT\nBEGIN:VEVENT\nUID:c\nDTSTART:20270315T090000\nDTEND:20270315T140000Z\nEND:VEVENT",
        );
        let preview = parse(&text, &b).unwrap();
        assert_eq!(preview.changes.len(), 3);
        assert_eq!(preview.changes[0].meeting.title, "Long, planning");
        assert_eq!(
            preview.changes[0].meeting.span.start.to_rfc3339(),
            "2027-03-12T18:00:00+00:00"
        );
        assert_eq!(preview.changes[1].meeting.span.minutes(), 23 * 60);
        assert_eq!(preview.changes[2].meeting.span.minutes(), 60);
        preview.apply(&mut b);
        assert_eq!(parse(&text, &b).unwrap().unchanged, 3);
        let mut update = parse(&text.replace("45M", "30M"), &b).unwrap();
        assert!(!update.changes[0].selected);
        update.changes[0].selected = true;
        update.apply(&mut b);
        assert_eq!(b.meetings.len(), 3);
        assert_eq!(b.meetings[&1].span.minutes(), 30);
    }

    #[test]
    fn rrule_keeps_local_time_honors_exceptions_and_limits_dates_to_horizon() {
        let text = calendar(
            "BEGIN:VEVENT\nUID:series\nDTSTART;TZID=America/New_York:20270312T100000\nDURATION:PT1H\nRRULE:FREQ=DAILY\nEXDATE;TZID=America/New_York:20270313T100000\nEND:VEVENT\nBEGIN:VEVENT\nUID:series\nRECURRENCE-ID;TZID=America/New_York:20270315T100000\nSTATUS:CANCELLED\nEND:VEVENT",
        );
        let preview = parse(&text, &book()).unwrap();
        assert_eq!(preview.changes.len(), 5, "{:?}", preview.warnings);
        assert_eq!(
            utc_text(preview.changes[0].meeting.span.start),
            "20270312T150000Z"
        );
        assert_eq!(
            utc_text(preview.changes[1].meeting.span.start),
            "20270314T140000Z"
        );
    }

    #[test]
    fn invalid_events_are_reported_not_interpreted_as_local_time() {
        assert!(parse("not a calendar", &book()).is_err());
        let text = calendar(
            "BEGIN:VEVENT\nUID:bad\nDTSTART;TZID=Unknown/Somewhere:20270314T013000\nDURATION:PT1H\nEND:VEVENT\nBEGIN:VEVENT\nDTSTART:20270314T023000\nDURATION:PT10M\nEND:VEVENT\nBEGIN:VEVENT\nDTSTART:20270314T130000Z\nDURATION:PT0M\nEND:VEVENT",
        );
        let p = parse(&text, &book()).unwrap();
        assert_eq!(p.warnings.len(), 3);
        assert!(p.changes.is_empty());
        assert!(duration("P1DT2H3M4S").unwrap() == TimeDelta::seconds(93784));
        assert!(duration("PT999999999999999999999H").is_err());
    }

    #[test]
    fn export_round_trips_escaped_unicode_and_preserves_unplaced_todos() {
        let mut b = book();
        let name = "Café; R&D, \\ ".repeat(8).trim().to_owned();
        for minutes in [30, 1000] {
            let id = b.id();
            b.tasks.insert(
                id,
                Task {
                    title: name.clone(),
                    priority: Priority::Normal,
                    ready: None,
                    due: None,
                    hours: Hours {
                        open: 0,
                        close: 1440,
                        weekdays: [true; 7],
                    },
                    done: false,
                    minutes,
                },
            );
        }
        let s = b.schedule().unwrap();
        let ics = export(&b, &s, s.placed[&1].start).unwrap();
        assert!(ics.lines().all(|l| l.len() <= 75));
        assert!(ics.contains("BEGIN:VTODO\r\n"));
        let preview = parse(&ics, &book()).unwrap();
        assert_eq!(preview.changes[0].meeting.title, name);
        assert_eq!(preview.changes[0].meeting.span, s.placed[&1]);
    }
}
