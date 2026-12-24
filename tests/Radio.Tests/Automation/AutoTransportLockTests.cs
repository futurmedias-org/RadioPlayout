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
/// Verrou de transport en AUTO (complement ADR-0008 du 2026-10) : la regle partagee par le serveur et le studio local refuse les gestes de
/// transport publics en AUTO seulement ; le moteur, lui, n'a pas de verrou : la securite d'antenne (reprise de secours), les heures fixes,
/// le bouche-trou et les listes d'actions qui l'appellent directement continuent de tenir l'antenne en AUTO.
/// </summary>
public sealed class AutoTransportLockTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;

    public AutoTransportLockTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("test");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    [Theory]
    [InlineData("PlayNext")]
    [InlineData("Fade")]
    [InlineData("Stop")]
    [InlineData("StopEntry")]
    [InlineData("FadeEntry")]
    [InlineData("Pause")]
    [InlineData("Unpause")]
    [InlineData("Resume")]
    [InlineData("PlayNow")]
    public void Transport_commands_are_refused_in_auto_only(string kind)
    {
        AutoTransportLock.IsTransport(kind).Should().BeTrue();
        AutoTransportLock.Blocks(PlayoutMode.Auto, kind).Should().BeTrue($"{kind} interromprait l'automation");
        AutoTransportLock.Blocks(PlayoutMode.Assist, kind).Should().BeFalse($"{kind} permis en ASSIST");
        AutoTransportLock.Blocks(PlayoutMode.Live, kind).Should().BeFalse($"{kind} permis en LIVE");
    }

    [Theory]
    [InlineData("SetMode")]
    [InlineData("MakeNext")]
    [InlineData("Remove")]
    [InlineData("Move")]
    [InlineData("Insert")]
    [InlineData("Recycle")]
    [InlineData("SetCues")]
    [InlineData("SkipNext")]
    [InlineData("ClearPlayed")]
    [InlineData("ClearPending")]
    [InlineData("LoadNextHour")]
    [InlineData("playnext")]
    [InlineData(null)]
    public void Modes_and_playlist_editing_stay_allowed_in_auto(string? kind)
    {
        AutoTransportLock.Blocks(PlayoutMode.Auto, kind).Should().BeFalse($"« {kind} » n'interrompt pas l'antenne (ou n'est pas une commande connue)");
    }

    [Fact]
    public void The_refusal_tells_what_to_do()
    {
        AutoTransportLock.Refusal.Should().Be("Refusé en AUTO (sécurité) : passez en ASSIST ou LIVE");
    }

    /// <summary>
    /// Les chemins internes (reprise de secours : <c>ServerAirSafetyActions.PlayNext / Resume</c> ; listes d'actions : <c>ServerActionHost</c> ;
    /// reprise du serveur : <c>StationPlayoutService</c>) appellent le moteur, jamais l'API : en AUTO, le moteur obeit.
    /// </summary>
    [Fact]
    public async Task The_engine_has_no_lock_so_the_internal_automation_still_drives_the_air_in_auto()
    {
        var playlist = new Playlist();
        PlaylistEntry Add(double seconds)
        {
            int frames = (int)(Fmt.SampleRate * seconds);
            int ms = (int)(seconds * 1000);
            return playlist.Append(new PlaylistEntry
            {
                Title = $"item {seconds}s",
                Artist = "test",
                FilePath = $"const:0.5:{frames}",
                DurationMs = ms,
                Cues = new CuePointsDto(0, ms, null, null, Math.Max(0, ms - 150), null, null, 0),
                FadeOutMs = 100,
            });
        }
        var a = Add(3);
        var b = Add(3);
        using var engine = new AutomationEngine(_audio, _bus, playlist, null, new AutomationOptions(PlayerCount: 3, CheckFilesExist: false)) { Mode = PlayoutMode.Auto };
        AutoTransportLock.Blocks(engine.Mode, "PlayNext").Should().BeTrue("le meme geste venu d'un poste serait refuse");
        engine.Start();
        engine.ResumeAtCurrentTime(TimeSpan.Zero); // reprise de secours / reprise du serveur
        await WaitUntil(() => engine.Current?.Id == a.Id, 3, "la reprise met le premier element a l'antenne");
        engine.PlayNext(); // escalade de la securite d'antenne en cas de silence
        await WaitUntil(() => engine.Current?.Id == b.Id, 3, "PlayNext interne : le suivant part en AUTO");
        engine.FadeCurrent(TimeSpan.FromMilliseconds(100)); // action programmee « Fade »
        await WaitUntil(() => playlist.Snapshot().All(e => e.IsDone), 3, "le fondu interne termine l'element");
    }

    private static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(20); }
    }
}
