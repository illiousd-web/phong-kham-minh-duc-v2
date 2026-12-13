using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// Both panels have their own scroll region. Only the selected visit is fetched
// with payment references. No writes run on selection, navigation or timers.
internal sealed partial class BillingPage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private BillingDesk desk;
    private readonly DialogGate dialogs;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly bool pricesOnly;
    private readonly Grid body = new() { ColumnSpacing = 12 };
    private readonly StackPanel directory = new() { Spacing = 2 };
    private readonly StackPanel detail = new() { Spacing = 10 };
    private readonly ScrollViewer detailScroll;
    private readonly InfoBar message = new() { IsClosable = false };
    private readonly ComboBox filter = new() { MinWidth = 172 };
    private readonly Stack<long> cursors = new();
    private readonly Button previous = new() { Content = "Trước", IsEnabled = false };
    private readonly Button next = new() { Content = "Tiếp", IsEnabled = false };
    private long? nextCursor;
    private Bill? selected;
    private string Filter => (string)((ComboBoxItem)filter.SelectedItem).Tag;
    public bool IsWorking { get; private set; }

    internal BillingPage(ClinicApi api, DialogGate dialogs, bool pricesOnly, CancellationToken workspace)
    {
        this.api = api;
        desk = new BillingDesk(api);
        this.dialogs = dialogs;
        this.pricesOnly = pricesOnly;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        AutomationProperties.SetLiveSetting(message, AutomationLiveSetting.Polite);
        var layout = new Grid { RowSpacing = 8 };
        foreach (var type in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, type) });
        var toolbar = Horizontal();
        if (!pricesOnly)
        {
            foreach (var key in new[] { "pending", "paid", "refunded", "cancelled", "no_charge", "active" })
                if (key != "active" || desk.Manager)
                    filter.Items.Add(new ComboBoxItem { Tag = key, Content = BillingRules.Status(key) });
            filter.SelectedIndex = 0;
            AutomationProperties.SetName(filter, "Trạng thái thu tiền");
            filter.SelectionChanged += async (_, _) => await RunAsync(ReloadAsync);
            toolbar.Children.Add(filter);
        }
        toolbar.Children.Add(Click("Tải lại", ReloadAsync));
        if (!pricesOnly)
        {
            next.Click += async (_, _) => await RunAsync(async () =>
            {
                if (nextCursor is long cursor) { cursors.Push(cursor); await ListAsync(); }
            });
            previous.Click += async (_, _) => await RunAsync(async () =>
            {
                if (cursors.Count > 1) { cursors.Pop(); await ListAsync(); }
            });
            toolbar.Children.Add(previous);
            toolbar.Children.Add(next);
            body.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(4, GridUnitType.Star) });
            body.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(6, GridUnitType.Star) });
            body.Children.Add(Card(Scroll(directory)));
        }
        layout.Children.Add(toolbar);
        Grid.SetRow(message, 1);
        layout.Children.Add(message);
        Grid.SetRow(body, 2);
        layout.Children.Add(body);
        detailScroll = Scroll(detail);
        var card = Card(detailScroll);
        if (!pricesOnly) Grid.SetColumn(card, 1);
        body.Children.Add(card);
        Content = layout;
        Loaded += FirstLoad;
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        await RunAsync(ReloadAsync);
    }

    private async Task ReloadAsync()
    {
        desk = new BillingDesk(api);
        selected = null;
        detail.Children.Clear();
        if (pricesOnly) RenderPrices(await desk.PricesAsync(scope));
        else
        {
            cursors.Clear();
            cursors.Push(0);
            await ListAsync();
        }
    }

    private async Task ListAsync()
    {
        selected = null;
        directory.Children.Clear();
        detail.Children.Clear();
        previous.IsEnabled = cursors.Count > 1;
        next.IsEnabled = false;
        nextCursor = null;
        var page = await desk.ListAsync(Filter, cursors.Peek(), scope);
        nextCursor = page.Next;
        next.IsEnabled = nextCursor.HasValue;
        directory.Children.Add(Title(BillingRules.Status(Filter)));
        directory.Children.Add(Note("Lượt · Mã bệnh nhân · Họ tên"));
        foreach (var bill in page.Items)
        {
            var caption = bill.Anomaly ? $"#{bill.VisitId} · Cần kiểm tra · CHƯA XÁC ĐỊNH" :
                $"#{bill.VisitId} · {bill.Code} · {bill.FullName}";
            var row = Click("", () => OpenAsync(bill.VisitId));
            row.Content = new TextBlock { Text = caption, TextTrimming = TextTrimming.CharacterEllipsis };
            row.Height = (double)Application.Current.Resources["QueueRowHeight"];
            row.HorizontalAlignment = HorizontalAlignment.Stretch;
            row.HorizontalContentAlignment = HorizontalAlignment.Left;
            AutomationProperties.SetName(row, caption);
            directory.Children.Add(row);
        }
        if (page.Items.Length == 0) directory.Children.Add(Note("Không có lượt ở trạng thái này."));
        detail.Children.Add(Note("Chọn lượt bên trái để kiểm tra thông tin và thao tác."));
    }

    private async Task OpenAsync(long visitId)
    {
        selected = null;
        detail.Children.Clear();
        Display(await desk.ReadAsync(visitId, scope));
    }

    private void Display(Bill bill)
    {
        selected = bill;
        detail.Children.Clear();
        detailScroll.ChangeView(null, 0, null, true);
        detail.Children.Add(Title(bill.Label));
        detail.Children.Add(Note(BillingRules.Status(bill.Status) + $"   ·   Ngày khám {bill.ServiceDate}" +
            (bill.ExamRevision is long revision ? $"   ·   Phiếu khám v{revision}" : "")));
        if (bill.Anomaly)
        {
            detail.Children.Add(Label("Không thể thao tác. Báo quản lý kiểm tra dữ liệu."));
            return;
        }
        if (bill.ReceiptId is long id)
        {
            detail.Children.Add(Title($"Phiếu thu số {id}" + (bill.PriceVersion is long v ? $" · Bảng giá v{v}" : "")));
            foreach (var item in bill.Items) detail.Children.Add(Label($"{item.Name} ({item.Code})   ·   {item.Price}"));
            if (bill.Items.Length != 0)
                detail.Children.Add(Label($"Cộng: {bill.Total}   ·   Đã giảm: {bill.Discount}"));
        }
        if (bill.IsCollected)
        {
            detail.Children.Add(Title($"Đã thu {bill.Paid} · {BillingRules.Method(bill.Method)}"));
            if (bill.Method == "transfer") detail.Children.Add(Label($"Mã giao dịch: {bill.TransactionCode}"));
            detail.Children.Add(Note($"{bill.Collector}   ·   {BillingRules.Time(bill.PaidAt)}"));
            if (bill.Status == "refunded")
            {
                detail.Children.Add(Title($"Đã hoàn {bill.Refund} · {BillingRules.Method(bill.RefundMethod)}"));
                if (bill.RefundMethod == "transfer")
                    detail.Children.Add(Label($"Mã giao dịch hoàn: {bill.RefundTransactionCode}"));
            }
            detail.Children.Add(Note(bill.PrintCount == 0 ? "Chưa cấp bản in." :
                $"Đã cấp {bill.PrintCount} bản · Lần cuối: {BillingRules.Time(bill.PrintedAt)}"));
            if (desk.Reception) detail.Children.Add(Note("Nhấn In · F4 để xem trước biên lai A4."));
        }
        if (desk.Allows(bill, BillAction.Select))
        {
            if (bill.ReceiptId is null) detail.Children.Add(Note("Chưa lập phiếu. Chọn dịch vụ trước khi thu."));
            detail.Children.Add(Click(bill.ReceiptId is null ? "Chọn dịch vụ" : "Đổi dịch vụ",
                async () => ServiceSelection(bill, await desk.PricesAsync(scope))));
        }
        if (bill.CanPay)
        {
            detail.Children.Add(Title($"Phải thu: {bill.Due}"));
            if (desk.Allows(bill, BillAction.Pay)) Payment(bill);
        }
        else if (bill.Status == "pending" && !desk.Reception)
            detail.Children.Add(Note("Chờ lễ tân lập phiếu trước khi duyệt giảm."));
        if (desk.Manager) Adjustments(bill);
    }

    private async Task AfterChange(Task<Bill> work)
    {
        var current = await work;
        await ListAsync();
        Display(current);
        Notice($"Đã ghi nhận · {current.Label} · {BillingRules.Status(current.Status)}");
    }

    internal Task PreviewAsync(Window window) => RunAsync(async () =>
    {
        if (selected is not Bill target || !desk.Allows(target, BillAction.Print))
            throw new BillingError("Chọn phiếu đã thu, đã hủy hoặc đã hoàn tiền để xem biên lai.");
        if (desk.NeedsReload) throw new BillingError("Tải lại và chọn phiếu trước khi in.");
        var preview = await desk.ReadAsync(target.VisitId, scope);
        Display(preview);
        if (preview.ReceiptId != target.ReceiptId || preview.Version != target.Version)
            throw new BillingError("Phiếu đã thay đổi. Kiểm tra lại rồi nhấn F4.");
        var copy = ReceiptText.Preview(preview);
        var content = copy.Stamp + "\n" + copy.Heading + "\n\n" + string.Join("\n", copy.Lines) +
            "\n\nMỗi lần mở cửa sổ in sẽ cấp một bản. Nếu hủy, bản tiếp theo vẫn là IN LẠI.";
        if (!await Confirm("Xem trước biên lai A4", content, "Cấp một bản và mở cửa sổ in")) return;
        var issued = await desk.IssueAsync(preview, scope);
        Display(issued);
        try
        {
            using var printer = new ReceiptPrint(window, ReceiptText.Issued(issued));
            if (await printer.ShowAsync(scope))
            {
                Notice("Đã gửi tới hàng đợi in. Kiểm tra bản giấy trên máy in.");
                return;
            }
        }
        catch (Exception) { /* No device text or patient details in errors. */ }
        Notice($"Đã cấp lần {issued.PrintCount}. Chưa xác nhận gửi in. Kiểm tra khổ A4 dọc, một bản; lần sau sẽ có dấu IN LẠI.", true);
    });

    private async Task RunAsync(Func<Task> operation)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = false;
        message.IsOpen = false;
        try { await operation(); }
        catch (Exception e)
        {
            if (scope.IsCancellationRequested) return;
            if (desk.NeedsReload)
            {
                selected = null;
                detail.Children.Clear();
                detail.Children.Add(Label("Tải lại và kiểm tra trạng thái trước khi thực hiện thao tác mới."));
                directory.Children.Clear();
                previous.IsEnabled = next.IsEnabled = false;
            }
            Notice(BillingDesk.Message(e), true);
        }
        finally { IsWorking = false; IsEnabled = true; }
    }

    private Task<bool> Confirm(string title, string text, string action) =>
        AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, text, action, scope);

    private void Notice(string text, bool warning = false)
    {
        message.Severity = warning ? InfoBarSeverity.Warning : InfoBarSeverity.Success;
        message.Message = text;
        message.IsOpen = true;
    }

    private Button Click(string title, Func<Task> work, bool sensitive = false)
    {
        var button = new Button { Content = title };
        if (sensitive)
        {
            PrescriptionWarningDialog.SuppressEnter(button);
            button.Background = (Brush)Application.Current.Resources["ClinicAccent"];
            button.Foreground = (Brush)Application.Current.Resources["ClinicWhite"];
        }
        button.Click += async (_, _) => await RunAsync(work);
        return button;
    }

    private static TextBlock Title(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["ExamSectionTitle"] };
    private static TextBlock Label(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static TextBlock Note(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap,
        Foreground = (Brush)Application.Current.Resources["ClinicQuiet"] };
    private static Border Card(UIElement content) => new()
        { Child = content, Style = (Style)Application.Current.Resources["ExamCard"] };
    private static ScrollViewer Scroll(UIElement content) => new()
        { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
    private static StackPanel Horizontal() => new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    private static TextBox Input(string header, int limit = 100) => new()
        { Header = header, MaxLength = limit, IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };

    public void Dispose()
    {
        Loaded -= FirstLoad;
        lifetime.Cancel();
        lifetime.Dispose();
        selected = null;
        detail.Children.Clear();
        directory.Children.Clear();
    }
}
