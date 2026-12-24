using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03, staging du 01/10 : chaque redemarrage du service sautait le titre a
/// l'antenne). Un « processus » = un moteur audio nul + un AutomationEngine sur une playlist rechargee comme le fait PlaylistStore.LoadAsync
/// (precharge → en attente, a l'antenne → reste a l'antenne). L'arret se simule par un saut de l'horloge du moteur (ShiftedClock).
/// Arret propre = Stop() puis etat de la playlist ; arret brutal = etat de la playlist a l'instant du kill (ce que la base a recu a la
/// derniere transition), sans Stop().
/// </summary>
[Collection(HardTimeCollection.Name)]
public sealed class RestartResumeTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    /// <summary>Un processus serveur : moteur audio propre (8 players par bus), automation sur la playlist donnee, evenements collectes.</summary>
    private sealed class Proc : IDisposable
    {
        public readonly AudioEngine Audio;
        public readonly AutomationEngine Engine;
        public readonly List<EntryEvent> Events = new();
        public readonly List<AutomationIncident> Incidents = new();

        public Proc(IClock clock, Playlist playlist, AutomationOptions? options = null, Radio.Audio.Decoding.IAudioDecoderFactory? decoders = null)
        {
            Audio = new AudioEngine(Fmt, new NullAudioBackend(), decoders ?? new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
            var bus = Audio.CreateBus("test");
            Audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
            Engine = new AutomationEngine(Audio, bus, playlist, clock, options ?? new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false))
            { Mode = PlayoutMode.Auto };
            Engine.EntryEvent += e => { lock (Events) Events.Add(e); };
            Engine.Incident += i => { lock (Incidents) Incidents.Add(i); };
            Engine.Start();
        }

        public List<EntryEvent> EventsOf(long id) { lock (Events) return Events.Where(e => e.Entry.Id == id).ToList(); }
        public List<AutomationIncident> AllIncidents() { lock (Incidents) return Incidents.ToList(); }
        public bool StartedOnAir(long id) => EventsOf(id).Any(e => e.Kind == EntryEventKind.Started) && Engine.Current?.Id == id;

        public void Dispose()
        {
            Engine.Dispose();
            Audio.Dispose();
        }
    }

    private static PlaylistEntry Item(string title, double seconds, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null, ItemKind kind = ItemKind.Music, string? path = null)
    {
        int frames = (int)(Fmt.SampleRate * seconds);
        int ms = (int)(seconds * 1000);
        return new PlaylistEntry
        {
            Kind = kind,
            Title = title,
            Artist = "test",
            FilePath = path ?? $"const:0.5:{frames}",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, Math.Max(0, ms - 150), null, null, 0),
            Timing = timing,
            FixedTimeUtc = fixedAt,
            FadeOutMs = 100,
        };
    }

    /// <summary>Ce que PlaylistStore.LoadAsync rend au redemarrage depuis l'etat persiste : precharge → en attente, le reste tel quel.</summary>
    private static Playlist Reload(IReadOnlyList<PlaylistEntry> persisted)
    {
        var p = new Playlist();
        p.Mutate(list =>
        {
            foreach (var e in persisted)
            {
                var c = e.Clone();
                if (c.Status == EntryStatus.Loaded) c.Status = EntryStatus.Queued;
                list.Add(c);
            }
        });
        long max = persisted.Count == 0 ? 0 : persisted.Max(e => e.Id);
        while (p.NewId() <= max) { }
        return p;
    }

    private static PlaylistEntry Get(Playlist p, long id) => p.Snapshot().First(e => e.Id == id);

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(10); }
    }

    /// <summary>Premier demarrage (aucune ligne a reprendre) : la reprise habituelle lance la premiere ligne ; on la laisse jouer.</summary>
    private static async Task<Proc> FirstStart(IClock clock, Playlist p, long first, double playSeconds)
    {
        var proc = new Proc(clock, p);
        proc.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc.StartedOnAir(first), 3, "premiere ligne a l'antenne");
        await Task.Delay(TimeSpan.FromSeconds(playSeconds));
        return proc;
    }

    // ------------------------------------------------------------------

    [Fact]
    public async Task Graceful_restart_mid_track_resumes_the_on_air_line_at_its_position()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 30));
        var b = p1.Append(Item("B", 30));

        IReadOnlyList<PlaylistEntry> persisted;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Stop(); // SIGTERM : position exacte notee, ligne pas marquee jouee
            persisted = p1.Snapshot();
            proc1.EventsOf(a.Id).Where(e => e.Kind is EntryEventKind.Ended or EntryEventKind.Cut or EntryEventKind.Interrupted).Should().BeEmpty("rien n'est ecrit a l'arret pour la ligne a l'antenne");
        }
        var atStop = persisted.First(e => e.Id == a.Id);
        atStop.Status.Should().Be(EntryStatus.Playing, "l'arret propre ne marque pas la ligne jouee");
        atStop.AirStoppedAtUtc.Should().NotBeNull();
        (atStop.AirStoppedAtUtc!.Value - atStop.AirAnchorUtc!.Value).Should().BeCloseTo(TimeSpan.FromSeconds(1), TimeSpan.FromMilliseconds(300), "ancre = arret - position exacte");

        clock.Jump(TimeSpan.FromSeconds(6)); // service arrete 6 s (deploiement)
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(a.Id), 3, "la ligne interrompue reprend");

        var expected = clock.UtcNow - atStop.AirAnchorUtc!.Value;
        proc2.Engine.CurrentPosition.Should().BeCloseTo(expected, TimeSpan.FromMilliseconds(400), "cue-in + (maintenant - ancre)");
        proc2.Engine.CurrentPosition.Should().BeGreaterThan(TimeSpan.FromSeconds(6.5));
        var resumed = Get(p2, a.Id);
        resumed.StartedAtUtc.Should().Be(atStop.StartedAtUtc, "le depart d'origine est garde (une seule ligne d'as-run)");
        resumed.AirStoppedAtUtc.Should().BeNull();
        resumed.Note.Should().MatchRegex(@"^reprise après redémarrage à 0:0[78] \(arrêt de [67] s\)$");
        Get(p2, b.Id).IsPending.Should().BeTrue("la suite n'est pas lancee : le titre en cours n'est plus saute");
        proc2.EventsOf(b.Id).Should().BeEmpty();
        proc2.AllIncidents().Select(i => i.Message).Should().Contain(m => System.Text.RegularExpressions.Regex.IsMatch(m, @"^Reprise après redémarrage : « A » à 0:0[78] \(arrêt de [67] s\)$"));
        proc2.EventsOf(a.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Started, "titre publie a nouveau (now-playing des encodeurs)");
    }

    [Fact]
    public async Task Restart_near_the_end_of_the_line_goes_to_the_next_one_and_records_the_interruption()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5)); // segue a 4,85 s
        var b = p1.Append(Item("B", 30));

        IReadOnlyList<PlaylistEntry> persisted;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Stop();
            persisted = p1.Snapshot();
        }
        clock.Jump(TimeSpan.FromSeconds(2.5)); // a la reprise : ~3,5 s ecoulees, ~1,3 s avant le segue (< 3 s)
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(b.Id), 3, "la suite part");

        proc2.Engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(1), "la suivante part a son debut, comme avant");
        var done = Get(p2, a.Id);
        done.Status.Should().Be(EntryStatus.Played);
        done.Note.Should().StartWith("interrompu (redémarrage) : fin trop proche");
        var interrupted = proc2.EventsOf(a.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Interrupted).Subject;
        interrupted.Played.Should().BeCloseTo(TimeSpan.FromSeconds(1), TimeSpan.FromMilliseconds(300), "diffuse jusqu'a l'arret propre");
        interrupted.AtUtc.Should().Be(persisted.First(e => e.Id == a.Id).AirStoppedAtUtc!.Value, "fin = instant de l'arret");
        proc2.EventsOf(a.Id).Should().NotContain(e => e.Kind == EntryEventKind.Started, "jamais relancee");
        proc2.AllIncidents().Should().Contain(i => i.Kind == "reprise" && i.Message.Contains("« A » non repris (fin trop proche"));
    }

    [Fact]
    public async Task Restart_across_a_hard_top_lets_the_hard_time_win()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 60));
        var top = p1.Append(Item("TOP", 10, EntryTiming.Hard, clock.UtcNow.AddSeconds(4)));
        p1.Append(Item("C", 30));

        IReadOnlyList<PlaylistEntry> persisted;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Stop();
            persisted = p1.Snapshot();
        }
        clock.Jump(TimeSpan.FromSeconds(6)); // le top de +4 s est tombe pendant l'arret (il y a ~3 s)
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(top.Id), 3, "l'heure fixe due fait foi");

        Get(p2, a.Id).Status.Should().Be(EntryStatus.Played);
        Get(p2, a.Id).Note.Should().Contain("passée pendant l'arrêt");
        proc2.EventsOf(a.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Interrupted);
        proc2.EventsOf(a.Id).Should().NotContain(e => e.Kind == EntryEventKind.Started);
        proc2.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - top.FixedTimeUtc!.Value, TimeSpan.FromMilliseconds(500), "le top reprend a sa position (regle d'avant)");
    }

    [Fact]
    public async Task Restart_just_before_a_hard_top_does_not_resume_the_line_and_the_top_leaves_on_time()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 60));
        var top = p1.Append(Item("TOP", 10, EntryTiming.Hard, clock.UtcNow.AddSeconds(5)));

        IReadOnlyList<PlaylistEntry> persisted;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Stop();
            persisted = p1.Snapshot();
        }
        clock.Jump(TimeSpan.FromSeconds(2.2)); // a la reprise le top tombe dans ~1,5 s (< 3 s) : A ne reprend pas pour 1,5 s
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => Get(p2, a.Id).Status == EntryStatus.Played, 3, "A terminee interrompue");
        Get(p2, a.Id).Note.Should().Contain("imminente");
        await WaitUntil(() => proc2.StartedOnAir(top.Id), 4, "le top part a son heure");
        var started = proc2.EventsOf(top.Id).First(e => e.Kind == EntryEventKind.Started).AtUtc;
        (started - top.FixedTimeUtc!.Value).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(150), "jamais avant son heure, a l'heure exacte");
        proc2.EventsOf(a.Id).Should().NotContain(e => e.Kind == EntryEventKind.Started);
    }

    [Fact]
    public async Task Double_restart_within_seconds_resumes_the_same_line_not_the_next()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 40));
        var b = p1.Append(Item("B", 30));
        var c = p1.Append(Item("C", 30));

        IReadOnlyList<PlaylistEntry> persisted1;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Stop();
            persisted1 = p1.Snapshot();
        }
        var anchor = persisted1.First(e => e.Id == a.Id).AirAnchorUtc!.Value;
        clock.Jump(TimeSpan.FromSeconds(3));

        // Premier redemarrage : A reprend ; 15 s plus tard (ici 0,5 s de lecture puis un arret brutal), second redemarrage.
        IReadOnlyList<PlaylistEntry> persisted2;
        DateTime killedAt;
        var p2 = Reload(persisted1);
        using (var proc2 = new Proc(clock, p2))
        {
            proc2.Engine.ResumeAfterRestart();
            await WaitUntil(() => proc2.StartedOnAir(a.Id), 3, "A reprend au premier redemarrage");
            await Task.Delay(500);
            persisted2 = p2.Snapshot(); // arret brutal : la base a ce que la derniere transition a ecrit
            killedAt = clock.UtcNow;
        }
        persisted2.First(e => e.Id == a.Id).Status.Should().Be(EntryStatus.Playing);
        clock.Jump(TimeSpan.FromSeconds(4));

        var p3 = Reload(persisted2);
        using var proc3 = new Proc(clock, p3);
        proc3.Engine.ResumeAfterRestart(lastAliveUtc: killedAt);
        await WaitUntil(() => proc3.StartedOnAir(a.Id), 3, "A reprend encore au second redemarrage");
        proc3.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - anchor, TimeSpan.FromMilliseconds(600), "toujours au temps reel depuis le depart d'origine");
        Get(p3, a.Id).StartedAtUtc.Should().Be(persisted1.First(e => e.Id == a.Id).StartedAtUtc);
        Get(p3, b.Id).IsPending.Should().BeTrue();
        Get(p3, c.Id).IsPending.Should().BeTrue();
        proc3.EventsOf(b.Id).Should().BeEmpty("le suivant n'est pas lance (avant : B puis C sautes en 15 s)");
        proc3.AllIncidents().Select(i => i.Message).Should().Contain(m => System.Text.RegularExpressions.Regex.IsMatch(m, @"^Reprise après redémarrage : « A » à 0:\d\d \(arrêt de [45] s\)$"));
    }

    [Fact]
    public async Task Hard_kill_resumes_from_the_last_persisted_transition()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 40));
        var b = p1.Append(Item("B", 30));

        IReadOnlyList<PlaylistEntry> persisted;
        DateTime killedAt;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            persisted = p1.Snapshot(); // SIGKILL / coupure : pas d'arret propre, l'etat est celui de la transition « A part »
            killedAt = clock.UtcNow;
        }
        var atKill = persisted.First(e => e.Id == a.Id);
        atKill.Status.Should().Be(EntryStatus.Playing);
        atKill.AirStoppedAtUtc.Should().BeNull("rien n'a pu etre note a l'arret");
        atKill.AirAnchorUtc.Should().BeCloseTo(atKill.StartedAtUtc!.Value, TimeSpan.FromMilliseconds(1), "ancre ecrite au depart");
        clock.Jump(TimeSpan.FromSeconds(4));

        // Dernier signe de vie (bail du verrou, cote serveur) connu : l'arret est mesure.
        var p2 = Reload(persisted);
        using (var proc2 = new Proc(clock, p2))
        {
            proc2.Engine.ResumeAfterRestart(lastAliveUtc: killedAt);
            await WaitUntil(() => proc2.StartedOnAir(a.Id), 3, "A reprend apres l'arret brutal");
            proc2.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - atKill.StartedAtUtc!.Value, TimeSpan.FromMilliseconds(400));
            proc2.AllIncidents().Select(i => i.Message).Should().Contain(m => System.Text.RegularExpressions.Regex.IsMatch(m, @"^Reprise après redémarrage : « A » à 0:0[56] \(arrêt de [45] s\)$"));
            proc2.EventsOf(b.Id).Should().BeEmpty();
        }

        // Ligne ecrite par un serveur d'avant (pas d'ancre) et aucun signe de vie connu : reprise au temps ecoule depuis le depart.
        var legacy = persisted.Select(e => e.Clone()).ToList();
        legacy.First(e => e.Id == a.Id).AirAnchorUtc = null;
        var p3 = Reload(legacy);
        using var proc3 = new Proc(clock, p3);
        proc3.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc3.StartedOnAir(a.Id), 3, "A reprend sans ancre");
        proc3.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - atKill.StartedAtUtc!.Value, TimeSpan.FromMilliseconds(400));
        proc3.AllIncidents().Should().Contain(i => i.Message.EndsWith("(durée d'arrêt inconnue)"));
    }

    [Fact]
    public async Task A_resumed_line_is_reported_once_with_the_downtime_taken_out_of_the_played_duration()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 6)); // segue a 5,85 s, fin du fichier a 6 s
        var b = p1.Append(Item("B", 30));

        IReadOnlyList<PlaylistEntry> persisted;
        List<EntryEvent> before;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Stop();
            persisted = p1.Snapshot();
            before = proc1.EventsOf(a.Id);
        }
        clock.Jump(TimeSpan.FromSeconds(1));
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(a.Id), 3, "A reprend");
        await WaitUntil(() => Get(p2, a.Id).Status == EntryStatus.Played, 8, "A finit");
        await WaitUntil(() => proc2.EventsOf(b.Id).Any(e => e.Kind == EntryEventKind.Started), 3, "B enchaine");

        var terminal = before.Concat(proc2.EventsOf(a.Id)).Where(e => e.Kind is EntryEventKind.Ended or EntryEventKind.Cut or EntryEventKind.Interrupted).ToList();
        terminal.Should().ContainSingle("une diffusion = une ligne d'as-run, meme coupee par un redemarrage");
        var end = terminal[0];
        end.Kind.Should().Be(EntryEventKind.Ended);
        end.Entry.StartedAtUtc.Should().Be(persisted.First(e => e.Id == a.Id).StartedAtUtc, "meme depart, donc meme cle d'as-run");
        end.Note.Should().MatchRegex(@"^repris après redémarrage \(arrêt de [12] s\)$");
        end.Played.Should().BeCloseTo(TimeSpan.FromSeconds(5), TimeSpan.FromMilliseconds(500), "~6 s de fichier moins la seconde perdue pendant l'arret");
    }

    [Fact]
    public async Task A_line_being_faded_when_the_engine_stops_is_finished_and_never_comes_back()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 30));
        var b = p1.Append(Item("B", 30));

        IReadOnlyList<PlaylistEntry> persisted;
        using (var proc1 = await FirstStart(clock, p1, a.Id, 1.0))
        {
            proc1.Engine.Mode = PlayoutMode.Assist;
            proc1.Engine.FadeEntry(a.Id, TimeSpan.FromSeconds(3));
            await WaitUntil(() => proc1.Engine.Snapshot().Current is not null, 1, "toujours en fondu");
            await Task.Delay(200);
            proc1.Engine.Stop();
            persisted = p1.Snapshot();
            proc1.EventsOf(a.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Cut, "l'arret termine la ligne coupee (as-run)");
        }
        persisted.First(e => e.Id == a.Id).Status.Should().Be(EntryStatus.Played);
        clock.Jump(TimeSpan.FromSeconds(2));
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(b.Id), 3, "la suite part");
        proc2.EventsOf(a.Id).Should().BeEmpty("l'operateur l'avait coupee : elle ne revient pas");
    }

    [Fact]
    public async Task A_start_never_confirmed_by_the_audio_thread_goes_back_to_the_queue()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 30));
        // Etat persiste a l'instant du kill : depart demande (Playing) mais jamais confirme (pas de StartedAtUtc).
        var persisted = p1.Snapshot().Select(e => e.Clone()).ToList();
        persisted[0].Status = EntryStatus.Playing;
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(a.Id), 3, "A part normalement");
        proc2.Engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(1), "rien n'etait sorti : elle part a son debut");
        proc2.EventsOf(a.Id).Should().NotContain(e => e.Kind == EntryEventKind.Interrupted);
    }

    [Fact]
    public async Task Server_taking_the_air_back_from_a_studio_keeps_what_its_warm_standby_is_playing()
    {
        // Rendu d'antenne (ADR-0008) : la veille chaude du serveur a suivi la playlist et joue deja la bonne ligne a la bonne position.
        // Avant, la reprise lancait en plus la ligne suivante par-dessus (deux titres en meme temps).
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p = new Playlist();
        var a = p.Append(Item("A", 30));
        var b = p.Append(Item("B", 30));
        using var proc = new Proc(clock, p);
        proc.Engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(100));
        await WaitUntil(() => proc.StartedOnAir(a.Id), 3, "A a l'antenne");
        await Task.Delay(500);
        var before = proc.Engine.CurrentPosition;

        proc.Engine.ResumeAtCurrentTime(TimeSpan.FromSeconds(1), continueOnAir: true);
        await WaitUntil(() => proc.AllIncidents().Any(i => i.Message.Contains("déjà à l'antenne")), 2, "incident de reprise");
        await Task.Delay(300);
        proc.Engine.Current!.Id.Should().Be(a.Id);
        proc.Engine.CurrentPosition.Should().BeGreaterThan(before, "A continue sans repartir");
        proc.Engine.Snapshot().SlotEntries!.Count(id => id == a.Id).Should().Be(1);
        Get(p, b.Id).Status.Should().NotBe(EntryStatus.Playing, "rien ne part par-dessus");
        proc.EventsOf(b.Id).Should().BeEmpty();
    }

    // ------------------------------------------------------------------ suite continuee par le flux de secours (complement ADR-0051 du 2026-11-08)

    /// <summary>Joue A ~1 s puis arret propre : etat persiste, ancre de A.</summary>
    private static async Task<(IReadOnlyList<PlaylistEntry> Persisted, DateTime Anchor)> PlayThenStop(IClock clock, Playlist p, long first, double playSeconds = 1.0)
    {
        using var proc = await FirstStart(clock, p, first, playSeconds);
        proc.Engine.Stop();
        var persisted = p.Snapshot();
        return (persisted, persisted.First(e => e.Id == first).AirAnchorUtc!.Value);
    }

    [Fact]
    public async Task With_the_secours_a_line_finished_during_the_stop_hands_over_where_the_schedule_is_not_to_the_start_of_the_next_line()
    {
        // Deploiement du 08/11 a 21:30 : « Your Loving » finit pendant l'arret, le secours enchaine le sweeper puis le titre suivant ; le serveur de retour
        // relancait le sweeper a son debut, et la PROD reentendait ce que le secours venait de diffuser.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5));        // segue a 4,85 s
        var b = p1.Append(Item("SWEEPER", 3));  // 2,85 s d'antenne
        var c = p1.Append(Item("C", 8));
        var d = p1.Append(Item("D", 30));
        var (persisted, anchor) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(9)); // a la reprise : A finie depuis ~5 s, le sweeper aussi, C depuis ~2,3 s
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => proc2.Engine.Current is not null, 3, "quelque chose a l'antenne");

        proc2.Engine.Current!.Title.Should().Be("C", "le secours a joue le sweeper et le debut de C : le serveur ne les rejoue pas");
        var expected = clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 2.85));
        proc2.Engine.CurrentPosition.Should().BeCloseTo(expected, TimeSpan.FromMilliseconds(400), "la ou en est la suite depuis la fin de A");
        Get(p2, b.Id).Status.Should().Be(EntryStatus.Skipped);
        Get(p2, b.Id).Note.Should().Be("passé pendant l'arrêt (flux de secours)");
        proc2.EventsOf(b.Id).Should().BeEmpty("ni depart, ni as-run : le secours ne note rien, le serveur ne l'a pas diffuse");
        Get(p2, d.Id).IsPending.Should().BeTrue();
        proc2.EventsOf(a.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Interrupted, "A diffusee jusqu'a l'arret : une ligne d'as-run, comme avant");
        var messages = proc2.AllIncidents().Select(i => i.Message).ToList();
        messages.Should().Contain(m => m.StartsWith("Redémarrage : « A » non repris (fini pendant l'arrêt) ; la suite reprend là où elle en est"));
        messages.Should().Contain(m => m.StartsWith("Reprise d'antenne sur « C » à +00:0") && m.Contains("passé pendant l'arrêt : « SWEEPER »"));

        // As-run de C : une ligne, la part diffusee par ce serveur seulement (le debut est passe pendant l'arret, comme le trou d'une ligne reprise).
        await WaitUntil(() => Get(p2, c.Id).Status == EntryStatus.Played, 10, "C finit");
        var end = proc2.EventsOf(c.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Ended || e.Kind == EntryEventKind.Cut).Subject;
        end.Note.Should().MatchRegex(@"^repris à 0:0[23] après redémarrage \(début pendant l'arrêt\)$");
        end.Played.Should().BeCloseTo(TimeSpan.FromSeconds(7.85) - expected, TimeSpan.FromMilliseconds(500), "sans le debut joue pendant l'arret");
    }

    [Fact]
    public async Task Without_the_secours_a_line_finished_during_the_stop_still_hands_over_to_the_next_line_from_its_start()
    {
        // Pas de secours (ou une station qu'il ne couvre pas) : les auditeurs n'ont rien entendu pendant l'arret, la regle d'avant reste (la suite part a son debut).
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5));
        var b = p1.Append(Item("SWEEPER", 3));
        p1.Append(Item("C", 8));
        var (persisted, _) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(9));
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart();
        await WaitUntil(() => proc2.StartedOnAir(b.Id), 3, "la suite part");
        proc2.Engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(1), "a son debut, comme avant");
        proc2.AllIncidents().Should().Contain(i => i.Message == "Redémarrage : « A » non repris (fini pendant l'arrêt) ; l'antenne reprend à l'heure courante");
    }

    [Fact]
    public async Task With_the_secours_a_long_stop_passes_every_line_played_meanwhile()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5));
        var b = p1.Append(Item("B", 3));
        var c = p1.Append(Item("C", 4, kind: ItemKind.Ad));
        var d = p1.Append(Item("D", 3));
        var e = p1.Append(Item("E", 30));
        var (persisted, anchor) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(16)); // B, C (une pub) et D ont ete joues par le secours, E depuis ~2,6 s
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => proc2.StartedOnAir(e.Id), 3, "E reprend");

        var expected = clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 2.85 + 3.85 + 2.85));
        proc2.Engine.CurrentPosition.Should().BeCloseTo(expected, TimeSpan.FromMilliseconds(400));
        foreach (var passed in new[] { b, c, d })
        {
            Get(p2, passed.Id).Status.Should().Be(EntryStatus.Skipped);
            Get(p2, passed.Id).Note.Should().Be("passé pendant l'arrêt (flux de secours)");
            proc2.EventsOf(passed.Id).Should().BeEmpty();
        }
        proc2.AllIncidents().Select(i => i.Message).Should().Contain(m => m.StartsWith("Reprise d'antenne sur « E »") && m.Contains("passés pendant l'arrêt : « B », « C », « D »"));
        // Trace durable par ligne (une pub passee sur le secours n'a pas d'as-run : l'incident, ecrit en base par le serveur, la garde avec son type).
        var perLine = proc2.AllIncidents().Where(i => i.Message.StartsWith("Passé pendant l'arrêt (flux de secours)")).ToList();
        perLine.Select(i => i.EntryId).Should().Equal(b.Id, c.Id, d.Id);
        perLine.Single(i => i.EntryId == c.Id).Message.Should().MatchRegex(@"^Passé pendant l'arrêt \(flux de secours\) : publicité « test – C », prévu à \d\d:\d\d(:\d\d)?$");
    }

    [Fact]
    public async Task With_the_secours_a_line_with_less_than_three_seconds_left_is_passed_and_the_next_one_starts_at_its_beginning()
    {
        // Meme regle que pour la ligne interrompue : jamais une fin de 1 s relancee en fondu ; la suivante part, en avance d'autant.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5));
        var b = p1.Append(Item("B", 6)); // 5,85 s d'antenne : de 4,85 a 10,7 s
        var c = p1.Append(Item("C", 30));
        var (persisted, _) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(8)); // a la reprise (~9,1 s) il reste ~1,6 s a B
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => proc2.StartedOnAir(c.Id), 3, "C part");
        proc2.Engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(1));
        Get(p2, b.Id).Note.Should().Be("passé pendant l'arrêt (flux de secours)");
        proc2.EventsOf(b.Id).Should().BeEmpty();
    }

    [Fact]
    public async Task With_the_secours_the_usual_restart_mid_track_is_unchanged()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 30));
        var b = p1.Append(Item("B", 30));
        var (persisted, anchor) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(6));
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => proc2.StartedOnAir(a.Id), 3, "A reprend");
        proc2.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - anchor, TimeSpan.FromMilliseconds(400), "cue-in + (maintenant - ancre), comme sans secours");
        Get(p2, a.Id).Note.Should().MatchRegex(@"^reprise après redémarrage à 0:0[78] \(arrêt de [67] s\)$");
        Get(p2, b.Id).IsPending.Should().BeTrue();
        proc2.EventsOf(b.Id).Should().BeEmpty();
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_hard_time_fallen_during_the_stop_still_decides_and_the_schedule_runs_from_it(bool secours)
    {
        // Deja vrai avant le correctif (une heure fixe due fait foi, la suite est projetee depuis elle) : le serveur rejoint le secours, qui l'a tiree a son heure.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 60));
        var top = p1.Append(Item("TOP", 3, EntryTiming.Hard, clock.UtcNow.AddSeconds(4)));
        var c = p1.Append(Item("C", 30));
        var (persisted, _) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(9)); // TOP de +4 a +6,85 s ; C depuis ~3 s
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart(scheduleContinued: secours);
        await WaitUntil(() => proc2.StartedOnAir(c.Id), 3, "C reprend");
        proc2.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - (top.FixedTimeUtc!.Value + TimeSpan.FromSeconds(2.85)), TimeSpan.FromMilliseconds(400));
        Get(p2, a.Id).Note.Should().Contain("heure fixe").And.Contain("passée pendant l'arrêt");
        proc2.EventsOf(top.Id).Should().BeEmpty("le top n'est pas rejoue");
        Get(p2, top.Id).Note.Should().Be(secours ? "passé pendant l'arrêt (flux de secours)" : "dépassé à la reprise");
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_line_inserted_by_hand_and_played_before_a_hard_time_fallen_during_the_stop_is_not_played_again_after_it(bool secours)
    {
        // A, puis B (insere a la main), un trou, le TOP a +9 s, puis C. Le secours joue la fin de A, B, se tait jusqu'au TOP, le tire, puis C.
        // Sans secours, la regle des restes garde B pour apres le TOP (personne ne l'a entendu) ; avec lui, B est deja passe : le rejouer serait un doublon.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5));                                              // 0 a 4,85 s
        var manual = Item("B", 3);
        manual.Origin = EntryOrigin.Manual;
        var b = p1.Append(manual);                                                    // 4,85 a 7,7 s
        var top = p1.Append(Item("TOP", 3, EntryTiming.Hard, clock.UtcNow.AddSeconds(9))); // ~9 a ~11,85 s
        var c = p1.Append(Item("C", 30));
        var (persisted, _) = await PlayThenStop(clock, p1, a.Id);

        clock.Jump(TimeSpan.FromSeconds(12)); // a la reprise (~13 s) : C depuis ~1 s sur le secours
        var p2 = Reload(persisted);
        using var proc2 = new Proc(clock, p2);
        proc2.Engine.ResumeAfterRestart(scheduleContinued: secours);
        await WaitUntil(() => proc2.Engine.Current is not null, 3, "reprise");

        proc2.EventsOf(top.Id).Should().BeEmpty("le top n'est jamais rejoue");
        if (secours)
        {
            proc2.Engine.Current!.Id.Should().Be(c.Id, "B est passe avant le top, sur le secours");
            proc2.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - (top.FixedTimeUtc!.Value + TimeSpan.FromSeconds(2.85)), TimeSpan.FromMilliseconds(400));
            Get(p2, b.Id).Note.Should().Be("passé pendant l'arrêt (flux de secours)");
            proc2.EventsOf(b.Id).Should().BeEmpty();
            proc2.AllIncidents().Select(i => i.Message).Should().Contain(m => m.StartsWith("Reprise d'antenne sur « C »") && m.Contains("passés pendant l'arrêt : « B », « TOP »"));
            proc2.AllIncidents().Should().NotContain(i => i.Message.StartsWith("Heure fixe"), "rien n'a ete saute par le top : tout etait passe");
        }
        else proc2.Engine.Current!.Id.Should().Be(b.Id, "regle d'avant : l'insertion a la main passe juste apres le top");
    }

    [Fact]
    public async Task An_old_secours_that_started_the_next_line_early_is_rejoined_with_at_most_that_advance_and_never_from_the_start()
    {
        // Secours f0e3f83 (en production le 08/11) : a la perte, « fin trop proche » (moins de 3 s) le fait passer tout de suite a la suite, en avance sur
        // la fin de la ligne. Un serveur corrige, face a lui, reentend au plus cette avance (ici 1,5 s), plus jamais le sweeper ni le debut du titre.
        var now = DateTime.UtcNow;
        var p0 = new Playlist();
        var a = p0.Append(Item("A", 60));
        var b = p0.Append(Item("SWEEPER", 3));
        var c = p0.Append(Item("C", 60));
        p0.Mutate(_ =>
        {
            a.Status = EntryStatus.Playing;
            a.StartedAtUtc = now - TimeSpan.FromSeconds(58.35); // segue a 59,85 s : il reste 1,5 s
            a.AirAnchorUtc = a.StartedAtUtc;
            a.AirStoppedAtUtc = now;
        });
        var persisted = p0.Snapshot();
        var segue = a.AirAnchorUtc!.Value + TimeSpan.FromSeconds(59.85);

        var clock = SystemClock.Instance;
        using var oldSecours = new Proc(clock, Reload(persisted)); // regle d'avant : 3 s, pas de suite continuee
        oldSecours.Engine.ResumeAfterRestart(fadeIn: TimeSpan.FromMilliseconds(300));
        await WaitUntil(() => oldSecours.StartedOnAir(b.Id), 3, "l'ancien secours passe au sweeper");
        var takenOver = oldSecours.EventsOf(b.Id).First(e => e.Kind == EntryEventKind.Started).AtUtc;
        await WaitUntil(() => oldSecours.StartedOnAir(c.Id), 6, "puis a C");
        await Task.Delay(1500);

        using var server = new Proc(clock, Reload(persisted));
        server.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => server.Engine.Current is not null, 3, "le serveur reprend");
        server.Engine.Current!.Title.Should().Be("C", "jamais le sweeper a nouveau");
        await Task.Delay(200);
        var behind = oldSecours.Engine.CurrentPosition - server.Engine.CurrentPosition;
        behind.Should().BeCloseTo(segue - takenOver, TimeSpan.FromMilliseconds(500), "l'avance prise par l'ancien secours, et rien d'autre");
    }

    // ------------------------------------------------------------------ relecture du 2026-11-08 (commandes, lignes sautees en 0 s, insertion coupee par un top, second redemarrage)

    /// <summary>Etat persiste a la main : <paramref name="a"/> a l'antenne depuis <paramref name="anchor"/>, arret propre a <paramref name="stop"/>, puis les lignes donnees.</summary>
    private static (IReadOnlyList<PlaylistEntry> Persisted, PlaylistEntry A) StoppedDuring(PlaylistEntry a, DateTime anchor, DateTime stop, params PlaylistEntry[] next)
    {
        var p = new Playlist();
        var line = p.Append(a);
        foreach (var e in next) p.Append(e);
        p.Mutate(_ =>
        {
            line.Status = EntryStatus.Playing;
            line.StartedAtUtc = anchor;
            line.AirAnchorUtc = anchor;
            line.AirStoppedAtUtc = stop;
        });
        return (p.Snapshot(), line);
    }

    private static PlaylistEntry ByTitle(Playlist p, string title) => p.Snapshot().First(e => e.Title == title);

    private static PlaylistEntry HardCommand(string title, DateTime at)
    {
        var c = PlaylistEntry.CommandEntry("Log message=" + title, title);
        c.Timing = EntryTiming.Hard;
        c.FixedTimeUtc = at;
        return c;
    }

    /// <summary>Vrais fichiers pour les tests ou l'automation verifie leur presence : chacun contient la description synthetique du signal.</summary>
    private sealed class FileSpecDecoderFactory : Radio.Audio.Decoding.IAudioDecoderFactory
    {
        private readonly SyntheticDecoderFactory _inner = new();
        public bool Supports(string path) => true;
        public Radio.Audio.Decoding.IAudioDecoder Open(string path, AudioFormat target) => _inner.Open(File.ReadAllText(path), target);
    }

    private static string SpecFile(string dir, string name, double seconds)
    {
        string path = Path.Combine(dir, name + ".const");
        File.WriteAllText(path, $"const:0.5:{(int)(Fmt.SampleRate * seconds)}");
        return path;
    }

    [Fact]
    public async Task With_the_secours_a_command_is_never_the_line_to_resume_and_a_hard_one_still_runs_at_its_time()
    {
        // Relecture : une commande a heure fixe apres les lignes passees devenait la ligne a reprendre (« attend son heure »), puis partait tout de suite
        // et le titre suivant repartait de son debut.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var now = clock.UtcNow;
        var anchor = now - TimeSpan.FromSeconds(10);
        var fallen = HardCommand("tombee", anchor + TimeSpan.FromSeconds(6)); // son heure est passee pendant l'arret
        var later = HardCommand("plus-tard", now + TimeSpan.FromSeconds(3));
        var c = Item("C", 60);
        var (persisted, _) = StoppedDuring(Item("A", 5), anchor, anchor + TimeSpan.FromSeconds(1), Item("B", 3), fallen, later, c);

        using var server = new Proc(clock, Reload(persisted));
        var ran = new List<(string Text, DateTime At)>();
        server.Engine.CommandRunner = (text, _) => { lock (ran) ran.Add((text, clock.UtcNow)); return Task.CompletedTask; };
        server.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => server.Engine.Current is not null, 3, "reprise");

        server.Engine.Current!.Title.Should().Be("C", "B est passe pendant l'arret, une commande ne se reprend pas");
        server.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 2.85)), TimeSpan.FromMilliseconds(400));
        lock (ran) ran.Should().BeEmpty("la commande a heure fixe attend son heure, celle tombee pendant l'arret n'est pas rejouee");
        ByTitle(server.Engine.Playlist, "tombee").Note.Should().Be("passé pendant l'arrêt (flux de secours) : commande non exécutée");

        await WaitUntil(() => { lock (ran) return ran.Count > 0; }, 5, "la commande part a son heure");
        lock (ran)
        {
            ran.Should().ContainSingle().Which.Text.Should().Contain("plus-tard");
            ran[0].At.Should().BeCloseTo(later.FixedTimeUtc!.Value, TimeSpan.FromMilliseconds(150));
        }
        server.Engine.Current!.Title.Should().Be("C", "l'antenne ne bouge pas");
        server.EventsOf(ByTitle(server.Engine.Playlist, "C").Id).Count(e => e.Kind == EntryEventKind.Started).Should().Be(1, "C n'est jamais relance de son debut");
    }

    [Fact]
    public async Task With_the_secours_a_command_after_a_passed_tail_runs_when_the_next_line_starts()
    {
        // Relecture : B passee par la regle des 3 s, suivie d'une commande : la commande etait chargee comme un fichier (« Fichier illisible »), jamais executee.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var now = clock.UtcNow;
        var anchor = now - TimeSpan.FromSeconds(9.1); // B de 4,85 a 10,7 s : il lui reste ~1,6 s
        var command = PlaylistEntry.CommandEntry("Log message=ecran", "CMD");
        var c = Item("C", 60);
        var (persisted, _) = StoppedDuring(Item("A", 5), anchor, anchor + TimeSpan.FromSeconds(1), Item("B", 6), command, c);

        using var server = new Proc(clock, Reload(persisted));
        var ran = new List<DateTime>();
        server.Engine.CommandRunner = (_, _) => { lock (ran) ran.Add(clock.UtcNow); return Task.CompletedTask; };
        server.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => server.StartedOnAir(ByTitle(server.Engine.Playlist, "C").Id), 3, "C part");
        await WaitUntil(() => { lock (ran) return ran.Count > 0; }, 2, "la commande part au depart de C");
        server.Engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(1));
        lock (ran) ran.Should().ContainSingle();
        ByTitle(server.Engine.Playlist, "CMD").Status.Should().Be(EntryStatus.Played);
        server.AllIncidents().Should().NotContain(i => i.Message.Contains("illisible"));
    }

    [Fact]
    public async Task With_the_secours_a_missing_file_or_a_hook_takes_no_time_in_the_projection()
    {
        // Relecture : le secours saute en 0 s un fichier absent et des extraits a venir (il ne les rend jamais) ; la projection leur donnait leur duree,
        // le serveur revenait en retard d'autant, ou sur eux (ouverture en echec, et le titre suivant repartait de son debut). Au-dela des trois lignes
        // prechargees (celles-la, le prechargement les saute deja).
        string dir = Path.Combine(Path.GetTempPath(), "radio-reprise-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var clock = new ShiftedClock(DateTime.UtcNow);
            var now = clock.UtcNow;
            var anchor = now - TimeSpan.FromSeconds(12);
            var missing = Item("ABSENT", 4, path: Path.Combine(dir, "absent.const"));
            var hook = Item("EXTRAITS", 8, kind: ItemKind.Hook, path: PlaylistEntry.HookScheme + "3");
            var c = Item("C", 30, path: SpecFile(dir, "c", 30));
            var (persisted, _) = StoppedDuring(Item("A", 5, path: SpecFile(dir, "a", 5)), anchor, anchor + TimeSpan.FromSeconds(1),
                Item("S1", 1.5, path: SpecFile(dir, "s1", 1.5)), Item("S2", 1.5, path: SpecFile(dir, "s2", 1.5)), Item("S3", 1.5, path: SpecFile(dir, "s3", 1.5)),
                missing, hook, c);

            using var server = new Proc(clock, Reload(persisted), new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: true),
                new FileSpecDecoderFactory());
            server.Engine.ResumeAfterRestart(scheduleContinued: true);
            await WaitUntil(() => server.Engine.Current is not null, 3, "reprise");

            server.Engine.Current!.Title.Should().Be("C");
            server.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 3 * 1.35)), TimeSpan.FromMilliseconds(400), "fichier absent et extraits : 0 s, comme sur le secours");
            ByTitle(server.Engine.Playlist, "ABSENT").Note.Should().Be("passé pendant l'arrêt (flux de secours) : pas diffusé, fichier manquant");
            ByTitle(server.Engine.Playlist, "EXTRAITS").Note.Should().Be("passé pendant l'arrêt (flux de secours) : pas diffusé, extraits à venir non rendus");
            server.AllIncidents().Select(i => i.Message).Should().Contain(m => m.StartsWith("Reprise d'antenne sur « C »") && m.Contains("« S1 », « S2 », « S3 »") && !m.Contains("ABSENT"));
        }
        finally { try { Directory.Delete(dir, recursive: true); } catch (IOException) { } }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_line_inserted_by_hand_that_started_before_a_hard_time_fallen_during_the_stop_is_not_played_again(bool secours)
    {
        // Relecture : B (insertion a la main) part avant le TOP et est coupee par lui sur le secours ; elle etait gardee pour apres le TOP et rejouee.
        var clock = new ShiftedClock(DateTime.UtcNow);
        var now = clock.UtcNow;
        var anchor = now - TimeSpan.FromSeconds(14);
        var manual = Item("B", 6);
        manual.Origin = EntryOrigin.Manual;                                     // 4,85 a 10,7 s, coupee a 8,5 s
        var top = Item("TOP", 3, EntryTiming.Hard, anchor + TimeSpan.FromSeconds(8.5)); // 8,5 a 11,35 s
        var c = Item("C", 30);                                                  // depuis 11,35 s : ~2,65 s a la reprise
        var (persisted, _) = StoppedDuring(Item("A", 5), anchor, anchor + TimeSpan.FromSeconds(1), manual, top, c);

        using var server = new Proc(clock, Reload(persisted));
        server.Engine.ResumeAfterRestart(scheduleContinued: secours);
        await WaitUntil(() => server.Engine.Current is not null, 3, "reprise");
        if (secours)
        {
            server.Engine.Current!.Title.Should().Be("C", "B est partie avant le top : passee, pas gardee pour apres lui");
            server.Engine.CurrentPosition.Should().BeCloseTo(clock.UtcNow - (top.FixedTimeUtc!.Value + TimeSpan.FromSeconds(2.85)), TimeSpan.FromMilliseconds(400));
            ByTitle(server.Engine.Playlist, "B").Note.Should().Be("passé pendant l'arrêt (flux de secours)");
        }
        else server.Engine.Current!.Title.Should().Be("B", "regle d'avant : personne ne l'a entendue, elle passe apres le top");
    }

    [Fact]
    public async Task A_second_restart_during_a_joined_line_does_not_count_what_the_secours_played_in_the_as_run()
    {
        var clock = new ShiftedClock(DateTime.UtcNow);
        var p1 = new Playlist();
        var a = p1.Append(Item("A", 5));
        p1.Append(Item("SWEEPER", 3));
        var c = p1.Append(Item("C", 12)); // 11,85 s d'antenne
        var (persisted1, anchor) = await PlayThenStop(clock, p1, a.Id);

        // Premier retour : C rejointe a ~2,3 s (debut joue par le secours) ; 1 s plus tard, nouvel arret propre.
        clock.Jump(TimeSpan.FromSeconds(9));
        var p2 = Reload(persisted1);
        IReadOnlyList<PlaylistEntry> persisted2;
        TimeSpan joinedAt;
        using (var proc2 = new Proc(clock, p2))
        {
            proc2.Engine.ResumeAfterRestart(scheduleContinued: true);
            await WaitUntil(() => proc2.StartedOnAir(c.Id), 3, "C rejointe");
            joinedAt = clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 2.85));
            await Task.Delay(1000);
            proc2.Engine.Stop();
            persisted2 = p2.Snapshot();
        }

        // Second retour 2 s plus tard : C reprend (meme titre) et va a sa fin.
        clock.Jump(TimeSpan.FromSeconds(2));
        var p3 = Reload(persisted2);
        using var proc3 = new Proc(clock, p3);
        proc3.Engine.ResumeAfterRestart(scheduleContinued: true);
        await WaitUntil(() => proc3.StartedOnAir(c.Id), 3, "C reprend");
        await WaitUntil(() => Get(p3, c.Id).Status == EntryStatus.Played, 12, "C finit");
        var end = proc3.EventsOf(c.Id).Should().ContainSingle(e => e.Kind == EntryEventKind.Ended || e.Kind == EntryEventKind.Cut).Subject;
        end.Played.Should().BeCloseTo(TimeSpan.FromSeconds(11.85) - joinedAt - TimeSpan.FromSeconds(2), TimeSpan.FromMilliseconds(600),
            "ni le debut joue par le secours au premier arret, ni le second arret");
    }
}
