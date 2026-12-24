using Microsoft.EntityFrameworkCore.Metadata;
using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class ClockSlotBranches : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.CreateTable(
                name: "ClockSlotBranches",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    ClockSlotId = table.Column<int>(type: "int", nullable: false),
                    Position = table.Column<int>(type: "int", nullable: false),
                    Label = table.Column<string>(type: "varchar(64)", maxLength: 64, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    DaysMask = table.Column<int>(type: "int", nullable: false),
                    FromMinute = table.Column<int>(type: "int", nullable: false),
                    ToMinute = table.Column<int>(type: "int", nullable: false),
                    Kind = table.Column<int>(type: "int", nullable: true),
                    MediaItemId = table.Column<long>(type: "bigint", nullable: true),
                    Source_CategoryId = table.Column<int>(type: "int", nullable: true),
                    Source_VirtualFolderId = table.Column<int>(type: "int", nullable: true),
                    Source_YearFrom = table.Column<int>(type: "int", nullable: true),
                    Source_YearTo = table.Column<int>(type: "int", nullable: true),
                    Source_EnergyMin = table.Column<int>(type: "int", nullable: true),
                    Source_EnergyMax = table.Column<int>(type: "int", nullable: true),
                    Source_Genre = table.Column<string>(type: "varchar(64)", maxLength: 64, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Source_Mood = table.Column<string>(type: "varchar(32)", maxLength: 32, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4")
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_ClockSlotBranches", x => x.Id);
                    table.ForeignKey(
                        name: "FK_ClockSlotBranches_ClockSlots_ClockSlotId",
                        column: x => x.ClockSlotId,
                        principalTable: "ClockSlots",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateIndex(
                name: "IX_ClockSlotBranches_ClockSlotId_Position",
                table: "ClockSlotBranches",
                columns: new[] { "ClockSlotId", "Position" });
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropTable(
                name: "ClockSlotBranches");
        }
    }
}
