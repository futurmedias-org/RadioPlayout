using System;
using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class AirResume : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<DateTime>(
                name: "AirAnchorUtc",
                table: "PlaylistEntries",
                type: "datetime(6)",
                nullable: true);

            migrationBuilder.AddColumn<DateTime>(
                name: "AirStoppedAtUtc",
                table: "PlaylistEntries",
                type: "datetime(6)",
                nullable: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "AirAnchorUtc",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "AirStoppedAtUtc",
                table: "PlaylistEntries");
        }
    }
}
