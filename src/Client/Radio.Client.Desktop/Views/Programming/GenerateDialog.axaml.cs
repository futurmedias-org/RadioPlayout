using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Data.Converters;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>Dialogue Générer / Régénérer. Aucune decision ici : GenerateViewModel ; la fermeture est la commande de l'ecran.</summary>
public partial class GenerateDialog : UserControl
{
    public static readonly StyledProperty<ICommand?> CloseCommandProperty = AvaloniaProperty.Register<GenerateDialog, ICommand?>(nameof(CloseCommand));

    /// <summary>Effet d'un groupe de l'apercu → ton de puce (le nombre et l'effet sont ecrits dessus).</summary>
    public static readonly IValueConverter ActionTone = new FuncValueConverter<GenerateAction, string>(a => a switch
    {
        GenerateAction.Generate => "ready",
        GenerateAction.Overwrite => "warning",
        GenerateAction.Keep => "neutral",
        _ => "info",
    });

    public GenerateDialog() => InitializeComponent();

    public ICommand? CloseCommand { get => GetValue(CloseCommandProperty); set => SetValue(CloseCommandProperty, value); }
}
