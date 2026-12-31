using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.Devices.Bluetooth;
using Windows.Devices.Bluetooth.GenericAttributeProfile;
using Windows.Storage.Streams;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Endpoint([property: JsonPropertyName("kind")] string Kind,
        [property: JsonPropertyName("id")] string Id);
    private sealed record Step([property: JsonPropertyName("key")] Endpoint Key,
        [property: JsonPropertyName("name")] string Name, [property: JsonPropertyName("action")] string Action);
    private sealed record Profile([property: JsonPropertyName("name")] string Name,
        [property: JsonPropertyName("steps")] Step[] Steps);
    private sealed record Device(Endpoint Key, string Name, string Identity, string Transport, string Connection,
        string? Control, int? WindowsLevel, int? Level, bool Low, int? Direct, int? DirectMinutes, bool Stale);
    private sealed record Held(Step Step, string State, bool Retry);
    private sealed record ResultRow(Step Step, bool Ok, string Message);
    private sealed record State(string? Busy, string? Radio, long? Age, Device[] Devices, string[] Warnings, Held[] Held,
        ResultRow[] Results, string? ResultName, long? ResultAt, ulong Revision);

    private readonly DispatcherTimer poll = new();
    private readonly DispatcherTimer automatic = new() { Interval = TimeSpan.FromSeconds(30) };
    private readonly TextBlock radio = Heading("Your paired devices");
    private readonly TextBlock summary = Body("Choose Refresh to read Classic and Low Energy endpoints already paired in Windows. No nearby device discovery.");
    private readonly InfoBar warnings = new() { Severity = InfoBarSeverity.Warning, IsClosable = false };
    private readonly TextBox search = new() { PlaceholderText = "Search name, address or endpoint" };
    private readonly ComboBox filter = new() { ItemsSource = new[] { "All devices", "Connected", "Classic", "Low Energy", "Battery ≤ 20%" }, SelectedIndex = 0 };
    private readonly CheckBox autoRefresh = new() { Content = "Refresh this list every 30 seconds" };
    private readonly TextBlock empty = Body("");
    private readonly TextBlock shownCount = Caption("");
    private readonly ListView paired = new() { MaxHeight = 210, SelectionMode = ListViewSelectionMode.Single };
    private readonly StackPanel details = new() { Spacing = 10 };
    private readonly StackPanel heldList = new() { Spacing = 10 };
    private readonly StackPanel results = new() { Spacing = 8 };
    private readonly StackPanel progress = Bar();
    private readonly TextBlock job = Caption("");
    private State? state;
    private Device[] visible = [];
    private bool requesting, confirming;
    private CancellationTokenSource? battery;
    private bool Busy => requesting || confirming || state?.Busy != null || battery != null;

    private static StackPanel Bar(params UIElement[] items)
    {
        var bar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var item in items) bar.Children.Add(item);
        return bar;
    }

    private static TextBlock Body(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };

    private static ScrollViewer BluetoothPage(params UIElement[] items)
    {
        var page = new StackPanel { Spacing = 12, Padding = new(0, 0, 12, 18) };
        foreach (var item in items) page.Children.Add(item);
        return new ScrollViewer { Content = page };
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () =>
        {
            if (requesting || libraryBusy) return false;
            bool dirty = profileName.Text != (editing?.Name ?? "") || !draft.SequenceEqual(editing?.Steps ?? []);
            return (!dirty && state?.Busy == null && state?.Held.Length is not > 0 && battery == null)
                || await ConfirmAsync("Close Bluetooth?",
                    "Closing discards draft edits, cancels pending actions and releases this window’s sessions. Windows pairings are not removed.", "Close");
        };
        AutomationProperties.SetName(search, "Filter paired devices");
        AutomationProperties.SetName(filter, "Device category");
        AutomationProperties.SetName(paired, "Paired endpoint, transport, connection and battery");
        paired.SelectionChanged += (_, _) => ShowSelection();
        filter.SelectionChanged += (_, _) => FilterDevices();
        search.TextChanged += (_, _) => FilterDevices();
        poll.Tick += async (_, _) =>
        {
            if (!requesting && !confirming && battery == null) await GuardAsync(() => SendAsync(new { op = "state" }));
        };
        job.MaxWidth = 175;
        job.VerticalAlignment = VerticalAlignment.Center;
        progress.Children.Add(new ProgressRing { Width = 20, Height = 20, IsActive = true });
        progress.Children.Add(job);
        progress.Children.Add(ActionButton("Cancel", CancelAsync));
        progress.Visibility = Visibility.Collapsed;
        var actions = Bar(progress, ActionButton("Refresh", RefreshAsync, true));
        var query = new Grid { ColumnSpacing = 8 };
        query.ColumnDefinitions.Add(new ColumnDefinition());
        query.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(filter, 1);
        query.Children.Add(search);
        query.Children.Add(filter);
        var devices = BluetoothPage(
            Card(new StackPanel { Spacing = 7, Children = { radio, summary,
                Bar(autoRefresh, ActionButton("Pair in Windows", () => SettingsAsync("ms-settings:bluetooth"))), warnings } }),
            Card(new StackPanel { Spacing = 10, Children = { query, shownCount, empty, paired } }),
            details);
        autoRefresh.Checked += (_, _) => automatic.Start();
        autoRefresh.Unchecked += (_, _) => automatic.Stop();
        automatic.Tick += async (_, _) =>
        {
            if (devices.Visibility == Visibility.Visible && !Busy) await GuardAsync(RefreshAsync);
        };
        AddAccelerator(VirtualKey.F5, VirtualKeyModifiers.None, async () => await GuardAsync(RefreshAsync));
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (activityPage.Visibility == Visibility.Visible)
            {
                activityQuery.Focus(FocusState.Keyboard);
                activityQuery.SelectAll();
                return;
            }
            if (profilesPage.Visibility == Visibility.Visible)
            {
                profileSearch.Focus(FocusState.Keyboard);
                profileSearch.SelectAll();
                return;
            }
            GoTo(0);
            search.Focus(FocusState.Keyboard);
            search.SelectAll();
        });
        AddPage("Devices", "\uE702", devices, commands: actions);
        BuildProfiles(actions);
        AddPage("Sessions", "\uE968", BluetoothPage(
            Card(new StackPanel { Spacing = 9, Children =
            {
                Heading("Held by this window"),
                Body("Release ends this app’s request only. Other apps or Windows can stay connected. Closing this window releases all its sessions."),
                heldList
            } }), results), commands: actions);
        AddPage("Pair & settings", "\uE713", BluetoothPage(
            Card(new StackPanel { Spacing = 9, Children =
            {
                Heading("Pair in Windows"),
                Body("Turn Bluetooth on in Settings. Put the accessory in pairing mode, choose Add device, then compare any codes on both devices. Return here and refresh."),
                Bar(ActionButton("Open Bluetooth settings", () => SettingsAsync("ms-settings:bluetooth"), true),
                    ActionButton("Connected devices", () => SettingsAsync("ms-settings:connecteddevices")))
            } }),
            Card(new StackPanel { Spacing = 9, Children =
            {
                Heading("Sound input and output"),
                Body("Choose headsets, microphones and speakers in Windows. Receive audio lets compatible phones play to this PC; it does not route PC audio to headphones."),
                ActionButton("Open Sound settings", () => SettingsAsync("ms-settings:sound"))
            } }),
            Card(new StackPanel { Spacing = 9, Children =
            {
                Heading("Battery, access and privacy"),
                Body("Windows levels can be cached even when disconnected. Reading the standard GATT Battery Service may connect briefly. Not every device reports battery level. Check Windows permissions, power and pairing if access fails."),
                Body("Re-pairing can change a Windows ID. Replace unavailable profile steps before applying. Local activity is discarded when this window closes.")
            } })), commands: actions);
        BuildActivity(actions);
        FilterDevices();
        ShowSessions();
    }

    private static async Task SettingsAsync(string uri)
    {
        if (!await Launcher.LaunchUriAsync(new Uri(uri))) throw new InvalidOperationException("Open Settings manually with Win+I.");
    }

    private Task RefreshAsync()
    {
        if (Busy) { Notify("Finish or cancel the current Bluetooth action first."); return Task.CompletedTask; }
        return SendAsync(new { op = "refresh" });
    }

    private async Task CancelAsync()
    {
        if (battery != null) battery.Cancel();
        else if (state?.Busy != null) await SendAsync(new { op = "cancel" });
    }

    private void Progress()
    {
        job.Text = battery != null ? "Reading GATT battery" : state?.Busy ?? "";
        progress.Visibility = ShowIf(job.Text.Length > 0);
    }

    private async Task SendAsync(object request)
    {
        if (requesting) throw new InvalidOperationException("Wait for the current Bluetooth request and retry.");
        requesting = true;
        try
        {
            var next = (await CallAsync(request)).Deserialize<State>(JsonSerializerOptions.Web)
                ?? throw new InvalidDataException("No Bluetooth state returned.");
            var old = state;
            state = next;
            Progress();
            if (next.Radio != null)
            {
                radio.Text = $"Radio: {next.Radio}";
                summary.Text = $"{next.Devices.Length} endpoints   ·   {next.Devices.Count(d => d.Connection == "Connected")} connected   ·   " +
                    $"{next.Devices.Count(d => d.Low)} low battery   ·   Snapshot {DateTime.Now.AddSeconds(-(next.Age ?? 0)):T}";
            }
            warnings.IsOpen = next.Warnings.Length > 0;
            warnings.Message = string.Join("\n", next.Warnings);
            bool changed = old == null || old.Radio != next.Radio || !old.Devices.SequenceEqual(next.Devices);
            if (changed)
            {
                FilterDevices();
                UpdateProfileChoices();
            }
            if (old == null || !old.Held.SequenceEqual(next.Held) || !old.Results.SequenceEqual(next.Results) || old.ResultAt != next.ResultAt)
            {
                ShowSessions();
                ShowSelection();
            }
            if (activityPage.Visibility == Visibility.Visible && activityRevision != next.Revision)
                await LoadActivityAsync();
            poll.Stop();
            if (next.Busy != null || next.Held.Length > 0 || next.Devices.Any(d => d.Direct.HasValue && !d.Stale))
            {
                poll.Interval = TimeSpan.FromMilliseconds(next.Busy != null ? 350 : 2000);
                poll.Start();
            }
        }
        catch
        {
            poll.Stop();
            autoRefresh.IsChecked = false;
            if (state != null) state = state with { Busy = null };
            Progress();
            throw;
        }
        finally { requesting = false; }
    }

    private static string Percent(int? value) => value.HasValue ? $"{value}%" : "Not reported";
    private static string ActionName(string action) => action switch
    {
        "KeepLe" => "Keep LE link",
        "ReceiveAudio" => "Receive audio",
        "Check" => "Check only",
        "Release" => "Release session",
        _ => throw new InvalidDataException("Unsupported device action.")
    };

    private void FilterDevices()
    {
        var selected = visible.ElementAtOrDefault(paired.SelectedIndex)?.Key;
        string query = search.Text.Trim();
        visible = (state?.Devices ?? []).Where(d =>
            (filter.SelectedIndex switch
            {
                1 => d.Connection == "Connected",
                2 => d.Key.Kind == "Classic",
                3 => d.Key.Kind == "Le",
                4 => d.Low,
                _ => true
            }) && new[] { d.Name, d.Identity, d.Key.Id }.Any(s => s.Contains(query, StringComparison.OrdinalIgnoreCase))).ToArray();
        paired.ItemsSource = visible.Select(d => $"{d.Name}   ·   {d.Transport}   ·   {d.Connection}   ·   {Percent(d.Level)}" +
            (d.Direct.HasValue && !d.Stale ? " (GATT)" : "")).ToArray();
        paired.SelectedIndex = visible.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(visible, d => d.Key == selected));
        shownCount.Text = $"{visible.Length} of {state?.Devices.Length ?? 0} paired endpoints   ·   Name, transport, connection and battery";
        shownCount.Visibility = ShowIf(state?.Radio != null);
        paired.Visibility = ShowIf(visible.Length > 0);
        empty.Visibility = ShowIf(visible.Length == 0);
        empty.Text = state?.Radio == null ? "No snapshot yet. Refresh to read the paired list." :
            state.Devices.Length == 0 ? "No paired endpoints reported. Pair in Windows, then refresh." : "No matches. Clear the search or select All devices.";
        ShowSelection();
    }

    private void ShowSelection()
    {
        details.Children.Clear();
        if (visible.ElementAtOrDefault(paired.SelectedIndex) is not Device d) return;
        var held = state?.Held.FirstOrDefault(h => h.Step.Key == d.Key);
        var identity = Body($"{d.Transport}   ·   {d.Connection}   ·   {d.Identity}" +
            (d.Identity == d.Key.Id ? "" : $"\nWindows ID: {d.Key.Id}"));
        identity.IsTextSelectionEnabled = true;
        var panel = new StackPanel { Spacing = 10, Children = { Heading(d.Name), identity,
            Body($"Windows battery: {Percent(d.WindowsLevel)}   ·   GATT: {(d.Direct.HasValue ? Percent(d.Direct) : "Not read")}" +
                (d.Stale ? " (stale; using Windows)" : d.DirectMinutes is int minutes
                    ? minutes == 0 ? " · just read" : $" · {minutes} min ago" : "") + (d.Low ? "   ·   Low battery" : "")),
            Body(d.Control switch
            {
                "KeepLe" => "Maintain a GATT link while this app stays open. A waiting request is not an active connection and can use battery.",
                "ReceiveAudio" => "Receive this source’s audio on this PC. This does not send PC audio to headphones.",
                _ => "Windows manages this connection. Pair or change its audio route in Windows settings."
            }) } };
        if (d.Level is int level)
        {
            var meter = new ProgressBar { Maximum = 100, Value = level };
            AutomationProperties.SetName(meter, $"{d.Name} battery: {level}%");
            panel.Children.Add(meter);
        }
        if (held != null) panel.Children.Add(Label($"App session: {held.State}"));
        var controls = Bar();
        if (d.Key.Kind == "Le") controls.Children.Add(ActionButton("Read GATT battery", () => ReadBatteryAsync(d)));
        if (held != null) controls.Children.Add(ActionButton("Release session",
            () => ReviewAsync(new("Release", [held.Step with { Action = "Release" }]))));
        if (d.Control is string action && (held == null || held.Retry))
            controls.Children.Add(ActionButton(ActionName(action), () => ReviewAsync(new("Device action", [new(d.Key, d.Name, action)])), true));
        else if (d.Control == null) controls.Children.Add(ActionButton("Manage in Windows", () => SettingsAsync("ms-settings:bluetooth")));
        panel.Children.Add(controls);
        panel.Children.Add(Bar(ActionButton("Add to profile", () =>
        {
            var existing = draft.FindIndex(s => s.Key == d.Key);
            if (existing < 0) AddDeviceStep(d, d.Control ?? "Check");
            else ShowDraft(existing);
            ChooseProfileDevice(d.Key);
            GoTo(1);
            return Task.CompletedTask;
        }), ActionButton("Device history", () => OpenActivityAsync(d))));
        details.Children.Add(Card(panel));
    }

    private async Task ReviewAsync(Profile profile)
    {
        if (Busy) { Notify("Wait for the current task to finish."); return; }
        var steps = string.Join("\n", profile.Steps.Select(StepText));
        string notice = "Windows rechecks paired endpoints. Unavailable steps are skipped. Release affects this window only. Cancel skips remaining steps, not completed ones.";
        if (profile.Steps.Any(s => s.Action == "KeepLe")) notice += "\nLE links can use battery and retry while this app stays open.";
        if (profile.Steps.Any(s => s.Action == "ReceiveAudio")) notice += "\nIncoming audio plays on this PC; check volume first.";
        if (!await ConfirmDeviceAsync($"Apply {profile.Name}?", $"{notice}\n\n{steps}", "Apply now")) return;
        await SendAsync(new { op = "apply", profile, confirmed = true });
        GoTo(2);
    }

    private async Task<bool> ConfirmDeviceAsync(string title, string detail, string accept)
    {
        confirming = true;
        try { return await ConfirmAsync(title, detail, accept); }
        finally { confirming = false; }
    }

    private void ShowSessions()
    {
        heldList.Children.Clear();
        var sessions = state?.Held ?? [];
        if (sessions.Length == 0) heldList.Children.Add(Caption("No app-managed sessions."));
        foreach (var session in sessions)
        {
            var release = session.Step with { Action = "Release" };
            var buttons = Bar();
            if (session.Retry)
                buttons.Children.Add(ActionButton("Retry", () => ReviewAsync(new("Retry session", [session.Step]))));
            buttons.Children.Add(ActionButton("Release", () => ReviewAsync(new("Release", [release]))));
            heldList.Children.Add(Row(new FontIcon { Glyph = "\uE702" },
                Body($"{session.Step.Name}   ·   {session.State}\n{session.Step.Key.Id}"), buttons));
        }
        if (sessions.Length > 1)
            heldList.Children.Add(ActionButton("Release all", () => ReviewAsync(new("Release all",
                sessions.Select(h => h.Step with { Action = "Release" }).ToArray()))));
        results.Children.Clear();
        results.Children.Add(Heading(state?.ResultName is string name ? $"Latest actions · {name}" : "Latest actions"));
        if (state is { ResultAt: long at } report)
            results.Children.Add(Body($"{TimeLabel(at)}   ·   {report.Results.Length} steps   ·   {report.Results.Count(r => !r.Ok)} not completed. Refresh for a new Windows snapshot."));
        if (state?.Results.Length is not > 0) results.Children.Add(Caption("Results appear here after you apply a profile or device action."));
        foreach (var result in state?.Results ?? [])
            results.Children.Add(new InfoBar { IsOpen = true, IsClosable = false,
                Severity = result.Ok ? InfoBarSeverity.Success : InfoBarSeverity.Warning,
                Title = $"{result.Step.Name} · {ActionName(result.Step.Action)}", Message = result.Message });
    }

    private async Task ReadBatteryAsync(Device device)
    {
        if (Busy) { Notify("Finish the current operation first."); return; }
        if (!await ConfirmDeviceAsync("Read the standard battery service?",
            $"{device.Name} · {device.Identity}\nWindows may connect briefly and ask for access. A direct reading takes priority for five minutes.",
            "Read battery")) return;
        using var cancel = new CancellationTokenSource(TimeSpan.FromSeconds(20));
        battery = cancel;
        Progress();
        poll.Stop();
        try
        {
            var level = await GattLevelAsync(device.Key.Id, cancel.Token);
            await SendAsync(new { op = "battery", key = device.Key, level });
            Notify($"GATT battery: {level}%", InfoBarSeverity.Success);
        }
        catch (OperationCanceledException) { Notify("Battery read cancelled or timed out."); }
        finally
        {
            battery = null;
            Progress();
            if (state?.Held.Length > 0 || state?.Devices.Any(d => d.Direct.HasValue && !d.Stale) == true) poll.Start();
        }
    }

    private static async Task<int> GattLevelAsync(string id, CancellationToken token)
    {
        // Initiate access on the WinUI apartment so Windows can present its consent prompt.
        using var device = await BluetoothLEDevice.FromIdAsync(id).AsTask(token)
            ?? throw new InvalidOperationException("Windows could not access the device. Check range and permissions.");
        if (!device.DeviceInformation.Pairing.IsPaired) throw new InvalidOperationException("This endpoint is no longer paired.");
        var services = await device.GetGattServicesForUuidAsync(GattServiceUuids.Battery, BluetoothCacheMode.Uncached).AsTask(token);
        if (services.Status != GattCommunicationStatus.Success)
            throw new InvalidOperationException($"Windows could not access the battery service: {services.Status}.");
        try
        {
            foreach (var service in services.Services)
            {
                var levels = await service.GetCharacteristicsForUuidAsync(GattCharacteristicUuids.BatteryLevel,
                    BluetoothCacheMode.Uncached).AsTask(token);
                if (levels.Status != GattCommunicationStatus.Success || levels.Characteristics.Count == 0) continue;
                foreach (var characteristic in levels.Characteristics)
                {
                    var reading = await characteristic.ReadValueAsync(BluetoothCacheMode.Uncached).AsTask(token);
                    if (reading.Status != GattCommunicationStatus.Success || reading.Value.Length != 1) continue;
                    using var reader = DataReader.FromBuffer(reading.Value);
                    var value = reader.ReadByte();
                    if (value <= 100) return value;
                }
            }
            throw new InvalidOperationException("No readable standard battery level was reported.");
        }
        finally { foreach (var service in services.Services) service.Dispose(); }
    }

    partial void OnPreviewClosed()
    {
        automatic.Stop();
        poll.Stop();
        battery?.Cancel();
    }
}
