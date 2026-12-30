use crate::{
    calendar::{self, Preview},
    form::{Editor, Outcome, WindowForm},
    plan::{Book, Day, Schedule, Span, display},
};
use anyhow::{Result, anyhow};
use chrono::Utc;
use chrono_tz::Tz;
use pulse_ui::{self as p, Latest, Palette, Shell, eframe, egui::*};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

const FILE: &str = "agenda.json";
const NAV: &[(&str, &str)] = &[
    ("\u{e787}", "Schedule"),
    ("\u{e73a}", "Tasks"),
    ("\u{e716}", "Meetings"),
    ("\u{e823}", "Hours & dates"),
    ("\u{e72d}", "Export"),
];

fn load(path: &Path) -> Result<(Book, Schedule)> {
    let book = match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let zone = iana_time_zone::get_timezone()
                .ok()
                .and_then(|z| z.parse().ok())
                .unwrap_or(Tz::UTC);
            Book::new(zone, Utc::now())
        }
        Err(e) => return Err(e.into()),
    };
    let schedule = book.schedule()?;
    Ok((book, schedule))
}

#[derive(PartialEq, Clone, Copy)]
enum Filter {
    Open,
    Missed,
    Done,
    All,
}

struct Saving {
    range_changed: bool,
    reply: Arc<Latest<Result<(Book, Schedule)>>>,
}

pub struct Agenda {
    shell: Shell,
    book: Book,
    schedule: Schedule,
    settings: WindowForm,
    displaced: BTreeSet<u64>,
    page: usize,
    day: usize,
    filter: Filter,
    conflict_only: bool,
    query: String,
    meeting_query: String,
    editor: Option<Editor>,
    saving: Option<Saving>,
    reading: Option<Arc<Latest<Result<Preview>>>>,
    preview: Option<Preview>,
    writing: Option<Arc<Latest<Result<()>>>>,
    fatal: Option<String>,
}

impl Agenda {
    pub fn new(_: &eframe::CreationContext<'_>, shell: Shell) -> Self {
        let data = load(&shell.dir.join(FILE));
        let fatal = data.as_ref().err().map(ToString::to_string);
        let (book, schedule) =
            data.unwrap_or_else(|_| (Book::new(Tz::UTC, Utc::now()), Schedule::default()));
        let settings = WindowForm::new(&book.window);
        Self {
            shell,
            book,
            schedule,
            settings,
            displaced: BTreeSet::new(),
            page: 0,
            day: 0,
            filter: Filter::Open,
            conflict_only: false,
            query: String::new(),
            meeting_query: String::new(),
            editor: None,
            saving: None,
            reading: None,
            preview: None,
            writing: None,
            fatal,
        }
    }

    fn commit(&mut self, ctx: &Context, book: Book, range_changed: bool) {
        let reply = Latest::new(ctx);
        let send = reply.clone();
        let path = self.shell.dir.join(FILE);
        thread::spawn(move || {
            let save = || -> Result<(Book, Schedule)> {
                let schedule = book.schedule()?;
                p::save(&path, serde_json::to_vec(&book)?)?;
                Ok((book, schedule))
            };
            send.post(save());
        });
        self.saving = Some(Saving {
            range_changed,
            reply,
        });
    }

    fn finish_commit(&mut self) {
        let Some(job) = &self.saving else { return };
        let Some(result) = job.reply.take() else {
            return;
        };
        let range_changed = job.range_changed;
        self.saving = None;
        match result {
            Ok((book, next)) => {
                self.displaced = next.displaced(&self.schedule);
                let moved = next
                    .placed
                    .iter()
                    .filter(|(id, span)| {
                        self.schedule.placed.get(id).is_some_and(|old| old != *span)
                    })
                    .count();
                self.schedule = next;
                self.book = book;
                self.editor = None;
                self.preview = None;
                if range_changed {
                    self.settings = WindowForm::new(&self.book.window);
                    self.day = 0;
                    self.page = 0;
                }
                self.shell.notice(format!(
                    "Saved • {moved} moved • {} no longer fit",
                    self.displaced.len()
                ));
            }
            Err(e) => {
                self.shell.notice(format!("Changes not applied: {e}"));
            }
        }
    }

    fn add_task(&mut self) {
        self.editor = Some(Editor::task(None, &self.book));
    }

    fn add_meeting(&mut self) {
        self.editor = Some(Editor::meeting(
            None,
            &self.book,
            self.schedule.days[self.day].date,
        ));
    }

    fn import(&mut self, ctx: &Context, path: Option<PathBuf>) {
        let Some(path) = path.or_else(|| {
            rfd::FileDialog::new()
                .add_filter("iCalendar", &["ics"])
                .pick_file()
        }) else {
            return;
        };
        let book = self.book.clone();
        let response = Latest::new(ctx);
        let sender = response.clone();
        thread::spawn(move || {
            let parsed = std::panic::catch_unwind(|| calendar::read(&path, &book))
                .unwrap_or_else(|_| Err(anyhow!("The calendar could not be parsed.")));
            sender.post(parsed);
        });
        self.reading = Some(response);
    }

    fn receive(&mut self) {
        if let Some(job) = &self.reading
            && let Some(answer) = job.take()
        {
            self.reading = None;
            match answer {
                Ok(preview) => self.preview = Some(preview),
                Err(e) => self.shell.notice(format!("No records changed. {e:#}")),
            }
        }
        if let Some(job) = &self.writing
            && let Some(answer) = job.take()
        {
            self.writing = None;
            self.shell.notice(match answer {
                Ok(()) => "Calendar exported.".to_owned(),
                Err(e) => format!("Could not export. Choose a new filename. {e}"),
            });
        }
    }

    fn calendar(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Schedule", |ui| {
            if p::primary(ui, t, "New task").clicked() {
                self.add_task();
            }
            if ui.button("Meeting").clicked() {
                self.add_meeting();
            }
            if ui.button("Import .ics").clicked() {
                self.import(ui.ctx(), None);
            }
        });
        let w = &self.book.window;
        let zone = w.zone;
        ui.horizontal_wrapped(|ui| {
            ui.label(p::small(
                t,
                format!(
                    "{} through {}  •  {}",
                    w.from.format("%Y-%m-%d %H:%M"),
                    w.last(),
                    zone
                ),
            ));
            if ui.small_button("Change range").clicked() {
                self.page = 3;
            }
        });
        ui.horizontal_wrapped(|ui| {
            p::badge(ui, t, &format!("{} scheduled", self.schedule.placed.len()));
            let missed = self.schedule.missed.len();
            if missed > 0
                && ui
                    .button(RichText::new(format!("{missed} cannot fit")).color(t.warning))
                    .clicked()
            {
                self.filter = Filter::Missed;
                self.query.clear();
                self.page = 1;
            }
            let conflicts = self.schedule.conflicts.len();
            if conflicts > 0
                && ui
                    .button(
                        RichText::new(format!("{conflicts} overlapping meetings")).color(t.danger),
                    )
                    .clicked()
            {
                self.conflict_only = true;
                self.meeting_query.clear();
                self.page = 2;
            }
            if !self.displaced.is_empty() {
                ui.colored_label(
                    t.warning,
                    format!("{} displaced by last edit", self.displaced.len()),
                );
            }
        });
        for warning in &self.schedule.warnings {
            ui.colored_label(t.warning, warning);
        }
        p::panel(ui, t, |ui| {
            ui.horizontal_wrapped(|ui| {
                if p::glyph_button(ui, "\u{e76b}", "Previous day").clicked() {
                    self.day = self.day.saturating_sub(1);
                }
                ComboBox::from_id_salt("day")
                    .width(206.)
                    .selected_text(
                        self.schedule.days[self.day]
                            .date
                            .format("%A, %b %d")
                            .to_string(),
                    )
                    .show_ui(ui, |ui| {
                        for (i, d) in self.schedule.days.iter().enumerate() {
                            ui.selectable_value(
                                &mut self.day,
                                i,
                                format!(
                                    "{}  •  {} blocks",
                                    d.date.format("%a %b %d"),
                                    d.blocks.len()
                                ),
                            );
                        }
                    });
                if p::glyph_button(ui, "\u{e76c}", "Next day").clicked() {
                    self.day = (self.day + 1).min(self.schedule.days.len() - 1);
                }
                let day = &self.schedule.days[self.day];
                let free: i64 = day.free.iter().map(|s| s.minutes()).sum();
                if day.work.is_some() {
                    ui.label(format!("{free} min free"));
                } else {
                    ui.label("No work hours");
                }
            });
            let day = &self.schedule.days[self.day];
            timeline(ui, t, day, zone, &self.schedule.conflicts);
            ui.horizontal_wrapped(|ui| {
                for (color, label) in [
                    (t.series[2], "Meetings"),
                    (t.accent, "Tasks"),
                    (t.danger, "Conflicts"),
                ] {
                    ui.colored_label(color, label);
                }
                ui.label(p::small(t, "Select a block to edit"));
            });
        });
        let day = &self.schedule.days[self.day];
        if day.blocks.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e787}",
                "No blocks on this day",
                "Add a task or a fixed meeting, or drop an .ics calendar here. Tasks move around meetings when you edit them.",
            );
        } else {
            for block in &day.blocks {
                let (title, kind, highlighted) = if block.fixed {
                    let m = &self.book.meetings[&block.id];
                    let conflict = self.schedule.conflicts.contains(&block.id);
                    let kind = if conflict {
                        "OVERLAP"
                    } else if m.all_day {
                        "All day"
                    } else {
                        "Fixed"
                    };
                    (&m.title, kind.to_owned(), false)
                } else {
                    let task = &self.book.tasks[&block.id];
                    (&task.title, format!("{:?} task", task.priority), true)
                };
                let label = format!(
                    "{}   •   {kind}   •   {} min",
                    block.span.label(zone),
                    block.span.minutes()
                );
                if p::item(ui, t, title, &label, highlighted)
                    .on_hover_text("Edit block")
                    .clicked()
                {
                    self.editor = Some(if block.fixed {
                        Editor::meeting(Some(block.id), &self.book, day.date)
                    } else {
                        Editor::task(Some(block.id), &self.book)
                    });
                }
            }
        }
        if !self.schedule.missed.is_empty() {
            ui.label(p::section("Not scheduled"));
            for (&id, reason) in self.schedule.missed.iter().take(5) {
                let name = &self.book.tasks[&id].title;
                if p::item(ui, t, name, reason, false).clicked() {
                    self.editor = Some(Editor::task(Some(id), &self.book));
                }
            }
            if ui.button("Review all unplaced tasks").clicked() {
                self.query.clear();
                self.filter = Filter::Missed;
                self.page = 1;
            }
        }
    }

    fn tasks(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Tasks", |ui| {
            if p::primary(ui, t, "New task").clicked() {
                self.add_task();
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [
                (Filter::Open, "Open"),
                (Filter::Missed, "Cannot fit"),
                (Filter::Done, "Completed"),
                (Filter::All, "All"),
            ] {
                ui.selectable_value(&mut self.filter, value, label);
            }
        });
        p::filter_bar(
            ui,
            t,
            &mut self.query,
            "Search tasks",
            &format!("{} total", self.book.tasks.len()),
        );
        ui.label(p::small(t,"Select a task to edit or mark complete. Priority first, then earliest deadline. Tasks are placed as one block."));
        let mut filter = p::TextFilter::new(&self.query);
        let zone = self.book.window.zone;
        let mut any = false;
        for (&id, task) in &self.book.tasks {
            let show = match self.filter {
                Filter::Open => !task.done,
                Filter::Done => task.done,
                Filter::Missed => self.schedule.missed.contains_key(&id),
                Filter::All => true,
            };
            if !show || !filter.matches(&task.title) {
                continue;
            }
            any = true;
            let due = task
                .due
                .map(|at| format!("  •  due {}", display(at, zone)))
                .unwrap_or_default();
            let tag = if self.displaced.contains(&id) {
                "No longer fits  •  "
            } else {
                ""
            };
            let status = if task.done {
                "Completed".into()
            } else if let Some(block) = self.schedule.placed.get(&id) {
                block.label(zone)
            } else {
                self.schedule.missed[&id].clone()
            };
            let title = format!(
                "{tag}{}   •   {:?}   {} min{due}",
                task.title, task.priority, task.minutes
            );
            if p::item(
                ui,
                t,
                &title,
                &status,
                self.schedule.missed.contains_key(&id),
            )
            .on_hover_text(format!("{title}\n{status}"))
            .clicked()
            {
                self.editor = Some(Editor::task(Some(id), &self.book));
            }
        }
        if !any {
            p::empty(
                ui,
                t,
                "\u{e73a}",
                "No matching tasks",
                "Create a task or change the filters. Set optional daily limits and a deadline to narrow placement.",
            );
        }
    }

    fn meetings(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::header(ui, "Meetings", |ui| {
            if p::primary(ui, t, "New meeting").clicked() {
                self.add_meeting();
            }
            if ui.button("Import .ics").clicked() {
                self.import(ui.ctx(), None);
            }
        });
        p::filter_bar(
            ui,
            t,
            &mut self.meeting_query,
            "Search titles or YYYY-MM-DD",
            &format!("{} total", self.book.meetings.len()),
        );
        ui.checkbox(&mut self.conflict_only, "Only overlapping meetings");
        ui.label(p::small(
            t,
            format!(
                "All dates in {} • select a meeting to edit it. Meetings never move automatically.",
                self.book.window.zone
            ),
        ));
        let mut filter = p::TextFilter::new(&self.meeting_query);
        let bounds = self.book.window.bounds().unwrap();
        let mut items: Vec<_> = self
            .book
            .meetings
            .iter()
            .filter(|(id, m)| {
                (!self.conflict_only || self.schedule.conflicts.contains(id))
                    && (filter.matches(&m.title)
                        || filter.matches(&m.span.label(self.book.window.zone)))
            })
            .collect();
        items.sort_by_key(|(_, m)| m.span.start);
        if items.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e716}",
                "No matching meetings",
                "Add a meeting or drop an .ics file to preview fixed calendar times.",
            );
            return;
        }
        ScrollArea::vertical()
            .id_salt("meetings")
            .show_rows(ui, 62., items.len(), |ui, range| {
                for i in range {
                    let (&id, m) = items[i];
                    let conflict = self.schedule.conflicts.contains(&id);
                    let mut info = m.span.label(self.book.window.zone);
                    if conflict {
                        info.push_str("  •  OVERLAP");
                    }
                    if m.all_day {
                        info.push_str("  •  All day");
                    }
                    if m.source.is_some() {
                        info.push_str("  •  ICS");
                    }
                    if !m.span.overlaps(bounds) {
                        info.push_str("  •  Outside range");
                    }
                    if p::item(ui, t, &m.title, &info, conflict)
                        .on_hover_text(&info)
                        .clicked()
                    {
                        self.editor = Some(Editor::meeting(
                            Some(id),
                            &self.book,
                            self.schedule.days[self.day].date,
                        ));
                    }
                }
            });
    }

    fn window(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ui.heading("Hours & dates");
        let candidate = self.settings.show(ui, t, &self.book);
        if let Err(e) = &candidate {
            ui.colored_label(t.warning, e.to_string());
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled_ui(candidate.is_ok(), |ui| {
                    p::primary(ui, t, "Apply & reflow").clicked()
                })
                .inner
                && let Ok(window) = candidate
            {
                let mut next = self.book.clone();
                next.window = window;
                self.commit(ui.ctx(), next, true);
            }
            if ui.button("Revert").clicked() {
                self.settings = WindowForm::new(&self.book.window);
            }
        });
        ui.label(p::small(t, "When changing the range, import your calendar again for recurring dates not included in the previous preview."));
    }

    fn export(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let w = &self.book.window;
        let bounds = w.bounds().unwrap();
        let count = self
            .book
            .meetings
            .values()
            .filter(|m| m.span.overlaps(bounds))
            .count();
        p::header(ui, "Export calendar", |ui| {
            if self.writing.is_some() {
                ui.spinner();
            } else if p::primary(ui, t, "Save .ics").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("iCalendar", &["ics"])
                    .set_file_name(format!("agenda-{}.ics", w.from.date()))
                    .save_file()
            {
                let reply = Latest::new(ui.ctx());
                let sender = reply.clone();
                let snapshot = self.book.clone();
                thread::spawn(move || {
                    let save = || -> Result<()> {
                        anyhow::ensure!(
                            path.extension()
                                .is_some_and(|s| s.eq_ignore_ascii_case("ics")),
                            "Choose an .ics filename."
                        );
                        let text = calendar::export(&snapshot, &snapshot.schedule()?, Utc::now())?;
                        let mut f = File::create_new(path)?;
                        f.write_all(text.as_bytes())?;
                        f.sync_all()?;
                        Ok(())
                    };
                    sender.post(save());
                });
                self.writing = Some(reply);
            }
        });
        p::panel(ui, t, |ui| {
            ui.label(p::section(format!(
                "{} through {}",
                w.from.date(),
                w.last()
            )));
            ui.label(format!(
                "{count} fixed meetings  •  {} scheduled tasks  •  {} unplaced to-dos",
                self.schedule.placed.len(),
                self.schedule.missed.len()
            ));
            ui.label(p::small(t,"Full fixed meetings overlapping this range and scheduled tasks become events. Unplaced tasks are exported as VTODO, which some calendars hide. Completed tasks are omitted. Save to a new file."));
        });
        let mut shown = BTreeSet::new();
        for day in &self.schedule.days {
            for block in &day.blocks {
                if !shown.insert(block.id) {
                    continue;
                }
                let name = if block.fixed {
                    &self.book.meetings[&block.id].title
                } else {
                    &self.book.tasks[&block.id].title
                };
                let flag = if self.schedule.conflicts.contains(&block.id) {
                    "Overlap • "
                } else {
                    ""
                };
                ui.label(format!("{flag}{}   {name}", block.span.label(w.zone)));
            }
        }
        for (&id, reason) in &self.schedule.missed {
            ui.colored_label(
                t.warning,
                format!("To-do • {}  —  {reason}", self.book.tasks[&id].title),
            );
        }
    }

    fn dialogs(&mut self, ctx: &Context) {
        let t = self.shell.t;
        if self.reading.is_some() || self.saving.is_some() {
            Modal::new("reading".into())
                .frame(p::card(t))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if self.saving.is_some() {
                            "Reflowing and saving…"
                        } else {
                            "Reading calendar and checking occurrences…"
                        });
                    });
                });
            return;
        }
        if let Some(editor) = &mut self.editor {
            match editor.show(ctx, t, &self.book) {
                Outcome::Keep => {}
                Outcome::Cancel => self.editor = None,
                Outcome::Save(book) => {
                    self.commit(ctx, book, false);
                }
            }
        }
        let Some(preview) = &mut self.preview else {
            return;
        };
        let mut apply = false;
        let modal = Modal::new("preview".into()).frame(p::card(t)).show(ctx,|ui| {
            ui.set_width(610.);
            ui.label(p::section("Review calendar import"));
            ui.label(format!("{} changes • {} unchanged • {} ignored • {} outside plan • {} errors",
                preview.changes.len(),preview.unchanged,preview.ignored,preview.outside,preview.warnings.len()));
            ui.label(p::small(t,"One-off events on all dates; series only in this range. Cancelled and transparent items are ignored, not deleted. Updates replace local edits only when checked."));
            if !preview.warnings.is_empty() {
                CollapsingHeader::new("Show skipped event errors").show(ui,|ui| {
                    ScrollArea::vertical().id_salt("warnings").max_height(80.).show(ui,|ui| {
                        for msg in &preview.warnings { ui.colored_label(t.warning,msg); }
                    });
                });
            }
            ui.horizontal(|ui| {
                for (label,checked) in [("New only",Some(false)),("Select all",Some(true)),("Clear",None)] {
                    if ui.small_button(label).clicked() {
                        for change in &mut preview.changes {
                            change.selected = checked.is_some_and(|all| all || change.existing.is_none());
                        }
                    }
                }
            });
            ScrollArea::vertical().id_salt("import-list").max_height((ctx.content_rect().height()-410.).max(95.))
                .show_rows(ui,p::CONTROL,preview.changes.len(),|ui,range| {
                for i in range {
                    let change = &mut preview.changes[i];
                    let m = &change.meeting;
                    let action = if change.existing.is_some() {"UPDATE"} else {"New"};
                    let label = format!("{action}  •  {}   {}",m.span.label(self.book.window.zone),m.title);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut change.selected,"");
                        if ui.add(Label::new(&label).truncate().sense(Sense::click())).on_hover_text(&label).clicked() {
                            change.selected = !change.selected;
                        }
                    });
                }
            });
            let selected = preview.changes.iter().filter(|c|c.selected).count();
            ui.horizontal(|ui| {
                if selected > 0 && p::primary(ui,t,&format!("Apply {selected} & reflow")).clicked() { apply = true; }
                ui.button("Cancel").clicked()
            }).inner
        });
        if apply {
            let mut book = self.book.clone();
            preview.apply(&mut book);
            self.commit(ctx, book, false);
        } else if modal.inner || modal.should_close() {
            self.preview = None;
        }
    }
}

fn timeline(ui: &mut Ui, t: Palette, day: &Day, zone: Tz, conflicts: &BTreeSet<u64>) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
    let length = (day.bounds.end - day.bounds.start).num_seconds().max(1) as f32;
    let draw = |span: Span, color: Color32| {
        let x = |dt: crate::plan::Instant| {
            r.left()
                + r.width() * ((dt - day.bounds.start).num_seconds() as f32 / length).clamp(0., 1.)
        };
        let left = x(span.start);
        let right = x(span.end).max(left + 1.).min(r.right());
        ui.painter()
            .rect_filled(Rect::from_x_y_ranges(left..=right, r.y_range()), 3, color);
    };
    draw(day.bounds, t.surface);
    if let Some(work) = day.work {
        draw(work, t.line);
    }
    for block in &day.blocks {
        let color = if conflicts.contains(&block.id) {
            t.danger
        } else if block.fixed {
            t.series[2]
        } else {
            t.accent
        };
        draw(block.span, color);
    }
    if let Some(at) = response.hover_pos() {
        let instant = day.bounds.start
            + chrono::TimeDelta::seconds(((at.x - r.left()) / r.width() * length) as i64);
        response.on_hover_text(display(instant, zone));
    }
}

impl eframe::App for Agenda {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.finish_commit();
        self.receive();
        if (self.saving.is_some() || self.writing.is_some())
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.shell
                .notice("Saving. Close Agenda again when it finishes.");
        }
        self.shell.nav(
            ctx,
            &mut self.page,
            NAV,
            "Ctrl+N  New task\nCtrl+M  Meeting\nCtrl+I  Import ICS\nCtrl+E  Export",
        );
        let t = self.shell.t;
        let locked = self.fatal.is_some()
            || self.editor.is_some()
            || self.saving.is_some()
            || self.preview.is_some()
            || self.reading.is_some();
        if !locked {
            let dropped = p::dropped(ctx);
            if !dropped.is_empty() {
                if dropped.len() == 1 {
                    self.import(ctx, dropped.into_iter().next());
                } else {
                    self.shell.notice("Drop one .ics file at a time.");
                }
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::N)) {
                self.add_task();
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::M)) {
                self.add_meeting();
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::I)) {
                self.import(ctx, None);
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
                self.page = 4;
            }
        }
        p::body(t).show(ctx, |ui| {
            if let Some(e) = &self.fatal {
                p::empty(
                    ui,
                    t,
                    "\u{e7ba}",
                    "Could not load Agenda",
                    &format!(
                        "{e}\nNo records have been changed. Repair or move {} and restart.",
                        self.shell.dir.join(FILE).display()
                    ),
                );
                return;
            }
            if self.page == 2 {
                self.meetings(ui);
            } else {
                ScrollArea::vertical()
                    .id_salt(self.page)
                    .auto_shrink([false; 2])
                    .show(ui, |ui| match self.page {
                        0 => self.calendar(ui),
                        1 => self.tasks(ui),
                        3 => self.window(ui),
                        _ => self.export(ui),
                    });
            }
        });
        self.dialogs(ctx);
        self.shell.finish(ctx);
    }
}
