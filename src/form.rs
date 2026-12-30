use crate::plan::{
    Book, Hours, Instant, Meeting, Priority, Source, Span, Task, WEEK, Window, ceil_minute, clock,
    display, local, parse_clock, parse_wall, wall_at,
};
use anyhow::{Context as _, Result};
use chrono::{NaiveDate, TimeDelta, Utc};
use chrono_tz::Tz;
use pulse_ui::{self as p, Palette, egui::*};

fn field(ui: &mut Ui, name: &str, value: &mut String, hint: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.add_sized([122., p::CONTROL], Label::new(name).halign(Align::Min));
        ui.add(
            TextEdit::singleline(value)
                .desired_width((ui.available_width() - 16.).max(150.))
                .char_limit(200)
                .hint_text(hint),
        );
    });
}

struct HoursForm {
    open: String,
    close: String,
    weekdays: [bool; 7],
}

impl HoursForm {
    fn new(hours: Hours) -> Self {
        Self {
            open: clock(hours.open),
            close: clock(hours.close),
            weekdays: hours.weekdays,
        }
    }

    fn value(&self) -> Result<Hours> {
        let hours = Hours {
            open: parse_clock(&self.open)?,
            close: parse_clock(&self.close)?,
            weekdays: self.weekdays,
        };
        hours.validate()?;
        Ok(hours)
    }

    fn show(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("From");
            ui.add(TextEdit::singleline(&mut self.open).desired_width(68.));
            ui.label("to");
            ui.add(TextEdit::singleline(&mut self.close).desired_width(68.));
            if ui.button("Weekdays").clicked() {
                self.weekdays = [true, true, true, true, true, false, false];
            }
            if ui.button("Every day").clicked() {
                self.weekdays.fill(true);
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (name, on) in WEEK.iter().zip(&mut self.weekdays) {
                ui.toggle_value(on, *name);
            }
        });
    }
}

pub struct WindowForm {
    zone: String,
    from: String,
    days: u16,
    hours: HoursForm,
}

impl WindowForm {
    pub fn new(window: &Window) -> Self {
        Self {
            zone: window.zone.to_string(),
            from: window.from.format("%Y-%m-%d %H:%M").to_string(),
            days: window.days,
            hours: HoursForm::new(window.hours),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, t: Palette, book: &Book) -> Result<Window> {
        let locked = !book.meetings.is_empty() || !book.tasks.is_empty();
        p::panel(ui, t, |ui| {
            ui.label(p::section("Planning range"));
            if locked {
                self.zone = book.window.zone.to_string();
                ui.label(format!("{} • zone fixed while records exist", self.zone));
            } else {
                field(ui, "Time zone", &mut self.zone, "America/New_York");
                ui.label(p::small(t, "Use an IANA zone such as America/Chicago or Europe/Paris before adding records."));
            }
            field(ui, "Plan from", &mut self.from, "YYYY-MM-DD HH:MM");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Use current time").clicked()
                    && let Ok(zone) = self.zone.trim().parse::<Tz>()
                {
                    self.from = display(ceil_minute(Utc::now()), zone);
                }
                ui.add(
                    DragValue::new(&mut self.days)
                        .range(1..=31)
                        .suffix(" calendar days"),
                );
            });
            ui.label(p::small(t, "This time is a fixed starting point, not a moving clock. Earlier meetings still appear on day one."));
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section("Available hours"));
            self.hours.show(ui);
            ui.label(p::small(t, "HH:MM • same-day work period. Individual task windows narrow these hours. Meetings always block time."));
        });
        let window = Window {
            zone: self
                .zone
                .trim()
                .parse()
                .context("Enter an exact IANA time zone name.")?,
            from: parse_wall(&self.from)?,
            days: self.days,
            hours: self.hours.value()?,
        };
        window.validate()?;
        Ok(window)
    }
}

enum Details {
    Task {
        minutes: u16,
        priority: Priority,
        ready: String,
        due: String,
        hours: HoursForm,
        done: bool,
    },
    Meeting {
        start: String,
        end: String,
        all_day: bool,
        source: Option<Source>,
    },
}

pub struct Editor {
    id: Option<u64>,
    title: String,
    details: Details,
    deleting: bool,
    error: Option<String>,
}

pub enum Outcome {
    Keep,
    Cancel,
    Save(Book),
}

fn optional(text: &str, zone: Tz) -> Result<Option<Instant>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(local(zone, parse_wall(text)?)?))
}

fn date_text(at: Instant, zone: Tz, all_day: bool) -> String {
    if all_day {
        at.with_timezone(&zone).date_naive().to_string()
    } else {
        display(at, zone)
    }
}

impl Editor {
    pub fn task(id: Option<u64>, book: &Book) -> Self {
        let task = id.map(|id| &book.tasks[&id]);
        let text = |value: Option<Instant>| {
            value
                .map(|d| display(d, book.window.zone))
                .unwrap_or_default()
        };
        Self {
            id,
            title: task.map(|t| t.title.clone()).unwrap_or_default(),
            details: Details::Task {
                minutes: task.map_or(45, |t| t.minutes),
                priority: task.map_or(Priority::Normal, |t| t.priority),
                ready: text(task.and_then(|t| t.ready)),
                due: text(task.and_then(|t| t.due)),
                hours: HoursForm::new(task.map_or(
                    Hours {
                        open: 0,
                        close: 1440,
                        weekdays: [true; 7],
                    },
                    |t| t.hours,
                )),
                done: task.is_some_and(|t| t.done),
            },
            deleting: false,
            error: None,
        }
    }

    pub fn meeting(id: Option<u64>, book: &Book, date: NaiveDate) -> Self {
        let meeting = id.map(|id| &book.meetings[&id]);
        let zone = book.window.zone;
        let wall = wall_at(date, book.window.hours.open).max(book.window.from);
        let at = zone_time_or_midday(zone, date, wall);
        let all_day = meeting.is_some_and(|m| m.all_day);
        Self {
            id,
            title: meeting.map(|m| m.title.clone()).unwrap_or_default(),
            details: Details::Meeting {
                start: date_text(meeting.map_or(at, |m| m.span.start), zone, all_day),
                end: date_text(
                    meeting.map_or(at + TimeDelta::minutes(30), |m| m.span.end),
                    zone,
                    all_day,
                ),
                all_day,
                source: meeting.and_then(|m| m.source.clone()),
            },
            deleting: false,
            error: None,
        }
    }

    fn apply(&self, current: &Book) -> Result<Book> {
        let mut book = current.clone();
        let id = self.id.unwrap_or_else(|| book.id());
        let zone = book.window.zone;
        let title = self.title.trim().to_string();
        match &self.details {
            Details::Task {
                minutes,
                priority,
                ready,
                due,
                hours,
                done,
            } => {
                let task = Task {
                    title,
                    minutes: *minutes,
                    priority: *priority,
                    ready: optional(ready, zone)?,
                    due: optional(due, zone)?,
                    hours: hours.value()?,
                    done: *done,
                };
                task.validate()?;
                book.tasks.insert(id, task);
            }
            Details::Meeting {
                start,
                end,
                all_day,
                source,
            } => {
                let original = current.meetings.get(&id);
                let parse = |text: &str, old: Option<Instant>| -> Result<Instant> {
                    if let Some(old) = old
                        && date_text(old, zone, *all_day) == text
                        && original.is_some_and(|m| m.all_day == *all_day)
                    {
                        return Ok(old);
                    }
                    let wall = if *all_day {
                        parse_wall(&format!("{} 00:00", text.trim()))?
                    } else {
                        parse_wall(text)?
                    };
                    local(zone, wall)
                };
                let span = Span {
                    start: parse(start, original.map(|m| m.span.start))?,
                    end: parse(end, original.map(|m| m.span.end))?,
                };
                let meeting = Meeting {
                    title,
                    span,
                    all_day: *all_day,
                    source: source.clone(),
                };
                meeting.validate()?;
                book.meetings.insert(id, meeting);
            }
        }
        Ok(book)
    }

    fn fields(&mut self, ui: &mut Ui, t: Palette, zone: Tz) {
        field(ui, "Title", &mut self.title, "Short description");
        match &mut self.details {
            Details::Task {
                minutes,
                priority,
                ready,
                due,
                hours,
                done,
            } => {
                ui.horizontal_wrapped(|ui| {
                    ui.add(DragValue::new(minutes).range(1..=1440).suffix(" min"));
                    ComboBox::from_id_salt("priority")
                        .selected_text(format!("{priority:?}"))
                        .width(98.)
                        .show_ui(ui, |ui| {
                            for p in [Priority::High, Priority::Normal, Priority::Low] {
                                ui.selectable_value(priority, p, format!("{p:?}"));
                            }
                        });
                    ui.checkbox(done, "Completed");
                });
                ui.label(p::small(
                    t,
                    format!("Optional limits in {zone} • YYYY-MM-DD HH:MM"),
                ));
                field(ui, "Not before", ready, "Any start");
                field(ui, "Deadline", due, "Must finish by…");
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Only this start")
                        .on_hover_text("Set the deadline to the entered start plus task duration.")
                        .clicked()
                    {
                        match optional(ready, zone) {
                            Ok(Some(at)) => {
                                *due = display(at + TimeDelta::minutes((*minutes).into()), zone)
                            }
                            _ => self.error = Some("Set a valid Not before time first.".into()),
                        }
                    }
                    if ui.button("Clear limits").clicked() {
                        ready.clear();
                        due.clear();
                    }
                });
                ui.label(p::small(
                    t,
                    "Task window • intersected with available hours",
                ));
                hours.show(ui);
            }
            Details::Meeting {
                start,
                end,
                all_day,
                source,
            } => {
                if ui.checkbox(all_day, "All day").changed() {
                    if *all_day {
                        if let Ok(wall) = parse_wall(start) {
                            *start = wall.date().to_string();
                            *end = wall.date().succ_opt().unwrap().to_string();
                        }
                    } else {
                        start.push_str(" 09:00");
                        end.push_str(" 09:00");
                    }
                }
                let hint = if *all_day {
                    "YYYY-MM-DD"
                } else {
                    "YYYY-MM-DD HH:MM"
                };
                ui.label(p::small(t, format!("{zone} • {hint}")));
                field(ui, "Starts", start, hint);
                field(
                    ui,
                    if *all_day {
                        "Until (exclusive)"
                    } else {
                        "Ends"
                    },
                    end,
                    hint,
                );
                if *all_day {
                    ui.label(p::small(
                        t,
                        "For a single day, enter the following date as the exclusive end.",
                    ));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for m in [15, 30, 45, 60, 90] {
                            if ui.button(format!("{m} min")).clicked()
                                && let Ok(Some(at)) = optional(start, zone)
                            {
                                *end = display(at + TimeDelta::minutes(m), zone);
                            }
                        }
                    });
                }
                if source.is_some() {
                    ui.label(p::small(t,"Imported occurrence. Changes are local and do not alter the original calendar."));
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &Context, t: Palette, book: &Book) -> Outcome {
        let mut outcome = Outcome::Keep;
        let modal = Modal::new("record".into())
            .frame(p::card(t))
            .show(ctx, |ui| {
                ui.set_width(535.);
                let action = if self.id.is_some() { "Edit" } else { "New" };
                let kind = match self.details {
                    Details::Task { .. } => "task",
                    Details::Meeting { .. } => "fixed meeting",
                };
                ui.label(p::section(format!("{action} {kind}")));
                if self.deleting {
                    ui.add(
                        Label::new(format!(
                            "Remove “{}” and reflow the plan? This cannot be undone.",
                            self.title
                        ))
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Keep record").clicked() {
                            self.deleting = false;
                        }
                        if ui.button("Confirm removal").clicked()
                            && let Some(id) = self.id
                        {
                            let mut new = book.clone();
                            new.tasks.remove(&id);
                            new.meetings.remove(&id);
                            outcome = Outcome::Save(new);
                        }
                    });
                    return;
                }
                ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() - 170.)
                    .show(ui, |ui| {
                        self.fields(ui, t, book.window.zone);
                    });
                if let Some(error) = &self.error {
                    ui.colored_label(t.danger, error);
                }
                ui.horizontal(|ui| {
                    if p::primary(ui, t, "Save & reflow").clicked()
                        || ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter))
                    {
                        match self.apply(book) {
                            Ok(next) => outcome = Outcome::Save(next),
                            Err(e) => self.error = Some(e.to_string()),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        outcome = Outcome::Cancel;
                    }
                    if self.id.is_some() && ui.button("Remove…").clicked() {
                        self.deleting = true;
                    }
                });
            });
        if modal.should_close() {
            Outcome::Cancel
        } else {
            outcome
        }
    }
}

fn zone_time_or_midday(zone: Tz, day: NaiveDate, wall: chrono::NaiveDateTime) -> Instant {
    local(zone, wall)
        .or_else(|_| local(zone, wall_at(day, 720)))
        .unwrap_or_else(|_| wall.and_utc())
}
