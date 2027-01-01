using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Observation(ulong Id, long At, Endpoint Key, string Name,
        string Category, string Description, int? Level);
    private sealed record ActivityReport(ulong Revision, Observation[] Rows);
    private readonly Grid activityPage = new();
    private readonly ComboBox activityType = new()
    {
        ItemsSource = new[] { "All activity", "Device", "Battery", "Session", "Action" }, SelectedIndex = 0
    };
    private readonly TextBox activityQuery = new() { PlaceholderText = "Find device, endpoint or action" };
    private readonly TextBlock activitySummary = Hint("");
    private readonly TextBlock activityDetail = Body("");
    private readonly Border activityEmpty = new(), activityWorkspace = new();
    private readonly StackPanel batteryHistory = new() { Spacing = 8 };
    private readonly ListView observations = new() { MaxHeight = 432, SelectionMode = ListViewSelectionMode.Single };
    private Observation[] activityRows = [], filteredActivity = [];
    private Endpoint? activityTarget;
    private ulong? activityRevision;
    private int activityRequest;

    private static string TimeLabel(long at) => DateTimeOffset.FromUnixTimeSeconds(at).ToLocalTime().ToString("G");

    private void BuildActivity(Panel commands)
    {
        AutomationProperties.SetName(activityQuery, "Search recent Bluetooth activity");
        AutomationProperties.SetName(activityType, "Activity category");
        AutomationProperties.SetName(observations, "Changes in this window, newest first");
        Columns(observations, ObservationColumns(Caption("Observed"), Caption("Device · Event"), RustyUi.Cell("Battery", true, true)));
        activityType.HorizontalAlignment = HorizontalAlignment.Stretch;
        activityDetail.IsTextSelectionEnabled = true;
        activityQuery.TextChanged += (_, _) => FilterActivity();
        activityType.SelectionChanged += (_, _) => FilterActivity();
        observations.SelectionChanged += (_, _) => ShowObservation();
        Root.ActualThemeChanged += (_, _) => ShowObservation();
        var actions = RustyUi.Toolbar(ActionButton("Show all devices", () =>
        {
            activityTarget = null;
            activityQuery.Text = "";
            activityType.SelectedIndex = 0;
            FilterActivity();
            return Task.CompletedTask;
        }), ActionButton("Clear activity", async () =>
        {
            if (Busy) { Notify("Wait for the current task to finish."); return; }
            var revision = activityRevision;
            if (activityRows.Length != 0 && await ConfirmDeviceAsync("Clear all activity?",
                "This removes observations for all devices, including hidden rows. Current readings, the latest action results and sessions stay available.", "Clear"))
                await SendAsync(new { op = "clear_activity", revision, confirmed = true });
        }));
        var filters = Card(Stack(RustyUi.Pair(RustyUi.Pair(activityQuery, activityType, 385, 2.1), actions, 715, 1.35),
            Hint("This window only · Up to 256 changes, never saved to disk. Times show when a change was observed, not necessarily when it occurred.")));
        var inspection = Card(Stack(Heading("Selected observation"), activityDetail, batteryHistory));
        inspection.VerticalAlignment = VerticalAlignment.Top;
        activityWorkspace.Child = RustyUi.Pair(Card(observations), inspection, 765, 1.15);
        activityWorkspace.Visibility = Visibility.Collapsed;
        activityPage.Children.Add(BluetoothPage(filters, activitySummary, activityEmpty, activityWorkspace));
        AddPage("Activity", "\uE81C", activityPage, LoadActivityAsync, commands);
    }

    private static Grid ObservationColumns(FrameworkElement time, FrameworkElement device, FrameworkElement level) =>
        RustyUi.Cells((time, 1.15), (device, 1.86), (level, .8));

    private static Grid ObservationRow(Observation entry)
    {
        var local = DateTimeOffset.FromUnixTimeSeconds(entry.At).ToLocalTime();
        var value = entry.Level is int level ? $"{level}%" : "—";
        return Described(ObservationColumns(TwoLines(local.ToString("T"), local.ToString("d")),
            TwoLines(entry.Name, entry.Category), RustyUi.Cell(value, true, entry.Level == null)),
            $"{TimeLabel(entry.At)} · {entry.Name} · {entry.Category} · {entry.Description}" +
            (entry.Level.HasValue ? $" · {value}" : ""));
    }

    private Task OpenActivityAsync(Device device)
    {
        activityTarget = device.Key;
        activityQuery.Text = "";
        activityType.SelectedIndex = 0;
        FilterActivity();
        GoTo(4);
        return Task.CompletedTask;
    }

    private async Task LoadActivityAsync()
    {
        int request = ++activityRequest;
        var report = (await CallAsync(new { op = "activity" })).Deserialize<ActivityReport>(JsonSerializerOptions.Web)
            ?? throw new InvalidDataException("No Bluetooth activity returned.");
        if (request != activityRequest) return;
        activityRows = report.Rows;
        activityRevision = report.Revision;
        FilterActivity();
    }

    private void FilterActivity()
    {
        var selected = filteredActivity.ElementAtOrDefault(observations.SelectedIndex)?.Id;
        string query = activityQuery.Text.Trim();
        filteredActivity = activityRows.Where(entry =>
            (activityTarget == null || entry.Key == activityTarget) &&
            (activityType.SelectedIndex <= 0 || entry.Category == activityType.SelectedItem as string) &&
            new[] { entry.Name, entry.Key.Id, entry.Description }.Any(value =>
                value.Contains(query, StringComparison.OrdinalIgnoreCase))).ToArray();
        observations.ItemsSource = filteredActivity.Select(ObservationRow).ToArray();
        observations.SelectedIndex = filteredActivity.Length == 0 ? -1 :
            Math.Max(0, Array.FindIndex(filteredActivity, entry => entry.Id == selected));
        activityWorkspace.Visibility = ShowIf(filteredActivity.Length != 0);
        activityEmpty.Visibility = ShowIf(filteredActivity.Length == 0);
        if (filteredActivity.Length == 0)
            activityEmpty.Child = activityRows.Length == 0
                ? RustyUi.Empty("\uE81C", "No activity yet", "Refresh paired devices to start observing changes.")
                : RustyUi.Empty("\uE721", "No matching activity", "Show all devices to reset the device, category and search filters.");
        string scope = activityTarget == null ? "All devices" :
            state?.Devices.FirstOrDefault(device => device.Key == activityTarget)?.Name ??
            activityRows.FirstOrDefault(entry => entry.Key == activityTarget)?.Name ?? activityTarget.Id;
        activitySummary.Text = $"{scope}   ·   {filteredActivity.Length} of {activityRows.Length} observations";
        ShowObservation();
    }

    private void ShowObservation()
    {
        var selected = filteredActivity.ElementAtOrDefault(observations.SelectedIndex);
        activityDetail.Text = selected == null ? "" :
            $"{selected.Name}   ·   {selected.Key.Kind}\n{TimeLabel(selected.At)}   ·   {selected.Category}\n{selected.Description}\n{selected.Key.Id}";
        batteryHistory.Children.Clear();
        if (selected == null) return;
        var levels = activityRows.Where(row => row.Key == selected.Key && row.Level.HasValue).Take(24).Reverse().ToArray();
        if (levels.Length == 0)
        {
            batteryHistory.Children.Add(Hint("No battery readings for this endpoint in the current history."));
            return;
        }
        batteryHistory.Children.Add(TitleText("Recent battery readings"));
        var chart = new Grid { ColumnSpacing = 3, Height = 108, MaxWidth = levels.Length * 28 };
        var accent = (Brush)Application.Current.Resources["PreviewAccent"];
        for (int i = 0; i < levels.Length; i++)
        {
            var item = levels[i];
            chart.ColumnDefinitions.Add(new ColumnDefinition());
            var bar = new Rectangle
            {
                Height = Math.Max(2, chart.Height * item.Level.GetValueOrDefault() / 100),
                RadiusX = 2, RadiusY = 2, Stretch = Stretch.Fill,
                Fill = accent, VerticalAlignment = VerticalAlignment.Bottom
            };
            Grid.SetColumn(bar, i);
            string tooltip = $"{TimeLabel(item.At)}   ·   {item.Level}%   ·   {item.Description}";
            AutomationProperties.SetName(bar, tooltip);
            ToolTipService.SetToolTip(bar, tooltip);
            chart.Children.Add(bar);
        }
        string summary = $"Oldest → latest   ·   {string.Join("  ", levels.Select(item => $"{item.Level}%"))}";
        AutomationProperties.SetName(chart, summary);
        batteryHistory.Children.Add(RustyUi.Inset(Stack(chart, Hint(summary))));
        batteryHistory.Children.Add(Hint("Up to 24 Windows and GATT observations · Spacing is by reading, not elapsed time."));
    }
}
