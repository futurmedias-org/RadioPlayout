using System.Reflection;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Version du poste telle qu'affichee (ecran de connexion, Parametres) : trois nombres (« 0.3.3 »). C'est celle de l'executable du client
/// (WPF ou Avalonia), pas celle de cette bibliotheque : le client l'annonce au lancement par <see cref="Use(Assembly)"/> ; a defaut,
/// l'assembly d'entree du processus.
/// </summary>
public static class ClientVersion
{
    public static string Current { get; private set; } = Of(Assembly.GetEntryAssembly() ?? typeof(ClientVersion).Assembly);

    /// <summary>Le client annonce son assembly (version du poste lue par l'installateur Velopack, ADR-0037).</summary>
    public static void Use(Assembly clientAssembly) => Current = Of(clientAssembly);

    private static string Of(Assembly assembly) => assembly.GetName().Version?.ToString(3) ?? "0.0.0";
}
