using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class ScreenSlots : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<string>(
                name: "Screen",
                table: "PlaylistEntries",
                type: "varchar(128)",
                maxLength: 128,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<int>(
                name: "ScreenListId",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<string>(
                name: "ScreenName",
                table: "LogEntries",
                type: "varchar(128)",
                maxLength: 128,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<int>(
                name: "LogListId",
                table: "ClockSlots",
                type: "int",
                nullable: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "Screen",
                table: "PlaylistEntries");

            migrationBuilder.DropColumn(
                name: "ScreenListId",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "ScreenName",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "LogListId",
                table: "ClockSlots");
        }
    }
}
