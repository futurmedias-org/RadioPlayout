using System.Security.Cryptography;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Design;

namespace Radio.Server.Data;

public enum DbProvider { MariaDb, Sqlite }

public sealed class RadioDbContext : DbContext
{
    /// <summary>Table des webhooks d'alerte sur une base SQLite anterieure a ADR-0053 (EnsureCreated ne complete pas un schema existant).</summary>
    internal const string SqliteCreateAlertWebhooks =
        "CREATE TABLE IF NOT EXISTS \"AlertWebhooks\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_AlertWebhooks\" PRIMARY KEY AUTOINCREMENT, \"Name\" TEXT NOT NULL, \"Url\" TEXT NOT NULL, " +
        "\"IsEnabled\" INTEGER NOT NULL, \"Stations\" TEXT NOT NULL, \"Events\" TEXT NOT NULL, \"MinSeverity\" INTEGER NOT NULL, \"GroupSeconds\" INTEGER NOT NULL, " +
        "\"CreatedAtUtc\" TEXT NOT NULL, \"UpdatedAtUtc\" TEXT NOT NULL)";

    /// <summary>Piges connues du stockage S3 sur une base SQLite anterieure a ADR-0057.</summary>
    internal const string SqliteCreateAircheckArchive =
        "CREATE TABLE IF NOT EXISTS \"AircheckArchive\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_AircheckArchive\" PRIMARY KEY AUTOINCREMENT, \"StationCode\" TEXT NOT NULL, \"LocalDate\" TEXT NOT NULL, " +
        "\"Hour\" INTEGER NOT NULL, \"SizeBytes\" INTEGER NOT NULL, \"ETag\" TEXT NULL, \"Sha256\" TEXT NULL, \"SourceLastWriteUtc\" TEXT NULL, \"VerifiedAtUtc\" TEXT NULL, " +
        "\"LocalDeletedAtUtc\" TEXT NULL, \"MissingSinceUtc\" TEXT NULL, \"UpdatedAtUtc\" TEXT NOT NULL)";

    internal const string SqliteCreateAircheckArchiveIndex =
        "CREATE UNIQUE INDEX IF NOT EXISTS \"IX_AircheckArchive_StationCode_LocalDate_Hour\" ON \"AircheckArchive\" (\"StationCode\", \"LocalDate\", \"Hour\")";
    /// <summary>Tables de la double authentification sur une base SQLite anterieure a ADR-0056.</summary>
    internal static readonly string[] SqliteCreateTotp =
    {
        "CREATE TABLE IF NOT EXISTS \"UserTotp\" (\"UserId\" INTEGER NOT NULL CONSTRAINT \"PK_UserTotp\" PRIMARY KEY, \"SecretProtected\" TEXT NOT NULL, \"ConfirmedAtUtc\" TEXT NULL, " +
        "\"LastStep\" INTEGER NOT NULL, \"EnrollNonce\" TEXT NULL, \"CreatedAtUtc\" TEXT NOT NULL, CONSTRAINT \"FK_UserTotp_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
        "CREATE TABLE IF NOT EXISTS \"UserRecoveryCodes\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_UserRecoveryCodes\" PRIMARY KEY AUTOINCREMENT, \"UserId\" INTEGER NOT NULL, \"CodeHash\" TEXT NOT NULL, " +
        "\"UsedAtUtc\" TEXT NULL, CONSTRAINT \"FK_UserRecoveryCodes_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
        "CREATE INDEX IF NOT EXISTS \"IX_UserRecoveryCodes_UserId\" ON \"UserRecoveryCodes\" (\"UserId\")",
    };

    /// <summary>Sessions des postes sur une base SQLite anterieure au contrat 1.23.</summary>
    internal static readonly string[] SqliteCreateSessions =
    {
        "CREATE TABLE IF NOT EXISTS \"ApiSessions\" (\"Id\" TEXT NOT NULL CONSTRAINT \"PK_ApiSessions\" PRIMARY KEY, \"UserId\" INTEGER NOT NULL, \"ClientName\" TEXT NULL, \"CreatedAtUtc\" TEXT NOT NULL, " +
        "\"LastSeenUtc\" TEXT NOT NULL, \"SecondFactorAtUtc\" TEXT NULL, \"RenewalHash\" TEXT NULL, \"RenewalExpiresUtc\" TEXT NULL, \"PasswordStamp\" TEXT NOT NULL, \"EndedAtUtc\" TEXT NULL, " +
        "CONSTRAINT \"FK_ApiSessions_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
        "CREATE INDEX IF NOT EXISTS \"IX_ApiSessions_UserId\" ON \"ApiSessions\" (\"UserId\")",
    };

    /// <summary>Regles des comptes sur une base SQLite anterieure a ADR-0059.</summary>
    internal static readonly string[] SqliteCreateIam =
    {
        "CREATE TABLE IF NOT EXISTS \"UserPermissions\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_UserPermissions\" PRIMARY KEY AUTOINCREMENT, \"UserId\" INTEGER NOT NULL, \"Pattern\" TEXT NOT NULL, \"Station\" TEXT NOT NULL, " +
        "\"Deny\" INTEGER NOT NULL, CONSTRAINT \"FK_UserPermissions_Users_UserId\" FOREIGN KEY (\"UserId\") REFERENCES \"Users\" (\"Id\") ON DELETE CASCADE)",
        "CREATE UNIQUE INDEX IF NOT EXISTS \"IX_UserPermissions_UserId_Pattern_Station\" ON \"UserPermissions\" (\"UserId\", \"Pattern\", \"Station\")",
    };

    /// <summary>Cas des creneaux Condition sur une base SQLite anterieure au contrat 1.30 (pendant de la migration ClockSlotBranches).</summary>
    internal static readonly string[] SqliteCreateClockSlotBranches =
    {
        "CREATE TABLE IF NOT EXISTS \"ClockSlotBranches\" (\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_ClockSlotBranches\" PRIMARY KEY AUTOINCREMENT, \"ClockSlotId\" INTEGER NOT NULL, \"Position\" INTEGER NOT NULL, " +
        "\"Label\" TEXT NULL, \"DaysMask\" INTEGER NOT NULL, \"FromMinute\" INTEGER NOT NULL, \"ToMinute\" INTEGER NOT NULL, \"Kind\" INTEGER NULL, \"MediaItemId\" INTEGER NULL, " +
        "\"Source_CategoryId\" INTEGER NULL, \"Source_VirtualFolderId\" INTEGER NULL, \"Source_YearFrom\" INTEGER NULL, \"Source_YearTo\" INTEGER NULL, \"Source_EnergyMin\" INTEGER NULL, " +
        "\"Source_EnergyMax\" INTEGER NULL, \"Source_Genre\" TEXT NULL, \"Source_Mood\" TEXT NULL, " +
        "CONSTRAINT \"FK_ClockSlotBranches_ClockSlots_ClockSlotId\" FOREIGN KEY (\"ClockSlotId\") REFERENCES \"ClockSlots\" (\"Id\") ON DELETE CASCADE)",
        "CREATE INDEX IF NOT EXISTS \"IX_ClockSlotBranches_ClockSlotId_Position\" ON \"ClockSlotBranches\" (\"ClockSlotId\", \"Position\")",
    };

    /// <summary>Categories secondaires sur une base SQLite anterieure au contrat 1.33 (pendant de la migration MediaItemCategories).</summary>
    internal static readonly string[] SqliteCreateMediaItemCategories =
    {
        "CREATE TABLE IF NOT EXISTS \"MediaItemCategories\" (\"MediaItemId\" INTEGER NOT NULL, \"CategoryId\" INTEGER NOT NULL, \"AddedAt\" TEXT NOT NULL, " +
        "CONSTRAINT \"PK_MediaItemCategories\" PRIMARY KEY (\"MediaItemId\", \"CategoryId\"), " +
        "CONSTRAINT \"FK_MediaItemCategories_Categories_CategoryId\" FOREIGN KEY (\"CategoryId\") REFERENCES \"Categories\" (\"Id\") ON DELETE CASCADE, " +
        "CONSTRAINT \"FK_MediaItemCategories_MediaItems_MediaItemId\" FOREIGN KEY (\"MediaItemId\") REFERENCES \"MediaItems\" (\"Id\") ON DELETE CASCADE)",
        "CREATE INDEX IF NOT EXISTS \"IX_MediaItemCategories_CategoryId\" ON \"MediaItemCategories\" (\"CategoryId\")",
    };

    public RadioDbContext(DbContextOptions<RadioDbContext> options) : base(options) { }

    public DbSet<Station> Stations => Set<Station>();
    public DbSet<Category> Categories => Set<Category>();
    public DbSet<VirtualFolder> VirtualFolders => Set<VirtualFolder>();
    public DbSet<VirtualFolderItem> VirtualFolderItems => Set<VirtualFolderItem>();
    public DbSet<MediaItemCategory> MediaItemCategories => Set<MediaItemCategory>();
    public DbSet<ScanRoot> ScanRoots => Set<ScanRoot>();
    public DbSet<MediaItem> MediaItems => Set<MediaItem>();
    public DbSet<ScanRun> ScanRuns => Set<ScanRun>();
    public DbSet<PlaylistEntryRow> PlaylistEntries => Set<PlaylistEntryRow>();
    public DbSet<AirLock> AirLocks => Set<AirLock>();
    public DbSet<AsRunEntry> AsRun => Set<AsRunEntry>();
    public DbSet<IncidentRow> Incidents => Set<IncidentRow>();
    public DbSet<CartwallLayoutRow> CartwallLayouts => Set<CartwallLayoutRow>();
    public DbSet<MusicTemplate> MusicTemplates => Set<MusicTemplate>();
    public DbSet<MusicTemplateSlot> MusicTemplateSlots => Set<MusicTemplateSlot>();
    public DbSet<Clock> Clocks => Set<Clock>();
    public DbSet<ClockSlot> ClockSlots => Set<ClockSlot>();
    /// <summary>Cas des creneaux Condition (contrat 1.30, complement ADR-0011 du 2026-11-11).</summary>
    public DbSet<ClockSlotBranch> ClockSlotBranches => Set<ClockSlotBranch>();
    public DbSet<GridAssignment> GridAssignments => Set<GridAssignment>();
    public DbSet<GridException> GridExceptions => Set<GridException>();
    public DbSet<LogList> LogLists => Set<LogList>();
    public DbSet<AdCampaign> AdCampaigns => Set<AdCampaign>();
    public DbSet<AdCampaignSlot> AdCampaignSlots => Set<AdCampaignSlot>();
    public DbSet<RotationRules> RotationRules => Set<RotationRules>();
    public DbSet<CategoryRule> CategoryRules => Set<CategoryRule>();
    public DbSet<LogHourRow> LogHours => Set<LogHourRow>();
    public DbSet<LogEntryRow> LogEntries => Set<LogEntryRow>();
    public DbSet<EventRow> Events => Set<EventRow>();
    public DbSet<TriggerBindingRow> TriggerBindings => Set<TriggerBindingRow>();
    public DbSet<ActionListRow> ActionLists => Set<ActionListRow>();
    public DbSet<EncoderProfileRow> EncoderProfiles => Set<EncoderProfileRow>();
    public DbSet<NowPlayingSettingsRow> NowPlayingSettings => Set<NowPlayingSettingsRow>();
    public DbSet<UserRow> Users => Set<UserRow>();
    /// <summary>Double authentification des comptes (ADR-0056) : secret chiffre, dernier pas accepte.</summary>
    public DbSet<UserPermissionRow> UserPermissions => Set<UserPermissionRow>();
    public DbSet<UserTotpRow> UserTotp => Set<UserTotpRow>();
    /// <summary>Empreintes des codes de secours (ADR-0056).</summary>
    public DbSet<UserRecoveryCodeRow> UserRecoveryCodes => Set<UserRecoveryCodeRow>();
    /// <summary>Sessions des postes (contrat 1.23) : dernier code du telephone, jeton de renouvellement « Rester connecté » (empreinte), deconnexion.</summary>
    public DbSet<ApiSessionRow> ApiSessions => Set<ApiSessionRow>();
    public DbSet<AuditRow> Audit => Set<AuditRow>();
    public DbSet<ServerSettingRow> ServerSettings => Set<ServerSettingRow>();
    /// <summary>Versions de synchronisation des postes (contrat 1.14, ADR-0048) ; ecrites par <see cref="SyncVersionStore"/> seulement.</summary>
    public DbSet<SyncVersionRow> SyncVersions => Set<SyncVersionRow>();
    /// <summary>Webhooks Discord des alertes (ADR-0053).</summary>
    public DbSet<AlertWebhookRow> AlertWebhooks => Set<AlertWebhookRow>();
    /// <summary>Piges connues du stockage S3 (ADR-0057).</summary>
    public DbSet<AircheckArchiveRow> AircheckArchive => Set<AircheckArchiveRow>();

    public bool IsMySql => Database.ProviderName?.Contains("MySql", StringComparison.OrdinalIgnoreCase) == true;
    private bool IsMySqlDesignTime => IsMySql;

    /// <summary>
    /// Synchronisation des postes (ADR-0048) : tout contexte, quelle que soit la facon dont ses options ont ete construites (hote, API,
    /// administration web, ligne de commande, tests, connexion partagee d'un plan de station), incremente les versions des domaines qu'il touche.
    /// </summary>
    protected override void OnConfiguring(DbContextOptionsBuilder optionsBuilder)
        => optionsBuilder.AddInterceptors(SyncSaveChangesInterceptor.Instance, SyncTransactionInterceptor.Instance);

    protected override void OnModelCreating(ModelBuilder mb)
    {
        mb.Entity<Station>(e =>
        {
            e.HasIndex(s => s.Code).IsUnique();
        });

        mb.Entity<Category>(e =>
        {
            e.HasOne(c => c.Station).WithMany(s => s.Categories).HasForeignKey(c => c.StationId).OnDelete(DeleteBehavior.Cascade);
            e.HasOne(c => c.Parent).WithMany().HasForeignKey(c => c.ParentId).OnDelete(DeleteBehavior.Restrict);
            e.HasIndex(c => new { c.StationId, c.Code }).IsUnique();
        });

        mb.Entity<VirtualFolder>(e =>
        {
            e.HasOne(f => f.Station).WithMany(s => s.VirtualFolders).HasForeignKey(f => f.StationId).OnDelete(DeleteBehavior.Cascade);
            e.HasOne(f => f.Parent).WithMany().HasForeignKey(f => f.ParentId).OnDelete(DeleteBehavior.Restrict);
            e.HasIndex(f => new { f.StationId, f.Path }).IsUnique();
        });

        mb.Entity<VirtualFolderItem>(e =>
        {
            e.HasKey(x => new { x.VirtualFolderId, x.MediaItemId });
            e.HasOne(x => x.VirtualFolder).WithMany(f => f.Items).HasForeignKey(x => x.VirtualFolderId).OnDelete(DeleteBehavior.Cascade);
            e.HasOne(x => x.MediaItem).WithMany(m => m.Folders).HasForeignKey(x => x.MediaItemId).OnDelete(DeleteBehavior.Cascade);
            e.HasIndex(x => x.MediaItemId);
        });

        // Categories secondaires : la ligne part avec l'element ou avec la categorie. La suppression d'une categorie qui en porte est
        // refusee (MediaAdminService) ; la cascade sert a la suppression d'une station entiere.
        mb.Entity<MediaItemCategory>(e =>
        {
            e.HasKey(x => new { x.MediaItemId, x.CategoryId });
            e.HasOne(x => x.MediaItem).WithMany(m => m.SecondaryCategories).HasForeignKey(x => x.MediaItemId).OnDelete(DeleteBehavior.Cascade);
            e.HasOne(x => x.Category).WithMany().HasForeignKey(x => x.CategoryId).OnDelete(DeleteBehavior.Cascade);
            e.HasIndex(x => x.CategoryId);
        });

        mb.Entity<ScanRoot>(e =>
        {
            e.HasOne(r => r.Station).WithMany(s => s.ScanRoots).HasForeignKey(r => r.StationId).OnDelete(DeleteBehavior.Cascade);
            e.HasIndex(r => r.StationId);
        });

        mb.Entity<MediaItem>(e =>
        {
            e.HasOne(m => m.Station).WithMany().HasForeignKey(m => m.StationId).OnDelete(DeleteBehavior.Cascade);
            e.HasOne(m => m.Category).WithMany().HasForeignKey(m => m.CategoryId).OnDelete(DeleteBehavior.SetNull);
            e.HasIndex(m => new { m.StationId, m.FilePathHash }).IsUnique();
            e.HasIndex(m => new { m.StationId, m.ContentHash });
            e.HasIndex(m => new { m.StationId, m.Kind, m.CategoryId });
            e.HasIndex(m => new { m.StationId, m.Artist });
            e.HasIndex(m => new { m.StationId, m.Title });
            e.HasIndex(m => new { m.StationId, m.LastPlayedAt });
            e.HasIndex(m => new { m.StationId, m.AddedAt });
            e.HasIndex(m => new { m.StationId, m.IsMissing, m.IsEnabled });
            e.HasIndex(m => m.DuplicateOfId);
            // Marqueur « aucun » (contrat 1.37) : defaut 0 en base, pour qu'une image plus ancienne (secours, retour arriere) cree encore des elements.
            e.Property(m => m.NoIntro).HasDefaultValue(false);
            e.Property(m => m.NoOutro).HasDefaultValue(false);
            e.Property(m => m.NoSegue).HasDefaultValue(false);
            // L'index FULLTEXT sur SearchText est ajoute par la migration MariaDB (SQL brut, MariaDB seulement).
        });

        mb.Entity<ScanRun>(e =>
        {
            e.HasIndex(r => new { r.StationId, r.StartedAt });
        });

        mb.Entity<PlaylistEntryRow>(e =>
        {
            // Chaque playlist numerote ses lignes : deux stations ont les memes identifiants. Une cle sur l'identifiant seul refusait les lignes de la seconde.
            e.HasKey(r => new { r.StationId, r.Id });
            e.HasIndex(r => new { r.StationId, r.Sequence });
            e.HasIndex(r => new { r.StationId, r.Status });
        });

        mb.Entity<AirLock>(e =>
        {
            e.HasKey(l => l.StationId);
            e.Property(l => l.RowVersion).IsConcurrencyToken();
        });

        mb.Entity<AsRunEntry>(e =>
        {
            e.HasIndex(r => new { r.StationId, r.StartedAtUtc });
            e.HasIndex(r => new { r.StationId, r.ClientKey }).IsUnique();
        });

        mb.Entity<IncidentRow>(e =>
        {
            e.HasIndex(r => new { r.StationId, r.AtUtc });
        });

        mb.Entity<CartwallLayoutRow>(e =>
        {
            e.HasKey(r => r.StationId);
            e.Property(r => r.Json).HasColumnType(IsMySqlDesignTime ? "longtext" : "TEXT");
        });

        // --- Programmation musicale (jalon 6) ---
        mb.Entity<MusicTemplate>(e =>
        {
            e.HasIndex(t => new { t.StationId, t.Code }).IsUnique();
            e.HasMany(t => t.Slots).WithOne().HasForeignKey(s => s.MusicTemplateId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<MusicTemplateSlot>(e =>
        {
            e.HasIndex(s => new { s.MusicTemplateId, s.Position });
            e.OwnsOne(s => s.Source);
        });
        mb.Entity<Clock>(e =>
        {
            e.HasIndex(c => new { c.StationId, c.Code }).IsUnique();
            e.HasMany(c => c.Slots).WithOne().HasForeignKey(s => s.ClockId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<ClockSlot>(e =>
        {
            e.HasIndex(s => new { s.ClockId, s.Position });
            e.OwnsOne(s => s.Source);
            e.HasMany(s => s.Branches).WithOne().HasForeignKey(b => b.ClockSlotId).OnDelete(DeleteBehavior.Cascade);
            // Cas d'un creneau Condition (complement ADR-0011 du 2026-11-11) : charges avec le creneau par toute requete qui le materialise, sans Include a
            // ecrire. Une condition lue sans ses cas serait muette a l'antenne : aucun chemin de lecture ne doit pouvoir l'oublier.
            e.Navigation(s => s.Branches).AutoInclude();
        });
        mb.Entity<ClockSlotBranch>(e =>
        {
            e.HasIndex(b => new { b.ClockSlotId, b.Position });
            e.OwnsOne(b => b.Source);
        });
        mb.Entity<GridAssignment>(e =>
        {
            e.HasIndex(g => new { g.StationId, g.LogListId, g.DayOfWeek, g.Hour, g.Rotation }).IsUnique();
            e.HasOne<Clock>().WithMany().HasForeignKey(g => g.ClockId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<GridException>(e =>
        {
            e.HasIndex(g => new { g.StationId, g.Date });
            e.HasOne<Clock>().WithMany().HasForeignKey(g => g.ClockId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<LogList>(e => e.HasIndex(l => new { l.StationId, l.Code }).IsUnique());
        mb.Entity<AdCampaign>(e =>
        {
            e.HasIndex(c => new { c.StationId, c.EndDate });
            e.HasOne<MediaItem>().WithMany().HasForeignKey(c => c.MediaItemId).OnDelete(DeleteBehavior.Cascade);
            e.HasMany(c => c.Slots).WithOne().HasForeignKey(s => s.AdCampaignId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<AdCampaignSlot>(e => e.HasIndex(s => new { s.AdCampaignId, s.LogListId, s.DayOfWeek, s.Hour }).IsUnique());
        mb.Entity<RotationRules>(e => e.HasKey(r => r.StationId));
        mb.Entity<CategoryRule>(e =>
        {
            e.HasKey(r => r.CategoryId);
            e.HasOne<Category>().WithOne().HasForeignKey<CategoryRule>(r => r.CategoryId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<LogHourRow>(e =>
        {
            e.HasIndex(h => new { h.StationId, h.LogListId, h.HourStartUtc }).IsUnique();
            e.Property(h => h.ConflictsJson).HasColumnType(IsMySqlDesignTime ? "longtext" : "TEXT");
            e.HasMany(h => h.Entries).WithOne(r => r.LogHour).HasForeignKey(r => r.LogHourId).OnDelete(DeleteBehavior.Cascade);
            // Valeur en base : une image plus ancienne (flux de secours, retour arriere) cree des heures sans connaitre cette colonne (heure libre, contrat 1.29).
            e.Property(h => h.IsFree).HasDefaultValue(false);
            // Liste sans borne : une ligne retiree du log n'est jamais oubliee.
            e.Property(h => h.DroppedEntryIds).HasColumnType(IsMySqlDesignTime ? "longtext" : "TEXT");
        });
        mb.Entity<LogEntryRow>(e =>
        {
            e.HasIndex(r => new { r.LogHourId, r.Position });
            e.HasIndex(r => new { r.StationId, r.ScheduledAtUtc });
            e.HasIndex(r => r.MediaItemId);
        });

        // --- Evenements et actions (jalon 7) ---
        mb.Entity<EventRow>(e =>
        {
            e.HasIndex(r => new { r.StationId, r.Name }).IsUnique();
            e.Property(r => r.ActionsXml).HasColumnType(IsMySqlDesignTime ? "longtext" : "TEXT");
        });
        mb.Entity<TriggerBindingRow>(e =>
        {
            e.HasIndex(r => new { r.StationId, r.Kind });
            e.Property(r => r.ActionsXml).HasColumnType(IsMySqlDesignTime ? "longtext" : "TEXT");
        });
        mb.Entity<ActionListRow>(e =>
        {
            e.HasIndex(r => new { r.StationId, r.Name }).IsUnique();
            e.Property(r => r.Xml).HasColumnType(IsMySqlDesignTime ? "longtext" : "TEXT");
        });

        // --- Encodeurs et now-playing (jalon 8) ---
        mb.Entity<EncoderProfileRow>(e => e.HasIndex(r => new { r.StationId, r.Name }).IsUnique());
        mb.Entity<NowPlayingSettingsRow>(e => e.HasKey(r => r.StationId));

        // --- API : utilisateurs, audit, reglages (jalon 11) ---
        mb.Entity<UserRow>(e =>
        {
            e.HasIndex(u => u.Username).IsUnique();
            // Valeur en base : une image plus ancienne insere un compte sans connaitre cette colonne (ADR-0059).
            e.Property(u => u.IsSuperAdmin).HasDefaultValue(false);
        });
        // Regles des comptes (ADR-0059) : table a part, supprimees avec le compte.
        mb.Entity<UserPermissionRow>(e =>
        {
            e.HasIndex(r => new { r.UserId, r.Pattern, r.Station }).IsUnique();
            e.HasOne<UserRow>().WithMany().HasForeignKey(r => r.UserId).OnDelete(DeleteBehavior.Cascade);
        });
        // Double authentification (ADR-0056) : tables a part, supprimees avec le compte.
        mb.Entity<UserTotpRow>(e =>
        {
            e.HasKey(t => t.UserId);
            e.Property(t => t.UserId).ValueGeneratedNever();
            e.HasOne<UserRow>().WithOne().HasForeignKey<UserTotpRow>(t => t.UserId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<UserRecoveryCodeRow>(e =>
        {
            e.HasIndex(r => r.UserId);
            e.HasOne<UserRow>().WithMany().HasForeignKey(r => r.UserId).OnDelete(DeleteBehavior.Cascade);
        });
        // Sessions des postes (contrat 1.23) : supprimees avec le compte.
        mb.Entity<ApiSessionRow>(e =>
        {
            e.HasKey(s => s.Id);
            e.HasIndex(s => s.UserId);
            e.HasOne<UserRow>().WithMany().HasForeignKey(s => s.UserId).OnDelete(DeleteBehavior.Cascade);
        });
        mb.Entity<AuditRow>(e => { e.HasIndex(a => a.AtUtc); e.HasIndex(a => new { a.User, a.AtUtc }); });
        mb.Entity<ServerSettingRow>(e => e.HasKey(s => s.Key));

        // --- Piges sur S3 (ADR-0057) : pas de cle etrangere, une station supprimee ne doit pas faire oublier ce qui reste dans le bucket ---
        mb.Entity<AircheckArchiveRow>(e => e.HasIndex(r => new { r.StationCode, r.LocalDate, r.Hour }).IsUnique());


        // --- Synchronisation des postes (contrat 1.14, ADR-0048) : une ligne par station et par domaine, sans cle etrangere (une station
        // supprimee laisse des versions orphelines inoffensives, et l'increment d'une suppression en cascade ne bute jamais sur la station).
        mb.Entity<SyncVersionRow>(e =>
        {
            e.ToTable("SyncVersions");
            e.HasKey(v => new { v.StationId, v.Domain });
        });
    }

    // ------------------------------------------------------------------
    // Utilitaires
    // ------------------------------------------------------------------

    public static string HashPath(string path)
    {
        string normalized = path.Replace('\\', '/').Trim();
        if (OperatingSystem.IsWindows()) normalized = normalized.ToLowerInvariant();
        return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(normalized)));
    }

    /// <summary>Texte de recherche : minuscules, sans accents, espaces simples.</summary>
    public static string NormalizeSearchText(params string?[] parts)
    {
        var sb = new StringBuilder();
        foreach (var p in parts)
        {
            if (string.IsNullOrWhiteSpace(p)) continue;
            foreach (char ch in p.Normalize(NormalizationForm.FormD))
            {
                var cat = System.Globalization.CharUnicodeInfo.GetUnicodeCategory(ch);
                if (cat == System.Globalization.UnicodeCategory.NonSpacingMark) continue;
                sb.Append(char.IsLetterOrDigit(ch) ? char.ToLowerInvariant(ch) : ' ');
            }
            sb.Append(' ');
        }
        var s = string.Join(' ', sb.ToString().Split(' ', StringSplitOptions.RemoveEmptyEntries));
        return s.Length > 768 ? s[..768] : s;
    }

    /// <summary>
    /// Cree le schema : migrations sur MariaDB, EnsureCreated sur SQLite (tests, essais) ; une base SQLite creee avant le contrat 1.14 recoit
    /// la table des versions de synchronisation, une base d'avant ADR-0053 celle des webhooks d'alerte, une base d'avant ADR-0057 celle des piges sur S3,
    /// une base d'avant le contrat 1.30 celle des cas des creneaux Condition, une base d'avant le contrat 1.33 celle des categories secondaires (EnsureCreated ne complete pas un schema existant).
    /// </summary>
    public async Task InitializeSchemaAsync(CancellationToken ct = default)
    {
        if (IsMySql) { await Database.MigrateAsync(ct); return; }
        await Database.EnsureCreatedAsync(ct);
        await Database.ExecuteSqlRawAsync(SyncVersionStore.SqliteCreateTable, ct);
        await Database.ExecuteSqlRawAsync(SqliteCreateAlertWebhooks, ct);
        await Database.ExecuteSqlRawAsync(SqliteCreateAircheckArchive, ct);
        await Database.ExecuteSqlRawAsync(SqliteCreateAircheckArchiveIndex, ct);
        foreach (string statement in SqliteCreateTotp) await Database.ExecuteSqlRawAsync(statement, ct);
        foreach (string statement in SqliteCreateIam) await Database.ExecuteSqlRawAsync(statement, ct);
        await Database.ExecuteSqlRawAsync("DELETE FROM \"UserPermissions\" WHERE \"Pattern\" LIKE 'assistant.%'", ct); // migration RemoveAssistant
        foreach (string statement in SqliteCreateSessions) await Database.ExecuteSqlRawAsync(statement, ct);
        foreach (string statement in SqliteCreateClockSlotBranches) await Database.ExecuteSqlRawAsync(statement, ct);
        foreach (string statement in SqliteCreateMediaItemCategories) await Database.ExecuteSqlRawAsync(statement, ct);
        await AddSqliteColumnIfMissingAsync("Users", nameof(UserRow.IsSuperAdmin), "INTEGER NOT NULL DEFAULT 0", ct);
        await AddSqliteColumnIfMissingAsync("Users", nameof(UserRow.IamStamp), "TEXT NULL", ct);
        await AddSqliteColumnIfMissingAsync("EncoderProfiles", nameof(EncoderProfileRow.RelayFromMount), "TEXT NULL", ct);
        foreach (string column in new[] { nameof(AsRunEntry.Author), nameof(AsRunEntry.Composer), nameof(AsRunEntry.Publisher), nameof(AsRunEntry.Label), nameof(AsRunEntry.Isrc) })
            await AddSqliteColumnIfMissingAsync("AsRun", column, "TEXT NULL", ct);
        await AddSqliteColumnIfMissingAsync("AsRun", nameof(AsRunEntry.ItemDurationMs), "INTEGER NULL", ct);
        await AddSqliteColumnIfMissingAsync("LogHours", nameof(LogHourRow.IsFree), "INTEGER NOT NULL DEFAULT 0", ct); // migration LogHourFree (heure libre)
        await AddSqliteColumnIfMissingAsync("LogHours", nameof(LogHourRow.LoadedVersion), "INTEGER NULL", ct); // migration LogHourLoadedVersion (recharger l'heure)
        await AddSqliteColumnIfMissingAsync("LogHours", nameof(LogHourRow.DroppedEntryIds), "TEXT NULL", ct);
        foreach (string column in new[] { nameof(MediaItem.NoIntro), nameof(MediaItem.NoOutro), nameof(MediaItem.NoSegue) })
            await AddSqliteColumnIfMissingAsync("MediaItems", column, "INTEGER NOT NULL DEFAULT 0", ct); // migration MediaItemNoMarkers (marqueur « aucun »)
        await RekeySqlitePlaylistAsync(ct);
    }

    /// <summary>
    /// Pendant SQLite de la migration PlaylistEntryStationKey : SQLite ne change pas la cle d'une table, elle se recopie, lignes et index compris, sous la forme que EnsureCreated
    /// donnerait a une base neuve. Sans effet sur une table deja a jour.
    /// </summary>
    private async Task RekeySqlitePlaylistAsync(CancellationToken ct)
    {
        const string table = "PlaylistEntries";
        await Database.OpenConnectionAsync(ct);
        try
        {
            var connection = Database.GetDbConnection();
            async Task<List<string>> ColumnsAsync(string filter)
            {
                await using var command = connection.CreateCommand();
                command.CommandText = $"SELECT name FROM pragma_table_info('{table}'){filter}";
                var names = new List<string>();
                await using var reader = await command.ExecuteReaderAsync(ct);
                while (await reader.ReadAsync(ct)) names.Add(reader.GetString(0));
                return names;
            }
            if ((await ColumnsAsync(" WHERE pk > 0")).Count != 1) return;

            string[] statements = System.Text.RegularExpressions.Regex.Split(Database.GenerateCreateScript(), @";\s*\r?\n");
            string create = statements.Single(s => s.Contains($"CREATE TABLE \"{table}\"", StringComparison.Ordinal));
            var indexes = statements.Where(s => s.Contains($"ON \"{table}\"", StringComparison.Ordinal)).ToList();
            string columns = string.Join(", ", (await ColumnsAsync("")).Select(c => $"\"{c}\""));
            var steps = new List<string> { $"ALTER TABLE \"{table}\" RENAME TO \"{table}_ancienne\"" };
            // Les index gardent leur nom sur l'ancienne table jusqu'a sa suppression : ils se recreent apres.
            steps.Add(create);
            steps.Add($"INSERT INTO \"{table}\" ({columns}) SELECT {columns} FROM \"{table}_ancienne\"");
            steps.Add($"DROP TABLE \"{table}_ancienne\"");
            steps.AddRange(indexes);
            await using var transaction = await Database.BeginTransactionAsync(ct);
            foreach (string step in steps) await Database.ExecuteSqlRawAsync(step, ct);
            await transaction.CommitAsync(ct);
        }
        finally { await Database.CloseConnectionAsync(); }
    }

    /// <summary>
    /// Pendant SQLite des migrations MariaDB : EnsureCreated ne complete pas un schema existant. Une colonne facultative ajoutee a une base SQLite
    /// d'une version precedente (poste de developpement, essais).
    /// </summary>
    private async Task AddSqliteColumnIfMissingAsync(string table, string column, string definition, CancellationToken ct)
    {
        var connection = Database.GetDbConnection();
        bool wasClosed = connection.State != System.Data.ConnectionState.Open;
        if (wasClosed) await connection.OpenAsync(ct);
        try
        {
            bool present = false;
            await using (var command = connection.CreateCommand())
            {
                command.CommandText = $"SELECT 1 FROM pragma_table_info('{table}') WHERE name = '{column}'";
                present = await command.ExecuteScalarAsync(ct) is not null;
            }
            if (present) return;
            await using (var alter = connection.CreateCommand())
            {
                alter.CommandText = $"ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" {definition}";
                await alter.ExecuteNonQueryAsync(ct);
            }
        }
        finally { if (wasClosed) await connection.CloseAsync(); }
    }
}

public static class RadioDbOptions
{
    /// <summary>Version MariaDB de reference : 10.11 (LTS). Pas de connexion au moment de la configuration.</summary>
    public static readonly ServerVersion MariaDbVersion = new MariaDbServerVersion(new Version(10, 11, 0));

    public static DbContextOptions<RadioDbContext> Build(DbProvider provider, string connectionString, bool sensitiveLogging = false)
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        Configure(b, provider, connectionString);
        if (sensitiveLogging) b.EnableSensitiveDataLogging();
        return b.Options;
    }

    public static void Configure(DbContextOptionsBuilder b, DbProvider provider, string connectionString)
    {
        switch (provider)
        {
            case DbProvider.MariaDb:
                b.UseMySql(connectionString, MariaDbVersion, my =>
                {
                    my.EnableRetryOnFailure(5, TimeSpan.FromSeconds(2), null);
                    my.CommandTimeout(60);
                    my.MigrationsAssembly(typeof(RadioDbContext).Assembly.FullName);
                });
                break;
            case DbProvider.Sqlite:
                // Une connexion par contexte (jamais une SqliteConnection partagee entre fils), WAL et attente du verrou a l'ouverture.
                b.UseSqlite(connectionString).AddInterceptors(SqliteConnectionSetup.Instance);
                break;
            default:
                throw new ArgumentOutOfRangeException(nameof(provider));
        }
    }

    public static DbProvider ParseProvider(string? value) => value?.Trim().ToLowerInvariant() switch
    {
        null or "" or "mariadb" or "mysql" => DbProvider.MariaDb,
        "sqlite" => DbProvider.Sqlite,
        _ => throw new ArgumentException($"Fournisseur de base inconnu : {value}"),
    };
}

/// <summary>Fabrique utilisee par `dotnet ef` pour generer les migrations MariaDB, sans base disponible.</summary>
public sealed class RadioDbContextDesignTimeFactory : IDesignTimeDbContextFactory<RadioDbContext>
{
    public RadioDbContext CreateDbContext(string[] args)
    {
        string cs = Environment.GetEnvironmentVariable("RADIO_DB") ?? "Server=localhost;Port=3306;Database=radio;User=radio;Password=radio";
        return new RadioDbContext(RadioDbOptions.Build(DbProvider.MariaDb, cs));
    }
}
