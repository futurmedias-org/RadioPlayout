using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class MetadataMount : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<string>(
                name: "MetadataMount",
                table: "EncoderProfiles",
                type: "varchar(128)",
                maxLength: 128,
                nullable: true)
                .Annotation("MySql:CharSet", "utf8mb4");
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "MetadataMount",
                table: "EncoderProfiles");
        }
    }
}
