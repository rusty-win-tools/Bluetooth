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
    private readonly TextBlock activitySummary = Body("");
    private readonly TextBlock activityDetail = Body("");
    private readonly StackPanel batteryHistory = new() { Spacing = 8 };
    private readonly ListView observations = new() { MaxHeight = 286, SelectionMode = ListViewSelectionMode.Single };
    private Observation[] activityRows = [], filteredActivity = [];
    private Endpoint? activityTarget;
    private ulong? activityRevision;
    private int activityRequest;

    private static string TimeLabel(long at) => DateTimeOffset.FromUnixTimeSeconds(at).ToLocalTime().ToString("G");

    private void BuildActivity(StackPanel commands)
    {
        AutomationProperties.SetName(activityQuery, "Search recent Bluetooth activity");
        AutomationProperties.SetName(activityType, "Activity category");
        AutomationProperties.SetName(observations, "Changes in this window, newest first");
        activityDetail.IsTextSelectionEnabled = true;
        activityQuery.TextChanged += (_, _) => FilterActivity();
        activityType.SelectionChanged += (_, _) => FilterActivity();
        observations.SelectionChanged += (_, _) => ShowObservation();
        activityPage.Children.Add(BluetoothPage(
            Card(new StackPanel { Spacing = 10, Children =
            {
                Heading("This window"),
                Body("Up to 256 changes from paired-device refreshes, battery readings, app sessions and profile actions. Not saved to disk. A change reflects an observation, not the exact time it occurred."),
                Row(new FontIcon { Glyph = "\uE721", FontSize = 16 }, activityQuery, activityType),
                activitySummary,
                Bar(ActionButton("Show all devices", () =>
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
                }))
            } }),
            Card(new StackPanel { Spacing = 10, Children = { observations, activityDetail, batteryHistory } })));
        AddPage("Activity", "\uE81C", activityPage, LoadActivityAsync, commands);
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
        observations.ItemsSource = filteredActivity.Select(entry =>
            $"{TimeLabel(entry.At)}  ·  {entry.Name}  ·  {entry.Category}" +
            (entry.Level is int level ? $"  ·  {level}%" : "")).ToArray();
        observations.SelectedIndex = filteredActivity.Length == 0 ? -1 :
            Math.Max(0, Array.FindIndex(filteredActivity, entry => entry.Id == selected));
        observations.Visibility = ShowIf(filteredActivity.Length != 0);
        string scope = activityTarget == null ? "All devices" :
            state?.Devices.FirstOrDefault(device => device.Key == activityTarget)?.Name ??
            activityRows.FirstOrDefault(entry => entry.Key == activityTarget)?.Name ?? activityTarget.Id;
        activitySummary.Text = $"{scope}   ·   {filteredActivity.Length} of {activityRows.Length} observations";
        ShowObservation();
    }

    private void ShowObservation()
    {
        var selected = filteredActivity.ElementAtOrDefault(observations.SelectedIndex);
        activityDetail.Text = selected != null
            ? $"{TimeLabel(selected.At)}   ·   {selected.Name}   ·   {selected.Key.Kind}\n{selected.Description}\n{selected.Key.Id}"
            : activityRows.Length == 0 ? "No activity yet. Refresh the paired list to begin." : "No matching activity. Try Show all devices.";
        batteryHistory.Children.Clear();
        if (selected == null) return;
        var levels = activityRows.Where(row => row.Key == selected.Key && row.Level.HasValue).Take(24).Reverse().ToArray();
        if (levels.Length == 0) return;
        batteryHistory.Children.Add(Label($"{selected.Name} · recent battery readings"));
        var chart = new Grid { ColumnSpacing = 3, Height = 72, MaxWidth = levels.Length * 36, HorizontalAlignment = HorizontalAlignment.Left };
        var accent = (Brush)Application.Current.Resources["PreviewAccent"];
        for (int i = 0; i < levels.Length; i++)
        {
            var item = levels[i];
            chart.ColumnDefinitions.Add(new ColumnDefinition());
            var bar = new Rectangle
            {
                Width = 15, Height = Math.Max(2, chart.Height * item.Level.GetValueOrDefault() / 100),
                Fill = accent, VerticalAlignment = VerticalAlignment.Bottom
            };
            Grid.SetColumn(bar, i);
            ToolTipService.SetToolTip(bar, $"{TimeLabel(item.At)}   ·   {item.Description}");
            chart.Children.Add(bar);
        }
        string summary = $"Oldest → latest   ·   {string.Join("  ", levels.Select(item => $"{item.Level}%"))}";
        AutomationProperties.SetName(chart, summary);
        batteryHistory.Children.Add(chart);
        batteryHistory.Children.Add(Body(summary + "\nUp to 24 Windows and GATT observations in this window. Spacing is by reading, not elapsed time."));
    }
}
