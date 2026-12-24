using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class VoiceSlots : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<int>(
                name: "VoiceSlotMs",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<long>(
                name: "VoiceSlotPrevEntryId",
                table: "LogEntries",
                type: "bigint",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "VoiceSlotPrevFadeOutMs",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "VoiceSlotPrevIntroEndMs",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "VoiceSlotPrevSegueMs",
                table: "LogEntries",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "DurationMs",
                table: "ClockSlots",
                type: "int",
                nullable: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "VoiceSlotMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "VoiceSlotPrevEntryId",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "VoiceSlotPrevFadeOutMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "VoiceSlotPrevIntroEndMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "VoiceSlotPrevSegueMs",
                table: "LogEntries");

            migrationBuilder.DropColumn(
                name: "DurationMs",
                table: "ClockSlots");
        }
    }
}
