using Avalonia.Controls;
using Avalonia.Controls.Templates;
using Avalonia.Layout;
using Avalonia.Media;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Desktop.Views.Library;

/// <summary>
/// Liste de choix d'une categorie : le chemin ecrit (« Bruitages › Foule »), dans l'ordre de l'arbre. Sur une longue liste, un nom seul se lit mal : deux
/// familles ont souvent une categorie du meme nom. Le gabarit lit la liste de la ComboBox, qu'une liaison ne joint pas depuis sa fenetre surgissante.
/// </summary>
public static class CategoryChoices
{
    public static void WritePaths(ComboBox box) => box.ItemTemplate = new FuncDataTemplate<CategoryDto>((category, _) => new TextBlock
    {
        Text = category is null ? "" : CategoryOrder.Path(category, box.ItemsSource?.OfType<CategoryDto>() ?? Enumerable.Empty<CategoryDto>()),
        TextTrimming = TextTrimming.CharacterEllipsis,
        VerticalAlignment = VerticalAlignment.Center,
    }, supportsRecycling: false);
}
