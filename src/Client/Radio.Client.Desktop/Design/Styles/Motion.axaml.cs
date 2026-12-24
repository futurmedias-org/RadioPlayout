using Avalonia.Markup.Xaml;
using Avalonia.Styling;

namespace Radio.Client.Desktop.Design;

/// <summary>Transitions du systeme de design (Motion.axaml), ajoutees par App seulement si le poste accepte les animations. Compilees : sures en AOT.</summary>
public partial class MotionStyles : Styles
{
    public MotionStyles() => AvaloniaXamlLoader.Load(this);
}
