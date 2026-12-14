using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// The first view uses the separate availability projection. No lot, identity,
// journal or workflow call is made for a reception/physician-only session.
internal sealed partial class StockPage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly StackPanel list = new() { Spacing = 5 };
    private readonly StackPanel detail = new() { Spacing = 10 };
    private readonly ScrollViewer listScroll;
    private readonly ScrollViewer detailScroll;
    private readonly InfoBar status = new() { IsClosable = false };
    private readonly ComboBox view = new() { MinWidth = 195 };
    private readonly Dictionary<string, (Control Input, TextBlock Error)> fields = [];
    private StockDesk desk;
    private string search = "";
    private StockFilter filter = new();
    public bool IsWorking { get; private set; }

    internal StockPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace)
    {
        this.api = api;
        this.dialogs = dialogs;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new StockDesk(api, ConfirmAsync);
        var layout = new Grid { RowSpacing = 8 };
        foreach (var type in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, type) });
        var toolbar = Horizontal();
        if (desk.Detailed)
        {
            foreach (var item in new[] { "Tồn thuốc và lô", "Cảnh báo hạn dùng", "Sổ kho", "Chờ quản lý duyệt", "Thuốc kiểm soát" })
                view.Items.Add(item);
            view.SelectedIndex = 0;
            AutomationProperties.SetName(view, "Chế độ xem kho");
            view.SelectionChanged += async (_, _) => await RunAsync(ReloadAsync);
            toolbar.Children.Add(view);
        }
        else toolbar.Children.Add(Title("Tồn khả dụng"));
        toolbar.Children.Add(Click("Tải lại", ReloadAsync));
        toolbar.Children.Add(Label("Số lượng theo đơn vị nhỏ nhất", "ClinicQuiet"));
        layout.Children.Add(toolbar);
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        Grid.SetRow(status, 1);
        layout.Children.Add(status);
        var columns = new Grid { ColumnSpacing = 12 };
        columns.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(43, GridUnitType.Star) });
        columns.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(57, GridUnitType.Star) });
        listScroll = Scroll(list);
        detailScroll = Scroll(detail);
        columns.Children.Add(Card(listScroll));
        var right = Card(detailScroll);
        Grid.SetColumn(right, 1);
        columns.Children.Add(right);
        Grid.SetRow(columns, 2);
        layout.Children.Add(columns);
        Content = layout;
        Loaded += LoadStock;
    }

    private async void LoadStock(object sender, RoutedEventArgs args)
    {
        Loaded -= LoadStock;
        await RunAsync(ReloadAsync);
    }

    private Task ReloadAsync()
    {
        desk = new StockDesk(api, ConfirmAsync);
        list.Children.Clear();
        fields.Clear();
        listScroll.ChangeView(null, 0, null, true);
        ResetDetail();
        return view.SelectedIndex switch
        {
            1 => AlertsAsync(),
            2 => LedgerAsync(null),
            3 => RequestsAsync(null),
            4 => ControlledCatalogAsync(0),
            _ => OverviewAsync()
        };
    }

    private async Task OverviewAsync()
    {
        var query = Input("Tìm mã hoặc tên thuốc", search);
        var bar = new Grid { ColumnSpacing = 8 };
        bar.ColumnDefinitions.Add(new ColumnDefinition());
        bar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        bar.Children.Add(query);
        var find = Click("Tìm", () => { search = query.Text.Trim(); return ReloadAsync(); });
        find.VerticalAlignment = VerticalAlignment.Bottom;
        Grid.SetColumn(find, 1);
        bar.Children.Add(find);
        list.Children.Add(bar);
        var drugs = await desk.AvailableAsync(search, scope);
        list.Children.Add(Title($"{drugs.Length} thuốc · Khả dụng"));
        var results = new StackPanel { Spacing = 2 };
        list.Children.Add(results);
        void Show(int offset)
        {
            results.Children.Clear();
            var pages = Horizontal();
            if (offset > 0) pages.Children.Add(Select("Trước", () => Show(offset - 50)));
            if (offset + 50 < drugs.Length) pages.Children.Add(Select("Tiếp", () => Show(offset + 50)));
            if (pages.Children.Count > 0) results.Children.Add(pages);
            foreach (var item in drugs.Skip(offset).Take(50))
                results.Children.Add(Row($"{item.DrugCode} · {item.Name}", $"{item.Available} {item.Unit}",
                    () => DrugAsync(item)));
            listScroll.ChangeView(null, 0, null, true);
        }
        Show(0);
        detail.Children.Add(Label(drugs.Length == 0 ? "Không có thuốc phù hợp."
            : desk.Detailed ? "Chọn thuốc để xem tồn từng lô." : "Chọn thuốc để xem hàm lượng và số lượng khả dụng."));
        if (desk.Keeper)
            detail.Children.Add(Label("Nhập kho và xuất theo FEFO ở thuốc đã chọn. Đề nghị hủy hoặc kiểm kê tại từng lô. Đảo dòng sai trong Sổ kho.", "ClinicQuiet"));
    }

    private async Task DrugAsync(StockDrug item)
    {
        ResetDetail();
        detail.Children.Add(Title($"{item.Name} · {item.DrugCode}"));
        detail.Children.Add(Label($"{item.Strength}  ·  Khả dụng: {item.Available} {item.Unit}"));
        if (!desk.Detailed) return;
        var lots = await desk.LotsAsync(item.DrugCode, scope);
        if (desk.Keeper)
        {
            var actions = Horizontal();
            actions.Children.Add(Select("Nhập kho", () => Receive(item)));
            if (item.Available > 0)
                actions.Children.Add(Select("Xuất / cấp phát", () => Issue(item)));
            detail.Children.Add(actions);
        }
        detail.Children.Add(Title("Từng lô · Hạn gần nhất trước"));
        if (lots.Length == 0) detail.Children.Add(Label("Chưa có lô thuốc."));
        foreach (var lot in lots)
        {
            detail.Children.Add(Row($"Lô {lot.LotNumber} · {lot.ExpiresOn:dd/MM/yyyy}", $"{lot.Balance} {lot.Unit}",
                () => { LotDetail(lot); return Task.CompletedTask; }));
            detail.Children.Add(Label($"Nhập {lot.ReceivedOn:dd/MM/yyyy} · {lot.Expiry}",
                lot.Expired ? "ExamError" : "ClinicQuiet"));
        }
    }

    private async Task AlertsAsync()
    {
        var rows = await desk.LotsAsync(null, scope);
        foreach (var expired in new[] { true, false })
        {
            var items = rows.Where(x => x.Expired == expired).ToArray();
            var title = Title((expired ? "Đã hết hạn · Khóa xuất" : "Còn 0–90 ngày") + $" ({items.Length})");
            if (expired) title.Foreground = Paint("ExamError");
            list.Children.Add(title);
            foreach (var lot in items)
            {
                list.Children.Add(Row($"{lot.Name} · {lot.LotNumber}", $"{lot.Balance} {lot.Unit}",
                    () => { LotDetail(lot); return Task.CompletedTask; }));
                list.Children.Add(Label($"{lot.ExpiresOn:dd/MM/yyyy} · {lot.Expiry}", expired ? "ExamError" : "ClinicQuiet"));
            }
        }
        detail.Children.Add(Label("Chỉ cảnh báo, không tự hủy. Chọn lô để xem chi tiết."));
    }

    private void LotDetail(StockLot lot)
    {
        ResetDetail();
        detail.Children.Add(Title(lot.Label));
        detail.Children.Add(Label($"Nhập {lot.ReceivedOn:dd/MM/yyyy} · Tồn lô {lot.Balance} {lot.Unit}"));
        detail.Children.Add(Label(lot.Expiry, lot.Expired ? "ExamError" : "ClinicQuiet"));
        if (!desk.Keeper) return;
        var actions = Horizontal();
        if (lot.Balance > 0) actions.Children.Add(Select("Đề nghị hủy", () => Request(lot, "dispose")));
        actions.Children.Add(Select("Kiểm kê", () => Request(lot, "adjust")));
        detail.Children.Add(actions);
    }

    private async Task LedgerAsync(long? before)
    {
        if (before is null)
        {
            var code = Input("Mã thuốc", filter.DrugCode);
            var lot = Input("Số lô", filter.LotNumber);
            var from = Input("Từ ngày", filter.From);
            var to = Input("Đến ngày", filter.To);
            from.PlaceholderText = to.PlaceholderText = "dd/MM/yyyy";
            list.Children.Add(Pair(Field("drug_code", code), Field("lot_number", lot)));
            list.Children.Add(Pair(Field("from", from), Field("to", to)));
            var kind = new ComboBox { MinWidth = 143 };
            AutomationProperties.SetName(kind, "Loại biến động");
            var options = new[] { "", "receive", "issue", "dispose", "adjust", "reverse" };
            foreach (var id in options) kind.Items.Add(id == "" ? "Tất cả" : StockRules.Kind(id));
            kind.SelectedIndex = Array.IndexOf(options, filter.Kind);
            var buttons = Horizontal();
            buttons.Children.Add(kind);
            buttons.Children.Add(Click("Lọc sổ", () =>
            {
                filter = new StockFilter(code.Text, lot.Text, from.Text, to.Text, options[kind.SelectedIndex]);
                return ReloadAsync();
            }));
            buttons.Children.Add(Click("Bỏ lọc", () => { filter = new(); return ReloadAsync(); }));
            list.Children.Add(buttons);
            detail.Children.Add(Label("Chọn một dòng để xem chứng từ và đối chiếu tồn sau biến động."));
        }
        var page = await desk.LedgerAsync(filter, before, scope);
        foreach (var row in page.Items)
        {
            list.Children.Add(Row($"#{row.Id} · {row.DrugCode} · {row.LotNumber}",
                $"{row.Delta:+0;-0;0} {row.Unit}", () => { Entry(row); return Task.CompletedTask; }));
            list.Children.Add(Label($"{BillingRules.Time(row.CreatedAt)} · {StockRules.Kind(row.Kind)}", "ClinicQuiet"));
        }
        More(page.Items.Length, page.Next, LedgerAsync);
    }

    private void Entry(StockEntry row)
    {
        ResetDetail();
        detail.Children.Add(Title($"#{row.Id} · {StockRules.Kind(row.Kind)} · {row.Document}"));
        detail.Children.Add(Label($"{row.Name} ({row.DrugCode}) · Lô {row.LotNumber} · Hạn {row.ExpiresOn:dd/MM/yyyy}"));
        detail.Children.Add(Title($"{row.Delta:+0;-0;0} {row.Unit} · Tồn sau: {row.Balance} {row.Unit}"));
        detail.Children.Add(Label($"{row.Actor} (#{row.ActorId}) · {BillingRules.Time(row.CreatedAt)}"));
        if (row.Source is not null) detail.Children.Add(Label($"Ngày nhập {row.ReceivedOn:dd/MM/yyyy} · Nguồn: {row.Source} · {row.PackCount} {row.PackUnit} × {row.UnitsPerPack}"));
        if (row.OriginalId is long id) detail.Children.Add(Label($"Đảo dòng gốc #{id}"));
        if (row.Reason is not null) detail.Children.Add(Label($"Lý do: {row.Reason}"));
        if (row.ApprovedBy is not null) detail.Children.Add(Label($"Quản lý duyệt: {row.ApprovedBy}"));
        if (row.SaleId is long saleId)
        {
            detail.Children.Add(Label($"Phiếu bán thuốc #{saleId} · Xử lý trả thuốc riêng, không đảo xuất bán."));
            return;
        }
        if (!desk.Keeper || row.Kind == "reverse") return;
        detail.Children.Add(Click("Đề nghị đảo dòng", async () =>
        {
            var lots = await desk.LotsAsync(row.DrugCode, scope);
            var lot = lots.SingleOrDefault(x => x.LotId == row.LotId) ?? throw new StockError("Không tìm thấy lô gốc.");
            Request(lot, "reverse", row);
        }));
    }

    private async Task RequestsAsync(long? before)
    {
        var page = await desk.RequestsAsync(before, scope);
        if (before is null)
        {
            list.Children.Add(Title("Đề nghị chưa duyệt"));
            detail.Children.Add(Label("Chọn đề nghị để kiểm tra thông tin. Người lập không được tự duyệt."));
        }
        foreach (var row in page.Items)
        {
            list.Children.Add(Row($"#{row.RequestId} · {row.Document} · {row.DrugCode}", $"{row.Delta:+0;-0;0} {row.Unit}",
                () =>
                {
                    ResetDetail();
                    detail.Children.Add(Title($"Đề nghị #{row.RequestId}"));
                    detail.Children.Add(Label(row.Details));
                    if (desk.CanApprove(row))
                        detail.Children.Add(Submit("Kiểm tra và duyệt", () => desk.ApproveAsync(row, scope)));
                    else detail.Children.Add(Label("Cần một quản lý khác người lập duyệt.", "ClinicQuiet"));
                    return Task.CompletedTask;
                }));
        }
        More(page.Items.Length, page.Next, RequestsAsync);
    }

    private void More(int count, long? next, Func<long?, Task> load)
    {
        if (count == 0) list.Children.Add(Label("Không có dữ liệu phù hợp."));
        if (next is not long cursor) return;
        Button button = null!;
        button = Click("Xem thêm", async () =>
        {
            await load(cursor);
            list.Children.Remove(button);
        });
        list.Children.Add(button);
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = false;
        status.IsOpen = false;
        foreach (var (input, error) in fields.Values)
        {
            error.Visibility = Visibility.Collapsed;
            AutomationProperties.SetIsDataValidForForm(input, true);
            AutomationProperties.SetHelpText(input, "");
        }
        try { await work(); }
        catch (Exception error)
        {
            if (scope.IsCancellationRequested) return;
            var failure = StockRules.Explain(error);
            if (fields.TryGetValue(failure.Field, out var target))
            {
                target.Error.Text = failure.Message;
                target.Error.Visibility = Visibility.Visible;
                AutomationProperties.SetIsDataValidForForm(target.Input, false);
                AutomationProperties.SetHelpText(target.Input, failure.Message);
                target.Error.StartBringIntoView();
            }
            else detail.Children.Add(Label(failure.Message, "ExamError"));
            Notice(failure.Message + (desk.NeedsReload ? " Chọn Tải lại trước khi thao tác tiếp." : ""), InfoBarSeverity.Error);
        }
        finally { IsWorking = false; IsEnabled = true; }
    }

    private Task<bool> ConfirmAsync(string title, string details, string action) =>
        AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, details, action, scope);

    private Button Submit(string title, Func<Task<bool>> send)
    {
        var button = Click(title, async () =>
        {
            if (!await send()) return;
            try { await ReloadAsync(); }
            catch (Exception)
            {
                Notice("Máy chủ đã xác nhận nhưng chưa tải lại được. Chọn Tải lại, không gửi lại chứng từ.", InfoBarSeverity.Warning);
                return;
            }
            Notice("Máy chủ đã xác nhận. Đã tải lại dữ liệu kho.", InfoBarSeverity.Success);
        });
        PrescriptionWarningDialog.SuppressEnter(button);
        button.Background = Paint("ClinicAccent");
        button.Foreground = Paint("ClinicWhite");
        return button;
    }

    private void Notice(string text, InfoBarSeverity severity)
    {
        status.Severity = severity;
        status.Message = text;
        status.IsOpen = true;
    }

    private void ResetDetail()
    {
        detail.Children.Clear();
        foreach (var key in fields.Keys.Where(k => k is not ("drug_code" or "lot_number" or "from" or "to") || view.SelectedIndex != 2).ToArray())
            fields.Remove(key);
        detailScroll.ChangeView(null, 0, null, true);
    }

    public void Dispose()
    {
        Loaded -= LoadStock;
        lifetime.Cancel();
        lifetime.Dispose();
        fields.Clear();
        list.Children.Clear();
        detail.Children.Clear();
    }
}
