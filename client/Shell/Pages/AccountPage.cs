using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed class AccountPage : UserControl, IDisposable
{
    private enum Operation { Create, Roles, Reset, Own }
    private readonly ClinicApi api;
    private readonly AccountManager accounts;
    private readonly DialogGate dialogs;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly Action<string> returnToLogin;
    private readonly bool own;
    private readonly InfoBar status = new() { IsClosable = false };
    private readonly StackPanel view = new() { Spacing = 12 };
    private readonly StackPanel form = new() { Spacing = 8 };
    private readonly Border formCard = Card();
    private readonly ListView list = new() { SelectionMode = ListViewSelectionMode.Single, MaxHeight = 335 };
    private readonly Dictionary<string, (FrameworkElement Input, TextBlock Error)> errors = new();
    private readonly Dictionary<string, CheckBox> roleOptions = new();
    private readonly TextBox username = new() { Header = "Tên đăng nhập", MaxLength = 64,
        IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
    private readonly TextBox display = new() { Header = "Tên hiển thị", IsSpellCheckEnabled = false,
        IsTextPredictionEnabled = false };
    private readonly PasswordBox current = Secret("Mật khẩu hiện tại");
    private readonly PasswordBox password = Secret("Mật khẩu mới");
    private readonly PasswordBox repeat = Secret("Nhập lại mật khẩu");
    private readonly Button practitioner = new() { Content = "Hồ sơ người hành nghề" };
    private readonly Button roles = new() { Content = "Đổi vai trò" };
    private readonly Button lockToggle = new() { Content = "Khóa tài khoản" };
    private readonly Button reset = new() { Content = "Đặt lại mật khẩu" };
    private readonly Button add = new() { Content = "Tạo tài khoản" };
    private Operation operation;
    private Account? target;
    private bool disposed;
    private bool rendering;
    public bool IsWorking { get; private set; }

    internal AccountPage(ClinicApi api, DialogGate dialogs, bool own, CancellationToken workspace,
        Action<string> returnToLogin)
    {
        this.api = api;
        accounts = new AccountManager(api);
        this.dialogs = dialogs;
        this.own = own;
        this.returnToLogin = returnToLogin;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        AutomationProperties.SetName(list, "Danh sách tài khoản");
        var layout = new Grid { RowSpacing = 8 };
        layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        layout.Children.Add(status);
        var scrolling = new ScrollViewer { Content = view, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        Grid.SetRow(scrolling, 1);
        layout.Children.Add(scrolling);
        Content = layout;
        if (!own) BuildDirectory();
        formCard.Child = form;
        view.Children.Add(formCard);
        formCard.Visibility = Visibility.Collapsed;
        Unloaded += (_, _) => ClearPasswords();
        if (own) ShowForm(Operation.Own);
        else Loaded += FirstLoad;
    }

    private async void FirstLoad(object sender, RoutedEventArgs e)
    {
        Loaded -= FirstLoad;
        await Reload();
    }

    private void BuildDirectory()
    {
        var card = Card();
        var directory = new StackPanel { Spacing = 10 };
        card.Child = directory;
        view.Children.Add(card);
        var toolbar = Actions();
        var refresh = new Button { Content = "Tải lại" };
        refresh.Click += async (_, _) => await Reload();
        add.Click += (_, _) => ShowForm(Operation.Create);
        toolbar.Children.Add(refresh);
        toolbar.Children.Add(add);
        directory.Children.Add(toolbar);
        directory.Children.Add(Row("Tên đăng nhập", "Tên hiển thị", "Vai trò", "Trạng thái", heading: true));
        directory.Children.Add(list);
        list.SelectionChanged += (_, _) =>
        {
            if (!rendering && target is not null && target.Id != Selected?.Id) CloseForm();
            UpdateButtons();
        };
        var rowActions = Actions();
        roles.Click += (_, _) => { if (Selected is Account account) ShowForm(Operation.Roles, account); };
        reset.Click += (_, _) => { if (Selected is Account account) ShowForm(Operation.Reset, account); };
        lockToggle.Click += async (_, _) => await ToggleLock();
        rowActions.Children.Add(roles);
        rowActions.Children.Add(lockToggle);
        rowActions.Children.Add(reset);
        practitioner.Click += async (_, _) => await PractitionerAsync();
        rowActions.Children.Add(practitioner);
        directory.Children.Add(rowActions);
        directory.Children.Add(Label("Chọn tài khoản để thao tác. Máy chủ quyết định quyền thực tế."));
        UpdateButtons();
    }

    private static Grid Row(string login, string name, string role, string state, bool heading = false)
    {
        var row = new Grid { ColumnSpacing = 10, Padding = new Thickness(10, 6, 10, 6), MinHeight = 36 };
        if (heading) row.Background = Brush("ClinicTableHeader");
        var index = 0;
        foreach (var (value, weight) in new[] { (login, 1d), (name, 1.2), (role, 1.8), (state, .65) })
        {
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(weight, GridUnitType.Star) });
            var text = Label(value);
            if (heading)
            {
                text.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
                text.Foreground = Brush("ClinicTableHeaderInk");
            }
            Grid.SetColumn(text, index++);
            row.Children.Add(text);
        }
        return row;
    }

    private Account? Selected => (list.SelectedItem as ListViewItem)?.Tag as Account;
    private static string RoleText(IEnumerable<string> roles) =>
        string.Join(", ", roles.Select(code => AccountRules.Roles.GetValueOrDefault(code, code)));
    private static string LabelFor(Account item) => $"{item.DisplayName} ({item.Username})";

    private void RenderDirectory(long? selected)
    {
        rendering = true;
        try
        {
            list.Items.Clear();
            foreach (var account in accounts.Accounts)
            {
                var state = account.Locked ? "Đã khóa" : "Đang mở";
                var roles = RoleText(account.Roles);
                var item = new ListViewItem { Tag = account,
                    HorizontalContentAlignment = HorizontalAlignment.Stretch, Padding = new Thickness(0),
                    Content = Row(account.Username, account.DisplayName, roles, state) };
                AutomationProperties.SetName(item, $"{LabelFor(account)}. {roles}. {state}.");
                list.Items.Add(item);
                if (selected == account.Id) list.SelectedItem = item;
            }
        }
        finally { rendering = false; }
        UpdateButtons();
    }

    private void UpdateButtons()
    {
        var item = Selected;
        add.IsEnabled = accounts.Loaded;
        practitioner.IsEnabled = roles.IsEnabled = lockToggle.IsEnabled = reset.IsEnabled = accounts.Loaded && item is not null;
        lockToggle.Content = item?.Locked == true ? "Mở khóa tài khoản" : "Khóa tài khoản";
    }

    private async Task PractitionerAsync()
    {
        if (Selected is not Account targetAccount || XamlRoot is null || !EnterWork()) return;
        try
        {
            CloseForm();
            status.IsOpen = false;
            if (await ProfileDialog.PractitionerAsync(api, dialogs, XamlRoot, targetAccount, scope) && Active)
                Report("Đã lưu hồ sơ người hành nghề. Quyền tài khoản không đổi.", InfoBarSeverity.Success);
        }
        catch (Exception error) when (PageErrors.Expected(error))
        {
            if (Active) Report(PageErrors.Text(error), InfoBarSeverity.Error);
        }
        finally { EndWork(); }
    }

    private async Task Reload()
    {
        var id = Selected?.Id;
        if (!EnterWork()) return;
        try
        {
            CloseForm();
            await accounts.ReloadAsync(scope);
            if (Active)
            {
                RenderDirectory(id);
                Report($"Đã tải {accounts.Accounts.Count} tài khoản.", InfoBarSeverity.Success);
            }
        }
        catch (AccountError failure)
        {
            if (Active) { RenderDirectory(id); ShowFailure(failure); }
        }
        finally { EndWork(); }
    }

    private void ShowForm(Operation kind, Account? item = null)
    {
        CloseForm();
        status.IsOpen = false;
        operation = kind;
        target = item;
        formCard.Visibility = Visibility.Visible;
        form.Children.Add(Title(kind switch
        {
            Operation.Create => "Tạo tài khoản",
            Operation.Roles => "Đổi vai trò",
            Operation.Reset => "Đặt lại mật khẩu",
            _ => "Đổi mật khẩu của tôi"
        }));
        if (item is not null)
        {
            form.Children.Add(Label(LabelFor(item)));
            if (kind == Operation.Roles)
                form.Children.Add(Label("Vai trò hiện tại: " + RoleText(item.Roles)));
        }
        if (kind == Operation.Create)
        {
            username.Text = display.Text = string.Empty;
            AddField("username", username);
            AddField("display_name", display);
        }
        if (kind is Operation.Create or Operation.Roles)
        {
            var choices = new Grid { ColumnSpacing = 12, RowSpacing = 2 };
            for (var c = 0; c < 3; c++) choices.ColumnDefinitions.Add(new ColumnDefinition());
            var i = 0;
            foreach (var (code, name) in AccountRules.Roles)
            {
                if (i % 3 == 0) choices.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
                var option = new CheckBox { Content = name, IsChecked = item?.Roles.Contains(code) == true };
                Grid.SetColumn(option, i % 3);
                Grid.SetRow(option, i++ / 3);
                roleOptions.Add(code, option);
                choices.Children.Add(option);
            }
            form.Children.Add(Label(kind == Operation.Roles ? "Vai trò sau khi đổi" : "Vai trò ban đầu"));
            AddField("roles", choices);
        }
        if (kind == Operation.Own) AddField("current_password", current);
        if (kind is not Operation.Roles)
        {
            password.Header = kind == Operation.Create ? "Mật khẩu ban đầu" : "Mật khẩu mới";
            AddField("password", password);
            AddField("repeat", repeat);
        }
        var buttons = Actions();
        var back = new Button { Content = own ? "Xóa mật khẩu đã nhập" : "Hủy" };
        back.Click += (_, _) => { if (own) { ClearPasswords(); ClearErrors(); } else CloseForm(); };
        buttons.Children.Add(back);
        var submit = new Button { Content = "Kiểm tra và tiếp tục" };
        PrescriptionWarningDialog.SuppressEnter(submit);
        submit.Click += async (_, _) => await Submit();
        buttons.Children.Add(submit);
        form.Children.Add(buttons);
        submit.StartBringIntoView();
    }

    private async Task Submit()
    {
        if (!EnterWork()) return;
        var item = target;
        var next = roleOptions.Where(pair => pair.Value.IsChecked == true).Select(pair => pair.Key).ToArray();
        var login = username.Text;
        var name = display.Text;
        ClearErrors();
        status.IsOpen = false;
        var mutation = false;
        try
        {
            var reason = item is not null ? accounts.Warning(item.Id, false,
                operation == Operation.Roles ? next : null) : null;
            if (reason is not null)
            {
                var caption = operation == Operation.Roles && item!.Roles.Contains("admin") && !next.Contains("admin")
                    ? accounts.IsLastAdmin(item.Id) ? "Quản trị viên cuối cùng" : "Không thể tự gỡ quyền quản trị"
                    : operation == Operation.Roles && accounts.IsLastStockkeeper(item!.Id) && !next.Contains("stockkeeper")
                    ? "Thủ kho cuối cùng"
                    : operation == Operation.Roles ? "Không thể đổi vai trò" : "Không thể đặt lại mật khẩu";
                await AccountConfirmation.ShowAsync(dialogs, XamlRoot, caption, LabelFor(item!) + "\n\n" + reason, null, scope);
                return;
            }
            // Validate without keeping any extra references across the confirmation.
            switch (operation)
            {
                case Operation.Create: AccountRules.ValidateCreate(login, name, next, password.Password, repeat.Password); break;
                case Operation.Roles: AccountRules.ValidateRoles(next); break;
                case Operation.Reset: AccountRules.ValidatePassword(password.Password, repeat.Password); break;
                case Operation.Own: AccountRules.ValidateChange(current.Password, password.Password, repeat.Password); break;
            }
            var confirmation = operation switch
            {
                Operation.Create => ($"Tạo {(next.Contains("admin") ? "tài khoản quản trị" : "tài khoản")}",
                    $"{name} ({login})\nVai trò: {RoleText(next)}.", "Xác nhận tạo tài khoản"),
                Operation.Roles => ("Xác nhận đổi vai trò",
                    $"{LabelFor(item!)}\nHiện tại: {RoleText(item!.Roles)}\nSau khi đổi: {RoleText(next)}.\nMáy chủ sẽ thu hồi mọi phiên của tài khoản này.\n{accounts.StockWarning(item.Id, false, next)}", "Đổi vai trò"),
                Operation.Reset => ("Xác nhận đặt lại mật khẩu",
                    $"{LabelFor(item!)} sẽ phải đăng nhập lại bằng mật khẩu mới. Máy chủ thu hồi mọi phiên cũ.", "Đặt lại mật khẩu"),
                _ => ("Xác nhận đổi mật khẩu của tôi",
                    "Máy chủ thu hồi mọi phiên của bạn sau khi đổi mật khẩu. Bạn sẽ trở lại màn đăng nhập.", "Đổi mật khẩu của tôi")
            };
            if (!await AccountConfirmation.ShowAsync(dialogs, XamlRoot, confirmation.Item1,
                confirmation.Item2, confirmation.Item3, scope) || !Active) return;

            mutation = true;
            Task pending;
            try
            {
                pending = operation switch
                {
                    Operation.Create => accounts.CreateAsync(login, name, next, password.Password, repeat.Password, scope),
                    Operation.Roles => accounts.RolesAsync(item!.Id, next, scope),
                    Operation.Reset => accounts.ResetAsync(item!.Id, password.Password, repeat.Password, scope),
                    _ => accounts.ChangePasswordAsync(current.Password, password.Password, repeat.Password, scope)
                };
            }
            finally { ClearPasswords(); }
            await pending;
            if (!Active) return;
            if (own) { returnToLogin("Đã đổi mật khẩu. Vui lòng đăng nhập lại bằng mật khẩu mới."); return; }
            RenderDirectory(item?.Id);
            CloseForm();
            Report("Đã cập nhật và tải lại danh sách từ máy chủ.", InfoBarSeverity.Success);
        }
        catch (AccountError failure)
        {
            if (Active)
            {
                if (mutation && !own) RenderDirectory(item?.Id);
                if (failure.Saved && !own) CloseForm();
                ShowFailure(failure);
            }
        }
        finally { ClearPasswords(); EndWork(); }
    }

    private async Task ToggleLock()
    {
        if (Selected is not Account item || !EnterWork()) return;
        try
        {
            CloseForm();
            status.IsOpen = false;
            var locked = !item.Locked;
            var label = locked ? "Khóa tài khoản" : "Mở khóa tài khoản";
            var warning = accounts.Warning(item.Id, locked);
            var details = warning ?? (locked
                ? "Máy chủ thu hồi mọi phiên. Tài khoản không đăng nhập được đến khi được mở khóa.\n" + accounts.StockWarning(item.Id, locked)
                : "Tài khoản có thể đăng nhập lại; các phiên đã thu hồi không được mở lại.");
            var title = warning is null ? "Xác nhận " + label.ToLowerInvariant()
                : locked && accounts.IsLastAdmin(item.Id) ? "Quản trị viên cuối cùng"
                : locked && accounts.IsLastStockkeeper(item.Id) ? "Thủ kho cuối cùng"
                : locked ? "Không thể tự khóa tài khoản" : "Không thể mở khóa tài khoản";
            if (!await AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, LabelFor(item) + "\n\n" + details,
                warning is null ? label : null, scope) || !Active) return;
            await accounts.LockAsync(item.Id, locked, scope);
            if (Active)
            {
                RenderDirectory(item.Id);
                Report(locked ? "Đã khóa tài khoản." : "Đã mở khóa tài khoản.", InfoBarSeverity.Success);
            }
        }
        catch (AccountError failure)
        {
            if (Active) { RenderDirectory(item.Id); ShowFailure(failure); }
        }
        finally { EndWork(); }
    }

    private void ShowFailure(AccountError failure)
    {
        if (failure.Expired)
        {
            returnToLogin(failure.Message);
            return;
        }
        // K1 sends a shared password validation code. Map it to the input
        // for the new password; wrong current password is mapped separately.
        var field = failure.Field == "new_password" ? "password" : failure.Field;
        if (errors.TryGetValue(field, out var error))
        {
            error.Error.Text = failure.Message;
            error.Error.Visibility = Visibility.Visible;
            AutomationProperties.SetHelpText(error.Input, failure.Message);
            AutomationProperties.SetIsDataValidForForm(error.Input, false);
            if (error.Input is Control control)
                DispatcherQueue.TryEnqueue(() => { if (Active && control.IsEnabled) control.Focus(FocusState.Programmatic); });
            error.Error.StartBringIntoView();
        }
        else Report(failure.Message, failure.Saved ? InfoBarSeverity.Warning : InfoBarSeverity.Error);
    }

    private void AddField(string name, FrameworkElement input)
    {
        var error = Label(string.Empty);
        error.Visibility = Visibility.Collapsed;
        error.Foreground = Brush("ExamError");
        AutomationProperties.SetLiveSetting(error, AutomationLiveSetting.Assertive);
        errors.Add(name, (input, error));
        AutomationProperties.SetIsRequiredForForm(input, true);
        AutomationProperties.SetIsDataValidForForm(input, true);
        AutomationProperties.SetHelpText(input, string.Empty);
        form.Children.Add(input);
        form.Children.Add(error);
    }

    private void ClearErrors()
    {
        foreach (var (input, error) in errors.Values)
        {
            error.Text = string.Empty;
            error.Visibility = Visibility.Collapsed;
            AutomationProperties.SetHelpText(input, string.Empty);
            AutomationProperties.SetIsDataValidForForm(input, true);
        }
    }

    private void CloseForm()
    {
        ClearPasswords();
        formCard.Visibility = Visibility.Collapsed;
        form.Children.Clear();
        roleOptions.Clear();
        errors.Clear();
        target = null;
    }

    private bool Active => !disposed && !scope.IsCancellationRequested;
    private bool EnterWork()
    {
        if (IsWorking || !Active) return false;
        IsWorking = true;
        IsEnabled = false;
        return true;
    }

    private void EndWork()
    {
        IsWorking = false;
        if (Active) IsEnabled = true;
    }

    private void Report(string message, InfoBarSeverity severity)
    {
        status.Message = message;
        status.Severity = severity;
        status.IsOpen = true;
    }

    private void ClearPasswords() => current.Password = password.Password = repeat.Password = string.Empty;
    private static PasswordBox Secret(string header) => new()
    {
        Header = header, PasswordRevealMode = PasswordRevealMode.Hidden
    };
    private static StackPanel Actions() => new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    private static TextBlock Label(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static TextBlock Title(string text) => new()
    {
        Text = text, Style = (Style)Application.Current.Resources["ExamSectionTitle"]
    };
    private static Border Card() => new() { Style = (Style)Application.Current.Resources["ExamCard"] };
    private static Brush Brush(string key) => (Brush)Application.Current.Resources[key];

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        CloseForm();
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
