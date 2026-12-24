using Radio.Contracts;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin;

/// <summary>Choix de stations (partiel _StationScope : stations d'un webhook) : champs « {Prefix}Scope » et « {Prefix}Stations ».</summary>
public sealed record StationScopeView(string Prefix, string Scope, IReadOnlyList<string> Selected, IReadOnlyList<StationInfo> Stations, string Legend = "Stations autorisées");


/// <summary>Resume des droits d'un compte (partiel _AccessSummary).</summary>
public sealed record AccessSummaryView(string Title, AccountAccess Access, IReadOnlyList<AccessSummaryLine> Lines, string? Note);
