using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class CuesExtended : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<int>(
                name: "AnchorMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "AutoHookInMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "AutoHookOutMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "HookFadeMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "HookInMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "HookOutMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "Intro2Ms",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "Intro3Ms",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "LoopInMs",
                table: "MediaItems",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "LoopOutMs",
                table: "MediaItems",
                type: "int",
                nullable: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "AnchorMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "AutoHookInMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "AutoHookOutMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "HookFadeMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "HookInMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "HookOutMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "Intro2Ms",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "Intro3Ms",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "LoopInMs",
                table: "MediaItems");

            migrationBuilder.DropColumn(
                name: "LoopOutMs",
                table: "MediaItems");
        }
    }
}
