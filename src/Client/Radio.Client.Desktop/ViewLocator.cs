using Avalonia.Controls;
using Avalonia.Controls.Templates;
using Radio.Client.Desktop.Views.Airchecks;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Desktop.Views.Connect;
using Radio.Client.Desktop.Views.Editors;
using Radio.Client.Desktop.Views.Help;
using Radio.Client.Desktop.Views.Settings;
using Radio.Client.Presentation.Help;
using Radio.Client.Presentation.Settings;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.Library;
using Radio.Client.Desktop.Views.Screens;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Airchecks;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop;

/// <summary>
/// Vue de chaque ViewModel affiche par un ContentControl : registre explicite (pas de reflexion : compile, sur, compatible avec le
/// decoupage AOT). Ajouter un ecran = une ligne ici (docs/ux/poste-avalonia.md, « Ajouter un écran »).
/// </summary>
public sealed class ViewLocator : IDataTemplate
{
    private static readonly Dictionary<Type, Func<Control>> Views = new()
    {
        [typeof(ConnectViewModel)] = () => new ConnectView(),
        [typeof(ShellViewModel)] = () => new ShellView(),
        [typeof(AntenneScreenViewModel)] = () => new AntenneScreenView(),
        [typeof(CartwallScreenViewModel)] = () => new CartwallScreenView(),
        [typeof(ComingSoonScreenViewModel)] = () => new ComingSoonScreenView(),
        [typeof(MediaLibraryScreenViewModel)] = () => new MediaLibraryScreenView(),
        [typeof(CueEditorScreenViewModel)] = () => new CueEditorScreenView(),
        [typeof(MixEditorScreenViewModel)] = () => new MixEditorScreenView(),
        [typeof(VoiceTrackScreenViewModel)] = () => new VoiceTrackScreenView(),
        [typeof(ProgrammingScreenViewModel)] = () => new ProgrammingScreenView(),
        [typeof(AircheckScreenViewModel)] = () => new AircheckScreenView(),
        [typeof(PosteSettingsScreenViewModel)] = () => new SettingsScreenView(),
        [typeof(HelpScreenViewModel)] = () => new HelpScreenView(),
    };

    /// <summary>Types de ViewModel qui ont une vue (tests : chaque ecran de la navigation en a une).</summary>
    public static IReadOnlyCollection<Type> KnownViewModels => Views.Keys;

    public Control? Build(object? data)
    {
        if (data is null) return null;
        return Views.TryGetValue(data.GetType(), out var factory)
            ? factory()
            : new TextBlock { Text = "Vue manquante : " + data.GetType().Name, Classes = { "caption" } };
    }

    public bool Match(object? data) => data is not null && Views.ContainsKey(data.GetType());
}
