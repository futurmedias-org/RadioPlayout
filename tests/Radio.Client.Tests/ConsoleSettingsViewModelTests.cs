using System.IO;
using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Remote;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Section Console de la fenetre Parametres, sans UI : connexion immediate, apprentissage guide en trois etapes (delais injectes, horloge
/// manuelle), echec explique, annulation, numerotation des faders 3 a 16, test d'une regle, import / export, lecture seule pour l'animateur.
/// </summary>
public sealed class ConsoleSettingsViewModelTests
{
    private static readonly DateTime T0 = new(2026, 9, 24, 10, 0, 0, DateTimeKind.Utc);

    private sealed class Harness
    {
        public readonly ManualClock Clock = new(T0);
        public readonly List<string> Logs = new();
        public readonly StubDialogService Dialogs = new() { Answer = true };
        public readonly FakeConsoleActions Actions = new();
        public readonly ConsoleService Service;
        public readonly ConsoleSettingsViewModel Vm;
        public FakeConsoleLink? Link;
        /// <summary>Action a jouer une fois, au premier delai rencontre pendant l'etape donnee de l'apprentissage.</summary>
        public readonly Dictionary<int, Action<Harness>> AtStep = new();
        public int Delays;

        public Harness(ConsoleMapping? mapping = null, bool canEdit = true)
        {
            mapping ??= new ConsoleMapping();
            Service = new ConsoleService(mapping, o => Link = new FakeConsoleLink(o), a => a(), Logs.Add, Clock);
            Service.Actions = Actions;
            Vm = new ConsoleSettingsViewModel(mapping, Service, Dialogs, canEdit, Delay, () => Clock.UtcNow);
        }

        private Task Delay(TimeSpan d, CancellationToken ct)
        {
            ct.ThrowIfCancellationRequested();
            Delays++;
            Clock.Advance(d);
            if (AtStep.Remove(Vm.LearnStep, out var action)) action(this);
            return Task.CompletedTask;
        }

        public void Emit(byte[] bytes) => Link!.Emit(bytes, Clock.UtcNow);

        public void ConnectDhd()
        {
            Vm.SelectedDriver = ConsoleSettingsViewModel.Drivers.First(d => d.Driver == ConsoleDriver.DhdRm2200d);
            Vm.Host = "192.168.1.50";
            Vm.ConnectCommand.CanExecute(null).Should().BeTrue();
            Vm.ConnectCommand.Execute(null);
        }
    }

    [Fact]
    public async Task A_toggle_rule_is_learned_in_three_guided_steps_with_noise_filtered_out()
    {
        var h = new Harness();
        h.ConnectDhd();
        h.Vm.IsConnected.Should().BeTrue();
        h.Vm.ConnectionText.Should().StartWith("Connectée");
        h.Vm.AddRuleCommand.Execute(null);
        var rule = h.Vm.SelectedRule!;
        rule.Label.Should().Be("Fader 1 ouvert");
        rule.Channel.Should().Be(1);
        rule.Trigger = ConsoleSettingsViewModel.Triggers.First(t => t.Kind == ConsoleTriggerKind.Learned); // l'ancien apprentissage par l'exemple
        rule.IsLearned.Should().BeFalse();
        rule.TriggerText.Should().Be("– à apprendre");
        rule.ShowLearned.Should().BeTrue();
        string? step2 = null, step3 = null;
        h.AtStep[1] = x => { x.Emit(ConsoleFrames.KeepAlive); x.Emit(ConsoleFrames.Meter(1)); x.Emit(ConsoleFrames.KeepAlive); x.Emit(ConsoleFrames.Meter(2)); };
        h.AtStep[2] = x => { step2 = x.Vm.LearnInstruction; x.Emit(ConsoleFrames.KeepAlive); x.Emit(ConsoleFrames.Meter(7)); x.Emit(ConsoleFrames.Fader1On); x.Emit(ConsoleFrames.Fader1On); };
        h.AtStep[3] = x => { step3 = x.Vm.LearnInstruction; x.Emit(ConsoleFrames.Fader1On); x.Emit(ConsoleFrames.Fader1Off); };

        await h.Vm.LearnAsync(rule);

        h.Vm.IsLearning.Should().BeFalse();
        h.Vm.LearnStep.Should().Be(0);
        step2.Should().Be("2. Faites le geste maintenant : ouvrez le fader 1.");
        step3.Should().Be("3. Revenez au repos : refermez le fader 1.");
        rule.On.Should().NotBeNull();
        rule.On!.Matches(ConsoleFrames.Fader1On).Should().BeTrue();
        rule.Off!.Matches(ConsoleFrames.Fader1Off).Should().BeTrue();
        rule.TriggerText.Should().Be("✓ appris (2 états)");
        rule.OnCandidates.Should().ContainSingle();
        h.Vm.HasError.Should().BeFalse();
        h.Vm.Status.Should().StartWith("Déclencheur appris pour « Fader 1 ouvert » : activation 02 00 11 0E 00 01 01 01");
        h.Vm.Status.Should().Contain("repos 02 00 11 0E 00 01 01 00");
        h.Vm.BuildMapping().Rules.Single().OnHex.Should().Be(ConsoleHex.Compact(ConsoleFrames.Fader1On));
        h.Vm.IsDirty.Should().BeTrue();
    }

    [Fact]
    public async Task A_pulse_rule_learns_one_step_and_keeps_every_new_frame_as_a_candidate()
    {
        var h = new Harness();
        h.ConnectDhd();
        h.Vm.AddRuleCommand.Execute(null);
        var rule = h.Vm.SelectedRule!;
        rule.Trigger = ConsoleSettingsViewModel.Triggers.First(t => t.Kind == ConsoleTriggerKind.Learned);
        rule.Action = ConsoleSettingsViewModel.Actions.First(a => a.Action == ConsoleActionKind.Cartwall);
        rule.Mode = ConsoleSettingsViewModel.Modes.First(m => m.Mode == ConsoleRuleMode.Pulse);
        rule.ShowReleaseTest.Should().BeFalse();
        h.AtStep[2] = x => { x.Emit(ConsoleFrames.Button); x.Emit(ConsoleFrames.LiveButton); };
        await h.Vm.LearnAsync(rule);
        rule.OnCandidates.Should().HaveCount(2);
        rule.HasManyOnCandidates.Should().BeTrue();
        rule.On!.Matches(ConsoleFrames.Button).Should().BeTrue("la premiere trame nouvelle est retenue");
        rule.Off.Should().BeNull();
        h.Vm.Status.Should().Contain("2 trames nouvelles");
        rule.On = rule.OnCandidates[1];
        rule.OnHexText.Should().Be(ConsoleHex.Format(ConsoleFrames.LiveButton));
    }

    [Fact]
    public async Task Learning_without_a_new_frame_fails_with_an_explanation_and_can_be_cancelled()
    {
        var h = new Harness();
        h.ConnectDhd();
        h.Vm.AddRuleCommand.Execute(null);
        var rule = h.Vm.SelectedRule!;
        rule.Trigger = ConsoleSettingsViewModel.Triggers.First(t => t.Kind == ConsoleTriggerKind.Learned);
        h.AtStep[1] = x => x.Emit(ConsoleFrames.KeepAlive);
        h.AtStep[2] = x => x.Emit(ConsoleFrames.KeepAlive);
        await h.Vm.LearnAsync(rule);
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().StartWith("Aucune trame nouvelle pendant le geste (1 trame(s) reçue(s)");
        rule.IsLearned.Should().BeFalse();
        h.Delays.Should().BeGreaterThan(190, "le geste est attendu 20 s par pas de 100 ms");

        h.AtStep[2] = x => x.Vm.CancelLearnCommand.Execute(null);
        await h.Vm.LearnAsync(rule);
        h.Vm.Status.Should().Be("Apprentissage annulé.");
        h.Vm.IsLearning.Should().BeFalse();
        h.Vm.CancelLearnCommand.CanExecute(null).Should().BeFalse();
    }

    [Fact]
    public async Task Learning_needs_a_connected_console_and_recent_repeated_frames_count_as_noise()
    {
        var h = new Harness();
        h.Vm.AddRuleCommand.Execute(null);
        await h.Vm.LearnAsync(h.Vm.SelectedRule!);
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().StartWith("Connectez d'abord la console");

        h.ConnectDhd();
        for (int i = 0; i < 3; i++) { h.Clock.Advance(TimeSpan.FromSeconds(5)); h.Emit(ConsoleFrames.KeepAlive); }
        h.Clock.Advance(TimeSpan.FromSeconds(5));
        h.Emit(ConsoleFrames.Fader1On); // un geste isole juste avant : pas du bruit
        h.AtStep[2] = x => { x.Emit(ConsoleFrames.KeepAlive); x.Emit(ConsoleFrames.Fader1On); };
        await h.Vm.LearnAsync(h.Vm.SelectedRule!);
        h.Vm.HasError.Should().BeFalse();
        h.Vm.SelectedRule!.On!.Matches(ConsoleFrames.Fader1On).Should().BeTrue("le battement repete est filtre, le fader manipule une fois avant reste apprenable");
    }

    [Fact]
    public void Duplicate_for_faders_3_to_16_proposes_disabled_rules_from_faders_1_and_2()
    {
        var mapping = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "192.168.1.50" };
        mapping.Rules.Add(ConsoleFrames.Rule("Fader 1 ouvert", ConsoleActionKind.DeckAPlay, ConsoleFrames.Fader1On, ConsoleFrames.Fader1Off, channel: 1));
        var h = new Harness(mapping);
        h.Vm.DuplicateForFadersCommand.CanExecute(null).Should().BeFalse("il faut deux faders appris");
        h.Vm.Rules.Add(new ConsoleRuleViewModel(ConsoleFrames.Rule("Fader 2 ouvert", ConsoleActionKind.DeckBPlay, ConsoleFrames.Fader2On, ConsoleFrames.Fader2Off, channel: 2)));
        h.Vm.DuplicateForFadersCommand.CanExecute(null).Should().BeTrue();
        h.Vm.DuplicateForFadersCommand.Execute(null);
        h.Vm.Rules.Should().HaveCount(16);
        h.Vm.Status.Should().StartWith("14 règle(s) proposée(s) pour les faders 3 à 16 (octet 7, pas +1)");
        var fader9 = h.Vm.Rules.Single(r => r.Channel == 9);
        fader9.Label.Should().Be("Fader 9 ouvert");
        fader9.IsEnabled.Should().BeFalse();
        fader9.Action.Action.Should().Be(ConsoleActionKind.ServerTrigger);
        fader9.ServerKey.Should().Be("fader-9");
        fader9.On!.Bytes[6].Should().Be(9);
        fader9.On.Bytes[7].Should().Be(1);
        fader9.Off!.Bytes[6].Should().Be(9);
        fader9.Off.Bytes[7].Should().Be(0);
        h.Vm.DuplicateForFadersCommand.Execute(null);
        h.Vm.Status.Should().Be("Les faders 3 à 16 ont déjà une règle.");
        h.Vm.Validate().Should().BeEmpty();

        var odd = new Harness(mapping);
        odd.Vm.Rules.Add(new ConsoleRuleViewModel(ConsoleFrames.Rule("Fader 2 ouvert", ConsoleActionKind.DeckBPlay, ConsoleFrames.Block(2, 0x110E0001, 0x02, 0x02), channel: 2)));
        odd.Vm.DuplicateForFadersCommand.Execute(null);
        odd.Vm.HasError.Should().BeTrue();
        odd.Vm.Status.Should().Contain("plusieurs octets");
        odd.Vm.Rules.Should().HaveCount(2);
    }

    [Fact]
    public void Test_buttons_run_the_rule_through_the_service_with_the_same_guards()
    {
        var h = new Harness(ConsoleFrames.Mapping());
        var rule = h.Vm.Rules.First(r => r.Label == "Fader 2 ouvert");
        h.Vm.TestCommand.Execute(rule);
        h.Actions.Calls.Should().Equal("PlayDeck:B");
        h.Vm.Status.Should().StartWith("Console (test) : « Fader 2 ouvert » activé → Deck B : PLAY (suivi, FADE à la fermeture)");
        h.Vm.TestReleaseCommand.Execute(rule);
        h.Actions.Calls.Should().Equal("PlayDeck:B", "FadeDeck:B");
        h.Service.Actions = null;
        h.Vm.TestCommand.Execute(rule);
        h.Vm.Status.Should().EndWith("ignoré, aucune antenne ouverte sur ce poste");
    }

    [Fact]
    public void Export_then_import_round_trips_connection_and_rules()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-console-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        string file = Path.Combine(dir, "console.json");
        var source = new Harness(ConsoleFrames.Mapping());
        source.Dialogs.FileToSave = file;
        source.Vm.ExportCommand.Execute(null);
        File.Exists(file).Should().BeTrue();
        source.Vm.Status.Should().Contain("exportée");

        var target = new Harness();
        target.Vm.Rules.Should().BeEmpty();
        target.Dialogs.FileToPick = file;
        target.Vm.ImportCommand.Execute(null);
        target.Vm.Rules.Should().HaveCount(7);
        target.Vm.Host.Should().Be("192.168.1.50");
        target.Vm.SelectedDriver.Driver.Should().Be(ConsoleDriver.DhdRm2200d);
        target.Vm.Rules.First().On!.Matches(ConsoleFrames.Fader1On).Should().BeTrue();
        target.Vm.Status.Should().StartWith("7 règle(s) importée(s)");
        target.Vm.BuildMapping().ToJson().Should().Be(source.Vm.BuildMapping().ToJson());

        target.Dialogs.FileToPick = null;
        target.Vm.ImportCommand.Execute(null);
        target.Vm.Rules.Should().HaveCount(7, "import annule");
        source.Dialogs.FileToSave = null;
        source.Vm.ExportCommand.Execute(null);
        source.Vm.Status.Should().Be("Export annulé.");
        Directory.Delete(dir, recursive: true);
    }

    [Fact]
    public void Host_role_can_view_and_test_but_not_edit()
    {
        var h = new Harness(ConsoleFrames.Mapping(), canEdit: false);
        h.Vm.CanEdit.Should().BeFalse();
        h.Vm.ReadOnlyHint.Should().Contain("Modifier les événements").And.NotContain("programmateur");
        h.Vm.AddRuleCommand.CanExecute(null).Should().BeFalse();
        h.Vm.RemoveRuleCommand.CanExecute(null).Should().BeFalse();
        h.Vm.ImportCommand.CanExecute(null).Should().BeFalse();
        h.Vm.DuplicateForFadersCommand.CanExecute(null).Should().BeFalse();
        h.Vm.LearnCommand.CanExecute(h.Vm.SelectedRule).Should().BeFalse();
        h.Vm.TestCommand.CanExecute(h.Vm.SelectedRule).Should().BeTrue();
        h.Vm.ExportCommand.CanExecute(null).Should().BeTrue();
        h.Vm.ConnectCommand.CanExecute(null).Should().BeTrue("la connexion est un reglage du poste");
        var editor = new Harness(ConsoleFrames.Mapping());
        editor.Vm.ReadOnlyHint.Should().BeEmpty();
        editor.Vm.AddRuleCommand.CanExecute(null).Should().BeTrue();
        editor.Vm.LearnCommand.CanExecute(editor.Vm.SelectedRule).Should().BeTrue();
    }

    [Fact]
    public void Draft_validation_and_connection_details_are_written_in_french()
    {
        var h = new Harness(ConsoleFrames.Mapping());
        h.Vm.PortText = "abc";
        h.Vm.Validate().Should().Contain(e => e.Contains("port entre 1 et 65535"));
        h.Vm.PortText = "2200";
        h.Vm.Rules[0].ChannelText = "x";
        h.Vm.Validate().Should().ContainSingle().Which.Should().Contain("numéro de fader illisible");
        h.Vm.Rules[0].ChannelText = "";
        h.Vm.Rules[2].CartIndexText = "0";
        h.Vm.Validate().Should().ContainSingle().Which.Should().Contain("numéro de case du cartwall");
        h.Vm.Rules[2].CartIndexText = "3";
        h.Vm.Validate().Should().BeEmpty();
        h.Vm.SelectedFraming = ConsoleSettingsViewModel.Framings.First(f => f.Framing == ConsoleFraming.Raw);
        h.Vm.CaptureEnabled = true;
        var m = h.Vm.BuildMapping();
        m.Framing.Should().Be(ConsoleFraming.Raw);
        m.CaptureEnabled.Should().BeTrue();
        m.Rules.Should().HaveCount(7);
        h.Vm.IsDirty.Should().BeTrue();
        h.Vm.Committed(m);
        h.Vm.IsDirty.Should().BeFalse();

        h.Vm.ConnectCommand.Execute(null);
        h.Link!.Options.Framing.Should().Be(ConsoleFraming.Raw);
        h.Link.CaptureEnabled.Should().BeTrue();
        h.Vm.CaptureEnabled = false;
        h.Link.CaptureEnabled.Should().BeFalse("la capture bascule tout de suite sur la liaison");
        h.Vm.Status.Should().StartWith("Connexion à 192.168.1.50:2200 demandée");
        h.Vm.DisconnectCommand.CanExecute(null).Should().BeTrue();
        h.Vm.DisconnectCommand.Execute(null);
        h.Vm.IsConnected.Should().BeFalse();
        h.Vm.ConnectionText.Should().Be("Non connectée.");
    }

    [Fact]
    public void Discover_lists_udp_sources_and_use_copies_the_address()
    {
        var h = new Harness();
        h.Vm.DiscoverCommand.Execute(null);
        h.Link.Should().NotBeNull("sans liaison, l'ecoute UDP seule demarre");
        h.Link!.Options.Host.Should().BeEmpty();
        h.Vm.Discovered.Should().BeEmpty();
        h.Vm.DiscoveryText.Should().Contain("rien de vu");
        h.Link.Found.Add(new ConsoleDiscovery("192.168.1.77", 2201, T0, T0, 3, "AA"));
        h.Clock.Advance(TimeSpan.FromSeconds(4));
        h.Vm.DiscoverCommand.Execute(null);
        var row = h.Vm.Discovered.Should().ContainSingle().Subject;
        row.Text.Should().Be("192.168.1.77 · vue il y a 4 s · 3 annonce(s)");
        h.Vm.UseDiscoveredCommand.Execute(row);
        h.Vm.Host.Should().Be("192.168.1.77");
        h.Vm.SelectedDriver.Driver.Should().Be(ConsoleDriver.DhdRm2200d);
        h.Vm.ConnectCommand.CanExecute(null).Should().BeTrue();
    }

    [Fact]
    public void Removing_a_rule_asks_for_confirmation_and_selects_a_neighbour()
    {
        var h = new Harness(ConsoleFrames.Mapping());
        h.Vm.SelectedRule = h.Vm.Rules[1];
        h.Dialogs.Answer = false;
        h.Vm.RemoveRuleCommand.Execute(null);
        h.Vm.Rules.Should().HaveCount(7);
        h.Dialogs.Answer = true;
        h.Vm.RemoveRuleCommand.Execute(null);
        h.Vm.Rules.Should().HaveCount(6);
        h.Vm.SelectedRule!.Label.Should().Be("Jingle");
        h.Dialogs.Confirmations.Should().HaveCount(2).And.OnlyContain(c => c.Question == "Supprimer la règle « Fader 2 ouvert » ?" && c.Verb == "Supprimer la règle" && c.Severity == ConfirmSeverity.Destructive);
        h.Vm.Dispose();
    }

    // ------------------------------------------------------------------ protocole decode : declencheurs types, Écouter, moniteur

    private static ConsoleTriggerOption Kind(ConsoleTriggerKind k) => ConsoleSettingsViewModel.Triggers.First(t => t.Kind == k);

    [Fact]
    public void Framings_start_with_dhd_and_a_new_rule_follows_the_first_free_fader_on_air()
    {
        ConsoleSettingsViewModel.Framings[0].Framing.Should().Be(ConsoleFraming.Dhd);
        ConsoleSettingsViewModel.Framings[0].Label.Should().Be("DHD (FD + longueur, recommandé)");
        ConsoleSettingsViewModel.Triggers.Select(t => t.Kind).Should().Equal(ConsoleTriggerKind.FaderOnAir, ConsoleTriggerKind.FaderOn, ConsoleTriggerKind.Key, ConsoleTriggerKind.Learned);
        var h = new Harness();
        h.Vm.SelectedFraming.Framing.Should().Be(ConsoleFraming.Dhd, "defaut d'une configuration neuve");
        h.Vm.AddRuleCommand.Execute(null);
        var first = h.Vm.SelectedRule!;
        first.Label.Should().Be("Fader 1 ouvert");
        first.Trigger.Kind.Should().Be(ConsoleTriggerKind.FaderOnAir);
        first.Channel.Should().Be(1);
        first.Action.Action.Should().Be(ConsoleActionKind.DeckAPlay);
        first.Mode.Mode.Should().Be(ConsoleRuleMode.Tally);
        first.Release.Release.Should().Be(ConsoleReleaseAction.Stop);
        first.IsLearned.Should().BeTrue("le fader est choisi : la regle est complete");
        first.TriggerText.Should().Be("Fader 1 à l'antenne");
        first.ShowLearned.Should().BeFalse("pas de trame a apprendre pour un declencheur type");
        first.ShowKey.Should().BeFalse();
        first.ActionText.Should().Be("Deck A : PLAY (suivi, STOP à la fermeture)");
        h.Vm.Status.Should().StartWith("Règle ajoutée pour le fader 1");
        h.Vm.AddRuleCommand.Execute(null);
        var second = h.Vm.SelectedRule!;
        second.Label.Should().Be("Fader 2 ouvert");
        second.Channel.Should().Be(2);
        second.Action.Action.Should().Be(ConsoleActionKind.DeckBPlay);
        first.ChannelText = "5";
        h.Vm.AddRuleCommand.Execute(null);
        h.Vm.SelectedRule!.Channel.Should().Be(1, "le premier numero libre");
        h.Vm.SelectedRule.Action.Action.Should().Be(ConsoleActionKind.DeckAPlay);
        h.Vm.Validate().Should().BeEmpty();
        h.Vm.BuildMapping().Rules.Select(r => r.Trigger).Should().OnlyContain(t => t == ConsoleTriggerKind.FaderOnAir);
        first.ChannelText = "";
        first.IsLearned.Should().BeFalse();
        first.TriggerText.Should().Be("– fader à choisir");
        h.Vm.Validate().Should().ContainSingle().Which.Should().Contain("Fader 1 ouvert").And.Contain("bouton Écouter");
        first.Trigger = Kind(ConsoleTriggerKind.FaderOn);
        first.ChannelText = "3";
        first.TriggerText.Should().Be("Fader 3 ON");
    }

    [Fact]
    public async Task Listen_fills_the_fader_number_from_a_fader_state_or_a_strip_key()
    {
        var h = new Harness();
        h.ConnectDhd();
        h.Vm.AddRuleCommand.Execute(null);
        var rule = h.Vm.SelectedRule!;
        rule.ChannelText.Should().Be("1");
        string? title = null, instruction = null;
        h.AtStep[ConsoleSettingsViewModel.ListenFaderStep] = x =>
        {
            title = x.Vm.LearnTitle;
            instruction = x.Vm.LearnInstruction;
            x.Vm.IsLearning.Should().BeTrue();
            x.Vm.ConnectCommand.CanExecute(null).Should().BeFalse("pas de reconnexion pendant une ecoute");
            x.Emit(DhdFrames.Meters(0xBDD)); // ignores
            x.Emit(DhdFrames.Value(2, 0x344)); // ignore
            x.Emit(DhdFrames.Key(0x000F, false)); // relachement : ignore
            x.Emit(DhdFrames.State(7, 0x6000));
            x.Emit(DhdFrames.State(9, 0x6020)); // trop tard : le premier compte
        };
        await h.Vm.ListenFaderAsync(rule);
        title.Should().Be("Écoute du fader pour « Fader 1 ouvert »");
        instruction.Should().Be("Ouvrez ou fermez le fader voulu sur la console, ou appuyez sur sa touche ON… (20 s)");
        rule.ChannelText.Should().Be("7");
        rule.TriggerText.Should().Be("Fader 7 à l'antenne");
        h.Vm.HasError.Should().BeFalse();
        h.Vm.Status.Should().StartWith("Fader 7 détecté (à l'antenne)");
        h.Vm.IsLearning.Should().BeFalse();
        h.Vm.LearnStep.Should().Be(0);
        h.Vm.IsDirty.Should().BeTrue();

        h.AtStep[ConsoleSettingsViewModel.ListenFaderStep] = x => x.Emit(DhdFrames.Key(0x000F, true));
        await h.Vm.ListenFaderAsync(rule);
        rule.ChannelText.Should().Be("2");
        h.Vm.Status.Should().StartWith("Fader 2 détecté (touche ON)");

        h.AtStep[ConsoleSettingsViewModel.ListenFaderStep] = x => x.Emit(DhdFrames.State(3, 0x2028));
        await h.Vm.ListenFaderAsync(rule);
        rule.ChannelText.Should().Be("3");
        h.Vm.Status.Should().StartWith("Fader 3 détecté (ON, fermé)");

        h.AtStep[ConsoleSettingsViewModel.ListenFaderStep] = x => x.Emit(DhdFrames.Key(0x0003, true));
        await h.Vm.ListenFaderAsync(rule);
        rule.ChannelText.Should().Be("1");
        h.Vm.Status.Should().StartWith("Fader 1 détecté (touche 3)");
    }

    [Fact]
    public async Task Listen_needs_a_link_times_out_after_20_seconds_and_can_be_cancelled()
    {
        var h = new Harness();
        h.Vm.AddRuleCommand.Execute(null);
        var rule = h.Vm.SelectedRule!;
        h.Vm.ListenFaderCommand.CanExecute(rule).Should().BeTrue();
        await h.Vm.ListenFaderAsync(rule);
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Be("Connectez la console d'abord (bouton Connecter).");
        h.Vm.IsLearning.Should().BeFalse();

        h.ConnectDhd();
        h.AtStep[ConsoleSettingsViewModel.ListenFaderStep] = x => { x.Emit(DhdFrames.Meters(0xBA6)); x.Emit(DhdFrames.Key(0x0123, true)); }; // touche centrale : pas de fader
        await h.Vm.ListenFaderAsync(rule);
        h.Vm.HasError.Should().BeTrue();
        h.Vm.Status.Should().Be("Rien reçu en 20 s : la console est-elle reliée ?");
        h.Delays.Should().BeGreaterThan(190, "20 s par pas de 100 ms");
        rule.ChannelText.Should().Be("1", "inchange");

        h.AtStep[ConsoleSettingsViewModel.ListenFaderStep] = x => x.Vm.CancelLearnCommand.Execute(null);
        await h.Vm.ListenFaderAsync(rule);
        h.Vm.Status.Should().Be("Écoute annulée.");
        h.Vm.IsLearning.Should().BeFalse();
        h.Vm.CancelLearnCommand.CanExecute(null).Should().BeFalse();

        var host = new Harness(canEdit: false);
        host.ConnectDhd();
        host.Vm.ListenFaderCommand.CanExecute(host.Vm.SelectedRule).Should().BeFalse("l'animateur ne modifie pas les regles");
        host.Vm.ListenKeyCommand.CanExecute(host.Vm.SelectedRule).Should().BeFalse();
    }

    [Fact]
    public async Task A_key_rule_listens_for_any_pressed_key_and_fills_the_fader_when_the_key_belongs_to_a_strip()
    {
        var h = new Harness();
        h.ConnectDhd();
        h.Vm.AddRuleCommand.Execute(null);
        var rule = h.Vm.SelectedRule!;
        rule.Trigger = Kind(ConsoleTriggerKind.Key);
        rule.ChannelText = "";
        rule.ShowKey.Should().BeTrue();
        rule.ShowLearned.Should().BeTrue("une touche non identifiee s'apprend encore par l'exemple");
        rule.IsLearned.Should().BeFalse();
        rule.TriggerText.Should().Be("– touche à écouter");
        h.Vm.Validate().Should().ContainSingle().Which.Should().Contain("Écouter la touche");
        string? instruction = null;
        h.AtStep[ConsoleSettingsViewModel.ListenKeyStep] = x =>
        {
            instruction = x.Vm.LearnInstruction;
            x.Emit(DhdFrames.State(2, 0x6028)); // un etat de fader n'est pas une touche
            x.Emit(DhdFrames.Key(0x000F, false)); // relachement : ignore
            x.Emit(DhdFrames.Key(0x0123, true));
        };
        await h.Vm.ListenKeyAsync(rule);
        instruction.Should().Be("Appuyez sur la touche voulue sur la console… (20 s)");
        h.Vm.LearnTitle.Should().Be("Écoute de la touche pour « Fader 1 ouvert »");
        rule.KeyIdText.Should().Be("0x0123");
        rule.KeyId.Should().Be(0x0123);
        rule.ChannelText.Should().BeEmpty("touche de la section centrale");
        rule.TriggerText.Should().Be("Touche 0x0123");
        rule.IsLearned.Should().BeTrue();
        h.Vm.Status.Should().StartWith("Touche 0x0123 détectée.");
        h.Vm.Validate().Should().BeEmpty();

        h.AtStep[ConsoleSettingsViewModel.ListenKeyStep] = x => x.Emit(DhdFrames.Key(0x000F, true));
        await h.Vm.ListenKeyAsync(rule);
        rule.KeyIdText.Should().Be("0x000F");
        rule.ChannelText.Should().Be("2");
        rule.TriggerText.Should().Be("Touche ON du fader 2");
        h.Vm.Status.Should().StartWith("Touche 0x000F détectée (ON du fader 2)");

        h.AtStep[ConsoleSettingsViewModel.ListenKeyStep] = x => x.Emit(DhdFrames.Key(0x0003, true));
        await h.Vm.ListenKeyAsync(rule);
        h.Vm.Status.Should().StartWith("Touche 0x0003 détectée (touche 3 du fader 1)");
        rule.ChannelText.Should().Be("1");

        rule.KeyIdText = "zz";
        rule.KeyId.Should().BeNull();
        h.Vm.Validate().Should().Contain(e => e.Contains("identifiant de touche illisible"));
        rule.KeyIdText = "000F";
        rule.KeyId.Should().Be(0x000F);
        h.Vm.Validate().Should().BeEmpty();
        var saved = h.Vm.BuildMapping().Rules.Single();
        saved.Trigger.Should().Be(ConsoleTriggerKind.Key);
        saved.KeyId.Should().Be(0x000F);
        saved.Channel.Should().Be(1);
        saved.ToTrigger().Should().Be(ConsoleTrigger.ForKey(saved.Id, 0x000F, withRelease: true));
        ConsoleRuleViewModel.TryParseKeyId("0X12ab", out var id).Should().BeTrue();
        id.Should().Be(0x12AB);
        ConsoleRuleViewModel.TryParseKeyId("12345", out _).Should().BeFalse("quatre chiffres hexadecimaux au plus");
    }

    [Fact]
    public void Monitor_shows_decoded_events_without_meters_and_the_copied_text_counts_the_omitted_meters()
    {
        var h = new Harness();
        h.ConnectDhd();
        h.Vm.ConsoleMonitorText.Should().BeEmpty();
        h.Vm.HasMonitor.Should().BeFalse();
        h.Vm.ConsoleMetersText.Should().BeEmpty();
        h.Emit(DhdFrames.Meters(0xBDD));
        h.Vm.ConsoleMetersText.Should().Be("Mesureurs : BDD / BA6 / BA6");
        h.Vm.ConsoleMonitorText.Should().BeEmpty("les mesureurs ne sont pas des evenements");
        h.Vm.LastFrameText.Should().Be("Dernière trame : FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6 — Mesureurs : BDD/BDD · BA6/BA6 · BA6/BA6");
        h.Emit(DhdFrames.Key(0x000F, true));
        h.Emit(DhdFrames.State(2, 0x2028));
        h.Emit(DhdFrames.State(2, 0x6028));
        h.Emit(DhdFrames.Value(2, 0x344));
        h.Emit(DhdFrames.Value(2, 0x344));
        h.Vm.HasMonitor.Should().BeTrue();
        var lines = h.Vm.ConsoleMonitorText.Split(Environment.NewLine);
        lines.Should().HaveCount(4, "la valeur C8 repetee n'apparait qu'une fois");
        lines[0].Should().EndWith(" Fader 2 : valeur 0x344 (message C8)");
        lines[1].Should().EndWith(" Fader 2 : à l'antenne (ON, ouvert)");
        lines[2].Should().EndWith(" Fader 2 : ON, fermé");
        lines[3].Should().EndWith(" Touche ON du fader 2 appuyée");
        lines[1].Should().MatchRegex(@"^\d{2}:\d{2}:\d{2}\.\d{3} Fader");
        h.Vm.LastFrameText.Should().Be("Dernière trame : FD 06 C8 02 03 44 00 12 — Fader 2 : valeur 0x344 (message C8)");
        for (int i = 0; i < 20; i++) h.Emit(DhdFrames.Key(0x0200, true));
        h.Vm.ConsoleMonitorText.Split(Environment.NewLine).Should().HaveCount(ConsoleSettingsViewModel.MonitorLines, "les douze derniers seulement");

        string text = h.Vm.BuildRecentFramesText();
        text.Should().StartWith("Console 192.168.1.50:2200 · découpage DHD (FD + longueur, recommandé) · 24 événement(s) décodé(s) hors mesureurs");
        text.Should().NotContain("Mesureurs :");
        text.Should().Contain(" FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert)");
        text.Should().Contain(" FD 04 47 00 0F 01 — Touche ON du fader 2 appuyée");
        text.Should().Contain("1 trame(s) de mesureurs omise(s)");
        text.Should().Contain("1 valeur(s) de fader (message C8) répétée(s) sans changement omise(s)");
        text.Split('\n').Count(l => l.Contains(" — ")).Should().Be(24);

        h.Vm.ConnectCommand.Execute(null);
        h.Vm.ConsoleMonitorText.Should().BeEmpty("nouvelle liaison : moniteur vide");
        var empty = new Harness();
        empty.Vm.CopyRecentFramesCommand.Execute(null);
        empty.Vm.HasError.Should().BeTrue();
        empty.Vm.Status.Should().StartWith("Aucune trame reçue");
    }

    [Fact]
    public void Duplicate_for_faders_clones_a_typed_rule_for_faders_3_to_16_without_any_inference()
    {
        var h = new Harness();
        h.Vm.DuplicateForFadersCommand.CanExecute(null).Should().BeFalse("aucune regle");
        h.Vm.AddRuleCommand.Execute(null);
        h.Vm.DuplicateForFadersCommand.CanExecute(null).Should().BeTrue("une regle typee avec son fader suffit");
        h.Vm.AddRuleCommand.Execute(null);
        h.Vm.DuplicateForFadersCommand.Execute(null);
        h.Vm.Rules.Should().HaveCount(16);
        var nine = h.Vm.Rules.Single(r => r.Channel == 9);
        nine.Label.Should().Be("Fader 9 ouvert");
        nine.Trigger.Kind.Should().Be(ConsoleTriggerKind.FaderOnAir);
        nine.IsEnabled.Should().BeFalse();
        nine.Action.Action.Should().Be(ConsoleActionKind.ServerTrigger);
        nine.ServerKey.Should().Be("fader-9");
        nine.Mode.Mode.Should().Be(ConsoleRuleMode.Tally);
        nine.TriggerText.Should().Be("Fader 9 à l'antenne");
        nine.On.Should().BeNull("rien a deviner");
        h.Vm.Status.Should().StartWith("14 règle(s) ajoutée(s) pour les faders 3 à 16 (déclencheur « Fader à l'antenne (ouvert et ON) »)");
        h.Vm.DuplicateForFadersCommand.Execute(null);
        h.Vm.Status.Should().Be("Les faders 3 à 16 ont déjà une règle.");
        h.Vm.Validate().Should().BeEmpty();
        h.Vm.BuildMapping().Triggers().Should().HaveCount(2, "les regles ajoutees sont desactivees");
    }

    [Fact]
    public void Discovery_row_writes_the_address_announced_by_the_console_beacon()
    {
        var h = new Harness();
        h.Vm.DiscoverCommand.Execute(null);
        h.Link!.Found.Add(new ConsoleDiscovery("192.168.10.2", 2201, T0, T0, 7, "DEADBEEF0000032624010898C0A80A02FFFFFF000000000000000000C0A80A02"));
        h.Vm.DiscoverCommand.Execute(null);
        h.Vm.Discovered.Should().ContainSingle().Which.Text.Should().Be("192.168.10.2 · vue il y a 0 s · 7 annonce(s) · s'annonce comme 192.168.10.2 (masque 255.255.255.0)");
    }
}
