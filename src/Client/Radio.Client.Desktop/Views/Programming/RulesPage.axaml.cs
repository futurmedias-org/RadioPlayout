using Avalonia.Controls;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>Programmation › RÈGLES. Aucun code : toute decision est dans RulesEditorViewModel ; le volet etroit passe sous 1300 px.</summary>
public partial class RulesPage : UserControl
{
    public RulesPage() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        Body.ColumnDefinitions[0].Width = new GridLength(e.NewSize.Width < 1300 ? 380 : 440);
    }
}
