using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

// Metadata only: no logo file access, changes to a printed document, or role assignments.
public sealed record ClinicProfile(string? Name, string? Address, string? Phone, string? LicenseNumber,
    string? MedicalLead, string? LogoPath, [property: JsonRequired] long Version)
{
    public override string ToString() => nameof(ClinicProfile);
}
public sealed record DoctorAccount(long UserId, string DisplayName, [property: JsonRequired] bool Active);
internal sealed record DoctorDirectory(DoctorAccount[] Items);
public sealed record PractitionerProfile(long UserId, string? PrintName, string? ProfessionalTitle,
    string? LicenseNumber, string? Scope, string? IssuedOn, string? IssuedAt, [property: JsonRequired] long Version)
{
    public override string ToString() => nameof(PractitionerProfile);
}

public sealed partial class ClinicApi
{
    private void RequireManager()
    {
        if (!User.Roles.Contains("manager")) throw new ClinicProblem(403, null);
    }

    public async Task<ClinicProfile> ReadClinicAsync(CancellationToken ct)
    {
        RequireManager();
        var data = await session.CallAsync<ClinicProfile>(HttpMethod.Get, "clinic-profile", null, null, ct);
        if (data.Version < 0 || (data.Version > 0 && string.IsNullOrWhiteSpace(data.Name))) throw new JsonException();
        return data;
    }

    public async Task<DoctorAccount[]> DoctorsAsync(CancellationToken ct)
    {
        RequireManager();
        var data = await session.CallAsync<DoctorDirectory>(HttpMethod.Get, "practitioners", null, null, ct);
        if (data.Items is null || data.Items.Any(item => item.UserId <= 0 || string.IsNullOrWhiteSpace(item.DisplayName)))
            throw new JsonException();
        return data.Items;
    }

    public async Task<PractitionerProfile> PractitionerAsync(long id, CancellationToken ct)
    {
        RequireManager();
        var data = await session.CallAsync<PractitionerProfile>(HttpMethod.Get,
            "users/practitioner?user_id=" + Number(id), null, null, ct);
        if (data.UserId != id || data.Version < 0) throw new JsonException();
        return data;
    }

    public Task<AdministrativeSave> SaveClinicAsync(ClinicProfile data, string reason, CancellationToken ct)
    {
        RequireManager();
        if (string.IsNullOrWhiteSpace(data.Name)) throw FieldError("name", "Nhập tên phòng khám.");
        if (!ClinicRules.ValidReason(reason)) throw FieldError("reason", "Nhập lý do từ 1 đến 500 ký tự.");
        return SavePracticeAsync("clinic-profile", data.Version, new Dictionary<string, object?>
        {
            ["name"] = data.Name, ["address"] = data.Address, ["phone"] = data.Phone,
            ["license_number"] = data.LicenseNumber, ["medical_lead"] = data.MedicalLead,
            ["logo_path"] = data.LogoPath, ["reason"] = reason.Trim()
        }, ct);
    }

    public Task<AdministrativeSave> SavePractitionerAsync(PractitionerProfile data, CancellationToken ct)
    {
        RequireManager();
        if (data.UserId <= 0) throw FieldError("user_id", "Chọn bác sĩ.");
        if (data.IssuedOn is not null && !DateOnly.TryParseExact(data.IssuedOn, "yyyy-MM-dd",
            CultureInfo.InvariantCulture, DateTimeStyles.None, out _))
            throw FieldError("issued_on", "Nhập ngày cấp theo dạng YYYY-MM-DD.");
        return SavePracticeAsync("users/practitioner", data.Version, new Dictionary<string, object?>
        {
            ["user_id"] = data.UserId, ["print_name"] = data.PrintName, ["professional_title"] = data.ProfessionalTitle,
            ["license_number"] = data.LicenseNumber, ["scope"] = data.Scope,
            ["issued_on"] = data.IssuedOn, ["issued_at"] = data.IssuedAt
        }, ct);
    }

    private static ClinicProblem FieldError(string field, string message) =>
        new(422, new ApiProblem { Field = field, Message = message });

    private async Task<AdministrativeSave> SavePracticeAsync(string path, long version,
        Dictionary<string, object?> body, CancellationToken ct)
    {
        body["expected_version"] = version;
        var receipt = await session.CallAsync<AdministrativeSave>(HttpMethod.Patch, path, body, NewKey(), ct);
        if (receipt.Version <= 0 || receipt.Version <= version) throw new JsonException();
        return receipt;
    }
}
