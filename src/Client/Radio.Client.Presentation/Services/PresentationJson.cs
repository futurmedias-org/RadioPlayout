using System.Text.Json;
using System.Text.Json.Serialization;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Serialisation JSON generee a la compilation (aucune reflexion : compatible Native AOT et decoupage) des reglages memorises par le poste
/// (fichiers du dossier RadioPlayout). Memes options qu'avant (Web, indente) : les fichiers existants se relisent a l'identique.
/// </summary>
[JsonSourceGenerationOptions(JsonSerializerDefaults.Web, WriteIndented = true)]
[JsonSerializable(typeof(AircheckSettings))]
[JsonSerializable(typeof(CueEditorSettings))]
[JsonSerializable(typeof(MediaBrowserSettings))]
[JsonSerializable(typeof(Dictionary<string, string>))]
internal sealed partial class PresentationSettingsJson : JsonSerializerContext;

/// <summary>Evenements pousses par le serveur sur le WebSocket (niveaux, incidents, encodeurs, sante, Stereo Tool) : options Web de l'API.</summary>
[JsonSourceGenerationOptions(JsonSerializerDefaults.Web)]
[JsonSerializable(typeof(AccessChangedDto))]
[JsonSerializable(typeof(LevelsDto))]
[JsonSerializable(typeof(IncidentDto))]
[JsonSerializable(typeof(EncoderStatusDto))]
[JsonSerializable(typeof(HealthReportDto))]
[JsonSerializable(typeof(StereoToolStatusDto))]
internal sealed partial class PresentationEventsJson : JsonSerializerContext;
