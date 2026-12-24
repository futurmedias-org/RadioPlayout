using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Api.Admin;
using Radio.Server.Core;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>Le vocabulaire de l'interface (docs/ux/vocabulaire.md) : « Sweeper » reste un nom de code, jamais un libelle.</summary>
public sealed class VocabularyLabelTests
{
    [Fact]
    public void A_sweeper_is_a_virgule_sonore_on_every_screen()
    {
        Ui.KindLabel(ItemKind.Sweeper).Should().Be("Virgule sonore");
        MediaLibraryService.KindLabel(ItemKind.Sweeper).Should().Be("Virgules sonores");
    }
}
