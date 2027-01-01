using System.Globalization;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Input;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private static string Read(JsonElement element, string name) => element.GetProperty(name).GetString() ?? "";
    private static bool Flag(JsonElement element, string name) => element.GetProperty(name).GetBoolean();
    private static TextBlock Note(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static DateTimeOffset LocalDay(DateTime value) => new(value.Date.AddHours(12));

    private static StackPanel Stack(params UIElement[] children)
    {
        var stack = new StackPanel { Spacing = 10 };
        foreach (var child in children) stack.Children.Add(child);
        return stack;
    }

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private readonly AgendaRows templates = new();

    private void SetUpList(ListView list, string name, string template)
    {
        AutomationProperties.SetName(list, name);
        list.ItemContainerStyle = StyleFor("ResultItem");
        list.ItemTemplate = (DataTemplate)templates[template];
    }

    private static Grid BlockTable(ListView list, Border empty, string heading)
    {
        var columns = RustyUi.Inset(RustyUi.Cells((RustyUi.Cell(heading, muted: true), 2.5),
            (RustyUi.Cell("Time or status", numeric: true, muted: true), 2.1),
            (RustyUi.Cell("Length", numeric: true, muted: true), .78)));
        columns.Padding = new(12, 6, 14, 6);
        list.Header = columns;
        return new Grid { Children = { list, empty } };
    }

    private static Grid ListPage(FrameworkElement header, FrameworkElement list, FrameworkElement footer)
    {
        var page = new Grid { RowSpacing = 12 };
        page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        page.RowDefinitions.Add(new RowDefinition());
        page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        Grid.SetRow(list, 1);
        Grid.SetRow(footer, 2);
        page.Children.Add(header);
        page.Children.Add(list);
        page.Children.Add(footer);
        return page;
    }

    private static NumberBox Number(string header, int initial, int max) => new()
    {
        Header = header, Minimum = 1, Maximum = max, Value = initial, MinWidth = 0,
        SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact
    };

    private static int Whole(NumberBox field) =>
        double.IsFinite(field.Value) && Math.Truncate(field.Value) == field.Value ? (int)field.Value
        : throw new InvalidOperationException($"Enter a whole number for {field.Header}.");

    private sealed class WorkHours
    {
        private readonly TextBox open = new() { Header = "Opens · HH:MM", Text = "00:00", MaxLength = 5 };
        private readonly TextBox close = new() { Header = "Closes · HH:MM", Text = "24:00", MaxLength = 5 };
        private readonly ToggleButton[] weekdays = new[] { "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun" }
            .Select(day => new ToggleButton { Content = day, MinWidth = 0, Padding = new Thickness(4, 6, 4, 6),
                IsChecked = true, HorizontalAlignment = HorizontalAlignment.Stretch }).ToArray();

        public StackPanel Build()
        {
            Button Preset(string text, int count)
            {
                var button = new Button { Content = text };
                button.Click += (_, _) =>
                {
                    for (int i = 0; i < weekdays.Length; i++) weekdays[i].IsChecked = i < count;
                };
                return button;
            }
            return Stack(RustyUi.Pair(open, close, 252), RustyUi.Tiles(weekdays, 41, 7),
                RustyUi.Toolbar(Preset("Weekdays", 5), Preset("Every day", 7)));
        }
        public object Values() => new { open = open.Text, close = close.Text,
            weekdays = weekdays.Select(day => day.IsChecked == true).ToArray() };
        public bool Changed(JsonElement saved) => open.Text != Read(saved, "open") || close.Text != Read(saved, "close")
            || !weekdays.Select(day => day.IsChecked == true).SequenceEqual(saved.GetProperty("weekdays").EnumerateArray().Select(d => d.GetBoolean()));
        public void Reset(JsonElement hours)
        {
            open.Text = Read(hours, "open");
            close.Text = Read(hours, "close");
            for (int i = 0; i < weekdays.Length; i++)
                weekdays[i].IsChecked = hours.GetProperty("weekdays")[i].GetBoolean();
        }
    }

    private sealed record Entry(JsonElement Data, bool Meeting)
    {
        public ulong Id => Data.GetProperty("id").GetUInt64();
        public string Title => Read(Data, "title");
        public bool Done => !Meeting && Flag(Data, "done");
        public bool Missed => !Meeting && Read(Data, "missed").Length > 0;
        public bool Conflict => Meeting && Flag(Data, "conflict");
        public JsonElement Span => Data.GetProperty("span");
        public string Timing => Done ? "Completed" : Missed ? Read(Data, "missed") : Read(Data, "when");
        private string Category => Meeting ? (Flag(Data, "all_day") ? "All day" : "Fixed") : Read(Data, "priority");
        private string Flags
        {
            get
            {
                if (Meeting)
                    return (Conflict ? " · Overlap" : "") + (Flag(Data, "imported") ? " · ICS" : "")
                        + (Flag(Data, "in_range") ? "" : " · Outside range");
                string due = Read(Data, "due");
                return (due.Length == 0 ? "" : $" · Due {due}") + (Flag(Data, "displaced") ? " · Displaced" : "");
            }
        }
        private string Length => $"{Data.GetProperty("minutes")} min";
        public string Kind => $"{Category} · {Length}{Flags}";
        public AgendaLine Line => new(Title, $"{(Meeting ? "Meeting" : Missed ? "To-do" : "Task")} · {Category}{Flags}", Timing, Length);
    }

    private sealed class EntryList
    {
        private readonly ListView list = new();
        private readonly Border empty = new() { Visibility = Visibility.Collapsed };
        private readonly TextBlock details = RustyUi.Cell("");
        private readonly Border footer;
        private readonly string heading;
        private readonly Button toggle;
        private readonly Button locate;
        private Entry[] items = [];
        private Entry? Selected => list.SelectedIndex >= 0 && list.SelectedIndex < items.Length ? items[list.SelectedIndex] : null;

        public EntryList(MainWindow host, string name, string heading, bool schedule = false)
        {
            this.heading = heading;
            host.SetUpList(list, name, "BlockRow");
            var edit = host.ActionButton("Edit", () => Selected is { } entry ? host.Edit(entry.Meeting, entry) : Task.CompletedTask);
            toggle = host.ActionButton("Complete", async () =>
            {
                if (Selected is { Meeting: false } item)
                    await host.Refresh(new { op = "complete", id = item.Id, done = !item.Done });
            });
            async Task Remove()
            {
                if (Selected is { } item && await host.ConfirmAsync("Remove this record?",
                    $"Remove “{item.Title}” and reflow the plan? This cannot be undone.", "Remove"))
                    await host.Refresh(new { op = "remove", id = item.Id });
            }
            var remove = host.ActionButton("Remove", Remove);
            ToolTipService.SetToolTip(remove, "Remove selected record (Delete)");
            locate = host.ActionButton("Show in schedule", () =>
            {
                if (Selected is { } entry) host.Locate(entry);
                return Task.CompletedTask;
            });
            var buttons = schedule ? RustyUi.Toolbar(edit, toggle, remove) : RustyUi.Toolbar(edit, toggle, locate, remove);
            buttons.HorizontalAlignment = HorizontalAlignment.Right;
            footer = RustyUi.Inset(RustyUi.Pair(details, buttons, 614, .5));
            footer.Visibility = Visibility.Collapsed;
            list.SelectionChanged += (_, _) => Describe();
            list.DoubleTapped += async (_, _) =>
            {
                if (Selected is { } entry) await host.GuardAsync(() => host.Edit(entry.Meeting, entry));
            };
            list.PreviewKeyDown += async (_, args) =>
            {
                if (args.Key is not (VirtualKey.Enter or VirtualKey.Delete) || Selected is not { } entry || host.updating) return;
                args.Handled = true;
                await host.GuardAsync(() => args.Key == VirtualKey.Delete ? Remove() : host.Edit(entry.Meeting, entry));
            };
        }

        public Grid Build(FrameworkElement header) => ListPage(header, BlockTable(list, empty, heading), footer);

        public void Replace(IEnumerable<Entry> rows, string title, string message)
        {
            var savedId = Selected?.Id;
            items = rows.ToArray();
            list.ItemsSource = items.Select(item => item.Line).ToArray();
            list.Visibility = ShowIf(items.Length > 0);
            empty.Child = items.Length == 0 ? RustyUi.Empty("\uE787", title, message) : null;
            empty.Visibility = ShowIf(items.Length == 0);
            list.SelectedIndex = items.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(items, item => item.Id == savedId));
            Describe();
        }

        public void Select(ulong id)
        {
            int index = Array.FindIndex(items, item => item.Id == id);
            if (index < 0) return;
            list.SelectedIndex = index;
            list.ScrollIntoView(list.SelectedItem);
            list.Focus(FocusState.Programmatic);
        }

        private void Describe()
        {
            var item = Selected;
            details.Text = item is null ? "" : $"{list.SelectedIndex + 1:N0} of {items.Length:N0}  ·  {item.Title}";
            footer.Visibility = ShowIf(item is not null);
            toggle.Visibility = ShowIf(item is { Meeting: false });
            toggle.Content = item?.Done == true ? "Reopen" : "Complete";
            locate.Visibility = ShowIf(item is not null && (item.Meeting ? Flag(item.Data, "in_range") : !item.Missed && !item.Done));
        }
    }

    private readonly ComboBox day = new() { MinWidth = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly Button previous = IconButton("\uE76B", "Previous day (Ctrl+Page Up)");
    private readonly Button next = IconButton("\uE76C", "Next day (Ctrl+Page Down)");
    private readonly SplitButton missed = new() { Content = "Cannot fit", IsEnabled = false };
    private readonly Button overlaps = new() { Content = "Overlaps" };
    private readonly ScrollViewer hoursEditor = new() { IsEnabled = false };
    private readonly Canvas ribbon = new();
    private readonly ToolTip cursor = new();
    private readonly TextBlock range = RustyUi.Cell("Loading your local plan…", muted: true);
    private readonly TextBlock placement = RustyUi.Cell("", numeric: true, muted: true);
    private readonly TextBlock capacity = RustyUi.Cell("");
    private readonly Button gaps = new() { Style = StyleFor("SubtleButtonStyle") };
    private readonly Button warnings = new() { Visibility = Visibility.Collapsed };
    private readonly ProgressBar busy = new() { IsIndeterminate = true, Visibility = Visibility.Collapsed };
    private readonly TextBox tasksQuery = new() { Header = "Search tasks", PlaceholderText = "Title or deadline" };
    private readonly ComboBox filter = new() { Header = "Status", ItemsSource = new[] { "Open", "Cannot fit", "Completed", "All", "Displaced" },
        SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox meetingsQuery = new() { Header = "Search meetings", PlaceholderText = "Title or YYYY-MM-DD" };
    private readonly CheckBox conflictsOnly = new() { Content = "Overlapping meetings only" };
    private readonly AutoSuggestBox zone = new() { Header = "IANA time zone", PlaceholderText = "Search for a city" };
    private readonly TextBlock zoneHint = Hint("");
    private readonly CalendarDatePicker from = new() { Header = "First day", MinDate = LocalDay(new DateTime(1970, 1, 1)),
        MaxDate = LocalDay(new DateTime(2099, 12, 31)), HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TimePicker firstTime = new() { Header = "Start", ClockIdentifier = "24HourClock", MinWidth = 0,
        HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly NumberBox length = Number("Calendar days", 7, 31);
    private readonly WorkHours available = new();
    private readonly TextBlock exportInfo = Note("");
    private readonly TextBox filename = new() { Header = "New iCalendar file", MaxLength = 180 };
    private readonly ListView exportList = new() { SelectionMode = ListViewSelectionMode.None };
    private readonly Border exportEmpty = new() { Visibility = Visibility.Collapsed };
    private EntryList? timelineView, tasksView, meetingsView;
    private EntryList Timeline => timelineView ??= new EntryList(this, "Blocks on this day", "Scheduled block", true);
    private EntryList Tasks => tasksView ??= new EntryList(this, "Flexible tasks", "Task");
    private EntryList Meetings => meetingsView ??= new EntryList(this, "Fixed meetings", "Meeting");
    private JsonElement data;
    private JsonElement[] days = [];
    private string[] zones = [];
    private Dictionary<ulong, Entry> records = [];
    private bool updating;
    private string PlannerZone => Read(data.GetProperty("window"), "zone");

    private void BuildPages()
    {
        ReceivePathsAsync = ReviewCalendars;
        CanClosePreviewAsync = async () =>
        {
            if (updating) return false;
            if (data.ValueKind == JsonValueKind.Undefined) return true;
            var window = data.GetProperty("window");
            string start = $"{from.Date?.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)} {firstTime.Time.ToString(@"hh\:mm", CultureInfo.InvariantCulture)}";
            bool changed = zone.Text != PlannerZone || start != Read(window, "from") ||
                length.Value != window.GetProperty("days").GetInt32() || available.Changed(window.GetProperty("hours"));
            return !changed || await ConfirmAsync("Discard planning changes?", "Your new hours and dates have not been applied.", "Discard");
        };
        AutomationProperties.SetName(day, "Planning day");
        SetUpList(exportList, "Calendar export preview", "BlockRow");
        ribbon.Style = (Style)templates["DayTrack"];
        AutomationProperties.SetName(ribbon, "Daily timeline. Meetings above, tasks below, overlaps in red.");
        ToolTipService.SetToolTip(ribbon, cursor);
        ribbon.SizeChanged += (_, _) => DrawRibbon();
        ribbon.PointerMoved += (_, args) => InspectRibbon(args.GetCurrentPoint(ribbon).Position.X, false);
        ribbon.Tapped += (_, args) => InspectRibbon(args.GetPosition(ribbon).X, true);
        previous.Click += (_, _) => ChangeDay(-1);
        next.Click += (_, _) => ChangeDay(1);
        day.SelectionChanged += (_, _) => DrawDay();
        tasksQuery.TextChanged += (_, _) => DrawTasks();
        meetingsQuery.TextChanged += (_, _) => DrawMeetings();
        filter.SelectionChanged += (_, _) => DrawTasks();
        conflictsOnly.Click += (_, _) => DrawMeetings();
        missed.Click += (_, _) =>
        {
            tasksQuery.Text = "";
            filter.SelectedIndex = 1;
            GoTo(1);
        };
        ToolTipService.SetToolTip(missed, "Review all unscheduled tasks or open the menu for the first five.");
        overlaps.Click += (_, _) =>
        {
            meetingsQuery.Text = "";
            conflictsOnly.IsChecked = true;
            DrawMeetings();
            GoTo(2);
        };
        var change = IconButton("\uE713", "Change planning range");
        change.Click += (_, _) => GoTo(3);
        var commands = RustyUi.Toolbar(missed, overlaps, change);
        commands.HorizontalAlignment = HorizontalAlignment.Right;
        var legend = Stack(Caption("Meetings"), Caption("Tasks"));
        legend.Spacing = 2;
        var timeline = Row(legend, ribbon, new Grid());
        var header = Stack(busy, RustyUi.Pair(Row(previous, day, next), commands, 644, 1.1),
            RustyUi.Cells((range, 1.6), (placement, 1)), timeline, Row(new Grid(), capacity, RustyUi.Toolbar(gaps, warnings)));
        header.Spacing = 7;
        var schedule = Card(header);
        schedule.Padding = new(12, 10, 12, 8);
        AddPage("Schedule", "\uE787", Timeline.Build(schedule), LoadAgenda,
            RustyUi.Toolbar(ActionButton("New task", () => Edit(false), true), ActionButton("Meeting", () => Edit(true)),
                ActionButton("Import .ics", ImportCalendar)));
        AddPage("Tasks", "\uE73A", Tasks.Build(Stack(RustyUi.Pair(tasksQuery, filter, 470, 2),
            Hint("Priority, then deadline. Each task takes the first continuous gap that fits."))), LoadAgenda,
            ActionButton("New task", () => Edit(false), true));
        conflictsOnly.VerticalAlignment = VerticalAlignment.Bottom;
        AddPage("Meetings", "\uE716", Meetings.Build(RustyUi.Pair(meetingsQuery, conflictsOnly, 525, 1.34)), LoadAgenda,
            RustyUi.Toolbar(ActionButton("New meeting", () => Edit(true), true), ActionButton("Import .ics", ImportCalendar)));
        hoursEditor.Content = BuildHours();
        AddPage("Hours & dates", "\uE823", hoursEditor, LoadAgenda);
        AddPage("Export", "\uE72D", ListPage(RustyUi.Pair(exportInfo, filename, 596, 1.32),
            BlockTable(exportList, exportEmpty, "Calendar item"),
            Hint("Review private titles before saving. Unplaced tasks become VTODO; completed tasks are omitted. No calendar is modified.")),
            LoadAgenda, ActionButton("Choose folder & save", SaveCalendar, true));
        AddAccelerator(VirtualKey.N, VirtualKeyModifiers.Control, async () => await GuardAsync(() => Edit(false)));
        AddAccelerator(VirtualKey.M, VirtualKeyModifiers.Control, async () => await GuardAsync(() => Edit(true)));
        AddAccelerator(VirtualKey.I, VirtualKeyModifiers.Control, async () => await GuardAsync(ImportCalendar));
        AddAccelerator(VirtualKey.E, VirtualKeyModifiers.Control, () => GoTo(4));
        AddAccelerator(VirtualKey.PageUp, VirtualKeyModifiers.Control, () => ChangeDay(-1));
        AddAccelerator(VirtualKey.PageDown, VirtualKeyModifiers.Control, () => ChangeDay(1));
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (hostIndex == 1) tasksQuery.Focus(FocusState.Keyboard);
            if (hostIndex == 2) meetingsQuery.Focus(FocusState.Keyboard);
        });
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!hostDialog && !updating && args.DataView.Contains(StandardDataFormats.StorageItems))
                args.AcceptedOperation = DataPackageOperation.Copy;
        };
        Root.Drop += async (_, args) =>
        {
            if (hostDialog || updating || !args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            var pending = args.GetDeferral();
            await GuardAsync(async () =>
            {
                string path;
                try
                {
                    var files = await args.DataView.GetStorageItemsAsync();
                    if (files.Count != 1 || files[0] is not StorageFile file || string.IsNullOrEmpty(file.Path) ||
                        !file.FileType.Equals(".ics", StringComparison.OrdinalIgnoreCase))
                        throw new InvalidOperationException("Drop one local .ics calendar to review its events.");
                    path = file.Path;
                }
                finally { pending.Complete(); }
                if (!hostClosing && !hostDialog) await ReviewCalendars([path]);
            });
        };
    }

    private Task LoadAgenda() => data.ValueKind == JsonValueKind.Undefined && !updating
        ? Refresh(new { op = "load" }, true) : Task.CompletedTask;

    private void RequireReady()
    {
        if (updating || data.ValueKind == JsonValueKind.Undefined)
            throw new InvalidOperationException("Wait for Agenda to finish loading or saving.");
    }

    private void CheckZone()
    {
        RequireReady();
        if (!zone.Text.Equals(PlannerZone, StringComparison.Ordinal))
            throw new InvalidOperationException("Apply or revert your time zone change in Hours & dates before adding records.");
    }

    private ListView Messages(string name, string[] lines, double maxHeight = 220)
    {
        var list = new ListView { ItemsSource = lines, SelectionMode = ListViewSelectionMode.None, MaxHeight = maxHeight };
        SetUpList(list, name, "MessageRow");
        return list;
    }

    private async Task Refresh(object request, bool resetWindow = false)
    {
        if (updating) throw new InvalidOperationException("A plan update is already in progress.");
        updating = true;
        hoursEditor.IsEnabled = false;
        busy.Visibility = Visibility.Visible;
        try
        {
            int index = resetWindow ? 0 : day.SelectedIndex;
            data = await CallAsync(request);
            if (data.TryGetProperty("zones", out var names)) zones = names.Deserialize<string[]>() ?? [];
            var window = data.GetProperty("window");
            days = data.GetProperty("days").EnumerateArray().ToArray();
            records = data.GetProperty("tasks").EnumerateArray().Select(t => new Entry(t, false))
                .Concat(data.GetProperty("meetings").EnumerateArray().Select(m => new Entry(m, true)))
                .ToDictionary(item => item.Id);
            var unplaced = new MenuFlyout();
            foreach (var entry in records.Values.Where(item => item.Missed)
                .OrderByDescending(item => Flag(item.Data, "displaced")).Take(5))
            {
                var menuItem = new MenuFlyoutItem { Text = $"{entry.Title} · {entry.Timing}" };
                ToolTipService.SetToolTip(menuItem, menuItem.Text);
                menuItem.Click += async (_, _) => await GuardAsync(() => Edit(false, entry));
                unplaced.Items.Add(menuItem);
            }
            missed.Flyout = unplaced;
            missed.IsEnabled = unplaced.Items.Count > 0;
            missed.Content = $"Cannot fit · {data.GetProperty("missed")}";
            overlaps.Content = $"Overlaps · {data.GetProperty("conflicts")}";
            range.Text = $"{Read(window, "from")} through {Read(window, "last")}   ·   {PlannerZone}";
            placement.Text = $"{data.GetProperty("placed")} tasks scheduled   ·   {data.GetProperty("displaced")} displaced";
            var errors = data.GetProperty("warnings").Deserialize<string[]>() ?? [];
            warnings.Content = $"Warnings · {errors.Length}";
            warnings.Visibility = ShowIf(errors.Length > 0);
            warnings.Flyout = errors.Length == 0 ? null : new Flyout { Content = Messages("Planning warnings", errors) };
            ToolTipService.SetToolTip(warnings, errors.FirstOrDefault());
            day.ItemsSource = days.Select(d => $"{Read(d, "label")}   ·   {d.GetProperty("ids").GetArrayLength()} blocks").ToArray();
            day.SelectedIndex = Math.Clamp(index, 0, days.Length - 1);
            DrawDay();
            DrawTasks();
            DrawMeetings();
            if (resetWindow) ResetHours();
            zone.IsEnabled = records.Count == 0;
            if (!zone.IsEnabled) zone.Text = PlannerZone;
            zoneHint.Text = zone.IsEnabled ? "Set this before adding tasks or meetings." : "The zone is fixed while records exist.";
            DrawExport(resetWindow);
            if (!data.TryGetProperty("zones", out _))
                Notify($"Saved · {data.GetProperty("moved")} moved · {data.GetProperty("displaced")} no longer fit.", InfoBarSeverity.Success);
        }
        catch when (data.ValueKind == JsonValueKind.Undefined)
        {
            range.Text = "Unable to open the local plan. Reopen Schedule to retry. No records were changed.";
            throw;
        }
        finally
        {
            updating = false;
            busy.Visibility = Visibility.Collapsed;
            hoursEditor.IsEnabled = data.ValueKind == JsonValueKind.Object;
        }
    }

    private void ChangeDay(int delta)
    {
        if (hostIndex == 0 && days.Length > 0)
            day.SelectedIndex = Math.Clamp(day.SelectedIndex + delta, 0, days.Length - 1);
    }

    private void Locate(Entry item)
    {
        int index = Array.FindIndex(days, d => d.GetProperty("ids").EnumerateArray().Any(id => id.GetUInt64() == item.Id));
        if (index < 0) return;
        GoTo(0);
        day.SelectedIndex = index;
        Timeline.Select(item.Id);
    }

    private void DrawDay()
    {
        if (day.SelectedIndex < 0 || day.SelectedIndex >= days.Length) return;
        var selected = days[day.SelectedIndex];
        previous.IsEnabled = day.SelectedIndex > 0;
        next.IsEnabled = day.SelectedIndex + 1 < days.Length;
        string work = Read(selected, "work");
        capacity.Text = work.Length == 0 ? "No remaining work hours on this day." : $"Working hours  ·  {work}";
        var openings = selected.GetProperty("gaps").Deserialize<string[]>() ?? [];
        gaps.Content = $"{selected.GetProperty("free")} min free";
        gaps.IsEnabled = openings.Length > 0;
        gaps.Flyout = openings.Length == 0 ? null : new Flyout { Content = Messages("Free time", openings) };
        ToolTipService.SetToolTip(gaps, openings.Length == 0 ? "No free time" : string.Join("\n", openings.Take(5)));
        AutomationProperties.SetName(gaps, $"{gaps.Content}. Review free time on this day.");
        Timeline.Replace(selected.GetProperty("ids").EnumerateArray().Select(id => records[id.GetUInt64()]),
            "No blocks on this day", "Add a task or meeting, choose another day, or drop a local .ics file to review its events.");
        DrawRibbon();
    }

    private void DrawRibbon()
    {
        ribbon.Children.Clear();
        double width = ribbon.ActualWidth;
        if (width < 1 || day.SelectedIndex < 0 || day.SelectedIndex >= days.Length) return;
        var selected = days[day.SelectedIndex];
        var bounds = selected.GetProperty("bounds");
        long start = bounds[0].GetInt64(), duration = bounds[1].GetInt64() - start;
        if (duration <= 0) return;
        var accent = (Style)templates["TaskBand"];
        var meeting = (Style)templates["MeetingBand"];
        var overlap = (Style)templates["OverlapBand"];
        void Mark(JsonElement span, int top, int height, Style style, double opacity)
        {
            double X(int i) => Math.Clamp(width * (span[i].GetInt64() - start) / duration, 0, width);
            double left = Math.Min(width - 1, X(0));
            var mark = new Border { Style = style, Opacity = opacity, IsHitTestVisible = false,
                Width = Math.Max(1, X(1) - left), Height = height, CornerRadius = new(2) };
            Canvas.SetLeft(mark, left);
            Canvas.SetTop(mark, top);
            ribbon.Children.Add(mark);
        }
        var work = selected.GetProperty("available");
        if (work.ValueKind == JsonValueKind.Array) Mark(work, 0, 36, accent, 0.22);
        foreach (var id in selected.GetProperty("ids").EnumerateArray())
        {
            var item = records[id.GetUInt64()];
            Mark(item.Span, item.Meeting ? 2 : 20, 14, item.Conflict ? overlap : item.Meeting ? meeting : accent, 1);
        }
    }

    private void InspectRibbon(double x, bool select)
    {
        if (ribbon.ActualWidth <= 0 || day.SelectedIndex < 0 || day.SelectedIndex >= days.Length) return;
        var selected = days[day.SelectedIndex];
        var bounds = selected.GetProperty("bounds");
        long start = bounds[0].GetInt64(), end = bounds[1].GetInt64();
        if (end <= start) return;
        long at = Math.Clamp(start + (long)((end - start) * x / ribbon.ActualWidth), start, end - 1);
        int offset = selected.GetProperty("offsets").EnumerateArray().Last(mark => mark[0].GetInt64() <= at)[1].GetInt32();
        var local = DateTimeOffset.FromUnixTimeSeconds(at).UtcDateTime.AddSeconds(offset);
        var hits = selected.GetProperty("ids").EnumerateArray().Select(id => records[id.GetUInt64()])
            .Where(item => item.Span[0].GetInt64() <= at && at < item.Span[1].GetInt64()).Take(4).ToArray();
        cursor.Content = $"{local:ddd, MMM d · HH:mm} UTC{(offset < 0 ? "-" : "+")}{TimeSpan.FromSeconds(Math.Abs(offset)):hh\\:mm}"
            + string.Concat(hits.Select(item => $"\n{item.Title} · {item.Kind}"));
        if (select && hits.Length > 0) Timeline.Select(hits[0].Id);
    }

    private static bool Matches(Entry entry, string query) =>
        $"{entry.Title} {entry.Timing} {entry.Kind}".Contains(query.Trim(), StringComparison.CurrentCultureIgnoreCase);

    private void DrawTasks() => Tasks.Replace(records.Values.Where(item => !item.Meeting && Matches(item, tasksQuery.Text)
        && (filter.SelectedIndex switch { 0 => !item.Done, 1 => item.Missed, 2 => item.Done, 4 => Flag(item.Data, "displaced"), _ => true })),
        "No matching tasks", "Add a task, clear your search or change the status filter.");

    private void DrawMeetings() => Meetings.Replace(records.Values.Where(item => item.Meeting && Matches(item, meetingsQuery.Text)
        && (conflictsOnly.IsChecked != true || item.Conflict)), "No matching meetings",
        "Change the search or overlap filter, add a meeting or import a local .ics file.");

    private StackPanel BuildHours()
    {
        zone.TextChanged += (sender, args) =>
        {
            if (args.Reason != AutoSuggestionBoxTextChangeReason.UserInput) return;
            var term = sender.Text.Trim().Replace(' ', '_');
            sender.ItemsSource = zones.Where(item => item.Contains(term, StringComparison.OrdinalIgnoreCase)).Take(40).ToArray();
        };
        zone.SuggestionChosen += (sender, args) => sender.Text = (string)args.SelectedItem;
        string SelectedZone() => zones.FirstOrDefault(item =>
            item.Equals(zone.Text.Trim().Replace(' ', '_'), StringComparison.OrdinalIgnoreCase))
            ?? throw new InvalidOperationException("Choose a listed IANA time zone.");
        var now = ActionButton("Use current time", async () =>
        {
            RequireReady();
            var value = await CallAsync(new { op = "now", zone = SelectedZone() });
            SetStart(value.GetString() ?? "");
        });
        var apply = ActionButton("Apply & reflow", async () =>
        {
            RequireReady();
            var date = from.Date?.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)
                ?? throw new InvalidOperationException("Choose a start date.");
            await Refresh(new { op = "window", zone = SelectedZone(),
                from = $"{date} {firstTime.Time.ToString(@"hh\:mm", CultureInfo.InvariantCulture)}",
                days = Whole(length), hours = available.Values() }, true);
            GoTo(0);
        }, true);
        now.VerticalAlignment = VerticalAlignment.Bottom;
        var dates = Card(Stack(Heading("Planning range"), zone, zoneHint,
            RustyUi.Pair(from, firstTime, 344), RustyUi.Pair(length, now, 304),
            Hint("The starting point stays fixed until you change it. Reimport recurring events after extending the range.")));
        var shifts = Card(Stack(Heading("Available hours"), available.Build(),
            Hint("Use one same-day window. Enter 24:00 to end at midnight. Task limits can narrow these hours.")));
        return Stack(RustyUi.Pair(dates, shifts, 822),
            RustyUi.Toolbar(apply, ActionButton("Revert", () => { RequireReady(); ResetHours(); return Task.CompletedTask; })));
    }

    private void SetStart(string text)
    {
        var stamp = DateTime.ParseExact(text, "yyyy-MM-dd HH:mm", CultureInfo.InvariantCulture);
        from.Date = LocalDay(stamp);
        firstTime.Time = stamp.TimeOfDay;
    }

    private void ResetHours()
    {
        var window = data.GetProperty("window");
        zone.Text = PlannerZone;
        SetStart(Read(window, "from"));
        length.Value = window.GetProperty("days").GetInt32();
        available.Reset(window.GetProperty("hours"));
    }

    private async Task<bool> Form(string title, FrameworkElement fields, string accept, Func<Task> save, ListView? choices = null)
    {
        if (hostDialog || hostClosing) return false;
        var error = new InfoBar { Severity = InfoBarSeverity.Error, IsClosable = false };
        var dialog = new ContentDialog { XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme,
            Title = title, PrimaryButtonText = accept,
            CloseButtonText = "Cancel", Content = Stack(new ScrollViewer { Content = fields,
                MaxHeight = Math.Max(180, Root.ActualHeight - 285) }, error) };
        bool submitting = false;
        async Task<bool> Submit()
        {
            if (submitting || !dialog.IsPrimaryButtonEnabled) return false;
            submitting = true;
            dialog.IsEnabled = false;
            try { await save(); return true; }
            catch (Exception ex) { error.Message = ex.Message; error.IsOpen = true; return false; }
            finally { dialog.IsEnabled = true; submitting = false; }
        }
        if (choices is not null)
        {
            dialog.IsPrimaryButtonEnabled = choices.SelectedItems.Count > 0;
            choices.SelectionChanged += (_, _) => dialog.IsPrimaryButtonEnabled = choices.SelectedItems.Count > 0;
        }
        else
        {
            var shortcut = new KeyboardAccelerator { Key = VirtualKey.Enter, Modifiers = VirtualKeyModifiers.Control };
            shortcut.Invoked += async (_, args) =>
            {
                args.Handled = true;
                if (await Submit()) dialog.Hide();
            };
            dialog.KeyboardAccelerators.Add(shortcut);
            dialog.PrimaryButtonText += " · Ctrl+Enter";
        }
        dialog.Closing += (_, args) => args.Cancel = submitting;
        dialog.PrimaryButtonClick += async (_, args) =>
        {
            var pending = args.GetDeferral();
            try { args.Cancel = !await Submit(); }
            finally { pending.Complete(); }
        };
        hostDialog = true;
        try { return await dialog.ShowAsync() == ContentDialogResult.Primary; }
        finally { hostDialog = false; }
    }

    private Task Edit(bool meeting, Entry? item = null)
    {
        CheckZone();
        string verb = item is null ? "New" : "Edit";
        var title = new TextBox { Header = "Title", Text = item?.Title ?? "", MaxLength = 200 };
        if (meeting)
        {
            var selected = days[Math.Max(day.SelectedIndex, 0)];
            var start = new TextBox { Header = "Starts", Text = item is null ? Read(selected, "new_start") : Read(item.Data, "start") };
            var end = new TextBox { Header = "Ends", Text = item is null ? Read(selected, "new_end") : Read(item.Data, "end") };
            var full = new CheckBox { Content = "All day", IsChecked = item is not null && Flag(item.Data, "all_day") };
            int[] durations = [15, 30, 45, 60, 90];
            var duration = new ComboBox { Header = "Duration", HorizontalAlignment = HorizontalAlignment.Stretch,
                ItemsSource = durations.Select(m => $"{m} min").Prepend("Use end time").ToArray(), SelectedIndex = 0 };
            var hint = Hint("");
            void Describe()
            {
                duration.Visibility = ShowIf(full.IsChecked != true);
                end.Visibility = ShowIf(duration.SelectedIndex <= 0);
                end.Header = full.IsChecked == true ? "Until (exclusive)" : "Ends";
                hint.Text = full.IsChecked == true ? $"{PlannerZone} · YYYY-MM-DD. End on the following date for one full day."
                    : $"{PlannerZone} · YYYY-MM-DD HH:MM. Fixed meetings never move automatically.";
            }
            full.Click += (_, _) =>
            {
                duration.SelectedIndex = 0;
                if (full.IsChecked == true)
                {
                    if (DateTime.TryParse(start.Text, CultureInfo.InvariantCulture, DateTimeStyles.None, out var stamp)
                        && stamp.Date < DateTime.MaxValue.Date)
                    {
                        start.Text = stamp.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
                        end.Text = stamp.AddDays(1).ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
                    }
                }
                else { start.Text += " 09:00"; end.Text += " 09:00"; }
                Describe();
            };
            duration.SelectionChanged += (_, _) => Describe();
            Describe();
            var panel = Stack(title, full, hint, start, duration, end);
            if (item is not null && Flag(item.Data, "imported")) panel.Children.Add(Hint("Local edit only. The source calendar stays unchanged."));
            return Form($"{verb} fixed meeting", panel, "Save & reflow", () => Refresh(new
                { op = "meeting", id = item?.Id, title = title.Text, start = start.Text, end = end.Text, all_day = full.IsChecked == true,
                    duration = duration.SelectedIndex > 0 ? durations[duration.SelectedIndex - 1] : (int?)null }));
        }
        var minutes = Number("Minutes", item?.Data.GetProperty("minutes").GetInt32() ?? 45, 1440);
        var priority = new ComboBox { Header = "Priority", ItemsSource = new[] { "High", "Normal", "Low" },
            SelectedItem = item is null ? "Normal" : Read(item.Data, "priority"), HorizontalAlignment = HorizontalAlignment.Stretch };
        var ready = new TextBox { Header = "Not before", PlaceholderText = "Any start", Text = item is null ? "" : Read(item.Data, "ready") };
        var due = new TextBox { Header = "Finish by", PlaceholderText = "No deadline", Text = item is null ? "" : Read(item.Data, "due") };
        var only = new CheckBox { Content = Note("Only this start · set deadline from duration") };
        AutomationProperties.SetName(only, "Only this start. Set deadline from duration.");
        only.Click += (_, _) => due.IsEnabled = only.IsChecked != true;
        var clear = ActionButton("Clear limits", () =>
        {
            ready.Text = due.Text = "";
            only.IsChecked = false;
            due.IsEnabled = true;
            return Task.CompletedTask;
        });
        var done = new CheckBox { Content = "Completed", IsChecked = item?.Done ?? false };
        var hours = new WorkHours();
        if (item is not null) hours.Reset(item.Data.GetProperty("hours"));
        var limits = Stack(Hint($"Optional limits in {PlannerZone} · YYYY-MM-DD HH:MM"),
            RustyUi.Pair(ready, due, 340), only, clear);
        var daily = new Expander
        {
            Header = "Daily hours and weekdays", HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch, IsExpanded = item != null,
            Content = Stack(Hint("Only hours that also fall within your planning range are available."), hours.Build())
        };
        return Form($"{verb} task", Stack(title, RustyUi.Pair(minutes, priority, 244), done, RustyUi.Inset(limits), daily),
            "Save & reflow", () => Refresh(new
            {
                op = "task", id = item?.Id, title = title.Text, minutes = Whole(minutes), priority = (string)priority.SelectedItem,
                ready = ready.Text, due = due.Text, only = only.IsChecked == true, done = done.IsChecked == true, hours = hours.Values()
            }));
    }

    private async Task ImportCalendar()
    {
        CheckZone();
        if (await OpenFileAsync(".ics") is { } path) await ReviewCalendars([path]);
    }

    private async Task ReviewCalendars(string[] paths)
    {
        CheckZone();
        if (paths.Length != 1 || !LocalInputPaths(paths)
            || !Path.GetExtension(paths[0]).Equals(".ics", StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Choose one .ics calendar on a local drive.");
        string path = paths[0];
        busy.Visibility = Visibility.Visible;
        updating = true;
        hoursEditor.IsEnabled = false;
        JsonElement preview;
        try { preview = await CallAsync(new { op = "preview", paths }); }
        finally { busy.Visibility = Visibility.Collapsed; updating = false; hoursEditor.IsEnabled = true; }
        ulong preview_id = preview.GetProperty("preview_id").GetUInt64();
        var entries = preview.GetProperty("changes").EnumerateArray().Select((entry, i) =>
            new CalendarCandidate(i, Flag(entry, "replace"), Read(entry, "title"), Read(entry, "when"),
                Flag(entry, "replace") ? $"Was: {Read(entry, "previous")}" : "")).ToArray();
        var choices = new ListView { ItemsSource = entries, SelectionMode = ListViewSelectionMode.Multiple, Height = 220 };
        SetUpList(choices, "Calendar changes to import", "ImportRow");
        var selectedCount = Note("");
        choices.SelectionChanged += (_, _) => selectedCount.Text = $"{choices.SelectedItems.Count} of {entries.Length} selected";
        void NewOnly()
        {
            choices.SelectedItems.Clear();
            foreach (var entry in entries)
                if (!entry.Replace) choices.SelectedItems.Add(entry);
            selectedCount.Text = $"{choices.SelectedItems.Count} of {entries.Length} selected";
        }
        NewOnly();
        var review = Stack(Note(Path.GetFileName(path)),
            Hint($"{PlannerZone}   ·   {Read(data.GetProperty("window"), "from")} through {Read(data.GetProperty("window"), "last")}"),
            Hint($"{preview.GetProperty("unchanged")} unchanged · {preview.GetProperty("ignored")} ignored · {preview.GetProperty("outside")} outside range"));
        if (entries.Length == 0)
            review.Children.Add(RustyUi.Empty("\uE787", "No changes to import", "Check the planning range and any skipped events."));
        else
        {
            review.Children.Add(Note("One-offs on all dates; series in this range only. Checked replacements overwrite local edits. Cancelled or transparent events do not remove entries."));
            review.Children.Add(RustyUi.Toolbar(ActionButton("New only", () => { NewOnly(); return Task.CompletedTask; }),
                ActionButton("Select all", () => { choices.SelectAll(); return Task.CompletedTask; }),
                ActionButton("Clear", () => { choices.SelectedItems.Clear(); return Task.CompletedTask; })));
            review.Children.Add(selectedCount);
            review.Children.Add(choices);
        }
        var errors = preview.GetProperty("warnings").Deserialize<string[]>() ?? [];
        if (errors.Length > 0)
            review.Children.Add(new Expander { Header = $"Skipped events ({errors.Length})",
                Content = Messages("Skipped events", errors, 150) });
        bool applied = await Form("Review calendar import", review, "Apply checked", () => Refresh(new
        {
            op = "apply", preview_id, selected = choices.SelectedItems.Cast<CalendarCandidate>().Select(entry => entry.Index).ToArray()
        }), choices);
        if (!applied && !hostClosing) await CallAsync(new { op = "discard", preview_id });
    }

    private void DrawExport(bool resetName)
    {
        if (resetName) filename.Text = $"agenda-{Read(days[0], "date")}.ics";
        var events = days.SelectMany(d => d.GetProperty("ids").EnumerateArray()).Select(id => id.GetUInt64()).Distinct()
            .Select(id => records[id]).ToArray();
        exportInfo.Text = $"{PlannerZone}   ·   {Read(days[0], "date")} through {Read(days[^1], "date")}\n" +
            $"{events.Count(entry => entry.Meeting)} fixed meetings   ·   {data.GetProperty("placed")} tasks   ·   {data.GetProperty("missed")} unplaced to-dos";
        var lines = events.Concat(records.Values.Where(item => item.Missed)).Select(item => item.Line).ToArray();
        exportList.ItemsSource = lines;
        exportList.Visibility = ShowIf(lines.Length > 0);
        exportEmpty.Child = lines.Length == 0 ? RustyUi.Empty("\uE72D", "No calendar items in this range",
            "Add a meeting or an open task, or change the dates in Hours & dates.") : null;
        exportEmpty.Visibility = ShowIf(lines.Length == 0);
    }

    private async Task SaveCalendar()
    {
        RequireReady();
        string name = filename.Text.Trim();
        if (name.Length == 0 || name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
            throw new InvalidOperationException("Enter a filename without a path.");
        if (!name.EndsWith(".ics", StringComparison.OrdinalIgnoreCase)) name += ".ics";
        updating = true;
        try
        {
            var folder = await OpenFolderAsync();
            if (folder is null) return;
            await CallAsync(new { op = "export", path = Path.Combine(folder, name) });
            Notify($"Saved {name}.", InfoBarSeverity.Success);
        }
        finally { updating = false; }
    }
}
