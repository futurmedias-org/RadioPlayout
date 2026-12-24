using Radio.Audio;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Vocabulaire de l'interface (regle T1, glossaire docs/ux/vocabulaire.md) : le nom francais, unique, de chaque nature que le code
/// connait sous un nom anglais. Une valeur d'enumeration (« Music », « WasapiShared », « AdBreak ») n'est jamais ecrite a l'ecran :
/// on passe par cette table. Sans dependance a un framework d'interface ; testee par WordingTests (aucun mot de code, aucun doublon).
/// </summary>
public static class Wording
{
    // ------------------------------------------------------------------ natures d'elements (playlist, log, mediatheque)

    /// <summary>Nom d'une nature d'element au singulier : « Musique », « Jingle », « Pub », « Info », « Voice track », « Tapis »…</summary>
    public static string TypeName(ItemType type) => type switch
    {
        ItemType.Music => "Musique",
        ItemType.Jingle => "Jingle",
        ItemType.Ad => "Pub",
        ItemType.News => "Info",
        ItemType.Voicetrack => "Voice track",
        ItemType.Bed => "Tapis",
        ItemType.Hook => "Extraits à venir",
        ItemType.Stream => "Flux",
        ItemType.Command => "Commande",
        _ => "Élément",
    };

    /// <summary>Nom d'une nature au pluriel, pour un filtre ou un compte : « Musique », « Jingles », « Pubs », « Infos », « Voice tracks », « Tapis »…</summary>
    public static string TypePlural(ItemType type) => type switch
    {
        ItemType.Music => "Musique",
        ItemType.Jingle => "Jingles",
        ItemType.Ad => "Pubs",
        ItemType.News => "Infos",
        ItemType.Voicetrack => "Voice tracks",
        ItemType.Bed => "Tapis",
        ItemType.Hook => "Extraits à venir",
        ItemType.Stream => "Flux",
        ItemType.Command => "Commandes",
        _ => "Éléments",
    };

    /// <summary>
    /// Code court de la pastille de type (deux a cinq lettres, en capitales, toujours accompagne de la couleur de la nature) :
    /// MUS, JIN, PUB, INFO, VT, TAPIS, EXTR, FLUX, CMD. Le nom complet (<see cref="TypeName"/>) va dans l'infobulle.
    /// </summary>
    public static string TypeCode(ItemType type) => type switch
    {
        ItemType.Music => "MUS",
        ItemType.Jingle => "JIN",
        ItemType.Ad => "PUB",
        ItemType.News => "INFO",
        ItemType.Voicetrack => "VT",
        ItemType.Bed => "TAPIS",
        ItemType.Hook => "EXTR",
        ItemType.Stream => "FLUX",
        ItemType.Command => "CMD",
        _ => "?",
    };

    /// <summary>Nature d'un element de la mediatheque (contrat serveur) : les identifiants et virgules sonores sont des habillages.</summary>
    public static string KindName(ItemKind kind) => kind switch
    {
        ItemKind.Music => "Musique",
        ItemKind.Jingle => "Jingle",
        ItemKind.Id => "Identifiant",
        ItemKind.Sweeper => "Virgule sonore",
        ItemKind.Ad => "Pub",
        ItemKind.News => "Info",
        ItemKind.Voicetrack => "Voice track",
        ItemKind.Bed => "Tapis",
        ItemKind.Hook => "Extraits à venir",
        ItemKind.Stream => "Flux",
        ItemKind.Command => "Commande",
        _ => "Autre",
    };

    /// <summary>Nature au pluriel (filtres de la mediatheque) : « Musique », « Jingles », « Identifiants », « Virgules sonores », « Pubs »…</summary>
    public static string KindPlural(ItemKind kind) => kind switch
    {
        ItemKind.Music => "Musique",
        ItemKind.Jingle => "Jingles",
        ItemKind.Id => "Identifiants",
        ItemKind.Sweeper => "Virgules sonores",
        ItemKind.Ad => "Pubs",
        ItemKind.News => "Infos",
        ItemKind.Voicetrack => "Voice tracks",
        ItemKind.Bed => "Tapis",
        ItemKind.Hook => "Extraits à venir",
        ItemKind.Stream => "Flux",
        ItemKind.Command => "Commandes",
        _ => "Autres",
    };

    // ------------------------------------------------------------------ natures de creneaux d'horloge

    /// <summary>
    /// Nom d'une nature de creneau d'horloge, sans collision : « Spots (bloc pub) » pour le bloc de spots reserves par les campagnes,
    /// « Écran (liste séparée) » pour un ecran PUB15 / PUB45 recopie dans l'heure, « Extraits à venir » pour le montage des hooks.
    /// </summary>
    public static string SlotKindName(ClockSlotKind kind) => kind switch
    {
        ClockSlotKind.Pick => "Titre tiré",
        ClockSlotKind.Item => "Élément fixe",
        ClockSlotKind.Template => "Bloc de séquence",
        ClockSlotKind.Marker => "Repère horaire",
        ClockSlotKind.Fill => "Remplissage",
        ClockSlotKind.AdBreak => "Spots (bloc pub)",
        ClockSlotKind.AutoHook => "Extraits à venir",
        ClockSlotKind.ListInsert => "Écran (liste séparée)",
        ClockSlotKind.VoiceTrack => "Voice track",
        ClockSlotKind.Condition => "Condition",
        _ => "Créneau",
    };

    /// <summary>Libelle court du bouton « + … » d'ajout de creneau : « Titre », « Fixe », « Séquence », « Repère », « Remplissage », « Spots », « Extraits », « Écran ».</summary>
    public static string SlotKindShort(ClockSlotKind kind) => kind switch
    {
        ClockSlotKind.Pick => "Titre",
        ClockSlotKind.Item => "Fixe",
        ClockSlotKind.Template => "Séquence",
        ClockSlotKind.Marker => "Repère",
        ClockSlotKind.Fill => "Remplissage",
        ClockSlotKind.AdBreak => "Spots",
        ClockSlotKind.AutoHook => "Extraits",
        ClockSlotKind.ListInsert => "Écran",
        ClockSlotKind.VoiceTrack => "Voix",
        ClockSlotKind.Condition => "Condition",
        _ => "Créneau",
    };

    // ------------------------------------------------------------------ technique du poste

    /// <summary>
    /// Pilote audio : « WASAPI partagé », « WASAPI exclusif », « ASIO », « Core Audio », « Aucun (sortie logicielle) » — jamais « WasapiShared »
    /// ni « CoreAudio ».
    /// </summary>
    public static string AudioApiName(AudioApi api) => api switch
    {
        AudioApi.WasapiShared => "WASAPI partagé",
        AudioApi.WasapiExclusive => "WASAPI exclusif",
        AudioApi.Asio => "ASIO",
        AudioApi.CoreAudio => "Core Audio",
        _ => "Aucun (sortie logicielle)",
    };

    /// <summary>Pilote audio depuis la valeur du fichier de reglages (« WasapiShared »…) ; une valeur inconnue est rendue telle quelle.</summary>
    public static string AudioApiName(string? configValue)
        => Enum.TryParse<AudioApi>(configValue, ignoreCase: true, out var api) ? AudioApiName(api) : configValue ?? "";

    /// <summary>Mode d'antenne (etat, en capitales : c'est un mode, regle T12) : AUTO, ASSIST, LIVE.</summary>
    public static string ModeName(PlayoutMode mode) => mode switch
    {
        PlayoutMode.Auto => "AUTO",
        PlayoutMode.Assist => "ASSIST",
        PlayoutMode.Live => "LIVE",
        _ => "?",
    };

    // ------------------------------------------------------------------ mots interdits

    /// <summary>Un terme du code qui ne doit pas apparaitre a l'ecran, et ce qu'on ecrit a la place.</summary>
    public sealed record BannedTerm(string Term, string UseInstead);

    /// <summary>
    /// Termes du code a ne jamais ecrire a l'ecran (glossaire docs/ux/vocabulaire.md, section « À bannir ») : valeurs d'enumeration, noms
    /// de touches WPF, noms de fichiers, numeros de documents, jargon interne. Le terme est cherche en mot entier, casse comprise
    /// (<see cref="FindBanned"/>) : « Espace » ne declenche pas « Space ». Sert aux tests du socle et aux revues des lots.
    /// </summary>
    public static readonly IReadOnlyList<BannedTerm> BannedOnScreen = new BannedTerm[]
    {
        new("Music", "Musique"),
        new("Bed", "Tapis"),
        new("BED", "TAPIS"),
        new("Hook", "Extrait"),
        new("HOOKS", "Extraits à venir"),
        new("Voicetrack", "Voice track"),
        new("Sweepers", "Virgules sonores"),
        new("Beds", "Tapis"),
        new("WasapiShared", "WASAPI partagé"),
        new("WasapiExclusive", "WASAPI exclusif"),
        new("CoreAudio", "Core Audio"),
        new("Ctrl+D1", Shortcuts.ShortcutCatalog.Display("Ctrl+D1")),
        new("Ctrl+Return", Shortcuts.ShortcutCatalog.Display("Ctrl+Return")),
        new("Return", Shortcuts.ShortcutCatalog.Display("Return")),
        new("Space", "Espace"),
        new("Delete", Shortcuts.ShortcutCatalog.Display("Delete")),
        new("Escape", Shortcuts.ShortcutCatalog.Display("Escape")),
        new("Ctrl+Up", Shortcuts.ShortcutCatalog.Display("Ctrl+Up")),
        new("Ctrl+Down", Shortcuts.ShortcutCatalog.Display("Ctrl+Down")),
        new("OemComma", ","),
        new("client.json", "les réglages de ce poste"),
        new("contrat 1.5", "(rien : la version du poste suffit)"),
        new("contrat 1.6", "(rien : la version du poste suffit)"),
        new("contrat 1.7", "(rien : la version du poste suffit)"),
        new("overlay", "voix posée (« Voice track pendant… »)"),
        new("ducking", "baisse sous la voix"),
        new("GRAINE", "numéro de tirage (sous « Avancé »)"),
        new("graine", "numéro de tirage (sous « Avancé »)"),
        new("liste de log", "liste"),
        new("Skin", "Thème"),
        new("skin", "thème"),
        new("aircheck", "pige"),
        new("logger", "piges"),
        new("LOUDNESS", "Sonie"),
        new("loudness", "sonie"),
    };

    /// <summary>Termes interdits presents dans un texte d'ecran (mot entier, casse comprise ; « ADR-0027 » et « v1 » aussi).</summary>
    public static IReadOnlyList<BannedTerm> FindBanned(string? text)
    {
        if (string.IsNullOrEmpty(text)) return Array.Empty<BannedTerm>();
        var found = BannedOnScreen.Where(b => System.Text.RegularExpressions.Regex.IsMatch(text, $@"(?<![\p{{L}}\p{{N}}]){System.Text.RegularExpressions.Regex.Escape(b.Term)}(?![\p{{L}}\p{{N}}])")).ToList();
        if (System.Text.RegularExpressions.Regex.IsMatch(text, @"\bADR-?\d{4}\b")) found.Add(new BannedTerm("ADR-nnnn", "(rien : jamais de référence de document à l'écran)"));
        if (System.Text.RegularExpressions.Regex.IsMatch(text, @"(?<![\p{L}\p{N}.])v\d+(?![\p{L}\p{N}.])")) found.Add(new BannedTerm("vN", "« modifiée par … le … »"));
        return found;
    }
}
