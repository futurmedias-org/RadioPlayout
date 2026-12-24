using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Radio.Audio.Recording;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Settings;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;
using PlayoutMode = Radio.Client.Presentation.ViewModels.PlayoutMode;

namespace Radio.Client.Tests;

/// <summary>
/// Micro a l'antenne (studio local) : « Quand on est en LIVE et qu'on clique sur PAUSE, on doit pouvoir entendre uniquement le micro. »
/// Presentation (PAUSE en LIVE ouvre le micro, REPRENDRE le referme seulement s'il a ete ouvert par la pause, refus en AUTO, bouton grise
/// quand le serveur joue l'antenne), micro du poste (bus du player A, jamais le PFL ; reglages a chaud) et reglages (canal et niveau relus
/// et ecrits). Aucun vrai peripherique : entree logicielle et micro simule.
/// </summary>
public sealed class LiveMicrophoneTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    /// <summary>Controleur d'antenne : studio local qui tient l'antenne (CanSetGain) ou serveur qui la joue ; note les commandes.</summary>
    private sealed class FakeAir : IAirController
    {
        public FakeAir(bool posteHoldsAir) => CanSetGain = posteHoldsAir;
        public List<string> Calls { get; } = new();
        public string? Refusal { get; set; }
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult(Refusal); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> StopEntryAsync(long entryId) => Note("StopEntry");
        public Task<string?> FadeEntryAsync(long entryId) => Note("FadeEntry");
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode:" + mode);
        public Task<string?> MakeNextAsync(long entryId) => Note("MakeNext");
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note("Move");
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow");
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle");
        public Task<string?> RemoveAsync(long entryId) => Note("Remove");
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note("Insert");
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note("SetCues");
        public bool CanSetGain { get; set; }
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain");
        public Task<string?> ClearPlayedAsync() => Note("ClearPlayed");
        public Task<string?> ClearPendingAsync() => Note("ClearPending");
        public Task<string?> LoadNextHourAsync() => Note("LoadNextHour");
    }

    /// <summary>Antenne de demonstration en LIVE, ce poste tient l'antenne, micro simule.</summary>
    private static (MainViewModel Vm, SimulatedLiveMicrophone Mic, ManualUiClock Clock) Create(PlayoutMode mode = PlayoutMode.Live)
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService { Answer = true };
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        vm.Mode = mode;
        var mic = new SimulatedLiveMicrophone();
        vm.Microphone = mic;
        return (vm, mic, clock);
    }

    // ------------------------------------------------------------------ PAUSE en LIVE

    [Fact]
    public void Pause_in_live_freezes_the_music_and_opens_the_mic_then_resume_closes_it()
    {
        var (vm, mic, _) = Create();
        vm.HasControl.Should().BeTrue();
        vm.CanUseMic.Should().BeTrue();
        vm.IsMicOpen.Should().BeFalse();

        vm.TogglePauseCommand.Execute(null);
        vm.IsPaused.Should().BeTrue("la musique est figee");
        vm.IsMicOpen.Should().BeTrue("on n'entend plus que le micro");
        mic.IsOpen.Should().BeTrue();
        vm.LastInfo.Should().Be("Antenne en pause : seul le micro est à l'antenne (micro simulé)");
        vm.MicLabel.Should().Be("MICRO OUVERT");

        vm.TogglePauseCommand.Execute(null);
        vm.IsPaused.Should().BeFalse("la musique repart");
        vm.IsMicOpen.Should().BeFalse("la pause avait ouvert le micro : la reprise le referme");
        mic.IsOpen.Should().BeFalse();
        vm.LastInfo.Should().Be("Reprise : micro refermé");
        vm.MicLabel.Should().Be("MICRO");
    }

    [Fact]
    public void A_mic_opened_by_hand_stays_open_after_resume()
    {
        var (vm, mic, _) = Create();
        vm.ToggleMicCommand.Execute(null);
        vm.IsMicOpen.Should().BeTrue();

        vm.TogglePauseCommand.Execute(null);
        vm.IsMicOpen.Should().BeTrue();
        vm.TogglePauseCommand.Execute(null);
        vm.IsPaused.Should().BeFalse();
        vm.IsMicOpen.Should().BeTrue("ouvert a la main, il reste ouvert");
        mic.IsOpen.Should().BeTrue();
    }

    [Fact]
    public void A_mic_reopened_by_hand_during_the_pause_stays_open_and_a_resume_from_elsewhere_closes_the_pause_mic()
    {
        var (vm, _, _) = Create();
        vm.TogglePauseCommand.Execute(null);
        vm.ToggleMicCommand.Execute(null); // fermé a la main
        vm.ToggleMicCommand.Execute(null); // rouvert a la main : c'est desormais le sien
        vm.TogglePauseCommand.Execute(null);
        vm.IsMicOpen.Should().BeTrue();

        // Pause ouverte par ce poste, reprise venue d'ailleurs (serveur, autre operateur) : le micro de la pause se referme aussi.
        vm.ToggleMicCommand.Execute(null);
        vm.TogglePauseCommand.Execute(null);
        vm.IsMicOpen.Should().BeTrue();
        vm.IsPaused = false;
        vm.IsMicOpen.Should().BeFalse();
    }

    [Fact]
    public void Pause_in_assist_does_not_touch_the_mic()
    {
        var (vm, _, _) = Create(PlayoutMode.Assist);
        vm.TogglePauseCommand.Execute(null);
        vm.IsPaused.Should().BeTrue();
        vm.IsMicOpen.Should().BeFalse("seul LIVE ouvre le micro avec la pause");
        vm.ToggleMicCommand.CanExecute(null).Should().BeTrue("le bouton MICRO marche en ASSIST");
    }

    [Fact]
    public void Studio_local_pause_goes_through_the_controller_then_opens_and_closes_the_mic()
    {
        var (vm, mic, _) = Create();
        var air = new FakeAir(posteHoldsAir: true);
        vm.Air = air;
        vm.CanUseMic.Should().BeTrue("studio local qui tient l'antenne : le poste la joue");

        vm.TogglePauseCommand.Execute(null);
        air.Calls.Should().Equal("Pause");
        mic.IsOpen.Should().BeTrue();
        vm.IsPaused = true; // l'etat revient du moteur local

        vm.TogglePauseCommand.Execute(null);
        air.Calls.Should().Equal("Pause", "Unpause");
        mic.IsOpen.Should().BeFalse();

        // Pause refusee : la musique continue, le micro reste ferme.
        vm.IsPaused = false;
        air.Refusal = "Pause impossible";
        vm.TogglePauseCommand.Execute(null);
        mic.IsOpen.Should().BeFalse();
        vm.LastInfo.Should().Be("Pause impossible");
    }

    // ------------------------------------------------------------------ refus en AUTO, mode serveur

    [Fact]
    public void Auto_refuses_the_mic_with_the_transport_lock_sentence_and_closes_an_open_mic()
    {
        var (vm, mic, _) = Create(PlayoutMode.Auto);
        vm.ToggleMicCommand.CanExecute(null).Should().BeFalse("bouton MICRO desactive en AUTO, comme le transport");
        vm.MicToolTip.Should().Be(TransportLock.Hint);
        vm.ToggleMicKeyCommand.CanExecute(null).Should().BeTrue("la touche dit pourquoi elle ne fait rien");
        vm.ToggleMicKeyCommand.Execute(null);
        vm.LastInfo.Should().Be(TransportLock.Hint);
        mic.IsOpen.Should().BeFalse();

        vm.Mode = PlayoutMode.Live;
        vm.ToggleMicCommand.CanExecute(null).Should().BeTrue();
        vm.ToggleMicKeyCommand.Execute(null);
        mic.IsOpen.Should().BeTrue();
        vm.Mode = PlayoutMode.Auto;
        mic.IsOpen.Should().BeFalse("l'automation reprend seule : un micro ouvert ne pourrait plus se fermer d'ici");
        vm.IsMicOpen.Should().BeFalse();
        vm.LastInfo.Should().Be("Micro fermé : passage en AUTO");
    }

    [Fact]
    public void Linked_to_a_server_that_plays_the_air_the_mic_is_greyed_and_says_why()
    {
        var (vm, _, _) = Create();
        vm.Microphone = null; // telecommande : aucun micro ouvert par la session
        vm.Air = new FakeAir(posteHoldsAir: false);
        vm.IsMicOnServerAir.Should().BeTrue();
        vm.CanUseMic.Should().BeFalse();
        vm.ToggleMicCommand.CanExecute(null).Should().BeFalse("bouton grise");
        vm.ShowMicServerHint.Should().BeTrue("la phrase est ecrite sous la barre d'antenne");
        vm.MicUnavailableText.Should().Be("Antenne sur le serveur : le micro passe par la console");
        vm.MicToolTip.Should().Be(vm.MicUnavailableText);
        vm.MicHint.Should().Be("par la console");
        vm.ToggleMicKeyCommand.Execute(null);
        vm.LastInfo.Should().Be("Antenne sur le serveur : le micro passe par la console");

        // PAUSE en LIVE, en telecommande : la pause part au serveur, aucun micro ne s'ouvre ici.
        vm.TogglePauseCommand.Execute(null);
        vm.IsMicOpen.Should().BeFalse();
    }

    [Fact]
    public void A_studio_local_that_loses_the_air_closes_its_mic_and_greys_the_button()
    {
        var (vm, mic, clock) = Create();
        var air = new FakeAir(posteHoldsAir: true);
        vm.Air = air;
        vm.ToggleMicCommand.Execute(null);
        mic.IsOpen.Should().BeTrue();

        air.CanSetGain = false; // le serveur a repris l'antenne
        clock.Advance(TimeSpan.FromMilliseconds(40));
        mic.IsOpen.Should().BeFalse();
        vm.IsMicOpen.Should().BeFalse();
        vm.ToggleMicCommand.CanExecute(null).Should().BeFalse();
        vm.MicUnavailableText.Should().Be("Antenne sur le serveur : le micro passe par la console");
        vm.LastInfo.Should().Be("Micro fermé : l'antenne est repassée au serveur");
    }

    [Fact]
    public void The_demo_writes_simulated_mic_and_the_meter_moves_while_open()
    {
        var (vm, _, clock) = Create();
        vm.IsMicSimulated.Should().BeTrue();
        vm.MicHint.Should().Be("micro simulé");
        vm.MicToolTip.Should().Contain("micro simulé");
        vm.MicLevelDb.Should().Be(-60);
        vm.ToggleMicCommand.Execute(null);
        vm.LastInfo.Should().Be("Micro ouvert (micro simulé)");
        for (int i = 0; i < 5; i++) clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.MicLevelDb.Should().BeInRange(-30, -5, "le vumetre du voyant suit le niveau de parole simule");
        vm.ToggleMicCommand.Execute(null);
        vm.MicLevelDb.Should().Be(-60);
    }

    [Fact]
    public void The_mic_key_is_free_remappable_and_written_for_windows_and_macos()
    {
        var def = ShortcutCatalog.All.Single(d => d.Key == "Microphone");
        def.DefaultGesture.Should().Be("Ctrl+Shift+M");
        ShortcutCatalog.Display(def.DefaultGesture).Should().Be("Ctrl+Maj+M");
        ShortcutCatalog.Conflicts(ShortcutCatalog.Resolve(null)).Should().BeEmpty("la touche du micro ne prend celle d'aucune autre commande");
        ShortcutCatalog.FixedAntennaGestures.Should().NotContain(g => ShortcutCatalog.SameGesture(g, def.DefaultGesture));
        ShortcutCatalog.MeaningOf(def.DefaultGesture).Should().NotBeNull();
        ShortcutCatalog.UsesIn(ShortcutScope.Antenna).Should().Contain(u => ShortcutCatalog.SameGesture(u.Gesture, "Ctrl+Shift+M"));
        // Libelle macOS (« ⇧⌘M ») : MacShortcutLabelsTests du poste Avalonia (la plateforme d'affichage est globale, testee a part).

        var (vm, _, _) = Create();
        var bound = ShortcutCatalog.Bind(vm, "Microphone");
        bound.Should().NotBeNull();
        bound!.Value.Command.Should().BeSameAs(vm.ToggleMicKeyCommand);
        vm.MicHint.Should().Be("micro simulé");
        vm.Microphone = new FakeRealMic();
        vm.MicHint.Should().Be("Ctrl+Maj+M", "un vrai micro : la touche est ecrite sur le bouton");
        vm.MicKeyGesture = "F8";
        vm.MicHint.Should().Be("F8");
    }

    private sealed class FakeRealMic : ILiveMicrophone
    {
        public bool IsSimulated => false;
        public bool IsOpen { get; private set; }
        public string? Open() { IsOpen = true; return null; }
        public void Close() => IsOpen = false;
        public double TakePeakDbfs() => -20;
        public string Description => "Canal 2 · Entrée test";
        public string Apply(MicrophoneConfig microphone, VoiceTrackingConfig voice) => "appliqué";
        public void Dispose() { }
    }

    // ------------------------------------------------------------------ micro du poste (bus du player A)

    [Fact]
    public void The_studio_mic_goes_on_the_player_a_bus_only_and_applies_its_settings_hot()
    {
        using var engine = new AudioEngine(AudioFormat.Studio48, new NullAudioBackend(), new Radio.Audio.Decoding.FfmpegDecoderFactory("ffmpeg"), new AudioEngineOptions(MaxBufferFrames: 4096));
        var air = engine.CreateBus("AIR");
        var pfl = engine.CreateBus("PFL");
        var backend = new CountingInputBackend();
        var config = new MicrophoneConfig { DeviceId = "avio", ChannelCount = 1, ChannelOffset = 1, OnAirLevelDb = -3 };
        var voice = new VoiceTrackingConfig();
        using (var mic = new LiveMicrophone(air, backend, AudioApi.WasapiShared, config, voice))
        {
            air.LiveInputs.Should().ContainSingle().Which.Should().BeSameAs(mic.Source);
            pfl.LiveInputs.Should().BeEmpty("jamais sur le PFL : pas de larsen au casque");
            backend.Opened.Should().ContainSingle();
            backend.Opened[0].ChannelOffset.Should().Be(1);
            backend.Opened[0].ChannelCount.Should().Be(1, "Canal 2 en mono");
            mic.Source.LevelDb.Should().BeApproximately(-3, 1e-3);
            mic.Description.Should().Be("Canal 2 · Entrée logicielle");

            mic.Open().Should().BeNull();
            mic.IsOpen.Should().BeTrue();

            // Niveau et traitement : a chaud, sans rouvrir l'entree.
            var processing = mic.Source.Processing;
            mic.Apply(new MicrophoneConfig { DeviceId = "avio", ChannelCount = 1, ChannelOffset = 1, OnAirLevelDb = 4 }, new VoiceTrackingConfig { MakeupGainDb = 6 })
                .Should().Be("Micro à l'antenne : niveau et traitement appliqués tout de suite");
            mic.Source.LevelDb.Should().BeApproximately(4, 1e-3);
            mic.Source.Processing.Should().NotBeSameAs(processing);
            backend.Opened.Should().HaveCount(1);

            // Autre canal : l'entree se rouvre, le micro reste ouvert.
            mic.Apply(new MicrophoneConfig { DeviceId = "avio", ChannelCount = 2, ChannelOffset = 0, OnAirLevelDb = 4 }, new VoiceTrackingConfig { MakeupGainDb = 6 })
                .Should().StartWith("Micro à l'antenne : entrée rouverte (1-2 · ");
            backend.Opened.Should().HaveCount(2);
            backend.Opened[1].ChannelCount.Should().Be(2);
            mic.IsOpen.Should().BeTrue();
        }
        air.LiveInputs.Should().BeEmpty("la session fermee retire le micro du bus");
    }

    [Fact]
    public void A_missing_input_is_written_when_opening_and_retried_later()
    {
        using var engine = new AudioEngine(AudioFormat.Studio48, new NullAudioBackend(), new Radio.Audio.Decoding.FfmpegDecoderFactory("ffmpeg"), new AudioEngineOptions(MaxBufferFrames: 4096));
        var air = engine.CreateBus("AIR");
        var backend = new CountingInputBackend { Fail = "Impossible d'ouvrir l'entrée « avio » : périphérique absent" };
        using var mic = new LiveMicrophone(air, backend, AudioApi.WasapiShared, new MicrophoneConfig { DeviceId = "avio" }, new VoiceTrackingConfig());
        mic.Input.Should().BeNull();
        mic.Open().Should().Be("Impossible d'ouvrir l'entrée « avio » : périphérique absent");
        mic.IsOpen.Should().BeFalse();

        backend.Fail = null; // micro rebranche
        mic.Open().Should().BeNull();
        mic.IsOpen.Should().BeTrue();
        mic.Input.Should().NotBeNull();
    }

    /// <summary>Entree logicielle (NullAudioInputBackend) qui note les parametres d'ouverture, ou refuse comme un peripherique absent.</summary>
    private sealed class CountingInputBackend : IAudioInputBackend
    {
        private readonly NullAudioInputBackend _inner = new();
        public string? Fail { get; set; }
        public List<AudioInputSettings> Opened { get; } = new();
        public string Name => "test";
        public IReadOnlyList<AudioInputDeviceInfo> EnumerateInputDevices() => _inner.EnumerateInputDevices();
        public IAudioInput OpenInput(AudioInputSettings settings, IAudioCaptureCallback callback)
        {
            if (Fail is not null) throw new InvalidOperationException(Fail);
            Opened.Add(settings);
            return _inner.OpenInput(settings, callback);
        }
    }

    // ------------------------------------------------------------------ reglages

    private sealed class TwoChannelInputs : IAudioDeviceCatalog
    {
        public IReadOnlyList<AudioDeviceInfo> Outputs() => Array.Empty<AudioDeviceInfo>();
        public IReadOnlyList<AudioInputDeviceInfo> Inputs() => new[]
        {
            new AudioInputDeviceInfo("{avio}", "Dante AVIO USB", AudioApi.WasapiShared, true, 2, 48000),
            new AudioInputDeviceInfo("{matrix}", "Matrice virtuelle", AudioApi.WasapiShared, false, 8, 48000),
        };
    }

    private sealed class NullApplier : ISettingsApplier
    {
        public bool IsAirHeld => false;
        public Task<SettingsApplyResult> ApplyAsync(ClientConfig previous, ClientConfig next, CancellationToken ct = default) => Task.FromResult(new SettingsApplyResult(true, Array.Empty<string>(), false));
        public Task<string?> TestBusAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default) => Task.FromResult<string?>(null);
    }

    private static string TempConfigPath() => Path.Combine(Path.GetTempPath(), "radio-mic-tests", Guid.NewGuid().ToString("N"), "client.json");

    [Fact]
    public void Channel_and_on_air_level_are_written_and_read_back_from_client_json()
    {
        string path = TempConfigPath();
        var cfg = new ClientConfig { StoragePath = path };
        cfg.Microphone = new MicrophoneConfig { DeviceId = "{avio}", LatencyMs = 10, ChannelCount = 1, ChannelOffset = 1, OnAirLevelDb = -4.5 };
        cfg.Save();
        File.ReadAllText(path).Should().Contain("\"channelCount\": 1").And.Contain("\"channelOffset\": 1").And.Contain("\"onAirLevelDb\": -4.5");

        var back = ClientConfig.Load(path);
        back.Microphone.ChannelCount.Should().Be(1);
        back.Microphone.ChannelOffset.Should().Be(1);
        back.Microphone.OnAirLevelDb.Should().Be(-4.5);
        back.Microphone.ChannelLabel.Should().Be("Canal 2");
        back.Microphone.SameAs(cfg.Microphone).Should().BeTrue();
        back.Microphone.Clone().SameAs(back.Microphone).Should().BeTrue();
        back.Microphone.ToInputSettings(AudioApi.WasapiShared, AudioFormat.Studio48).Should().Be(new AudioInputSettings(AudioApi.WasapiShared, "{avio}", AudioFormat.Studio48, 10, 1, 1));

        var louder = back.Microphone.Clone();
        louder.OnAirLevelDb = 2;
        louder.SameAs(back.Microphone).Should().BeFalse();
        louder.SameInputAs(back.Microphone).Should().BeTrue("le niveau ne rouvre pas l'entree");
        var other = back.Microphone.Clone();
        other.ChannelOffset = 0;
        other.SameInputAs(back.Microphone).Should().BeFalse("un autre canal rouvre l'entree");

        // Ancien fichier sans ces champs : tous les canaux, 0 dB, comme avant.
        var old = ClientConfig.Parse("{\"configVersion\":2,\"microphone\":{\"deviceId\":\"x\",\"latencyMs\":20}}");
        (old.Microphone.ChannelCount, old.Microphone.ChannelOffset, old.Microphone.OnAirLevelDb).Should().Be((0, 0, 0d));
        old.Microphone.ToInputSettings(AudioApi.WasapiShared, AudioFormat.Studio48).SelectsChannels.Should().BeFalse();

        back.Microphone.OnAirLevelDb = 30;
        back.Validate().Should().Contain(e => e.StartsWith("Niveau du micro à l'antenne"));
        Directory.Delete(Path.GetDirectoryName(path)!, recursive: true);
    }

    [Fact]
    public void Settings_offer_each_channel_and_pair_and_keep_the_choice_in_the_draft()
    {
        var cfg = new ClientConfig { StoragePath = TempConfigPath(), ServerUrl = "http://serveur:8080" };
        cfg.Microphone = new MicrophoneConfig { DeviceId = "{avio}", ChannelCount = 1, ChannelOffset = 1, OnAirLevelDb = -2 };
        var vm = new SettingsViewModel(cfg, new TwoChannelInputs(), new NullApplier(), new StubDialogService { Answer = true }, ShortcutCatalog.IsValidGesture, "0.1.0");

        vm.MicrophoneChannelOptions.Select(o => o.Label).Should().Equal("Tous les canaux (conversion du pilote)", "Canal 1", "Canal 2", "1-2 (stéréo)");
        vm.SelectedMicrophoneChannel.Label.Should().Be("Canal 2");
        vm.MicrophoneOnAirLevelDb.Should().Be(-2);

        vm.SelectedMicrophoneChannel = vm.MicrophoneChannelOptions.Single(o => o.Label == "1-2 (stéréo)");
        vm.MicrophoneOnAirLevelDb = 3.5;
        var draft = vm.BuildDraft();
        (draft.Microphone.ChannelCount, draft.Microphone.ChannelOffset, draft.Microphone.OnAirLevelDb).Should().Be((2, 0, 3.5));
        vm.IsDirty.Should().BeTrue();

        // Matrice 8 canaux : chaque canal et chaque paire consecutive.
        vm.Microphone = vm.InputDevices.Single(d => d.Id == "{matrix}");
        vm.MicrophoneChannelOptions.Should().HaveCount(1 + 8 + 7);
        vm.SelectedMicrophoneChannel = vm.MicrophoneChannelOptions.Single(o => o.Label == "Canal 7");
        vm.BuildDraft().Microphone.ChannelOffset.Should().Be(6);

        // Retour sur l'AVIO 2 canaux : le canal 7 n'existe pas, retour a « tous les canaux ».
        vm.Microphone = vm.InputDevices.Single(d => d.Id == "{avio}");
        vm.SelectedMicrophoneChannel.Count.Should().Be(0);
        vm.BuildDraft().Microphone.ChannelCount.Should().Be(0);
    }

    [Fact]
    public void A_saved_channel_beyond_the_device_is_kept_and_shown_as_such()
    {
        var cfg = new ClientConfig { StoragePath = TempConfigPath() };
        cfg.Microphone = new MicrophoneConfig { DeviceId = "{avio}", ChannelCount = 1, ChannelOffset = 5 };
        var vm = new SettingsViewModel(cfg, new TwoChannelInputs(), new NullApplier(), new StubDialogService { Answer = true }, ShortcutCatalog.IsValidGesture, "0.1.0");
        vm.SelectedMicrophoneChannel.Label.Should().Be("Canal 6 (hors du périphérique)");
        vm.BuildDraft().Microphone.ChannelOffset.Should().Be(5, "rien n'est perdu tant qu'on ne choisit pas autre chose");
        vm.IsDirty.Should().BeFalse();
    }

    [Fact]
    public async Task The_applier_hands_mic_changes_to_the_live_mic_or_says_when_they_apply()
    {
        var previous = new ClientConfig();
        var next = previous.Clone();
        next.Microphone.OnAirLevelDb = 5;
        ClientConfig? seen = null;
        var withMic = new PosteSettingsApplier(() => true, liveMicChanged: c => { seen = c; return "Micro à l'antenne : niveau appliqué tout de suite"; });
        var result = await withMic.ApplyAsync(previous, next);
        result.Ok.Should().BeTrue("le niveau du micro se change meme quand ce poste tient l'antenne");
        result.Messages.Should().Contain("Micro à l'antenne : niveau appliqué tout de suite");
        seen!.Microphone.OnAirLevelDb.Should().Be(5);

        var withoutMic = new PosteSettingsApplier(() => false, liveMicChanged: _ => null);
        (await withoutMic.ApplyAsync(previous, next)).Messages.Should().Contain("Micro à l'antenne : pris en compte à la prochaine ouverture du studio local");
    }
}
