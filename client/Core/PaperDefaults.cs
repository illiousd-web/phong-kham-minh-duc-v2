using System.Text.Json;

namespace MinhDuc.Core;

public sealed record PaperDefault(PrintKind Kind, PrintPaper Paper)
{
    public string Label => Kind switch
    {
        PrintKind.Exam => "Phiếu khám",
        PrintKind.Prescription => "Đơn thuốc",
        PrintKind.Lab => "Phiếu kết quả xét nghiệm",
        PrintKind.Imaging => "Phiếu kết quả chẩn đoán hình ảnh",
        PrintKind.ServiceReceipt => "Biên lai dịch vụ",
        PrintKind.DrugReceipt => "Biên lai bán thuốc",
        PrintKind.ClsOrder => "Phiếu chỉ định",
        PrintKind.ClsReceipt => "Biên lai cận lâm sàng",
        PrintKind.Refund => "Phiếu hoàn (dịch vụ, thuốc, cận lâm sàng)",
        PrintKind.Settlement => "Bảng quyết toán",
        _ => throw new ArgumentOutOfRangeException(nameof(Kind))
    };
}

public sealed partial class ClinicApi
{
    private const string DefaultsPath = "printing/paper-defaults";
    // The three independent refund sources share one configuration entry.
    private static readonly Dictionary<string, PrintKind> PaperKinds = Enum.GetValues<PrintKind>()
        .Where(k => k is not (PrintKind.ServiceRefund or PrintKind.DrugRefund or PrintKind.Appointment or PrintKind.KskReceipt)).ToDictionary(PrintCode);
    private sealed record PaperEntry(string Kind, string Paper);
    private sealed record PaperList(PaperEntry[] Items);

    private static PaperDefault[] CheckDefaults(PaperList reply)
    {
        if (reply.Items?.Length != PaperKinds.Count) throw new JsonException();
        var result = new Dictionary<PrintKind, PrintPaper>();
        foreach (var item in reply.Items)
            if (item?.Kind is null || !PaperKinds.TryGetValue(item.Kind, out var kind) ||
                PaperSizes.Parse(item.Paper) is not PrintPaper paper || !result.TryAdd(kind, paper))
                throw new JsonException();
        return result.OrderBy(r => r.Key).Select(r => new PaperDefault(r.Key, r.Value)).ToArray();
    }

    public async Task<PaperDefault[]> ReadPaperDefaultsAsync(CancellationToken ct)
    {
        RequireManager();
        return CheckDefaults(await session.CallAsync<PaperList>(HttpMethod.Get, DefaultsPath, null, null, ct));
    }

    public async Task<PaperDefault[]> SavePaperDefaultsAsync(IReadOnlyList<PaperDefault> changes, CancellationToken ct)
    {
        RequireManager();
        if (changes.Count == 0 || changes.Select(r => r.Kind).Distinct().Count() != changes.Count ||
            changes.Any(r => !PaperKinds.ContainsValue(r.Kind) || !Enum.IsDefined(r.Paper)))
            throw new ArgumentException("Danh sách khổ giấy không hợp lệ.");
        var patch = new PaperList(changes.Select(r => new PaperEntry(PrintCode(r.Kind), r.Paper.ToString())).ToArray());
        var saved = CheckDefaults(await session.CallAsync<PaperList>(HttpMethod.Patch, DefaultsPath, patch, null, ct));
        if (changes.Except(saved).Any()) throw new JsonException();
        return saved;
    }
}
