using System.Globalization;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record StockDrug(string DrugCode, string Name, string Strength, string? Unit,
    [property: JsonRequired] long Available, [property: JsonRequired] long CatalogRevision);

public sealed record StockLot(long LotId, string DrugCode, string Name, string Unit, string LotNumber,
    DateOnly ExpiresOn, DateOnly ReceivedOn, [property: JsonRequired] long Balance,
    [property: JsonRequired] int DaysLeft, [property: JsonRequired] long Version)
{
    public bool Expired => DaysLeft < 0;
    public string Expiry => Expired ? $"Đã hết hạn {-(long)DaysLeft} ngày · Khóa xuất"
        : DaysLeft == 0 ? "Hết hạn hôm nay" : $"Còn {DaysLeft} ngày";
    public string Label => $"{Name} ({DrugCode}) · Lô {LotNumber} · Hạn {ExpiresOn:dd/MM/yyyy}";
}

public sealed record StockEntry(long Id, long LotId, string DrugCode, string Name, string Unit, string LotNumber,
    DateOnly ExpiresOn, string Kind, long Delta, [property: JsonRequired] long Balance, string Document,
    long ActorId, string Actor, DateTimeOffset CreatedAt, string? Source, string? PackUnit, long? PackCount,
    long? UnitsPerPack, string? Reason, long? OriginalId, string? ApprovedBy, DateOnly? ReceivedOn, long? SaleId = null);

public sealed record StockRequest(long RequestId, long LotId, string DrugCode, string Name, string Unit,
    string LotNumber, DateOnly ExpiresOn, string Kind, long Delta, [property: JsonRequired] long Balance,
    string Document, long ActorId, string Actor, DateTimeOffset CreatedAt, string Reason, long? OriginalId)
{
    public string Details => $"{StockRules.Kind(Kind)} · {Document}\n{Name} ({DrugCode}) · Lô {LotNumber} · Hạn {ExpiresOn:dd/MM/yyyy}" +
        $"\nTồn lúc đề nghị: {Balance} → {checked(Balance + Delta)} {Unit} ({Delta:+0;-0;0})" +
        (OriginalId is null ? "" : $"\nĐảo dòng sổ #{OriginalId}") +
        $"\nNgười lập: {Actor} (#{ActorId}) · {BillingRules.Time(CreatedAt)}\nLý do: {Reason}";
}

public sealed record StockReceipt(string DrugCode, long CatalogRevision, string Unit, string LotNumber, DateOnly ExpiresOn,
    DateOnly ReceivedOn, string PackUnit, long PackCount, long UnitsPerPack, string Document, string Source);

public sealed record StockFilter(string DrugCode = "", string LotNumber = "", string From = "", string To = "",
    string Kind = "");

public sealed class StockError(string message, string field = "") : Exception(message)
{
    public string Field { get; } = field;
}

public static class StockRules
{
    public static string Kind(string kind) => kind switch
    {
        "receive" => "Nhập kho", "issue" => "Xuất / cấp phát", "dispose" => "Hủy thuốc",
        "adjust" => "Kiểm kê", "reverse" => "Đảo dòng sai",
        _ => throw new StockError("Loại biến động không hợp lệ.", "kind")
    };

    public static string Required(string value, string field, int max)
    {
        // Match the server's NFC and whitespace canonicalization before confirmation and ACK comparison.
        value = ClinicRules.Clean(value);
        if (!BillingRules.Visible(value, max))
            throw new StockError($"Nhập từ 1 đến {max} ký tự, không dùng ký tự điều khiển.", field);
        return value;
    }

    public static long Count(string value, string field = "quantity", bool allowZero = false)
    {
        if (!long.TryParse(value.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out var n) ||
            n < (allowZero ? 0 : 1))
            throw new StockError(allowZero ? "Nhập số nguyên từ 0 trở lên." : "Nhập số nguyên lớn hơn 0.", field);
        return n;
    }

    public static DateOnly Date(string value, string field)
    {
        if (!DateOnly.TryParseExact(value.Trim(), ["dd/MM/yyyy", "yyyy-MM-dd"],
                CultureInfo.InvariantCulture, DateTimeStyles.None, out var date))
            throw new StockError("Nhập ngày hợp lệ theo mẫu ngày/tháng/năm (dd/MM/yyyy).", field);
        return date;
    }

    public static long Units(long packs, long factor)
    {
        if (packs <= 0) throw new StockError("Số gói phải dương.", "pack_count");
        if (factor <= 0) throw new StockError("Hệ số phải dương.", "units_per_pack");
        try { return checked(packs * factor); }
        catch (OverflowException) { throw new StockError("Số lượng quy đổi quá lớn.", "pack_count"); }
    }

    internal static StockReceipt Validate(StockDrug item, StockReceipt input)
    {
        var row = input with
        {
            Unit = Required(input.Unit, "unit", 32),
            LotNumber = Required(input.LotNumber, "lot_number", 64),
            PackUnit = Required(input.PackUnit, "pack_unit", 32),
            Document = Required(input.Document, "document", 100),
            Source = Required(input.Source, "source", 200)
        };
        if (row.CatalogRevision <= 0 || row.CatalogRevision != item.CatalogRevision || row.DrugCode != item.DrugCode) throw new StockError("Hãy chọn lại thuốc.", "drug_code");
        if (item.Unit is not null && item.Unit != row.Unit)
            throw new StockError("Phải dùng đơn vị nhỏ nhất đã khai cho thuốc.", "unit");
        if (row.ReceivedOn == default) throw new StockError("Kiểm tra ngày nhập.", "received_on");
        if (row.ExpiresOn < row.ReceivedOn)
            throw new StockError("Hạn dùng không được trước ngày nhập.", "expires_on");
        if (row.PackUnit.Equals(row.Unit, StringComparison.OrdinalIgnoreCase) && row.UnitsPerPack != 1)
            throw new StockError("Nhập trực tiếp theo đơn vị nhỏ nhất phải dùng hệ số 1.", "units_per_pack");
        Units(row.PackCount, row.UnitsPerPack);
        return row; // Whether a lot is expired is determined by the server's clinic date.
    }

    public static StockError Explain(Exception error)
    {
        if (error is StockError local) return local;
        if (error is not ClinicProblem problem)
            return new("Chưa xác minh được kết quả. Kiểm tra kết nối và đối chiếu sổ trước khi thao tác tiếp.");
        if (problem.Status is 401 or 403) return new(problem.UserMessage);
        return problem.Problem?.Code switch
        {
            "CONTROLLED_RECONFIRM" or "CONTROLLED_IDENTITY_IN_STOCK" =>
                new(ControlledDrug.Blocked(problem.Problem.Code), "drug_code"),
            "CONTROLLED_UNCONFIGURED" or "CONTROLLED_LIMIT" => new(ControlledDrug.Blocked(problem.Problem.Code), "quantity"),
            "STOCK_SHORTAGE" => new("Không đủ tồn khả dụng. Kiểm tra tồn mới nhất.", "quantity"),
            "STOCK_STALE" or "STALE_VERSION" => new("Danh mục, cấu hình hoặc tồn kho đã thay đổi. Tải lại và kiểm tra trước khi xác nhận.", "version"),
            "STOCK_DUPLICATE" or "IDEMPOTENCY_CONFLICT" => new("Chứng từ đã được sử dụng. Đối chiếu sổ trước khi tiếp tục.", "document"),
            "STOCK_UNVERIFIED" => new("Chế phẩm chưa xác minh. Nhờ quản trị kiểm tra lại danh mục.", "drug_code"),
            "STOCK_UNIT" => new("Đơn vị không khớp với thuốc. Tải lại danh mục.", "unit"),
            "STOCK_REVERSED" => new("Dòng sổ đã được đảo.", "original_id"),
            "STOCK_INVALID" => new(problem.Problem.Field switch
            {
                "catalog_revision" or "confirm_identity" => "Tải lại danh mục và đối chiếu đúng chế phẩm trước khi xác nhận.",
                "group_code" => "Chọn đúng nhóm thuốc kiểm soát.",
                "max_quantity" => "Kiểm tra đơn vị kho và giới hạn nguyên dương theo chứng từ.",
                "expires_on" => "Kiểm tra hạn dùng. Không nhận thuốc hết hạn.",
                "received_on" => "Ngày nhập không được ở tương lai.",
                "quantity" => "Số lượng không hợp lệ đối với lô và thao tác này.",
                _ => "Máy chủ từ chối dữ liệu. Kiểm tra lại giá trị đã nhập."
            }, problem.Problem.Field ?? ""),
            _ => new($"Máy chủ trả lỗi HTTP {problem.Status}. Kiểm tra chứng từ và tải lại.")
        };
    }
}
