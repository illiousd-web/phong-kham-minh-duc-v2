using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// The same navigation entry exposes only the sections allowed by the session.
// The warehouse projection has no patient or payment information.
internal sealed partial class DrugSalesPage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly ComboBox view = new() { MinWidth = 204 };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly StackPanel list = new() { Spacing = 4 };
    private readonly StackPanel detail = new() { Spacing = 10 };
    private readonly ScrollViewer listScroll = null!, detailScroll = null!;
    private readonly Dictionary<string, (Control Input, TextBlock Error)> fields = [];
    private readonly Dictionary<string, ComboBoxItem> views = [];
    private DrugSaleDesk desk;
    private DrugSale? selected;
    public bool IsWorking { get; private set; }

    internal DrugSalesPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace)
    {
        this.api = api;
        this.dialogs = dialogs;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new DrugSaleDesk(api, ConfirmAsync);
        void Add(string tag, string caption)
        {
            views[tag] = new ComboBoxItem { Tag = tag, Content = caption };
            view.Items.Add(views[tag]);
        }
        if (desk.Reception || desk.Manager)
        {
            Add("orders", "Đơn đã hoàn tất");
            Add("receipts", "Phiếu bán thuốc");
            Add("returns", "Đề nghị trả thuốc");
        }
        if (desk.Manager || desk.Keeper) Add("disposals", "Tiêu hủy thuốc trả");
        Add("prices", "Bảng giá thuốc");
        view.SelectedIndex = 0;
        AutomationProperties.SetName(view, "Nghiệp vụ thuốc");
        view.SelectionChanged += async (_, _) => await RunAsync(() => ReloadAsync());

        var layout = new Grid { RowSpacing = 8 };
        foreach (var type in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, type) });
        var bar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
        bar.Children.Add(view);
        bar.Children.Add(Click("Tải lại", () => ReloadAsync()));
        if (desk.Reception) bar.Children.Add(Text("F4 · Xem biên lai của phiếu đã chọn", "ClinicQuiet"));
        layout.Children.Add(bar);
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        Grid.SetRow(notice, 1);
        layout.Children.Add(notice);
        var columns = new Grid { ColumnSpacing = 12 };
        foreach (var pane in new[] { list, detail })
        {
            columns.ColumnDefinitions.Add(new ColumnDefinition { Width =
                new GridLength(pane == list ? 2 : 3, GridUnitType.Star) });
            var scroll = new ScrollViewer { Content = pane, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
            if (pane == list) listScroll = scroll;
            else detailScroll = scroll;
            var card = new Border { Child = scroll, Style = (Style)Application.Current.Resources["ExamCard"] };
            Grid.SetColumn(card, columns.Children.Count);
            columns.Children.Add(card);
        }
        Grid.SetRow(columns, 2);
        layout.Children.Add(columns);
        Content = layout;
        Loaded += Load;
    }

    private async void Load(object sender, RoutedEventArgs args)
    {
        Loaded -= Load;
        await RunAsync(() => ReloadAsync());
    }

    private async Task ReloadAsync(string? section = null, long? receipt = null)
    {
        if (section is not null) view.SelectedItem = views[section];
        desk = new DrugSaleDesk(api, ConfirmAsync);
        list.Children.Clear();
        listScroll.ChangeView(null, 0, null, true);
        ResetDetail();
        detail.Children.Add(Text("Chọn một dòng bên trái để xem chi tiết.", "ClinicQuiet"));
        switch ((string)((ComboBoxItem)view.SelectedItem).Tag)
        {
            case "orders":
                await PageAsync<SaleOrder>(null, desk.OrdersAsync, row =>
                    Row($"#{row.VisitId} · {row.PatientName}", $"Bệnh nhân {row.PatientCode ?? $"#{row.PatientId}"}", () => Order(row)));
                break;
            case "receipts":
                await PageAsync<DrugSale>(null, desk.ReceiptsAsync, sale =>
                {
                    Row($"#{sale.SaleId} · {sale.PatientName}", $"{SaleRules.Status(sale.Status)} · {sale.Total}",
                        () => Receipt(sale));
                    if (receipt == sale.SaleId) Receipt(sale);
                });
                if (receipt.HasValue && selected is null)
                {
                    var page = await desk.ReceiptsAsync(checked(receipt.Value + 1), scope);
                    Receipt(page.Items.Single(x => x.SaleId == receipt.Value));
                }
                break;
            case "returns":
                await PageAsync<SaleReturn>(null, desk.ReturnsAsync, row =>
                    Row($"#{row.RequestId} · Phiếu bán #{row.SaleId}", $"{SaleRules.Status(row.Status)} · {row.Amount}",
                        () => Return(row)));
                break;
            case "disposals":
                var rows = await desk.DisposalsAsync(scope);
                foreach (var group in rows.GroupBy(x => x.RefundId).OrderBy(g => g.First().Acknowledged))
                {
                    var first = group.First();
                    Row($"Hoàn #{group.Key} · Phiếu #{first.SaleId}", first.Acknowledged ? "Đã tiêu hủy" : "Chờ tiêu hủy",
                        () => Disposal(group.ToArray()));
                }
                if (rows.Length == 0) list.Children.Add(Text("Chưa có thuốc trả."));
                break;
            case "prices":
                Prices(await desk.PricesAsync(scope));
                break;
        }
    }

    private async Task PageAsync<T>(long? before, Func<long?, CancellationToken, Task<SalePage<T>>> load, Action<T> add)
    {
        var page = await load(before, scope);
        foreach (var item in page.Items) add(item);
        if (before is null && page.Items.Length == 0) list.Children.Add(Text("Chưa có dữ liệu."));
        if (page.Next is not long next) return;
        Button more = null!;
        more = Click("Xem thêm", async () =>
        {
            await PageAsync(next, load, add);
            list.Children.Remove(more);
        });
        list.Children.Add(more);
    }

    private void Row(string title, string subtitle, Action open)
    {
        var item = Click(title, () => { ResetDetail(); open(); return Task.CompletedTask; });
        item.Height = (double)Application.Current.Resources["QueueRowHeight"];
        item.HorizontalAlignment = HorizontalAlignment.Stretch;
        item.HorizontalContentAlignment = HorizontalAlignment.Left;
        item.Content = new TextBlock { Text = title, TextTrimming = TextTrimming.CharacterEllipsis };
        AutomationProperties.SetName(item, title + " · " + subtitle);
        list.Children.Add(item);
        list.Children.Add(Text(subtitle, "ClinicQuiet"));
    }

    private void ResetDetail()
    {
        selected = null;
        fields.Clear();
        detail.Children.Clear();
        detailScroll.ChangeView(null, 0, null, true);
    }

    private Task<bool> ConfirmAsync(string title, string details, string action) =>
        AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, details, action, scope);

    private async Task RunAsync(Func<Task> operation)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = false;
        notice.IsOpen = false;
        foreach (var (input, message) in fields.Values)
        {
            message.Visibility = Visibility.Collapsed;
            AutomationProperties.SetIsDataValidForForm(input, true);
            AutomationProperties.SetHelpText(input, "");
        }
        try { await operation(); }
        catch (Exception error)
        {
            if (scope.IsCancellationRequested) return;
            var failure = SaleRules.Explain(error);
            var field = failure.Field;
            if (field.StartsWith("quantity:") && fields.ContainsKey("price")) field = "price";
            if (field == "quantity") field = fields.Keys.FirstOrDefault(k => k.StartsWith("quantity:")) ?? field;
            if (fields.TryGetValue(field, out var entry))
            {
                entry.Error.Text = failure.Message;
                entry.Error.Visibility = Visibility.Visible;
                AutomationProperties.SetIsDataValidForForm(entry.Input, false);
                AutomationProperties.SetHelpText(entry.Input, failure.Message);
                entry.Error.StartBringIntoView();
            }
            Notify(failure.Message + (desk.NeedsReload ? " Chọn Tải lại để đối chiếu trước khi thao tác tiếp." : ""),
                InfoBarSeverity.Error);
        }
        finally { IsEnabled = true; IsWorking = false; }
    }

    private void Notify(string message, InfoBarSeverity severity = InfoBarSeverity.Success)
    {
        notice.Message = message;
        notice.Severity = severity;
        notice.IsOpen = true;
    }

    private Button Click(string caption, Func<Task> work)
    {
        var button = new Button { Content = caption };
        button.Click += async (_, _) => await RunAsync(work);
        return button;
    }

    private void Submit(string caption, Func<Task<long?>> work, string result, string? section = null, bool paid = false)
    {
        var button = Click(caption, async () =>
        {
            if (await work() is not long id) return;
            var done = $"{result} #{id}.";
            try { await ReloadAsync(section, paid ? id : null); }
            catch (Exception)
            {
                Notify(done + " Chưa tải lại được. Chọn Tải lại, không gửi lại.", InfoBarSeverity.Warning);
                return;
            }
            Notify(done);
        });
        PrescriptionWarningDialog.SuppressEnter(button);
        button.Background = Paint("ClinicAccent");
        button.Foreground = Paint("ClinicWhite");
        detail.Children.Add(button);
    }

    internal Task PreviewAsync(Window window) => RunAsync(async () =>
    {
        if (selected is not DrugSale target) throw new SaleError("Chọn một phiếu bán thuốc trước khi nhấn F4.");
        var paper = await desk.PreviewAndIssueAsync(target, scope);
        if (paper is null) return;
        bool submitted = false;
        try
        {
            using var printer = new ReceiptPrint(window, paper);
            submitted = await printer.ShowAsync(scope);
        }
        catch (Exception) { /* No patient details or device errors in logs. */ }
        var result = submitted ? "Đã gửi hàng đợi in. Kiểm tra bản giấy." :
            "Đã cấp bản in nhưng chưa xác nhận gửi in. Kiểm tra máy in, giấy A4 dọc. Lần sau là IN LẠI.";
        try { await ReloadAsync("receipts", target.SaleId); }
        catch (Exception) { Notify(result + " Chọn Tải lại để đối chiếu.", InfoBarSeverity.Warning); return; }
        Notify(result, submitted ? InfoBarSeverity.Success : InfoBarSeverity.Warning);
    });

    private static Brush Paint(string key) => (Brush)Application.Current.Resources[key];
    private static TextBlock Text(string text, string color = "ClinicInk") =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, Foreground = Paint(color), VerticalAlignment = VerticalAlignment.Center };
    private void Title(string text) => detail.Children.Add(new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap,
        Style = (Style)Application.Current.Resources["ExamSectionTitle"] });

    private void Field(string name, Control input)
    {
        var error = Text("", "ExamError");
        error.Visibility = Visibility.Collapsed;
        fields.Add(name, (input, error));
        detail.Children.Add(input);
        detail.Children.Add(error);
    }

    private TextBox Input(string key, string header, string initial = "", int limit = 100)
    {
        var input = new TextBox { Header = header, Text = initial, MaxLength = limit,
            IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        Field(key, input);
        return input;
    }

    public void Dispose()
    {
        Loaded -= Load;
        lifetime.Cancel();
        lifetime.Dispose();
        fields.Clear();
        list.Children.Clear();
        detail.Children.Clear();
        selected = null;
    }
}
