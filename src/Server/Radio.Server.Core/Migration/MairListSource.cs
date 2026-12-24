using System.Globalization;
using System.Runtime.CompilerServices;
using MySqlConnector;

namespace Radio.Server.Core.Migration;

/// <summary>Lecture de la base mAirList (MariaDB / MySQL) : requetes simples, aucune ecriture. La chaine de connexion designe la base source (ex. mairlist_src).</summary>
public sealed class MairListSource : IMairListSource
{
    private readonly string _connectionString;
    public MairListSource(string connectionString) => _connectionString = connectionString;

    public async Task<MairListSnapshot> LoadAsync(CancellationToken ct = default)
    {
        await using var c = new MySqlConnection(_connectionString);
        await c.OpenAsync(ct);
        var s = new MairListSnapshot();
        await ReadAsync(c, "SELECT idx, parent, name FROM folders", r => s.Folders.Add(new MlFolder(r.GetInt64(0), r.IsDBNull(1) ? null : r.GetInt64(1), Str(r, 2))), ct);
        await ReadAsync(c, "SELECT idx, name, defaultLocation FROM storages", r => s.Storages.Add(new MlStorage(r.GetInt64(0), Str(r, 1), Str(r, 2))), ct);
        await ReadAsync(c, "SELECT idx, title, artist, type, duration, totalduration, amplification, comment, storage, filename, xmldata, created FROM items",
            r => s.Items.Add(new MlItem(r.GetInt64(0), Str(r, 1), Str(r, 2), Str(r, 3), Dbl(r, 4), Dbl(r, 5), Dbl(r, 6), NStr(r, 7), r.IsDBNull(8) ? null : r.GetInt64(8), NStr(r, 9), NStr(r, 10), r.IsDBNull(11) ? null : r.GetDateTime(11))), ct);
        await ReadAsync(c, "SELECT item, folder FROM item_folders", r => s.ItemFolders.Add(new MlItemFolder(r.GetInt64(0), r.GetInt64(1))), ct);
        await ReadAsync(c, "SELECT item, type, value FROM item_cuemarkers WHERE value IS NOT NULL", r => s.Cues.Add(new MlCue(r.GetInt64(0), Str(r, 1), r.GetDouble(2))), ct);
        await ReadAsync(c, "SELECT item, name, value FROM item_attributes WHERE value IS NOT NULL", r => s.Attributes.Add(new MlAttribute(r.GetInt64(0), Str(r, 1), Str(r, 2))), ct);
        await ReadAsync(c, "SELECT item, hours, not_before, not_after FROM item_restrictions", r => s.Restrictions.Add(new MlRestriction(r.GetInt64(0), Str(r, 1), r.IsDBNull(2) ? null : r.GetDateTime(2), r.IsDBNull(3) ? null : r.GetDateTime(3))), ct);
        await ReadAsync(c, "SELECT name, value FROM config", r => s.Config.Add(new MlConfig(Str(r, 0), Str(r, 1))), ct);
        await ReadAsync(c, "SELECT folder, name, value FROM folder_config", r => s.FolderConfig.Add(new MlFolderConfig(r.GetInt64(0), Str(r, 1), Str(r, 2))), ct);
        await ReadAsync(c, "SELECT idx, name, target_duration FROM subplaylists", r => s.Subplaylists.Add(new MlSubplaylist(r.GetInt64(0), Str(r, 1), r.IsDBNull(2) ? 0 : (int)r.GetInt64(2))), ct);
        await ReadAsync(c, "SELECT idx, name, xmldata FROM templates", r => s.Templates.Add(new MlTemplate(r.GetInt64(0), Str(r, 1), Str(r, 2))), ct);
        await ReadAsync(c, "SELECT idx, name, xmldata FROM musictemplates", r => s.MusicTemplates.Add(new MlTemplate(r.GetInt64(0), Str(r, 1), Str(r, 2))), ct);
        await ReadAsync(c, "SELECT subplaylist, `condition`, weekday, hour, template FROM template_assignment", r => s.TemplateAssignments.Add(new MlAssignment(r.GetInt64(0), Str(r, 1), (int)r.GetInt64(2), (int)r.GetInt64(3), r.GetInt64(4))), ct);
        await ReadAsync(c, "SELECT subplaylist, `condition`, weekday, hour, template FROM musictemplate_assignment", r => s.MusicTemplateAssignments.Add(new MlAssignment(r.GetInt64(0), Str(r, 1), (int)r.GetInt64(2), (int)r.GetInt64(3), r.GetInt64(4))), ct);
        await ReadAsync(c, "SELECT item, campaign, description, priority, not_before, not_after, enabled FROM item_campaigns",
            r => s.Campaigns.Add(new MlCampaign(r.GetInt64(0), r.GetInt64(1), NStr(r, 2), r.IsDBNull(3) ? 0 : (int)r.GetInt64(3), r.IsDBNull(4) ? null : r.GetDateTime(4), r.IsDBNull(5) ? null : r.GetDateTime(5), !r.IsDBNull(6) && r.GetInt64(6) != 0)), ct);
        await ReadAsync(c, "SELECT item, campaign, weekday, hour, block FROM item_campaign_entries", r => s.CampaignEntries.Add(new MlCampaignEntry(r.GetInt64(0), r.GetInt64(1), (int)r.GetInt64(2), (int)r.GetInt64(3), (int)r.GetInt64(4))), ct);
        return s;
    }

    public async IAsyncEnumerable<MlPlayLog> PlayLogAsync(DateTime? fromLocal, [EnumeratorCancellation] CancellationToken ct = default)
    {
        await using var c = new MySqlConnection(_connectionString);
        await c.OpenAsync(ct);
        await using var cmd = c.CreateCommand();
        cmd.CommandText = "SELECT starttime, studio, item, uniqueid, duration, listeners_start, listeners_stop FROM playlistlog" + (fromLocal is null ? "" : " WHERE starttime >= @from") + " ORDER BY starttime";
        cmd.CommandTimeout = 0;
        if (fromLocal is { } f) cmd.Parameters.AddWithValue("@from", f);
        await using var r = await cmd.ExecuteReaderAsync(ct);
        while (await r.ReadAsync(ct))
        {
            if (r.IsDBNull(0)) continue;
            yield return new MlPlayLog(r.GetDateTime(0), NStr(r, 1), r.IsDBNull(2) ? null : r.GetInt64(2), NStr(r, 3), Dbl(r, 4), r.IsDBNull(5) ? null : r.GetInt64(5), r.IsDBNull(6) ? null : r.GetInt64(6));
        }
    }

    private static async Task ReadAsync(MySqlConnection c, string sql, Action<MySqlDataReader> row, CancellationToken ct)
    {
        await using var cmd = c.CreateCommand();
        cmd.CommandText = sql;
        cmd.CommandTimeout = 0;
        await using var r = await cmd.ExecuteReaderAsync(ct);
        while (await r.ReadAsync(ct)) row(r);
    }

    private static string Str(MySqlDataReader r, int i) => r.IsDBNull(i) ? "" : r.GetValue(i) switch { string s => s, byte[] b => System.Text.Encoding.UTF8.GetString(b), var v => Convert.ToString(v, CultureInfo.InvariantCulture) ?? "" };
    private static string? NStr(MySqlDataReader r, int i) => r.IsDBNull(i) ? null : Str(r, i);
    private static double? Dbl(MySqlDataReader r, int i) => r.IsDBNull(i) ? null : Convert.ToDouble(r.GetValue(i), CultureInfo.InvariantCulture);
}
