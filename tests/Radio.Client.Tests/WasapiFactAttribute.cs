using Xunit;

namespace Radio.Client.Tests;

/// <summary>Test des pilotes WASAPI et ASIO : sans objet sur macOS, ou le poste ne propose que Core Audio.</summary>
public sealed class WasapiFactAttribute : FactAttribute
{
    public WasapiFactAttribute()
    {
        if (OperatingSystem.IsMacOS()) Skip = "WASAPI et ASIO n'existent pas sur macOS";
    }
}
