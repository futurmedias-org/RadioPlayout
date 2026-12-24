using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Media;
using Avalonia.VisualTree;
using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Desktop.Design;

/// <summary>
/// Applique un theme au poste (ADR-0050) en changeant la couleur des pinceaux deja presents dans les ressources de l'application : les vues les tiennent par
/// <c>StaticResource</c>, donc la meme instance, et tout l'ecran suit a chaud, sans recharger ni reecrire une vue (verifie par des rendus headless,
/// ThemeApplyTests). Les couleurs d'accent du theme Fluent, qui ne sont pas des pinceaux, se remplacent dans les ressources : Fluent les lit par
/// <c>DynamicResource</c>. Les controles dessines a la main se redessinent (ils derivent parfois une opacite au rendu).
/// </summary>
public static class ThemeApplier
{
    /// <summary>Lancer le poste sur le thème d'origine et l'y laisser : le recours si un theme genait au point de ne plus pouvoir changer de reglage.</summary>
    public const string OriginArgument = "--theme-origine";

    public static void Apply(IReadOnlyDictionary<string, string> palette)
    {
        if (Application.Current is not { } app) return;
        foreach (var token in ThemeManifest.Brushes)
        {
            if (palette.TryGetValue(token.Key, out var hex) && Color.TryParse(hex, out var color)
                && app.TryFindResource(token.Key, out var resource) && resource is SolidColorBrush brush)
                brush.Color = color;
        }
        foreach (var token in ThemeManifest.FluentAccents)
        {
            if (palette.TryGetValue(token.Key, out var hex) && Color.TryParse(hex, out var color))
                app.Resources[token.Key] = color;
        }
        if (app.ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
            foreach (var window in desktop.Windows)
                Redraw(window);
    }

    /// <summary>Redessine une fenetre et tout ce qu'elle contient.</summary>
    public static void Redraw(Visual root)
    {
        root.InvalidateVisual();
        foreach (var visual in root.GetVisualDescendants()) visual.InvalidateVisual();
    }

    /// <summary>
    /// Theme du poste au demarrage, avant la premiere fenetre. Un theme disparu ou illisible laisse le thème d'origine : le poste demarre toujours, et les Parametres
    /// disent pourquoi.
    /// </summary>
    public static void ApplyAtStartup(ClientConfig config, IReadOnlyList<string> args, Action<string>? log = null)
    {
        try
        {
            if (args.Contains(OriginArgument, StringComparer.OrdinalIgnoreCase))
            {
                config.ActiveThemeId = null;
                try { config.Save(); } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { log?.Invoke($"Thème d'origine demandé, réglages non écrits : {ex.Message}"); }
                return;
            }
            var (palette, problem) = ClientThemes.Active(config);
            if (problem is not null) log?.Invoke(problem);
            if (palette is not null) Apply(palette);
        }
        catch (Exception ex)
        {
            log?.Invoke($"Thème non appliqué au démarrage : {ex.Message}");
            try { Apply(ThemeGuard.OriginPalette); } catch (Exception) { }
        }
    }
}
