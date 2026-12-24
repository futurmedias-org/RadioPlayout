using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Comptes de demonstration (sans serveur) : quatre comptes plausibles en memoire, un par role, avec les memes regles que le serveur
/// (identifiant obligatoire, mot de passe de 8 caracteres minimum a la creation, dernier administrateur actif intouchable, jamais son
/// propre compte). Le compte connecte de la maquette est <see cref="CurrentUser"/> (administrateur).
/// </summary>
public sealed class DemoUserAdminStore : IUserAdminStore
{
    private readonly object _gate = new();
    private readonly List<UserDto> _users;
    private readonly Func<DateTime> _nowUtc;
    private int _nextId;

    public DemoUserAdminStore(Func<DateTime>? nowUtc = null)
    {
        _nowUtc = nowUtc ?? (() => DateTime.UtcNow);
        var now = _nowUtc();
        _users = new List<UserDto>
        {
            new(1, "admin", "Administrateur", UserRole.Admin, true, Array.Empty<string>(), now.AddMinutes(-5)),
            new(2, "marc", "Marc Delorme", UserRole.Programmer, true, new[] { "RADIO1", "RADIO2" }, now.AddDays(-1).AddHours(-3)),
            new(3, "julie", "Julie Martin", UserRole.Host, true, new[] { "RADIO1" }, now.AddHours(-2)),
            new(4, "visiteur", "Visiteur", UserRole.Observer, true, Array.Empty<string>(), null),
        };
        _nextId = 5;
    }

    /// <summary>Compte connecte de la demonstration : l'administrateur, pour que la section Comptes soit visible en formation.</summary>
    public UserDto CurrentUser { get { lock (_gate) return _users.First(u => u.Username == "admin"); } }

    /// <summary>Stations connues de la maquette (cases a cocher du formulaire).</summary>
    public static IReadOnlyList<StationSummaryDto> Stations { get; } = new[]
    {
        new StationSummaryDto(1, "RADIO1", "Radio 1", "Europe/Paris", true, 1204),
        new StationSummaryDto(2, "RADIO2", "Radio 2", "Europe/Paris", true, 618),
    };

    public Task<IReadOnlyList<UserDto>> ListAsync(CancellationToken ct = default)
    {
        lock (_gate) return Task.FromResult<IReadOnlyList<UserDto>>(_users.ToList());
    }

    public Task<UserDto> UpsertAsync(UserUpsertRequest request, CancellationToken ct = default)
    {
        string username = (request.Username ?? "").Trim();
        if (username.Length == 0 || username.Length > 64) throw new UserAdminException("Requête refusée par le serveur : Nom d'utilisateur obligatoire (64 caractères max).", status: 400);
        lock (_gate)
        {
            int index = _users.FindIndex(u => string.Equals(u.Username, username, StringComparison.OrdinalIgnoreCase));
            var existing = index >= 0 ? _users[index] : null;
            if (existing is null && (request.Password is null || request.Password.Length < UserAdminRules.PasswordMinLength))
                throw new UserAdminException("Requête refusée par le serveur : Mot de passe de 8 caractères minimum pour un nouveau compte.", status: 400);
            if (!string.IsNullOrEmpty(request.Password) && request.Password.Length < UserAdminRules.PasswordMinLength)
                throw new UserAdminException("Requête refusée par le serveur : Mot de passe de 8 caractères minimum.", status: 400);
            if (existing is not null && UserAdminRules.IsLastEnabledAdmin(_users, existing) && (request.Role != UserRole.Admin || !request.IsEnabled))
                throw new UserAdminException("Opération refusée : Impossible de rétrograder ou de désactiver le dernier administrateur actif.", status: 409);
            var dto = new UserDto(existing?.Id ?? _nextId++, existing?.Username ?? username, string.IsNullOrWhiteSpace(request.DisplayName) ? username : request.DisplayName.Trim(),
                request.Role, request.IsEnabled, UserAdminRules.NormalizeStations(request.AllowedStations), existing?.LastLoginUtc);
            if (index >= 0) _users[index] = dto; else _users.Add(dto);
            return Task.FromResult(dto);
        }
    }

    public Task<bool> DeleteAsync(string username, CancellationToken ct = default)
    {
        lock (_gate)
        {
            var user = _users.FirstOrDefault(u => string.Equals(u.Username, username, StringComparison.OrdinalIgnoreCase));
            if (user is null) return Task.FromResult(false);
            if (user.Username == "admin") throw new UserAdminException("Opération refusée : Vous ne pouvez pas supprimer votre propre compte.", status: 409);
            if (UserAdminRules.IsLastEnabledAdmin(_users, user)) throw new UserAdminException("Opération refusée : Impossible de supprimer le dernier administrateur actif.", status: 409);
            _users.Remove(user);
            return Task.FromResult(true);
        }
    }
}
