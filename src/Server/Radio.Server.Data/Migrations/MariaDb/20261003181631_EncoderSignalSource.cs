using Microsoft.EntityFrameworkCore.Migrations;

#nullable disable

namespace Radio.Server.Data.Migrations.MariaDb
{
    /// <inheritdoc />
    public partial class EncoderSignalSource : Migration
    {
        /// <inheritdoc />
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.AddColumn<int>(
                name: "SignalSource",
                table: "EncoderProfiles",
                type: "int",
                nullable: false,
                defaultValue: 0);
        }

        /// <inheritdoc />
        protected override void Down(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.DropColumn(
                name: "SignalSource",
                table: "EncoderProfiles");
        }
    }
}
