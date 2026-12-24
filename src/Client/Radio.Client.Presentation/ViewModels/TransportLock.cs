namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Verrou de transport en AUTO, cote poste (complement ADR-0008 du 2026-10, demande de l'exploitant) : en AUTO, l'automation tient l'antenne
/// seule. PLAY NEXT, FADE, STOP, ON (jouer maintenant) et, sur chaque deck, PLAY, PAUSE / REPRENDRE, FADE et STOP sont desactives ; leurs
/// touches ne font rien et ecrivent <see cref="Hint"/> dans la derniere information ; la console ignore ses actions de transport. PFL, cartwall,
/// modes et edition de playlist restent actifs. Le serveur et le studio local appliquent la meme regle
/// (<see cref="Radio.Automation.AutoTransportLock"/>) : un poste d'une ancienne version ou un appel direct a l'API est refuse aussi.
/// </summary>
public static class TransportLock
{
    /// <summary>Infobulle des boutons desactives, ligne d'aide sous les decks, refus des touches (gestes ecrits selon le systeme).</summary>
    public static string Hint => $"Désactivé en AUTO (sécurité) : passez en ASSIST ({Shortcuts.ShortcutCatalog.Display("Ctrl+D2")}) ou LIVE ({Shortcuts.ShortcutCatalog.Display("Ctrl+D3")})";

    /// <summary>Le transport est verrouille dans ce mode.</summary>
    public static bool Applies(PlayoutMode mode) => mode == PlayoutMode.Auto;
}
