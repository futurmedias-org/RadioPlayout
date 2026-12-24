using FluentAssertions;
using Radio.Audio;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Vocabulaire de l'interface (regle T1) : un nom francais par nature, sans doublon, sans mot du code.</summary>
public sealed class WordingTests
{
    [Fact]
    public void Every_item_type_has_a_french_name_a_plural_and_a_unique_code()
    {
        var types = Enum.GetValues<ItemType>();
        types.Select(Wording.TypeName).Should().OnlyHaveUniqueItems("un nom par nature");
        types.Select(Wording.TypeCode).Should().OnlyHaveUniqueItems("une pastille par nature");
        foreach (var t in types)
        {
            if (t != ItemType.Jingle) Wording.TypeName(t).Should().NotBe(t.ToString(), $"« {t} » est un nom de code (« Jingle » est aussi le mot francais)");
            Wording.TypeCode(t).Should().MatchRegex("^[A-ZÉ]{2,5}$", "pastille courte en capitales");
            Wording.TypePlural(t).Should().NotBeNullOrWhiteSpace();
            Wording.FindBanned(Wording.TypeName(t) + " " + Wording.TypePlural(t) + " " + Wording.TypeCode(t)).Should().BeEmpty();
        }
        Wording.TypeName(ItemType.Music).Should().Be("Musique");
        Wording.TypeName(ItemType.Bed).Should().Be("Tapis");
        Wording.TypeName(ItemType.Hook).Should().Be("Extraits à venir");
        Wording.TypeCode(ItemType.Bed).Should().Be("TAPIS");
    }

    [Fact]
    public void Media_kinds_are_named_in_french()
    {
        var kinds = Enum.GetValues<ItemKind>();
        kinds.Select(Wording.KindName).Should().OnlyHaveUniqueItems();
        kinds.Select(Wording.KindPlural).Should().OnlyHaveUniqueItems();
        foreach (var k in kinds) Wording.FindBanned(Wording.KindName(k) + " " + Wording.KindPlural(k)).Should().BeEmpty($"{k}");
        Wording.KindName(ItemKind.Music).Should().Be("Musique", "jamais « Music » dans la fiche");
        Wording.KindPlural(ItemKind.Sweeper).Should().Be("Virgules sonores");
    }

    [Fact]
    public void Clock_slot_natures_do_not_collide()
    {
        var kinds = Enum.GetValues<ClockSlotKind>();
        kinds.Select(Wording.SlotKindName).Should().OnlyHaveUniqueItems("« écran » et « spots » ne se confondent plus");
        kinds.Select(Wording.SlotKindShort).Should().OnlyHaveUniqueItems();
        Wording.SlotKindName(ClockSlotKind.AdBreak).Should().Be("Spots (bloc pub)");
        Wording.SlotKindName(ClockSlotKind.ListInsert).Should().Be("Écran (liste séparée)");
        Wording.SlotKindName(ClockSlotKind.AutoHook).Should().Be("Extraits à venir");
    }

    [Fact]
    public void Audio_api_is_never_written_as_an_enum_value()
    {
        Wording.AudioApiName(AudioApi.WasapiShared).Should().Be("WASAPI partagé");
        Wording.AudioApiName(AudioApi.WasapiExclusive).Should().Be("WASAPI exclusif");
        Wording.AudioApiName(AudioApi.Asio).Should().Be("ASIO");
        Wording.AudioApiName(AudioApi.CoreAudio).Should().Be("Core Audio");
        Wording.AudioApiName("wasapishared").Should().Be("WASAPI partagé", "valeur du fichier de reglages");
        Wording.AudioApiName("CoreAudio").Should().Be("Core Audio");
        Wording.AudioApiName("Bidule").Should().Be("Bidule");
    }

    [Theory]
    [InlineData("Type : Music", "Music")]
    [InlineData("API WasapiShared", "WasapiShared")]
    [InlineData("Pilote : CoreAudio", "CoreAudio")]
    [InlineData("Ctrl+D1", "Ctrl+D1")]
    [InlineData("TIRAGE PAR PÉNALITÉS (ADR-0027)", "ADR-nnnn")]
    [InlineData("Enregistrer écrit le fichier client.json", "client.json")]
    [InlineData("Ce poste : version 0.2.12 · contrat 1.5", "contrat 1.5")]
    [InlineData("En-tête de l'heure v1", "vN")]
    public void Banned_terms_are_found_as_whole_words(string text, string term)
        => Wording.FindBanned(text).Select(b => b.Term).Should().Contain(term);

    [Theory]
    [InlineData("Espace : jouer la suite")]
    [InlineData("Ctrl+Entrée · Suppr · Échap")]
    [InlineData("Musique · Tapis · Extraits à venir")]
    [InlineData("Ce poste : version 0.2.12")]
    [InlineData("Saisir un contrat publicitaire")]
    [InlineData("Pilote : Core Audio")]
    public void French_texts_are_not_flagged(string text) => Wording.FindBanned(text).Should().BeEmpty();

    [Fact]
    public void Every_banned_term_says_what_to_write_instead()
    {
        Wording.BannedOnScreen.Should().OnlyContain(b => b.Term.Length > 0 && b.UseInstead.Length > 0);
        Wording.BannedOnScreen.Select(b => b.Term).Should().OnlyHaveUniqueItems();
    }
}
