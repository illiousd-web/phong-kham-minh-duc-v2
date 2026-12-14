using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record UltrasoundSettings([property: JsonRequired] bool Enabled, long Version);

public sealed partial class ClinicApi
{
    private const string UltrasoundPath = "ultrasound-settings";

    public async Task<UltrasoundSettings> UltrasoundSettingsAsync(CancellationToken ct)
    {
        if (!User.Roles.Contains("manager")) throw new ClinicProblem(403, null);
        var settings = await ImagingGetAsync<UltrasoundSettings>(UltrasoundPath, ct);
        if (settings.Version <= 0) throw new JsonException();
        return settings;
    }

    public async Task<UltrasoundSettings> ChangeUltrasoundSettingsAsync(UltrasoundSettings current, CancellationToken ct)
    {
        if (!User.Roles.Contains("manager")) throw new ClinicProblem(403, null);
        var result = await ImagingPostAsync<UltrasoundSettings>(UltrasoundPath,
            new { expected_version = current.Version, enabled = !current.Enabled }, ct);
        if (result.Version <= current.Version || result.Enabled == current.Enabled) throw new JsonException();
        return result;
    }
}
