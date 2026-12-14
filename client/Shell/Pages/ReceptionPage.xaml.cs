using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using System.Net.Http;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

public sealed partial class ReceptionPage : UserControl
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly ReceptionWorkflow workflow;
    private readonly CancellationToken scope;
    private readonly Func<AppointmentContext, Task> openAppointment;
    private Patient? selected;
    private long? next;
    private string lastQuery = "";
    private bool busy;
    private bool suppressSelection;
    private bool editAfterCreate;

    public ReceptionPage(ClinicApi api, DialogGate dialogs, CancellationToken scope, Func<AppointmentContext, Task> openAppointment)
    {
        this.api = api;
        this.dialogs = dialogs;
        this.scope = scope;
        this.openAppointment = openAppointment;
        workflow = new(api);
        InitializeComponent();
    }

    private async void SearchClicked(object sender, RoutedEventArgs args) =>
        await RunAsync(() => SearchAsync(false));
    private async void MoreClicked(object sender, RoutedEventArgs args) =>
        await RunAsync(() => SearchAsync(true));

    private async Task SearchAsync(bool more)
    {
        var query = more ? lastQuery : Query.Text;
        var data = await api.SearchAsync(query, more ? next : null, scope);
        next = data.Next.TryGetInt64Safe();
        lastQuery = query;
        suppressSelection = true;
        Results.Items.Clear();
        selected = null;
        SelectedPatient.Text = "Chưa chọn bệnh nhân.";
        PatientAllergy.Content = null;
        foreach (var patient in data.Items)
            Results.Items.Add(new ListViewItem
            {
                Tag = patient,
                Content = $"{patient.Code}  ·  {patient.FullName}" + (patient.BirthDate is string birth ? $"  ·  {birth}" : "")
            });
        suppressSelection = false;
        if (data.Items.Length == 0) Message("Không tìm thấy hồ sơ phù hợp.", InfoBarSeverity.Informational);
    }

    private async void AdministrativeClicked(object sender, RoutedEventArgs args) => await RunAsync(async () =>
    {
        if (selected is not Patient patient) return;
        var saved = await ProfileDialog.PatientAsync(api, dialogs, this, patient, scope);
        if (saved is null) return;
        Message("Đã lưu hồ sơ hành chính.", InfoBarSeverity.Success);
    });

    private async void PatientSelected(object sender, SelectionChangedEventArgs args)
    {
        if (suppressSelection || busy || Results.SelectedItem is not ListViewItem { Tag: Patient item }) return;
        await RunAsync(() => SelectAsync(item));
    }

    private async Task SelectAsync(Patient patient)
    {
        selected = patient;
        var tail = patient.Phone is { Length: >= 3 } phone ? $"  ·  ĐT …{phone[^3..]}" : "";
        SelectedPatient.Text = $"{patient.Code}  ·  {patient.FullName}" +
            (patient.BirthDate is string birth ? $"  ·  {birth}" : "") + tail;
        PatientAllergy.Content = null;
        if (!ClinicRules.CanReadAllergy(api.User)) return;
        var detail = await api.PatientAsync(patient.Id, scope);
        if (detail.Allergy is Allergy value) PatientAllergy.Content = AllergyChip.Create(value);
    }

    private async void CreateClicked(object sender, RoutedEventArgs args)
    {
        if (!workflow.Creating && !busy) editAfterCreate = ReferenceEquals(sender, CreateAndEditButton);
        var input = new PatientInput(FullName.Text, Optional(BirthDate.Text), Optional(Phone.Text));
        await RunAsync(async () =>
        {
            var today = DateOnly.FromDateTime(DateTime.UtcNow.AddHours(7));
            if (ClinicRules.Validate(input, today) is string invalid)
            {
                Message(invalid, InfoBarSeverity.Error);
                return;
            }
            Patient patient;
            while (true)
            {
                try { patient = await workflow.CreateAsync(input, scope); break; }
                catch (ClinicProblem e) when (e.Problem?.Code == "DUPLICATE_PATIENT")
                {
                    var warning = e.Problem;
                    if (XamlRoot is null || scope.IsCancellationRequested)
                    {
                        workflow.ResetCreate();
                        return;
                    }
                    if (warning.ConfirmationToken is not string token || warning.Candidates is not { Length: > 0 } candidates)
                    {
                        workflow.ResetCreate();
                        Message("Danh sách hồ sơ trùng đã thay đổi. Kiểm tra rồi thử lại.", InfoBarSeverity.Warning);
                        return;
                    }
                    var content = new StackPanel { Spacing = 8 };
                    content.Children.Add(new TextBlock { Text = "Đối chiếu trước khi tạo. Nếu đúng bệnh nhân, dùng hồ sơ sẵn có.", TextWrapping = TextWrapping.Wrap });
                    foreach (var candidate in candidates)
                        content.Children.Add(new TextBlock
                        {
                            Text = $"{candidate.Code} · {candidate.FullName} · {candidate.BirthDate ?? "—"} · {candidate.PhoneMasked ?? "—"}",
                            TextWrapping = TextWrapping.Wrap
                        });
                    var dialog = new ContentDialog
                    {
                        XamlRoot = XamlRoot, Title = "Có thể trùng hồ sơ",
                        Content = new ScrollViewer { Content = content, MaxHeight = 300 },
                        CloseButtonText = "Quay lại kiểm tra", PrimaryButtonText = "Đã đối chiếu, vẫn tạo",
                        DefaultButton = ContentDialogButton.Close
                    };
                    if (await dialogs.ShowAsync(dialog) != ContentDialogResult.Primary || scope.IsCancellationRequested)
                    {
                        workflow.ResetCreate();
                        Message("Chưa tạo hồ sơ. Có thể tìm theo mã hồ sơ đã đối chiếu.", InfoBarSeverity.Warning);
                        return;
                    }
                    workflow.ConfirmDuplicate(token);
                }
            }
            FullName.Text = BirthDate.Text = Phone.Text = "";
            suppressSelection = true;
            Results.SelectedIndex = -1;
            suppressSelection = false;
            // K3 creation is committed. A profile failure must never return to the create/retry stage.
            var created = patient with { FullName = patient.FullName ?? input.FullName };
            try
            {
                await SelectAsync(created);
                if (editAfterCreate && !scope.IsCancellationRequested &&
                    await ProfileDialog.PatientAsync(api, dialogs, this, created, scope) is not null)
                    Message("Đã tạo hồ sơ và lưu thông tin hành chính.", InfoBarSeverity.Success);
                else Message("Đã tạo hồ sơ. Chọn Hồ sơ hành chính để bổ sung hoặc Đưa vào hàng chờ để tiếp tục.",
                    InfoBarSeverity.Success);
            }
            catch (Exception error) when (PageErrors.Expected(error))
            {
                Message("Đã tạo bệnh nhân. Không tạo lại. Mở Hồ sơ hành chính của bệnh nhân đang chọn để kiểm tra. "
                    + PageErrors.Text(error), InfoBarSeverity.Warning);
            }
        });
    }

    private async void AppointmentClicked(object sender, RoutedEventArgs args)
    {
        if (busy || scope.IsCancellationRequested || selected is not Patient { FullName: string name } patient) return;
        await openAppointment(new(new AppointmentPatient(patient.Id, patient.Code, name)));
    }

    private async void AdmitClicked(object sender, RoutedEventArgs args)
    {
        if (selected is not Patient patient) return;
        await RunAsync(async () =>
        {
            var result = await workflow.AdmitAsync(patient, scope);
            var number = result.Visit.QueueNumber is long value ? $" Số thứ tự: {value}." : "";
            Message((result.AlreadyQueued ? "Bệnh nhân đã có lượt hoạt động." : "Đã đưa vào hàng chờ.") + number,
                result.AlreadyQueued ? InfoBarSeverity.Informational : InfoBarSeverity.Success);
        });
    }

    private async Task RunAsync(Func<Task> action)
    {
        if (busy || scope.IsCancellationRequested) return;
        busy = true;
        Feedback.IsOpen = false;
        UpdateControls();
        try { await action(); }
        catch (OperationCanceledException) when (scope.IsCancellationRequested) { }
        catch (Exception e) when (PageErrors.Expected(e)) { Message(PageErrors.Text(e), InfoBarSeverity.Error); }
        finally { busy = false; if (!scope.IsCancellationRequested) UpdateControls(); }
    }

    private void UpdateControls()
    {
        Query.IsEnabled = SearchButton.IsEnabled = Results.IsEnabled = !busy && !workflow.Admitting && !workflow.Creating;
        AdministrativeButton.IsEnabled = SearchButton.IsEnabled && selected is not null;
        AppointmentButton.IsEnabled = SearchButton.IsEnabled && selected?.FullName is { Length: > 0 };
        MoreButton.IsEnabled = SearchButton.IsEnabled && next is not null;
        FullName.IsEnabled = BirthDate.IsEnabled = Phone.IsEnabled = !busy && !workflow.Admitting && !workflow.Creating;
        CreateAndEditButton.IsEnabled = !busy && !workflow.Creating && !workflow.Admitting;
        CreateButton.IsEnabled = !busy && !workflow.Admitting;
        CreateButton.Content = workflow.Creating ? "Thử lại tạo hồ sơ" : "Tạo bệnh nhân";
        AdmitButton.IsEnabled = !busy && selected is not null && !workflow.Creating;
        AdmitButton.Content = workflow.Admitting ? "Thử lại đưa vào hàng chờ" : "Đưa vào hàng chờ";
    }

    private void Message(string text, InfoBarSeverity level)
    {
        if (scope.IsCancellationRequested) return;
        Feedback.Message = text;
        Feedback.Severity = level;
        Feedback.IsOpen = true;
    }

    private static string? Optional(string text) => string.IsNullOrWhiteSpace(text) ? null : text.Trim();
}

internal static class PageErrors
{
    public static bool Expected(Exception e) => e is ClinicProblem or ArgumentException or HttpRequestException
        or OperationCanceledException or System.Text.Json.JsonException or ObjectDisposedException;

    public static string Text(Exception e) => e switch
    {
        ClinicProblem problem => problem.UserMessage,
        ArgumentException => "Dữ liệu nhập chưa hợp lệ.",
        System.Text.Json.JsonException => "Phản hồi máy chủ không đúng định dạng. Kiểm tra lại trước khi tiếp tục.",
        _ => "Không nhận được kết quả từ máy chủ. Kiểm tra kết nối rồi thử lại."
    };

    public static long? TryGetInt64Safe(this System.Text.Json.JsonElement element) =>
        element.ValueKind == System.Text.Json.JsonValueKind.Number && element.TryGetInt64(out var value) ? value : null;
}
