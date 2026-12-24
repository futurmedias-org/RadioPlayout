using Microsoft.EntityFrameworkCore.Metadata;
using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class GridRotationLists : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropIndex(
                name: "IX_LogHours_StationId_HourStartUtc",
                table: "LogHours");

            migrationBuilder.DropIndex(
                name: "IX_GridAssignments_StationId_DayOfWeek_Hour",
                table: "GridAssignments");

            migrationBuilder.AddColumn<bool>(
                name: "IsManuallyEdited",
                table: "LogHours",
                type: "tinyint(1)",
                nullable: false,
                defaultValue: false);

            migrationBuilder.AddColumn<int>(
                name: "LogListId",
                table: "LogHours",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "LogListId",
                table: "GridExceptions",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "LogListId",
                table: "GridAssignments",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<string>(
                name: "Rotation",
                table: "GridAssignments",
                type: "varchar(16)",
                maxLength: 16,
                nullable: false,
                defaultValue: "")
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<int>(
                name: "LogListId",
                table: "Clocks",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.CreateTable(
                name: "LogLists",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    Code = table.Column<string>(type: "varchar(32)", maxLength: 32, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Name = table.Column<string>(type: "varchar(128)", maxLength: 128, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    InsertOffsetMin = table.Column<int>(type: "int", nullable: true),
                    SortOrder = table.Column<int>(type: "int", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_LogLists", x => x.Id);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateIndex(
                name: "IX_LogHours_StationId_LogListId_HourStartUtc",
                table: "LogHours",
                columns: new[] { "StationId", "LogListId", "HourStartUtc" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_GridAssignments_StationId_LogListId_DayOfWeek_Hour_Rotation",
                table: "GridAssignments",
                columns: new[] { "StationId", "LogListId", "DayOfWeek", "Hour", "Rotation" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_LogLists_StationId_Code",
                table: "LogLists",
                columns: new[] { "StationId", "Code" },
                unique: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropTable(
                name: "LogLists");

            migrationBuilder.DropIndex(
                name: "IX_LogHours_StationId_LogListId_HourStartUtc",
                table: "LogHours");

            migrationBuilder.DropIndex(
                name: "IX_GridAssignments_StationId_LogListId_DayOfWeek_Hour_Rotation",
                table: "GridAssignments");

            migrationBuilder.DropColumn(
                name: "IsManuallyEdited",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "LogListId",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "LogListId",
                table: "GridExceptions");

            migrationBuilder.DropColumn(
                name: "LogListId",
                table: "GridAssignments");

            migrationBuilder.DropColumn(
                name: "Rotation",
                table: "GridAssignments");

            migrationBuilder.DropColumn(
                name: "LogListId",
                table: "Clocks");

            migrationBuilder.CreateIndex(
                name: "IX_LogHours_StationId_HourStartUtc",
                table: "LogHours",
                columns: new[] { "StationId", "HourStartUtc" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_GridAssignments_StationId_DayOfWeek_Hour",
                table: "GridAssignments",
                columns: new[] { "StationId", "DayOfWeek", "Hour" },
                unique: true);
        }
    }
}
