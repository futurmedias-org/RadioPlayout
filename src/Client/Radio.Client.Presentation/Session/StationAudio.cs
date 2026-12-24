using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Automation.Cartwall;
using Radio.Client.Core;

namespace Radio.Client.Presentation.Session;

/// <summary>
/// Audio du poste vu par la presentation : moteur partage, bus PFL (pre-ecoute casque) et CARTWALL, auditionneur de cue et moteur de
/// cartwall. Le client choisit le pilote (WASAPI / ASIO par NAudio sous Windows, horloge logicielle sinon) et donne le moteur deja ouvert ;
/// tout le reste (playlist, decks, PFL, carts) est le meme code que l'ancien client Windows.
/// </summary>
public sealed class StationAudio : IDisposable
{
    public StationAudio(AudioEngine engine, MixBus pfl, MixBus cartwall, bool isSoftwareClock)
    {
        Engine = engine;
        PflBus = pfl;
        CartwallBus = cartwall;
        IsSoftwareClock = isSoftwareClock;
        Auditioner = new CueAuditioner(engine, pfl);
        Cartwall = new CartwallEngine(engine, cartwall);
        // Volume d'ecoute : sur le seul bus casque. Les bus d'antenne n'ont jamais cet etage (AudioHost.AirBus, ClientSession).
        pfl.Dsp = new DspChain(Listen.Stage);
        CueAudition = new ListenedCueAudition(Auditioner, Listen, ListenChannel.Cue);
        PflAudition = new ListenedCueAudition(Auditioner, Listen, ListenChannel.Pfl);
    }

    public AudioEngine Engine { get; }
    public MixBus PflBus { get; }
    public MixBus CartwallBus { get; }
    public CueAuditioner Auditioner { get; }
    public CartwallEngine Cartwall { get; }

    /// <summary>Les trois volumes d'ecoute sur le bus casque.</summary>
    public ListenVolumes Listen { get; } = new();

    /// <summary>Auditionneur vu de l'editeur de cue : son volume est celui du cue.</summary>
    public ICueAudition CueAudition { get; }

    /// <summary>Auditionneur vu de la pre-ecoute (playlist, decks, mediatheque, piges, voix enregistrees) : son volume est celui de la PFL.</summary>
    public ICueAudition PflAudition { get; }

    /// <summary>Aucun peripherique audio : horloge logicielle (rien ne s'entend, tout avance au bon rythme).</summary>
    public bool IsSoftwareClock { get; }

    /// <summary>Moteur sur horloge logicielle (tests, poste sans carte son) : memes bus, aucun son.</summary>
    public static StationAudio CreateSoftware(IAudioDecoderFactory decoders)
    {
        var options = new AudioEngineOptions(MaxPlayersPerBus: 48);
        var engine = new AudioEngine(AudioFormat.Studio48, new NullAudioBackend(), decoders, options);
        var pfl = engine.CreateBus("PFL");
        var carts = engine.CreateBus("CARTWALL");
        engine.OpenOutput(pfl, new AudioOutputSettings(AudioApi.Null, null, engine.Format, 20));
        engine.OpenOutput(carts, new AudioOutputSettings(AudioApi.Null, null, engine.Format, 20));
        return new StationAudio(engine, pfl, carts, isSoftwareClock: true);
    }

    public void Dispose()
    {
        try { Cartwall.Dispose(); } catch (Exception) { }
        try { Auditioner.Dispose(); } catch (Exception) { }
        try { Engine.Dispose(); } catch (Exception) { }
    }
}
