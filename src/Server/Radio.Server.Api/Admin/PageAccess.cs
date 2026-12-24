using System.Reflection;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Mvc.Filters;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Admin;

/// <summary>Un de ces droits ouvre la page (sur la classe) ou ce formulaire (sur le gestionnaire, qui remplace alors celui de la page). Une page de station le verifie sur sa station.</summary>
[AttributeUsage(AttributeTargets.Class | AttributeTargets.Method)]
public sealed class NeedAttribute : Attribute
{
    public NeedAttribute(params string[] anyOf) => AnyOf = anyOf;
    public IReadOnlyList<string> AnyOf { get; }
}

/// <summary>Tout compte connecte : la page ne parle que de lui. La raison se lit dans le code et dans le test qui enumere les pages.</summary>
[AttributeUsage(AttributeTargets.Class | AttributeTargets.Method)]
public sealed class SignedInPageAttribute : Attribute
{
    public SignedInPageAttribute(string why) => Why = why;
    public string Why { get; }
}

/// <summary>Page ouverte sans session : les etapes de la connexion.</summary>
[AttributeUsage(AttributeTargets.Class)]
public sealed class PublicPageAttribute : Attribute
{
    public PublicPageAttribute(string why) => Why = why;
    public string Why { get; }
}

/// <summary>
/// Le passage de chaque page et de chaque formulaire de l'administration web par les droits (ADR-0059), juste avant son gestionnaire : memes droits que l'API, meme service. Un formulaire sans decision est refuse, un test
/// le signale avant la livraison. Une page de station charge sa station ici, et le droit se juge sur elle.
/// </summary>
public sealed class PageAccessFilter : IAsyncPageFilter
{
    public const string RefusalPath = AdminWeb.BasePath + "/refus";

    public Task OnPageHandlerSelectionAsync(PageHandlerSelectedContext context) => Task.CompletedTask;

    /// <summary>Refus : la page qui dit quel droit manque, avec le statut 403.</summary>
    public static IActionResult Refuse(IReadOnlyList<string> permissions)
        => new RedirectResult(RefusalPath + (permissions.Count > 0 ? "?droit=" + Uri.EscapeDataString(permissions[0]) : ""));

    /// <summary>La decision d'une page : celle du gestionnaire appele, sinon celle de la classe.</summary>
    public static (NeedAttribute? Need, bool SignedIn, bool Public) Decision(Type page, MethodInfo? handler)
    {
        if (handler?.GetCustomAttribute<NeedAttribute>() is { } methodNeed) return (methodNeed, false, false);
        if (handler?.GetCustomAttribute<SignedInPageAttribute>() is not null) return (null, true, false);
        if (page.GetCustomAttribute<NeedAttribute>() is { } classNeed) return (classNeed, false, false);
        if (page.GetCustomAttribute<SignedInPageAttribute>() is not null) return (null, true, false);
        return (null, false, page.GetCustomAttribute<PublicPageAttribute>() is not null);
    }

    public async Task OnPageHandlerExecutionAsync(PageHandlerExecutingContext context, PageHandlerExecutionDelegate next)
    {
        var services = context.HttpContext.RequestServices;
        var type = context.HandlerInstance.GetType();
        var (need, signedIn, open) = Decision(type, context.HandlerMethod?.MethodInfo);
        if (need is null && !signedIn && !open)
        {
            services.GetService<ILoggerFactory>()?.CreateLogger<PageAccessFilter>().LogError("Page sans decision d'acces, refusee : {Page}", type.Name);
            context.Result = Refuse(Array.Empty<string>());
            return;
        }
        if (context.HandlerInstance is AdminPageModel page)
        {
            var access = await services.GetRequiredService<AccessService>().FreshAsync(context.HttpContext.User, context.HttpContext.RequestAborted);
            page.Access = access;
            page.Required = need?.AnyOf ?? Array.Empty<string>();
            if (need is not null && !need.AnyOf.Any(access.CanAnywhere))
            {
                context.Result = Refuse(need.AnyOf);
                return;
            }
            if (page is StationPageModel stationPage && await stationPage.LoadStationAsync() is { } refusal)
            {
                context.Result = refusal;
                return;
            }
        }
        await next();
    }
}
