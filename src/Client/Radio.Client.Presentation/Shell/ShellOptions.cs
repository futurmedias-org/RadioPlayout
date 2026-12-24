using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Settings;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Services de plateforme donnes aux ecrans par la racine de composition : dialogues (variantes synchrones des ViewModels historiques
/// comprises), selecteurs de fichiers, presse-papiers, dossier des preferences du poste (null = dossier RadioPlayout de l'utilisateur).
/// Lot 4 : ouverture de dossiers, configuration du poste (client.json), peripheriques et sorties audio, console de studio, animations.
/// </summary>
public sealed record ShellOptions(IDialogService? Dialogs = null, IFilePickerService? Files = null, IClipboardService? Clipboard = null, string? DataDir = null)
{
    /// <summary>Ouverture d'un dossier dans le gestionnaire de fichiers du systeme (piges, captures, reglages, licences).</summary>
    public IFolderLauncher? Folders { get; init; }
    /// <summary>Configuration du poste (client.json du dossier des reglages) ; null = celle du dossier <see cref="DataDir"/>.</summary>
    public ClientConfig? Config { get; init; }
    /// <summary>Peripheriques audio du poste (Parametres › Sorties audio, Micro) ; null = aucun (seulement « par défaut »).</summary>
    public IAudioDeviceCatalog? Devices { get; init; }
    /// <summary>Sorties du moteur audio (reouverture a chaud, bip de test) ; null = au prochain lancement.</summary>
    public IPosteAudioOutputs? AudioOutputs { get; init; }
    /// <summary>Console de studio (DHD) du poste ; null = connexion et test indisponibles (les regles s'editent quand meme).</summary>
    public ConsoleService? Console { get; init; }
    /// <summary>Le systeme demande de reduire les animations (Apparence et accessibilite).</summary>
    public Func<bool>? SystemReducesMotion { get; init; }
    /// <summary>Applique la preference « toujours réduire les animations » a l'interface.</summary>
    public Action<bool>? ApplyMotion { get; init; }
    /// <summary>Applique une palette complete (toutes les cles du manifeste, ADR-0050) a l'interface, a chaud ; null = rien a l'ecran (tests de ViewModel).</summary>
    public Action<IReadOnlyDictionary<string, string>>? ApplyTheme { get; init; }
    /// <summary>Journal du poste (actions de la console de studio).</summary>
    public Action<string>? Log { get; init; }
    /// <summary>Heure UTC (dates enregistrees, reprises de connexion) ; null = l'horloge du systeme.</summary>
    public Func<DateTime>? UtcNow { get; init; }
    /// <summary>Mise a jour du poste (Parametres › Mises à jour) ; null = indisponible (tests, demonstration sans installateur).</summary>
    public Services.AppUpdateService? Updates { get; init; }
    /// <summary>Changer d'antenne depuis la barre de titre ; null = aucun choix (demonstration, tests).</summary>
    public AntennaSwitchOptions? Antenna { get; init; }
}

/// <summary>
/// Dialogues sur l'hote de la coquille quand la racine de composition n'en fournit pas : les variantes asynchrones s'affichent dans la
/// fenetre ; une variante synchrone ne peut pas attendre sans boucle de messages et rend le choix sur (rien de destructif ne part).
/// </summary>
public sealed class HostDialogService : IDialogService
{
    private readonly DialogHostViewModel _host;
    public HostDialogService(DialogHostViewModel host) => _host = host;
    public bool Confirm(string title, string message) => false;
    public bool Confirm(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice) => false;
    public void Info(string title, string message) => _ = _host.InfoAsync(title, message);
    public string? PickFile(string filter, string? initialDirectory = null) => null;
    public Task<bool> ConfirmAsync(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        => _host.ConfirmAsync(new ConfirmRequest(question, detail, verb, severity, safeChoice));
    public Task InfoAsync(string title, string message) => _host.InfoAsync(title, message);
}
