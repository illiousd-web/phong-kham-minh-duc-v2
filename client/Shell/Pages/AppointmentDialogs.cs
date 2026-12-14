using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal static class AppointmentDialogs
{
    internal readonly record struct Result(Appointment? Saved, bool Reload);

    internal static async Task<Result> EditAsync(ClinicApi api, DialogGate dialogs, XamlRoot root,
        Appointment? row, AppointmentContext? seed, CancellationToken scope)
    {
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(scope);
        var ct = lifetime.Token;
        var body = new StackPanel { Spacing = 8 };
        var note = Notice();
        body.Children.Add(note);
        var modal = Dialog(root, row is null ? "Tạo lịch hẹn" : "Hẹn lại", body);
        var rowDate = AppointmentRules.LocalDate(row is null ? DateTimeOffset.UtcNow : row.ScheduledAt);
        var initialTime = AppointmentRules.InVietnam(row?.ScheduledAt) is DateTimeOffset local
            ? AppointmentRules.TimeText(TimeOnly.FromDateTime(local.DateTime)) : "";
        var date = AppointmentPage.Input("Ngày hẹn (dd/MM/yyyy)", AppointmentRules.DateText(rowDate));
        var time = AppointmentPage.Input("Giờ hẹn (HH:mm, giờ Việt Nam)", initialTime);
        var reason = AppointmentPage.Input("Nội dung hẹn (bắt buộc, tối đa 500 ký tự)");
        var prep = AppointmentPage.Input("Ghi chú chuẩn bị (nếu có, tối đa 1.000 ký tự)");
        var selectedPatient = seed?.Patient;
        var lookingUp = false;
        var saving = false;
        var needsReload = false;
        Appointment? saved = null;
        var submit = new Button { Content = row is null ? "Lưu lịch hẹn" : "Xác nhận hẹn lại" };
        PrescriptionWarningDialog.SuppressEnter(submit);

        var visitDate = seed?.VisitDate;
        if (row?.VisitId is not null)
            visitDate = AppointmentRules.TryVisitDate(row.VisitDate, out var parsedDate) ? parsedDate : null;
        var hasVisit = seed?.VisitId is not null || row?.VisitId is not null;
        var canSubmit = rowDate.HasValue && (!hasVisit || AppointmentRules.ValidDate(visitDate));
        if (!canSubmit)
            Warn(note, "Ngày hẹn hoặc ngày lượt khám nguồn không hợp lệ. Không thể dùng dữ liệu này để hẹn.", InfoBarSeverity.Error);

        if (row is not null)
        {
            body.Children.Add(Text($"{row.PatientName} · {row.PatientCode}"));
            body.Children.Add(Text($"Lịch hiện tại: {AppointmentRules.WhenText(row.ScheduledAt)}. Giờ cũ được giữ trong lịch sử."));
        }
        else if (seed is not null) body.Children.Add(Text($"{seed.Patient.FullName} · {seed.Patient.Code}"));
        else
        {
            var q = AppointmentPage.Input("Tìm bệnh nhân bằng họ tên hoặc mã hồ sơ");
            var choices = new ListView { Height = 116, SelectionMode = ListViewSelectionMode.Single };
            AutomationProperties.SetName(choices, "Chọn bệnh nhân để hẹn");
            var search = new Button { Content = "Tìm hồ sơ" };
            var more = new Button { Content = "Kết quả tiếp", IsEnabled = false };
            var searchActions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            searchActions.Children.Add(search);
            searchActions.Children.Add(more);
            body.Children.Add(q);
            body.Children.Add(searchActions);
            body.Children.Add(choices);
            long? next = null;
            q.TextChanged += (_, _) => { next = null; more.IsEnabled = false; choices.Items.Clear(); selectedPatient = null; };
            choices.SelectionChanged += (_, _) => selectedPatient = (choices.SelectedItem as ListViewItem)?.Tag as AppointmentPatient;
            async Task FindAsync(long? after)
            {
                if (lookingUp || saving || ct.IsCancellationRequested) return;
                if (!AppointmentRules.ValidQuery(q.Text) || string.IsNullOrWhiteSpace(q.Text))
                {
                    Warn(note, "Nhập họ tên hoặc mã bệnh nhân trên một dòng, tối đa 120 ký tự.");
                    return;
                }
                lookingUp = true;
                q.IsEnabled = search.IsEnabled = more.IsEnabled = choices.IsEnabled = submit.IsEnabled = false;
                note.IsOpen = false;
                choices.Items.Clear();
                selectedPatient = null;
                try
                {
                    var page = await api.SearchAppointmentPatientsAsync(q.Text, after, ct);
                    if (ct.IsCancellationRequested) return;
                    next = page.Next;
                    foreach (var item in page.Items)
                        choices.Items.Add(new ListViewItem { Tag = item, Content = $"{item.Code} · {item.FullName}" });
                    if (page.Items.Length == 0)
                        Warn(note, "Không tìm thấy hồ sơ phù hợp.", InfoBarSeverity.Informational);
                }
                catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
                catch (Exception e) when (PageErrors.Expected(e))
                {
                    if (!ct.IsCancellationRequested) Warn(note, PageErrors.Text(e), InfoBarSeverity.Error);
                }
                finally
                {
                    lookingUp = false;
                    if (!ct.IsCancellationRequested)
                    {
                        q.IsEnabled = search.IsEnabled = choices.IsEnabled = true;
                        more.IsEnabled = next.HasValue;
                        submit.IsEnabled = canSubmit;
                    }
                }
            }
            search.Click += async (_, _) => await FindAsync(null);
            more.Click += async (_, _) => { if (next.HasValue) await FindAsync(next); };
        }

        body.Children.Add(date);
        body.Children.Add(time);
        if (row is null && seed is not null && seed.VisitId is long visitId)
            body.Children.Add(Text($"Từ lượt khám #{visitId} · Ngày lượt: " +
                (AppointmentRules.ValidDate(visitDate) ? AppointmentRules.DateText(visitDate) : "chưa xác minh")));
        var quick = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var days in new[] { 7, 14, 30 })
        {
            var button = new Button { Content = $"+{days} ngày", IsEnabled = canSubmit };
            button.Click += (_, _) =>
            {
                var target = AppointmentRules.QuickDate(visitDate, DateTimeOffset.UtcNow, days);
                if (target is null)
                {
                    Warn(note, "Không thể hẹn nhanh ngoài phạm vi ngày hợp lệ. " + AppointmentRules.DateHint);
                    return;
                }
                // Date only: the chosen time, other fields and server are untouched.
                date.Text = AppointmentRules.DateText(target);
            };
            quick.Children.Add(button);
        }
        body.Children.Add(Text(visitDate is null
            ? "Hẹn nhanh tính từ hôm nay (giờ Việt Nam), chỉ điền ngày; vẫn có thể sửa trước khi lưu."
            : "Hẹn nhanh tính từ ngày của lượt khám nguồn, chỉ điền ngày; vẫn có thể sửa trước khi lưu."));
        body.Children.Add(quick);
        if (row is null) { body.Children.Add(reason); body.Children.Add(prep); }
        body.Children.Add(submit);
        submit.IsEnabled = canSubmit;
        modal.Closing += (_, args) => { if (saving && !scope.IsCancellationRequested) args.Cancel = true; };
        submit.Click += async (_, _) =>
        {
            if (saving || lookingUp || needsReload || !canSubmit || ct.IsCancellationRequested) return;
            if (row is null && selectedPatient is null)
            {
                Warn(note, "Chọn đúng hồ sơ bệnh nhân trước khi lưu."); return;
            }
            if (!AppointmentRules.TryDate(date.Text, out var day) || !AppointmentRules.TryTime(time.Text, out var clock) ||
                AppointmentRules.At(day, clock) is not DateTimeOffset instant)
            {
                Warn(note, AppointmentRules.DateHint + " Nhập giờ theo HH:mm (ví dụ: 08:30)."); return;
            }
            if (instant <= DateTimeOffset.UtcNow)
            {
                Warn(note, "Ngày giờ hẹn phải ở tương lai."); return;
            }
            if (row is not null && day == rowDate && time.Text.Trim() == initialTime)
            {
                Warn(note, "Chọn ngày hoặc giờ mới khác lịch hiện tại."); return;
            }
            if (row is null && !AppointmentRules.ValidReason(reason.Text))
            {
                Warn(note, "Nhập nội dung hẹn trên một dòng, từ 1 đến 500 ký tự."); return;
            }
            if (row is null && !AppointmentRules.ValidPreparation(prep.Text))
            {
                Warn(note, "Nhập ghi chú chuẩn bị trên một dòng, tối đa 1.000 ký tự."); return;
            }
            saving = true;
            submit.IsEnabled = false;
            note.IsOpen = false;
            // Disallow changing the form while the request is in flight, but keep
            // the typed data visible if the server rejects it.
            var scroll = (ScrollViewer)modal.Content;
            scroll.IsEnabled = false;
            try
            {
                saved = row is null
                    ? await api.CreateAppointmentAsync(selectedPatient!.Id, seed?.VisitId, instant, reason.Text, prep.Text, ct)
                    : await api.RescheduleAppointmentAsync(row, instant, ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { }
            catch (Exception e) when (PageErrors.Expected(e))
            {
                if (!ct.IsCancellationRequested)
                {
                    needsReload = MustReload(e);
                    Warn(note, FailureText(e, needsReload), InfoBarSeverity.Error);
                }
            }
            finally
            {
                saving = false;
                if (!ct.IsCancellationRequested)
                {
                    scroll.IsEnabled = true;
                    submit.IsEnabled = !needsReload;
                }
            }
            if (saved is not null && !ct.IsCancellationRequested) modal.Hide();
        };
        try { await dialogs.ShowAsync(modal); }
        finally { lifetime.Cancel(); }
        return new(saved, needsReload);
    }

    internal static async Task<Result> ChangeAsync(ClinicApi api, DialogGate dialogs, XamlRoot root,
        Appointment row, string? status, CancellationToken scope)
    {
        var cancel = status is null;
        var body = new StackPanel { Spacing = 8 };
        var notice = Notice();
        body.Children.Add(notice);
        body.Children.Add(Text($"{row.PatientCode} · {row.PatientName}\n{AppointmentRules.WhenText(row.ScheduledAt)}"));
        body.Children.Add(Text(cancel ? "Lịch đã hủy vẫn xuất hiện trong lịch sử và trên giấy hẹn in sẽ có dấu ĐÃ HỦY."
            : $"Chuyển từ {AppointmentRules.StatusText(row.Status)} sang {AppointmentRules.StatusText(status!)}?"));
        var reason = AppointmentPage.Input("Lý do hủy (bắt buộc, tối đa 500 ký tự)");
        if (cancel) body.Children.Add(reason);
        var submit = new Button { Content = cancel ? "Xác nhận hủy lịch" : "Xác nhận đổi trạng thái" };
        PrescriptionWarningDialog.SuppressEnter(submit);
        body.Children.Add(submit);
        var modal = Dialog(root, cancel ? "Hủy lịch hẹn" : "Đổi trạng thái lịch hẹn", body);
        var saving = false;
        var needsReload = false;
        Appointment? saved = null;
        modal.Closing += (_, args) => { if (saving && !scope.IsCancellationRequested) args.Cancel = true; };
        submit.Click += async (_, _) =>
        {
            if (saving || needsReload || scope.IsCancellationRequested) return;
            if (cancel && !AppointmentRules.ValidReason(reason.Text))
            {
                Warn(notice, "Nhập lý do hủy trên một dòng, từ 1 đến 500 ký tự."); return;
            }
            saving = true;
            submit.IsEnabled = reason.IsEnabled = false;
            notice.IsOpen = false;
            try
            {
                saved = cancel ? await api.CancelAppointmentAsync(row, reason.Text, scope)
                    : await api.ChangeAppointmentStatusAsync(row, status!, scope);
            }
            catch (OperationCanceledException) when (scope.IsCancellationRequested) { }
            catch (Exception e) when (PageErrors.Expected(e))
            {
                if (!scope.IsCancellationRequested)
                {
                    needsReload = MustReload(e);
                    Warn(notice, FailureText(e, needsReload), InfoBarSeverity.Error);
                }
            }
            finally
            {
                saving = false;
                if (!scope.IsCancellationRequested) reason.IsEnabled = submit.IsEnabled = !needsReload;
            }
            if (saved is not null && !scope.IsCancellationRequested) modal.Hide();
        };
        await dialogs.ShowAsync(modal);
        return new(saved, needsReload);
    }

    private static ContentDialog Dialog(XamlRoot root, string title, StackPanel body) => new()
    {
        XamlRoot = root, Title = title,
        Content = new ScrollViewer { Content = body, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            MaxHeight = Math.Clamp(root.Size.Height - 200, 200, 460) },
        CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close
    };

    private static TextBlock Text(string value) => new() { Text = value, TextWrapping = TextWrapping.Wrap };
    private static InfoBar Notice()
    {
        var bar = new InfoBar { IsClosable = false };
        AutomationProperties.SetLiveSetting(bar, AutomationLiveSetting.Polite);
        return bar;
    }

    private static void Warn(InfoBar bar, string text, InfoBarSeverity severity = InfoBarSeverity.Warning)
    {
        bar.Message = text;
        bar.Severity = severity;
        bar.IsOpen = true;
    }

    private static bool MustReload(Exception e) => e is HttpRequestException or OperationCanceledException
        or System.Text.Json.JsonException or ObjectDisposedException ||
        e is ClinicProblem problem && (problem.Status >= 500 ||
            problem.Problem?.Code is "STALE_VERSION" or "INVALID_TRANSITION" or "APPOINTMENT_STATE" or "APPOINTMENT_NOT_FOUND");

    private static string FailureText(Exception e, bool reload) => reload
        ? (e is ClinicProblem { Status: < 500 } ? PageErrors.Text(e) : "Chưa xác nhận được thay đổi từ máy chủ.") +
            " Quay lại và kiểm tra danh sách đã tải lại trước khi thao tác tiếp; không gửi tự động."
        : PageErrors.Text(e);
}
