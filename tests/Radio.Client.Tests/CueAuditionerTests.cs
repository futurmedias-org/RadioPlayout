using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Client.Core;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Pre-ecoute de l'editeur de cue : l'etat « en lecture » couvre l'ouverture du fichier, sinon la tete de lecture se figeait au premier tic.</summary>
public sealed class CueAuditionerTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(8000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;

    public CueAuditionerTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SlowToneDecoderFactory(400), new AudioEngineOptions(PlayerRingSeconds: 2));
        _bus = _audio.CreateBus("PFL");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => _audio.Dispose();

    [Fact]
    public async Task Is_playing_from_play_on_even_while_the_file_is_still_opening()
    {
        var a = new CueAuditioner(_audio, _bus);
        a.Play("tone", 1_000, null, 0f);
        a.IsPlaying.Should().BeTrue("des Play(), meme si le decodeur ouvre encore le fichier");
        a.PositionMs.Should().Be(1_000, "la position part du debut demande tant que rien n'est lu");
        await Task.Delay(1_000);
        a.IsPlaying.Should().BeTrue("le player joue maintenant");
        a.PositionMs.Should().BeGreaterThan(1_000, "la tete de lecture avance");
        a.Stop();
        await Task.Delay(150);
        a.IsPlaying.Should().BeFalse();
    }

    [Fact]
    public void Stop_while_the_file_is_still_opening_ends_the_playing_state()
    {
        var a = new CueAuditioner(_audio, _bus);
        a.Play("tone", 0, null, 0f);
        a.Stop();
        a.IsPlaying.Should().BeFalse("Espace pendant l'ouverture = arret, pas de reprise fantome");
    }

    [Fact]
    public async Task Peak_follows_the_preview_player_and_falls_to_zero_once_stopped()
    {
        var a = new CueAuditioner(_audio, _bus);
        a.Peak.Should().Be((0f, 0f), "rien ne joue");
        a.Play("tone", 0, null, 0f);
        a.Peak.Should().Be((0f, 0f), "le fichier s'ouvre encore");
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (a.Peak.Left < 0.1f && sw.ElapsedMilliseconds < 3_000) await Task.Delay(5);
        a.Peak.Left.Should().BeInRange(0.1f, 0.31f, "crete du signal de test : 0,3");
        a.Peak.Right.Should().BeInRange(0.1f, 0.31f);
        a.Stop();
        a.Peak.Should().Be((0f, 0f), "le vumetre retombe des l'arret, sans attendre le thread audio");
    }

    [Fact]
    public void Stop_and_dispose_are_idempotent()
    {
        var a = new CueAuditioner(_audio, _bus);
        a.Stop(); // aucun player encore : sans effet
        a.Play("tone", 0, null, 0f);
        a.Stop();
        a.Stop();
        a.Dispose();
        a.Dispose();
        a.Stop();
        a.Play("tone", 0, null, 0f);
        a.IsPlaying.Should().BeFalse("poste en cours de fermeture : plus de pre-ecoute");
    }

    /// <summary>Ouverture lente (fichier sur un partage, FLAC volumineux) puis 3 s de signal.</summary>
    private sealed class SlowToneDecoderFactory : IAudioDecoderFactory
    {
        private readonly int _delayMs;
        public SlowToneDecoderFactory(int delayMs) => _delayMs = delayMs;
        public bool Supports(string path) => true;
        public IAudioDecoder Open(string path, AudioFormat target) { Thread.Sleep(_delayMs); return new Tone(target); }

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
