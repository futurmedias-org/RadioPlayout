using Radio.Audio;
using Radio.Audio.Mixing;

namespace Radio.Client.Core;

/// <summary>Ce qu'on ecoute au casque, et donc le reglage de volume qui s'applique : editeur de cue, editeur de mix, pre-ecoute (PFL, piges, voix enregistrees).</summary>
public enum ListenChannel
{
    Cue,
    Mix,
    Pfl,
}

/// <summary>
/// Etage de volume d'ecoute, insere en sortie du seul bus casque (jamais sur un bus d'antenne) : le gain suit sa cible par une rampe courte,
/// echantillon par echantillon, pour qu'un curseur deplace pendant l'ecoute ne s'entende ni comme une coupure ni comme un clic. Il mesure aussi
/// la crete avant le volume : un vumetre de pre-ecoute montre le niveau du son, pas la position du curseur (une saturation pendant un
/// chevauchement reste visible, volume baisse). Contrat RT : aucune allocation, aucun verrou.
/// </summary>
public sealed class ListenVolumeStage : IDspStage
{
    /// <summary>Duree de la rampe pour traverser toute l'echelle (0 a 1) ; un petit deplacement du curseur est proportionnellement plus court.</summary>
    public const double RampMs = 30;

    private float _target = 1f;
    private float _gain = 1f;
    private float _stepPerFrame = (float)(1000.0 / (RampMs * 48000));
    private float _peakLeft;
    private float _peakRight;

    public string Name => "Volume d'écoute";

    /// <summary>Gain lineaire vise (0 a 1), ecrit par le thread de controle.</summary>
    public float TargetGain
    {
        get => Volatile.Read(ref _target);
        set => Volatile.Write(ref _target, float.IsFinite(value) ? Math.Clamp(value, 0f, 1f) : 1f);
    }

    /// <summary>Gain lineaire applique a la fin du dernier bloc.</summary>
    public float CurrentGain => Volatile.Read(ref _gain);

    /// <summary>Crete lineaire du dernier bloc avant le volume, par canal.</summary>
    public (float Left, float Right) InputPeak => (Volatile.Read(ref _peakLeft), Volatile.Read(ref _peakRight));

    public void Prepare(AudioFormat format) => _stepPerFrame = (float)(1000.0 / (RampMs * format.SampleRate));

    public void Process(Span<float> interleaved, int frames)
    {
        if (frames <= 0) return;
        int channels = interleaved.Length / frames;
        float target = Volatile.Read(ref _target);
        float gain = _gain;
        float step = _stepPerFrame;
        float peakLeft = 0f, peakRight = 0f;
        int i = 0;
        for (int f = 0; f < frames; f++)
        {
            if (gain < target) { gain += step; if (gain > target) gain = target; }
            else if (gain > target) { gain -= step; if (gain < target) gain = target; }
            for (int c = 0; c < channels; c++, i++)
            {
                float v = interleaved[i];
                float a = v < 0 ? -v : v;
                if (c == 0) { if (a > peakLeft) peakLeft = a; }
                else if (a > peakRight) peakRight = a;
                interleaved[i] = v * gain;
            }
        }
        Volatile.Write(ref _gain, gain);
        Volatile.Write(ref _peakLeft, peakLeft);
        Volatile.Write(ref _peakRight, peakRight);
    }
}

/// <summary>
/// Les trois volumes d'ecoute du poste sur l'unique bus casque. Cue, mix et PFL sortent par le meme bus : il n'y a donc qu'un gain en service,
/// celui de l'ecoute lancee en dernier, et une seule ecoute a la fois (<see cref="Begin"/> arrete la precedente) : le volume affiche sur l'ecran
/// est toujours celui qu'on entend. Ce qui passe sur le bus sans reglage propre (voice track, bip de test) l'entend a 100 %
/// (<see cref="BeginNeutral"/>). Rien ici ne touche un bus d'antenne, ni un serveur, ni le gain d'un element.
/// </summary>
public sealed class ListenVolumes
{
    private readonly object _gate = new();
    private readonly int[] _percent = { ListenVolumeConfig.FullPercent, ListenVolumeConfig.FullPercent, ListenVolumeConfig.FullPercent };
    private ListenChannel? _active;
    private Action? _stopActive;

    /// <summary>L'etage a poser sur le bus casque (<see cref="MixBus.Dsp"/>).</summary>
    public ListenVolumeStage Stage { get; } = new();

    /// <summary>Le reglage en service ; null tant qu'aucune ecoute reglable n'a demarre, ou pendant ce qui s'ecoute a 100 %.</summary>
    public ListenChannel? Active
    {
        get { lock (_gate) return _active; }
    }

    public int Percent(ListenChannel channel)
    {
        lock (_gate) return _percent[(int)channel];
    }

    /// <summary>Change un reglage (borne a 0-100) ; effet immediat s'il est en service. Faux si la valeur etait deja celle-la.</summary>
    public bool SetPercent(ListenChannel channel, int percent)
    {
        percent = Math.Clamp(percent, 0, ListenVolumeConfig.FullPercent);
        lock (_gate)
        {
            if (_percent[(int)channel] == percent) return false;
            _percent[(int)channel] = percent;
            if (_active == channel) Stage.TargetGain = ToLinear(percent);
            return true;
        }
    }

    /// <summary>Une ecoute demarre : la precedente s'arrete si c'est une autre, et le volume de <paramref name="channel"/> passe en service.</summary>
    public void Begin(ListenChannel channel, Action stop)
    {
        Action? previous;
        lock (_gate)
        {
            previous = _stopActive;
            _stopActive = stop;
            _active = channel;
            Stage.TargetGain = ToLinear(_percent[(int)channel]);
        }
        if (previous is not null && previous != stop) previous();
    }

    /// <summary>Ce qui s'ecoute a 100 % demarre (voice track, bip de test) : la precedente ecoute s'arrete, le bus repasse a l'unite.</summary>
    public void BeginNeutral()
    {
        Action? previous;
        lock (_gate)
        {
            previous = _stopActive;
            _stopActive = null;
            _active = null;
            Stage.TargetGain = 1f;
        }
        previous?.Invoke();
    }

    /// <summary>Courbe d'un volume : le carre du pourcentage (50 % = −12 dB), pour que le curseur serve sur toute sa course ; 100 % laisse le son tel quel.</summary>
    public static float ToLinear(int percent)
    {
        float x = Math.Clamp(percent, 0, ListenVolumeConfig.FullPercent) / (float)ListenVolumeConfig.FullPercent;
        return x * x;
    }

    /// <summary>Le meme reglage en dB ; moins l'infini a 0 %.</summary>
    public static double ToDb(int percent)
    {
        float linear = ToLinear(percent);
        return linear <= 0f ? double.NegativeInfinity : 20 * Math.Log10(linear);
    }
}

/// <summary>Pre-ecoute par l'auditionneur de cue, annoncee sous un reglage de volume : c'est ce qui distingue le cue de la PFL, qui partagent le meme player.</summary>
public sealed class ListenedCueAudition : ICueAudition
{
    private readonly ICueAudition _inner;
    private readonly ListenVolumes _volumes;
    private readonly ListenChannel _channel;

    public ListenedCueAudition(ICueAudition inner, ListenVolumes volumes, ListenChannel channel)
    {
        _inner = inner;
        _volumes = volumes;
        _channel = channel;
    }

    public void Play(string path, int startMs, int? endMs, float gainDb)
    {
        _volumes.Begin(_channel, _inner.Stop);
        _inner.Play(path, startMs, endMs, gainDb);
    }

    public void Stop() => _inner.Stop();
    public bool IsPlaying => _inner.IsPlaying;
    public int PositionMs => _inner.PositionMs;
    public bool IsAvailable => _inner.IsAvailable;
    public (float Left, float Right) Peak => _inner.Peak;
}

/// <summary>Ecoute des transitions sous le reglage du mix. La crete vient d'avant le volume : la somme des deux titres reste lisible, curseur baisse.</summary>
public sealed class ListenedMixAudition : IMixAudition
{
    private readonly IMixAudition _inner;
    private readonly ListenVolumes _volumes;

    public ListenedMixAudition(IMixAudition inner, ListenVolumes volumes)
    {
        _inner = inner;
        _volumes = volumes;
    }

    public void PlayTransition(MixAuditionRequest request)
    {
        _volumes.Begin(ListenChannel.Mix, _inner.Stop);
        _inner.PlayTransition(request);
    }

    public void Stop() => _inner.Stop();
    public bool IsAvailable => _inner.IsAvailable;
    public bool IsPlaying => _inner.IsPlaying;
    public int? PreviousPositionMs => _inner.PreviousPositionMs;
    public int? NextPositionMs => _inner.NextPositionMs;
    public (float Left, float Right) Peak => _inner.IsPlaying ? _volumes.Stage.InputPeak : (0f, 0f);
}
