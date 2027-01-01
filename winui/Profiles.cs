using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly StackPanel library = new() { Spacing = 10 };
    private readonly ListView savedList = new() { MaxHeight = 175, SelectionMode = ListViewSelectionMode.Single };
    private readonly Grid profilesPage = new();
    private readonly TextBox profileSearch = new() { Header = "Find paired devices", PlaceholderText = "Name, address or endpoint ID" };
    private readonly TextBlock editorTitle = TitleText("New profile");
    private readonly TextBlock savedTitle = TitleText("Saved profiles");
    private readonly TextBox savedSearch = new() { Header = "Search saved profiles", PlaceholderText = "Profile, device or action" };
    private readonly TextBlock availability = Hint("");
    private readonly TextBlock stepIdentity = Hint("");
    private readonly Panel stepTools = RustyUi.Toolbar();
    private readonly TextBox profileName = new() { Header = "Profile name", PlaceholderText = "Desk setup", MaxLength = 48 };
    private readonly ComboBox profileTarget = new() { Header = "Paired device", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox profileAction = new() { Header = "Action", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ListView stepList = new() { MaxHeight = 180, SelectionMode = ListViewSelectionMode.Single };
    private readonly List<Step> draft = [];
    private Device[] candidates = [];
    private Profile[] savedProfiles = [], matching = [];
    private string[] profileChoices = [];
    private Profile? editing;
    private bool profilesLoaded, libraryBusy, refreshingDraft, refreshingLibrary;

    private void BuildProfiles(Panel actions)
    {
        AutomationProperties.SetName(stepList, "Profile steps in the order they will run");
        AutomationProperties.SetName(savedList, "Saved profiles and number of steps");
        Columns(stepList, StepColumns(RustyUi.Cell("#", true, true), Caption("Device"), Caption("Action")));
        Columns(savedList, ProfileRow("Profile", "Steps", true));
        stepIdentity.IsTextSelectionEnabled = true;
        profileTarget.PlaceholderText = "Refresh to load paired devices";
        profileTarget.SelectionChanged += (_, _) => UpdateActions();
        profileSearch.TextChanged += (_, _) => UpdateProfileChoices();
        savedSearch.TextChanged += (_, _) => ShowLibrary();
        savedList.SelectionChanged += (_, _) =>
        {
            if (!refreshingLibrary) ShowSavedProfile();
        };
        stepList.SelectionChanged += (_, _) =>
        {
            if (!refreshingDraft && draft.ElementAtOrDefault(stepList.SelectedIndex) is Step step)
            {
                stepIdentity.Text = step.Key.Id;
                stepIdentity.Visibility = Visibility.Visible;
                ChooseProfileDevice(step.Key);
            }
        };
        stepTools.Children.Add(StepButton("Move up", -1));
        stepTools.Children.Add(StepButton("Move down", 1));
        stepTools.Children.Add(StepButton("Remove step", 0));
        var add = ActionButton("Add or update step", () =>
        {
            var device = candidates.ElementAtOrDefault(profileTarget.SelectedIndex);
            if (device == null || profileChoices.ElementAtOrDefault(profileAction.SelectedIndex) is not string action)
                throw new InvalidOperationException("Refresh and choose a paired endpoint and an action first.");
            AddDeviceStep(device, action);
            return Task.CompletedTask;
        });
        var editor = Card(Stack(editorTitle, profileName, profileSearch, RustyUi.Pair(profileTarget, profileAction, 405, 1.4),
            add, availability, stepList, stepIdentity, stepTools,
            RustyUi.Toolbar(ActionButton("Save profile", SaveProfileAsync, true), ActionButton("New draft", () => LoadDraftAsync(null))),
            Hint("Saving doesn’t connect. Names and Windows IDs, which can contain hardware addresses, stay in the local profile.")));
        var saved = Stack(Card(Stack(RustyUi.Toolbar(savedTitle, ActionButton("Reload saved profiles", ReloadLibraryAsync)),
            savedSearch, savedList)), library);
        editor.VerticalAlignment = VerticalAlignment.Top;
        profilesPage.Children.Add(BluetoothPage(RustyUi.Pair(editor, saved, 805, 1.15)));
        ShowDraft(-1);
        AddPage("Profiles", "\uE8FD", profilesPage, async () =>
        {
            if (!profilesLoaded && !libraryBusy) await LoadLibraryAsync(new { op = "profiles" });
        }, actions);
    }

    private void UpdateProfileChoices()
    {
        var selected = candidates.ElementAtOrDefault(profileTarget.SelectedIndex)?.Key;
        var action = profileChoices.ElementAtOrDefault(profileAction.SelectedIndex);
        string query = profileSearch.Text.Trim();
        candidates = (state?.Devices ?? []).Where(d => new[] { d.Name, d.Identity, d.Key.Id }
            .Any(value => value.Contains(query, StringComparison.OrdinalIgnoreCase))).ToArray();
        profileTarget.ItemsSource = candidates.Select(d => $"{d.Name} · {d.Transport} · {d.Identity}").ToArray();
        profileTarget.PlaceholderText = query.Length > 0 ? "No matches" : "Refresh to load paired devices";
        int index = Array.FindIndex(candidates, d => d.Key == selected);
        profileTarget.SelectedIndex = candidates.Length == 0 ? -1 : Math.Max(0, index);
        UpdateActions();
        int choice = Array.IndexOf(profileChoices, action);
        if (index >= 0 && choice >= 0) profileAction.SelectedIndex = choice;
        ShowDraft(stepList.SelectedIndex);
        if (profilesLoaded) ShowLibrary();
    }

    private void ChooseProfileDevice(Endpoint key)
    {
        if (candidates.All(d => d.Key != key)) profileSearch.Text = "";
        profileTarget.SelectedIndex = Array.FindIndex(candidates, d => d.Key == key);
        UpdateActions();
    }

    private void UpdateActions()
    {
        var device = candidates.ElementAtOrDefault(profileTarget.SelectedIndex);
        profileChoices = device == null ? [] : device.Control is string control ? ["Check", control, "Release"] : ["Check"];
        profileAction.ItemsSource = profileChoices.Select(ActionName).ToArray();
        var current = draft.FirstOrDefault(s => s.Key == device?.Key);
        profileAction.SelectedIndex = profileChoices.Length == 0 ? -1 : Math.Max(0, Array.IndexOf(profileChoices, current?.Action));
    }

    private Button StepButton(string label, int direction) => ActionButton(label, () =>
    {
        int index = stepList.SelectedIndex;
        if (index < 0) { Notify("Select a step to change."); return Task.CompletedTask; }
        int target = index + direction;
        if (target < 0 || target >= draft.Count) return Task.CompletedTask;
        if (direction == 0) draft.RemoveAt(index);
        else (draft[index], draft[target]) = (draft[target], draft[index]);
        ShowDraft(target);
        return Task.CompletedTask;
    });

    private (string name, string note) StepInfo(Step step)
    {
        var device = state?.Devices.FirstOrDefault(d => d.Key == step.Key);
        var note = step.Action == "Release" ? "This app only" : state?.Radio == null ? "Not checked" :
            device == null || (step.Action != "Check" && device.Control != step.Action) ? "Unavailable" : device.Connection;
        return (device?.Name ?? step.Name, note);
    }

    private string StepText(Step step)
    {
        var (name, note) = StepInfo(step);
        return $"{ActionName(step.Action)} · {name} · {step.Key.Kind} · {note} · {step.Key.Id}";
    }

    private static Grid StepColumns(FrameworkElement number, FrameworkElement device, FrameworkElement action) =>
        RustyUi.Cells((number, .28), (device, 2), (action, 1.6));

    private Grid DraftRow(Step step, int index)
    {
        var (name, note) = StepInfo(step);
        var cells = StepColumns(RustyUi.Cell($"{index + 1}", true, true), TwoLines(name, step.Key.Kind),
            TwoLines(ActionName(step.Action), note));
        return Described(cells, $"{index + 1}. {StepText(step)}");
    }

    private void ShowDraft(int select)
    {
        refreshingDraft = true;
        try
        {
            stepList.ItemsSource = draft.Select(DraftRow).ToArray();
            stepList.SelectedIndex = Math.Min(draft.Count - 1, select);
            stepIdentity.Text = draft.ElementAtOrDefault(stepList.SelectedIndex)?.Key.Id ?? "";
            stepIdentity.Visibility = ShowIf(stepIdentity.Text.Length > 0);
            stepList.Visibility = stepTools.Visibility = ShowIf(draft.Count > 0);
            if (stepList.IsLoaded && stepList.SelectedItem != null) stepList.ScrollIntoView(stepList.SelectedItem);
            availability.Text = draft.Count == 0
                ? "One action per endpoint · Refresh to load paired devices, then add up to 32 steps."
                : $"{draft.Count}/32 steps · Select to edit. Unavailable endpoints are skipped when applying.";
        }
        finally { refreshingDraft = false; }
    }

    private void AddDeviceStep(Device device, string action)
    {
        int index = draft.FindIndex(s => s.Key == device.Key);
        var step = new Step(device.Key, device.Name, action);
        if (index < 0)
        {
            if (draft.Count >= 32) throw new InvalidOperationException("A profile can contain at most 32 steps.");
            index = draft.Count;
            draft.Add(step);
        }
        else draft[index] = step;
        ShowDraft(index);
    }

    private async Task LoadDraftAsync(Profile? profile)
    {
        if ((profileName.Text != (editing?.Name ?? "") || !draft.SequenceEqual(editing?.Steps ?? []))
            && !await ConfirmAsync("Discard unsaved changes?", "The current draft will be replaced. Saved profiles and sessions are unaffected.", "Discard")) return;
        SetDraft(profile);
    }

    private void SetDraft(Profile? profile)
    {
        editing = profile;
        editorTitle.Text = profile == null ? "New profile" : $"Editing {profile.Name}";
        profileName.Text = profile?.Name ?? "";
        draft.Clear();
        if (profile != null) draft.AddRange(profile.Steps);
        ShowDraft(0);
        if (draft.Count != 0) ChooseProfileDevice(draft[0].Key);
        else UpdateActions();
    }

    private async Task SaveProfileAsync()
    {
        var profile = new Profile(profileName.Text.Trim(), draft.ToArray());
        var original = editing;
        await LoadLibraryAsync(new { op = "save", profile, original });
        if (editing == original)
        {
            if (profileName.Text.Trim() == profile.Name && draft.SequenceEqual(profile.Steps)) SetDraft(null);
            else editing = profile;
        }
        Notify($"Saved {profile.Name} locally. No device actions ran.", InfoBarSeverity.Success);
    }

    private async Task ReloadLibraryAsync()
    {
        await LoadLibraryAsync(new { op = "profiles" });
        if (editing is { } old && !savedProfiles.Any(p => p.Name == old.Name && p.Steps.SequenceEqual(old.Steps)))
        {
            editing = null;
            editorTitle.Text = "Unsaved copy";
            Notify("The saved version changed. Your draft is intact. Use a new name or edit the reloaded profile.", InfoBarSeverity.Warning);
        }
        else Notify("Reloaded saved profiles. Your draft is unchanged.");
    }

    private async Task LoadLibraryAsync(object request)
    {
        if (libraryBusy) throw new InvalidOperationException("Wait for the current profile change.");
        libraryBusy = true;
        Profile[] rows;
        try
        {
            rows = (await CallAsync(request)).Deserialize<Profile[]>(JsonSerializerOptions.Web)
                ?? throw new InvalidDataException("Cannot read Bluetooth profiles.");
        }
        finally { libraryBusy = false; }
        profilesLoaded = true;
        savedProfiles = rows;
        ShowLibrary();
    }

    private void ShowLibrary()
    {
        var selected = matching.ElementAtOrDefault(savedList.SelectedIndex)?.Name;
        savedTitle.Text = $"Saved profiles · {savedProfiles.Length}/24";
        string query = savedSearch.Text.Trim();
        bool Match(string value) => value.Contains(query, StringComparison.OrdinalIgnoreCase);
        matching = savedProfiles.Where(p => Match(p.Name) || p.Steps.Any(s => Match(StepText(s)))).ToArray();
        refreshingLibrary = true;
        try
        {
            savedList.ItemsSource = matching.Select(p =>
                Described(ProfileRow(p.Name, $"{p.Steps.Length}"), $"{p.Name} · {p.Steps.Length} steps")).ToArray();
            savedList.SelectedIndex = matching.Length == 0 ? -1 : Math.Max(0, Array.FindIndex(matching, p => p.Name == selected));
            savedList.Visibility = ShowIf(matching.Length != 0);
        }
        finally { refreshingLibrary = false; }
        ShowSavedProfile();
    }

    private static Grid ProfileRow(string name, string count, bool header = false) =>
        RustyUi.Cells((RustyUi.Cell(name, muted: header), 3), (RustyUi.Cell(count, true, header), 1));

    private void ShowSavedProfile()
    {
        library.Children.Clear();
        if (matching.ElementAtOrDefault(savedList.SelectedIndex) is not Profile profile)
        {
            library.Children.Add(matching.Length > 0
                ? RustyUi.Empty("\uE8FD", "Choose a profile", "Select a saved profile to review, edit or delete it.")
                : savedProfiles.Length == 0
                ? RustyUi.Empty("\uE8FD", "No saved profiles", "Add steps in the editor, then choose Save profile.")
                : RustyUi.Empty("\uE721", "No matching profiles", "Clear the search to see all saved profiles."));
            return;
        }
        var commands = RustyUi.Toolbar(ActionButton("Review & apply", () => ReviewAsync(profile), true),
            ActionButton("Edit", () => LoadDraftAsync(profile)), ActionButton("Delete", async () =>
            {
                if (!await ConfirmAsync($"Delete {profile.Name}?", "Existing app sessions are unaffected.", "Delete")) return;
                await LoadLibraryAsync(new { op = "delete", original = profile, confirmed = true });
                if (editing?.Name == profile.Name)
                {
                    editing = null;
                    editorTitle.Text = "Unsaved copy";
                }
            }));
        var steps = Stack();
        foreach (var step in profile.Steps)
        {
            var (name, note) = StepInfo(step);
            var identity = Hint($"{step.Key.Kind} · {step.Key.Id}");
            identity.IsTextSelectionEnabled = true;
            steps.Children.Add(Stack(Body($"{steps.Children.Count + 1}. {name}"),
                RustyUi.Cells((Body(ActionName(step.Action)), 1.3), (Hint(note), 1)), identity));
        }
        var scroll = new ScrollViewer { Content = steps, MaxHeight = 312 };
        AutomationProperties.SetName(scroll, $"Steps in {profile.Name}");
        library.Children.Add(Card(Stack(TitleText(profile.Name), commands, RustyUi.Inset(scroll))));
    }
}
