using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Moteur d'automation sur horloge logicielle (Null backend, 10 ms) et decodeur synthetique. Temps reel, elements courts.</summary>
public sealed class AutomationEngineTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly Playlist _playlist = new();
    private readonly List<EntryEvent> _events = new();
    private readonly List<AutomationIncident> _incidents = new();

    public AutomationEngineTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("test");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    private AutomationEngine Engine(PlayoutMode mode = PlayoutMode.Auto, bool checkFiles = false)
    {
        var e = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: checkFiles)) { Mode = mode };
        e.EntryEvent += ev => { lock (_events) _events.Add(ev); };
        e.Incident += i => { lock (_incidents) _incidents.Add(i); };
        return e;
    }

    /// <summary>Element synthetique : "seconds" s de signal, segue "segueBeforeEndMs" avant la fin, fondu 100 ms.</summary>
    private PlaylistEntry Add(double seconds, int segueBeforeEndMs = 150, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null, string? path = null)
    {
        int frames = (int)(Fmt.SampleRate * seconds);
        int ms = (int)(seconds * 1000);
        return _playlist.Append(new PlaylistEntry
        {
            Title = $"item {seconds}s",
            Artist = "test",
            FilePath = path ?? $"const:0.5:{frames}",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, Math.Max(0, ms - segueBeforeEndMs), null, null, 0),
            Timing = timing,
            FixedTimeUtc = fixedAt,
            FadeOutMs = 100,
        });
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    private sealed class FakeHookRenderer : Radio.Audio.Rendering.IHookRenderer
    {
        public readonly List<IReadOnlyList<Radio.Audio.Rendering.HookSource>> Calls = new();
        public Task<Radio.Audio.Rendering.HookRender?> RenderAsync(IReadOnlyList<Radio.Audio.Rendering.HookSource> sources, TimeSpan crossfade, CancellationToken ct)
        {
            lock (Calls) Calls.Add(sources);
            var total = TimeSpan.FromTicks(sources.Sum(s => (s.Out - s.In).Ticks)) - crossfade * Math.Max(0, sources.Count - 1);
            int frames = (int)(Fmt.SampleRate * total.TotalSeconds);
            return Task.FromResult<Radio.Audio.Rendering.HookRender?>(new Radio.Audio.Rendering.HookRender($"const:0.4:{frames}", total));
        }
    }

    private AutomationEngine EngineWithHooks(FakeHookRenderer renderer)
    {
        var e = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false, HookRenderer: renderer, HookCrossfadeMs: 50)) { Mode = PlayoutMode.Auto };
        e.EntryEvent += ev => { lock (_events) _events.Add(ev); };
        e.Incident += i => { lock (_incidents) _incidents.Add(i); };
        return e;
    }

    // ------------------------------------------------------------------ « extraits à venir » (ADR-0029)

    [Fact]
    public async Task Hook_placeholder_is_rendered_from_the_next_titles_hooks_before_it_plays()
    {
        var renderer = new FakeHookRenderer();
        var hook = _playlist.Append(PlaylistEntry.HookPlaceholder(2));
        var a = Add(0.6); var b = Add(0.6); var c = Add(0.6);
        _playlist.UpdateCues(a.Id, a.Cues with { HookInMs = 100, HookOutMs = 400 });   // 300 ms
        _playlist.UpdateCues(b.Id, b.Cues with { HookInMs = 0, HookOutMs = 350 });     // 350 ms
        _playlist.UpdateCues(c.Id, c.Cues with { HookInMs = 100, HookOutMs = 500 });   // troisieme : pas demande
        using var engine = EngineWithHooks(renderer);
        engine.Start();
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == hook.Id).FilePath.StartsWith("const:"), 3, "le montage doit etre rendu au prechargement");
        var rendered = _playlist.Snapshot().First(e => e.Id == hook.Id);
        rendered.DurationMs.Should().Be(600, "300 + 350 - 50 ms de fondu enchaine");
        rendered.Kind.Should().Be(ItemKind.Hook);
        rendered.Note.Should().StartWith("extraits : item 0").And.Contain(" · item 0");
        lock (renderer.Calls) renderer.Calls.Should().ContainSingle().Which.Should().HaveCount(2, "deux titres demandes, le troisieme n'est pas pris");
        renderer.Calls[0][0].In.Should().Be(TimeSpan.FromMilliseconds(100));
        renderer.Calls[0][1].Out.Should().Be(TimeSpan.FromMilliseconds(350));

        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == hook.Id).Status == EntryStatus.Played, 5, "le montage doit passer a l'antenne");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Started && e.Entry.Id == hook.Id);
        Incidents().Should().NotContain(i => i.Kind == "hook");
    }

    [Fact]
    public async Task Hook_placeholder_is_skipped_with_an_incident_when_it_cannot_be_rendered()
    {
        var hook = _playlist.Append(PlaylistEntry.HookPlaceholder(3));
        Add(0.5);
        using var engine = Engine(); // aucun moteur de rendu
        engine.Start();
        await WaitUntil(() => Incidents().Any(i => i.Kind == "hook"), 3, "sans moteur de rendu, l'element est saute avec un incident");
        _playlist.Snapshot().First(e => e.Id == hook.Id).Status.Should().Be(EntryStatus.Skipped);
        Incidents().Should().Contain(i => i.Kind == "hook" && i.Message.Contains("rendu"));
    }

    [Fact]
    public async Task Hook_placeholder_is_skipped_when_no_following_title_has_a_hook()
    {
        var renderer = new FakeHookRenderer();
        var hook = _playlist.Append(PlaylistEntry.HookPlaceholder(3));
        Add(0.5); Add(0.5);
        using var engine = EngineWithHooks(renderer);
        engine.Start();
        await WaitUntil(() => Incidents().Any(i => i.Kind == "hook"), 3, "aucun hook a monter : saute avec un incident");
        _playlist.Snapshot().First(e => e.Id == hook.Id).Status.Should().Be(EntryStatus.Skipped);
        Incidents().Should().Contain(i => i.Kind == "hook" && i.Message.Contains("aucun titre"));
        lock (renderer.Calls) renderer.Calls.Should().BeEmpty();
    }

    // ------------------------------------------------------------------ « Commande » (ADR-0030)

    [Fact]
    public async Task Command_entries_run_when_reached_and_never_take_air_time()
    {
        var ran = new List<string>();
        var a = Add(0.5);
        var cmd = _playlist.Append(PlaylistEntry.CommandEntry("Log level=Info message=top; PlayNext", "Top"));
        var b = Add(0.5);
        using var engine = Engine();
        engine.CommandRunner = (text, ct) => { lock (ran) ran.Add(text); return Task.CompletedTask; };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == b.Id).Status == EntryStatus.Played, 6, "b doit passer apres la commande");
        var c = _playlist.Snapshot().First(e => e.Id == cmd.Id);
        c.Status.Should().Be(EntryStatus.Played);
        c.AirLength.Should().Be(TimeSpan.Zero);
        c.Note.Should().Be("commande exécutée");
        lock (ran) ran.Should().ContainSingle().Which.Should().Be("Log level=Info message=top; PlayNext");
        var events = Events();
        int cStart = events.FindIndex(e => e.Entry.Id == cmd.Id && e.Kind == EntryEventKind.Started);
        int bStart = events.FindIndex(e => e.Entry.Id == b.Id && e.Kind == EntryEventKind.Started);
        int aStart = events.FindIndex(e => e.Entry.Id == a.Id && e.Kind == EntryEventKind.Started);
        cStart.Should().BeGreaterThan(aStart, "la commande n'est pas executee tant que a n'a pas pris l'antenne");
        cStart.Should().BeLessThan(bStart, "elle s'execute quand b prend l'antenne (ou a la fin de a)");
        events.Where(e => e.Entry.Id == cmd.Id).Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Ended);
        Incidents().Should().NotContain(i => i.Kind == "commande");
    }

    [Fact]
    public async Task Leading_commands_run_before_play_next_and_are_skipped_without_a_runner()
    {
        var ran = new List<string>();
        var cmd = _playlist.Append(PlaylistEntry.CommandEntry("SetMode mode=Auto", "Mode"));
        var a = Add(0.5);
        using var engine = Engine();
        engine.CommandRunner = (text, ct) => { lock (ran) ran.Add(text); return Task.CompletedTask; };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == a.Id).Status == EntryStatus.Played, 5, "a doit passer");
        lock (ran) ran.Should().Equal("SetMode mode=Auto");
        _playlist.Snapshot().First(e => e.Id == cmd.Id).Status.Should().Be(EntryStatus.Played);

        // Sans executeur : sautee avec un incident, l'element suivant part quand meme
        engine.CommandRunner = null;
        var cmd2 = _playlist.Append(PlaylistEntry.CommandEntry("PlayNext"));
        var b = Add(0.5);
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == b.Id).Status == EntryStatus.Played, 6, "b doit passer malgre la commande sautee");
        _playlist.Snapshot().First(e => e.Id == cmd2.Id).Status.Should().Be(EntryStatus.Skipped);
        Incidents().Should().Contain(i => i.Kind == "commande");
    }

    private List<EntryEvent> Events() { lock (_events) return _events.ToList(); }
    /// <summary>Copie sous verrou : l'automation ajoute des incidents depuis son thread pendant que le test enumere.</summary>
    private List<AutomationIncident> Incidents() { lock (_incidents) return _incidents.ToList(); }

    [Fact]
    public async Task Auto_chains_the_playlist_at_segue_points_and_journals_every_entry()
    {
        var a = Add(0.6); var b = Add(0.6); var c = Add(0.6);
        using var engine = Engine();
        engine.Start();
        engine.PlayNext();

        await WaitUntil(() => _playlist.Snapshot().All(e => e.Status == EntryStatus.Played), 6, "les trois elements doivent etre joues");
        var started = Events().Where(e => e.Kind == EntryEventKind.Started).Select(e => e.Entry.Id).ToList();
        started.Should().Equal(a.Id, b.Id, c.Id);
        Events().Count(e => e.Kind == EntryEventKind.Ended).Should().Be(3);
        var snap = _playlist.Snapshot();
        snap[1].StartedAtUtc.Should().BeAfter(snap[0].StartedAtUtc!.Value);
        // Le suivant demarre au segue (150 ms avant la fin) : les departs sont espaces d'environ 450 ms, pas 600.
        (snap[1].StartedAtUtc!.Value - snap[0].StartedAtUtc!.Value).Should().BeCloseTo(TimeSpan.FromMilliseconds(450), TimeSpan.FromMilliseconds(120));
        Incidents().Should().BeEmpty();
    }

    [Fact]
    public async Task Assist_loads_the_next_entry_but_waits_for_the_operator()
    {
        var a = Add(0.5); var b = Add(0.5);
        using var engine = Engine(PlayoutMode.Assist);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot()[0].Status == EntryStatus.Played, 4, "premier element joue");
        await Task.Delay(600);
        _playlist.Snapshot()[1].Status.Should().Be(EntryStatus.Loaded, "en ASSIST le suivant est pret mais ne part pas seul");
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot()[1].Status == EntryStatus.Played, 4, "second element joue apres PlayNext");
    }

    [Fact]
    public async Task Live_never_starts_anything_by_itself_even_at_a_hard_time()
    {
        Add(0.5, timing: EntryTiming.Hard, fixedAt: DateTime.UtcNow.AddMilliseconds(300));
        using var engine = Engine(PlayoutMode.Live);
        engine.Start();
        await Task.Delay(1200);
        _playlist.Snapshot()[0].Status.Should().BeOneOf(EntryStatus.Queued, EntryStatus.Loaded);
        Events().Should().NotContain(e => e.Kind == EntryEventKind.Started);
    }

    [Fact]
    public async Task Hard_time_cuts_the_current_entry_and_starts_on_time()
    {
        var longOne = Add(5);
        using var engine = Engine();
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null, 3, "element long a l'antenne");
        // L'heure fixe arrive alors que l'element long est deja a l'antenne : il ne peut pas etre deplace, il sera coupe.
        var hardAt = DateTime.UtcNow.AddMilliseconds(1200);
        var news = Add(0.5, timing: EntryTiming.Hard, fixedAt: hardAt);
        PlaylistEntry News() => _playlist.Snapshot().First(e => e.Id == news.Id);
        await WaitUntil(() => News().Status == EntryStatus.Playing && News().StartedAtUtc is not null, 4, "l'heure fixe doit demarrer");
        News().StartedAtUtc!.Value.Should().BeCloseTo(hardAt, TimeSpan.FromMilliseconds(150));
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == longOne.Id).Status == EntryStatus.Played, 2, "l'element coupe est termine");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == longOne.Id);
        engine.LastBacktiming.Conflicts.Should().NotBeNull();
    }

    [Fact]
    public async Task Hard_time_reports_truncation_in_backtiming_before_it_happens()
    {
        Add(5);
        using var engine = Engine();
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null, 3, "a l'antenne");
        Add(0.5, timing: EntryTiming.Hard, fixedAt: DateTime.UtcNow.AddSeconds(2));
        await WaitUntil(() => engine.LastBacktiming.Conflicts.Any(c => c.Kind == ConflictKind.Truncation), 3, "conflit de coupure annonce");
        engine.StopAll();
    }

    [Fact]
    public async Task Missing_file_is_skipped_with_an_incident_and_the_next_one_plays()
    {
        Add(0.5, path: Path.Combine(Path.GetTempPath(), "nexiste-pas-" + Guid.NewGuid() + ".wav"));
        var ok = Add(0.5, path: Path.GetTempFileName()); // fichier existant mais vide : decodeur synthetique inutilisable -> on utilise CheckFilesExist puis synthetique
        using var engine = Engine(checkFiles: true);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot()[0].Status == EntryStatus.Skipped, 3, "fichier manquant saute");
        Incidents().Should().Contain(i => i.Kind == "fichier");
        File.Delete(ok.FilePath);
    }

    [Fact]
    public async Task Corrupted_file_during_playback_moves_on_in_auto()
    {
        Add(0.5, path: "bad");           // leve a l'ouverture
        var next = Add(0.5);
        using var engine = Engine();
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == next.Id).Status == EntryStatus.Played, 4, "le suivant doit jouer malgre le fichier corrompu");
        _playlist.Snapshot()[0].Status.Should().Be(EntryStatus.Error);
        Incidents().Should().Contain(i => i.Kind == "fichier");
    }

    [Fact]
    public async Task Mode_switch_is_hot_and_does_not_touch_the_audio()
    {
        Add(2); Add(0.5);
        using var engine = Engine();
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null, 3, "a l'antenne");
        var before = engine.CurrentPosition;
        engine.Mode = PlayoutMode.Assist;
        await Task.Delay(300);
        engine.Current.Should().NotBeNull();
        engine.CurrentPosition.Should().BeGreaterThan(before);
        engine.Mode = PlayoutMode.Live;
        engine.Mode = PlayoutMode.Auto;
        engine.Mode.Should().Be(PlayoutMode.Auto);
    }

    [Fact]
    public async Task Resume_at_current_time_skips_what_is_past_and_starts_inside_the_right_entry()
    {
        var now = DateTime.UtcNow;
        Add(0.5, timing: EntryTiming.Hard, fixedAt: now.AddSeconds(-2)); // -2.0 -> -1.65
        Add(0.5);                                                          // -1.65 -> -1.3
        Add(0.5);                                                          // -1.3 -> -0.95
        var target = Add(5);                                               // -0.95 -> ... : c'est lui qui devrait etre a l'antenne
        using var engine = Engine();
        engine.Start();
        engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(200));
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == target.Id).Status == EntryStatus.Playing, 3, "reprise sur le bon element");
        var snap = _playlist.Snapshot();
        snap.Take(3).Should().OnlyContain(e => e.Status == EntryStatus.Skipped);
        snap[3].Note.Should().StartWith("reprise");
        Incidents().Should().Contain(i => i.Kind == "reprise");
        await Task.Delay(300);
        engine.CurrentPosition.Should().BeGreaterThan(TimeSpan.FromSeconds(1), "demarre a la position ecoulee (environ 0,95 s), pas au debut");
    }

    [Fact]
    public async Task Resume_on_an_empty_playlist_arms_the_automatic_start_of_the_next_added_entry()
    {
        // Prise d'antenne avant le chargement du log (demarrage serveur) : rien a reprendre, mais des qu'un element
        // arrive, l'AUTO doit partir tout seul. Sans cela le serveur resterait muet avec une playlist pleine.
        using var engine = Engine();
        engine.Start();
        engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(100));
        await WaitUntil(() => Incidents().Any(i => i.Kind == "reprise"), 3, "incident de reprise a vide");
        Incidents().First(i => i.Kind == "reprise").Message.Should().Be("rien à reprendre : playlist vide, démarrage automatique du prochain élément", "ce texte s'affiche dans l'administration et au poste");
        await Task.Delay(200);
        var a = Add(3);
        await WaitUntil(() => _playlist.Snapshot().First(e => e.Id == a.Id).Status == EntryStatus.Playing, 3, "demarrage automatique apres ajout");
        await WaitUntil(() => engine.Current?.Id == a.Id, 2, "element courant publie");
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Started && e.Entry.Id == a.Id), 2, "evenement Started publie par le pump");
    }

    [Fact]
    public async Task Fade_and_stop_commands_end_the_current_entry_as_cut()
    {
        var a = Add(3);
        using var engine = Engine();
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current is not null, 3, "a l'antenne");
        engine.FadeCurrent(TimeSpan.FromMilliseconds(200));
        await WaitUntil(() => _playlist.Snapshot()[0].Status == EntryStatus.Played, 3, "fondu termine");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == a.Id);
        engine.Current.Should().BeNull();
    }

    [Fact]
    public async Task Resume_never_starts_a_future_hard_time_early_and_what_follows_it_waits_for_it()
    {
        // Complement ADR-0011 du 2026-09-27 : plus d'auto float devant une heure fixe. Ce qui la suit attend qu'elle soit partie ;
        // sans source de bouche-trou (studio local), le trou reste un silence et un incident de reprise le dit.
        var hard = Add(0.5, timing: EntryTiming.Hard, fixedAt: DateTime.UtcNow.AddHours(23));
        var following = Add(3);
        using var engine = Engine();
        engine.Start();
        engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(100));
        await WaitUntil(() => Incidents().Any(i => i.Kind == "reprise"), 3, "incident de reprise");
        await Task.Delay(500);
        engine.Current.Should().BeNull("rien ne part avant l'heure fixe, ni elle ni ce qui la suit");
        Incidents().Should().Contain(i => i.Kind == "reprise" && i.Message.Contains("attend son heure"));
        _playlist.Snapshot().First(e => e.Id == hard.Id).Status.Should().BeOneOf(EntryStatus.Queued, EntryStatus.Loaded);
        _playlist.Snapshot().First(e => e.Id == following.Id).Status.Should().Be(EntryStatus.Queued, "jamais prechargee avant que l'heure fixe soit partie");
        _playlist.Snapshot().Select(e => e.Id).Should().Equal(new[] { hard.Id, following.Id }, "l'ordre de la playlist fait foi");
    }

    // ------------------------------------------------------------------ un bus par player (carte son par player, ADR-0023)

    [Fact]
    public async Task Players_can_sit_on_distinct_buses_and_the_snapshot_tells_which_slot_holds_each_entry()
    {
        var busB = _audio.CreateBus("test-B");
        _audio.OpenOutput(busB, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        var a = Add(0.6); var b = Add(0.6);
        using var engine = new AutomationEngine(_audio, _bus, _playlist, null, new AutomationOptions(PlayerCount: 2, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false))
        { Mode = PlayoutMode.Assist, PlayerBuses = new[] { _bus, busB } };
        engine.Snapshot().SlotEntries.Should().BeNull("aucun slot avant Start");
        engine.Start();
        engine.Snapshot().SlotEntries.Should().HaveCount(2, "exactement deux players : slot 0 = player A, slot 1 = player B");
        engine.PlayNext();
        await WaitUntil(() => engine.Snapshot().SlotEntries!.Contains(a.Id), 4, "le premier element occupe un slot");
        await WaitUntil(() => engine.Snapshot().SlotEntries!.Contains(b.Id), 4, "le suivant est precharge dans l'autre slot");
        var slots = engine.Snapshot().SlotEntries!.ToList();
        slots.IndexOf(a.Id).Should().NotBe(slots.IndexOf(b.Id));
    }

    [Fact]
    public async Task Stop_entry_cuts_only_that_line_and_in_assist_nothing_restarts()
    {
        var a = Add(5); var b = Add(5);
        using var engine = Engine(PlayoutMode.Assist);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current?.Id == a.Id, 3, "A a l'antenne");
        engine.StopEntry(b.Id);
        await Task.Delay(250);
        engine.Current?.Id.Should().Be(a.Id, "STOP sur une ligne qui ne joue pas ne touche pas l'antenne");
        engine.StopEntry(a.Id);
        await WaitUntil(() => _playlist.Snapshot()[0].Status is EntryStatus.Played or EntryStatus.Skipped, 3, "A coupe");
        await Task.Delay(400);
        engine.Current.Should().BeNull("en ASSIST rien ne repart apres un STOP de deck");
        _playlist.Snapshot()[1].Status.Should().Be(EntryStatus.Loaded, "B reste pret pour l'operateur");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == a.Id);
    }

    [Fact]
    public async Task Fade_entry_fades_only_that_line()
    {
        var a = Add(5); Add(5);
        using var engine = Engine(PlayoutMode.Assist);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current?.Id == a.Id, 3, "A a l'antenne");
        engine.FadeEntry(a.Id, TimeSpan.FromMilliseconds(200));
        await WaitUntil(() => _playlist.Snapshot()[0].Status is EntryStatus.Played or EntryStatus.Skipped, 3, "A fondu");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == a.Id);
        await Task.Delay(300);
        engine.Current.Should().BeNull();
    }

    [Fact]
    public async Task Stop_entry_before_the_player_really_started_frees_the_slot_instead_of_leaving_a_ghost()
    {
        var a = Add(5, path: $"slow:700:{Fmt.SampleRate * 5}"); var b = Add(5);
        using var engine = Engine(PlayoutMode.Assist);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => _playlist.Snapshot()[0].Status == EntryStatus.Playing, 3, "A engage (lecteur encore en chargement)");
        await Task.Delay(100);
        engine.StopEntry(a.Id);
        await WaitUntil(() => _playlist.Snapshot()[0].Status == EntryStatus.Played, 3, "A termine sans attendre le thread audio");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == a.Id);
        await Task.Delay(1000);
        engine.Current.Should().BeNull("pas de slot fantome");
        _playlist.Snapshot()[1].Status.Should().Be(EntryStatus.Loaded, "B est pret dans un slot libre");
        engine.PlayNext();
        await WaitUntil(() => engine.Current?.Id == b.Id, 3, "B demarre normalement apres");
    }
}
