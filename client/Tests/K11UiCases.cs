internal static class K11UiCases
{
    public static void Run()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "client", "Shell", "MainWindow.xaml")))
            dir = dir.Parent;
        var root = dir?.FullName ?? throw new Exception("Không thấy thư mục nguồn.");
        string Read(string path) => File.ReadAllText(Path.Combine(root, "client/Shell", path)).ReplaceLineEndings("\n");
        var dialog = Read("Pages/AccountConfirmation.cs");
        var enter = Read("Pages/PrescriptionWarningDialog.cs");
        var page = Read("Pages/AccountPage.cs");
        var shell = Read("MainWindow.xaml.cs");
        Need(dialog.Contains("Back = \"Quay lại\"") && dialog.Contains("DefaultButton = ContentDialogButton.Close") &&
             dialog.Contains("safe.Focus(FocusState.Programmatic)") && dialog.Contains("SuppressEnter(execute)") &&
             dialog.Contains("SuppressEnter(dialog)") && dialog.Contains("SuppressEnter(content)") &&
             dialog.Contains("IsEnabled = false, IsTabStop = false") && !dialog.Contains("PrimaryButtonText") &&
             enter.Contains("PreviewKeyDown += BlockEnter") && enter.Contains("PreviewKeyUp += BlockEnter"), "Quay lại mặc định, Enter không gửi");
        Need(page.Contains("PasswordRevealMode.Hidden") && page.Contains("Unloaded += (_, _) => ClearPasswords()") &&
             page.Contains("finally { ClearPasswords(); }") && page.Contains("finally { ClearPasswords(); EndWork(); }") &&
             page.Contains("current.Password = password.Password = repeat.Password = string.Empty") &&
             page.Contains("ClearPasswords(); ClearErrors();") && page.Contains("disposed = true;\n        CloseForm();") &&
             !page.Contains("Clipboard") && !page.Contains("File.") && !page.Contains("Console."), "Dọn ô mật khẩu, không bền hóa");
        Need(page.Contains("accounts.Warning(item.Id, locked)") && page.Contains("warning is null ? label : null") &&
             page.Contains("LabelFor(item!) + \"\\n\\n\" + reason, null, scope") &&
             page.Contains("errors.TryGetValue(field") && page.Contains("SetIsDataValidForForm"), "Cảnh báo chặn và lỗi tại trường");
        Need(page.Contains("if (IsWorking || !Active) return false;") && page.Contains("IsEnabled = false;") &&
             shell.Contains("accountPage?.Dispose()") && shell.Contains("ConfirmCurrentLeaveAsync") &&
             shell.Contains("Navigation.FooterMenuItems.Add(item)") && shell.Contains("ReturnToLogin"), "Bảo vệ tác vụ và vòng đời màn hình");
    }

    private static void Need(bool condition, string detail)
    {
        if (!condition) throw new Exception(detail);
    }
}
