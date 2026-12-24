using Radio.Client.Presentation.Shortcuts;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Ecran qui a ses propres touches (mediatheque, editeurs) : la coquille lui donne chaque touche avant les raccourcis de l'antenne (apres
/// le dialogue et la palette). Vrai = la touche est prise, rien d'autre ne part. <paramref name="inTextInput"/> : le focus est dans un
/// champ de saisie (l'ecran laisse alors au champ ce qui lui revient). Le sens des touches suit la table unique du catalogue (regle T6).
/// </summary>
public interface IScreenKeyHandler
{
    bool HandleKey(KeyChord chord, bool inTextInput);
}

/// <summary>
/// Gestes ecrits des ecrans d'edition, sans framework d'interface : une touche du catalogue (<see cref="KeyChord"/>, nom canonique des
/// enumerations Key) devient le geste texte des ViewModels d'edition (« I », « Ctrl+S », « Shift+Left », « + », « 1 »), comme le faisait
/// CueKeyGestures dans l'ancien client Windows.
/// </summary>
public static class EditorKeys
{
    /// <summary>Geste de l'editeur de cue (et des autres ecrans d'ecoute) ; null pour une touche qu'aucun editeur n'utilise (Alt, touches de fonction…).</summary>
    public static string? Gesture(KeyChord chord)
    {
        if (chord.Has(KeyModifiers.Alt) || chord.Has(KeyModifiers.Windows)) return null;
        string key = chord.Key;
        string? name = key switch
        {
            "Space" or "Escape" or "Return" or "Left" or "Right" or "Up" or "Down" or "Home" or "End" or "Delete" or "Back" => key,
            "Enter" => "Return",
            "Add" or "OemPlus" => "+",
            "Subtract" or "OemMinus" => "-",
            _ when key.Length == 2 && key[0] == 'D' && char.IsDigit(key[1]) => key[1].ToString(),
            _ when key.Length == 7 && key.StartsWith("NumPad", StringComparison.Ordinal) && char.IsDigit(key[6]) => key[6].ToString(),
            _ when key.Length == 1 && char.IsAsciiLetterUpper(key[0]) => key,
            _ => null,
        };
        if (name is null) return null;
        bool ctrl = chord.Has(KeyModifiers.Control);
        // AZERTY : « + » demande Maj ; Maj n'est jamais distingue sur le zoom.
        bool shift = chord.Has(KeyModifiers.Shift) && name is not ("+" or "-");
        return (ctrl ? "Ctrl+" : "") + (shift ? "Shift+" : "") + name;
    }

    /// <summary>Pas des fleches de calage, signe compris (regle T6 : 0,1 s ; Maj ×10 ; Ctrl ÷10) ; null si ce n'est pas ← ou → avec au plus un modificateur.</summary>
    public static int? NudgeMs(KeyChord chord, int stepMs = 100)
    {
        if (chord.Key is not ("Left" or "Right")) return null;
        var mods = chord.Modifiers;
        if (mods is not (KeyModifiers.None or KeyModifiers.Shift or KeyModifiers.Control)) return null;
        int step = mods == KeyModifiers.Shift ? stepMs * 10 : mods == KeyModifiers.Control ? stepMs / 10 : stepMs;
        return chord.Key == "Left" ? -step : step;
    }

    /// <summary>Touche sans modificateur.</summary>
    public static bool Is(KeyChord chord, string key, KeyModifiers modifiers = KeyModifiers.None) => chord.Modifiers == modifiers && ShortcutMap.Normalize(chord.Key) == ShortcutMap.Normalize(key);
}
