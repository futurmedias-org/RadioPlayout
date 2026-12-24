using System;
using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class HourAuditListeners : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<DateTime>(
                name: "EditedAtUtc",
                table: "LogHours",
                type: "datetime(6)",
                nullable: true);

            migrationBuilder.AddColumn<string>(
                name: "EditedBy",
                table: "LogHours",
                type: "varchar(128)",
                maxLength: 128,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<string>(
                name: "EditedFrom",
                table: "LogHours",
                type: "varchar(128)",
                maxLength: 128,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");

            migrationBuilder.AddColumn<int>(
                name: "Version",
                table: "LogHours",
                type: "int",
                nullable: false,
                defaultValue: 0);

            migrationBuilder.AddColumn<int>(
                name: "ListenersEnd",
                table: "AsRun",
                type: "int",
                nullable: true);

            migrationBuilder.AddColumn<int>(
                name: "ListenersStart",
                table: "AsRun",
                type: "int",
                nullable: true);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "EditedAtUtc",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "EditedBy",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "EditedFrom",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "Version",
                table: "LogHours");

            migrationBuilder.DropColumn(
                name: "ListenersEnd",
                table: "AsRun");

            migrationBuilder.DropColumn(
                name: "ListenersStart",
                table: "AsRun");
        }
    }
}
