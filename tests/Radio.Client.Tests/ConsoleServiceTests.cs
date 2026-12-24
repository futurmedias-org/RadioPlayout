using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Automation.Remote;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;
using ConsoleKey = Radio.Automation.Remote.ConsoleKey;
using PlayoutMode = Radio.Client.Presentation.ViewModels.PlayoutMode;

namespace Radio.Client.Tests;

/// <summary>Liaison de console bouchonnee : etat pilote a la main, trames emises a la demande, options de creation conservees.</summary>
internal sealed class FakeConsoleLink : IConsoleLink
{
    public FakeConsoleLink(DhdRm2200dOptions? options = null)
    {
        Options = options ?? new DhdRm2200dOptions();
        Status = ConsoleLinkStatus.Idle(Options.Host, Options.Port);
        CaptureEnabled = Options.CaptureEnabled;
    }

    public DhdRm2200dOptions Options { get; }
    public string Name => "dhd";
    public ConsoleFraming Framing => Options.Framing;
    public ConsoleLinkStatus Status { get; private set; }
    public bool CaptureEnabled { get; set; }
    public string CaptureDirectory => Path.Combine(Path.GetTempPath(), "radio-console-tests", "capture");
    public List<ConsoleDiscovery> Found { get; } = new();
    public IReadOnlyList<ConsoleDiscovery> Discovered => Found;
    public bool Started { get; private set; }
    public bool Disposed { get; private set; }
    public event Action<ConsoleLinkStatus>? StatusChanged;
    public event Action<ConsoleFrame>? FrameReceived;

    public void Start() { Started = true; SetState(ConsoleLinkState.Connected); }
    public void Stop() => SetState(ConsoleLinkState.Disconnected);
    public void Dispose() => Disposed = true;

    public void SetState(ConsoleLinkState state, string? error = null)
    {
        Status = Status with { State = state, LastError = error, ConnectedSinceUtc = state == ConsoleLinkState.Connected ? DateTime.UtcNow : null };
        StatusChanged?.Invoke(Status);
    }

    /// <summary>Comme le pilote reel : l'etat (compteurs, derniere trame) est publie, puis la trame.</summary>
    public void Emit(byte[] bytes, DateTime utc)
    {
        Status = Status with { FramesReceived = Status.FramesReceived + 1, BytesReceived = Status.BytesReceived + bytes.Length, LastFrameHex = ConsoleHex.Format(bytes), LastFrameUtc = utc };
        StatusChanged?.Invoke(Status);
        FrameReceived?.Invoke(new ConsoleFrame(utc, bytes, Framing));
    }
}

/// <summary>Actions de console bouchonnees : chaque appel est note, un refus peut etre impose.</summary>
internal sealed class FakeConsoleActions : IConsoleActions
{
    public List<string> Calls { get; } = new();
    public string? Refusal;
    private string? Note(string s) { Calls.Add(s); return Refusal; }
    public string? PlayDeck(string deck) => Note("PlayDeck:" + deck);
    public string? StopDeck(string deck) => Note("StopDeck:" + deck);
    public string? FadeDeck(string deck) => Note("FadeDeck:" + deck);
    public string? PflDeck(string deck, bool? on) => Note($"PflDeck:{deck}:{on?.ToString() ?? "toggle"}");
    public string? ClickCart(int oneBased) => Note("ClickCart:" + oneBased);
    public string? StartCart(int oneBased) => Note("StartCart:" + oneBased);
    public string? StopCart(int oneBased) => Note("StopCart:" + oneBased);
    public string? PlayNext() => Note("PlayNext");
    public string? Fade() => Note("Fade");
    public string? Stop() => Note("Stop");
    public string? SetMode(PlayoutMode mode) => Note("SetMode:" + mode);
    public Task<string?> ServerTriggerAsync(string key) => Task.FromResult(Note("Server:" + key));
    /// <summary>L'antenne bouchonnee est en AUTO (verrou de transport).</summary>
    public bool IsTransportLocked { get; set; }
}

/// <summary>Trames de reference des tests de console (blocs de 16 a la maniere du tunnel CAN DHD).</summary>
internal static class ConsoleFrames
{
    public static byte[] Block(byte len, uint id, params byte[] data)
    {
        var b = new byte[16];
        b[0] = len;
        b[2] = (byte)(id >> 24); b[3] = (byte)(id >> 16); b[4] = (byte)(id >> 8); b[5] = (byte)id;
        for (int i = 0; i < data.Length && i < 8; i++) b[6 + i] = data[i];
        return b;
    }

    public static readonly byte[] Fader1On = Block(2, 0x110E0001, 0x01, 0x01);
    public static readonly byte[] Fader1Off = Block(2, 0x110E0001, 0x01, 0x00);
    public static readonly byte[] Fader2On = Block(2, 0x110E0001, 0x02, 0x01);
    public static readonly byte[] Fader2Off = Block(2, 0x110E0001, 0x02, 0x00);
    public static readonly byte[] Button = Block(1, 0x110F0007, 0x01);
    public static readonly byte[] CueOn = Block(2, 0x110E0002, 0x01, 0x01);
    public static readonly byte[] CueOff = Block(2, 0x110E0002, 0x01, 0x00);
    public static readonly byte[] LiveButton = Block(1, 0x110F0008, 0x01);
    public static readonly byte[] MicOn = Block(2, 0x110E0001, 0x03, 0x01);
    public static readonly byte[] MicOff = Block(2, 0x110E0001, 0x03, 0x00);
    public static readonly byte[] Disabled = Block(1, 0x110F0009, 0x01);
    public static readonly byte[] KeepAlive = Block(0, 0x00000001);
    public static byte[] Meter(byte level) => Block(4, 0x22000010, 0x00, level, 0x00, level);

    public static ConsoleRule Rule(string label, ConsoleActionKind action, byte[] on, byte[]? off = null, ConsoleRuleMode mode = ConsoleRuleMode.Tally, ConsoleReleaseAction release = ConsoleReleaseAction.Stop, int cart = 1, string? serverKey = null, bool enabled = true, int? channel = null)
    {
        var r = new ConsoleRule { Label = label, Trigger = ConsoleTriggerKind.Learned, Action = action, Mode = mode, Release = release, CartIndex = cart, ServerKey = serverKey, IsEnabled = enabled, Channel = channel };
        r.SetOn(new ConsoleSignature(on));
        if (off is not null) r.SetOff(new ConsoleSignature(off));
        return r;
    }

    public static ConsoleMapping Mapping()
    {
        var m = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "192.168.1.50", Port = 2200 };
        m.Rules.Add(Rule("Fader 1 ouvert", ConsoleActionKind.DeckAPlay, Fader1On, Fader1Off, channel: 1));
        m.Rules.Add(Rule("Fader 2 ouvert", ConsoleActionKind.DeckBPlay, Fader2On, Fader2Off, release: ConsoleReleaseAction.Fade, channel: 2));
        m.Rules.Add(Rule("Jingle", ConsoleActionKind.Cartwall, Button, mode: ConsoleRuleMode.Pulse, cart: 3));
        m.Rules.Add(Rule("PFL A", ConsoleActionKind.DeckAPfl, CueOn, CueOff));
        m.Rules.Add(Rule("Live", ConsoleActionKind.ModeLive, LiveButton));
        m.Rules.Add(Rule("Micro", ConsoleActionKind.ServerTrigger, MicOn, MicOff, serverKey: "micro"));
        m.Rules.Add(Rule("Coupée", ConsoleActionKind.PlayNext, Disabled, enabled: false));
        return m;
    }
}

/// <summary>Trames DHD reelles (FD LEN charge utile desechappee, capture du 2026-09-24) pour les regles a declencheur type.</summary>
internal static class DhdFrames
{
    /// <summary>Etat d'une tranche : 0x6028 a l'antenne, 0x2028 ON ferme, 0x0028 OFF.</summary>
    public static byte[] State(int fader, ushort state) => new byte[] { 0xFD, 0x06, 0xC9, (byte)fader, (byte)(state >> 8), (byte)state, 0x00, 0x0C };
    public static byte[] Key(ushort id, bool pressed) => new byte[] { 0xFD, 0x04, 0x47, (byte)(id >> 8), (byte)id, pressed ? (byte)1 : (byte)0 };
    /// <summary>Mesureurs : premiere paire a <paramref name="first"/> (gauche = droite), les deux autres au repos (0xBA6).</summary>
    public static byte[] Meters(int first) => new byte[] { 0xFD, 0x0E, 0x50, 0x00, 0x80, (byte)(first >> 4), (byte)(((first & 0x0F) << 4) | (first >> 8)), (byte)first, 0x80, 0xBA, 0x6B, 0xA6, 0x80, 0xBA, 0x6B, 0xA6 };
    public static byte[] Value(int fader, ushort value) => new byte[] { 0xFD, 0x06, 0xC8, (byte)fader, (byte)(value >> 8), (byte)value, 0x00, 0x12 };
    public static readonly byte[] Fader1OnAir = State(1, 0x6028);
    public static readonly byte[] Fader1Off = State(1, 0x0028);
    public static readonly byte[] Fader2OnAir = State(2, 0x6028);
    public static readonly byte[] Fader2OnClosed = State(2, 0x2028);
    public static readonly byte[] Fader2Off = State(2, 0x0028);

    /// <summary>Regles typees : deux decks sur les faders 1 et 2, une voie ON vers le serveur, une touche centrale, une touche ON en impulsion.</summary>
    public static ConsoleMapping Mapping()
    {
        var m = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "192.168.10.2", Port = 2200 };
        m.Rules.Add(new ConsoleRule { Label = "Fader 1 ouvert", Trigger = ConsoleTriggerKind.FaderOnAir, Action = ConsoleActionKind.DeckAPlay, Channel = 1 });
        m.Rules.Add(new ConsoleRule { Label = "Fader 2 ouvert", Trigger = ConsoleTriggerKind.FaderOnAir, Action = ConsoleActionKind.DeckBPlay, Release = ConsoleReleaseAction.Fade, Channel = 2 });
        m.Rules.Add(new ConsoleRule { Label = "Micro", Trigger = ConsoleTriggerKind.FaderOn, Action = ConsoleActionKind.ServerTrigger, ServerKey = "mic", Channel = 3 });
        m.Rules.Add(new ConsoleRule { Label = "Suivant", Trigger = ConsoleTriggerKind.Key, Action = ConsoleActionKind.PlayNext, KeyId = 0x0123 });
        m.Rules.Add(new ConsoleRule { Label = "Jingle", Trigger = ConsoleTriggerKind.Key, Action = ConsoleActionKind.Cartwall, CartIndex = 3, Mode = ConsoleRuleMode.Pulse, KeyId = ConsoleKey.OnKeyId(4), Channel = 4 });
        return m;
    }
}

/// <summary>Le service de console execute les regles (typees ou apprises) sur les actions du poste, avec les gardes ; la liaison suit la configuration ; moniteur en clair.</summary>
public sealed class ConsoleServiceTests
{
    private static readonly DateTime T0 = new(2026, 9, 24, 10, 0, 0, DateTimeKind.Utc);

    private sealed class Harness
    {
        public readonly ManualClock Clock = new(T0);
        public readonly List<string> Logs = new();
        public readonly FakeConsoleActions Actions = new();
        public readonly List<FakeConsoleLink> Links = new();
        public readonly ConsoleService Service;
        public FakeConsoleLink Link => Links[^1];

        public Harness(ConsoleMapping? mapping = null, bool start = true)
        {
            Service = new ConsoleService(mapping ?? ConsoleFrames.Mapping(), o => { var l = new FakeConsoleLink(o); Links.Add(l); return l; }, a => a(), Logs.Add, Clock);
            Service.Actions = Actions;
            if (start) Service.Start();
        }

        public void Emit(byte[] bytes, double afterSeconds = 1)
        {
            Clock.Advance(TimeSpan.FromSeconds(afterSeconds));
            Link.Emit(bytes, Clock.UtcNow);
        }
    }

    [Fact]
    public void Start_opens_the_configured_link_and_the_chip_follows_its_state()
    {
        var h = new Harness();
        h.Links.Should().ContainSingle();
        h.Link.Options.Host.Should().Be("192.168.1.50");
        h.Link.Options.Port.Should().Be(2200);
        h.Link.Started.Should().BeTrue();
        h.Service.IsConfigured.Should().BeTrue();
        h.Service.IsConnected.Should().BeTrue();
        h.Service.StatusLabel.Should().Be("CONSOLE OK");
        h.Service.Describe(h.Service.Status).Should().StartWith("Connectée").And.Contain("192.168.1.50:2200");
        h.Link.SetState(ConsoleLinkState.Disconnected, "connexion coupée par la console");
        h.Service.IsConnected.Should().BeFalse();
        h.Service.StatusLabel.Should().Be("CONSOLE PERDUE");
        h.Service.Tooltip.Should().Contain("coupée");
        h.Link.SetState(ConsoleLinkState.Connecting);
        h.Service.StatusLabel.Should().Be("CONSOLE : CONNEXION…");
    }

    [Fact]
    public void Without_a_configured_console_nothing_is_opened()
    {
        var h = new Harness(new ConsoleMapping());
        h.Links.Should().BeEmpty();
        h.Service.IsConfigured.Should().BeFalse();
        h.Service.StatusLabel.Should().BeEmpty();
        h.Service.Tooltip.Should().Contain("Aucune console configurée");
    }

    [Fact]
    public void Tally_deck_rules_play_on_open_and_stop_or_fade_on_close()
    {
        var h = new Harness();
        h.Emit(ConsoleFrames.Fader1On);
        h.Actions.Calls.Should().Equal("PlayDeck:A");
        h.Emit(ConsoleFrames.Fader1Off);
        h.Actions.Calls.Should().Equal("PlayDeck:A", "StopDeck:A");
        h.Emit(ConsoleFrames.Fader2On);
        h.Emit(ConsoleFrames.Fader2Off);
        h.Actions.Calls.Should().Equal("PlayDeck:A", "StopDeck:A", "PlayDeck:B", "FadeDeck:B");
        h.Logs.Should().Contain("Console : « Fader 1 ouvert » activé → Deck A : PLAY (suivi, STOP à la fermeture)");
        h.Logs.Should().Contain("Console : « Fader 2 ouvert » relâché → Deck B : PLAY (suivi, FADE à la fermeture)");
        h.Service.LastEventText.Should().Contain("Fader 2 ouvert relâché");
        h.Service.Tooltip.Should().Contain("Dernier événement");
        h.Emit(ConsoleFrames.Fader1On, afterSeconds: 0.02);
        h.Emit(ConsoleFrames.Fader1On, afterSeconds: 0.01);
        h.Actions.Calls.Count(c => c == "PlayDeck:A").Should().Be(2, "la repetition de l'etat ouvert n'est pas un nouveau front");
    }

    [Fact]
    public void Pulse_cart_pfl_mode_and_server_rules_map_to_the_right_actions()
    {
        var h = new Harness();
        h.Emit(ConsoleFrames.Button);
        h.Emit(ConsoleFrames.CueOn);
        h.Emit(ConsoleFrames.CueOff);
        h.Emit(ConsoleFrames.LiveButton);
        h.Emit(ConsoleFrames.MicOn);
        h.Emit(ConsoleFrames.MicOff);
        h.Actions.Calls.Should().Equal("ClickCart:3", "PflDeck:A:True", "PflDeck:A:False", "SetMode:Live", "Server:micro", "Server:micro:off");
        h.Emit(ConsoleFrames.Button, afterSeconds: 0.5);
        h.Actions.Calls.Last().Should().Be("ClickCart:3", "une impulsion agit a chaque appui");
    }

    [Fact]
    public void Disabled_rules_and_unknown_frames_do_nothing()
    {
        var h = new Harness();
        h.Emit(ConsoleFrames.Disabled);
        h.Emit(ConsoleFrames.KeepAlive);
        h.Emit(ConsoleFrames.Meter(3));
        h.Actions.Calls.Should().BeEmpty();
        h.Logs.Should().BeEmpty();
        h.Service.RecentFrames.Should().HaveCount(3);
    }

    [Fact]
    public void Nothing_runs_while_no_station_is_open_on_this_post()
    {
        var h = new Harness();
        h.Service.Actions = null;
        h.Emit(ConsoleFrames.Fader1On);
        h.Actions.Calls.Should().BeEmpty();
        h.Logs.Should().ContainSingle().Which.Should().EndWith("ignoré, aucune antenne ouverte sur ce poste");
        h.Service.LastEventText.Should().Contain("ignoré");

        h.Service.Actions = h.Actions;
        h.Service.IsStationOpen = () => false;
        h.Emit(ConsoleFrames.Fader1Off);
        h.Actions.Calls.Should().BeEmpty();
        h.Logs.Should().HaveCount(2);
    }

    /// <summary>
    /// Verrou de transport en AUTO (complement ADR-0008 du 2026-10) : PLAY d'un deck et son STOP / FADE de relachement, PLAY NEXT, FADE et STOP
    /// venus de la console sont ignores et journalises (« Console : « Fader 1 ouvert » ignoré en AUTO ») ; PFL, cartwall, modes et declencheur
    /// serveur restent actifs. Repasse en ASSIST, la meme console agit de nouveau.
    /// </summary>
    [Fact]
    public void In_auto_transport_rules_are_ignored_and_logged_while_pfl_carts_modes_and_server_triggers_still_act()
    {
        var h = new Harness();
        h.Actions.IsTransportLocked = true;
        h.Emit(ConsoleFrames.Fader1On);
        h.Emit(ConsoleFrames.Fader1Off);
        h.Emit(ConsoleFrames.Fader2On);
        h.Emit(ConsoleFrames.Fader2Off);
        h.Actions.Calls.Should().BeEmpty("ni PLAY a l'ouverture, ni STOP / FADE a la fermeture du fader");
        h.Logs.Should().HaveCount(4).And.OnlyContain(l => l.Contains("ignoré en AUTO"));
        h.Logs[0].Should().StartWith("Console : « Fader 1 ouvert » ignoré en AUTO").And.Contain("activé → Deck A : PLAY");
        h.Logs[1].Should().StartWith("Console : « Fader 1 ouvert » ignoré en AUTO").And.Contain("relâché");
        h.Service.LastEventText.Should().Contain("Fader 2 ouvert relâché").And.Contain("ignoré en AUTO");

        // PLAY NEXT de la console (simule) : ignore aussi ; le test d'une regle desactivee suit la meme garde.
        var next = h.Service.Mapping.Rules.Single(r => r.Label == "Coupée");
        h.Service.Simulate(next, isOn: true).Should().StartWith("Console (test) : « Coupée » ignoré en AUTO");
        h.Actions.Calls.Should().BeEmpty();

        // PFL, cartwall, mode et declencheur serveur : actifs en AUTO.
        h.Emit(ConsoleFrames.Button);
        h.Emit(ConsoleFrames.CueOn);
        h.Emit(ConsoleFrames.LiveButton);
        h.Emit(ConsoleFrames.MicOn);
        h.Actions.Calls.Should().Equal("ClickCart:3", "PflDeck:A:True", "SetMode:Live", "Server:micro");

        // En ASSIST (ou LIVE), le fader relance le deck.
        h.Actions.IsTransportLocked = false;
        h.Emit(ConsoleFrames.Fader1On);
        h.Actions.Calls.Last().Should().Be("PlayDeck:A");
    }

    [Fact]
    public void Refusals_are_logged_and_written_in_the_last_event()
    {
        var h = new Harness();
        h.Actions.Refusal = "deck A vide";
        h.Emit(ConsoleFrames.Fader1On);
        h.Logs.Should().ContainSingle().Which.Should().EndWith(" : deck A vide");
        h.Service.LastEventText.Should().EndWith("deck A vide");
        h.Service.LastEventUtc.Should().Be(h.Clock.UtcNow);
    }

    [Fact]
    public void Simulate_runs_a_rule_even_disabled_and_marks_it_as_a_test()
    {
        var h = new Harness();
        var disabled = h.Service.Mapping.Rules.Single(r => r.Label == "Coupée");
        string line = h.Service.Simulate(disabled, isOn: true);
        line.Should().StartWith("Console (test) : « Coupée » activé → PLAY NEXT");
        h.Actions.Calls.Should().Equal("PlayNext");
        var pulse = h.Service.Mapping.Rules.Single(r => r.Label == "Jingle");
        h.Service.Simulate(pulse, isOn: false).Should().EndWith("le relâchement n'agit pas en mode impulsion");
        h.Actions.Calls.Should().ContainSingle("aucun appel pour le relachement d'une impulsion").Which.Should().Be("PlayNext");
        var events = new List<string>();
        h.Service.RuleExecuted += events.Add;
        h.Service.Simulate(pulse, isOn: true);
        events.Should().ContainSingle().Which.Should().Contain("Cartwall : case 3");
    }

    [Fact]
    public void Apply_reloads_rules_and_reconnects_only_when_the_link_changed()
    {
        var h = new Harness();
        var first = h.Link;
        var withRule = h.Service.Mapping.Clone();
        withRule.Rules.Add(ConsoleFrames.Rule("Stop", ConsoleActionKind.Stop, ConsoleFrames.Disabled));
        withRule.CaptureEnabled = true;
        h.Service.Apply(withRule);
        h.Links.Should().ContainSingle("meme adresse : la liaison reste");
        first.Disposed.Should().BeFalse();
        first.CaptureEnabled.Should().BeTrue("la capture suit la case a cocher");
        h.Emit(ConsoleFrames.Disabled);
        h.Actions.Calls.Should().ContainSingle("la nouvelle regle est prise en compte sans reconnexion").Which.Should().Be("Stop");

        var moved = withRule.Clone();
        moved.Port = 2201;
        h.Service.Apply(moved);
        first.Disposed.Should().BeTrue();
        h.Links.Should().HaveCount(2);
        h.Link.Options.Port.Should().Be(2201);
        h.Service.IsConnected.Should().BeTrue();

        var none = moved.Clone();
        none.Driver = ConsoleDriver.None;
        h.Service.Apply(none);
        h.Link.Disposed.Should().BeTrue();
        h.Service.Link.Should().BeNull();
        h.Service.IsConfigured.Should().BeFalse();
        h.Service.StatusLabel.Should().BeEmpty();
    }

    [Fact]
    public void Connect_and_disconnect_are_immediate_and_recent_frames_keep_one_minute()
    {
        var h = new Harness(new ConsoleMapping(), start: false);
        h.Service.Connect("10.0.0.5", 2200, ConsoleFraming.Raw, capture: true);
        h.Link.Options.Host.Should().Be("10.0.0.5");
        h.Link.Options.Framing.Should().Be(ConsoleFraming.Raw);
        h.Link.Options.CaptureEnabled.Should().BeTrue();
        h.Service.IsConnected.Should().BeTrue();
        h.Emit(ConsoleFrames.KeepAlive, afterSeconds: 0);
        h.Emit(ConsoleFrames.KeepAlive, afterSeconds: 30);
        h.Emit(ConsoleFrames.KeepAlive, afterSeconds: 45);
        h.Service.RecentFrames.Should().HaveCount(2, "la premiere trame a plus d'une minute");
        h.Service.Disconnect();
        h.Link.Disposed.Should().BeTrue();
        h.Service.Link.Should().BeNull();
        h.Service.IsConnected.Should().BeFalse();
        h.Service.Status.Should().BeNull();
        h.Service.Dispose();
    }

    // ------------------------------------------------------------------ declencheurs types (protocole decode)

    [Fact]
    public void Typed_rules_follow_the_decoded_fader_states_and_keys()
    {
        var h = new Harness(DhdFrames.Mapping());
        h.Emit(DhdFrames.Fader1OnAir);
        h.Emit(DhdFrames.Meters(0xBDD));
        h.Emit(DhdFrames.Fader2OnClosed);
        h.Emit(DhdFrames.Fader2OnAir);
        h.Emit(DhdFrames.Fader1Off);
        h.Emit(DhdFrames.State(3, 0x2000));
        h.Emit(DhdFrames.State(3, 0x6000));
        h.Emit(DhdFrames.State(3, 0x0000));
        h.Emit(DhdFrames.Key(0x0123, true));
        h.Emit(DhdFrames.Key(0x0123, false));
        h.Emit(DhdFrames.Key(ConsoleKey.OnKeyId(4), true));
        h.Emit(DhdFrames.Key(ConsoleKey.OnKeyId(4), false));
        h.Emit(DhdFrames.Value(2, 0x344));
        h.Actions.Calls.Should().Equal(
            "PlayDeck:A",
            "FadeDeck:B", // fader 2 : etat inconnu → ferme : le relachement (un FADE inoffensif)
            "PlayDeck:B",
            "StopDeck:A",
            "Server:mic", // voie 3 ON, fader encore ferme
            "Server:mic:off",
            "PlayNext", // touche centrale : pas de relachement pour PLAY NEXT
            "ClickCart:3"); // touche ON du fader 4 en impulsion : l'appui seulement
        h.Logs.Should().Contain("Console : « Fader 1 ouvert » activé → Deck A : PLAY (suivi, STOP à la fermeture)");
        h.Logs.Should().Contain("Console : « Fader 2 ouvert » relâché → Deck B : PLAY (suivi, FADE à la fermeture)");
        h.Logs.Should().NotContain(l => l.Contains("le relâchement n'agit pas"), "aucun relachement n'est presente a une regle qui n'en veut pas");
        h.Emit(DhdFrames.Fader1OnAir);
        h.Actions.Calls.Should().HaveCount(9).And.EndWith("PlayDeck:A");
        h.Emit(DhdFrames.Fader1Off, afterSeconds: 0.01);
        h.Actions.Calls.Should().HaveCount(9, "rebond a 10 ms de la derniere transition du fader 1");
        h.Emit(DhdFrames.Fader1Off);
        h.Actions.Calls.Should().HaveCount(10).And.EndWith("StopDeck:A");
    }

    [Fact]
    public void Decoded_events_skip_meters_and_repeated_fader_values_and_meters_are_throttled_to_four_per_second()
    {
        var h = new Harness(DhdFrames.Mapping());
        var events = new List<ConsoleEvent>();
        var meters = new List<ConsoleMeters>();
        h.Service.EventReceived += events.Add;
        h.Service.MetersChanged += meters.Add;
        h.Emit(DhdFrames.Meters(0xBA6), afterSeconds: 0);
        h.Emit(DhdFrames.Meters(0xBDD), afterSeconds: 0.04);
        h.Emit(DhdFrames.Meters(0xBDE), afterSeconds: 0.04);
        h.Emit(DhdFrames.Meters(0xC00), afterSeconds: 0.25);
        meters.Select(m => (int)m.Left1).Should().Equal(new[] { 0xBA6, 0xC00 }, "au plus une publication toutes les 250 ms");
        h.Service.LastMeters!.Left1.Should().Be(0xC00);
        h.Service.MeterFramesReceived.Should().Be(4);
        events.Should().BeEmpty("les mesureurs ne sont pas des evenements");

        h.Emit(DhdFrames.Value(2, 0x344));
        h.Emit(DhdFrames.Value(2, 0x344));
        h.Emit(DhdFrames.Value(2, 0x345));
        h.Emit(DhdFrames.Value(3, 0x344));
        h.Emit(DhdFrames.Fader2OnAir);
        h.Emit(DhdFrames.Key(0x000F, false));
        events.Select(e => e.Description).Should().Equal(
            "Fader 2 : valeur 0x344 (message C8)",
            "Fader 2 : valeur 0x345 (message C8)",
            "Fader 3 : valeur 0x344 (message C8)",
            "Fader 2 : à l'antenne (ON, ouvert)",
            "Touche ON du fader 2 relâchée");
        h.Service.RepeatedFaderValues.Should().Be(1);
        h.Service.RecentEvents.Should().HaveCount(5);
        h.Service.RecentFrames.Should().HaveCount(10, "l'anneau brut garde tout");
        events[3].Text.Should().MatchRegex(@"^\d{2}:\d{2}:\d{2}\.\d{3} Fader 2 : à l'antenne \(ON, ouvert\)$");
        events[3].DetailedText.Should().EndWith(" FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert)");

        for (int i = 0; i < 320; i++) h.Emit(DhdFrames.Key(0x0200, i % 2 == 0), afterSeconds: 0.001);
        h.Service.RecentEvents.Should().HaveCount(ConsoleService.EventCapacity, "les 300 derniers evenements hors mesureurs");
        h.Service.RecentEvents[^1].Description.Should().Be("Touche 0x0200 relâchée");

        h.Service.Connect("192.168.10.2", 2200, ConsoleFraming.Dhd);
        h.Service.RecentEvents.Should().BeEmpty("nouvelle liaison : moniteur vide");
        h.Service.MeterFramesReceived.Should().Be(0);
        h.Service.RepeatedFaderValues.Should().Be(0);
        h.Service.LastMeters.Should().BeNull();
        h.Emit(DhdFrames.Value(2, 0x344));
        h.Service.RecentEvents.Should().ContainSingle("la valeur n'etait plus connue apres la reconnexion");
    }
}

/// <summary>Les actions de console sur la fenetre d'antenne passent par les commandes existantes : exclusivite A / B, droits, controleur d'antenne.</summary>
public sealed class MainViewModelConsoleActionsTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private sealed class RecordingAir : IAirController
    {
        public List<string> Calls { get; } = new();
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult<string?>(null); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> StopEntryAsync(long entryId) => Note("StopEntry:" + entryId);
        public Task<string?> FadeEntryAsync(long entryId) => Note("FadeEntry:" + entryId);
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode:" + mode);
        public Task<string?> MakeNextAsync(long entryId) => Note("MakeNext:" + entryId);
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note("Move:" + entryId);
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow:" + entryId);
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle:" + entryId);
        public Task<string?> RemoveAsync(long entryId) => Note("Remove:" + entryId);
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note("Insert:" + mediaItemId);
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note("SetCues:" + entryId);
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain:" + entryId);
    }

    /// <summary>Antenne de demonstration reliee a un controleur qui enregistre ; ASSIST par defaut (en AUTO, le transport est verrouille).</summary>
    private static (MainViewModel vm, RecordingAir air, FakeCartwallEngine engine, CartwallViewModel cartwall, List<string> logs, MainViewModelConsoleActions actions) Create(Func<string, Task<string?>>? serverTrigger = null, PlayoutMode mode = PlayoutMode.Assist)
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService { Answer = true };
        var engine = new FakeCartwallEngine();
        var cartwall = new CartwallViewModel(engine, new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        var air = new RecordingAir();
        vm.Air = air;
        vm.HasControl = true;
        vm.Mode = mode;
        var logs = new List<string>();
        return (vm, air, engine, cartwall, logs, new MainViewModelConsoleActions(vm, serverTrigger, logs.Add));
    }

    [Fact]
    public void Deck_play_respects_exclusivity_and_goes_through_the_air_controller()
    {
        var (vm, air, _, _, _, actions) = Create();
        var onAir = vm.Decks.First(d => d.IsOnAir);
        var ready = vm.Decks.First(d => d.IsReady);
        actions.PlayDeck(ready.Name).Should().Contain("bloqué", "un seul deck a l'antenne a la fois");
        actions.PlayDeck(onAir.Name).Should().Contain("déjà à l'antenne");
        actions.PlayDeck("Z").Should().Contain("introuvable");
        actions.StopDeck(onAir.Name).Should().BeNull();
        actions.FadeDeck(onAir.Name).Should().BeNull();
        actions.StopDeck(ready.Name).Should().Contain("n'est pas à l'antenne");
        air.Calls.Should().Equal("StopEntry:" + onAir.Item!.Id, "FadeEntry:" + onAir.Item!.Id);
        // Le deck a l'antenne se libere (etat renvoye par le serveur) : le deck pret peut partir.
        onAir.Item = null;
        onAir.State = DeckState.Empty;
        actions.PlayDeck(ready.Name).Should().BeNull();
        air.Calls.Last().Should().Be("PlayNow:" + ready.Item!.Id);
    }

    [Fact]
    public void Without_control_every_air_action_is_refused_in_plain_french()
    {
        var (vm, air, _, _, _, actions) = Create();
        vm.HasControl = false;
        var ready = vm.Decks.First(d => d.IsReady);
        actions.PlayDeck(ready.Name).Should().Be("ce poste ne tient pas l'antenne");
        actions.StopDeck("A").Should().Be("ce poste ne tient pas l'antenne");
        actions.PlayNext().Should().Contain("indisponible");
        actions.Fade().Should().Contain("indisponible");
        actions.Stop().Should().Contain("indisponible");
        actions.SetMode(PlayoutMode.Live).Should().Be("ce poste ne tient pas l'antenne");
        actions.ClickCart(1).Should().Be("ce poste ne tient pas l'antenne");
        actions.StartCart(1).Should().Be("ce poste ne tient pas l'antenne");
        air.Calls.Should().BeEmpty();
    }

    [Fact]
    public async Task Transport_modes_and_cartwall_use_the_existing_commands()
    {
        var (vm, air, engine, cartwall, _, actions) = Create();
        await cartwall.LoadAsync();
        actions.PlayNext().Should().BeNull();
        actions.Fade().Should().BeNull();
        actions.Stop().Should().BeNull();
        actions.SetMode(PlayoutMode.Live).Should().BeNull();
        air.Calls.Should().Equal("PlayNext", "Fade", "Stop", "SetMode:Live");
        actions.ClickCart(3).Should().BeNull();
        engine.Calls.Should().Contain("trigger:2");
        actions.StartCart(1).Should().Be("case 1 vide");
        engine.States[0] = CartState.Playing;
        actions.StartCart(1).Should().BeNull("deja en lecture : rien a faire");
        actions.StopCart(1).Should().BeNull();
        engine.Calls.Should().Contain("stop:0");
        engine.States[1] = CartState.Ready;
        actions.StartCart(2).Should().BeNull();
        engine.Calls.Should().Contain("trigger:1");
        actions.StopCart(2).Should().BeNull("la case lancee s'arrete en fondu");
        engine.Calls.Should().Contain("stop:1");
        actions.StartCart(99).Should().Contain("hors de la page");
    }

    /// <summary>En AUTO, l'antenne du poste refuse les gestes de transport de la console sans rien envoyer ; mode et cartwall agissent.</summary>
    [Fact]
    public async Task In_auto_the_window_refuses_console_transport_but_modes_and_carts_still_act()
    {
        var (vm, air, engine, cartwall, _, actions) = Create(mode: PlayoutMode.Auto);
        await cartwall.LoadAsync();
        actions.IsTransportLocked.Should().BeTrue();
        var onAir = vm.Decks.First(d => d.IsOnAir);
        actions.PlayNext().Should().Contain("ignoré en AUTO");
        actions.Fade().Should().Contain("ignoré en AUTO");
        actions.Stop().Should().Contain("ignoré en AUTO");
        actions.StopDeck(onAir.Name).Should().Contain("ignoré en AUTO");
        actions.FadeDeck(onAir.Name).Should().Contain("ignoré en AUTO");
        air.Calls.Should().BeEmpty("rien ne part vers l'antenne");
        actions.ClickCart(3).Should().BeNull();
        engine.Calls.Should().Contain("trigger:2");
        actions.SetMode(PlayoutMode.Assist).Should().BeNull();
        air.Calls.Should().Equal("SetMode:Assist");
    }

    [Fact]
    public async Task Pfl_and_server_trigger_report_what_they_can_do()
    {
        var (vm, _, _, _, logs, actions) = Create(key => Task.FromResult<string?>(key == "micro" ? null : "403 : interdit"));
        var onAir = vm.Decks.First(d => d.IsOnAir);
        var ready = vm.Decks.First(d => d.IsReady);
        actions.PflDeck(onAir.Name, true).Should().Contain("pré-écoute indisponible", "pas de PFL sur le deck a l'antenne");
        actions.PflDeck(ready.Name, false).Should().BeNull("deja eteint : rien a faire");
        actions.PflDeck(ready.Name, null).Should().BeNull("bascule demandee : la commande PFL du deck est executee");
        (await actions.ServerTriggerAsync("micro")).Should().BeNull();
        (await actions.ServerTriggerAsync("autre")).Should().Contain("403");
        logs.Should().ContainSingle().Which.Should().Contain("« autre » refusé");
        var (_, _, _, _, _, offline) = Create();
        (await offline.ServerTriggerAsync("micro")).Should().Be("pas de serveur relié");
    }
}
