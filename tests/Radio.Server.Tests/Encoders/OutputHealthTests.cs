using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Xunit;

namespace Radio.Server.Tests.Encoders;

/// <summary>
/// Sorties dans la sante et la ligne OnAir (complement ADR-0013 du 2026-10-08) : un flux BLOQUÉ est ecrit en clair, avec ses relances ; un flux
/// en reconnexion dit pourquoi ; un flux qui avance n'est pas un probleme.
/// </summary>
public sealed class OutputHealthTests
{
    private static EncoderStatusDto Status(EncoderState state, double? stalled = null, int restarts = 0, string? error = null)
        => new("icecast", state, "icecast://127.0.0.1:8000/live", "MP3 128 kb/s", null, 3_074_319_360, 0, 0, error, null, null, null, restarts, stalled);

    [Fact]
    public void Stalled_and_reconnecting_streams_are_written_as_problems()
    {
        StationEncoderRunner.Problem(Status(EncoderState.Streaming)).Should().BeNull("un flux qui avance");
        StationEncoderRunner.Problem(Status(EncoderState.Connecting)).Should().BeNull("le demarrage n'est pas une panne");
        StationEncoderRunner.Problem(Status(EncoderState.Streaming, stalled: 12.4)).Should().Be("icecast BLOQUÉ (aucun octet depuis 12 s)");
        StationEncoderRunner.Problem(Status(EncoderState.Retrying, stalled: 7, restarts: 2, error: "BLOQUÉ : …"))
            .Should().Be("icecast BLOQUÉ (aucun octet depuis 7 s, relance n° 2)", "tant que rien ne repart, le blocage l'emporte sur la reconnexion");
        StationEncoderRunner.Problem(Status(EncoderState.Retrying, error: "le serveur a fermé la connexion source"))
            .Should().Be("icecast en reconnexion (le serveur a fermé la connexion source)");
        StationEncoderRunner.Problem(Status(EncoderState.Failed)).Should().Be("icecast en panne");
    }
}
