using System.Security.Cryptography;

namespace MinhDuc.Core;

// The three refund source namespaces have independent IDs. Never guess a
// refund ID from the patient, visit or sale number.
public enum PrintKind
{
    Exam, Prescription, Lab, Imaging, ServiceReceipt, DrugReceipt, ClsOrder, ClsReceipt,
    Refund, ServiceRefund, DrugRefund, Settlement, Appointment, KskReceipt, KskForm03
}

public enum PrintPaper { F4, A4, A5 }

public static class PaperSizes
{
    public static bool FixedA4(this PrintKind kind) =>
        kind is PrintKind.Appointment or PrintKind.KskReceipt or PrintKind.KskForm03;

    internal static PrintPaper? Parse(string? value) => value switch
    {
        "A4" => PrintPaper.A4, "A5" => PrintPaper.A5, "F4" => PrintPaper.F4, _ => null
    };

    public static (int Width, int Height) Millimetres(this PrintPaper paper) => paper switch
    {
        PrintPaper.F4 => (210, 330),
        PrintPaper.A4 => (210, 297),
        PrintPaper.A5 => (148, 210),
        _ => throw new DocumentPrintError("Chỉ hỗ trợ khổ A4, A5 hoặc F4.")
    };

    public static string Label(this PrintPaper paper)
    {
        var (width, height) = paper.Millimetres();
        return $"{paper} ({width} × {height} mm)";
    }

    // Windows.Data.Pdf and the print driver report device-independent pixels.
    public static bool Matches(this PrintPaper paper, double width, double height)
    {
        var mm = paper.Millimetres();
        return Math.Abs(width - mm.Width * 96.0 / 25.4) <= 2 &&
               Math.Abs(height - mm.Height * 96.0 / 25.4) <= 2;
    }
}

public sealed record PrintChoice(PrintKind Kind, long Id, string Label);

public sealed class PrintTicket : IDisposable
{
    internal PrintTicket(PrintKind kind, long id, PrintPaper paper, byte[] data, long count, string version, bool issued, bool reprint, string? form03SetCode)
    { Form03SetCode = form03SetCode; Kind = kind; Id = id; Paper = paper; Data = data; Count = count; Version = version; Issued = issued; Reprint = reprint; }
    internal PrintKind Kind { get; }
    internal long Id { get; }
    internal string Version { get; }
    public PrintPaper Paper { get; }
    public byte[] Data { get; }
    public long Count { get; }
    public bool Issued { get; }
    public bool Reprint { get; }
    public string? Form03SetCode { get; }
    public bool AcceptsPageCount(uint count) => Kind == PrintKind.KskForm03 ? count == 4 : count is > 0 and <= 48;
    private int used;
    internal bool Consume() => Interlocked.Exchange(ref used, 1) == 0;
    public void Dispose() { Interlocked.Exchange(ref used, 1); CryptographicOperations.ZeroMemory(Data); }
}

public sealed class DocumentPrintError(string message) : Exception(message);

public sealed partial class ClinicApi
{
    private sealed record PrintReply(string? MediaType, byte[]? DataBase64, long PrintCount,
        string? PreviewVersion, bool Issued, bool Reprint, string? Paper, string? Form03SetCode);

    private static string PrintCode(PrintKind kind) => kind switch
    {
        PrintKind.Exam => "exam", PrintKind.Prescription => "prescription",
        PrintKind.Lab => "lab", PrintKind.Imaging => "imaging",
        PrintKind.ServiceReceipt => "service_receipt", PrintKind.DrugReceipt => "drug_receipt",
        PrintKind.ClsOrder => "cls_order", PrintKind.ClsReceipt => "cls_receipt",
        PrintKind.Refund => "refund", PrintKind.ServiceRefund => "service_refund",
        PrintKind.DrugRefund => "drug_refund", PrintKind.Settlement => "settlement",
        PrintKind.Appointment => "appointment", PrintKind.KskReceipt => "ksk_receipt",
        PrintKind.KskForm03 => "ksk_form03",
        _ => throw new ArgumentOutOfRangeException(nameof(kind))
    };

    private static PrintTicket Verified(PrintKind kind, long id, PrintPaper? expected, PrintReply reply, long? prior, string? previewSetCode = null)
    {
        var data = reply.DataBase64;
        if (kind == PrintKind.KskForm03 &&
            (reply.Form03SetCode is not { Length: 32 } code ||
             !code.All(c => c is (>= '0' and <= '9') or (>= 'A' and <= 'F')) || code == previewSetCode))
        {
            if (data is not null) CryptographicOperations.ZeroMemory(data);
            throw new DocumentPrintError(prior.HasValue
                ? "Không xác nhận được mã bộ Mẫu 03 đã cấp. Kiểm tra lượt in trước khi xem lại."
                : "Bản xem trước Mẫu 03 thiếu mã bộ hợp lệ. Hãy tải lại.");
        }
        if (PaperSizes.Parse(reply.Paper) is not PrintPaper paper || (expected.HasValue && paper != expected) ||
            data is null || data.Length is < 8 or > 5 * 1024 * 1024 ||
            !data.AsSpan().StartsWith("%PDF-"u8) || reply.MediaType != "application/pdf" ||
            reply.PreviewVersion is not { Length: 64 } || !reply.PreviewVersion.All(Uri.IsHexDigit) ||
            reply.PrintCount < 0 || reply.Issued != prior.HasValue ||
            (prior.HasValue && (prior.Value == long.MaxValue || reply.PrintCount != prior.Value + 1)) ||
            reply.Reprint != (reply.Issued && reply.PrintCount > 1))
        {
            if (data is not null) CryptographicOperations.ZeroMemory(data);
            throw new DocumentPrintError(prior.HasValue
                ? "Không xác nhận được bản đã cấp hoặc khổ giấy. Kiểm tra lượt in trước khi xem lại."
                : "PDF, khổ giấy hoặc lượt in không hợp lệ. Hãy xem trước lại.");
        }
        return new(kind, id, paper, data, reply.PrintCount, reply.PreviewVersion, reply.Issued, reply.Reprint, reply.Form03SetCode);
    }

    private void CheckGroupPrintRole(PrintKind kind)
    {
        if ((kind == PrintKind.KskForm03 && !GroupRules.Operations(User.Roles)) ||
            (kind == PrintKind.KskReceipt && !GroupRules.Finance(User.Roles)))
            throw new ClinicProblem(403, null);
    }

    public async Task<PrintTicket> PreviewPrintAsync(PrintKind kind, long id, CancellationToken ct, PrintPaper? paper = null)
    {
        if (id < 1) throw new DocumentPrintError("Chọn chứng từ đã chốt trước khi in.");
        CheckGroupPrintRole(kind);
        if (kind.FixedA4())
        {
            if (paper is not (null or PrintPaper.A4)) throw new DocumentPrintError("Chứng từ này chỉ dùng khổ A4.");
            paper = PrintPaper.A4;
        }
        // Omission asks the server for this document's current default. Printers
        // never need access to the manager-only configuration endpoint.
        var path = $"printing/preview?kind={PrintCode(kind)}&id={Number(id)}";
        if (paper.HasValue)
        {
            _ = paper.Value.Millimetres();
            path += $"&paper={paper.Value}";
        }
        var result = await session.CallAsync<PrintReply>(HttpMethod.Get, path, null, null, ct);
        return Verified(kind, id, paper, result, null);
    }

    public async Task<PrintTicket> IssuePrintAsync(PrintTicket preview, CancellationToken ct)
    {
        CheckGroupPrintRole(preview.Kind);
        if (preview.Issued || !preview.Consume())
            throw new DocumentPrintError("Yêu cầu này đã được dùng. Hãy xem trước lại, không gửi lặp.");
        var result = await session.CallAsync<PrintReply>(HttpMethod.Post, "printing/issue",
            new { kind = PrintCode(preview.Kind), id = preview.Id, paper = preview.Paper.ToString(), expected_count = preview.Count,
                preview_version = preview.Version, reprint = preview.Count > 0 }, null, ct);
        return Verified(preview.Kind, preview.Id, preview.Paper, result, preview.Count, preview.Form03SetCode);
    }
}
