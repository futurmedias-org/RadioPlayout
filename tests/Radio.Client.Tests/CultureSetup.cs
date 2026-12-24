using System.Globalization;
using System.Runtime.CompilerServices;

namespace Radio.Client.Tests.Setup;

/// <summary>
/// Les textes d'interface sont en francais (virgule decimale) : les tests tournent en fr-FR quelle que soit la langue de la machine,
/// comme le poste (Program.Main) et le serveur ; sans cela la CI (machines en anglais) voyait « 4.0 s » au lieu de « 4,0 s ».
/// </summary>
internal static class CultureSetup
{
    [ModuleInitializer]
    internal static void UseFrench()
    {
        var fr = CultureInfo.GetCultureInfo("fr-FR");
        CultureInfo.DefaultThreadCurrentCulture = fr;
        CultureInfo.DefaultThreadCurrentUICulture = fr;
        CultureInfo.CurrentCulture = fr;
        CultureInfo.CurrentUICulture = fr;
    }
}
