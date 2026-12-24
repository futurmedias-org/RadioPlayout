using System.Text.Json;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Audio.Recording;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Desktop.Composition;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Volume d'ecoute (cue, mix, PFL) sur un vrai moteur dont les blocs sont rendus a la main : il agit pendant l'ecoute, en rampe, sur le seul bus
/// casque, jamais sur un bus d'antenne ni sur les marqueurs ; il se garde dans le fichier du poste. Un test headless mesure les echantillons
/// rendus, il ne prouve pas ce qu'on entend sur une vraie carte son.
/// </summary>
public sealed class ListenVolumeTests : IDisposable
{
    private const float Tone = 0.3f;
    private const int Block = 480;

    /// <summary>Signal continu : chaque echantillon rendu vaut exactement le signal multiplie par le gain, rampe comprise.</summary>
    private sealed class ConstantDecoders : IAudioDecoderFactory
    {
        public bool Supports(string path) => true;
        public IAudioDecoder Open(string path, AudioFormat target) => new Constant(target);

        private sealed class Constant : IAudioDecoder
        {
            private readonly AudioFormat _format;
            private long _left;
            public Constant(AudioFormat format) { _format = format; _left = format.SampleRate * 5L; }
            public AudioFormat Format => _format;
            public TimeSpan? TotalDuration => TimeSpan.FromSeconds(5);
            public void Seek(TimeSpan position) => _left = Math.Max(0, _format.SampleRate * 5L - _format.FramesFromDuration(position));
            public int Read(Span<float> interleaved, int frames)
            {
                int n = (int)Math.Min(frames, _left);
                interleaved[..(n * _format.Channels)].Fill(Tone);
                _left -= n;
                return n;
            }
            public void Dispose() { }
        }
    }

    /// <summary>Le poste sans carte son : bus casque, cartwall et un bus d'antenne, rendus a la main par le test.</summary>
    private sealed class Bench : IDisposable
    {
        public readonly AudioEngine Engine;
        public readonly MixBus Pfl, Carts, Air;
        public readonly StationAudio Audio;

        public Bench()
        {
            Engine = new AudioEngine(new AudioFormat(48000, 2), new NullAudioBackend(), new ConstantDecoders(), new AudioEngineOptions(MaxPlayersPerBus: 48, PlayerRingSeconds: 2));
            Pfl = Engine.CreateBus("PFL");
            Carts = Engine.CreateBus("CARTWALL");
            Air = Engine.CreateBus("AIR");
            Audio = new StationAudio(Engine, Pfl, Carts, isSoftwareClock: true);
        }

        public ListenVolumes Listen => Audio.Listen;

        public float[] Render(MixBus bus, int blocks = 1)
        {
            var all = new float[blocks * Block * 2];
            for (int i = 0; i < blocks; i++) ((IAudioRenderCallback)bus).Render(all.AsSpan(i * Block * 2, Block * 2), Block);
            return all;
        }

        /// <summary>Rend des blocs jusqu'a ce que la condition tienne (le decodeur prepare le fichier en parallele) ; la lecture a commence.</summary>
        public void RenderUntil(MixBus bus, Func<bool> condition)
        {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            while (!condition())
            {
                if (sw.ElapsedMilliseconds > 5000) throw new TimeoutException("la lecture ne demarre pas");
                Render(bus);
                Thread.Sleep(1);
            }
        }

        /// <summary>
        /// Rend jusqu'a ce que le dernier bloc du bus sonne. Juste apres le depart, le decodeur remplit l'anneau du player en parallele : sous
        /// charge (runner de CI), un bloc rendu trop tot sort vide, et les cretes « du dernier bloc » lues alors valent 0. On n'affirme rien sur un
        /// tel bloc : les mesures portent sur un bloc qui sonne.
        /// </summary>
        public void RenderUntilSounding(MixBus bus) => RenderUntil(bus, () => bus.PeakLeft > 0f);

        public void Dispose() => Audio.Dispose();
    }

    private static void StartCue(Bench b)
    {
        b.Audio.CueAudition.Play("tone", 0, null, 0f);
        b.RenderUntil(b.Pfl, () => b.Audio.CueAudition.Peak.Left > 0f);
    }

    // ------------------------------------------------------------------ pendant l'ecoute

    [Fact]
    public void The_volume_scales_the_listening_bus_at_once_without_stopping_the_listening()
    {
        using var b = new Bench();
        b.Listen.SetPercent(ListenChannel.Cue, 100);
        StartCue(b);
        b.Render(b.Pfl).Should().OnlyContain(v => v == Tone, "100 % laisse le son tel quel");
        int before = b.Audio.CueAudition.PositionMs;

        b.Listen.SetPercent(ListenChannel.Cue, 50);
        b.Render(b.Pfl)[0].Should().BeLessThan(Tone, "le premier bloc rendu apres le geste suit deja le curseur");
        b.Render(b.Pfl, 5);
        b.Render(b.Pfl).Should().OnlyContain(v => Math.Abs(v - Tone * 0.25f) < 1e-5f, "50 % = le carre, soit −12 dB");

        b.Audio.CueAudition.IsPlaying.Should().BeTrue("le volume ne coupe pas l'ecoute");
        b.Audio.CueAudition.PositionMs.Should().BeGreaterThan(before, "la tete de lecture continue, sans repartir");
    }

    [Fact]
    public void The_change_ramps_sample_by_sample_so_that_it_cannot_click()
    {
        using var b = new Bench();
        StartCue(b);
        b.Render(b.Pfl);

        b.Listen.SetPercent(ListenChannel.Cue, 0);
        var samples = b.Render(b.Pfl, 8);
        float largest = 0f;
        for (int i = 2; i < samples.Length; i += 2) largest = Math.Max(largest, Math.Abs(samples[i] - samples[i - 2]));

        float step = (float)(1000.0 / (ListenVolumeStage.RampMs * 48000));
        largest.Should().BeLessThanOrEqualTo(Tone * step * 1.01f, "aucun saut entre deux echantillons : 100 % a 0 % se fait en {0} ms", ListenVolumeStage.RampMs);
        samples[..2].Should().OnlyContain(v => v > Tone * 0.99f, "la rampe part du niveau d'avant");
        int rampFrames = (int)Math.Ceiling(ListenVolumeStage.RampMs * 48);
        samples[(rampFrames * 2 + 2)..].Should().OnlyContain(v => v == 0f, "elle est finie en {0} ms, signal coupe", ListenVolumeStage.RampMs);
        b.Listen.Stage.CurrentGain.Should().Be(0f);
    }

    [Fact]
    public void Each_listening_uses_its_own_setting_and_a_setting_not_in_service_changes_nothing()
    {
        using var b = new Bench();
        b.Listen.SetPercent(ListenChannel.Cue, 80);
        b.Listen.SetPercent(ListenChannel.Mix, 50);
        b.Listen.SetPercent(ListenChannel.Pfl, 20);

        b.Audio.CueAudition.Play("tone", 0, null, 0f);
        b.Listen.Active.Should().Be(ListenChannel.Cue);
        b.Listen.Stage.TargetGain.Should().BeApproximately(0.64f, 1e-5f);

        b.Audio.PflAudition.Play("tone", 0, null, 0f);
        b.Listen.Active.Should().Be(ListenChannel.Pfl, "le meme player, mais le volume de la pre-ecoute");
        b.Listen.Stage.TargetGain.Should().BeApproximately(0.04f, 1e-5f);

        b.Listen.SetPercent(ListenChannel.Cue, 10);
        b.Listen.Stage.TargetGain.Should().BeApproximately(0.04f, 1e-5f, "le curseur du cue n'agit pas sur la pre-ecoute en cours");
        b.Listen.SetPercent(ListenChannel.Pfl, 30);
        b.Listen.Stage.TargetGain.Should().BeApproximately(0.09f, 1e-5f, "le sien, tout de suite");

        var studio = StationStudio.For(b.Audio, Path.GetTempPath());
        studio.MixAudition().PlayTransition(new MixAuditionRequest("tone", 0, 1000, 500, 0, 0f, "tone", 0, null, 0, 0f));
        b.Listen.Active.Should().Be(ListenChannel.Mix);
        b.Listen.Stage.TargetGain.Should().BeApproximately(0.25f, 1e-5f);
        studio.Dispose();
    }

    [Fact]
    public void Only_one_listening_at_a_time_on_the_headphone_bus()
    {
        using var b = new Bench();
        var studio = StationStudio.For(b.Audio, Path.GetTempPath());
        var mix = studio.MixAudition();
        var request = new MixAuditionRequest("tone", 0, 1000, 500, 0, 0f, "tone", 0, null, 0, 0f);

        b.Audio.PflAudition.Play("tone", 0, null, 0f);
        b.RenderUntil(b.Pfl, () => b.Audio.PflAudition.Peak.Left > 0f);
        mix.PlayTransition(request);
        b.RenderUntil(b.Pfl, () => !b.Audio.PflAudition.IsPlaying);

        b.RenderUntil(b.Pfl, () => mix.IsPlaying && mix.Peak.Left > 0f);
        b.Audio.PflAudition.Play("tone", 0, null, 0f);
        mix.IsPlaying.Should().BeFalse("la pre-ecoute remplace l'ecoute de la transition");
        studio.Dispose();
    }

    [Fact]
    public void Meters_show_the_level_of_the_sound_not_the_position_of_the_slider()
    {
        using var b = new Bench();
        var studio = StationStudio.For(b.Audio, Path.GetTempPath());

        StartCue(b);
        b.Listen.SetPercent(ListenChannel.Cue, 10);
        b.Render(b.Pfl, 5); // la rampe du volume (30 ms) se termine
        b.RenderUntilSounding(b.Pfl);
        b.Audio.CueAudition.Peak.Left.Should().BeApproximately(Tone, 1e-4f, "vumetre du cue : le player, avant le volume");
        b.Pfl.PeakLeft.Should().BeApproximately(Tone * 0.01f, 1e-4f, "ce qui part au casque suit le curseur");

        var mix = studio.MixAudition();
        b.Listen.SetPercent(ListenChannel.Mix, 10);
        mix.PlayTransition(new MixAuditionRequest("tone", 0, 1000, 500, 0, 0f, "tone", 0, null, 0, 0f));
        b.RenderUntil(b.Pfl, () => mix.Peak.Left > 0f);
        b.Render(b.Pfl, 5); // la rampe du volume (30 ms) se termine
        b.RenderUntilSounding(b.Pfl); // en CI, le 5e bloc pouvait sortir vide : vumetre lu a 0
        mix.Peak.Left.Should().BeApproximately(Tone, 1e-4f, "vumetre du mix : une saturation reste visible, volume baisse");
        b.Pfl.PeakLeft.Should().BeApproximately(Tone * 0.01f, 1e-4f);
        studio.Dispose();
    }

    [Fact]
    public void Rendering_with_the_volume_stage_does_not_allocate()
    {
        using var b = new Bench();
        var buffer = new float[Block * 2];
        var bus = (IAudioRenderCallback)b.Pfl;
        var stage = b.Listen.Stage;
        void Run(int blocks)
        {
            for (int i = 0; i < blocks; i++)
            {
                if (i % 10 == 0) stage.TargetGain = i % 20 == 0 ? 0.2f : 0.8f;
                bus.Render(buffer, Block);
            }
        }
        Run(2000); // chauffe : le JIT par paliers peut encore allouer sur les premiers appels
        long best = long.MaxValue;
        for (int attempt = 0; attempt < 3; attempt++)
        {
            long before = GC.GetAllocatedBytesForCurrentThread();
            Run(500);
            best = Math.Min(best, GC.GetAllocatedBytesForCurrentThread() - before);
        }
        best.Should().Be(0, "contrat temps reel du moteur");
    }

    // ------------------------------------------------------------------ jamais l'antenne

    [Fact]
    public void The_volume_never_reaches_an_air_bus()
    {
        using var b = new Bench();
        var air = b.Engine.CreatePlayer(b.Air);
        air.Load(new PlayerItem("tone", TimeSpan.Zero, null, null, TimeSpan.Zero));
        air.Play();
        b.RenderUntil(b.Air, () => air.State == PlayerState.Playing);
        b.Render(b.Air);
        StartCue(b);

        foreach (var channel in Enum.GetValues<ListenChannel>()) b.Listen.SetPercent(channel, 0);
        b.Render(b.Pfl, 8);
        b.Render(b.Pfl).Should().OnlyContain(v => v == 0f, "le casque est coupe");

        b.Render(b.Air, 20).Should().OnlyContain(v => v == Tone, "l'antenne ne bouge pas d'un echantillon");
        b.Air.Dsp.Should().BeNull("aucun etage d'ecoute sur un bus d'antenne");
        b.Air.MasterGain.Should().Be(1f);
        b.Carts.Dsp.Should().BeNull("le cartwall non plus");
        b.Pfl.MasterGain.Should().Be(1f);
        b.Pfl.Dsp!.Stages.Should().ContainSingle().Which.Should().BeSameAs(b.Listen.Stage);
    }

    [Fact]
    public void The_air_buses_of_the_post_never_carry_the_volume_stage()
    {
        string dir = NewDir();
        var config = new ClientConfig { StoragePath = Path.Combine(dir, "client.json") };
        using var host = new AudioHost(config, _ => { }, softwareOnly: true, dir);
        host.AirBus("AIR", config.Air).Dsp.Should().BeNull();
        host.AirBus("AIR B", new AudioBusConfig()).Dsp.Should().BeNull();
        host.Station.PflBus.Dsp.Should().NotBeNull();
        host.Station.CartwallBus.Dsp.Should().BeNull();
    }

    // ------------------------------------------------------------------ ce qui s'ecoute a 100 %

    [Fact]
    public void A_voice_track_is_heard_at_full_level_whatever_the_other_settings()
    {
        using var b = new Bench();
        b.Listen.SetPercent(ListenChannel.Pfl, 20);
        b.Audio.PflAudition.Play("tone", 0, null, 0f);
        b.RenderUntil(b.Pfl, () => b.Audio.PflAudition.Peak.Left > 0f);

        var studio = StationStudio.For(b.Audio, NewDir(), new NullAudioInputBackend());
        var previous = new PlaylistEntry { Id = 1, Title = "avant", FilePath = "tone", DurationMs = 5000, Cues = new(0, 5000, null, null, 4000, null, null, 0) };
        using var session = studio.VoiceTrackSession(previous, null);
        studio.LastSessionSimulated.Should().BeFalse();
        session.StartPreview();

        b.Listen.Active.Should().BeNull("le voice track n'a pas de reglage");
        b.Listen.Stage.TargetGain.Should().Be(1f);
        b.RenderUntil(b.Pfl, () => !b.Audio.PflAudition.IsPlaying);
        studio.Dispose();
    }

    [Fact]
    public async Task The_test_beep_is_heard_at_full_level()
    {
        string dir = NewDir();
        var config = new ClientConfig { StoragePath = Path.Combine(dir, "client.json") };
        using var host = new AudioHost(config, _ => { }, softwareOnly: true, dir);
        host.Station.Listen.SetPercent(ListenChannel.Pfl, 0);
        host.Station.Listen.Begin(ListenChannel.Pfl, () => { });
        host.Station.Listen.Stage.TargetGain.Should().Be(0f);
        using var cancelled = new CancellationTokenSource();
        cancelled.Cancel();
        await host.TestAsync(BusKind.Pfl, config.Pfl, cancelled.Token);
        host.Station.Listen.Active.Should().BeNull();
        host.Station.Listen.Stage.TargetGain.Should().Be(1f, "un volume a 0 % ne doit pas faire croire que la sortie est muette");
    }

    // ------------------------------------------------------------------ configuration du poste

    [Fact]
    public void The_three_volumes_survive_a_round_trip_in_the_file()
    {
        string path = Path.Combine(NewDir(), "client.json");
        var config = new ClientConfig { StoragePath = path, ClientName = "STUDIO-1" };
        config.ListenVolume.CuePercent = 80;
        config.ListenVolume.MixPercent = 55;
        config.ListenVolume.PflPercent = 0;
        config.Save();

        var read = ClientConfig.Load(path);
        read.ListenVolume.CuePercent.Should().Be(80);
        read.ListenVolume.MixPercent.Should().Be(55);
        read.ListenVolume.PflPercent.Should().Be(0, "0 % est un reglage, pas une absence");
        read.Clone().ListenVolume.MixPercent.Should().Be(55);
        ClientConfig.Parse(config.ToJson()).ListenVolume.CuePercent.Should().Be(80);
    }

    [Fact]
    public void A_file_without_the_keys_gives_full_volume_and_a_hand_edited_value_stays_in_range()
    {
        var old = ClientConfig.Parse("""{ "configVersion": 2, "serverUrl": "http://serveur:8080", "clientName": "STUDIO-1" }""");
        old.ListenVolume.CuePercent.Should().Be(100);
        old.ListenVolume.MixPercent.Should().Be(100);
        old.ListenVolume.PflPercent.Should().Be(100);

        var empty = ClientConfig.Parse("""{ "listenVolume": null }""");
        empty.ListenVolume.Should().NotBeNull();
        empty.ListenVolume.PflPercent.Should().Be(100);

        var partial = ClientConfig.Parse("""{ "listenVolume": { "mixPercent": 40 } }""");
        partial.ListenVolume.MixPercent.Should().Be(40);
        partial.ListenVolume.CuePercent.Should().Be(100);

        var edited = ClientConfig.Parse("""{ "listenVolume": { "cuePercent": 400, "pflPercent": -3 } }""");
        edited.ListenVolume.CuePercent.Should().Be(100);
        edited.ListenVolume.PflPercent.Should().Be(0);
    }

    [AvaloniaFact]
    public async Task The_slider_writes_the_post_file_shortly_after_it_stops_and_nothing_else_in_it()
    {
        await using var post = new DemoPost(1600, 900);
        string path = post.Config.StoragePath!;
        // Le fichier a change depuis le demarrage (place d'une fenetre detachee, copie des Parametres) : il garde ce qu'il dit.
        var disk = new ClientConfig { StoragePath = path, ClientName = "ECRIT-AILLEURS" };
        disk.Save();

        post.Shell.Antenne.PflVolume!.Percent = 42;
        post.Config.ListenVolume.PflPercent.Should().Be(42, "en memoire tout de suite");
        ClientConfig.Load(path).ListenVolume.PflPercent.Should().Be(100, "pas d'ecriture a chaque mouvement du curseur");

        post.Tick((int)(ListenVolumesViewModel.SaveDelay.TotalMilliseconds / 40) + 2);
        var read = ClientConfig.Load(path);
        read.ListenVolume.PflPercent.Should().Be(42);
        read.ClientName.Should().Be("ECRIT-AILLEURS");

        // Session suivante : le reglage revient, sur le curseur et dans le moteur.
        var volumes = new ListenVolumes();
        var next = new ListenVolumesViewModel(volumes, read, new Radio.Client.Presentation.Services.ManualUiClock());
        next.Pfl.Percent.Should().Be(42);
        next.Pfl.PercentText.Should().Be("42 %");
        next.Cue.Percent.Should().Be(100);
        volumes.Percent(ListenChannel.Pfl).Should().Be(42);
    }

    [AvaloniaFact]
    public async Task Moving_a_volume_leaves_the_settings_screen_clean_and_saving_it_keeps_the_volume()
    {
        await using var post = new DemoPost(1600, 900);
        var s = post.Shell.Settings;
        post.Shell.Navigate("parametres");
        post.Tick(3);
        s.IsDirty.Should().BeFalse();

        post.Shell.Antenne.PflVolume!.Percent = 33;
        post.Tick();
        s.RefreshDirty();
        s.IsDirty.Should().BeFalse("ce volume s'enregistre seul : rien n'attend dans les Parametres");
        s.Badge.Should().BeEmpty();

        s.Settings.ClientName = "STUDIO-2";
        s.RefreshDirty();
        s.IsDirty.Should().BeTrue();
        await s.SaveCommand.ExecuteAsync(null);
        s.Settings.FooterIsError.Should().BeFalse(s.StatusText);
        post.Config.ListenVolume.PflPercent.Should().Be(33);
        var read = ClientConfig.Load(post.Config.StoragePath!);
        read.ListenVolume.PflPercent.Should().Be(33, "Enregistrer des Parametres n'efface pas le volume");
        read.ClientName.Should().Be("STUDIO-2");
    }

    // ------------------------------------------------------------------ jamais la fiche

    private static PlaylistItemViewModel FirstQueued(DemoPost post)
        => post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Duration > TimeSpan.FromSeconds(60));

    private static Slider LevelOf(DemoPost post, string name)
        => post.Find<ListenVolumeSlider>(name)!.GetVisualDescendants().OfType<Slider>().Single();

    private static CueEditorViewModel OpenCue(DemoPost post)
    {
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenCueEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);
        return post.Shell.CueEditor.Editor!;
    }

    // ------------------------------------------------------------------ la pastille : rampe, haut-parleur, molette

    private static Avalonia.Point CenterOf(DemoPost post, Avalonia.Controls.Control control, double shareX = 0.5)
        => control.TranslatePoint(new Avalonia.Point(control.Bounds.Width * shareX, control.Bounds.Height / 2), post.Window)!.Value;

    [AvaloniaFact]
    public async Task Clicking_the_ramp_sets_the_level_and_the_bars_follow()
    {
        await using var post = new DemoPost(1600, 900);
        OpenCue(post);
        var chip = post.Find<ListenVolumeSlider>("ListenVolume")!;
        var ramp = chip.GetVisualDescendants().OfType<Avalonia.Controls.Panel>().Single(p => p.Name == "Ramp");
        var bars = chip.GetVisualDescendants().OfType<VolumeBars>().Single();

        post.Window.MouseDown(CenterOf(post, ramp, 0.25), Avalonia.Input.MouseButton.Left);
        post.Window.MouseUp(CenterOf(post, ramp, 0.25), Avalonia.Input.MouseButton.Left);
        post.Tick(2);

        post.Shell.CueEditor.ListenVolume!.Percent.Should().BeInRange(15, 35, "la rampe est un vrai curseur, sous le clic");
        bars.Value.Should().Be(post.Shell.CueEditor.ListenVolume.Percent);
    }

    [AvaloniaFact]
    public async Task The_speaker_cuts_the_volume_and_brings_back_the_level_before()
    {
        await using var post = new DemoPost(1600, 900);
        OpenCue(post);
        var volume = post.Shell.CueEditor.ListenVolume!;
        volume.Percent = 60;
        post.Tick(2);
        volume.IconKey.Should().Be("Icon.volume-2");
        var mute = post.Find<ListenVolumeSlider>("ListenVolume")!.GetVisualDescendants().OfType<Avalonia.Controls.Button>().Single(b => b.Name == "Mute");

        post.Window.MouseDown(CenterOf(post, mute), Avalonia.Input.MouseButton.Left);
        post.Window.MouseUp(CenterOf(post, mute), Avalonia.Input.MouseButton.Left);
        post.Tick(2);
        volume.Percent.Should().Be(0);
        volume.IsMuted.Should().BeTrue();
        volume.IconKey.Should().Be("Icon.volume-x");
        post.Config.ListenVolume.CuePercent.Should().Be(0);

        post.Window.MouseDown(CenterOf(post, mute), Avalonia.Input.MouseButton.Left);
        post.Window.MouseUp(CenterOf(post, mute), Avalonia.Input.MouseButton.Left);
        post.Tick(2);
        volume.Percent.Should().Be(60, "le niveau d'avant revient");

        volume.Percent = 30;
        volume.IconKey.Should().Be("Icon.volume-1", "le haut-parleur dit le niveau");
    }

    [AvaloniaFact]
    public async Task The_wheel_moves_the_level_by_five_and_stays_within_bounds()
    {
        await using var post = new DemoPost(1600, 900);
        OpenCue(post);
        var volume = post.Shell.CueEditor.ListenVolume!;
        var chip = post.Find<ListenVolumeSlider>("ListenVolume")!;
        volume.Percent = 50;
        post.Tick(2);

        post.Window.MouseWheel(CenterOf(post, chip), new Avalonia.Vector(0, 1));
        post.Tick();
        volume.Percent.Should().Be(55);
        post.Window.MouseWheel(CenterOf(post, chip), new Avalonia.Vector(0, -1));
        post.Window.MouseWheel(CenterOf(post, chip), new Avalonia.Vector(0, -1));
        post.Tick();
        volume.Percent.Should().Be(45);

        volume.Percent = 98;
        post.Window.MouseWheel(CenterOf(post, chip), new Avalonia.Vector(0, 1));
        post.Tick();
        volume.Percent.Should().Be(100, "jamais au-dessus de 100 %");
    }

    [AvaloniaFact]
    public async Task Moving_the_volume_while_listening_in_the_cue_editor_leaves_the_sheet_untouched()
    {
        await using var post = new DemoPost(1600, 900);
        var listen = post.Session.Studio!.Listen;
        var ed = OpenCue(post);
        double gain = ed.GainDb;
        bool manual = ed.GainIsManual;
        int cueIn = ed.CueInMs, cueOut = ed.CueOutMs;
        ed.TogglePlayCommand.Execute(null);
        post.Tick(2);
        ed.IsPlaying.Should().BeTrue();
        listen.Active.Should().Be(ListenChannel.Cue);

        LevelOf(post, "ListenVolume").Value = 40;
        post.Tick(2);

        post.Shell.CueEditor.ListenVolume!.Percent.Should().Be(40);
        listen.Stage.TargetGain.Should().BeApproximately(0.16f, 1e-5f);
        post.Config.ListenVolume.CuePercent.Should().Be(40);
        ed.IsPlaying.Should().BeTrue("le volume ne coupe pas l'ecoute");
        ed.IsDirty.Should().BeFalse("le volume n'est pas une modification de la fiche");
        ed.SaveCommand.CanExecute(null).Should().BeFalse();
        ed.GainDb.Should().Be(gain);
        ed.GainIsManual.Should().Be(manual);
        (ed.CueInMs, ed.CueOutMs).Should().Be((cueIn, cueOut));
        post.Shell.CueEditor.Badge.Should().BeEmpty();
        ed.StopAudition();
    }

    [AvaloniaFact]
    public async Task Moving_the_volume_in_the_mix_editor_changes_neither_the_transition_nor_the_playlist()
    {
        await using var post = new DemoPost(1600, 900);
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenMixEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);
        var mix = post.Shell.MixEditor.Editor!;
        var transition = mix.Transition;
        var cues = post.Main.SelectedItem!.Cues;
        mix.TogglePlayCommand.Execute(null);
        post.Tick(2);
        post.Session.Studio!.Listen.Active.Should().Be(ListenChannel.Mix);

        LevelOf(post, "ListenVolume").Value = 25;
        post.Tick(2);

        post.Session.Studio.Listen.Stage.TargetGain.Should().BeApproximately(0.0625f, 1e-5f);
        post.Config.ListenVolume.MixPercent.Should().Be(25);
        mix.IsDirty.Should().BeFalse();
        mix.Transition.Should().BeSameAs(transition);
        post.Main.SelectedItem!.Cues.Should().Be(cues);
        mix.StopAudition();
    }

    [AvaloniaFact]
    public async Task The_pfl_slider_is_the_same_on_every_screen_and_the_item_gain_is_passed_unchanged()
    {
        await using var post = new DemoPost(1600, 900);
        var pfl = post.Shell.Antenne.PflVolume!;
        post.Shell.Library.Browser.PflVolume.Should().BeSameAs(pfl);
        post.Shell.Programming.LogPage.Media!.PflVolume.Should().BeSameAs(pfl);
        post.Shell.Programming.VoicePage.ListenVolume.Should().BeSameAs(pfl);
        post.Shell.Airchecks.ListenVolume.Should().BeSameAs(pfl);
        post.Shell.CueEditor.ListenVolume.Should().NotBeSameAs(pfl);
        post.Shell.MixEditor.ListenVolume.Should().NotBeSameAs(post.Shell.CueEditor.ListenVolume);

        LevelOf(post, "PflVolume").Value = 60;
        post.Tick();
        pfl.PercentText.Should().Be("60 %");
        pfl.DbText.Should().Be("−8,9 dB");

        post.Shell.Navigate("mediatheque");
        post.Wait(post.Shell.Library.EnsureLoadedAsync());
        post.Tick(3);
        LevelOf(post, "PflVolume").Value.Should().Be(60, "la Médiathèque montre le meme reglage");
    }

    [Fact]
    public void The_written_level_is_readable()
    {
        var volumes = new ListenVolumes();
        var vm = new ListenVolumesViewModel(volumes, null, null).Cue;
        vm.PercentText.Should().Be("100 %");
        vm.DbText.Should().Be("0,0 dB");
        vm.Percent = 50;
        vm.DbText.Should().Be("−12,0 dB");
        vm.ToolTip.Should().Contain("50 %").And.Contain("−12,0 dB").And.Contain("ni l'antenne");
        vm.Percent = 0;
        vm.DbText.Should().Be("coupé");
        vm.Percent = 250;
        vm.Percent.Should().Be(100, "le curseur ne pousse pas au-dela de 100 %");
    }

    // ------------------------------------------------------------------ clavier

    private static void Press(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick();
    }

    [AvaloniaFact]
    public async Task A_focused_slider_keeps_its_arrows_and_the_other_keys_stay_with_the_screen()
    {
        await using var post = new DemoPost(1600, 900);
        var ed = OpenCue(post);
        int cursor = ed.PlayheadMs;
        var slider = LevelOf(post, "ListenVolume");
        slider.Focus();
        post.Tick();

        Press(post, Key.Left);
        post.Shell.CueEditor.ListenVolume!.Percent.Should().Be(95, "les fleches reglent le curseur qui a le focus");
        ed.PlayheadMs.Should().Be(cursor, "elles ne deplacent pas le curseur de l'onde en meme temps");
        Press(post, Key.Right);
        post.Shell.CueEditor.ListenVolume.Percent.Should().Be(100);
        ed.IsDirty.Should().BeFalse();

        Press(post, Key.Space);
        ed.IsPlaying.Should().BeTrue("Espace reste l'ecoute de l'ecran, jamais une touche du curseur");
        Press(post, Key.Space);
        ed.IsPlaying.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task After_the_mouse_the_arrows_go_back_to_the_screen()
    {
        await using var post = new DemoPost(1600, 900);
        var ed = OpenCue(post);
        var slider = LevelOf(post, "ListenVolume");
        var at = slider.TranslatePoint(new Point(slider.Bounds.Width * 0.25, slider.Bounds.Height / 2), post.Window)!.Value;

        post.Window.MouseDown(at, MouseButton.Left);
        post.Tick();
        post.Window.MouseUp(at, MouseButton.Left);
        post.Tick();
        double volume = post.Shell.CueEditor.ListenVolume!.Percent;
        volume.Should().BeLessThan(60, "le clic regle le volume");

        int cursor = ed.PlayheadMs;
        Press(post, Key.Right);
        ed.PlayheadMs.Should().Be(cursor + CueEditorViewModel.CursorStepMs, "apres la souris, les fleches reviennent au curseur de l'onde");
        post.Shell.CueEditor.ListenVolume.Percent.Should().Be(volume);
    }

    [AvaloniaFact]
    public async Task Antenna_keys_still_work_with_the_focus_on_the_slider()
    {
        await using var post = new DemoPost(1600, 900);
        post.Main.IsAuto.Should().BeTrue();
        var slider = LevelOf(post, "PflVolume");
        slider.Focus();
        post.Tick();

        Press(post, Key.Down);
        post.Shell.Antenne.PflVolume!.Percent.Should().Be(95);

        post.Main.SelectedItem = FirstQueued(post);
        Press(post, Key.P, RawInputModifiers.Control);
        post.Main.IsPflPlaying.Should().BeTrue("Ctrl+P lance la pre-ecoute, curseur ou pas");
        post.Session.Studio!.Listen.Active.Should().Be(ListenChannel.Pfl);
        Press(post, Key.P, RawInputModifiers.Control);
        post.Main.IsPflPlaying.Should().BeFalse();
    }

    // ------------------------------------------------------------------ place dans la barre de la playlist

    public static IEnumerable<object[]> Widths() => new[] { 1280, 1366, 1440, 1536, 1600, 1680, 1920, 2560 }.Select(w => new object[] { w, w >= 1920 ? 1080 : 800 });

    [AvaloniaTheory]
    [MemberData(nameof(Widths))]
    public async Task The_playlist_bar_is_never_cut_whatever_the_width_even_while_listening(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        post.Main.SelectedItem = FirstQueued(post);
        post.Tick(3);
        ShouldFit(post, width);

        post.Main.PflSelectedCommand.Execute(null);
        post.Tick(3);
        post.Main.IsPflPlaying.Should().BeTrue();
        ShouldFit(post, width);
        post.Main.PflSelectedCommand.Execute(null);

        static void ShouldFit(DemoPost post, int width)
        {
            var bar = post.Find<StackPanel>("PlaylistBar")!;
            var list = post.Find<ListBox>("PlaylistList")!;
            var right = bar.TranslatePoint(new Point(bar.Bounds.Width, 0), list)!.Value.X;
            right.Should().BeLessThanOrEqualTo(list.Bounds.Width, $"{width} px : le dernier bouton de la barre reste dans le panneau");
            post.Find<TextBlock>("PlaylistSummaryText")!.IsEffectivelyVisible.Should().BeTrue();
        }
    }

    [AvaloniaTheory]
    [MemberData(nameof(Widths))]
    public async Task The_playlist_summary_stays_whole_when_nothing_is_listening(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(3);
        var summary = post.Find<TextBlock>("PlaylistSummaryText")!;
        var typeset = new TextBlock { Text = summary.Text, FontSize = summary.FontSize, FontFamily = summary.FontFamily, FontWeight = summary.FontWeight };
        typeset.Measure(Size.Infinity);
        summary.Bounds.Width.Should().BeGreaterThanOrEqualTo(typeset.DesiredSize.Width - 1, $"{width} px : le resume tient en entier");
    }

    [AvaloniaFact]
    public async Task At_1600_the_bar_keeps_its_title_beside_the_volume()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(3);
        var view = post.Window.GetVisualDescendants().OfType<AntenneScreenView>().Single();
        view.GetVisualDescendants().OfType<TextBlock>().Single(t => t.Classes.Contains("barTitle")).IsEffectivelyVisible.Should().BeTrue("les actions de la playlist ont quitte la barre : le titre y tient");
    }

    private readonly List<string> _dirs = new();

    public void Dispose()
    {
        foreach (var dir in _dirs) { try { Directory.Delete(dir, recursive: true); } catch (Exception) { } }
    }

    private string NewDir()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        _dirs.Add(dir);
        return dir;
    }
}
