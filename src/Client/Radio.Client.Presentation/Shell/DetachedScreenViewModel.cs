namespace Radio.Client.Presentation.Shell;

/// <summary>Ce que montre une fenetre detachee : un ecran du rail et, autour, de quoi garder l'antenne sous les yeux (<see cref="ShellViewModel"/>).</summary>
public sealed class DetachedScreenViewModel
{
    public DetachedScreenViewModel(ShellViewModel shell, ScreenViewModel screen)
    {
        Shell = shell;
        Screen = screen;
    }

    public ShellViewModel Shell { get; }
    public ScreenViewModel Screen { get; }

    public string WindowTitle => $"{Screen.Title} · {Shell.Main.StationName}";

    /// <summary>Le rappel « ON AIR » de la barre de titre : inutile dans la fenetre de l'Antenne elle-meme.</summary>
    public bool IsNotAntenne => !ReferenceEquals(Screen, Shell.Antenne);
}
