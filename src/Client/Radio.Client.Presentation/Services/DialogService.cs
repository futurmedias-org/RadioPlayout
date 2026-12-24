

namespace Radio.Client.Presentation.Services;

/// <summary>Gravite d'une confirmation (regle T7) : elle decide de la couleur du verbe et du choix qui a le focus.</summary>
public enum ConfirmSeverity
{
    /// <summary>Rien n'est perdu (« Enregistrer quand même », « Générer la journée ») : verbe en vert, focus sur le verbe.</summary>
    Normal,
    /// <summary>Quelque chose est perdu (« Supprimer », « Vider la playlist », « Abandonner les modifications ») : verbe en rouge, focus sur le choix sur.</summary>
    Destructive,
}

/// <summary>
/// Une confirmation qui nomme l'action (regle T7) : le titre est la question (« Retirer « Angèle — Bruxelles je t'aime » de la
/// playlist ? »), le detail dit la consequence, le bouton porte le verbe (« Retirer »), le choix sur porte son propre verbe
/// (« Annuler », « Continuer l'édition »).
/// </summary>
public sealed record ConfirmRequest(string Question, string Detail, string Verb, ConfirmSeverity Severity, string SafeChoice = ConfirmRequest.DefaultSafeChoice)
{
    public const string DefaultSafeChoice = "Annuler";
}

/// <summary>Confirmations et selecteurs de fichiers. Non bloquants pour l'antenne : la fenetre principale reste visible derriere.</summary>
public interface IDialogService
{
    /// <summary>
    /// Ancienne confirmation generique (titre = contexte, boutons « Confirmer » / « Annuler », toujours rouge). Gardee le temps que chaque
    /// lot migre ses appels vers <see cref="Confirm(string, string, string, ConfirmSeverity, string)"/>.
    /// </summary>
    bool Confirm(string title, string message);

    /// <summary>
    /// Confirmation qui nomme l'action (regle T7, socle de la refonte 2026-10) : <paramref name="question"/> en titre (« Vider la playlist ? »),
    /// <paramref name="detail"/> dessous (la consequence ; vide = rien), <paramref name="verb"/> sur le bouton (« Vider la playlist »),
    /// rouge seulement si <paramref name="severity"/> est <see cref="ConfirmSeverity.Destructive"/>, focus sur le choix sur
    /// (<paramref name="safeChoice"/>, « Annuler » par defaut). Vrai si l'operateur choisit le verbe.
    /// Membre par defaut : une implementation qui ne la connait pas retombe sur l'ancienne confirmation (question en titre).
    /// </summary>
    bool Confirm(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        => Confirm(question, detail);

    void Info(string title, string message);
    /// <summary>Selecteur de fichier ; null si annule. Filtre au format WinForms/WPF ("Audio|*.wav;*.mp3").</summary>
    string? PickFile(string filter, string? initialDirectory = null);
    /// <summary>Selecteur d'enregistrement ; null si annule.</summary>
    string? SaveFile(string filter, string suggestedName) => null;
    /// <summary>Selecteur de dossier (telechargements groupes) ; null si annule.</summary>
    string? PickFolder(string title, string? initialDirectory = null) => null;

    // ------------------------------------------------------------------ variantes asynchrones (client Avalonia, nouveaux ecrans)

    /// <summary>
    /// Confirmation qui nomme l'action, sans bloquer le thread d'interface : a preferer dans tout nouvel ecran. Par defaut, la variante
    /// synchrone ; le client Avalonia affiche un dialogue dans la fenetre et rend la reponse a sa fermeture.
    /// </summary>
    Task<bool> ConfirmAsync(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        => Task.FromResult(Confirm(question, detail, verb, severity, safeChoice));

    /// <summary>Information sans bloquer le thread d'interface (voir <see cref="ConfirmAsync"/>).</summary>
    Task InfoAsync(string title, string message) { Info(title, message); return Task.CompletedTask; }

    /// <summary>Selecteur de fichier sans bloquer le thread d'interface (client Avalonia) ; par defaut la variante synchrone.</summary>
    Task<string?> PickFileAsync(string filter, string? initialDirectory = null) => Task.FromResult(PickFile(filter, initialDirectory));

    /// <summary>Selecteur d'enregistrement sans bloquer le thread d'interface ; par defaut la variante synchrone.</summary>
    Task<string?> SaveFileAsync(string filter, string suggestedName) => Task.FromResult(SaveFile(filter, suggestedName));

    /// <summary>Selecteur de dossier sans bloquer le thread d'interface (telechargements groupes des piges) ; par defaut la variante synchrone.</summary>
    Task<string?> PickFolderAsync(string title, string? initialDirectory = null) => Task.FromResult(PickFolder(title, initialDirectory));
}

/// <summary>
/// Garde des changements de selection dans les editeurs partages (horloge, sequence, campagne) : la confirmation « Abandonner les
/// modifications ? » repond tout de suite dans l'ancien client Windows (dialogue modal) et plus tard dans le client Avalonia (dialogue dans la
/// fenetre). Reponse immediate : la selection change (ou revient) aussitot, comme avant ; reponse differee : la selection revient d'abord
/// sur l'element en cours, puis passe au nouvel element si l'operateur abandonne ses modifications.
/// </summary>
public static class SelectionGuard
{
    /// <summary>
    /// <paramref name="answer"/> : la confirmation (vrai = abandonner) ; <paramref name="switchTo"/> : passer au nouvel element ;
    /// <paramref name="stay"/> : revenir sur l'element en cours. Rend la tache de la reponse differee (les tests l'attendent).
    /// </summary>
    public static Task Apply(Task<bool> answer, Action switchTo, Action stay)
    {
        if (answer.IsCompleted)
        {
            if (answer.Result) switchTo(); else stay();
            return Task.CompletedTask;
        }
        stay();
        return ContinueAsync(answer, switchTo);
    }

    private static async Task ContinueAsync(Task<bool> answer, Action switchTo)
    {
        if (await answer) switchTo();
    }
}


/// <summary>Pour les tests : reponse fixe, historique des demandes (titres / questions dans <see cref="Asked"/>, confirmations completes dans <see cref="Confirmations"/>).</summary>
public sealed class StubDialogService : IDialogService
{
    public bool Answer { get; set; } = true;
    public string? FileToPick { get; set; }
    public List<string> Asked { get; } = new();
    /// <summary>Confirmations qui nomment l'action, dans l'ordre (question, detail, verbe, gravite, choix sur).</summary>
    public List<ConfirmRequest> Confirmations { get; } = new();
    public bool Confirm(string title, string message) { Asked.Add(title); return Answer; }
    public bool Confirm(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
    {
        Asked.Add(question);
        Confirmations.Add(new ConfirmRequest(question, detail, verb, severity, safeChoice));
        return Answer;
    }
    public void Info(string title, string message) => Asked.Add(title);
    public string? PickFile(string filter, string? initialDirectory = null) { Asked.Add("pick"); return FileToPick; }
    public string? FileToSave;
    public string? SaveFile(string filter, string suggestedName) { Asked.Add("save:" + suggestedName); return FileToSave; }
    public string? FolderToPick;
    public string? PickFolder(string title, string? initialDirectory = null) { Asked.Add("folder:" + (initialDirectory ?? "")); return FolderToPick; }
}
