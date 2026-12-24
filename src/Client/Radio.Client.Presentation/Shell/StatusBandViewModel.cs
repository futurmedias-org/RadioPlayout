using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Shell;

/// <summary>Une puce de la bande d'etat : libelle ecrit (jamais la couleur seule), gravite, icone, detail en infobulle.</summary>
public sealed record StatusChip(string Key, string Label, Severity Severity, string IconKey, string Detail);

/// <summary>
/// Bande d'etat technique en bas de la coquille : serveur, base, encodeurs (OK, BLOQUÉ, COUPÉ), piges (logger), console, traitement
/// Stereo Tool (TRAITÉ, BYPASS, SECOURS BRUT, DÉMARRAGE), mise a jour prete. Tout vient de <see cref="MainViewModel"/> (etat pousse par la
/// liaison serveur ou la demonstration) et de <see cref="EncoderStatusViewModel"/> : memes libelles que l'ancien client Windows. Les puces en
/// ordre restent discretes (neutres), une panne passe en ambre ou en rouge-rose ; <see cref="AlertCount"/> resume.
/// </summary>
public sealed partial class StatusBandViewModel : ObservableObject
{
    private readonly MainViewModel _main;
    private readonly bool _isDemo;

    public StatusBandViewModel(MainViewModel main, bool isDemo)
    {
        _main = main;
        _isDemo = isDemo;
        main.PropertyChanged += OnMainChanged;
        main.Encoders.CollectionChanged += (_, e) =>
        {
            if (e.NewItems is not null) foreach (EncoderStatusViewModel enc in e.NewItems) enc.PropertyChanged += OnEncoderChanged;
            if (e.OldItems is not null) foreach (EncoderStatusViewModel enc in e.OldItems) enc.PropertyChanged -= OnEncoderChanged;
            Rebuild();
        };
        foreach (var enc in main.Encoders) enc.PropertyChanged += OnEncoderChanged;
        Rebuild();
    }

    public ObservableCollection<StatusChip> Chips { get; } = new();

    /// <summary>Nombre de puces en alerte (ambre ou rouge-rose) : resume a gauche de la bande.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText), nameof(SummarySeverity))] private int _alertCount;

    public string SummaryText => AlertCount switch
    {
        0 => "TECHNIQUE OK",
        1 => "1 ALERTE TECHNIQUE",
        _ => $"{AlertCount} ALERTES TECHNIQUES",
    };

    public Severity SummarySeverity => Chips.Any(c => c.Severity == Severity.Error) ? Severity.Error : AlertCount > 0 ? Severity.Warning : Severity.Ok;

    /// <summary>Detail de tous les etats, une ligne chacun (infobulle du resume) : celui de l'ancien client Windows.</summary>
    public string TechnicalDetail => _main.TechnicalDetail;

    private static readonly HashSet<string> Watched = new()
    {
        nameof(MainViewModel.ServerLabel), nameof(MainViewModel.IsServerChipAlert), nameof(MainViewModel.DatabaseConnected), nameof(MainViewModel.LoggerAlert),
        nameof(MainViewModel.ProcessingState), nameof(MainViewModel.ProcessingDetail), nameof(MainViewModel.ConsoleLabel), nameof(MainViewModel.ConsoleConnected),
        nameof(MainViewModel.ConsoleTooltip), nameof(MainViewModel.ReadyUpdateVersion), nameof(MainViewModel.IsSessionExpired), nameof(MainViewModel.ServerEncrypted),
        nameof(MainViewModel.AirHostingState), nameof(MainViewModel.AirHostingReason),
    };

    private void OnMainChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is { } p && Watched.Contains(p)) Rebuild();
    }

    private void OnEncoderChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(EncoderStatusViewModel.IsConnected) or nameof(EncoderStatusViewModel.IsStalled) or nameof(EncoderStatusViewModel.Listeners)) Rebuild();
    }

    /// <summary>Recalcule les puces (quelques puces : reconstruire est plus simple et plus sur que de patcher).</summary>
    public void Rebuild()
    {
        var chips = new List<StatusChip>();
        // Antenne absente du serveur (contrat 1.15) : le serveur repond, c'est un etat de la station (« ANTENNE ARRÊTÉE », raison en infobulle),
        // jamais « SERVEUR PERDU » ; la vraie perte du serveur (et la session expiree) garde sa puce.
        bool notHosted = !_isDemo && _main.IsAirNotHosted && _main.ServerConnected && !_main.IsSessionExpired;
        if (_isDemo)
            chips.Add(new StatusChip("server", "SERVEUR : AUCUN", Severity.Info, "Icon.server", "Mode démonstration : aucun serveur n'est relié, l'antenne est simulée sur ce poste."));
        else if (notHosted)
            chips.Add(new StatusChip("server", _main.ServerLabel, Radio.Client.Presentation.Services.StationHostingText.SeverityOf(_main.AirHostingState) is Severity.Error ? Severity.Error : Severity.Warning,
                Radio.Client.Presentation.Services.StationHostingText.IconOf(_main.AirHostingState), _main.AirHostingDetail));
        else
            chips.Add(new StatusChip("server", _main.ServerLabel, _main.IsServerChipAlert ? Severity.Warning : _main.ServerEncrypted == false ? Severity.Warning : Severity.Ok,
                _main.IsServerChipAlert ? "Icon.cloud-off" : "Icon.server", _main.IsSessionExpired ? _main.SessionExpiredDetail : "Liaison au serveur d'antenne"));

        chips.Add(new StatusChip("base", _main.DatabaseLabel, _main.DatabaseConnected ? Severity.Ok : Severity.Error, "Icon.database",
            _main.DatabaseConnected ? "Base de données du serveur : OK" : "Base de données perdue : l'antenne continue sur la playlist chargée"));

        if (notHosted)
        {
            // Sans antenne, ni encodeur, ni piges, ni traitement ne tournent sur le serveur : rien d'autre a ecrire.
            Publish(chips);
            return;
        }

        foreach (var enc in _main.Encoders)
        {
            var sev = enc.IsConnected ? Severity.Ok : enc.IsStalled ? Severity.Warning : Severity.Error;
            string listeners = enc.IsConnected ? $" · {enc.Listeners} auditeur{(enc.Listeners > 1 ? "s" : "")}" : "";
            chips.Add(new StatusChip("enc:" + enc.Name, $"{enc.Name.ToUpperInvariant()} {enc.StateLabel}", sev, "Icon.radio",
                $"{enc.Name} ({enc.Format}) : {enc.StateLabel}{listeners}"));
        }

        chips.Add(_main.LoggerAlert is { } logger
            ? new StatusChip("logger", "PIGES COUPÉES", Severity.Warning, "Icon.archive", "Piges (logger d'antenne) : " + logger)
            : new StatusChip("logger", "PIGES OK", Severity.Ok, "Icon.archive", _isDemo ? "Piges : pas d'enregistrement en démonstration" : "Piges : l'heure en cours s'enregistre"));

        if (_main.HasConsole)
            chips.Add(new StatusChip("console", _main.ConsoleLabel!, _main.ConsoleConnected ? Severity.Ok : Severity.Warning, "Icon.sliders-horizontal", _main.ConsoleTooltip));

        if (_main.ProcessingState != ProcessingState.Off)
        {
            var sev = _main.ProcessingState switch
            {
                ProcessingState.Processed => Severity.Ok,
                ProcessingState.Failsafe => Severity.Error,
                _ => Severity.Warning,
            };
            string label = _main.ProcessingState == ProcessingState.Processed ? "STEREO TOOL TRAITÉ" : "STEREO TOOL " + _main.ProcessingLabel.Replace("TRAITEMENT : ", "");
            chips.Add(new StatusChip("processing", label, sev, "Icon.audio-lines",
                "Traitement Stereo Tool : " + (string.IsNullOrWhiteSpace(_main.ProcessingDetail) ? _main.ProcessingLabel : _main.ProcessingDetail)));
        }

        Publish(chips);
    }

    private void Publish(List<StatusChip> chips)
    {
        if (_main.IsUpdateReady)
            chips.Add(new StatusChip("update", "MISE À JOUR PRÊTE", Severity.Info, "Icon.refresh-cw", _main.UpdateReadyTooltip));

        Chips.Clear();
        foreach (var c in chips) Chips.Add(c);
        AlertCount = chips.Count(c => c.Severity is Severity.Warning or Severity.Error);
        OnPropertyChanged(nameof(SummarySeverity));
        OnPropertyChanged(nameof(TechnicalDetail));
    }
}
