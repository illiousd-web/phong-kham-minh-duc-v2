using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record CatalogLink(string Fragment, [property: JsonRequired] bool NeedsReview);
public sealed record CatalogItem(string Kind, string Code, string Name, string? ParentCode,
    string? Aliases, string? OfficialCode, [property: JsonRequired] bool Active, JsonElement Details, CatalogLink[]? Links);
public sealed record CatalogResults(CatalogItem[] Items, [property: JsonRequired] int Total);
public sealed record CatalogImpact(CatalogItem[] Items, int Total, int Added, int Updated, int Inactive);
internal sealed record CatalogPreview(string Fingerprint, int Total, CatalogItem[] Items,
    [property: JsonRequired] int Added, [property: JsonRequired] int Updated, [property: JsonRequired] int Inactive);
public sealed record CatalogReceipt(long ImportId, int Imported,
    [property: JsonRequired] int Added, [property: JsonRequired] int Updated, [property: JsonRequired] int Inactive);

public sealed partial class ClinicApi
{
    public async Task<CatalogResults> CatalogAsync(string kind, string? parent, string query, int offset,
        bool includeInactive, CancellationToken ct)
    {
        var path = "catalogs?kind=" + Uri.EscapeDataString(kind) + "&limit=30&offset=" + Number(offset);
        if (kind == "commune")
        {
            if (string.IsNullOrWhiteSpace(parent)) throw new ArgumentException();
            path += "&parent_code=" + Uri.EscapeDataString(parent.Trim());
        }
        if (includeInactive) path += "&include_inactive=true";
        if (!string.IsNullOrWhiteSpace(query)) path += "&q=" + Uri.EscapeDataString(query.Trim());
        var data = await session.CallAsync<CatalogResults>(HttpMethod.Get, path, null, null, ct);
        if (data.Items is null || data.Total < data.Items.Length ||
            data.Items.Any(row => row.Kind != kind || (!row.Active && !includeInactive) ||
                (kind == "commune" && row.ParentCode != parent!.Trim()))) throw new JsonException();
        return data;
    }

    internal Task<T> CatalogPostAsync<T>(string action, object body, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "catalogs/" + action, body, null, ct);
}

// The exact previewed payload stays in RAM. A changed input or any attempted import consumes the proof.
public sealed class CatalogImport(ClinicApi api)
{
    private sealed record Pending(string Input, JsonElement Body, string Proof, CatalogImpact Impact);
    private Pending? pending;
    public bool Ready => pending is not null;
    public void Discard() => pending = null;

    public async Task<CatalogImpact> PreviewAsync(string input, CancellationToken ct)
    {
        Discard();
        if (!api.User.Roles.Contains("admin")) throw new ClinicProblem(403, null);
        if (input.Length > 12 * 1024 * 1024) throw new ArgumentException();
        using var json = JsonDocument.Parse(input, new JsonDocumentOptions { AllowDuplicateProperties = false });
        var data = json.RootElement;
        if (data.ValueKind != JsonValueKind.Object || data.TryGetProperty("proof", out _) ||
            !data.TryGetProperty("items", out var rows) || rows.ValueKind != JsonValueKind.Array ||
            rows.GetArrayLength() is < 1 or > 20_000 || !data.TryGetProperty("kind", out var kind) ||
            kind.ValueKind != JsonValueKind.String) throw new ArgumentException();
        var result = await api.CatalogPostAsync<CatalogPreview>("preview", data, ct);
        if (result.Total != rows.GetArrayLength() || result.Items?.Length != Math.Min(result.Total, 30) ||
            result.Added < 0 || result.Updated < 0 || result.Inactive < 0 || (long)result.Added + result.Updated != result.Total ||
            result.Items.Any(x => x.Kind != kind.GetString()) || string.IsNullOrWhiteSpace(result.Fingerprint))
            throw new JsonException();
        var impact = new CatalogImpact(result.Items, result.Total, result.Added, result.Updated, result.Inactive);
        pending = new(input, data.Clone(), result.Fingerprint, impact);
        return impact;
    }

    public async Task<CatalogReceipt> ApplyAsync(string input, CancellationToken ct)
    {
        var preview = Interlocked.Exchange(ref pending, null);
        if (preview is null || preview.Input != input) throw new ArgumentException();
        if (!api.User.Roles.Contains("admin")) throw new ClinicProblem(403, null);
        var payload = preview.Body.EnumerateObject().ToDictionary(p => p.Name, p => (object)p.Value);
        payload.Add("proof", preview.Proof);
        var receipt = await api.CatalogPostAsync<CatalogReceipt>("import", payload, ct);
        var impact = preview.Impact;
        if (receipt.ImportId <= 0 || receipt.Imported != impact.Total || receipt.Added != impact.Added ||
            receipt.Updated != impact.Updated || receipt.Inactive != impact.Inactive) throw new JsonException();
        return receipt;
    }
}
