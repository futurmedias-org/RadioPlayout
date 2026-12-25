using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using static Common;

/// <summary>
/// Décisions du moteur d'antenne, tour par tour sur une horloge manuelle calée sur l'audio rendu (8 kHz mono, pas de 20 ms, comme OverlaySimulation dans les tests) : playlists et
/// gestes tirés au sort. Les instants (« @ms ») dépendent d'un horodatage réel du thread audio et se comparent à quelques millisecondes près, les niveaux (« ~ ») au dix-millième.
/// </summary>
internal sealed class Air : IDisposable
{
    public static readonly AudioFormat Format = new(8000, 1);
    private const int Block = 160;
    private readonly AudioEngine _audio;
    private readonly MixBus _bus;
    private readonly float[] _block = new float[Block];
    private readonly DateTime _start;
    private readonly Lines _o;
    private readonly ConcurrentBag<string> _commands = new();
    private long _frames;
    private long? _current;
    private string _states = "";
    private readonly int _commandsBefore;

    public Air(Lines o, Playlist playlist, DateTime start, PlayoutMode mode, AutomationOptions options)
    {
        _o = o;
        _start = start;
        Playlist = playlist;
        Clock = new ManualClock(start);
        _commandsBefore = CommandsPlayed;
        _audio = new AudioEngine(Format, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 60, ManualEventPump: true));
        _bus = _audio.CreateBus("sim");
        Engine = new AutomationEngine(_audio, _bus, playlist, Clock, options) { Mode = mode };
        Engine.CommandRunner = (text, _) => { _commands.Add(text); return Task.CompletedTask; };
        Engine.EntryEvent += e => o.Raw($"  {e.Kind} {e.Entry.Id} {At(e.AtUtc)} {Span(e.Played)} depart={At(e.Entry.StartedAtUtc)} etat={(int)e.Entry.Status} {e.Note ?? "-"} / {e.Entry.Note ?? "-"}");
        Engine.OverlayEvent += e => o.Raw($"  voix {e.Kind} {e.Host.Id} {At(e.AtUtc)} {At(e.StartedAtUtc)} {Span(e.Played)}");
        Engine.Incident += i => o.Raw($"  incident {i.Kind} {N(i.EntryId)} {At(i.AtUtc)} {i.Message}");
        Engine.ModeChanged += m => o.Raw($"  mode {m}");
        Engine.StartStepped();
    }

    public ManualClock Clock { get; }
    public Playlist Playlist { get; }
    public AutomationEngine Engine { get; }
    private int CommandsPlayed => Playlist.Snapshot().Count(e => e.IsCommand && e.Status == EntryStatus.Played);
    public DateTime Now => _start.AddTicks(_frames * TimeSpan.TicksPerSecond / Format.SampleRate);

    private static string Ms(double ms) => "@" + ms.ToString("0.0", CultureInfo.InvariantCulture);
    public string At(DateTime? t) => t is { } v ? Ms((v - T0).TotalMilliseconds) : "-";
    private static string Span(TimeSpan t) => Ms(t.TotalMilliseconds);

    public void Run(int steps, Action<int>? before = null)
    {
        for (int step = 0; step < steps; step++)
        {
            Clock.Set(Now);
            before?.Invoke(step);
            Engine.Step();
            foreach (var p in _audio.Players)
            {
                var sw = Stopwatch.StartNew();
                while (!Fed(p))
                {
                    if (sw.Elapsed > TimeSpan.FromSeconds(10)) throw new TimeoutException($"player {p.Id} bloqué ({p.State})");
                    Thread.Sleep(0);
                }
            }
            _bus.Render(_block, Block);
            _frames += Block;
            _audio.PumpEvents();
            Trace(step);
        }
    }

    private void Trace(int step)
    {
        long? current = Engine.Current?.Id;
        string states = Ids(Playlist.Snapshot());
        if (current != _current || states != _states)
        {
            _o.Raw($" {step} antenne={N(current)} {states}");
            (_current, _states) = (current, states);
        }
        if (step % 50 != 49) return;
        var ctx = Engine.EditContext();
        var committed = Playlist.Snapshot().Where(e => Engine.IsCommitted(e.Id)).Select(e => e.Id);
        _o.Raw($" {step} niveau ~{_block[Block / 2].ToString("0.00000", CultureInfo.InvariantCulture)} position {Span(Engine.CurrentPosition)} reste {Span(Engine.CurrentRemaining)}"
            + $" suite {(ctx.OnAirRemaining is { } x ? Span(x) : "-")} {(ctx.AutoChain ? 1 : 0)}{(ctx.HardTimesFire ? 1 : 0)} pause={(Engine.IsPaused ? 1 : 0)} engagees={string.Join(',', committed)}");
        var timing = Engine.LastBacktiming;
        _o.Raw($"   decalage {Span(timing.OffsetFromSchedule)} fin {At(timing.EndOfPlaylistUtc)} {string.Join(' ', timing.Conflicts.Select(c => $"{(int)c.Kind}:{c.EntryId}"))}");
    }

    private static bool Fed(Player p) => p.State switch
    {
        PlayerState.Loading => false,
        PlayerState.Ready => p.BufferedFrames >= Block || (p.TotalFrames >= 0 && p.BufferedFrames >= p.TotalFrames),
        PlayerState.Playing => p.BufferedFrames >= Block || (p.TotalFrames >= 0 && p.PositionFrames + p.BufferedFrames >= p.TotalFrames),
        _ => true,
    };

    /// <summary>État final des lignes et commandes exécutées (sur un autre thread : triées).</summary>
    public void Finish()
    {
        for (int i = 0; i < 100 && _commands.Count < CommandsPlayed - _commandsBefore; i++) Thread.Sleep(10);
        _o.Raw($" commandes {string.Join(" / ", _commands.Order(StringComparer.Ordinal))}");
        foreach (var e in Playlist.Snapshot())
            _o.Raw($" {e.Id} {(int)e.Status} depart={At(e.StartedAtUtc)} fin={At(e.EndedAtUtc)} ancre={At(e.AirAnchorUtc)} arret={At(e.AirStoppedAtUtc)} {e.Note ?? "-"} {Txt(e.Cues)} {e.FadeOutMs}");
    }

    public void Dispose()
    {
        Engine.Dispose();
        _audio.Dispose();
    }
}

internal static class EngineSections
{
    /// <param name="faulty">Une ligne au plus finit en erreur au chargement : deux fichiers illisibles chargés ensemble échouent dans un ordre quelconque.</param>
    /// <param name="loops">Tapis en boucle : jamais avec une reprise, qui perd la boucle en C# (corrigé en Rust). Même raison pour l'absence d'« extraits à venir ».</param>
    private static PlaylistEntry Item(Rng r, int n, bool loops, ref bool faulty)
    {
        int ms = r.Range(3, 60) * 100;
        int tenths = r.Range(1, 5);
        string level = "0." + tenths;
        string path = $"const:{level}:{ms * 8}";
        var kind = r.Pick(ItemKind.Music, ItemKind.Music, ItemKind.Music, ItemKind.Music, ItemKind.Music, ItemKind.Jingle, ItemKind.Voicetrack, ItemKind.Bed, ItemKind.Command, ItemKind.Stream);
        if (r.One(9) && !faulty)
        {
            path = r.Pick("bad", "absent");
            faulty = true;
        }
        if (kind == ItemKind.Command) return PlaylistEntry.CommandEntry("Log message=c" + n, "commande " + n);
        int cueIn = r.One(4) ? r.Range(1, 5) * 20 : 0;
        int? cueOut = r.One(3) ? ms : r.One(4) ? ms - 100 : null;
        int before = r.One(2) ? r.Range(1, 6) * 50 : 0;
        int? segue = before > 0 && ms - before > cueIn ? ms - before : null;
        int fade = r.Pick(0, 100, 300, 3000);
        int? anchor = r.One(6) ? cueIn + 60 : null;
        bool loop = kind == ItemKind.Bed && r.One(2) && ms > 900 && loops;
        var timing = r.Pick(EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Hard, EntryTiming.Soft);
        DateTime? due = timing == EntryTiming.Normal ? null : T0.Ms(r.Range(1, 200) * 100);
        var origin = r.Pick(EntryOrigin.Log, EntryOrigin.Log, EntryOrigin.Manual, EntryOrigin.Other);
        var e = new PlaylistEntry
        {
            Kind = kind, Title = "n" + n, Artist = "test", FilePath = path, DurationMs = ms,
            Cues = new CuePointsDto(cueIn, cueOut, null, null, segue, null, null, 0, LoopInMs: loop ? 200 : null, LoopOutMs: loop ? 800 : null, AnchorMs: anchor),
            FadeOutMs = fade, Timing = timing, FixedTimeUtc = due, Origin = origin,
        };
        if (r.One(4) && kind is ItemKind.Music or ItemKind.Bed && ms > 1500) e.Overlay = Voice(r, ms);
        if (kind == ItemKind.Voicetrack && r.One(2)) e.Duck = new VoiceDuckDto(-r.Range(1, 5) * 6, r.Range(0, 3) * 100, r.Range(0, 3) * 100);
        return e;
    }

    private static VoiceOverlayDto Voice(Rng r, int hostMs)
    {
        int ms = r.Range(2, 10) * 100, offset = r.Range(0, hostMs / 100) * 100;
        return new VoiceOverlayDto(null, $"const:0.25:{ms * 8}", "voix", ms, 0, ms, offset, -r.Range(0, 3) * 6, r.Range(0, 3) * 100, r.Range(0, 3) * 100, 0);
    }

    private static AutomationOptions Options(Rng r)
        => new(PlayerCount: r.Range(2, 4), HardTimeFade: TimeSpan.FromMilliseconds(r.Pick(0, 200, 1500)), HardTimesFireInAssist: !r.One(3), CheckFilesExist: false,
            HardPreloadLead: TimeSpan.FromSeconds(r.Pick(2, 30)), TimeZone: TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris"));

    private static Playlist Fill(Rng r, bool loops)
    {
        var p = new Playlist();
        int n = r.Range(3, 9);
        bool faulty = false;
        for (int i = 0; i < n; i++) p.Append(Item(r, i + 1, loops, ref faulty));
        return p;
    }

    /// <summary>Un geste d'opérateur au hasard, une fois sur <paramref name="oneIn"/>.</summary>
    private static void Gesture(Lines o, Rng r, Air air, int step, int oneIn, bool loops)
    {
        if (!r.One(oneIn)) return;
        var engine = air.Engine;
        int op = r.Below(20);
        if (op == 11 && loops) op = 0;
        long id = r.One(2) && engine.Current is { } c ? c.Id : r.Range(1, 10);
        string res = "";
        switch (op)
        {
            case 0: case 1: engine.PlayNext(); break;
            case 2: engine.FadeCurrent(r.One(2) ? null : TimeSpan.FromMilliseconds(400)); break;
            case 3: engine.StopAll(); break;
            case 4: engine.StopEntry(id); break;
            case 5: engine.FadeEntry(id, r.One(2) ? null : TimeSpan.FromMilliseconds(300)); break;
            case 6: case 7: engine.Pause(); break;
            case 8: case 9: engine.ResumePaused(); break;
            case 10: engine.SkipNext(); break;
            case 11: engine.ResumeAtCurrentTime(r.One(2) ? null : TimeSpan.FromMilliseconds(200), r.One(2)); break;
            case 12: engine.Mode = (PlayoutMode)r.Below(3); break;
            case 13: engine.SetGain(id, r.Range(0, 6) / 4f); break;
            case 14: res = engine.UpdateOverlay(id, r.One(4) ? null : Voice(r, 3000)) ?? "ok"; break;
            case 15:
            {
                int ms = r.Range(3, 60) * 100;
                res = engine.UpdateCues(id, new CuePointsDto(0, null, null, null, r.One(3) ? null : ms, null, null, 0), r.One(2) ? null : 200) ?? "ok";
                break;
            }
            case 16: case 17:
            {
                var edit = (PlaylistEdit)r.Below(3);
                int to = r.Below(10);
                res = PlaylistEditRules.Apply(air.Playlist, id, edit, engine.EditContext(), to).Refusal ?? "ok";
                break;
            }
            default:
            {
                bool faulty = true;
                var entry = Item(r, 100 + step, false, ref faulty);
                int to = r.Below(8);
                var (verdict, line) = PlaylistEditRules.ApplyInsert(air.Playlist, entry, _ => to, engine.EditContext());
                res = $"{line.Id} {verdict.Index} {verdict.Moved ?? "-"}";
                break;
            }
        }
        o.Raw($" {step} geste {op} {id} {res}");
    }

    public static void OnAir(Lines o)
    {
        for (int seed = 1; seed <= 90; seed++)
        {
            var r = new Rng((ulong)(seed * 7919));
            bool loops = r.One(2);
            var playlist = Fill(r, loops);
            var mode = r.Pick(PlayoutMode.Auto, PlayoutMode.Auto, PlayoutMode.Auto, PlayoutMode.Assist, PlayoutMode.Live);
            int oneIn = r.Pick(40, 120, 100_000);
            o.Raw($"scenario {seed} {mode}");
            using var air = new Air(o, playlist, T0, mode, Options(r));
            if (r.One(3) && !loops) air.Engine.ResumeAtCurrentTime(); else air.Engine.PlayNext();
            air.Run(1100, step => Gesture(o, r, air, step, oneIn, loops));
            air.Finish();
        }
    }

    public static void Restart(Lines o)
    {
        for (int seed = 1; seed <= 80; seed++)
        {
            var r = new Rng((ulong)(seed * 104_729));
            var playlist = Fill(r, false);
            var options = Options(r);
            bool clean = !r.One(3), secours = r.One(2), alive = r.One(2);
            int before = r.Range(20, 500), downtime = r.Pick(200, 1500, 4000, 9000, 70_000);
            o.Raw($"scenario {seed} {(clean ? "arret" : "coupure")} secours={(secours ? 1 : 0)} {before} {downtime}");
            List<PlaylistEntry> saved;
            DateTime stopped;
            using (var air = new Air(o, playlist, T0, PlayoutMode.Auto, options))
            {
                air.Engine.PlayNext();
                air.Run(before);
                stopped = air.Now;
                if (clean)
                {
                    air.Clock.Set(stopped);
                    air.Engine.Stop();
                }
                saved = playlist.Snapshot().ToList();
            }
            var reloaded = new Playlist();
            reloaded.Mutate(list =>
            {
                foreach (var e in saved)
                {
                    if (e.Status == EntryStatus.Loaded) e.Status = EntryStatus.Queued;
                    list.Add(e);
                }
            });
            while (reloaded.NewId() <= saved.Count) { }
            using var back = new Air(o, reloaded, stopped.Ms(downtime), PlayoutMode.Auto, options);
            back.Engine.ResumeAfterRestart(alive ? stopped : null, null, secours);
            back.Run(700);
            back.Finish();
        }
    }
}
