using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class RotationPenalties : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<int>(
                name: "AlbumPenalty",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "ArtistPenalty",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "EnergyPenalty",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "MaxPenalty",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "TitlePenalty",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "TrackPenalty",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "TrackSeparationMin",
                table: "RotationRules",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "AlbumSeparationMin",
                table: "CategoryRules",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "MaxPenalty",
                table: "CategoryRules",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "TrackSeparationMin",
                table: "CategoryRules",
                type: "int",
                nullable: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "AlbumPenalty",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "ArtistPenalty",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "EnergyPenalty",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "MaxPenalty",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "TitlePenalty",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "TrackPenalty",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "TrackSeparationMin",
                table: "RotationRules");

            migrationBuilder.DropColumn(
                name: "AlbumSeparationMin",
                table: "CategoryRules");

            migrationBuilder.DropColumn(
                name: "MaxPenalty",
                table: "CategoryRules");

            migrationBuilder.DropColumn(
                name: "TrackSeparationMin",
                table: "CategoryRules");
        }
    }
}
