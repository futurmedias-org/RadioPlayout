using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Xunit;

namespace Radio.Tests.Audio;

/// <summary>Detection de silence sur une prise, horloge injectee : declenchement, retour, sortie fermee.</summary>
public sealed class SilenceDetectorTests
{
    private static readonly AudioFormat Fmt = new(48000, 2);

    private sealed class Rig : IDisposable
    {
        // Prise ecrite directement (ce que le thread audio fait apres le mix) : on injecte le signal voulu sans player.
        public readonly BusTap Tap = new("silence", Fmt, Fmt.SampleRate * Fmt.Channels * 4);
        public DateTime Now = new(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc);
        public readonly SilenceDetector Detector;
        public readonly List<string> Events = new();
        private readonly float[] _block = new float[960]; // 20 ms

        public Rig(double thresholdDbfs = -50, int triggerSeconds = 10, double releaseSeconds = 1)
        {
            Detector = new SilenceDetector(Tap, new SilenceDetectorOptions(thresholdDbfs, TimeSpan.FromSeconds(triggerSeconds), TimeSpan.FromSeconds(releaseSeconds)), () => Now);
            Detector.SilenceStarted += s => Events.Add("start:" + (s - new DateTime(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc)).TotalSeconds.ToString("F1", System.Globalization.CultureInfo.InvariantCulture));
            Detector.SilenceEnded += (s, d) => Events.Add("end:" + d.TotalSeconds.ToString("F1", System.Globalization.CultureInfo.InvariantCulture));
        }

        /// <summary>Simule "seconds" de rendu a l'amplitude donnee (0 = silence numerique), avec un Tick toutes les 100 ms.</summary>
        public void Render(double seconds, float amplitude)
        {
            int blocks = (int)(seconds * 50);
            for (int b = 0; b < blocks; b++)
            {
                Array.Fill(_block, amplitude);
                if (amplitude != 0) _block[3] = -amplitude; // crete negative aussi
                Tap.Write(_block, 480);
                Now = Now.AddMilliseconds(20);
                if (b % 5 == 4) Detector.Tick();
            }
        }

        /// <summary>Sortie fermee : le temps passe, rien n'est rendu.</summary>
        public void Idle(double seconds)
        {
            int ticks = (int)(seconds * 10);
            for (int i = 0; i < ticks; i++) { Now = Now.AddMilliseconds(100); Detector.Tick(); }
        }

        public void Dispose() => Detector.Dispose();
    }

    [Fact]
    public void Silence_is_declared_after_the_trigger_and_ends_after_the_release()
    {
        using var rig = new Rig(triggerSeconds: 10, releaseSeconds: 1);
        rig.Render(5, 0.3f);
        rig.Detector.IsSilent.Should().BeFalse();
        rig.Detector.LevelDbfs.Should().BeApproximately(-10.5, 0.2);
        rig.Render(9.8, 0f);
        rig.Detector.IsSilent.Should().BeFalse("9,8 s < 10 s de declenchement");
        rig.Render(0.4, 0f);
        rig.Detector.IsSilent.Should().BeTrue();
        rig.Detector.Episodes.Should().Be(1);
        rig.Events.Should().ContainSingle().Which.Should().StartWith("start:");
        double.Parse(rig.Events[0][6..], System.Globalization.CultureInfo.InvariantCulture).Should().BeApproximately(5, 0.15, "le silence a commence a 5 s, detecte au tick suivant (100 ms)");
        rig.Render(0.8, 0.3f);
        rig.Detector.IsSilent.Should().BeTrue("0,8 s de son < 1 s de relachement");
        rig.Render(0.4, 0.3f);
        rig.Detector.IsSilent.Should().BeFalse();
        rig.Events.Should().HaveCount(2);
        rig.Events[1].Should().StartWith("end:");
        double.Parse(rig.Events[1][4..], System.Globalization.CultureInfo.InvariantCulture).Should().BeApproximately(11.4, 0.3, "du debut du silence (5 s) a la fin du relachement");
    }

    [Fact]
    public void Low_level_below_threshold_counts_as_silence_and_a_short_dropout_does_not()
    {
        using var rig = new Rig(thresholdDbfs: -50, triggerSeconds: 2);
        rig.Render(1, 0.001f); // -60 dBFS : sous le seuil
        rig.Render(1.2, 0.001f);
        rig.Detector.IsSilent.Should().BeTrue();
        rig.Render(1.5, 0.01f); // -40 dBFS : au-dessus
        rig.Detector.IsSilent.Should().BeFalse();
        rig.Render(1, 0f); // trou court
        rig.Render(1, 0.1f);
        rig.Detector.IsSilent.Should().BeFalse("un trou de 1 s ne declenche pas a 2 s");
        rig.Detector.Episodes.Should().Be(1);
    }

    [Fact]
    public void A_closed_output_is_a_silence_after_one_second_without_blocks()
    {
        using var rig = new Rig(triggerSeconds: 3);
        rig.Render(2, 0.2f);
        rig.Idle(0.8);
        rig.Detector.IsSilent.Should().BeFalse("pas encore une seconde sans bloc");
        rig.Idle(3.5);
        rig.Detector.IsSilent.Should().BeTrue("sortie fermee : plus aucun bloc depuis 4 s");
        rig.Detector.LevelDbfs.Should().Be(double.NegativeInfinity);
        rig.Render(1.2, 0.2f);
        rig.Detector.IsSilent.Should().BeFalse();
    }

    [Fact]
    public void Subscriber_exceptions_never_break_the_detector()
    {
        using var rig = new Rig(triggerSeconds: 1);
        rig.Detector.SilenceStarted += _ => throw new InvalidOperationException("abonne casse");
        var act = () => rig.Render(1.5, 0f);
        act.Should().Throw<InvalidOperationException>("Tick direct : l'exception remonte au test ; la boucle du detecteur, elle, l'avale");
        rig.Detector.IsSilent.Should().BeTrue("l'etat a ete mis a jour avant d'appeler les abonnes");
    }
}
