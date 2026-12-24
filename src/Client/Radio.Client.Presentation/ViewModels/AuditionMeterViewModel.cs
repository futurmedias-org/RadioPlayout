using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Audio.Mixing;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Vumetre de pre-ecoute (casque) des editeurs de cue et de mix, alimente a chaque tic de l'horloge d'UI par la crete du dernier bloc
/// joue. Meme conversion que les decks (<see cref="LevelMeter.Db"/>, plancher <see cref="DeckViewModel.LevelFloorDb"/>, plafond +6 dB)
/// et meme controle (LevelMeterControl) : le trait de crete, tenu 1,5 s puis qui retombe, et le point de saturation viennent du
/// controle, qui recoit la crete brute. Les barres recoivent la crete avec une montee immediate et une retombee de 24 dB/s, la vitesse
/// du trait des decks : lue toutes les 33 a 50 ms, la crete d'un seul bloc sautillerait, et a l'arret les barres redescendent au lieu
/// de s'eteindre d'un coup. Sans RMS par player, ce sont les barres d'un crete-metre : plus hautes que le RMS des decks pour la meme
/// musique. Sans framework d'interface.
/// </summary>
public sealed partial class AuditionMeterViewModel : ObservableObject
{
    public const double FloorDb = DeckViewModel.LevelFloorDb;
    public const double CeilingDb = 6;
    /// <summary>Retombee des barres (dB par seconde), celle du trait de crete des decks.</summary>
    public const double FallDbPerSecond = 24;

    /// <summary>Crete brute du dernier tic (dBFS) : trait de crete et point de saturation du controle.</summary>
    [ObservableProperty] private double _peakLeftDb = FloorDb;
    [ObservableProperty] private double _peakRightDb = FloorDb;
    /// <summary>Hauteur des barres (dBFS) : crete avec retombee.</summary>
    [ObservableProperty] private double _barLeftDb = FloorDb;
    [ObservableProperty] private double _barRightDb = FloorDb;

    /// <summary>Plus rien a dessiner : un tic sans lecture ne touche plus aux proprietes.</summary>
    public bool IsSilent => PeakLeftDb <= FloorDb && PeakRightDb <= FloorDb && BarLeftDb <= FloorDb && BarRightDb <= FloorDb;

    /// <summary>Un tic : <paramref name="peak"/> lineaire (1 = 0 dBFS), (0, 0) hors lecture ; <paramref name="delta"/> depuis le tic precedent.</summary>
    public void Update((float Left, float Right) peak, TimeSpan delta)
    {
        double fall = FallDbPerSecond * Math.Max(0, delta.TotalSeconds);
        double l = ToDb(peak.Left), r = ToDb(peak.Right);
        PeakLeftDb = l;
        PeakRightDb = r;
        BarLeftDb = Math.Max(l, Math.Max(FloorDb, BarLeftDb - fall));
        BarRightDb = Math.Max(r, Math.Max(FloorDb, BarRightDb - fall));
    }

    /// <summary>Crete lineaire en dBFS, bornee comme sur les decks ; le silence (0, NaN) donne le plancher.</summary>
    public static double ToDb(float linear)
    {
        double db = LevelMeter.Db(linear);
        return double.IsFinite(db) ? Math.Clamp(db, FloorDb, CeilingDb) : FloorDb;
    }
}
