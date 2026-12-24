using System;
using Microsoft.EntityFrameworkCore.Metadata;
using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class Scheduling : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<int>(
                name: "DaypartDaysMask",
                table: "MediaItems",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "DaypartHoursMask",
                table: "MediaItems",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.CreateTable(
                name: "CategoryRules",
                columns: table => new
                {
                    CategoryId = table.Column<int>(type: "int", nullable: false),
                    TitleSeparationMin = table.Column<int>(type: "int", nullable: true),
                    ArtistSeparationMin = table.Column<int>(type: "int", nullable: true),
                    MaxPerHour = table.Column<int>(type: "int", nullable: true)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_CategoryRules", x => x.CategoryId);
                    table.ForeignKey(
                        name: "FK_CategoryRules_Categories_CategoryId",
                        column: x => x.CategoryId,
                        principalTable: "Categories",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "Clocks",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    Code = table.Column<string>(type: "varchar(32)", maxLength: 32, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Name = table.Column<string>(type: "varchar(128)", maxLength: 128, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Color = table.Column<string>(type: "varchar(16)", maxLength: 16, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Notes = table.Column<string>(type: "varchar(1024)", maxLength: 1024, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    UpdatedAtUtc = table.Column<DateTime>(type: "datetime(6)", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_Clocks", x => x.Id);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "LogHours",
                columns: table => new
                {
                    Id = table.Column<long>(type: "bigint", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    HourStartUtc = table.Column<DateTime>(type: "datetime(6)", nullable: false),
                    ClockId = table.Column<int>(type: "int", nullable: true),
                    ClockName = table.Column<string>(type: "varchar(128)", maxLength: 128, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    GeneratedAtUtc = table.Column<DateTime>(type: "datetime(6)", nullable: false),
                    PlannedMs = table.Column<int>(type: "int", nullable: false),
                    DeltaMs = table.Column<int>(type: "int", nullable: false),
                    State = table.Column<int>(type: "int", nullable: false),
                    ConflictsJson = table.Column<string>(type: "longtext", nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4")
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_LogHours", x => x.Id);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "MusicTemplates",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    Code = table.Column<string>(type: "varchar(32)", maxLength: 32, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Name = table.Column<string>(type: "varchar(128)", maxLength: 128, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Notes = table.Column<string>(type: "varchar(1024)", maxLength: 1024, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    UpdatedAtUtc = table.Column<DateTime>(type: "datetime(6)", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_MusicTemplates", x => x.Id);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "RotationRules",
                columns: table => new
                {
                    StationId = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    ArtistSeparationMin = table.Column<int>(type: "int", nullable: false),
                    TitleSeparationMin = table.Column<int>(type: "int", nullable: false),
                    AlbumSeparationMin = table.Column<int>(type: "int", nullable: false),
                    NoConsecutiveSlow = table.Column<bool>(type: "tinyint(1)", nullable: false),
                    SlowEnergyMax = table.Column<int>(type: "int", nullable: false),
                    RandomWindowPercent = table.Column<int>(type: "int", nullable: false),
                    HourToleranceSec = table.Column<int>(type: "int", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_RotationRules", x => x.StationId);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "ClockSlots",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    ClockId = table.Column<int>(type: "int", nullable: false),
                    Position = table.Column<int>(type: "int", nullable: false),
                    Kind = table.Column<int>(type: "int", nullable: false),
                    Label = table.Column<string>(type: "varchar(64)", maxLength: 64, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    OffsetMs = table.Column<int>(type: "int", nullable: false),
                    Timing = table.Column<int>(type: "int", nullable: false),
                    MediaItemId = table.Column<long>(type: "bigint", nullable: true),
                    MusicTemplateId = table.Column<int>(type: "int", nullable: true),
                    Source_CategoryId = table.Column<int>(type: "int", nullable: true),
                    Source_VirtualFolderId = table.Column<int>(type: "int", nullable: true),
                    Source_YearFrom = table.Column<int>(type: "int", nullable: true),
                    Source_YearTo = table.Column<int>(type: "int", nullable: true),
                    Source_EnergyMin = table.Column<int>(type: "int", nullable: true),
                    Source_EnergyMax = table.Column<int>(type: "int", nullable: true),
                    Source_Genre = table.Column<string>(type: "varchar(64)", maxLength: 64, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Source_Mood = table.Column<string>(type: "varchar(32)", maxLength: 32, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    FillUntilMs = table.Column<int>(type: "int", nullable: true),
                    MaxItems = table.Column<int>(type: "int", nullable: true)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_ClockSlots", x => x.Id);
                    table.ForeignKey(
                        name: "FK_ClockSlots_Clocks_ClockId",
                        column: x => x.ClockId,
                        principalTable: "Clocks",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "GridAssignments",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    DayOfWeek = table.Column<int>(type: "int", nullable: false),
                    Hour = table.Column<int>(type: "int", nullable: false),
                    ClockId = table.Column<int>(type: "int", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_GridAssignments", x => x.Id);
                    table.ForeignKey(
                        name: "FK_GridAssignments_Clocks_ClockId",
                        column: x => x.ClockId,
                        principalTable: "Clocks",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "GridExceptions",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    Date = table.Column<DateOnly>(type: "date", nullable: false),
                    Hour = table.Column<int>(type: "int", nullable: true),
                    ClockId = table.Column<int>(type: "int", nullable: false),
                    Note = table.Column<string>(type: "varchar(256)", maxLength: 256, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4")
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_GridExceptions", x => x.Id);
                    table.ForeignKey(
                        name: "FK_GridExceptions_Clocks_ClockId",
                        column: x => x.ClockId,
                        principalTable: "Clocks",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "LogEntries",
                columns: table => new
                {
                    Id = table.Column<long>(type: "bigint", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    StationId = table.Column<int>(type: "int", nullable: false),
                    LogHourId = table.Column<long>(type: "bigint", nullable: false),
                    Position = table.Column<int>(type: "int", nullable: false),
                    MediaItemId = table.Column<long>(type: "bigint", nullable: true),
                    Kind = table.Column<int>(type: "int", nullable: false),
                    Title = table.Column<string>(type: "varchar(256)", maxLength: 256, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Artist = table.Column<string>(type: "varchar(256)", maxLength: 256, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    FilePath = table.Column<string>(type: "varchar(1024)", maxLength: 1024, nullable: false)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    DurationMs = table.Column<int>(type: "int", nullable: false),
                    CueInMs = table.Column<int>(type: "int", nullable: false),
                    CueOutMs = table.Column<int>(type: "int", nullable: true),
                    SegueMs = table.Column<int>(type: "int", nullable: true),
                    IntroEndMs = table.Column<int>(type: "int", nullable: true),
                    OutroStartMs = table.Column<int>(type: "int", nullable: true),
                    FadeOutMs = table.Column<int>(type: "int", nullable: false),
                    GainDb = table.Column<float>(type: "float", nullable: false),
                    Timing = table.Column<int>(type: "int", nullable: false),
                    FixedTimeUtc = table.Column<DateTime>(type: "datetime(6)", nullable: true),
                    ScheduledAtUtc = table.Column<DateTime>(type: "datetime(6)", nullable: false),
                    AirLengthMs = table.Column<int>(type: "int", nullable: false),
                    ClockSlotId = table.Column<int>(type: "int", nullable: true),
                    SourceLabel = table.Column<string>(type: "varchar(64)", maxLength: 64, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    Note = table.Column<string>(type: "varchar(256)", maxLength: 256, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
                    PlaylistEntryId = table.Column<long>(type: "bigint", nullable: true),
                    State = table.Column<int>(type: "int", nullable: false)
                },
                constraints: table =>
                {
                    table.PrimaryKey("PK_LogEntries", x => x.Id);
                    table.ForeignKey(
                        name: "FK_LogEntries_LogHours_LogHourId",
                        column: x => x.LogHourId,
                        principalTable: "LogHours",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateTable(
                name: "MusicTemplateSlots",
                columns: table => new
                {
                    Id = table.Column<int>(type: "int", nullable: false)
                        .Annotation("MySql:ValueGenerationStrategy", MySqlValueGenerationStrategy.IdentityColumn),
                    MusicTemplateId = table.Column<int>(type: "int", nullable: false),
                    Position = table.Column<int>(type: "int", nullable: false),
                    Label = table.Column<string>(type: "varchar(64)", maxLength: 64, nullable: true)
                        .Annotation("MySql:CharSet", "utf8mb4"),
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
                    table.PrimaryKey("PK_MusicTemplateSlots", x => x.Id);
                    table.ForeignKey(
                        name: "FK_MusicTemplateSlots_MusicTemplates_MusicTemplateId",
                        column: x => x.MusicTemplateId,
                        principalTable: "MusicTemplates",
                        principalColumn: "Id",
                        onDelete: ReferentialAction.Cascade);
                })
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.CreateIndex(
                name: "IX_Clocks_StationId_Code",
                table: "Clocks",
                columns: new[] { "StationId", "Code" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_ClockSlots_ClockId_Position",
                table: "ClockSlots",
                columns: new[] { "ClockId", "Position" });

            migrationBuilder.CreateIndex(
                name: "IX_GridAssignments_ClockId",
                table: "GridAssignments",
                column: "ClockId");

            migrationBuilder.CreateIndex(
                name: "IX_GridAssignments_StationId_DayOfWeek_Hour",
                table: "GridAssignments",
                columns: new[] { "StationId", "DayOfWeek", "Hour" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_GridExceptions_ClockId",
                table: "GridExceptions",
                column: "ClockId");

            migrationBuilder.CreateIndex(
                name: "IX_GridExceptions_StationId_Date",
                table: "GridExceptions",
                columns: new[] { "StationId", "Date" });

            migrationBuilder.CreateIndex(
                name: "IX_LogEntries_LogHourId_Position",
                table: "LogEntries",
                columns: new[] { "LogHourId", "Position" });

            migrationBuilder.CreateIndex(
                name: "IX_LogEntries_MediaItemId",
                table: "LogEntries",
                column: "MediaItemId");

            migrationBuilder.CreateIndex(
                name: "IX_LogEntries_StationId_ScheduledAtUtc",
                table: "LogEntries",
                columns: new[] { "StationId", "ScheduledAtUtc" });

            migrationBuilder.CreateIndex(
                name: "IX_LogHours_StationId_HourStartUtc",
                table: "LogHours",
                columns: new[] { "StationId", "HourStartUtc" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_MusicTemplates_StationId_Code",
                table: "MusicTemplates",
                columns: new[] { "StationId", "Code" },
                unique: true);

            migrationBuilder.CreateIndex(
                name: "IX_MusicTemplateSlots_MusicTemplateId_Position",
                table: "MusicTemplateSlots",
                columns: new[] { "MusicTemplateId", "Position" });
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropTable(
                name: "CategoryRules");

            migrationBuilder.DropTable(
                name: "ClockSlots");

            migrationBuilder.DropTable(
                name: "GridAssignments");

            migrationBuilder.DropTable(
                name: "GridExceptions");

            migrationBuilder.DropTable(
                name: "LogEntries");

            migrationBuilder.DropTable(
                name: "MusicTemplateSlots");

            migrationBuilder.DropTable(
                name: "RotationRules");

            migrationBuilder.DropTable(
                name: "Clocks");

            migrationBuilder.DropTable(
                name: "LogHours");

            migrationBuilder.DropTable(
                name: "MusicTemplates");

            migrationBuilder.DropColumn(
                name: "DaypartDaysMask",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "DaypartHoursMask",
                table: "MediaItems");
        }
    }
}
