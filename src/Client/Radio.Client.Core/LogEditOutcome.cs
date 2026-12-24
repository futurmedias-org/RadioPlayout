namespace Radio.Client.Core;

/// <summary>
/// Une edition du LOG est partie sans reponse du serveur (delai, coupure, mandataire) : elle a peut-etre abouti. Le poste le dit (« peut-être ») et
/// relit l'heure ; il n'affiche jamais « refusé ».
/// </summary>
public sealed class LogEditOutcomeUnknownException : Exception
{
    public LogEditOutcomeUnknownException(string message, Exception? inner = null) : base(message, inner) { }
}

/// <summary>Phrases du poste quand un geste sur un ecran du LOG n'a pas de reponse.</summary>
public static class LogEditOutcome
{
    public const string ScreenRemoval = "Le serveur n'a pas répondu : l'écran a peut-être été retiré de l'heure. L'heure est relue ; vérifiez-la avant de recommencer.";
    public const string LineRemoval = "Le serveur n'a pas répondu : la ligne a peut-être été retirée de l'écran. L'heure est relue ; vérifiez-la avant de recommencer.";
    public const string ScreenMove = "Le serveur n'a pas répondu : l'écran a peut-être été déplacé. L'heure est relue ; vérifiez-la avant de recommencer.";
}
