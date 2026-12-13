using System.Security.Cryptography;

namespace MinhDuc.Core;

public enum PrintKind { Exam, Prescription, Lab, Imaging, ServiceReceipt, DrugReceipt }

public sealed class PrintTicket : IDisposable
{
    internal PrintTicket(PrintKind kind, long id, byte[] data, long count, string version, bool issued, bool reprint)
    { Kind = kind; Id = id; Data = data; Count = count; Version = version; Issued = issued; Reprint = reprint; }
    internal PrintKind Kind { get; }
    internal long Id { get; }
    internal string Version { get; }
    public byte[] Data { get; }
    public long Count { get; }
    public bool Issued { get; }
    public bool Reprint { get; }
    private int used;
    internal bool Consume() => Interlocked.Exchange(ref used, 1) == 0;
    public void Dispose() { Interlocked.Exchange(ref used, 1); CryptographicOperations.ZeroMemory(Data); }
}

public sealed class DocumentPrintError(string message) : Exception(message);

public sealed partial class ClinicApi
{
    private sealed record PrintReply(string? MediaType, byte[]? DataBase64, long PrintCount,
        string? PreviewVersion, bool Issued, bool Reprint);

    private static string PrintCode(PrintKind kind) => kind switch
    {
        PrintKind.Exam => "exam", PrintKind.Prescription => "prescription",
        PrintKind.Lab => "lab", PrintKind.Imaging => "imaging",
        PrintKind.ServiceReceipt => "service_receipt", PrintKind.DrugReceipt => "drug_receipt",
        _ => throw new ArgumentOutOfRangeException(nameof(kind))
    };

    private static PrintTicket Verified(PrintKind kind, long id, PrintReply reply, long? prior)
    {
        var data = reply.DataBase64;
        if (data is null || data.Length is < 8 or > 5 * 1024 * 1024 ||
            !data.AsSpan().StartsWith("%PDF-"u8) || reply.MediaType != "application/pdf" ||
            reply.PreviewVersion is not { Length: 64 } || !reply.PreviewVersion.All(Uri.IsHexDigit) ||
            reply.PrintCount < 0 || reply.Issued != prior.HasValue ||
            (prior.HasValue && (prior.Value == long.MaxValue || reply.PrintCount != prior.Value + 1)) ||
            reply.Reprint != (reply.Issued && reply.PrintCount > 1))
        {
            if (data is not null) CryptographicOperations.ZeroMemory(data);
            throw new DocumentPrintError("Máy chủ không trả PDF hoặc lượt in hợp lệ. Hãy xem trước lại.");
        }
        return new(kind, id, data, reply.PrintCount, reply.PreviewVersion, reply.Issued, reply.Reprint);
    }

    public async Task<PrintTicket> PreviewPrintAsync(PrintKind kind, long id, CancellationToken ct)
    {
        if (id < 1) throw new DocumentPrintError("Chọn chứng từ đã chốt trước khi in.");
        var result = await session.CallAsync<PrintReply>(HttpMethod.Get,
            $"printing/preview?kind={PrintCode(kind)}&id={Number(id)}", null, null, ct);
        return Verified(kind, id, result, null);
    }

    public async Task<PrintTicket> IssuePrintAsync(PrintTicket preview, CancellationToken ct)
    {
        if (preview.Issued || !preview.Consume())
            throw new DocumentPrintError("Yêu cầu này đã được dùng. Hãy xem trước lại, không gửi lặp.");
        var result = await session.CallAsync<PrintReply>(HttpMethod.Post, "printing/issue",
            new { kind = PrintCode(preview.Kind), id = preview.Id, expected_count = preview.Count,
                preview_version = preview.Version, reprint = preview.Count > 0 }, null, ct);
        return Verified(preview.Kind, preview.Id, result, preview.Count);
    }
}
