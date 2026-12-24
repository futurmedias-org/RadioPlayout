namespace Radio.Contracts;

/// <summary>Qui decide de la couleur d'un jeton (ADR-0050).</summary>
public enum ThemeTokenKind
{
    /// <summary>Choisie par qui compose le theme.</summary>
    Proposed,
    /// <summary>Calculee a partir d'autres jetons : qui compose le theme n'a pas a s'en soucier.</summary>
    Derived,
    /// <summary>Jamais changee : le sens des couleurs d'antenne et des natures d'elements ne depend d'aucun theme.</summary>
    Fixed,
}

/// <summary>
/// Calcul d'un jeton <see cref="ThemeTokenKind.Derived"/> : la couleur de <see cref="Source"/>, melangee a <see cref="Towards"/> (une cle ou une
/// couleur « #RRGGBB ») a raison de <see cref="Amount"/> (0 = la source, 1 = la cible), puis avec l'opacite <see cref="Alpha"/> si elle est donnee.
/// </summary>
public sealed record ThemeDerivation(string Source, string? Towards = null, double Amount = 0, byte? Alpha = null);

/// <summary>Un element du theme : cle de la ressource dans le poste, role en quelques mots, valeur d'origine « #AARRGGBB », groupe, nature.</summary>
public sealed record ThemeToken(string Key, string Role, string Origin, string Group, ThemeTokenKind Kind, ThemeDerivation? Derivation = null);

/// <summary>Contraste minimal exige entre un texte (ou un trait) et son fond ; les deux couleurs sont opaques.</summary>
public sealed record ThemeContrastRule(string Foreground, string Background, double Minimum);

/// <summary>
/// Le fichier unique qui decrit tous les elements du theme du poste (ADR-0050) : qui compose un theme choisit les valeurs de la partie
/// <see cref="Proposed"/>, le reste se calcule. Un test du poste (ThemeManifestTests) verifie que la
/// liste correspond, cle pour cle et valeur pour valeur, aux pinceaux de Design/Tokens.axaml et Design/FluentOverrides.axaml : elle ne peut pas
/// deriver. Ajouter un pinceau au poste sans l'ajouter ici fait echouer ce test.
/// <para>
/// Sens des couleurs d'antenne : ON AIR, PRET, AVERTISSEMENT, ERREUR, les modes (AUTO, ASSIST, LIVE), les natures d'elements, les vumetres et les
/// repaires des formes d'onde sont <see cref="ThemeTokenKind.Fixed"/> : aucun theme ne les change, et les fonds s'assombrissent s'il le faut
/// pour qu'ils restent lisibles (<see cref="ThemeGuard"/>).
/// </para>
/// </summary>
public static class ThemeManifest
{
    public const string GroupSurfaces = "surfaces";
    public const string GroupText = "texte";
    public const string GroupAccent = "accent";
    public const string GroupAir = "antenne";
    public const string GroupModes = "modes";
    public const string GroupTypes = "natures";
    public const string GroupMeters = "vumetres et formes d'onde";
    public const string GroupControls = "controles standard";

    private static ThemeToken P(string key, string role, string origin, string group) => new(key, role, origin, group, ThemeTokenKind.Proposed);
    private static ThemeToken F(string key, string role, string origin, string group) => new(key, role, origin, group, ThemeTokenKind.Fixed);
    private static ThemeToken Same(string key, string role, string origin, string group, string source)
        => new(key, role, origin, group, ThemeTokenKind.Derived, new ThemeDerivation(source));
    private static ThemeToken Mix(string key, string role, string origin, string group, string source, string towards, double amount)
        => new(key, role, origin, group, ThemeTokenKind.Derived, new ThemeDerivation(source, towards, amount));
    private static ThemeToken Alpha(string key, string role, string origin, string group, string source, byte alpha)
        => new(key, role, origin, group, ThemeTokenKind.Derived, new ThemeDerivation(source, Alpha: alpha));

    /// <summary>Les pinceaux de Design/Tokens.axaml, dans l'ordre du fichier.</summary>
    public static readonly IReadOnlyList<ThemeToken> DesignTokens = new[]
    {
        P("Brush.Bg", "fond de la fenêtre, le plus foncé", "#FF0A0C0F", GroupSurfaces),
        P("Brush.Layer1", "panneaux", "#FF11141A", GroupSurfaces),
        P("Brush.Layer2", "cartes, zones en creux", "#FF171B22", GroupSurfaces),
        P("Brush.Layer3", "boutons, champs de saisie", "#FF1E232B", GroupSurfaces),
        P("Brush.Layer4", "bouton survolé, infobulles", "#FF272D37", GroupSurfaces),
        P("Brush.Layer5", "bouton pressé", "#FF313845", GroupSurfaces),
        P("Brush.Hairline", "filets discrets", "#FF20252E", GroupSurfaces),
        P("Brush.Hairline.Strong", "bords, séparations nettes", "#FF2D3440", GroupSurfaces),
        F("Brush.Highlight", "reflet du haut d'une carte", "#0FFFFFFF", GroupSurfaces),
        F("Brush.Scrim", "voile sous un dialogue", "#B3050608", GroupSurfaces),

        P("Brush.Text.Primary", "texte courant, titres", "#FFEDF0F5", GroupText),
        P("Brush.Text.Secondary", "texte secondaire", "#FFA7B0BE", GroupText),
        P("Brush.Text.Muted", "légendes, libellés discrets", "#FF808A99", GroupText),
        P("Brush.Text.Disabled", "texte désactivé", "#FF4E5664", GroupText),
        Same("Brush.Text.Inverse", "texte sombre sur un aplat clair", "#FF0A0C0F", GroupText, "Brush.Bg"),

        F("Brush.OnAir", "ON AIR : trait et texte", "#FFFF4A4A", GroupAir),
        F("Brush.OnAir.Fill", "ON AIR : aplat", "#FFD41F2B", GroupAir),
        F("Brush.OnAir.OnFill", "ON AIR : texte sur l'aplat", "#FFFFFFFF", GroupAir),
        F("Brush.OnAir.Soft", "ON AIR : fond teinté", "#29FF3E3E", GroupAir),
        F("Brush.Ready", "PRÊT : trait et texte", "#FF34D27B", GroupAir),
        F("Brush.Ready.Fill", "PRÊT : aplat", "#FF1FA65E", GroupAir),
        F("Brush.Ready.OnFill", "PRÊT : texte sur l'aplat", "#FF03140A", GroupAir),
        F("Brush.Ready.Soft", "PRÊT : fond teinté", "#2434D27B", GroupAir),

        P("Brush.Cue", "accent : traits et texte (aussi la pré-écoute)", "#FF4D9BFF", GroupAccent),
        P("Brush.Cue.Fill", "accent : aplat des boutons principaux, texte blanc dessus", "#FF2468D1", GroupAccent),
        F("Brush.Cue.OnFill", "texte sur l'aplat de l'accent", "#FFFFFFFF", GroupAccent),
        Alpha("Brush.Cue.Soft", "accent : fond teinté", "#244D9BFF", GroupAccent, "Brush.Cue", 0x24),
        Alpha("Brush.Cue.Line", "accent : bord d'un fond teinté", "#594D9BFF", GroupAccent, "Brush.Cue", 0x59),
        Mix("Brush.Cue.Fill.Border", "bouton principal : bord", "#FF3A7BE0", GroupAccent, "Brush.Cue.Fill", "Brush.Cue", 0.25),
        Mix("Brush.Cue.Fill.Hover", "bouton principal survolé", "#FF2E76E0", GroupAccent, "Brush.Cue.Fill", "Brush.Cue", 0.12),
        Same("Brush.Cue.Fill.HoverBorder", "bouton principal survolé : bord", "#FF5A9BFF", GroupAccent, "Brush.Cue"),
        Mix("Brush.Cue.Fill.Pressed", "bouton principal pressé", "#FF1F5CBA", GroupAccent, "Brush.Cue.Fill", "Brush.Bg", 0.2),

        F("Brush.Warning", "AVERTISSEMENT : trait et texte", "#FFFFB224", GroupAir),
        F("Brush.Warning.Fill", "AVERTISSEMENT : aplat", "#FFFFB224", GroupAir),
        F("Brush.Warning.OnFill", "AVERTISSEMENT : texte sur l'aplat", "#FF1A1100", GroupAir),
        F("Brush.Warning.Soft", "AVERTISSEMENT : fond teinté", "#24FFB224", GroupAir),
        F("Brush.Error", "ERREUR : trait et texte", "#FFFF5C8A", GroupAir),
        F("Brush.Error.Fill", "ERREUR : aplat", "#FFD6295E", GroupAir),
        F("Brush.Error.OnFill", "ERREUR : texte sur l'aplat", "#FFFFFFFF", GroupAir),
        F("Brush.Error.Soft", "ERREUR : fond teinté", "#26FF5C8A", GroupAir),

        P("Brush.Info", "information : trait et texte", "#FF8FB8FF", GroupAccent),
        Alpha("Brush.Info.Soft", "information : fond teinté", "#1F8FB8FF", GroupAccent, "Brush.Info", 0x1F),
        Alpha("Brush.Info.Line", "information : bord d'un fond teinté", "#3D8FB8FF", GroupAccent, "Brush.Info", 0x3D),

        F("Brush.Mode.Auto", "mode AUTO : aplat", "#FF22C7E8", GroupModes),
        F("Brush.Mode.Auto.OnFill", "mode AUTO : texte sur l'aplat", "#FF03161B", GroupModes),
        F("Brush.Mode.Auto.Soft", "mode AUTO : fond teinté", "#2422C7E8", GroupModes),
        F("Brush.Mode.Assist", "mode ASSIST : aplat", "#FFA98BFF", GroupModes),
        F("Brush.Mode.Assist.OnFill", "mode ASSIST : texte sur l'aplat", "#FF120A26", GroupModes),
        F("Brush.Mode.Assist.Soft", "mode ASSIST : fond teinté", "#24A98BFF", GroupModes),
        F("Brush.Mode.Live", "mode LIVE : aplat", "#FFFF8A3D", GroupModes),
        F("Brush.Mode.Live.OnFill", "mode LIVE : texte sur l'aplat", "#FF1F0E02", GroupModes),
        F("Brush.Mode.Live.Soft", "mode LIVE : fond teinté", "#24FF8A3D", GroupModes),

        P("Brush.Focus", "anneau du focus clavier", "#FF9CC2FF", GroupAccent),
        P("Brush.Selection", "ligne sélectionnée", "#FF1C2838", GroupAccent),
        P("Brush.Selection.Border", "bord d'une ligne sélectionnée", "#FF3D5F8F", GroupAccent),
        P("Brush.Hover", "ligne survolée", "#FF1A1F27", GroupAccent),

        F("Brush.Type.Music", "nature : musique", "#FF6C9CFF", GroupTypes),
        F("Brush.Type.Jingle", "nature : jingle", "#FFE8B54A", GroupTypes),
        F("Brush.Type.Ad", "nature : publicité", "#FFF06A9B", GroupTypes),
        F("Brush.Type.News", "nature : information", "#FF39B8B0", GroupTypes),
        F("Brush.Type.Voicetrack", "nature : voice track", "#FFB48CFF", GroupTypes),
        F("Brush.Type.Bed", "nature : tapis", "#FF8E9AAF", GroupTypes),
        F("Brush.Type.Hook", "nature : extrait", "#FFD98E5A", GroupTypes),
        F("Brush.Type.Stream", "nature : flux", "#FF7FA7C9", GroupTypes),
        F("Brush.Type.Command", "nature : commande", "#FF9AA3B2", GroupTypes),

        F("Brush.Meter.Low", "vumètre : niveau normal", "#FF2FC872", GroupMeters),
        F("Brush.Meter.Mid", "vumètre : niveau haut", "#FFFFB224", GroupMeters),
        F("Brush.Meter.High", "vumètre : saturation", "#FFFF4A4A", GroupMeters),
        Mix("Brush.Meter.Track", "vumètre : fond", "#FF161A21", GroupMeters, "Brush.Layer1", "Brush.Layer2", 0.8),
        Same("Brush.Meter.Hold", "vumètre : crête tenue", "#FFEDF0F5", GroupMeters, "Brush.Text.Primary"),
        Mix("Brush.Wave.Remaining", "forme d'onde : ce qui reste à jouer", "#FFD3DBE7", GroupMeters, "Brush.Text.Primary", "Brush.Bg", 0.1),
        Mix("Brush.Wave.Played", "forme d'onde : ce qui est joué", "#FF3A4250", GroupMeters, "Brush.Layer5", "Brush.Text.Muted", 0.1),
        F("Brush.Wave.Ready", "forme d'onde : prêt", "#FF7FDDA8", GroupMeters),
        Mix("Brush.Wave.Idle", "forme d'onde : au repos", "#FF5D6878", GroupMeters, "Brush.Text.Muted", "Brush.Bg", 0.25),
        F("Brush.Marker.Intro", "repère : fin d'intro", "#FF34D27B", GroupMeters),
        F("Brush.Marker.Outro", "repère : outro", "#FFA98BFF", GroupMeters),
        F("Brush.Marker.Segue", "repère : enchaînement", "#FFFFB224", GroupMeters),
        F("Brush.Playhead", "tête de lecture", "#FFFFFFFF", GroupMeters),
    };

    /// <summary>Les pinceaux de Design/FluentOverrides.axaml (controles standard), tous calcules ou fixes.</summary>
    public static readonly IReadOnlyList<ThemeToken> FluentTokens = new[]
    {
        Same("TextControlSelectionHighlightColor", "texte sélectionné dans un champ", "#FF2468D1", GroupControls, "Brush.Cue.Fill"),
        Same("SystemControlHighlightListLowBrush", "liste : survol", "#FF1A1F27", GroupControls, "Brush.Hover"),
        Mix("SystemControlHighlightListMediumBrush", "liste : pressé", "#FF20262F", GroupControls, "Brush.Hover", "Brush.Text.Primary", 0.04),
        Same("SystemControlHighlightListAccentLowBrush", "liste : sélection", "#FF1C2838", GroupControls, "Brush.Selection"),
        Mix("SystemControlHighlightListAccentMediumBrush", "liste : sélection survolée", "#FF213044", GroupControls, "Brush.Selection", "Brush.Cue", 0.06),
        Mix("SystemControlHighlightListAccentHighBrush", "liste : sélection pressée", "#FF26374E", GroupControls, "Brush.Selection", "Brush.Cue", 0.12),
        Mix("ScrollBarThumbFill", "barre de défilement", "#FF3A424F", GroupControls, "Brush.Layer5", "Brush.Text.Muted", 0.12),
        Mix("ScrollBarThumbFillPointerOver", "barre de défilement survolée", "#FF4A5363", GroupControls, "Brush.Layer5", "Brush.Text.Muted", 0.3),
        Mix("ScrollBarThumbFillPressed", "barre de défilement pressée", "#FF5A6475", GroupControls, "Brush.Layer5", "Brush.Text.Muted", 0.45),
        Mix("ScrollBarPanningThumbBackground", "barre de défilement au toucher", "#FF3A424F", GroupControls, "Brush.Layer5", "Brush.Text.Muted", 0.12),
        F("ScrollBarTrackFill", "rail de défilement", "#00FFFFFF", GroupControls),
        F("ScrollBarTrackFillPointerOver", "rail de défilement survolé", "#33000000", GroupControls),
        F("ToggleSwitchKnobFillOn", "interrupteur : bouton allumé", "#FFFFFFFF", GroupControls),
        F("ToggleSwitchKnobFillOnPointerOver", "interrupteur : bouton allumé survolé", "#FFFFFFFF", GroupControls),
    };

    /// <summary>
    /// Couleurs (pas des pinceaux) de Design/FluentOverrides.axaml : l'accent des controles standard, lu par le theme Fluent. Elles se remplacent dans
    /// les ressources de l'application, les autres jetons par la couleur de leur pinceau.
    /// </summary>
    public static readonly IReadOnlyList<ThemeToken> FluentAccents = new[]
    {
        Same("SystemAccentColor", "accent des contrôles standard", "#FF4D9BFF", GroupControls, "Brush.Cue"),
        Mix("SystemAccentColorDark1", "accent assombri 1", "#FF3A86EC", GroupControls, "Brush.Cue", "Brush.Cue.Fill", 0.33),
        Mix("SystemAccentColorDark2", "accent assombri 2", "#FF2C72D6", GroupControls, "Brush.Cue", "Brush.Cue.Fill", 0.66),
        Same("SystemAccentColorDark3", "accent assombri 3", "#FF2468D1", GroupControls, "Brush.Cue.Fill"),
        Mix("SystemAccentColorLight1", "accent éclairci 1", "#FF6CAEFF", GroupControls, "Brush.Cue", "#FFFFFF", 0.2),
        Mix("SystemAccentColorLight2", "accent éclairci 2", "#FF8DC0FF", GroupControls, "Brush.Cue", "#FFFFFF", 0.35),
        Mix("SystemAccentColorLight3", "accent éclairci 3", "#FFB0D3FF", GroupControls, "Brush.Cue", "#FFFFFF", 0.5),
    };

    /// <summary>Tous les pinceaux du poste.</summary>
    public static readonly IReadOnlyList<ThemeToken> Brushes = DesignTokens.Concat(FluentTokens).ToArray();

    /// <summary>Tous les elements : pinceaux et couleurs d'accent.</summary>
    public static readonly IReadOnlyList<ThemeToken> All = Brushes.Concat(FluentAccents).ToArray();

    /// <summary>Ce que choisit qui compose un theme : la seule partie d'une palette enregistree.</summary>
    public static readonly IReadOnlyList<ThemeToken> Proposed = All.Where(t => t.Kind == ThemeTokenKind.Proposed).ToArray();

    private static readonly Dictionary<string, ThemeToken> ByKey = All.ToDictionary(t => t.Key, StringComparer.Ordinal);

    public static ThemeToken? Find(string key) => ByKey.GetValueOrDefault(key);

    /// <summary>Fonds du texte courant : aucun texte de l'interface n'est pose plus clair sans etre verifie a part.</summary>
    public static readonly IReadOnlyList<string> TextSurfaces = new[] { "Brush.Bg", "Brush.Layer1", "Brush.Layer2", "Brush.Layer3" };

    /// <summary>Jetons colores dont la teinte ne peut pas etre confondue avec ON AIR et les erreurs (<see cref="ThemeGuard"/>).</summary>
    public static readonly IReadOnlyList<string> AccentTokens = new[] { "Brush.Cue", "Brush.Cue.Fill", "Brush.Info", "Brush.Focus", "Brush.Selection", "Brush.Selection.Border" };

    /// <summary>
    /// Contrastes exiges, tous tenus par le theme d'origine (test) : WCAG AA (4,5:1) pour le texte sur ses fonds et pour les couleurs d'antenne,
    /// 3:1 pour le focus et le survol d'un aplat, 2:1 pour le texte desactive (hors du champ d'AA, mais il doit rester distinct).
    /// </summary>
    public static readonly IReadOnlyList<ThemeContrastRule> ContrastRules = BuildRules();

    private static ThemeContrastRule[] BuildRules()
    {
        var rules = new List<ThemeContrastRule>();
        void On(string foreground, double minimum, params string[] backgrounds)
        {
            foreach (var b in backgrounds) rules.Add(new ThemeContrastRule(foreground, b, minimum));
        }
        string[] s = TextSurfaces.ToArray();
        foreach (var fixedText in new[]
                 {
                     "Brush.OnAir", "Brush.Ready", "Brush.Warning", "Brush.Error", "Brush.Mode.Auto", "Brush.Mode.Assist", "Brush.Mode.Live",
                     "Brush.Type.Music", "Brush.Type.Jingle", "Brush.Type.Ad", "Brush.Type.News", "Brush.Type.Voicetrack", "Brush.Type.Bed", "Brush.Type.Hook",
                     "Brush.Type.Stream", "Brush.Type.Command",
                 })
            On(fixedText, 4.5, s);
        On("Brush.Text.Primary", 4.5, s);
        On("Brush.Text.Primary", 4.5, "Brush.Layer4", "Brush.Layer5", "Brush.Hover", "Brush.Selection");
        On("Brush.Text.Secondary", 4.5, s);
        On("Brush.Text.Secondary", 4.5, "Brush.Hover", "Brush.Selection");
        On("Brush.Text.Muted", 4.5, s);
        On("Brush.Text.Disabled", 2, s);
        On("Brush.Cue", 4.5, s);
        On("Brush.Info", 4.5, s);
        On("Brush.Focus", 3, s);
        On("Brush.Cue.OnFill", 4.5, "Brush.Cue.Fill");
        On("Brush.Cue.OnFill", 3, "Brush.Cue.Fill.Hover");
        return rules.ToArray();
    }
}

/// <summary>Demande d'un theme sur mesure (contrat 1.18) : la description en quelques mots (300 caracteres au plus).</summary>
public sealed record ThemeProposalRequest(string Description);

/// <summary>
/// Theme propose (contrat 1.18) : nom, remarque facultative, valeurs des jetons <see cref="ThemeTokenKind.Proposed"/> deja passees au garde-fou, et
/// ce que le garde-fou a corrige, en francais. Le poste la repasse au garde-fou : la reponse du serveur reste une donnee.
/// </summary>
public sealed record ThemeProposalDto(string Name, string? Note, IReadOnlyDictionary<string, string> Colors, IReadOnlyList<string> Corrections);
