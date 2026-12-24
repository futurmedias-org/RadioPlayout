using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class MusicSequences : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<int>(
                name: "Block",
                table: "MusicTemplateSlots",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "MusicTemplateId",
                table: "LogHours",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<string>(
                name: "MusicTemplateName",
                table: "LogHours",
                type: "varchar(128)",
                maxLength: 128,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<int>(
                name: "MusicTemplateId",
                table: "GridExceptions",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "MusicTemplateId",
                table: "GridAssignments",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "Block",
                table: "ClockSlots",
                type: "int",
                nullable: false,
                defaultValue: 0);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "Block",
                table: "MusicTemplateSlots");

            migrationBuilder.DropColumn(
                name: "MusicTemplateId",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "MusicTemplateName",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "MusicTemplateId",
                table: "GridExceptions");

            migrationBuilder.DropColumn(
                name: "MusicTemplateId",
                table: "GridAssignments");

            migrationBuilder.DropColumn(
                name: "Block",
                table: "ClockSlots");
        }
    }
}
