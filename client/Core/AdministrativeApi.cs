using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

// K17 versions are separate from the K3 patient version and allergy history.
public sealed record AdministrativeProfile(long Id, [property: JsonRequired] long Version,
    string? Sex, string? EthnicityCode, string? Ethnicity, string? ProvinceCode, string? Province,
    string? CommuneCode, string? Commune, string? OccupationCode, string? Occupation, string? AddressDetail,
    string? EmergencyName, string? EmergencyRelationship, string? EmergencyPhone)
{
    public override string ToString() => nameof(AdministrativeProfile);

    // Keep snapshots from retired catalogue versions if the user edited unrelated fields.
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
        Set("ethnicity_code", EthnicityCode, next.EthnicityCode);
        Set("province_code", ProvinceCode, next.ProvinceCode);
        Set("commune_code", CommuneCode, next.CommuneCode);
        Set("occupation_code", OccupationCode, next.OccupationCode);
        Set("address_detail", AddressDetail, next.AddressDetail);
        Set("emergency_name", EmergencyName, next.EmergencyName);
        Set("emergency_relationship", EmergencyRelationship, next.EmergencyRelationship);
        Set("emergency_phone", EmergencyPhone, next.EmergencyPhone);
        return changes;
    }
}

public sealed record AdministrativeSave([property: JsonRequired] long Version);

public sealed partial class ClinicApi
{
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
            new { before.Id, before.Version, patient }, NewKey(), ct);
        if (result.Version <= before.Version) throw new JsonException();
        return result;
    }
}
