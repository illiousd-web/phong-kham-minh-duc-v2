using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed class AppointmentPage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly AppointmentContext? context;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly TextBox from = Input("Từ ngày (dd/MM/yyyy)");
    private readonly TextBox to = Input("Đến ngày (dd/MM/yyyy)");
    private readonly TextBox query = Input("Tên hoặc mã bệnh nhân");
    private readonly ComboBox status = new() { Header = "Trạng thái" };
    private readonly ListView rows = new() { SelectionMode = ListViewSelectionMode.Single };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly TextBlock listState = new() { TextWrapping = TextWrapping.Wrap };
    private readonly TextBlock detail = new() { TextWrapping = TextWrapping.Wrap };
    private readonly StackPanel actions = new() { Spacing = 8 };
    private readonly Button apply = new() { Content = "Tải lịch" };
    private readonly Button today = new() { Content = "Hôm nay" };
    private readonly Button nextPage = new() { Content = "Trang sau" };
    private readonly Button priorPage = new() { Content = "Trang trước" };
    private readonly Button create = new() { Content = "Tạo lịch hẹn" };
    private readonly Button? createForContext;
    private readonly ProgressRing loading = new() { Width = 23, Height = 23, IsActive = false, Visibility = Visibility.Collapsed };
    private static readonly string?[] Statuses = [null, "scheduled", "arrived", "completed", "no_show", "cancelled"];
    private long offset;
    private long? next;
    private Filter? loadedFilter;
    private bool busy;
    private sealed record Filter(DateOnly From, DateOnly To, string Query, string? Status);
    private Appointment? Selected => (rows.SelectedItem as ListViewItem)?.Tag as Appointment;
    public bool IsWorking => busy;
    public long? PrintId => !busy && loadedFilter is not null && ActiveFilter() == loadedFilter &&
        Selected is Appointment row && AppointmentRules.DateProblem(row) is null ? row.Id : null;

    public AppointmentPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace, AppointmentContext? context)
    {
        this.api = api;
        this.dialogs = dialogs;
        this.context = context;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        var heading = new StackPanel { Spacing = 8 };
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        AutomationProperties.SetLiveSetting(listState, AutomationLiveSetting.Polite);
        AutomationProperties.SetName(rows, "Danh sách lịch hẹn");
        heading.Children.Add(notice);
        var fields = new Grid { ColumnSpacing = 8 };
        foreach (var input in new FrameworkElement[] { from, to, query, status })
        {
            Grid.SetColumn(input, fields.ColumnDefinitions.Count);
            fields.ColumnDefinitions.Add(new ColumnDefinition());
            fields.Children.Add(input);
        }
        heading.Children.Add(fields);
        foreach (var item in Statuses) status.Items.Add(item is null ? "Tất cả" : AppointmentRules.StatusText(item));
        status.SelectedIndex = 0;
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var button in new[] { apply, today, create, priorPage, nextPage }) buttons.Children.Add(button);
        buttons.Children.Add(loading);
        heading.Children.Add(buttons);
        if (context is not null)
        {
            createForContext = new Button { Content = context.VisitId is null
                ? $"Hẹn cho {context.Patient.Code}" : $"Hẹn từ lượt khám #{context.VisitId}" };
            createForContext.Click += async (_, _) => await RunAsync(() => OpenEditorAsync(null, context));
            heading.Children.Add(createForContext);
        }
        heading.Children.Add(listState);
        var body = new Grid { RowSpacing = 10 };
        body.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        body.RowDefinitions.Add(new RowDefinition());
        body.Children.Add(heading);
        var cards = new Grid { ColumnSpacing = 12 };
        cards.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(3, GridUnitType.Star) });
        cards.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(2, GridUnitType.Star) });
        var selected = new StackPanel { Spacing = 8 };
        selected.Children.Add(new TextBlock { Text = "Chi tiết lịch hẹn" });
        selected.Children.Add(detail);
        selected.Children.Add(actions);
        var details = Card(new ScrollViewer { Content = selected, VerticalScrollBarVisibility = ScrollBarVisibility.Auto });
        Grid.SetColumn(details, 1);
        cards.Children.Add(Card(rows));
        cards.Children.Add(details);
        Grid.SetRow(cards, 1);
        body.Children.Add(cards);
        Content = body;
        SetDates(AppointmentRules.LocalDate(DateTimeOffset.UtcNow));
        from.TextChanged += (_, _) => RefreshActions();
        to.TextChanged += (_, _) => RefreshActions();
        query.TextChanged += (_, _) => RefreshActions();
        status.SelectionChanged += (_, _) => RefreshActions();
        rows.SelectionChanged += (_, _) => RefreshActions();
        apply.Click += async (_, _) => await RunAsync(() => LoadAsync(0));
        today.Click += async (_, _) =>
        {
            SetDates(AppointmentRules.LocalDate(DateTimeOffset.UtcNow));
            await RunAsync(() => LoadAsync(0));
        };
        nextPage.Click += async (_, _) => { if (next is long index) await RunAsync(() => LoadAsync(index)); };
        priorPage.Click += async (_, _) => await RunAsync(() => LoadAsync(Math.Max(0, offset - 25)));
        create.Click += async (_, _) => await RunAsync(() => OpenEditorAsync(null, null));
        Loaded += OnLoaded;
        RefreshActions();
    }

    private async void OnLoaded(object sender, RoutedEventArgs e)
    {
        Loaded -= OnLoaded;
        // A patient/visit launch is a prefilled, unsaved draft, not a POST.
        if (context is not null) await RunAsync(() => OpenEditorAsync(null, context));
        else await RunAsync(() => LoadAsync(0));
    }

    private static Border Card(UIElement child) => new()
    {
        Style = (Style)Application.Current.Resources["ExamCard"], Child = child
    };

    // MaxLength would clip pasted input by UTF-16 units before validation.
    // Keep the complete input so the user can correct it without losing text.
    internal static TextBox Input(string header, string text = "") => new()
    {
        Header = header, Text = text, IsSpellCheckEnabled = false,
        IsTextPredictionEnabled = false
    };

    private void SetDates(DateOnly? date) => from.Text = to.Text = AppointmentRules.DateText(date);

    private Filter? ActiveFilter()
    {
        if (!AppointmentRules.TryDate(from.Text, out var start) || !AppointmentRules.TryDate(to.Text, out var end)
            || !AppointmentRules.ValidRange(start, end) || !AppointmentRules.ValidQuery(query.Text) ||
            status.SelectedIndex < 0 || status.SelectedIndex >= Statuses.Length)
            return null;
        return new(start, end, query.Text.Trim(), Statuses[status.SelectedIndex]);
    }

    private async Task LoadAsync(long requestedOffset, long? select = null)
    {
        var filter = ActiveFilter();
        if (filter is null)
        {
            Message(AppointmentRules.DateHint + " Khoảng ngày tối đa 31 ngày; bộ lọc bệnh nhân tối đa 120 ký tự.",
                InfoBarSeverity.Warning);
            return;
        }
        loadedFilter = null;
        next = null;
        rows.Items.Clear();
        listState.Text = "Đang tải lịch hẹn…";
        try
        {
            var result = await api.SearchAppointmentsAsync(filter.From, filter.To, filter.Query, filter.Status, requestedOffset, scope);
            if (scope.IsCancellationRequested) return;
            offset = requestedOffset;
            next = result.Next;
            loadedFilter = filter;
            foreach (var item in result.Items)
            {
                var row = new ListViewItem
                {
                    Tag = item,
                    Content = new TextBlock { TextWrapping = TextWrapping.Wrap,
                        Text = $"{AppointmentRules.DateProblem(item) ?? AppointmentRules.WhenText(item.ScheduledAt)} · {AppointmentRules.StatusText(item.Status)}" +
                            $"\n{item.PatientCode} · {item.PatientName}" }
                };
                rows.Items.Add(row);
                if (item.Id == select) rows.SelectedItem = row;
            }
            listState.Text = result.Items.Length == 0 ? "Không có lịch hẹn trong bộ lọc này."
                : $"Trang {offset / 25 + 1} · {result.Items.Length} lịch hẹn · giờ Việt Nam.";
        }
        catch
        {
            if (!scope.IsCancellationRequested) listState.Text = "Chưa tải được lịch hẹn. Chọn Tải lịch để thử lại.";
            throw;
        }
    }

    private void RefreshActions()
    {
        if (scope.IsCancellationRequested) return;
        var current = !busy && loadedFilter is not null && ActiveFilter() == loadedFilter;
        nextPage.IsEnabled = current && next.HasValue;
        priorPage.IsEnabled = current && offset > 0;
        actions.Children.Clear();
        if (current && Selected is Appointment invalid && AppointmentRules.DateProblem(invalid) is string problem)
        {
            detail.Text = $"{invalid.PatientName} · {invalid.PatientCode}\n{problem}. Không thể sửa hoặc in. Hãy kiểm tra lại dữ liệu nguồn.";
            return;
        }
        detail.Text = current && Selected is Appointment selected
            ? $"{selected.PatientName} · {selected.PatientCode}\n{AppointmentRules.WhenText(selected.ScheduledAt)}" +
                $"\n{AppointmentRules.StatusText(selected.Status)}\nNội dung: {selected.Reason}" +
                (selected.Preparation is string prep ? $"\nChuẩn bị: {prep}" : "") +
                (selected.CancelReason is string reason ? $"\nLý do hủy: {reason}" : "") +
                (selected.VisitId is long id ? $"\nLượt khám nguồn: #{id}" : "") +
                "\nXem trước giấy hẹn A4: bấm In (F4)."
            : current ? "Chọn một lịch để xem nội dung và thao tác." : "Tải lịch theo bộ lọc hiện tại trước khi thao tác.";
        if (!current || Selected is not Appointment row) return;
        void Add(string text, Func<Task> perform, bool enabled = true)
        {
            var button = new Button { Content = text, IsEnabled = enabled };
            PrescriptionWarningDialog.SuppressEnter(button);
            button.Click += async (_, _) => await RunAsync(perform);
            actions.Children.Add(button);
        }
        if (AppointmentRules.CanReschedule(row.Status)) Add("Hẹn lại", () => OpenEditorAsync(row, null));
        if (AppointmentRules.CanCancel(row.Status)) Add("Hủy lịch", () => ConfirmChangeAsync(row, null));
        foreach (var item in AppointmentRules.NextStatuses(row.Status))
            Add(item == "no_show" && row.ScheduledAt > DateTimeOffset.UtcNow
                ? "Không đến · sau giờ hẹn" : "Đánh dấu " + AppointmentRules.StatusText(item).ToLowerInvariant(),
                () => ConfirmChangeAsync(row, item), item != "no_show" || row.ScheduledAt <= DateTimeOffset.UtcNow);
    }

    private async Task OpenEditorAsync(Appointment? row, AppointmentContext? seed)
    {
        if (XamlRoot is null) return;
        var result = await AppointmentDialogs.EditAsync(api, dialogs, XamlRoot, row, seed, scope);
        if (scope.IsCancellationRequested) return;
        if (result.Saved is Appointment saved)
        {
            SetDates(AppointmentRules.LocalDate(saved.ScheduledAt));
            query.Text = "";
            status.SelectedIndex = 0;
            await RefreshAfterChangeAsync(saved);
        }
        else if (result.Reload) await LoadAsync(0);
        else if (loadedFilter is null) await LoadAsync(0);
    }

    private async Task ConfirmChangeAsync(Appointment row, string? target)
    {
        if (XamlRoot is null) return;
        var result = await AppointmentDialogs.ChangeAsync(api, dialogs, XamlRoot, row, target, scope);
        if (scope.IsCancellationRequested) return;
        if (result.Saved is Appointment saved) await RefreshAfterChangeAsync(saved);
        else if (result.Reload) await LoadAsync(0);
    }

    private async Task RefreshAfterChangeAsync(Appointment saved)
    {
        try
        {
            await LoadAsync(0, saved.Id);
            Message("Đã lưu thay đổi lịch hẹn.", InfoBarSeverity.Success);
        }
        catch (Exception e) when (PageErrors.Expected(e))
        {
            if (!scope.IsCancellationRequested)
                Message("Đã lưu thay đổi. Chưa tải lại được danh sách; chọn Tải lịch trước khi thao tác.",
                    InfoBarSeverity.Warning);
        }
    }

    private async Task RunAsync(Func<Task> action)
    {
        if (busy || scope.IsCancellationRequested) return;
        busy = true;
        notice.IsOpen = false;
        SetBusy(true);
        try { await action(); }
        catch (OperationCanceledException) when (scope.IsCancellationRequested) { }
        catch (Exception e) when (PageErrors.Expected(e)) { Message(PageErrors.Text(e), InfoBarSeverity.Error); }
        finally
        {
            busy = false;
            if (!scope.IsCancellationRequested) SetBusy(false);
        }
    }

    private void SetBusy(bool value)
    {
        loading.IsActive = value;
        loading.Visibility = value ? Visibility.Visible : Visibility.Collapsed;
        from.IsEnabled = to.IsEnabled = query.IsEnabled = status.IsEnabled =
            rows.IsEnabled = apply.IsEnabled = today.IsEnabled = create.IsEnabled = !value;
        if (createForContext is not null) createForContext.IsEnabled = !value;
        RefreshActions();
    }

    private void Message(string text, InfoBarSeverity severity)
    {
        if (scope.IsCancellationRequested) return;
        notice.Message = text;
        notice.Severity = severity;
        notice.IsOpen = true;
    }

    public void Dispose()
    {
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
