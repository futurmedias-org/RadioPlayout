using System.Diagnostics;
using System.IO;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Players;
using Radio.Client.Core;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Ecoute de l'editeur de mix sur un vrai moteur (sortie logicielle, 8 kHz) : la limite apres le depart du suivant tient sans que
/// personne ne lise la position, l'ecoute reste « en cours » pendant la releve entre les deux players, elle finit d'elle-meme quand le
/// precedent ne peut pas faire partir le suivant, Stop et Dispose sont idempotents, la crete suit le bus PFL. Bug d'origine : le son du
/// mix ne s'arretait jamais, meme fenetre fermee.
/// </summary>
public sealed class MixAuditionerTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(8000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;

    public MixAuditionerTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new ToneDecoders(), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("PFL");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    /// <summary>Les deux players de l'auditionneur, dans l'ordre de creation (precedent puis suivant) : le bus de test ne porte qu'eux.</summary>
    private (Player Previous, Player Next) Players()
    {
        var players = _bus.Players;
        players.Should().HaveCount(2);
        return (players[0], players[1]);
    }

    private static async Task<bool> WaitUntil(Func<bool> condition, int timeoutMs)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < timeoutMs)
        {
            if (condition()) return true;
            await Task.Delay(5);
        }
        return condition();
    }

    [Fact]
    public async Task The_stop_after_limit_holds_without_anyone_reading_the_positions()
    {
        using var a = new MixAuditioner(_audio, _bus);
        // Precedent : 0,4 s, enchainement a 0,3 s ; suivant : 3 s de signal, arret 0,3 s apres son depart.
        a.PlayTransition(new MixAuditionRequest("tone", 0, 400, 300, 0, 0f, "tone", 0, null, 0, 0f, StopAfterNextMs: 300));
        var (previous, next) = Players();

        // Personne ne lit IsPlaying ni les positions : seuls les players du bus sont observes.
        (await WaitUntil(() => next.State == PlayerState.Ended && next.Position > TimeSpan.Zero, 4_000))
            .Should().BeTrue("la surveillance interne arrete le suivant sans attendre l'interface");
        next.Position.Should().BeGreaterThanOrEqualTo(TimeSpan.FromMilliseconds(300), "le suivant est bien parti et a joue jusqu'a la limite");
        next.Position.Should().BeLessThan(TimeSpan.FromMilliseconds(1_200), "arret a la limite (+ un pas de surveillance), pas a la fin du fichier (3 s)");
        previous.State.Should().NotBe(PlayerState.Playing);
        a.IsPlaying.Should().BeFalse();
        a.Peak.Should().Be((0f, 0f), "plus rien a mesurer hors ecoute");
    }

    [Fact]
    public async Task The_audition_stays_playing_during_the_handover_while_the_next_track_is_still_opening()
    {
        using var a = new MixAuditioner(_audio, _bus);
        // Precedent court (fin a 0,2 s, enchainement a 0,1 s) ; le suivant met 1,5 s a s'ouvrir : entre les deux, aucun player ne joue.
        a.PlayTransition(new MixAuditionRequest("tone", 0, 200, 100, 0, 0f, "slow", 0, 400, 0, 0f, StopAfterNextMs: 0));
        var (previous, next) = Players();

        (await WaitUntil(() => previous.State == PlayerState.Ended, 3_000)).Should().BeTrue("le precedent finit a 0,2 s");
        next.State.Should().BeOneOf(new[] { PlayerState.Loading, PlayerState.Ready }, "le suivant s'ouvre encore");
        (previous.State != PlayerState.Playing && next.State != PlayerState.Playing).Should().BeTrue("l'ancienne regle (un player en lecture) aurait dit « arrete » ici");
        a.IsPlaying.Should().BeTrue("la releve fait partie de l'ecoute : l'editeur ne doit pas lacher la surveillance");

        (await WaitUntil(() => next.State == PlayerState.Playing, 4_000)).Should().BeTrue("le suivant part des qu'il est pret");
        a.IsPlaying.Should().BeTrue();
        (await WaitUntil(() => !a.IsPlaying, 4_000)).Should().BeTrue("fin naturelle du suivant (0,4 s) : l'ecoute est finie");
        next.State.Should().NotBe(PlayerState.Playing);
    }

    [Fact]
    public async Task An_unreadable_previous_track_ends_the_audition_instead_of_leaving_the_next_one_waiting()
    {
        using var a = new MixAuditioner(_audio, _bus);
        a.PlayTransition(new MixAuditionRequest("bad", 0, 400, 300, 0, 0f, "tone", 0, null, 0, 0f));
        var (previous, next) = Players();
        (await WaitUntil(() => !a.IsPlaying, 3_000)).Should().BeTrue("le precedent ne fera jamais partir le suivant");
        previous.State.Should().Be(PlayerState.Error);
        next.State.Should().NotBe(PlayerState.Playing);
    }

    [Fact]
    public async Task Stop_and_dispose_are_idempotent_and_nothing_plays_after_dispose()
    {
        var a = new MixAuditioner(_audio, _bus);
        a.Stop();
        a.Stop(); // rien n'a encore joue : sans effet, sans exception
        a.PlayTransition(new MixAuditionRequest("tone", 0, 2_000, 1_000, 0, 0f, "tone", 0, null, 0, 0f));
        a.IsPlaying.Should().BeTrue("des PlayTransition, pendant l'ouverture des fichiers");
        a.Stop();
        a.Stop();
        a.IsPlaying.Should().BeFalse();
        a.Dispose();
        a.Dispose();
        a.Stop();
        a.PlayTransition(new MixAuditionRequest("tone", 0, 2_000, 1_000, 0, 0f, "tone", 0, null, 0, 0f));
        a.IsPlaying.Should().BeFalse("poste en cours de fermeture : plus de pre-ecoute");
        await Task.Delay(200);
        _bus.Players.Should().OnlyContain(p => p.State != PlayerState.Playing);
    }

    [Fact]
    public async Task Peak_reads_the_pfl_bus_while_the_transition_plays()
    {
        using var a = new MixAuditioner(_audio, _bus);
        a.Peak.Should().Be((0f, 0f));
        // Enchainement a 2 s : le precedent joue seul pendant la mesure (crete du signal de test : 0,3).
        a.PlayTransition(new MixAuditionRequest("tone", 0, 2_500, 2_000, 0, 0f, "tone", 0, null, 0, 0f));
        (await WaitUntil(() => a.Peak.Left > 0.1f && a.Peak.Right > 0.1f, 3_000)).Should().BeTrue("le signal de test crete a 0,3");
        a.Peak.Left.Should().BeLessThanOrEqualTo(0.31f);
        a.Stop();
        a.Peak.Should().Be((0f, 0f));
    }

    /// <summary>« tone » : 3 s de sinus a 0,3 ; « slow » : le meme, ouvert en 1,5 s (partage reseau) ; « bad » : fichier illisible.</summary>
    private sealed class ToneDecoders : IAudioDecoderFactory
    {
        public bool Supports(string path) => true;

        public IAudioDecoder Open(string path, AudioFormat target)
        {
            if (path == "bad") throw new InvalidDataException("fichier illisible");
            if (path == "slow") Thread.Sleep(1_500);
            return new Tone(target);
        }

        private sealed class Tone : IAudioDecoder
        {
            private readonly AudioFormat _format;
            private long _left;
            public Tone(AudioFormat format) { _format = format; _left = format.SampleRate * 3L; }
            public AudioFormat Format => _format;
            public TimeSpan? TotalDuration => TimeSpan.FromSeconds(3);
            public void Seek(TimeSpan position) { _left = Math.Max(0, _format.SampleRate * 3L - _format.FramesFromDuration(position)); }
            public int Read(Span<float> interleaved, int frames)
            {
                int n = (int)Math.Min(frames, _left);
                for (int i = 0; i < n * _format.Channels; i++) interleaved[i] = 0.3f * MathF.Sin(i * 0.05f);
                _left -= n;
                return n;
            }
            public void Dispose() { }
        }
    }
}
