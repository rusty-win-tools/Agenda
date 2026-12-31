<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Agenda: Fit tasks around changing calendar events"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Agenda</h1>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#workflow">Workflow</a> &middot; <a href="#storage-and-build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Agenda/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Agenda builds an offline work plan from fixed calendar meetings and flexible tasks. Nothing is written back to a calendar service.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Agenda/releases/latest/download/Agenda-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Agenda/releases/latest/download/Agenda-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Agenda/releases/latest/download/Agenda-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Agenda/releases/latest/download/Agenda-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Agenda** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the ZIP to a folder and run `Agenda.exe`. No setup is required.

The [latest release](https://github.com/rusty-win-tools/Agenda/releases/latest) includes standalone executables and checksums.
To verify an MSI, ZIP or EXE, open PowerShell in your download folder and run
`Get-FileHash .\Agenda-windows-x64.msi -Algorithm SHA256`, replacing the filename with yours.
Compare the hash with the entry for that filename in `SHA256SUMS.txt` from the same release.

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

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

From Hub or a shortcut, `Agenda.exe --handoff "C:\Example\input"` routes local
paths through the same import flow at startup. Use supported input types only.

## WinUI 3 preview

The optional WinUI 3 interface uses a local Rust engine. It stores its own settings
and Worksets under `%LOCALAPPDATA%\Rusty\Agenda.WinUI`. The release downloads
still use the original interface; some features and shortcuts differ.

From the repository root, with the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyAgenda.csproj -c Release -r win-x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `RustyAgenda.exe` in the build output. Keep `rusty-agenda-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

## Storage and build

Data and preferences are local in `%LOCALAPPDATA%\Agenda` (`agenda.json` and appearance settings). Imported data includes meeting titles, times and identifiers, not attachments or attendee lists. Exports may contain private meeting titles. There is no network sync or account access.

Use stable Rust (MSVC), Visual Studio C++ tools and the Windows SDK. Run `cargo test --locked` and `cargo clippy --all-targets --locked -- -D warnings`. Tests use synthetic calendar text and dates. Run `.\release.ps1` to build into `dist`; `-Architecture x64` and `-Architecture arm64` select an installed target.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 8 SDK or newer:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks the packaged executable against the ZIP before writing
the MSI to `dist`.
