using System.Globalization;

namespace Radio.Server.Core.Health;

/// <summary>
/// Un niveau du bus d'antenne pour un humain. Une station muette mesure moins l'infini : ni « -Infinity dBFS » dans un texte, ni une valeur que le JSON ne sait pas ecrire.
/// </summary>
public static class AudioLevelText
{
    /// <summary>En dessous, plus rien n'est audible ni utile a chiffrer.</summary>
    private const double Inaudible = -120;

    public static string Describe(double levelDbfs)
    {
        if (!double.IsFinite(levelDbfs) || levelDbfs <= Inaudible) return "aucun son en ce moment";
        // Ajouter 0 retire le signe d'un « -0 ».
        return (Math.Round(levelDbfs) + 0).ToString("0", CultureInfo.InvariantCulture) + " dBFS";
    }
}
