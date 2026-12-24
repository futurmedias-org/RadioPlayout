using System.Text.Json;
using System.Text.Json.Serialization;
using Radio.Automation.Cartwall;
using Radio.Automation.Remote;

namespace Radio.Automation;

/// <summary>
/// Fichiers JSON de l'automation (disposition du cartwall, correspondances de la console) generes a la compilation : aucune reflexion, compatible
/// Native AOT et decoupage (poste Avalonia). Memes options qu'avant (Web, indente, enumerations ecrites en toutes lettres) : les fichiers
/// existants se relisent et s'ecrivent a l'identique, cote poste comme cote serveur.
/// </summary>
[JsonSourceGenerationOptions(JsonSerializerDefaults.Web, WriteIndented = true, UseStringEnumConverter = true)]
[JsonSerializable(typeof(CartwallLayout))]
[JsonSerializable(typeof(ConsoleMapping))]
internal sealed partial class AutomationFileJson : JsonSerializerContext;
