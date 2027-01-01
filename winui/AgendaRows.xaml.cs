using Microsoft.UI.Xaml;

namespace RustyPreview;

public sealed partial class AgendaRows : ResourceDictionary
{
    public AgendaRows() => InitializeComponent();
}

public sealed record AgendaLine(string Title, string Attributes, string Timing, string Length)
{
    public string Description => $"{Title} · {Attributes} · {Length}\n{Timing}";
    public override string ToString() => Description;
}

public sealed record CalendarCandidate(int Index, bool Replace, string Title, string Timing, string Previous)
{
    public string Heading => $"{Index + 1}. {(Replace ? "Replace" : "New")} · {Title}";
    public Visibility ShowPrevious => Replace ? Visibility.Visible : Visibility.Collapsed;
    public override string ToString() => $"{Heading}\n{Timing}\n{Previous}";
}
