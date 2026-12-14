using System.Security.Cryptography;
using System.Text.Json;

namespace MinhDuc.Core;

// The filename is audit metadata, never a path or a cache key.
public sealed record EcgFile(string Id, long OrderId, string FileName, int ByteSize, int Pages, string Sha256)
{
    internal void Validate(long order)
    {
        if (OrderId != order || !ImagingImage.ValidId(Id) || ByteSize is < 1 or > ImagingDesk.MaxEcg ||
            Pages is < 1 or > 20 || string.IsNullOrWhiteSpace(FileName) ||
            !FileName.EndsWith(".pdf", StringComparison.OrdinalIgnoreCase) ||
            Sha256 is not { Length: 64 } || !Sha256.All(char.IsAsciiHexDigitLower))
            throw new JsonException();
    }
    public string Label => $"{FileName} · {Pages} trang · {ByteSize:N0} byte";
    public override string ToString() => nameof(EcgFile);
}

public sealed partial class ImagingDesk
{
    public const int MaxEcg = 5 * 1024 * 1024;
    private sealed record EcgResponse(string Integrity, EcgFile? File, byte[]? DataBase64);

    public async Task<string?> UploadEcgAsync(byte[] bytes, string fileName, CancellationToken ct)
    {
        var detail = Current();
        if (!detail.CanAddEcg) throw Denied();
        if (bytes.Length is 0 or > MaxEcg || !fileName.EndsWith(".pdf", StringComparison.OrdinalIgnoreCase) ||
            fileName.IndexOfAny(['/', '\\', ':']) >= 0)
            throw new ImagingError("Chọn tệp PDF điện tim từ 1 byte đến 5 MiB.");
        var response = await SendAsync<Upload>("Gắn PDF vào phiếu điện tim?",
            $"{detail.Summary}\n{fileName} · {bytes.Length:N0} byte\nTệp đã gắn không thể xóa hoặc thay thế.",
            "Gắn PDF", "ecg", new { order_id = detail.Id, file_name = fileName,
                declared_mime = "application/pdf", data_base64 = bytes }, ct);
        if (response is not null && !ImagingImage.ValidId(response.Id)) throw new JsonException();
        return response?.Id;
    }

    public async Task<byte[]> ReadEcgAsync(EcgFile file, bool download, CancellationToken ct)
    {
        Begin();
        try
        {
            var detail = Current();
            if (detail.Modality != "ecg" || !detail.EcgFiles.Any(p => ReferenceEquals(p, file))) throw Denied();
            var purpose = download ? "download" : "view";
            var result = await api.ImagingGetAsync<EcgResponse>($"ecg-file?file_id={file.Id}&purpose={purpose}", ct);
            var bytes = result.DataBase64;
            if (result.Integrity != "verified" || result.File != file || bytes is null ||
                bytes.Length != file.ByteSize || Convert.ToHexStringLower(SHA256.HashData(bytes)) != file.Sha256)
            {
                if (bytes is not null) CryptographicOperations.ZeroMemory(bytes);
                verified[file.Id] = false;
                throw new ImagingError("PDF thiếu hoặc SHA-256 không khớp. Không sử dụng tệp. Báo quản trị.");
            }
            verified[file.Id] = true;
            return bytes;
        }
        finally { End(); }
    }
}
