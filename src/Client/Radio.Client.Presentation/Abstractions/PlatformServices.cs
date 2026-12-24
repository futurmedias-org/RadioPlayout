namespace Radio.Client.Presentation.Abstractions;

/// <summary>
/// Thread d'interface vu des ViewModels : un ViewModel ne connait ni le Dispatcher WPF ni celui d'Avalonia. Les evenements du moteur, du
/// reseau ou de la console reviennent par <see cref="Post"/> ; <see cref="CheckAccess"/> evite un aller-retour quand on y est deja.
/// </summary>
public interface IUiDispatcher
{
    bool CheckAccess();
    void Post(Action action);
}

/// <summary>Dispatcher immediat : tests de ViewModels et outils sans interface (tout s'execute sur l'appelant).</summary>
public sealed class ImmediateUiDispatcher : IUiDispatcher
{
    public bool CheckAccess() => true;
    public void Post(Action action) => action();
}

/// <summary>Presse-papiers du poste (texte seul : un mot de passe genere, un chemin, un releve de trames).</summary>
public interface IClipboardService
{
    Task SetTextAsync(string text);
}

/// <summary>Ouverture d'une adresse dans le navigateur du poste (Administration : {API}/admin/). Faux si rien n'a pu etre ouvert.</summary>
public interface IBrowserLauncher
{
    bool Open(Uri uri);
}

/// <summary>
/// Ouverture d'un dossier du poste dans le gestionnaire de fichiers du systeme (telechargements des piges, captures de la console, dossier des
/// reglages, licences). Faux si le dossier n'existe pas ou n'a pas pu etre ouvert. Le client fournit l'implementation (Avalonia : lanceur
/// du systeme, sans rien de propre a Windows).
/// </summary>
public interface IFolderLauncher
{
    bool OpenFolder(string path);
}

/// <summary>
/// Minuteries d'interface (rappels sur le thread d'interface). Les compteurs d'antenne n'en creent jamais : ils suivent l'horloge unique
/// <see cref="Services.IUiClock"/> (25 Hz). Une minuterie sert aux temporisations ponctuelles (disparition d'un bandeau, relance differee).
/// </summary>
public interface IUiTimerFactory
{
    /// <summary>Appelle <paramref name="tick"/> toutes les <paramref name="interval"/> jusqu'a Dispose ; <paramref name="once"/> : une seule fois.</summary>
    IDisposable Start(TimeSpan interval, Action tick, bool once = false);
}

/// <summary>Selecteurs de fichiers asynchrones (le client Avalonia passe par StorageProvider) : null si l'operateur annule.</summary>
public interface IFilePickerService
{
    /// <summary>Un fichier a ouvrir ; <paramref name="patterns"/> : motifs (« *.wav », « *.mp3 »), vide = tous.</summary>
    Task<string?> PickFileAsync(string title, IReadOnlyList<string> patterns, string? initialDirectory = null);
    /// <summary>Plusieurs fichiers a ouvrir (ajout a la mediatheque) ; null si l'operateur annule. Par defaut : un seul fichier.</summary>
    async Task<IReadOnlyList<string>?> PickFilesAsync(string title, IReadOnlyList<string> patterns)
        => await PickFileAsync(title, patterns) is { } one ? new[] { one } : null;
    /// <summary>Un fichier a enregistrer, nom propose.</summary>
    Task<string?> SaveFileAsync(string title, string suggestedName, IReadOnlyList<string> patterns);
    /// <summary>Un dossier (telechargements groupes).</summary>
    Task<string?> PickFolderAsync(string title, string? initialDirectory = null);
}
