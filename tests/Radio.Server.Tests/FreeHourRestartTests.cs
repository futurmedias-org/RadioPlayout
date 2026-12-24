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
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Heure libre et redemarrage du service d'antenne pendant son debordement (modele <see cref="RestartResumeServerTests"/>) : l'heure
/// suivante a ete chargee calee sur la fin de l'emission (sans son top) et persistee telle quelle ; le serveur s'arrete proprement avant l'heure et
/// repart apres : l'emission reprend a sa position, rien ne la coupe (aucune heure fixe n'est tombee pendant l'arret), la ligne de reprise suit a sa
/// fin. Avec la regle d'avant, le top de l'heure tombait pendant l'arret : l'emission ne reprenait pas, le top partait en retard.
/// Vrai PlaylistStore, vrai journal differe, vrai verrou, base SQLite ; decodeur synthetique ; horloge reelle decalee.
/// </summary>
public sealed class FreeHourRestartTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private static readonly DateTime Y = new(2026, 11, 11, 20, 0, 0, DateTimeKind.Utc), H = Y.AddHours(-1);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly JumpClock _clock;

    public FreeHourRestartTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RST", Name = "Redemarrage", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        _clock = new JumpClock(Y.AddSeconds(-10));
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    /// <summary>Horloge reelle decalee : elle part de l'instant voulu, l'arret du service dure ce qu'on veut sans attendre.</summary>
    private sealed class JumpClock : IClock
    {
        private long _offset;
        public JumpClock(DateTime start) => _offset = (start - DateTime.UtcNow).Ticks;
        public DateTime UtcNow => DateTime.UtcNow + TimeSpan.FromTicks(Interlocked.Read(ref _offset));
        public void Jump(TimeSpan d) => Interlocked.Add(ref _offset, d.Ticks);
    }

    /// <summary>« const:frames » : signal constant, positionnable (Seek), sans fichier.</summary>
    private sealed class ConstDecoderFactory : IAudioDecoderFactory
    {
        public bool Supports(string path) => true;
        public IAudioDecoder Open(string path, AudioFormat target) => new Const(target, long.Parse(path.Split(':')[1].Split('/')[0], CultureInfo.InvariantCulture));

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

    private async Task<Proc> StartProcess()
    {
        var audio = new AudioEngine(Fmt, new NullAudioBackend(), new ConstDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        var bus = audio.CreateBus("ON AIR");
        audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
        var writer = new DurableWriter(Db, interval: TimeSpan.FromMilliseconds(50));
        var service = new StationPlayoutService(_stationId, "RST", Db, audio, bus, new AirLockService(Db, _clock), writer, _clock,
            new StationPlayoutOptions("srv-test:server", "Serveur test", CheckInterval: TimeSpan.FromMilliseconds(100),
                Automation: new AutomationOptions(PlayerCount: 3, CheckFilesExist: false)));
        await service.StartAsync();
        return new Proc { Audio = audio, Writer = writer, Service = service };
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }

    private static string Const(string name, double seconds) => $"const:{(long)(Fmt.SampleRate * seconds)}/{name}";

    private static LogEntryRow Row(int stationId, int position, string title, double seconds, DateTime at, EntryTiming timing = EntryTiming.Normal)
    {
        int ms = (int)(seconds * 1000);
        return new LogEntryRow
        {
            StationId = stationId,
            Position = position,
            Kind = ItemKind.Music,
            Title = title,
            Artist = "test",
            FilePath = Const(title, seconds),
            DurationMs = ms,
            CueOutMs = ms,
            AirLengthMs = ms,
            FadeOutMs = 100,
            ScheduledAtUtc = at,
            Timing = (int)timing,
            FixedTimeUtc = timing == EntryTiming.Normal ? null : at,
        };
    }

    [Fact]
    public async Task A_restart_during_the_overrun_resumes_the_show_and_the_resume_line_follows_without_the_top()
    {
        // Heure libre de 20 h : son emission (20 s) part a 20:59:50 (heure UTC du test) et finit a 21:00:10. Heure de 21 h ordinaire : top 4 s, jingle 3 s, T1 10 s, T2 30 s.
        using (var db = Db())
        {
            var free = new LogHourRow { StationId = _stationId, LogListId = 0, HourStartUtc = H, ClockName = "Libre", State = 1, IsFree = true };
            free.Entries.Add(Row(_stationId, 0, "EMISSION", 20, Y.AddSeconds(-10)));
            var next = new LogHourRow { StationId = _stationId, LogListId = 0, HourStartUtc = Y, ClockName = "Ordinaire", State = 0 };
            next.Entries.Add(Row(_stationId, 0, "TOP", 4, Y, EntryTiming.Hard));
            next.Entries.Add(Row(_stationId, 1, "JINGLE", 3, Y.AddSeconds(4)));
            next.Entries.Add(Row(_stationId, 2, "T1", 10, Y.AddSeconds(7)));
            next.Entries.Add(Row(_stationId, 3, "T2", 30, Y.AddSeconds(17)));
            db.LogHours.AddRange(free, next);
            await db.SaveChangesAsync();
        }
        long show;
        await using (var writer = new DurableWriter(Db))
        {
            var store = new PlaylistStore(_stationId, Db, writer);
            await store.LoadAsync();
            show = store.Playlist.Append(new PlaylistEntry
            {
                Title = "EMISSION",
                Artist = "test",
                FilePath = Const("EMISSION", 20),
                DurationMs = 20_000,
                Cues = new CuePointsDto(0, 20_000, null, null, null, null, null, 0),
                FadeOutMs = 100,
                Origin = EntryOrigin.Log,
                LogHourUtc = H,
                ScheduledAtUtc = _clock.UtcNow,
            }).Id;
            // Chargement de 21 h (H:45, ici quelques secondes avant) : l'heure libre finit a 21:00:10, l'heure reprend calee, sans son top.
            await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, _clock.UtcNow, TimeSpan.FromMinutes(15));
            store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).Select(e => (e.Title, e.Timing)).Should().Equal(("T1", EntryTiming.Normal), ("T2", EntryTiming.Normal));
            (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
        }
        using (var db = Db())
            (await db.PlaylistEntries.Where(r => r.Title == "T1").Select(r => r.Timing).SingleAsync()).Should().Be((int)EntryTiming.Normal, "l'heure est persistee telle que transformee");

        // Premiere vie : l'emission passe, arret propre a ~20:59:53, reprise 8 s plus tard (~21:00:01, apres le top de 21 h).
        var p1 = await StartProcess();
        await WaitUntil(() => p1.Service.Engine.Current?.Id == show, 5, "l'emission a l'antenne");
        await Task.Delay(2500);
        p1.Service.PrepareShutdown();
        await p1.DisposeAsync();
        _clock.Jump(TimeSpan.FromSeconds(8));
        _clock.UtcNow.Should().BeAfter(Y, "le top de 21 h tombe pendant l'arret");

        var p2 = await StartProcess();
        try
        {
            await WaitUntil(() => p2.Service.State == ServerAirState.OnAir && p2.Service.Engine.Current is not null, 5, "reprise");
            p2.Service.Engine.Current!.Id.Should().Be(show, "l'emission reprend a sa position : aucune heure fixe n'est tombee pendant l'arret");
            await WaitUntil(() => p2.Service.Engine.Current?.Title == "T1", 15, "T1 suit l'emission");
            await WaitUntil(() => p2.Service.Store.Playlist.Snapshot().Single(e => e.Id == show).Status == EntryStatus.Played, 3, "fin du fondu de l'emission");
            await Task.Delay(100);
            (await p2.Writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();
            using var db = Db();
            var asRun = await db.AsRun.Where(r => r.PlaylistEntryId == show).ToListAsync();
            asRun.Should().ContainSingle("une diffusion, reprise apres le redemarrage").Which.Note.Should().StartWith("repris après redémarrage");
            p2.Service.Store.Playlist.Snapshot().Should().NotContain(e => e.Title == "TOP" || e.Title == "JINGLE", "le top et le jingle prevus avant la reprise ne passent pas");
            (await db.LogEntries.Where(r => r.Title == "TOP" || r.Title == "JINGLE").Select(r => r.State).ToListAsync()).Should().OnlyContain(s => s == 3);
            (await db.Incidents.Where(i => i.Kind == "playlist" || i.Kind == "reprise").Select(i => i.Message).ToListAsync()).Should().NotContain(m => m.Contains("dépassée"));
        }
        finally { await p2.DisposeAsync(); }
    }
}
