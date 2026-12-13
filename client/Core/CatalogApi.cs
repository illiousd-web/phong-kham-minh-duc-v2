using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record CatalogLink(string Fragment, [property: JsonRequired] bool NeedsReview);
public sealed record CatalogItem(string Kind, string Code, string Name, string? ParentCode,
    string? Aliases, [property: JsonRequired] bool Active, JsonElement Details, CatalogLink[]? Links,
    [property: JsonRequired] long VersionId);
public sealed record CatalogVersion(long Id, string Kind, string SourceDoc, string EffectiveFrom,
    DateTimeOffset ImportedAt, long ImportedBy, int RowCount, string Sha256);
public sealed record CatalogPageResult<T>(T[] Items, [property: JsonRequired] int Total);

public sealed partial class ClinicApi
{
    public async Task<CatalogPageResult<CatalogItem>> CatalogAsync(string kind, string? parent, string query,
        int offset, bool includeInactive, CancellationToken ct, long? versionId = null)
    {
        var path = "catalogs?kind=" + Uri.EscapeDataString(kind) + "&limit=30&offset=" + Number(offset);
        if (kind == "commune")
        {
            if (string.IsNullOrWhiteSpace(parent)) throw new ArgumentException();
            path += "&parent_code=" + Uri.EscapeDataString(parent.Trim());
        }
        if (versionId is long requested) path += "&version_id=" + Number(requested);
        if (includeInactive) path += "&include_inactive=true";
        if (!string.IsNullOrWhiteSpace(query)) path += "&q=" + Uri.EscapeDataString(query.Trim());
        var data = await session.CallAsync<CatalogPageResult<CatalogItem>>(HttpMethod.Get, path, null, null, ct);
        if (data.Items is null || data.Total < data.Items.Length ||
            data.Items.Any(row => row.Kind != kind || (!row.Active && !includeInactive) || row.VersionId <= 0 ||
                (versionId is long expected && row.VersionId != expected) ||
                (kind == "commune" && row.ParentCode != parent!.Trim()))) throw new JsonException();
        return data;
    }

    public async Task<CatalogPageResult<CatalogVersion>> CatalogVersionsAsync(string kind, int offset,
        CancellationToken ct)
    {
        var path = "catalogs/versions?kind=" + Uri.EscapeDataString(kind) + "&limit=30&offset=" + Number(offset);
        var data = await session.CallAsync<CatalogPageResult<CatalogVersion>>(HttpMethod.Get, path, null, null, ct);
        if (data.Items is null || data.Total < data.Items.Length ||
            data.Items.Any(row => row.Kind != kind || row.Id <= 0 || row.RowCount < 0 || row.Sha256 is not { Length: 64 }))
            throw new JsonException();
        return data;
    }
}
