using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Data.Converters;
using Avalonia.Media;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Convertisseurs du systeme de design : un etat du ViewModel vers un ton ou un pinceau de jeton. Statiques, sans reflexion ; utilises par
/// <c>{x:Static c:DesignConverters.ModeTone}</c>. Un ViewModel ne connait jamais une couleur : il dit un etat, la vue choisit le jeton.
/// </summary>
public static class DesignConverters
{
    private static IBrush Token(string key) => Application.Current?.TryFindResource(key, out var r) == true && r is IBrush b ? b : Brushes.Gray;

    /// <summary>Mode d'antenne → ton de puce (auto, assist, live).</summary>
    public static readonly IValueConverter ModeTone = new FuncValueConverter<PlayoutMode, string>(m => m switch
    {
        PlayoutMode.Assist => "assist",
        PlayoutMode.Live => "live",
        _ => "auto",
    });

    /// <summary>Ton d'un deck (DeckViewModel.StateTone : OnAir, Ready, Paused, Error, Empty) → ton de puce.</summary>
    public static readonly IValueConverter DeckTone = new FuncValueConverter<string?, string>(t => t switch
    {
        "OnAir" => "onair",
        "Ready" => "ready",
        "Paused" => "warning",
        "Error" => "error",
        _ => "neutral",
    });

    /// <summary>Ton d'un deck → pinceau d'accent (filet de la carte, lettre du deck).</summary>
    public static readonly IValueConverter DeckAccent = new FuncValueConverter<string?, IBrush>(t => t switch
    {
        "OnAir" => Token("Brush.OnAir"),
        "Ready" => Token("Brush.Ready"),
        "Paused" => Token("Brush.Warning"),
        "Error" => Token("Brush.Error"),
        _ => Token("Brush.Hairline.Strong"),
    });

    /// <summary>Gravite → pinceau (texte et filet).</summary>
    public static readonly IValueConverter SeverityBrush = new FuncValueConverter<Severity, IBrush>(s => s switch
    {
        Severity.Error => Token("Brush.Error"),
        Severity.Warning => Token("Brush.Warning"),
        Severity.Info => Token("Brush.Info"),
        _ => Token("Brush.Ready"),
    });

    /// <summary>Gravite → fond teinte (bandeaux d'alerte).</summary>
    public static readonly IValueConverter SeveritySoft = new FuncValueConverter<Severity, IBrush>(s => s switch
    {
        Severity.Error => Token("Brush.Error.Soft"),
        Severity.Warning => Token("Brush.Warning.Soft"),
        Severity.Info => Token("Brush.Info.Soft"),
        _ => Token("Brush.Ready.Soft"),
    });

    /// <summary>Nature d'element → couleur de pastille (jamais seule : le code MUS, JIN, PUB… est ecrit dessus).</summary>
    public static readonly IValueConverter TypeBrush = new FuncValueConverter<ItemType, IBrush>(t => Token(t switch
    {
        ItemType.Music => "Brush.Type.Music",
        ItemType.Jingle => "Brush.Type.Jingle",
        ItemType.Ad => "Brush.Type.Ad",
        ItemType.News => "Brush.Type.News",
        ItemType.Voicetrack => "Brush.Type.Voicetrack",
        ItemType.Bed => "Brush.Type.Bed",
        ItemType.Hook => "Brush.Type.Hook",
        ItemType.Stream => "Brush.Type.Stream",
        _ => "Brush.Type.Command",
    }));

    /// <summary>Couleur « #RRGGBB » d'une case de cartwall → pinceau (repli neutre si illisible).</summary>
    public static readonly IValueConverter HexBrush = new FuncValueConverter<string?, IBrush>(hex =>
        hex is not null && Color.TryParse(hex, out var c) ? new SolidColorBrush(c) : Token("Brush.Type.Bed"));

    /// <summary>Ton du reste a l'antenne (Normal, Warning, Critical) → pinceau du texte.</summary>
    public static readonly IValueConverter RemainingBrush = new FuncValueConverter<string?, IBrush>(t => t switch
    {
        "Critical" => Token("Brush.OnAir"),
        "Warning" => Token("Brush.Warning"),
        _ => Token("Brush.Text.Primary"),
    });

    /// <summary>Retrait d'un noeud d'arbre (pixels) → marge gauche.</summary>
    public static readonly IValueConverter IndentMargin = new FuncValueConverter<double, Thickness>(v => new Thickness(Math.Max(0, v), 0, 0, 0));

    /// <summary>Etat d'une ligne de la bande AJOUTS → ton de puce (l'etat est toujours ecrit dessus).</summary>
    public static readonly IValueConverter ImportTone = new FuncValueConverter<MediaImportState, string>(s => s switch
    {
        MediaImportState.Uploading => "cue",
        MediaImportState.Analyzing => "info",
        MediaImportState.Added => "ready",
        MediaImportState.Duplicate => "warning",
        MediaImportState.Error => "error",
        _ => "neutral",
    });

    /// <summary>
    /// Hebergement d'une station (contrat 1.15, StationSummaryDto.State) → ton de puce : a l'antenne en rouge ON AIR (la convention de la
    /// regie), demarrage et arret en information, arretee et en attente en ambre, en erreur en rouge-rose. Le mot est toujours ecrit.
    /// </summary>
    public static readonly IValueConverter HostingTone = new FuncValueConverter<string?, string>(s => s switch
    {
        Radio.Contracts.StationHostingStates.OnAir => "onair",
        Radio.Contracts.StationHostingStates.Starting or Radio.Contracts.StationHostingStates.Stopping => "info",
        Radio.Contracts.StationHostingStates.Error => "error",
        null or "" => "neutral",
        _ => "warning",
    });

    /// <summary>Hebergement d'une station → mot de la puce (« À L'ANTENNE », « ARRÊTÉE »… ; vide sans etat : serveur 1.14).</summary>
    public static readonly IValueConverter HostingPill = new FuncValueConverter<string?, string>(s => Radio.Client.Presentation.Services.StationHostingText.Pill(s));

    /// <summary>Hebergement d'une station → icone de la puce.</summary>
    public static readonly IValueConverter HostingIcon = new FuncValueConverter<string?, string>(s => Radio.Client.Presentation.Services.StationHostingText.IconOf(s));

    /// <summary>Nature d'element → son nom en francais (liste « Type » de la fiche : jamais « Music »).</summary>
    public static readonly IValueConverter KindName = new FuncValueConverter<Radio.Contracts.ItemKind, string>(k => Radio.Client.Presentation.Services.Wording.KindName(k));

    /// <summary>Cle de couleur d'un marqueur de cue (MarkerRowViewModel.ColorKey, heritee de l'ancien client Windows) → jeton du systeme de design.</summary>
    public static readonly IValueConverter MarkerBrush = new FuncValueConverter<string?, IBrush>(k => Token(k switch
    {
        "Brush.Alert" => "Brush.Warning",
        "Brush.Type.Voicetrack" => "Brush.Mode.Assist",
        null or "" => "Brush.Text.Secondary",
        _ => k,
    }));

    /// <summary>Fraction 0..1 → largeur en pixels (parametre : largeur totale) ; barres de progression fines.</summary>
    public static readonly IValueConverter Percent = new FuncValueConverter<double, double>(v => Math.Clamp(v, 0, 1) * 100);

    /// <summary>Vrai → 1, faux → valeur du parametre (opacite des lignes deja jouees).</summary>
    public sealed class BoolToOpacity : IValueConverter
    {
        public double WhenTrue { get; set; } = 0.45;
        public object Convert(object? value, Type targetType, object? parameter, CultureInfo culture) => value is true ? WhenTrue : 1.0;
        public object ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture) => throw new NotSupportedException();
    }

    public static readonly IValueConverter PlayedOpacity = new BoolToOpacity();
}

/// <summary>Convertisseurs de la barre d'antenne.</summary>
public static class AirConverters
{
    /// <summary>Verrou AUTO actif → icone cadenas ; sinon l'icone du bouton (parametre). Le cadenas double la phrase du verrou.</summary>
    public static readonly IValueConverter LockOr = new FuncValueConverter<bool, string?, string?>((locked, icon) => locked ? "Icon.lock" : icon);
}
