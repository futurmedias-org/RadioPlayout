namespace Radio.Client.Presentation.Services;

/// <summary>Etape du cycle de mise a jour du poste (ADR-0037).</summary>
public enum UpdateStage
{
    Idle,
    Checking,
    UpToDate,
    /// <summary>Une version plus recente est dans le flux ; le telechargement va demarrer.</summary>
    Available,
    Downloading,
    /// <summary>Paquet telecharge et verifie : reste a l'appliquer (au redemarrage choisi, ou a la sortie du poste).</summary>
    Downloaded,
    Failed,
}

/// <summary>Ce que le poste doit faire maintenant, decide par <see cref="UpdatePolicy"/> a partir de la situation.</summary>
public enum UpdateAction
{
    /// <summary>Rien a faire : a jour, verification en cours, ou rien de nouveau.</summary>
    None,
    /// <summary>Lancement hors installateur (bin\, zip portable) : aucune verification ; le dire dans Parametres seulement.</summary>
    ReportNotInstalled,
    /// <summary>Aucune adresse de flux : serveur non configure et adresse explicite vide ; le dire dans Parametres seulement.</summary>
    ReportNoFeed,
    /// <summary>Une version plus recente existe : la telecharger tout de suite (avec progression sur l'ecran de connexion, en silence sinon).</summary>
    Download,
    /// <summary>Telechargee alors qu'aucune antenne n'est ouverte : proposer « Redemarrer pour mettre a jour » et « Plus tard ».</summary>
    OfferRestart,
    /// <summary>Telechargee pendant qu'une antenne est ouverte, ou remise a plus tard : puce discrete, appliquee a la sortie, jamais de relance automatique.</summary>
    ApplyAtExit,
    /// <summary>Echec (reseau, flux absent) : journal et Parametres seulement, jamais bloquant.</summary>
    LogError,
}

/// <summary>Situation observee par le service, sans dependance a Velopack ni au framework d'interface.</summary>
public sealed record UpdateSituation(bool IsInstalled, bool HasFeed, UpdateStage Stage, bool AntennaOpen, bool Postponed);

/// <summary>
/// Regles de mise a jour du poste (ADR-0037), pures et testables : quand verifier, quoi faire d'une version telechargee selon
/// qu'une antenne est ouverte ou que l'operateur a remis a plus tard, et les libelles affiches. Une antenne ouverte ne redemarre
/// jamais toute seule : le paquet attend la sortie du poste.
/// </summary>
public static class UpdatePolicy
{
    /// <summary>Periode des verifications en session ; la premiere a lieu au lancement, sur l'ecran de connexion.</summary>
    public static readonly TimeSpan CheckInterval = TimeSpan.FromHours(6);

    public static UpdateAction Decide(UpdateSituation s)
    {
        if (!s.IsInstalled) return UpdateAction.ReportNotInstalled;
        if (!s.HasFeed) return UpdateAction.ReportNoFeed;
        return s.Stage switch
        {
            UpdateStage.Failed => UpdateAction.LogError,
            UpdateStage.Available => UpdateAction.Download,
            UpdateStage.Downloaded => s.AntennaOpen || s.Postponed ? UpdateAction.ApplyAtExit : UpdateAction.OfferRestart,
            _ => UpdateAction.None,
        };
    }

    /// <summary>Une verification periodique est due si aucune n'a eu lieu, ou si la derniere date d'au moins <paramref name="interval"/> (6 h par defaut).</summary>
    public static bool IsCheckDue(DateTimeOffset? lastCheck, DateTimeOffset now, TimeSpan? interval = null)
        => lastCheck is null || now - lastCheck.Value >= (interval ?? CheckInterval);

    /// <summary>Ligne de l'ecran de connexion : « Mise à jour 0.2.1 → 0.2.2 disponible : téléchargement… 43 % », puis « … téléchargée. »</summary>
    public static string StatusLine(UpdateStage stage, string current, string? available, int progress, string? error) => stage switch
    {
        UpdateStage.Checking => "Recherche de mise à jour…",
        UpdateStage.Available => $"Mise à jour {current} → {available} disponible : téléchargement…",
        UpdateStage.Downloading => $"Mise à jour {current} → {available} disponible : téléchargement… {progress} %",
        UpdateStage.Downloaded => $"Mise à jour {current} → {available} téléchargée.",
        UpdateStage.UpToDate => $"Poste à jour ({current}).",
        UpdateStage.Failed => "Vérification des mises à jour impossible : " + error,
        _ => "",
    };
}
