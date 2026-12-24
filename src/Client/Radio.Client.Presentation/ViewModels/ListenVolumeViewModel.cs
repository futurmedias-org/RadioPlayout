using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Un volume d'ecoute sur son curseur : 0 a 100 %, effet immediat sur le casque. Partage par tous les ecrans qui ecoutent sous ce reglage.</summary>
public sealed partial class ListenVolumeViewModel : ObservableObject
{
    private readonly ListenVolumes _volumes;
    private readonly string _what;

    internal ListenVolumeViewModel(ListenVolumes volumes, ListenChannel channel, string what)
    {
        _volumes = volumes;
        Channel = channel;
        _what = what;
    }

    public ListenChannel Channel { get; }

    /// <summary>Position du curseur, en pourcents entiers.</summary>
    public double Percent
    {
        get => _volumes.Percent(Channel);
        set
        {
            if (!double.IsFinite(value) || !_volumes.SetPercent(Channel, (int)Math.Round(value))) return;
            Refresh();
            Changed?.Invoke(this);
        }
    }

    public string PercentText => $"{(int)Percent} %";

    /// <summary>L'echelle du curseur n'est pas lineaire : l'infobulle ecrit les dB ; elle dit aussi ce que ce volume ne touche pas.</summary>
    public string ToolTip => $"Volume d'écoute {_what} : {PercentText} ({DbText}). Glisser ou molette. Agit tout de suite, au casque seulement : ni l'antenne, ni le gain de l'élément.";

    public bool IsMuted => (int)Percent == 0;

    /// <summary>Le haut-parleur dit le niveau : barre, petit, grand.</summary>
    public string IconKey => (int)Percent switch { 0 => "Icon.volume-x", < 50 => "Icon.volume-1", _ => "Icon.volume-2" };

    public string MuteToolTip => IsMuted ? $"Remettre le volume {_what} à {_beforeMute} %" : $"Couper le volume {_what}";

    /// <summary>Le niveau a retrouver au reclic sur le haut-parleur ; 100 % si le volume etait deja coupe a l'ouverture.</summary>
    private int _beforeMute = 100;

    /// <summary>Clic sur le haut-parleur : couper, ou revenir au niveau d'avant. Au casque seulement, comme le curseur.</summary>
    [RelayCommand]
    public void ToggleMute()
    {
        if (IsMuted) { Percent = _beforeMute; return; }
        _beforeMute = (int)Percent;
        Percent = 0;
    }

    public string DbText
    {
        get
        {
            double db = ListenVolumes.ToDb((int)Percent);
            return double.IsNegativeInfinity(db) ? "coupé" : CueEditorViewModel.Decibels(db);
        }
    }

    internal event Action<ListenVolumeViewModel>? Changed;

    internal void Refresh()
    {
        OnPropertyChanged(nameof(Percent));
        OnPropertyChanged(nameof(PercentText));
        OnPropertyChanged(nameof(ToolTip));
        OnPropertyChanged(nameof(IsMuted));
        OnPropertyChanged(nameof(IconKey));
        OnPropertyChanged(nameof(MuteToolTip));
    }
}

/// <summary>
/// Les trois volumes d'ecoute vus des ecrans : lus dans la configuration du poste a l'ouverture, ecrits dans son fichier peu apres le dernier
/// mouvement du curseur (rien a enregistrer a la main, comme un theme garde). Le fichier est relu avant d'ecrire, comme pour la place des
/// fenetres : seules ces cles changent. Sans fichier (ViewModels testes seuls), les volumes vivent en memoire.
/// </summary>
public sealed class ListenVolumesViewModel
{
    /// <summary>Attente apres le dernier mouvement avant d'ecrire le fichier : un glissement ne fait qu'une ecriture.</summary>
    public static readonly TimeSpan SaveDelay = TimeSpan.FromMilliseconds(400);

    private readonly ClientConfig? _config;
    private readonly IUiClock? _clock;
    private TimeSpan _saveIn;
    private bool _pending;

    public ListenVolumesViewModel(ListenVolumes volumes, ClientConfig? config, IUiClock? clock)
    {
        _config = config;
        _clock = clock;
        if (config is not null)
            foreach (var channel in Enum.GetValues<ListenChannel>()) volumes.SetPercent(channel, config.ListenVolume.Of(channel));
        Cue = Attach(new ListenVolumeViewModel(volumes, ListenChannel.Cue, "du cue"));
        Mix = Attach(new ListenVolumeViewModel(volumes, ListenChannel.Mix, "du mix"));
        Pfl = Attach(new ListenVolumeViewModel(volumes, ListenChannel.Pfl, "de la pré-écoute"));
    }

    public ListenVolumeViewModel Cue { get; }
    public ListenVolumeViewModel Mix { get; }
    public ListenVolumeViewModel Pfl { get; }

    private ListenVolumeViewModel Attach(ListenVolumeViewModel vm)
    {
        vm.Changed += OnChanged;
        return vm;
    }

    private void OnChanged(ListenVolumeViewModel vm)
    {
        if (_config is null) return;
        // En memoire tout de suite : tout enregistrement du poste (Parametres, jeton de session) ecrit la bonne valeur.
        _config.ListenVolume.Set(vm.Channel, (int)vm.Percent);
        if (_clock is null) { Save(); return; }
        _saveIn = SaveDelay;
        if (_pending) return;
        _pending = true;
        _clock.Tick += OnTick;
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        _saveIn -= delta;
        if (_saveIn > TimeSpan.Zero) return;
        _clock!.Tick -= OnTick;
        _pending = false;
        Save();
    }

    private void Save()
    {
        if (_config?.StoragePath is not { } path) return;
        try
        {
            var current = ClientConfig.Load(path);
            current.ListenVolume = _config.ListenVolume.Clone();
            current.Save();
        }
        // Fichier verrouille, disque plein : le reglage reste valable pour la session et repartira au prochain enregistrement.
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
    }
}
