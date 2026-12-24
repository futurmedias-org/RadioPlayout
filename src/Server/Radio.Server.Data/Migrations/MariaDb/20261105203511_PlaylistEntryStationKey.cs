using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class PlaylistEntryStationKey : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropPrimaryKey(
                name: "PK_PlaylistEntries",
                table: "PlaylistEntries");

            migrationBuilder.AddPrimaryKey(
                name: "PK_PlaylistEntries",
                table: "PlaylistEntries",
                columns: new[] { "StationId", "Id" });
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropPrimaryKey(
                name: "PK_PlaylistEntries",
                table: "PlaylistEntries");

            migrationBuilder.AddPrimaryKey(
                name: "PK_PlaylistEntries",
                table: "PlaylistEntries",
                column: "Id");
        }
    }
}
