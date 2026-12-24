using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Domaines modifies ailleurs (contrat 1.14 : administration web, autre poste, ligne de commande, generation automatique), relayes
/// sur le fil de l'interface par la racine de composition depuis le flux de synchronisation du poste. Chaque ecran s'abonne, recharge en silence
/// ce qu'il a deja lu (selection, defilement, noeud courant et filtres gardes), se recharge a sa prochaine ouverture s'il n'est pas affiche, et
/// n'ecrase jamais des modifications non enregistrees (bandeau <see cref="SyncText.ModifiedElsewhere"/>). En demonstration, rien n'est leve.
/// </summary>
public sealed class StationSync
{
    /// <summary>Domaines changes (au moins un), sur le fil de l'interface.</summary>
    public event Action<IReadOnlySet<string>>? Changed;

    /// <summary>Relaie des domaines changes (appele sur le fil de l'interface).</summary>
    public void Notify(IEnumerable<string> domains)
    {
        var set = domains.Where(SyncDomains.IsKnown).ToHashSet(StringComparer.Ordinal);
        if (set.Count > 0) Changed?.Invoke(set);
    }

    // ------------------------------------------------------------------ ce que lit chaque ecran

    /// <summary>Médiathèque (arbre, catégories, recherche), fiche, volet Médiathèque du LOG.</summary>
    public static readonly IReadOnlySet<string> Library = Set(SyncDomains.Categories, SyncDomains.Media);
    /// <summary>Éditeur de cue : les marqueurs de l'element ouvert.</summary>
    public static readonly IReadOnlySet<string> Cues = Set(SyncDomains.Media);

    public static IReadOnlySet<string> Set(params string[] domains) => new HashSet<string>(domains, StringComparer.Ordinal);
}

/// <summary>Textes de la synchronisation, partages par les ecrans.</summary>
public static class SyncText
{
    /// <summary>Bandeau d'un editeur qui garde des modifications non enregistrees quand la meme chose change ailleurs.</summary>
    public const string ModifiedElsewhere = "Modifié ailleurs (administration ou autre poste)";
    /// <summary>Bouton du bandeau.</summary>
    public const string Reload = "Recharger";
    /// <summary>Infobulle du bouton : ce qui sera perdu.</summary>
    public const string ReloadHint = "Relit la version du serveur ; vos modifications non enregistrées seront abandonnées (confirmation)";
}
