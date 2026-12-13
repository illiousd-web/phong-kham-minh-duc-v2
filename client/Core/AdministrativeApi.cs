using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

// K17 versions are separate from the K3 patient version and K1 account state.
public sealed record AdministrativeProfile(long Id, [property: JsonRequired] long Version,
    string? Sex, string? DocumentType, string? DocumentNumber, string? EthnicityCode, string? Ethnicity,
    string? ProvinceCode, string? Province, string? CommuneCode, string? Commune, string? OfficialCommuneCode,
    string? OccupationCode, string? Occupation, string? Workplace, string? AddressDetail)
{
    public override string ToString() => nameof(AdministrativeProfile);

    // Omit unchanged fields, notably names frozen against previous catalogue versions.
    // Null dictionary entries serialize as explicit deletions, not missing properties.
    internal Dictionary<string, string?> Changes(AdministrativeProfile next)
    {
        if (Id != next.Id || Version != next.Version) throw new ArgumentException();
        Dictionary<string, string?> changes = [];
        void Set(string key, string? before, string? after)
        {
            if (after != before) changes.Add(key, after);
        }
        Set("sex", Sex, next.Sex);
        Set("document_type", DocumentType, next.DocumentType);
        // The editor clears the input on type change. Even a deliberately retyped
        // identical number must be sent explicitly with the new type.
        if (DocumentType != next.DocumentType && next.DocumentNumber is not null)
            changes["document_number"] = next.DocumentNumber;
        else Set("document_number", DocumentNumber, next.DocumentNumber);
        Set("ethnicity_code", EthnicityCode, next.EthnicityCode);
        Set("province_code", ProvinceCode, next.ProvinceCode);
        Set("commune_code", CommuneCode, next.CommuneCode);
        Set("occupation_code", OccupationCode, next.OccupationCode);
        if (next.OccupationCode is null)
        {
            if (OccupationCode is not null && next.Occupation is not null)
                changes["occupation"] = next.Occupation;
            else Set("occupation", Occupation, next.Occupation);
        }
        Set("workplace", Workplace, next.Workplace);
        Set("address_detail", AddressDetail, next.AddressDetail);
        return changes;
    }
}

public sealed record DocumentMatch(long Id, string Code, string FullName, string? BirthDate, string? Phone,
    string? DocumentType, string? DocumentMasked)
{
    public override string ToString() => nameof(DocumentMatch);
    public Patient Patient => new(Id, Code, FullName, BirthDate, Phone, null, null);
    public string Masked => "••••" + (DocumentMasked is { Length: > 4 } s ? s[^4..] : "");
}

public sealed record AdministrativeSave(long Id, [property: JsonRequired] long Version, string[] Warnings);
public sealed record PractitionerProfile(long UserId, [property: JsonRequired] long Version,
    string? PrintName, string? ProfessionalTitle, string? LicenseNumber, string[] Scopes, string[] AllowedScopes)
{
    public override string ToString() => nameof(PractitionerProfile);
}

public sealed partial class ClinicApi
{
    public Task<PageResult<DocumentMatch>> SearchDocumentAsync(string number, long? after, CancellationToken ct) =>
        session.CallAsync<PageResult<DocumentMatch>>(HttpMethod.Post, "patients/document-search",
            new { document_number = number.Trim(), after, limit = 30 }, null, ct);

    public async Task<AdministrativeProfile> AdministrativeAsync(long id, CancellationToken ct)
    {
        var data = await session.CallAsync<AdministrativeProfile>(HttpMethod.Get,
            "patients/administrative?id=" + Number(id), null, null, ct);
        if (data.Id != id || data.Version < 0) throw new JsonException();
        return data;
    }

    public async Task<AdministrativeSave> SaveAdministrativeAsync(AdministrativeProfile before,
        AdministrativeProfile next, CancellationToken ct)
    {
        var patient = before.Changes(next);
        if (patient.Count == 0) throw new ArgumentException();
        var result = await session.CallAsync<AdministrativeSave>(HttpMethod.Patch, "patients/administrative",
            new { before.Id, before.Version, patient }, null, ct);
        if (result.Id != before.Id || result.Version < before.Version || result.Warnings is null)
            throw new JsonException();
        return result;
    }

    public Task<PractitionerProfile> PractitionerAsync(long id, CancellationToken ct) =>
        PractitionerCall(HttpMethod.Get, id, null, ct);

    public Task<PractitionerProfile> SavePractitionerAsync(PractitionerProfile before, string? name,
        string? title, string? license, string[] scopes, CancellationToken ct)
    {
        Dictionary<string, object?> body = new() { ["user_id"] = before.UserId, ["version"] = before.Version };
        if (name != before.PrintName) body["print_name"] = name;
        if (title != before.ProfessionalTitle) body["professional_title"] = title;
        if (license != before.LicenseNumber) body["license_number"] = license;
        if (!scopes.ToHashSet().SetEquals(before.Scopes)) body["scopes"] = scopes;
        if (body.Count == 2 || scopes.Except(before.AllowedScopes).Any()) throw new ArgumentException();
        return PractitionerCall(HttpMethod.Patch, before.UserId, body, ct);
    }

    private async Task<PractitionerProfile> PractitionerCall(HttpMethod method, long id, object? body, CancellationToken ct)
    {
        var data = await session.CallAsync<PractitionerProfile>(method, "users/practitioner" +
            (method == HttpMethod.Get ? "?user_id=" + Number(id) : ""), body, null, ct);
        if (data.UserId != id || data.Version < 0 || data.Scopes is null || data.AllowedScopes is not { Length: > 0 } ||
            data.Scopes.Except(data.AllowedScopes).Any()) throw new JsonException();
        return data;
    }
}
