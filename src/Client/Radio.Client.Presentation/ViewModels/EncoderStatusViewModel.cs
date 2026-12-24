using CommunityToolkit.Mvvm.ComponentModel;

namespace Radio.Client.Presentation.ViewModels;

public sealed partial class EncoderStatusViewModel : ObservableObject
{
    public EncoderStatusViewModel(string name, string format)
    {
        Name = name;
        Format = format;
    }

    public string Name { get; }
    public string Format { get; }

    /// <summary>Connecte et le flux avance : un flux connecte mais BLOQUÉ (contrat 1.8, stalledSeconds) n'est pas « connecte » pour la bande d'etat.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(StateLabel))]
    private bool _isConnected;

    /// <summary>Le serveur voit le flux bloque (aucun octet envoye depuis quelques secondes) : la puce ecrit BLOQUÉ au lieu de COUPÉ.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(StateLabel))]
    private bool _isStalled;

    [ObservableProperty]
    private int _listeners;

    public string StateLabel => IsConnected ? "OK" : IsStalled ? "BLOQUÉ" : "COUPÉ";
}
