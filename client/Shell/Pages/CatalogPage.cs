using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed class CatalogPage : UserControl, IDisposable
{
    private static readonly Dictionary<string, string> Kinds = new()
    {
        ["province"] = "Tỉnh / thành", ["commune"] = "Xã / phường (TMS)", ["official_commune"] = "Xã / phường (mã ĐVHC)", ["ethnicity"] = "Dân tộc",
        ["occupation"] = "Nghề nghiệp", ["clinical_index"] = "Chỉ số CLS / LOINC",
        ["technical_pl01"] = "Kỹ thuật PL01", ["technical_pl02"] = "Kỹ thuật PL02"
    };
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly CatalogImport import;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly InfoBar status = new() { IsClosable = false };
    private readonly ComboBox kind = new() { Header = "Loại danh mục" };
    private readonly TextBox province = Input("Mã tỉnh của xã / phường"), query = Input("Mã, tên hoặc tên gọi khác");
    private readonly CheckBox inactive = new() { Content = "Gồm cả mã ngừng dùng" };
    private readonly StackPanel result = new() { Spacing = 7 }, preview = new() { Spacing = 7 };
    private readonly TextBox batch = Input("Dán trọn bộ dữ liệu một loại danh mục (JSON)");
    private readonly Button more, apply;
    private int offset;
    private string summary = "";
    public bool IsWorking { get; private set; }

    public CatalogPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace)
    {
        this.api = api;
        this.dialogs = dialogs;
        import = new CatalogImport(api);
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        var layout = new Grid { RowSpacing = 8 };
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new RowDefinition());
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        layout.Children.Add(status);
        var columns = new Grid { ColumnSpacing = 12 };
        Grid.SetRow(columns, 1);
        layout.Children.Add(columns);
        var left = Column(columns, "Tra cứu trên máy chủ");
        foreach (var (key, name) in Kinds) kind.Items.Add(new ComboBoxItem { Tag = key, Content = name });
        kind.SelectedIndex = 0;
        left.Children.Add(kind);
        province.Visibility = Visibility.Collapsed;
        province.MaxLength = 2;
        query.MaxLength = 100;
        left.Children.Add(province);
        left.Children.Add(query);
        left.Children.Add(inactive);
        var buttons = new StackPanel { Spacing = 8, Orientation = Orientation.Horizontal };
        buttons.Children.Add(ActionButton("Tìm", () => SearchAsync(0)));
        more = ActionButton("Trang tiếp", () => SearchAsync(offset));
        more.IsEnabled = false;
        buttons.Children.Add(more);
        left.Children.Add(buttons);
        left.Children.Add(result);
        kind.SelectionChanged += (_, _) =>
        {
            province.Visibility = Kind == "commune" ? Visibility.Visible : Visibility.Collapsed;
            ClearSearch();
        };
        inactive.Click += (_, _) => ClearSearch();
        query.TextChanging += (_, _) => ClearSearch();
        province.TextChanging += (_, _) => ClearSearch();

        var right = Column(columns, "Nạp phiên bản mới");
        right.Children.Add(Label("Chỉ dùng nguồn danh mục đã kiểm tra. Không dán hồ sơ bệnh nhân, bí mật hay thông tin đăng nhập."));
        right.Children.Add(Label("Mã cùng loại không có trong đợt này sẽ ngừng dùng. Hồ sơ cũ vẫn giữ thông tin đã lưu."));
        batch.AcceptsReturn = true;
        batch.TextWrapping = TextWrapping.Wrap;
        batch.Height = 125;
        batch.PlaceholderText = "kind, document_number, document_date (nếu có), source, version, items";
        right.Children.Add(batch);
        right.Children.Add(ActionButton("Xem trước", PreviewAsync));
        apply = ActionButton("Kiểm tra và nạp", ImportAsync);
        apply.IsEnabled = false;
        right.Children.Add(apply);
        right.Children.Add(preview);
        batch.TextChanging += (_, _) => InvalidatePreview();
        Content = layout;
    }

    private string Kind => (string)((ComboBoxItem)kind.SelectedItem).Tag;
    private static TextBox Input(string header) => new() { Header = header, IsSpellCheckEnabled = false,
        IsTextPredictionEnabled = false };
    private static TextBlock Label(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static StackPanel Column(Grid grid, string title)
    {
        var content = new StackPanel { Spacing = 9 };
        var heading = Label(title);
        heading.Style = (Style)Application.Current.Resources["ExamSectionTitle"];
        content.Children.Add(heading);
        var card = new Border { Style = (Style)Application.Current.Resources["ExamCard"],
            Child = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto } };
        Grid.SetColumn(card, grid.Children.Count);
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.Children.Add(card);
        return content;
    }

    private Button ActionButton(string text, Func<Task> action)
    {
        var button = new Button { Content = text };
        PrescriptionWarningDialog.SuppressEnter(button);
        button.Click += async (_, _) =>
        {
            if (IsWorking || scope.IsCancellationRequested) return;
            IsWorking = true;
            IsEnabled = status.IsOpen = false;
            try { await action(); }
            catch (Exception error) when (PageErrors.Expected(error))
            {
                if (scope.IsCancellationRequested) return;
                var problem = (error as ClinicProblem)?.Problem;
                var prefix = problem?.Line is int line ? $"Dòng {line} · " : "";
                if (problem?.Field is string field) prefix += field + ": ";
                status.Message = prefix + (error switch
                {
                    ClinicProblem { Status: 422 or 409 } => problem?.Message ?? "Kiểm tra nguồn, mã và phiên bản.",
                    JsonException => "JSON không hợp lệ hoặc phản hồi không đúng định dạng. Kiểm tra trên máy chủ trước khi nạp lại.",
                    ArgumentException => "Kiểm tra mã tỉnh hoặc JSON danh mục (1–20.000 dòng, tối đa 12 MiB).",
                    _ => PageErrors.Text(error)
                });
                status.Severity = InfoBarSeverity.Error;
                status.IsOpen = true;
            }
            finally
            {
                IsWorking = false;
                if (!scope.IsCancellationRequested)
                {
                    IsEnabled = true;
                    apply.IsEnabled = import.Ready;
                }
            }
        };
        return button;
    }

    private void ClearSearch()
    {
        offset = 0;
        result.Children.Clear();
        more.IsEnabled = false;
    }

    private static TextBlock Row(CatalogItem item)
    {
        var parts = new List<string> { $"{item.Code} · {item.Name}" };
        if (!item.Active) parts.Add("Ngừng dùng");
        if (item.ParentCode is string code) parts.Add("Tỉnh " + code);
        if (item.OfficialCode is string official) parts.Add("ĐVHC " + official);
        if (!string.IsNullOrEmpty(item.Aliases)) parts.Add(item.Aliases);
        if (item.Details.ValueKind == JsonValueKind.Object)
            foreach (var field in item.Details.EnumerateObject())
                parts.Add($"{field.Name}: {field.Value}");
        foreach (var link in item.Links ?? [])
            parts.Add($"PL01 {link.Fragment}: " + (link.NeedsReview ? "Cần kiểm tra" : "Đã khớp"));
        return Label(string.Join(" · ", parts));
    }

    private async Task SearchAsync(int start)
    {
        ClearSearch();
        var page = await api.CatalogAsync(Kind, province.Text, query.Text, start, inactive.IsChecked == true, scope);
        if (scope.IsCancellationRequested) return;
        offset = start + page.Items.Length;
        result.Children.Add(Label(page.Items.Length == 0 ? "Không tìm thấy mã." : $"{start + 1}–{offset} / {page.Total}"));
        foreach (var row in page.Items) result.Children.Add(Row(row));
        more.IsEnabled = offset < page.Total;
    }

    private void InvalidatePreview()
    {
        import.Discard();
        preview.Children.Clear();
        summary = "";
        apply.IsEnabled = false;
    }

    private async Task PreviewAsync()
    {
        InvalidatePreview();
        var data = await import.PreviewAsync(batch.Text, scope);
        if (scope.IsCancellationRequested) return;
        var key = data.Items[0].Kind;
        summary = $"{Kinds.GetValueOrDefault(key, key)} · {data.Total} dòng. Đang xem {data.Items.Length} dòng đầu." +
            $"\nThêm {data.Added} · Cập nhật {data.Updated} · Ngừng dùng {data.Inactive}.";
        preview.Children.Add(Label(summary));
        foreach (var row in data.Items) preview.Children.Add(Row(row));
    }

    private async Task ImportAsync()
    {
        if (!import.Ready || !await AccountConfirmation.ShowAsync(dialogs, XamlRoot, "Nạp danh mục?",
            summary + "\nCác mã cùng loại không có trong bộ mới sẽ ngừng dùng. Không thể tự động hoàn tác.",
            "Xác nhận nạp", scope) || scope.IsCancellationRequested) return;
        CatalogReceipt receipt;
        try { receipt = await import.ApplyAsync(batch.Text, scope); }
        finally { InvalidatePreview(); }
        ClearSearch();
        batch.Text = "";
        batch.ClearUndoRedoHistory();
        status.Message = $"Đợt {receipt.ImportId} · Đã nạp {receipt.Imported} dòng. Thêm {receipt.Added}, " +
            $"cập nhật {receipt.Updated}, ngừng dùng {receipt.Inactive}. Chọn Tìm để xem dữ liệu mới.";
        status.Severity = InfoBarSeverity.Success;
        status.IsOpen = true;
    }

    public void Dispose()
    {
        lifetime.Cancel();
        import.Discard();
        batch.Text = "";
        batch.ClearUndoRedoHistory();
        lifetime.Dispose();
    }
}
