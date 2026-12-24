using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class VoiceOverlay : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<float>(
                name: "DuckDb",
                table: "PlaylistEntries",
                type: "float",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "DuckDownMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "DuckUpMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "OverlayCueInMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "OverlayCueOutMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<float>(
                name: "OverlayDuckDb",
                table: "PlaylistEntries",
                type: "float",
                nullable: false,
                defaultValue: 0f);

            migrationBuilder.AddColumn<int>(
                name: "OverlayDuckDownMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "OverlayDuckUpMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "OverlayDurationMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<string>(
                name: "OverlayFilePath",
                table: "PlaylistEntries",
                type: "varchar(1024)",
                maxLength: 1024,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<float>(
                name: "OverlayGainDb",
                table: "PlaylistEntries",
                type: "float",
                nullable: false,
                defaultValue: 0f);

            migrationBuilder.AddColumn<long>(
                name: "OverlayMediaItemId",
                table: "PlaylistEntries",
                type: "bigint",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "OverlayOffsetMs",
                table: "PlaylistEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<string>(
                name: "OverlayTitle",
                table: "PlaylistEntries",
                type: "varchar(256)",
                maxLength: 256,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<float>(
                name: "DuckDb",
                table: "LogEntries",
                type: "float",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "DuckDownMs",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "DuckUpMs",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "OverlayCueInMs",
                table: "LogEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "OverlayCueOutMs",
                table: "LogEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<float>(
                name: "OverlayDuckDb",
                table: "LogEntries",
                type: "float",
                nullable: false,
                defaultValue: 0f);

            migrationBuilder.AddColumn<int>(
                name: "OverlayDuckDownMs",
                table: "LogEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "OverlayDuckUpMs",
                table: "LogEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "OverlayDurationMs",
                table: "LogEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<string>(
                name: "OverlayFilePath",
                table: "LogEntries",
                type: "varchar(1024)",
                maxLength: 1024,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<float>(
                name: "OverlayGainDb",
                table: "LogEntries",
                type: "float",
                nullable: false,
                defaultValue: 0f);

            migrationBuilder.AddColumn<long>(
                name: "OverlayMediaItemId",
                table: "LogEntries",
                type: "bigint",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "OverlayOffsetMs",
                table: "LogEntries",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<string>(
                name: "OverlayTitle",
                table: "LogEntries",
                type: "varchar(256)",
                maxLength: 256,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "DuckDb",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "DuckDownMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "DuckUpMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayCueInMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayCueOutMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDuckDb",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDuckDownMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDuckUpMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDurationMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayFilePath",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayGainDb",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayMediaItemId",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayOffsetMs",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "OverlayTitle",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "DuckDb",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "DuckDownMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "DuckUpMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayCueInMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayCueOutMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDuckDb",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDuckDownMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDuckUpMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayDurationMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayFilePath",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayGainDb",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayMediaItemId",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayOffsetMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "OverlayTitle",
                table: "LogEntries");
        }
    }
}
