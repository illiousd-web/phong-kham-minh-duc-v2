using System.Globalization;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

public sealed partial class QueuePage : UserControl
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly CancellationToken scope;
    private readonly Func<long, Task> openExam;
    private readonly Func<AppointmentContext, Task> openAppointment;
    private string? next;
    private bool busy;

    public QueuePage(ClinicApi api, DialogGate dialogs, CancellationToken scope, Func<long, Task> openExam, Func<AppointmentContext, Task> openAppointment)
    {
        this.api = api;
        this.dialogs = dialogs;
        this.scope = scope;
        this.openExam = openExam;
        this.openAppointment = openAppointment;
        InitializeComponent();
        Loaded += async (_, _) => await RunAsync(() => RefreshAsync(null));
    }

    private async void ReloadClicked(object sender, RoutedEventArgs args) => await RunAsync(() => RefreshAsync(null));
    private async void MoreClicked(object sender, RoutedEventArgs args) => await RunAsync(() => RefreshAsync(next));

    private async Task RefreshAsync(string? cursor)
    {
        try { await LoadAsync(cursor); }
        catch (Exception e) when (PageErrors.Expected(e))
        {
            Table.Children.Clear();
            next = null;
            throw;
        }
    }

    private async Task LoadAsync(string? cursor)
    {
        var data = await api.QueueAsync(cursor, scope);
        Table.Children.Clear();
        var header = RowGrid(true);
        Add(header, Cell("Số lượt", true), 0);
        Add(header, Cell("Họ và tên", true), 1);
        Add(header, Cell("Mã hồ sơ", true), 2);
        Add(header, Cell("Ngày tiếp đón", true), 3);
        Add(header, Cell("Tình trạng", true), 4);
        Add(header, Cell("Dị ứng", true), 5);
        Add(header, Cell("Thao tác", true), 6);
        Table.Children.Add(header);
        foreach (var visit in data.Items) AddVisit(visit);
        if (data.Items.Length == 0)
        {
            var empty = RowGrid(false);
            var text = Cell("Không có lượt trên trang này.");
            Grid.SetColumnSpan(text, 7);
            empty.Children.Add(text);
            Table.Children.Add(empty);
        }
        next = data.Cursor;
    }

    private void AddVisit(Visit visit)
    {
        var row = RowGrid(false);
        Add(row, Cell(visit.QueueNumber?.ToString(CultureInfo.InvariantCulture) ?? "—"), 0);
        Add(row, Cell(visit.FullName ?? "—"), 1);
        Add(row, Cell(visit.Code ?? "—"), 2);
        var serviceDate = DateOnly.TryParseExact(visit.ServiceDate, "yyyy-MM-dd", CultureInfo.InvariantCulture,
            DateTimeStyles.None, out var date) ? date.ToString("dd/MM/yyyy", CultureInfo.InvariantCulture) : "—";
        Add(row, Cell(serviceDate + (visit.CarriedOver ? " · Qua ngày" : "")), 3);
        Add(row, Cell(visit.Status switch
        {
            "registered" => "Chưa vào hàng", "waiting" => "Đang chờ",
            "in_progress" => "Đang khám", "completed" => "Đã xong", "cancelled" => "Đã hủy", _ => "—"
        }), 4);
        if (ClinicRules.CanReadAllergy(api.User))
        {
            var label = new ContentControl { Margin = new Thickness(6, 0, 4, 0), VerticalAlignment = VerticalAlignment.Center };
            var show = Button("Xem nhãn", "Xem nhãn dị ứng");
            show.Click += async (_, _) => await RunAsync(async () =>
            {
                var patient = await api.PatientAsync(visit.PatientId, scope);
                label.Content = patient.Allergy is Allergy value
                    ? AllergyChip.Create(value) : Cell("Không được hiển thị");
            });
            label.Content = show;
            Add(row, label, 5);
        }
        else Add(row, Cell("Giới hạn quyền"), 5);

        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 4,
            VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(6, 0, 0, 0) };
        foreach (var (action, label) in new[]
            { (QueueAction.Start, "Bắt đầu"), (QueueAction.Cancel, "Hủy"), (QueueAction.Transfer, "Chuyển") })
        {
            if (!ClinicRules.Allows(api.User, visit, action)) continue;
            var button = Button(label, $"{label} lượt {visit.QueueNumber} · {visit.Code}");
            button.Click += async (_, _) => await RunAsync(() => ChangeAsync(visit, action));
            actions.Children.Add(button);
        }
        var user = api.User;
        if (visit.Status == "in_progress" && visit.DoctorId == user.Id &&
            NavigationPolicy.Allows(Screen.Exam, user.Roles))
        {
            var open = Button("Mở phiếu", $"Mở phiếu lượt {visit.QueueNumber} · {visit.Code}");
            open.Click += async (_, _) => await openExam(visit.Id);
            actions.Children.Add(open);
        }
        if (NavigationPolicy.Allows(Screen.Appointments, user.Roles) &&
            visit.Status is "registered" or "waiting" or "in_progress" &&
            visit.Code is string code && visit.FullName is string name &&
            DateOnly.TryParseExact(visit.ServiceDate, "yyyy-MM-dd", CultureInfo.InvariantCulture,
                DateTimeStyles.None, out var sourceDate))
        {
            var appointment = Button("Hẹn", $"Tạo lịch hẹn từ lượt {visit.QueueNumber} · {code}");
            appointment.Click += async (_, _) => await openAppointment(
                new(new AppointmentPatient(visit.PatientId, code, name), visit.Id, sourceDate));
            actions.Children.Add(appointment);
        }
        Add(row, actions, 6);
        Table.Children.Add(row);
    }

    private static Grid RowGrid(bool header)
    {
        var resources = Application.Current.Resources;
        double[] sizes = [66, 1, 103, 134, 100, 133, 222];
        var row = new Grid
        {
            Height = (double)resources[header ? "QueueHeaderHeight" : "QueueRowHeight"],
            BorderThickness = new Thickness(0, 0, 0, 1),
            BorderBrush = (Brush)resources["ClinicTableLine"]
        };
        if (header) row.Background = (Brush)resources["ClinicTableHeader"];
        for (var index = 0; index < sizes.Length; index++)
            row.ColumnDefinitions.Add(new ColumnDefinition
            {
                Width = new GridLength(sizes[index], index == 1 ? GridUnitType.Star : GridUnitType.Pixel)
            });
        return row;
    }

    private static TextBlock Cell(string text, bool header = false)
    {
        var resources = Application.Current.Resources;
        var cell = new TextBlock
        {
            Text = text, Margin = new Thickness(8, 0, 4, 0),
            VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis,
            FontSize = (double)resources[header ? "ClinicTableHeaderSize" : "ClinicTableSize"],
            FontWeight = header ? FontWeights.SemiBold : FontWeights.Normal
        };
        if (header)
        {
            cell.Foreground = (Brush)resources["ClinicTableHeaderInk"];
            AutomationProperties.SetHeadingLevel(cell, AutomationHeadingLevel.Level2);
        }
        return cell;
    }

    private static Button Button(string label, string automationName)
    {
        var button = new Button { Content = label, Padding = new Thickness(7, 2, 7, 2),
            VerticalAlignment = VerticalAlignment.Center, MinHeight = 28 };
        AutomationProperties.SetName(button, automationName);
        return button;
    }

    private static void Add(Grid row, FrameworkElement element, int column)
    {
        Grid.SetColumn(element, column);
        row.Children.Add(element);
    }

    private async Task ChangeAsync(Visit row, QueueAction action)
    {
        string? reason = null;
        long? doctor = null;
        if (action is QueueAction.Cancel or QueueAction.Transfer)
        {
            if (XamlRoot is null) return;
            var reasonBox = new TextBox { Header = "Lý do (bắt buộc, 1–500 ký tự)",
                IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
            var doctorBox = new TextBox { Header = "ID bác sĩ nhận lượt", IsTextPredictionEnabled = false };
            var content = new StackPanel { Spacing = 10 };
            content.Children.Add(new TextBlock { Text = "Không nhập thông tin bệnh án trong lý do.", TextWrapping = TextWrapping.Wrap });
            if (action == QueueAction.Transfer) content.Children.Add(doctorBox);
            content.Children.Add(reasonBox);
            var dialog = new ContentDialog
            {
                XamlRoot = XamlRoot, Content = content, CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close,
                Title = action == QueueAction.Cancel ? "Hủy lượt khám" : "Chuyển lượt khám",
                PrimaryButtonText = "Xác nhận", IsPrimaryButtonEnabled = false
            };
            bool ValidDoctor(out long id) => long.TryParse(doctorBox.Text.Trim(), NumberStyles.None,
                CultureInfo.InvariantCulture, out id) && id > 0 && id != row.DoctorId;
            void Validate() => dialog.IsPrimaryButtonEnabled = ClinicRules.ValidReason(reasonBox.Text) &&
                (action != QueueAction.Transfer || ValidDoctor(out _));
            reasonBox.TextChanged += (_, _) => Validate();
            doctorBox.TextChanged += (_, _) => Validate();
            var decision = await dialogs.ShowAsync(dialog);
            if (decision != ContentDialogResult.Primary || scope.IsCancellationRequested ||
                !ClinicRules.ValidReason(reasonBox.Text)) return;
            reason = reasonBox.Text;
            if (action == QueueAction.Transfer)
            {
                if (!ValidDoctor(out var id)) return;
                doctor = id;
            }
        }
        Exception? failure = null;
        try { await api.ChangeAsync(row, action, reason, doctor, scope); }
        catch (Exception e) when (PageErrors.Expected(e)) { failure = e; }
        if (!scope.IsCancellationRequested)
        {
            try { await LoadAsync(null); }
            catch (Exception e) when (PageErrors.Expected(e))
            {
                // Do not leave actionable buttons pointing at stale state.
                Table.Children.Clear();
                next = null;
                Message((failure is null ? "Đã ghi thao tác." : PageErrors.Text(failure)) +
                    " Chưa tải lại được hàng chờ; bấm Tải lại trước khi thao tác.", InfoBarSeverity.Warning);
                return;
            }
            if (failure is not null) Message(PageErrors.Text(failure), InfoBarSeverity.Error);
            else Message("Đã cập nhật lượt khám.", InfoBarSeverity.Success);
        }
    }

    private async Task RunAsync(Func<Task> action)
    {
        if (busy || scope.IsCancellationRequested) return;
        busy = true;
        Feedback.IsOpen = false;
        Reload.IsEnabled = More.IsEnabled = Table.IsHitTestVisible = false;
        SetRowButtons(false);
        try { await action(); }
        catch (OperationCanceledException) when (scope.IsCancellationRequested) { }
        catch (Exception e) when (PageErrors.Expected(e)) { Message(PageErrors.Text(e), InfoBarSeverity.Error); }
        finally
        {
            busy = false;
            if (!scope.IsCancellationRequested)
            {
                Reload.IsEnabled = Table.IsHitTestVisible = true;
                More.IsEnabled = next is not null;
                SetRowButtons(true);
            }
        }
    }

    private void SetRowButtons(bool enabled)
    {
        foreach (var row in Table.Children.OfType<Grid>())
        foreach (var element in row.Children)
        {
            if (element is StackPanel actions)
                foreach (var button in actions.Children.OfType<Button>()) button.IsEnabled = enabled;
            if (element is ContentControl { Content: Button detail }) detail.IsEnabled = enabled;
        }
    }

    private void Message(string message, InfoBarSeverity severity)
    {
        if (scope.IsCancellationRequested) return;
        Feedback.Message = message;
        Feedback.Severity = severity;
        Feedback.IsOpen = true;
    }
}
