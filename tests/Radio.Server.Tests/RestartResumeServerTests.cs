using System.Diagnostics;
using System.Globalization;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Redemarrage du service d'antenne (complement ADR-0008 du 2026-10-03, staging du 01/10 : « Toxic et Chic » puis « Beggin' » sautes par
/// deux redemarrages a 15 s d'intervalle). Vrai PlaylistStore, vrai journal differe, vrai verrou, base SQLite ; decodeur synthetique.
/// Un « processus » = moteur audio + DurableWriter + StationPlayoutService neufs sur la meme base.
/// </summary>
public sealed class RestartResumeServerTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly JumpClock _clock = new();

    public RestartResumeServerTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RST", Name = "Redemarrage" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    /// <summary>Horloge reelle decalee d'un ecart reglable : l'arret du service dure ce qu'on veut sans attendre.</summary>
    private sealed class JumpClock : IClock
    {
        private long _offset;
        public DateTime UtcNow => DateTime.UtcNow + TimeSpan.FromTicks(Interlocked.Read(ref _offset));
        public void Jump(TimeSpan d) => Interlocked.Add(ref _offset, d.Ticks);
    }

    /// <summary>« const:frames » : signal constant, positionnable (Seek), sans fichier.</summary>
    private sealed class ConstDecoderFactory : IAudioDecoderFactory
    {
        public bool Supports(string path) => true;
        public IAudioDecoder Open(string path, AudioFormat target) => new Const(target, long.Parse(path.Split(':')[1], CultureInfo.InvariantCulture));

        private sealed class Const : IAudioDecoder
        {
            private readonly long _total;
            private long _pos;
            public Const(AudioFormat f, long total) { Format = f; _total = total; }
            public AudioFormat Format { get; }
            public TimeSpan? TotalDuration => Format.DurationFromFrames(_total);
            public void Seek(TimeSpan position) => _pos = Format.FramesFromDuration(position);
            public int Read(Span<float> interleaved, int frames)
            {
                int n = (int)Math.Min(frames, Math.Max(0, _total - _pos));
                interleaved[..(n * Format.Channels)].Fill(0.3f);
                _pos += n;
                return n;
            }
            public void Dispose() { }
        }
    }

    private sealed class Proc : IAsyncDisposable
    {
        public required AudioEngine Audio;
        public required DurableWriter Writer;
        public required StationPlayoutService Service;
        public async ValueTask DisposeAsync()
        {
            await Service.DisposeAsync();
            await Writer.DisposeAsync();
            Audio.Dispose();
        }
    }

    private async Task<Proc> StartProcess(bool secoursCovers = false)
    {
        var audio = new AudioEngine(Fmt, new NullAudioBackend(), new ConstDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        var bus = audio.CreateBus("ON AIR");
        audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        var writer = new DurableWriter(Db, interval: TimeSpan.FromMilliseconds(50));
        var service = new StationPlayoutService(_stationId, "RST", Db, audio, bus, new AirLockService(Db, _clock), writer, _clock,
            new StationPlayoutOptions("srv-test:server", "Serveur test", CheckInterval: TimeSpan.FromMilliseconds(100),
                Automation: new AutomationOptions(PlayerCount: 3, CheckFilesExist: false), SecoursCovers: secoursCovers));
        await service.StartAsync();
        return new Proc { Audio = audio, Writer = writer, Service = service };
    }

    private static PlaylistEntry Item(string title, double seconds)
    {
        int ms = (int)(seconds * 1000);
        return new PlaylistEntry
        {
            Title = title,
            Artist = "test",
            FilePath = $"const:{(int)(Fmt.SampleRate * seconds)}",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, ms - 150, null, null, 0),
            FadeOutMs = 100,
            MediaItemId = null,
        };
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    [Fact]
    public async Task Service_restart_resumes_the_on_air_line_and_writes_one_as_run_line_for_it()
    {
        // Premiere vie : la playlist est posee, le serveur prend l'antenne et joue A ~1 s, puis arret propre (SIGTERM d'un redemarrage).
        long a, b;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            a = pl.Append(Item("A", 10)).Id;
            b = pl.Append(Item("B", 30)).Id;
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var p1 = await StartProcess();
        await WaitUntil(() => p1.Service.Engine.Current?.Id == a, 5, "A a l'antenne");
        await Task.Delay(1000);
        p1.Service.PrepareShutdown();
        await p1.DisposeAsync();

        using (var db = Db())
        {
            var row = await db.PlaylistEntries.SingleAsync(r => r.Id == a);
            row.Status.Should().Be((int)EntryStatus.Playing, "l'arret propre ne marque pas la ligne jouee");
            row.AirStoppedAtUtc.Should().NotBeNull();
            row.AirAnchorUtc.Should().NotBeNull();
            (await db.AsRun.CountAsync(r => r.PlaylistEntryId == a)).Should().Be(0, "rien n'est ecrit pour A a l'arret");
        }

        // Le service reste arrete 3 s, puis repart : A reprend a sa position, B attend.
        _clock.Jump(TimeSpan.FromSeconds(3));
        var p2 = await StartProcess();
        try
        {
            await WaitUntil(() => p2.Service.State == ServerAirState.OnAir && p2.Service.Engine.Current?.Id == a, 5, "A reprend");
            p2.Service.Engine.CurrentPosition.Should().BeGreaterThan(TimeSpan.FromSeconds(3.5), "~1 s jouee + 3 s d'arret");
            p2.Service.Store.Playlist.Snapshot().Single(e => e.Id == b).IsPending.Should().BeTrue("le titre suivant n'est pas lance a la place");

            // A va a son terme ; B enchaine. Une seule ligne d'as-run pour A, au depart d'origine, sans le trou dans la duree jouee.
            await WaitUntil(() => p2.Service.Engine.Current?.Id == b, 10, "A finit, B enchaine");
            await WaitUntil(() => p2.Service.Store.Playlist.Snapshot().Single(e => e.Id == a).Status == EntryStatus.Played, 3, "fin du fondu de A");
            await Task.Delay(100); // as-run mis en file par l'evenement de fin
            (await p2.Writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
            using var db = Db();
            var asRun = await db.AsRun.Where(r => r.PlaylistEntryId == a).ToListAsync();
            asRun.Should().ContainSingle("une diffusion = une ligne, meme coupee par un redemarrage");
            asRun[0].Note.Should().MatchRegex(@"^repris après redémarrage \(arrêt de [34] s\)$", "3 s d'arret, plus le temps reel de l'arret et du demarrage");
            asRun[0].PlayedMs.Should().BeInRange(6400, 7600, "~9,95 s de fichier moins les 3 s perdues pendant l'arret");
            var incidents = await db.Incidents.Where(i => i.Kind == "reprise").Select(i => i.Message).ToListAsync();
            incidents.Should().Contain(m => m.StartsWith("Reprise après redémarrage : « A » à 0:0") && (m.EndsWith("(arrêt de 3 s)") || m.EndsWith("(arrêt de 4 s)")));
        }
        finally { await p2.DisposeAsync(); }
    }

    [Fact]
    public async Task A_line_left_by_a_warm_standby_is_closed_without_a_server_as_run_line()
    {
        // Le serveur precedent etait en veille chaude (un studio tient le verrou) : sa ligne « a l'antenne » n'etait pas diffusee par lui.
        long a, b;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            var line = Item("A", 30);
            line.Status = EntryStatus.Playing;
            line.StartedAtUtc = _clock.UtcNow.AddMinutes(-2);
            line.AirAnchorUtc = line.StartedAtUtc;
            a = pl.Append(line).Id;
            b = pl.Append(Item("B", 30)).Id;
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var locks = new AirLockService(Db, _clock);
        var studio = await locks.TryAcquireAsync(_stationId, "poste-A", "Studio A", LockHolderKind.Client, TimeSpan.FromMinutes(5));
        studio.Granted.Should().BeTrue();

        var p = await StartProcess();
        try
        {
            await WaitUntil(() => p.Service.State == ServerAirState.Standby, 3, "veille chaude");
            (await locks.ReleaseAsync(_stationId, "poste-A", studio.Token!.Value)).Should().BeTrue(); // le studio rend l'antenne
            await WaitUntil(() => p.Service.Engine.Current?.Id == b, 5, "le serveur reprend sur la suite");
            await Task.Delay(200);
            (await p.Writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
            using var db = Db();
            (await db.PlaylistEntries.SingleAsync(r => r.Id == a)).Note.Should().StartWith("interrompu (redémarrage)");
            (await db.AsRun.CountAsync(r => r.PlaylistEntryId == a)).Should().Be(0, "jouee en veille chaude : le studio a son propre as-run");
        }
        finally { await p.DisposeAsync(); }
    }

    [Fact]
    public async Task A_line_too_close_to_its_end_is_written_as_interrupted_and_the_next_one_starts()
    {
        long a, b;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            a = pl.Append(Item("A", 5)).Id;
            b = pl.Append(Item("B", 30)).Id;
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var p1 = await StartProcess();
        await WaitUntil(() => p1.Service.Engine.Current?.Id == a, 5, "A a l'antenne");
        await Task.Delay(1000);
        p1.Service.PrepareShutdown();
        await p1.DisposeAsync();

        _clock.Jump(TimeSpan.FromSeconds(3)); // a la reprise il resterait ~0,8 s avant le segue de A
        var p2 = await StartProcess();
        try
        {
            await WaitUntil(() => p2.Service.Engine.Current?.Id == b, 5, "B part");
            (await p2.Writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
            using var db = Db();
            var asRun = await db.AsRun.Where(r => r.PlaylistEntryId == a).ToListAsync();
            asRun.Should().ContainSingle("A a ete diffusee jusqu'a l'arret : elle figure au journal (avant le correctif : aucune ligne)");
            asRun[0].Note.Should().StartWith("interrompu (redémarrage)");
            asRun[0].PlayedMs.Should().BeInRange(700, 1500);
            (await db.PlaylistEntries.SingleAsync(r => r.Id == a)).Status.Should().Be((int)EntryStatus.Played);
        }
        finally { await p2.DisposeAsync(); }
    }

    [Fact]
    public async Task With_the_secours_a_line_finished_during_the_stop_hands_over_where_the_schedule_is_and_the_traces_say_so()
    {
        // la station est couverte par le flux de secours, qui a joue pendant l'arret. Ce qu'il a joue n'est pas rejoue, n'a pas d'as-run
        // (il n'ecrit jamais, ADR-0051), et se lit dans la note de la ligne et l'incident de reprise.
        long a, b, c;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            a = pl.Append(Item("A", 5)).Id;          // segue a 4,85 s
            b = pl.Append(Item("SWEEPER", 3)).Id;    // 2,85 s d'antenne
            c = pl.Append(Item("C", 7)).Id;
            pl.Append(Item("D", 30));
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var p1 = await StartProcess(secoursCovers: true);
        await WaitUntil(() => p1.Service.Engine.Current?.Id == a, 5, "A a l'antenne");
        await Task.Delay(1000);
        p1.Service.PrepareShutdown();
        await p1.DisposeAsync();
        DateTime anchor;
        using (var db = Db()) anchor = DateTime.SpecifyKind((await db.PlaylistEntries.SingleAsync(r => r.Id == a)).AirAnchorUtc!.Value, DateTimeKind.Utc);

        _clock.Jump(TimeSpan.FromSeconds(9)); // A, puis le sweeper, finis pendant l'arret ; C depuis ~2,3 s
        var p2 = await StartProcess(secoursCovers: true);
        try
        {
            await WaitUntil(() => p2.Service.State == ServerAirState.OnAir && p2.Service.Engine.Current is not null, 5, "reprise");
            p2.Service.Engine.Current!.Id.Should().Be(c, "le sweeper a ete diffuse par le secours");
            var expected = _clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 2.85));
            p2.Service.Engine.CurrentPosition.Should().BeCloseTo(expected, TimeSpan.FromMilliseconds(500));

            await WaitUntil(() => p2.Service.Store.Playlist.Snapshot().Single(e => e.Id == c).Status == EntryStatus.Played, 10, "C finit");
            await Task.Delay(100);
            (await p2.Writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
            using var db = Db();
            (await db.AsRun.CountAsync(r => r.PlaylistEntryId == b)).Should().Be(0, "jamais diffuse par le serveur ; rien de compte deux fois");
            (await db.PlaylistEntries.SingleAsync(r => r.Id == b)).Note.Should().Be("passé pendant l'arrêt (flux de secours)");
            (await db.AsRun.SingleAsync(r => r.PlaylistEntryId == a)).Note.Should().Be("interrompu (redémarrage) : fini pendant l'arrêt");
            var asRunC = await db.AsRun.SingleAsync(r => r.PlaylistEntryId == c);
            asRunC.Note.Should().MatchRegex(@"^repris à 0:0[23] après redémarrage \(début pendant l'arrêt\)$");
            asRunC.PlayedMs.Should().BeInRange((int)((6.85 - expected.TotalSeconds) * 1000) - 600, (int)((6.85 - expected.TotalSeconds) * 1000) + 600, "la part diffusee par le serveur");
            var incidents = await db.Incidents.Where(i => i.Kind == "reprise").Select(i => i.Message).ToListAsync();
            incidents.Should().Contain(m => m.StartsWith("Reprise d'antenne sur « C » à +00:0") && m.Contains("passé pendant l'arrêt : « SWEEPER »"));
        }
        finally { await p2.DisposeAsync(); }
    }

    [Fact]
    public async Task With_the_secours_and_one_identity_per_pod_a_hard_kill_still_continues_the_schedule()
    {
        // instanceId: pod (relecture) : apres un arret brutal, le verrou est encore au nom de l'ancien pod. Ce n'est pas un studio : le secours a joue,
        // la suite reprend la ou elle en est une fois le bail expire (avant : regle d'avant, la suite rejouee depuis son debut).
        long b, c;
        DateTime anchor = _clock.UtcNow.AddSeconds(-10);
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            var line = Item("A", 5);
            line.Status = EntryStatus.Playing;
            line.StartedAtUtc = anchor;
            line.AirAnchorUtc = anchor; // arret brutal : rien de note a l'arret
            pl.Append(line);
            b = pl.Append(Item("B", 3)).Id;
            c = pl.Append(Item("C", 60)).Id;
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var oldPod = await new AirLockService(Db, _clock).TryAcquireAsync(_stationId, "ancien-pod:server", "Serveur ancien-pod", LockHolderKind.Server, TimeSpan.FromSeconds(1));
        oldPod.Granted.Should().BeTrue();

        var p = await StartProcess(secoursCovers: true);
        try
        {
            await WaitUntil(() => p.Service.State == ServerAirState.OnAir && p.Service.Engine.Current is not null, 5, "reprise apres le bail de l'ancien pod");
            p.Service.Engine.Current!.Id.Should().Be(c, "B est passee sur le secours pendant l'arret");
            p.Service.Engine.CurrentPosition.Should().BeCloseTo(_clock.UtcNow - (anchor + TimeSpan.FromSeconds(4.85 + 2.85)), TimeSpan.FromMilliseconds(500));
            p.Service.Store.Playlist.Snapshot().Single(e => e.Id == b).Note.Should().Be("passé pendant l'arrêt (flux de secours)");
        }
        finally { await p.DisposeAsync(); }
    }

    [Fact]
    public async Task With_the_secours_a_server_that_was_in_warm_standby_does_not_continue_the_schedule()
    {
        // Un studio tenait l'antenne a l'arret : le secours n'a rien joue (le flux du serveur etait du silence). La regle d'avant reste : la suite part a son debut.
        long a, b;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(_stationId, Db, writer).LoadAsync();
            var line = Item("A", 30);
            line.Status = EntryStatus.Playing;
            line.StartedAtUtc = _clock.UtcNow.AddSeconds(-35);
            line.AirAnchorUtc = line.StartedAtUtc;
            a = pl.Append(line).Id;
            b = pl.Append(Item("B", 30)).Id;
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        var locks = new AirLockService(Db, _clock);
        var studio = await locks.TryAcquireAsync(_stationId, "poste-A", "Studio A", LockHolderKind.Client, TimeSpan.FromMinutes(5));
        studio.Granted.Should().BeTrue();

        var p = await StartProcess(secoursCovers: true);
        try
        {
            await WaitUntil(() => p.Service.State == ServerAirState.Standby, 3, "veille chaude");
            (await locks.ReleaseAsync(_stationId, "poste-A", studio.Token!.Value)).Should().BeTrue();
            await WaitUntil(() => p.Service.Engine.Current?.Id == b, 5, "le serveur reprend sur la suite");
            p.Service.Engine.CurrentPosition.Should().BeLessThan(TimeSpan.FromSeconds(1), "a son debut : personne ne l'a diffusee");
        }
        finally { await p.DisposeAsync(); }
    }
}
