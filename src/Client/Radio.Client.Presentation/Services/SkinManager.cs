namespace Radio.Client.Presentation.Services;

/// <summary>
/// Themes de l'interface (« Thème suivant », Ctrl+K dans l'ancien client Windows) : chaque client fournit son implementation (dictionnaires de
/// ressources WPF, variantes de theme Avalonia).
/// </summary>
public interface ISkinManager
{
    IReadOnlyList<string> Skins { get; }
    string Current { get; }
    void Apply(string skin);
}

/// <summary>Theme unique (client sans changement de theme, tests) : Apply ne fait rien.</summary>
public sealed class SingleSkinManager : ISkinManager
{
    public SingleSkinManager(string name = "Studio sombre pro") => Current = name;

    public IReadOnlyList<string> Skins => new[] { Current };
    public string Current { get; }
    public void Apply(string skin) { }
}
