using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record Drug(string Code, string Name, IReadOnlyList<string> Ingredients, string Strength,
                          long Revision, bool IngredientsVerified)
{
    [JsonIgnore] public bool Verified => IngredientsVerified && Ingredients is { Count: > 0 }
        && !Ingredients.Any(string.IsNullOrWhiteSpace);
    [JsonIgnore] public string IngredientsText => Ingredients is not { Count: > 0 } ? "Thiếu hoạt chất"
        : (Verified ? "Hoạt chất: " : "Chưa xác minh hoạt chất: ") + string.Join("; ", Ingredients);
}

public sealed record RxLine(Drug Drug, string Dosage, string Quantity);

internal sealed record RxRequest(string DrugCode, string Dosage, int Quantity);
internal sealed record RxSnapshot(string DrugCode, string Name, string[] Ingredients, string Strength,
                                 string Dosage, int Quantity, long CatalogRevision)
{
    // K8 preserves the old product on read. Never present a new formulation as that snapshot.
    internal bool Matches(Drug drug) => drug.Verified && DrugCode == drug.Code && CatalogRevision == drug.Revision
        && Name == drug.Name && Strength == drug.Strength && Ingredients.SequenceEqual(drug.Ingredients);
}

internal sealed record RxRead(long VisitId, long Version, RxSnapshot[] Items);
internal sealed record RxBlock(int Line, string DrugCode, string Name, bool MatchedName, string[] MatchedIngredients);

public sealed partial class ClinicApi
{
    internal Task<PageResult<Drug>> SearchDrugsAsync(string query, string? after, CancellationToken ct) =>
        session.CallAsync<PageResult<Drug>>(HttpMethod.Get, "drugs?q=" + Uri.EscapeDataString(query)
            + (after is null ? "" : "&after=" + Uri.EscapeDataString(after)), null, null, ct);

    internal Task<RxRead> ReadPrescriptionAsync(long id, CancellationToken ct) =>
        session.CallAsync<RxRead>(HttpMethod.Get, "prescriptions?visit_id=" + Number(id), null, null, ct);

    internal Task<RxRead> WritePrescriptionAsync(long visitId, long version, RxRequest[] items,
        string? confirmation, string? review, string? reason, CancellationToken ct) =>
        session.CallAsync<RxRead>(HttpMethod.Patch, "prescriptions", new
        {
            visit_id = visitId, version, items, confirmation_token = confirmation,
            review_confirmation_token = review, override_reason = reason
        }, null, ct);
}
