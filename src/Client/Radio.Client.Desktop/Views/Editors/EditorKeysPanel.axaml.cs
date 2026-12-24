using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Radio.Client.Presentation.Shortcuts;

namespace Radio.Client.Desktop.Views.Editors;

/// <summary>Volet des touches d'un ecran d'edition (F1) : inventaire du catalogue, fermeture par la commande de l'ecran.</summary>
public partial class EditorKeysPanel : UserControl
{
    public static readonly StyledProperty<IReadOnlyList<KeyUse>?> KeysProperty = AvaloniaProperty.Register<EditorKeysPanel, IReadOnlyList<KeyUse>?>(nameof(Keys));
    public static readonly StyledProperty<string> TitleProperty = AvaloniaProperty.Register<EditorKeysPanel, string>(nameof(Title), "Touches");
    public static readonly StyledProperty<ICommand?> CloseCommandProperty = AvaloniaProperty.Register<EditorKeysPanel, ICommand?>(nameof(CloseCommand));

    public EditorKeysPanel() => InitializeComponent();

    public IReadOnlyList<KeyUse>? Keys { get => GetValue(KeysProperty); set => SetValue(KeysProperty, value); }
    public string Title { get => GetValue(TitleProperty); set => SetValue(TitleProperty, value); }
    public ICommand? CloseCommand { get => GetValue(CloseCommandProperty); set => SetValue(CloseCommandProperty, value); }

    private void OnScrimPressed(object? sender, PointerPressedEventArgs e) => CloseCommand?.Execute(null);
}
