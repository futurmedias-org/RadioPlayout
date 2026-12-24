using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Radio.Client.Presentation.Shortcuts;
using PKeyModifiers = Radio.Client.Presentation.Shortcuts.KeyModifiers;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Geste ecrit selon le systeme, dans une vue : <c>{c:Key Ctrl+S}</c> donne « Ctrl+S » sous Windows et « ⌘S » sous macOS (touche dessinee,
/// infobulle) ; <c>{c:Key 'Jour précédent (Alt+←)'}</c> recrit les gestes d'une phrase (<see cref="ShortcutCatalog.DisplayText"/>). Evalue au
/// chargement de la vue, quand le client a pose les conventions du systeme (<see cref="ShortcutCatalog.Platform"/>, au lancement).
/// Extension compilee (ProvideValue type, aucune reflexion) : compatible avec les liaisons compilees et le Native AOT.
/// </summary>
public sealed class KeyExtension
{
    public KeyExtension() { }

    public KeyExtension(string text) => Text = text;

    /// <summary>Un geste (« Ctrl+S », « Ctrl+Maj+G », « Entrée ») ou une phrase qui en cite.</summary>
    public string Text { get; set; } = "";

    public string ProvideValue(IServiceProvider serviceProvider) => Render(Text);

    /// <summary>Un geste seul passe par <see cref="ShortcutCatalog.Display(string)"/> (touches seules comprises : « Échap » → « ⎋ ») ; une phrase par <see cref="ShortcutCatalog.DisplayText"/>.</summary>
    public static string Render(string text) => ShortcutCatalog.ParseKeys(text) is not null ? ShortcutCatalog.Display(text) : ShortcutCatalog.DisplayText(text);
}

/// <summary>
/// Geste d'un element de menu (<c>MenuItem.InputGesture="{c:Gesture Ctrl+P}"</c>) : lu par le catalogue (noms francais acceptes), ecrit a
/// l'ecran par <see cref="MenuGestures"/> comme partout ailleurs (« Ctrl+Maj+X », « ⇧⌘X »). Le geste d'un menu ne branche aucune touche : le
/// clavier passe par la coquille (KeyRouter).
/// </summary>
public sealed class GestureExtension
{
    public GestureExtension() { }

    public GestureExtension(string gesture) => Gesture = gesture;

    public string Gesture { get; set; } = "";

    public KeyGesture? ProvideValue(IServiceProvider serviceProvider) => ToKeyGesture(Gesture);

    /// <summary>Geste du catalogue → geste Avalonia (Ctrl du catalogue = Control) ; null si illisible.</summary>
    public static KeyGesture? ToKeyGesture(string gesture)
    {
        if (ShortcutCatalog.ParseKeys(gesture) is not { } chord || !Enum.TryParse<Key>(chord.Key, out var key)) return null;
        var mods = Avalonia.Input.KeyModifiers.None;
        if (chord.Has(PKeyModifiers.Control)) mods |= Avalonia.Input.KeyModifiers.Control;
        if (chord.Has(PKeyModifiers.Shift)) mods |= Avalonia.Input.KeyModifiers.Shift;
        if (chord.Has(PKeyModifiers.Alt)) mods |= Avalonia.Input.KeyModifiers.Alt;
        if (chord.Has(PKeyModifiers.Windows)) mods |= Avalonia.Input.KeyModifiers.Meta;
        return new KeyGesture(key, mods);
    }
}

/// <summary>
/// Gestes ecrits a droite des elements de menu (clic droit) : le theme les ecrit a sa facon (« Ctrl+Shift+X », en anglais) ; ici ils passent
/// par <see cref="ShortcutCatalog.Display(string, PKeyModifiers)"/> comme le reste du poste (« Ctrl+Maj+X » ; « ⇧⌘X » sous macOS).
/// </summary>
public static class MenuGestures
{
    /// <summary>Nom de la zone de texte du geste dans le modele de MenuItem du theme Fluent.</summary>
    public const string PartName = "PART_InputGestureText";

    private static bool _installed;

    /// <summary>Branche le recrit sur tous les MenuItem (une fois, au demarrage de l'application).</summary>
    public static void Install()
    {
        if (_installed) return;
        _installed = true;
        TemplatedControl.TemplateAppliedEvent.AddClassHandler<MenuItem>((item, e) => Apply(item, e.NameScope.Find<TextBlock>(PartName)));
        MenuItem.InputGestureProperty.Changed.AddClassHandler<MenuItem>((item, _) => Apply(item, null));
    }

    /// <summary>Geste ecrit pour un geste Avalonia (Ctrl = Ctrl du catalogue, Meta = le modificateur secondaire).</summary>
    public static string Text(KeyGesture? gesture)
    {
        if (gesture is null) return "";
        var mods = PKeyModifiers.None;
        if (gesture.KeyModifiers.HasFlag(Avalonia.Input.KeyModifiers.Control)) mods |= PKeyModifiers.Control;
        if (gesture.KeyModifiers.HasFlag(Avalonia.Input.KeyModifiers.Shift)) mods |= PKeyModifiers.Shift;
        if (gesture.KeyModifiers.HasFlag(Avalonia.Input.KeyModifiers.Alt)) mods |= PKeyModifiers.Alt;
        if (gesture.KeyModifiers.HasFlag(Avalonia.Input.KeyModifiers.Meta)) mods |= PKeyModifiers.Windows;
        return ShortcutCatalog.Display(Presentation.Shell.ShortcutMap.Normalize(gesture.Key.ToString()), mods);
    }

    private static void Apply(MenuItem item, TextBlock? part)
    {
        part ??= FindPart(item);
        if (part is not null) part.Text = Text(item.InputGesture);
    }

    private static TextBlock? FindPart(MenuItem item)
    {
        foreach (var v in Avalonia.VisualTree.VisualExtensions.GetVisualDescendants(item))
            if (v is TextBlock { Name: PartName } t) return t;
        return null;
    }
}
