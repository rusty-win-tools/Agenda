![Rusty Agenda](docs/images/banner.svg)

# Agenda

[Download the latest Windows build](https://github.com/rusty-win-tools/Agenda/releases/latest)

Agenda builds an offline work plan from fixed calendar meetings and flexible tasks. Nothing is written back to a calendar service.

## Workflow

1. In **Hours & dates**, check the time zone before adding records. Agenda tries to map the Windows zone to an IANA name, with UTC as a fallback. The zone is fixed while records exist. Choose the starting date and time (`YYYY-MM-DD HH:MM`), 1–31 calendar days, working weekdays and a daily window. The starting point stays fixed until you change it. Use **Use current time** and **Apply & reflow** to advance it.
2. Add manual meetings, including multi-day or all-day events (end date exclusive). Or drop one `.ics` file or choose **Import .ics**. Review the preview and apply only the checked events. Open **Meetings** to search, adjust times or remove a meeting. Overlapping fixed events are shown, never automatically moved.
3. Add tasks with duration, priority, optional earliest start and deadline, plus narrower daily hours and weekdays. **Only this start** sets the deadline to the earliest start plus duration. Click any block or task to edit it or mark it complete. Removals require confirmation.
4. The **Schedule** reflows after each saved change. Agenda processes high, normal and low priority in that order, then earlier deadlines, narrower windows, longer durations and creation order. Each task takes the first continuous gap that satisfies its constraints, including finishing exactly at a deadline. This is deterministic first-fit, not global optimization. Tasks aren't split, and times are rounded up to whole minutes. **Cannot fit** explains failures and highlights tasks displaced by the latest edit.
5. **Export** previews a new UTF-8 iCalendar file with scheduled tasks and fixed events overlapping the current date range. Unplaced tasks become `VTODO` items; some readers only display events. Completed tasks are omitted. Existing files are not overwritten.

**Shortcuts:** Ctrl+N task · Ctrl+M meeting · Ctrl+I import · Ctrl+E export · Ctrl+Enter save an editor · Ctrl+F search in Tasks or Meetings · Ctrl+B toggle sidebar.

## Calendar support

- UTF-8 `.ics` files up to 8 MiB. Reads `VEVENT` summaries, `DTSTART`, `DTEND` or positive `DURATION`, all-day dates, floating planner-local times, UTC, IANA `TZID` and common Windows zone names. Timed events without a busy interval, unknown zones and invalid or ambiguous local times are reported instead of guessed. Embedded custom `VTIMEZONE` definitions are not evaluated.
- Single events can be imported on any supported date. Daily, weekly, monthly and yearly single-time `RRULE` series, `RDATE`, `EXDATE` and individual recurrence exceptions are expanded **only for the selected date range**. Re-import after changing the range. Recurrences are stored as individually editable snapshots, not live subscriptions. Series expansion is bounded. Multiple times per day, `EXRULE` and range-based exceptions aren't supported.
- Matching UIDs and occurrence times prevent duplicate imports. Changed matches are **unchecked** until you choose to replace local edits. Cancelled or transparent events don't create new blocks or remove previous imports. Remove obsolete blocks manually.
- Limits: 500 tasks and 4,000 meetings. Work windows cannot cross midnight; `24:00` is an allowed closing time. Planning dates run from 1970 through 2099. The bundled IANA database does not update online.

## Storage and build

Data and preferences are local in `%LOCALAPPDATA%\Agenda` (`agenda.json` and appearance settings). Imported data includes meeting titles, times and identifiers, not attachments or attendee lists. Exports may contain private meeting titles. There is no network sync or account access.

Use stable Rust (MSVC), Visual Studio C++ tools and the Windows SDK. Run `cargo test --locked` and `cargo clippy --all-targets --locked -- -D warnings`. Tests use synthetic calendar text and dates. Run `.\release.ps1` to build into `dist`; `-Architecture x64` and `-Architecture arm64` select an installed target.
