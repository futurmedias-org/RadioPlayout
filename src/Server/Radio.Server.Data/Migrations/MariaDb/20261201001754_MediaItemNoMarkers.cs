using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class MediaItemNoMarkers : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<bool>(
                name: "NoIntro",
                table: "MediaItems",
                type: "tinyint(1)",
                nullable: false,
                defaultValue: false);

            migrationBuilder.AddColumn<bool>(
                name: "NoOutro",
                table: "MediaItems",
                type: "tinyint(1)",
                nullable: false,
                defaultValue: false);

            migrationBuilder.AddColumn<bool>(
                name: "NoSegue",
                table: "MediaItems",
                type: "tinyint(1)",
                nullable: false,
                defaultValue: false);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "NoIntro",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "NoOutro",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "NoSegue",
                table: "MediaItems");
        }
    }
}
