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
    private readonly TextBlock radio = Heading("Windows Bluetooth");
    private readonly TextBlock summary = Hint("Paired Classic and Low Energy endpoints only. No nearby device discovery.");
    private readonly InfoBar warnings = new() { Severity = InfoBarSeverity.Warning, IsClosable = false };
    private readonly TextBox search = new() { PlaceholderText = "Search name, address or endpoint" };
    private readonly ComboBox filter = new() { ItemsSource = new[] { "All devices", "Connected", "Classic", "Low Energy", "Battery ≤ 20%" }, SelectedIndex = 0 };
    private readonly CheckBox autoRefresh = new() { Content = "Refresh every 30 seconds" };
    private readonly Border empty = new(), deviceWorkspace = new();
    private readonly TextBlock shownCount = Caption("");
    private readonly ListView paired = new() { MaxHeight = 412, SelectionMode = ListViewSelectionMode.Single };
    private readonly StackPanel details = new() { Spacing = 10 };
    private readonly StackPanel heldList = new() { Spacing = 10 };
    private readonly StackPanel results = new() { Spacing = 8 };
    private readonly Panel progress = RustyUi.Toolbar();
    private readonly TextBlock job = Caption("");
    private State? state;
    private Device[] visible = [];
    private bool requesting, confirming;
    private CancellationTokenSource? battery;
    private bool Busy => requesting || confirming || state?.Busy != null || battery != null;

    private static StackPanel Stack(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 8 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static TextBlock Body(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static TextBlock TitleText(string text)
    {
        var title = Heading(text);
        title.TextWrapping = TextWrapping.Wrap;
        title.TextTrimming = TextTrimming.None;
        return title;
    }

    private static void Columns(ListView list, Grid heading)
    {
        list.ItemContainerStyle = StyleFor("ResultItem");
        heading.Margin = new(12, 2, 14, 5);
        list.Header = heading;
    }

    private static Grid Described(Grid row, string description)
    {
        AutomationProperties.SetName(row, description);
        ToolTipService.SetToolTip(row, description);
        return row;
    }

    private static StackPanel TwoLines(string title, string detail, bool numeric = false)
    {
        var lines = Stack(RustyUi.Cell(title, numeric), RustyUi.Cell(detail, numeric, true));
        lines.Spacing = 2;
        return lines;
    }

    private static ScrollViewer BluetoothPage(params UIElement[] items)
    {
        var page = Stack(items);
        page.Spacing = 12;
        page.Padding = new(0, 0, 8, 12);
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
        Columns(paired, DeviceColumns(Caption("Paired device"), Caption("Connection"), RustyUi.Cell("Battery", true, true)));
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
        var refresh = ActionButton("Refresh", RefreshAsync, true);
        ToolTipService.SetToolTip(refresh, "Refresh paired devices (F5)");
        var actions = RustyUi.Toolbar(progress, refresh);
        filter.HorizontalAlignment = HorizontalAlignment.Stretch;
        var snapshot = RustyUi.Pair(Stack(radio, summary), RustyUi.Toolbar(autoRefresh,
            ActionButton("Pair in Windows", () => SettingsAsync("ms-settings:bluetooth"))), 735, 1.08);
        var inventory = Card(Stack(shownCount, paired));
        inventory.VerticalAlignment = VerticalAlignment.Top;
        deviceWorkspace.Child = RustyUi.Pair(inventory, details, 795, 1.32);
        var devices = BluetoothPage(Card(Stack(snapshot, warnings, RustyUi.Pair(search, filter, 435, 2.5))),
            empty, deviceWorkspace);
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
        var sessions = Stack(Heading("Held by this window"),
            Hint("Release ends only this app’s request. Windows or other apps may stay connected. Closing the window releases all its sessions."),
            heldList);
        AddPage("Sessions", "\uE968", BluetoothPage(RustyUi.Pair(sessions, results, 735)), commands: actions);
        var pairing = Card(Stack(Heading("Pair in Windows"),
            Body("Turn Bluetooth on in Settings. Put the accessory in pairing mode, choose Add device and compare any codes on both devices. Return here and refresh."),
            RustyUi.Toolbar(ActionButton("Open Bluetooth settings", () => SettingsAsync("ms-settings:bluetooth"), true),
                ActionButton("Connected devices", () => SettingsAsync("ms-settings:connecteddevices")))));
        var sound = Card(Stack(Heading("Sound input and output"),
            Body("Choose headsets, microphones and speakers in Windows. Receive audio lets compatible phones play to this PC. It doesn’t route PC audio to headphones."),
            ActionButton("Open Sound settings", () => SettingsAsync("ms-settings:sound"))));
        var privacy = Card(Stack(Heading("Battery, access and privacy"),
            Body("Windows levels can be cached even when disconnected. Reading the standard GATT Battery Service may connect briefly. Not every device reports a level. Check Windows permissions, power and pairing if access fails."),
            Hint("Re-pairing can change a Windows ID. Replace unavailable profile steps before applying. Local activity is discarded when this window closes.")));
        AddPage("Pair & settings", "\uE713", BluetoothPage(RustyUi.Pair(pairing, sound, 720), privacy), commands: actions);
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
        ToolTipService.SetToolTip(job, job.Text);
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

    private static Grid DeviceColumns(FrameworkElement device, FrameworkElement connection, FrameworkElement level) =>
        RustyUi.Cells((device, 1.65), (connection, 1.12), (level, .92));

    private static Grid DeviceRow(Device device)
    {
        bool direct = device.Direct.HasValue && !device.Stale;
        string source = direct ? "GATT" : "Windows";
        FrameworkElement level = device.Level == null
            ? RustyUi.Cell("—", true, true)
            : TwoLines(Percent(device.Level), device.Low ? $"Low · {source}" : source, true);
        var row = DeviceColumns(TwoLines(device.Name, device.Transport), RustyUi.Cell(device.Connection), level);
        return Described(row, $"{device.Name} · {device.Transport} · {device.Connection} · Battery: {Percent(device.Level)}" +
            (device.Level.HasValue ? $" ({source})" : "") + (device.Low ? " · Low battery" : ""));
    }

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
        paired.ItemsSource = visible.Select(DeviceRow).ToArray();
        paired.SelectedIndex = visible.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(visible, d => d.Key == selected));
        shownCount.Text = $"{visible.Length} of {state?.Devices.Length ?? 0} paired endpoints";
        deviceWorkspace.Visibility = ShowIf(visible.Length > 0);
        empty.Visibility = ShowIf(visible.Length == 0);
        if (visible.Length == 0)
            empty.Child = state?.Radio == null
                ? RustyUi.Empty("\uE702", "Read paired devices", "Refresh (F5) to see connection status, battery levels and available actions.")
                : state.Devices.Length == 0
                    ? RustyUi.Empty("\uE702", "No paired endpoints", "Pair a device in Windows, then refresh this list.")
                    : RustyUi.Empty("\uE721", "No matching devices", "Clear the search or select All devices.");
        ShowSelection();
    }

    private void ShowSelection()
    {
        details.Children.Clear();
        if (visible.ElementAtOrDefault(paired.SelectedIndex) is not Device d) return;
        var held = state?.Held.FirstOrDefault(h => h.Step.Key == d.Key);
        var identity = Hint((d.Identity == d.Key.Id ? "" : $"Address: {d.Identity}\n") + $"Windows ID: {d.Key.Id}");
        identity.IsTextSelectionEnabled = true;
        var panel = Stack(TitleText(d.Name), RustyUi.Toolbar(RustyUi.Badge(d.Connection), RustyUi.Badge(d.Transport)));
        if (held != null) panel.Children.Add(Body($"App session: {held.State}"));
        panel.Children.Add(Hint(d.Control switch
        {
            "KeepLe" => "Maintain a GATT link while this app stays open. A waiting request isn’t an active connection and can use battery.",
            "ReceiveAudio" => "Receive this source’s audio on this PC. This doesn’t send PC audio to headphones.",
            _ => "Windows manages this connection. Pair or change its audio route in Windows settings."
        }));
        var controls = RustyUi.Toolbar();
        if (d.Control is string action && (held == null || held.Retry))
            controls.Children.Add(ActionButton(ActionName(action), () => ReviewAsync(new("Device action", [new(d.Key, d.Name, action)])), true));
        else if (d.Control == null) controls.Children.Add(ActionButton("Manage in Windows", () => SettingsAsync("ms-settings:bluetooth")));
        if (held != null) controls.Children.Add(ActionButton("Release session",
            () => ReviewAsync(new("Release", [held.Step with { Action = "Release" }]))));
        panel.Children.Add(controls);
        var batteryInfo = Stack(RustyUi.Cells((Body(d.Low ? "Low battery" : "Battery"), 1.25),
            (RustyUi.Cell(Percent(d.Level), numeric: true), 1)));
        if (d.Level is int level)
        {
            var meter = new ProgressBar { Maximum = 100, Value = level };
            AutomationProperties.SetName(meter, $"{d.Name} battery: {level}%");
            batteryInfo.Children.Add(meter);
        }
        if (d.Key.Kind == "Le")
        {
            string freshness = d.Stale ? "Stale · using Windows" : d.DirectMinutes is int minutes
                ? minutes == 0 ? "Just read" : $"{minutes} min ago" : "";
            batteryInfo.Children.Add(RustyUi.Cells((Caption("Windows"), 1.25), (RustyUi.Cell(Percent(d.WindowsLevel), true, true), 1)));
            batteryInfo.Children.Add(RustyUi.Cells((Caption("GATT"), 1.25),
                (RustyUi.Cell(d.Direct.HasValue ? Percent(d.Direct) : "Not read", true, true), 1)));
            if (freshness.Length > 0) batteryInfo.Children.Add(Hint($"GATT: {freshness}"));
            batteryInfo.Children.Add(ActionButton("Read GATT battery", () => ReadBatteryAsync(d)));
        }
        else batteryInfo.Children.Add(Hint("Windows reading · May be cached"));
        panel.Children.Add(RustyUi.Inset(batteryInfo));
        panel.Children.Add(RustyUi.Toolbar(ActionButton("Add to profile", () =>
        {
            var existing = draft.FindIndex(s => s.Key == d.Key);
            if (existing < 0) AddDeviceStep(d, d.Control ?? "Check");
            else ShowDraft(existing);
            ChooseProfileDevice(d.Key);
            GoTo(1);
            return Task.CompletedTask;
        }), ActionButton("Device history", () => OpenActivityAsync(d))));
        panel.Children.Add(identity);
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
        if (sessions.Length == 0)
            heldList.Children.Add(RustyUi.Empty("\uE702", "No sessions held", "Keep an LE link or receive audio from a compatible device to manage the request here."));
        if (sessions.Length > 1)
            heldList.Children.Add(ActionButton("Release all", () => ReviewAsync(new("Release all",
                sessions.Select(h => h.Step with { Action = "Release" }).ToArray()))));
        foreach (var session in sessions)
        {
            var release = session.Step with { Action = "Release" };
            var buttons = RustyUi.Toolbar();
            if (session.Retry)
                buttons.Children.Add(ActionButton("Retry", () => ReviewAsync(new("Retry session", [session.Step]))));
            buttons.Children.Add(ActionButton("Release", () => ReviewAsync(new("Release", [release]))));
            var id = Hint(session.Step.Key.Id);
            id.IsTextSelectionEnabled = true;
            heldList.Children.Add(Card(Stack(TitleText(session.Step.Name), Body(session.State), id, buttons)));
        }
        results.Children.Clear();
        results.Children.Add(TitleText(state?.ResultName is string name ? $"Latest actions · {name}" : "Latest actions"));
        if (state is { ResultAt: long at } report)
            results.Children.Add(Hint($"{TimeLabel(at)}   ·   {report.Results.Length} steps   ·   {report.Results.Count(r => !r.Ok)} not completed. Refresh for a new Windows snapshot."));
        if (state?.Results.Length is not > 0)
            results.Children.Add(RustyUi.Empty("\uE8FD", "No results yet", "Apply a profile or a device action to see which steps completed."));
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
