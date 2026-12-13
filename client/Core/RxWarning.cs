using System.Text;

namespace MinhDuc.Core;

public enum RxWarningKind { Match, Unknown, Review, IngredientsMissing, ConfirmationStale, VersionStale }

// Only presentation data leaves the editor. A retained or copied dialog cannot carry a credential.
public sealed record RxWarning(RxWarningKind Kind, string Title, string Message)
{
    public const string BackText = "Quay lại sửa đơn";
    public bool NeedsReason => Kind is RxWarningKind.Match or RxWarningKind.Unknown;
    public bool CanConfirm => ConfirmText is not null;
    public string? ConfirmText => Kind switch
    {
        RxWarningKind.Match => "Xác nhận lưu vượt khi trùng dị ứng",
        RxWarningKind.Unknown => "Xác nhận lưu vượt khi chưa rõ dị ứng",
        RxWarningKind.Review => "Tôi đã đối chiếu dị ứng với đơn này và xác nhận lưu",
        _ => null
    };

    internal static RxWarning Stale(bool version) => new(
        version ? RxWarningKind.VersionStale : RxWarningKind.ConfirmationStale,
        version ? "Đơn đã có phiên bản mới" : "Xác nhận không còn hiệu lực",
        "Chưa lưu. Kiểm tra và sao chép nội dung cần giữ trước khi chọn Tải lại. " +
        "Không thể ghi đè. Hãy đối chiếu lại thông tin dị ứng và từng dòng thuốc sau khi tải.");

    internal static RxWarning Missing(int line, Drug drug) => new(
        RxWarningKind.IngredientsMissing, "Thiếu hoặc chưa xác minh hoạt chất",
        $"Dòng {line}: {drug.Code} · {drug.Name}\n{drug.IngredientsText}\n" +
        "Không thể lưu vượt. Hãy đổi thuốc hoặc chọn lại khi danh mục đã được xác minh.");

    internal static RxWarning? AllergyGate(ApiProblem problem, IReadOnlyList<RxLine> lines)
    {
        var (kind, title) = problem.Code switch
        {
            "RX_ALLERGY_MATCH" => (RxWarningKind.Match, "Trùng thuốc hoặc hoạt chất gây dị ứng"),
            "RX_ALLERGY_UNKNOWN" => (RxWarningKind.Unknown, "Dị ứng chưa khai thác hoặc chưa đủ thông tin"),
            "RX_ALLERGY_REVIEW_REQUIRED" => (RxWarningKind.Review, "Cần đối chiếu ghi nhận dị ứng với đơn"),
            _ => throw new ArgumentException(nameof(problem))
        };
        var items = problem.ReviewItems;
        var blocks = problem.BlockingLines;
        if (problem.Allergy is not { } allergy || items is null || items.Length != lines.Count || blocks is null ||
            (kind != RxWarningKind.Unknown && (allergy.State != "present" || string.IsNullOrWhiteSpace(allergy.Details))) ||
            (kind == RxWarningKind.Unknown && allergy.State is not ("unknown" or "present")) ||
            (kind == RxWarningKind.Unknown && blocks.Length != items.Length) ||
            (kind == RxWarningKind.Match && blocks.Length == 0) ||
            (kind == RxWarningKind.Review && blocks.Length != 0)) return null;

        var text = new StringBuilder();
        text.AppendLine("Ghi nhận dị ứng:").AppendLine(allergy.Details ?? "Chưa có thông tin.");
        if (kind == RxWarningKind.Review)
            text.AppendLine("Không tìm thấy trùng tự động. Hãy đối chiếu từng dòng, kể cả mọi hoạt chất.");
        var seen = new HashSet<int>();
        foreach (var b in blocks)
        {
            if (b is null || b.Line < 1 || b.Line > items.Length || !seen.Add(b.Line) ||
                items[b.Line - 1] is not { Ingredients: not null } item || b.DrugCode != item.DrugCode ||
                b.Name != item.Name || b.MatchedIngredients is null ||
                b.MatchedIngredients.Any(s => !item.Ingredients.Contains(s))) return null;
            if (kind != RxWarningKind.Match) continue;
            if (!b.MatchedName && b.MatchedIngredients.Length == 0) return null;
            text.AppendLine($"Dòng {b.Line}: {b.DrugCode} · {b.Name}");
            if (b.MatchedName) text.AppendLine("Trùng tên thuốc");
            if (b.MatchedIngredients.Length > 0)
                text.AppendLine("Hoạt chất trùng: " + string.Join("; ", b.MatchedIngredients));
        }
        text.AppendLine().AppendLine("Đơn cần đối chiếu:");
        for (var i = 0; i < items.Length; i++)
        {
            var item = items[i];
            var line = lines[i];
            if (item is not { Ingredients: not null } || !item.Matches(line.Drug) ||
                item.Dosage != line.Dosage || !int.TryParse(line.Quantity, out var quantity) ||
                item.Quantity != quantity) return null;
            text.AppendLine($"{i + 1}. {item.DrugCode} · {item.Name} · {item.Strength}")
                .AppendLine(line.Drug.IngredientsText)
                .AppendLine($"Liều dùng: {item.Dosage} · Số lượng: {item.Quantity}");
        }
        return new(kind, title, text.ToString());
    }
}
