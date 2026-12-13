using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

public sealed partial class PrescriptionPage : UserControl, IDisposable
{
    internal long? PrintId => !IsWorking && editor.Completed && editor.Version > 0 ? editor.Visit.Id : null;

    private sealed record RowFields(TextBox Dosage, TextBox Quantity, TextBlock DrugError,
        TextBlock DosageError, TextBlock QuantityError, Button Replace, Button Remove, Button Up, Button Down);

    private readonly PrescriptionEditor editor;
    private readonly DialogGate dialogs;
    private readonly Func<Task> back;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly List<RowFields> rows = [];
    private string lastQuery = "";
    private bool working;
    private bool editingText;
    private bool renderQueued;
    private bool disposed;
    private bool fillCatalog;

    public PrescriptionPage(ClinicApi api, long visitId, DialogGate dialogs, Func<Task> back, CancellationToken workspace)
    {
        this.dialogs = dialogs;
        this.back = back;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        editor = new PrescriptionEditor(api, visitId);
        InitializeComponent();
        PrescriptionWarningDialog.SuppressEnter(SaveButton);
        editor.Changed += Render;
        Loaded += FirstLoad;
        Render();
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        await LoadAsync();
    }

    private async Task LoadAsync()
    {
        if (working || disposed) return;
        working = true;
        Render();
        try
        {
            await editor.LoadAsync(scope);
            if (editor.Loaded && !disposed)
            {
                BuildRows();
                RepopulateCatalog();
            }
        }
        finally { working = false; Render(); }
    }

    private void RxScrollSizeChanged(object sender, SizeChangedEventArgs args)
    {
        if (MedicationRows is not null)
            MedicationRows.Width = Math.Max(MedicationRows.MinWidth, args.NewSize.Width - 12);
    }

    private void BuildRows()
    {
        if (disposed) return;
        rows.Clear();
        MedicationRows.Children.Clear();
        var headings = new[] { "#", "Thuốc / hoạt chất", "Liều dùng", "Số lượng", "Thao tác" };
        var head = RowGrid(true);
        for (var i = 0; i < headings.Length; i++)
        {
            var label = Label(headings[i]);
            AutomationProperties.SetHeadingLevel(label, AutomationHeadingLevel.Level2);
            Place(head, i, label);
        }
        MedicationRows.Children.Add(head);

        for (var index = 0; index < editor.Lines.Count; index++)
        {
            var position = index;
            var line = editor.Lines[index];
            var row = RowGrid(false);
            var name = NameAndIngredients(line.Drug);
            var drugError = InlineError();
            name.Children.Add(drugError);
            var number = Label((index + 1).ToString(System.Globalization.CultureInfo.InvariantCulture));
            AutomationProperties.SetName(number, $"Dòng thuốc {index + 1}");
            var dosage = Input(line.Dosage, $"Liều dùng dòng {index + 1}", value => editor.SetDosage(position, value), multiline: true);
            var quantity = Input(line.Quantity, $"Số lượng dòng {index + 1}", value => editor.SetQuantity(position, value));
            var dosageError = InlineError();
            var quantityError = InlineError();
            var actions = new StackPanel { Spacing = 4, HorizontalAlignment = HorizontalAlignment.Left };
            var replace = Action("Đổi thuốc", $"Dùng thuốc đã chọn thay dòng {index + 1}", () =>
            {
                if (!working && SelectedDrug is Drug drug && drug.Verified)
                    Modify(() => editor.Replace(position, drug));
            });
            var remove = Action("Xóa", $"Xóa dòng {index + 1}", () => Modify(() => editor.Remove(position)));
            var orderButtons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 3 };
            var up = Action("↑", $"Chuyển dòng {index + 1} lên", () => Modify(() => editor.Move(position, position - 1)));
            var down = Action("↓", $"Chuyển dòng {index + 1} xuống", () => Modify(() => editor.Move(position, position + 1)));
            orderButtons.Children.Add(up);
            orderButtons.Children.Add(down);
            actions.Children.Add(replace);
            actions.Children.Add(remove);
            actions.Children.Add(orderButtons);
            Place(row, 0, number);
            Place(row, 1, name);
            Place(row, 2, Field(dosage, dosageError));
            Place(row, 3, Field(quantity, quantityError));
            Place(row, 4, actions);
            rows.Add(new RowFields(dosage, quantity, drugError, dosageError, quantityError, replace, remove, up, down));
            MedicationRows.Children.Add(row);
        }
        if (rows.Count == 0) MedicationRows.Children.Add(Label("Chưa có dòng thuốc nào trong đơn."));
        Render();
    }

    private void Modify(Action action)
    {
        if (disposed || working || !editor.CanEdit) return;
        action();
        BuildRows();
    }

    private static Grid RowGrid(bool heading)
    {
        var res = Application.Current.Resources;
        var grid = new Grid
        {
            Padding = new Thickness(8, 7, 8, 7), ColumnSpacing = 7,
            BorderThickness = new Thickness(0, 0, 0, 1), BorderBrush = (Brush)res["ClinicTableLine"]
        };
        if (heading) grid.Background = (Brush)res["ClinicTableHeader"];
        foreach (var width in new[] { new GridLength(23), new GridLength(1.45, GridUnitType.Star),
            new GridLength(1, GridUnitType.Star), new GridLength(62), new GridLength(83) })
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = width });
        return grid;
    }

    private static void Place(Grid row, int column, FrameworkElement child)
    {
        Grid.SetColumn(child, column);
        row.Children.Add(child);
    }

    private static StackPanel Field(TextBox control, TextBlock error)
    {
        var panel = new StackPanel { Spacing = 3 };
        panel.Children.Add(control);
        panel.Children.Add(error);
        return panel;
    }

    private TextBox Input(string content, string name, Action<string> changed, bool multiline = false)
    {
        var box = new TextBox
        {
            Text = content, IsSpellCheckEnabled = false, IsTextPredictionEnabled = false,
            TextWrapping = multiline ? TextWrapping.Wrap : TextWrapping.NoWrap,
            AcceptsReturn = multiline, MinHeight = 32, MaxHeight = multiline ? 116 : 42,
            Padding = new Thickness(6, 3, 6, 3)
        };
        AutomationProperties.SetName(box, name);
        box.TextChanging += (_, _) =>
        {
            if (disposed || working || !editor.CanEdit) return;
            editingText = true;
            try { changed(box.Text); }
            finally { editingText = false; }
            if (!renderQueued)
                renderQueued = DispatcherQueue.TryEnqueue(() => { renderQueued = false; Render(); });
        };
        return box;
    }

    private static Button Action(string label, string name, Action perform)
    {
        var button = new Button { Content = label, Padding = new Thickness(5, 2, 5, 2), MinHeight = 26 };
        AutomationProperties.SetName(button, name);
        button.Click += (_, _) => perform();
        return button;
    }

    private static TextBlock Label(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static TextBlock InlineError()
    {
        var label = Label("");
        label.Visibility = Visibility.Collapsed;
        label.Foreground = (Brush)Application.Current.Resources["ExamError"];
        label.FontSize = (double)Application.Current.Resources["ClinicSmallSize"];
        AutomationProperties.SetLiveSetting(label, AutomationLiveSetting.Polite);
        return label;
    }

    private static StackPanel NameAndIngredients(Drug drug)
    {
        var stack = new StackPanel { Spacing = 3 };
        var name = Label($"{drug.Code} · {drug.Name}");
        name.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        stack.Children.Add(name);
        var actives = Label(drug.IngredientsText);
        actives.FontSize = (double)Application.Current.Resources["ClinicSmallSize"];
        stack.Children.Add(actives);
        if (!string.IsNullOrWhiteSpace(drug.Strength)) stack.Children.Add(Label(drug.Strength));
        if (!drug.Verified) actives.Foreground = (Brush)Application.Current.Resources["ExamError"];
        return stack;
    }

    private Drug? SelectedDrug => (CatalogResults.SelectedItem as ListViewItem)?.Tag as Drug;

    private void RepopulateCatalog()
    {
        if (disposed) return;
        fillCatalog = true;
        try
        {
            CatalogResults.Items.Clear();
            foreach (var drug in editor.Catalog)
                CatalogResults.Items.Add(new ListViewItem
                {
                    Tag = drug, Content = NameAndIngredients(drug), HorizontalContentAlignment = HorizontalAlignment.Stretch
                });
        }
        finally { fillCatalog = false; }
        Render();
    }

    private void CatalogSelected(object sender, SelectionChangedEventArgs args)
    {
        if (!fillCatalog) Render();
    }

    private async void FindClicked(object sender, RoutedEventArgs args) => await SearchAsync(false);
    private async void MoreClicked(object sender, RoutedEventArgs args) => await SearchAsync(true);

    private async Task SearchAsync(bool continuePage)
    {
        if (working || disposed || !editor.CanEdit) return;
        working = true;
        Render();
        try
        {
            if (!continuePage) lastQuery = Query.Text.Trim();
            await editor.SearchAsync(lastQuery, continuePage ? editor.Next : null, scope);
            BuildRows();
            RepopulateCatalog();
        }
        finally { working = false; Render(); }
    }

    private void AddClicked(object sender, RoutedEventArgs args)
    {
        if (SelectedDrug is Drug drug && drug.Verified) Modify(() => editor.Add(drug));
    }

    private async void SaveClicked(object sender, RoutedEventArgs args)
    {
        if (working || disposed || !editor.CanSave) return;
        working = true;
        Render();
        try
        {
            await editor.SaveAsync(scope);
            if (disposed) return;
            if (editor.Warning is RxWarning warning)
            {
                var decision = await PrescriptionWarningDialog.ShowAsync(warning, dialogs, XamlRoot, true, scope);
                // Only the separate explicit click/Space action returns a decision.
                if (decision is not null && !disposed)
                {
                    await editor.ConfirmAsync(warning, decision.Reason, scope);
                    if (editor.Warning is RxWarning next && !disposed)
                        await PrescriptionWarningDialog.ShowAsync(next, dialogs, XamlRoot, false, scope);
                }
                editor.DismissWarning();
            }
            if (!editor.Dirty && !editor.NeedsReload)
            {
                lastQuery = "";
                Query.Text = "";
                RepopulateCatalog();
            }
            BuildRows();
        }
        finally { working = false; Render(); }
    }

    private async void ReloadClicked(object sender, RoutedEventArgs args)
    {
        if (working || disposed) return;
        editor.DismissWarning();
        if (editor.Dirty && !await ConfirmAsync("Thay bản đơn đang mở?",
            "Tải lại thành công sẽ thay nội dung chưa lưu. Có thể quay lại để xem hoặc sao chép trước.",
            "Xác nhận tải lại")) return;
        lastQuery = "";
        Query.Text = "";
        await LoadAsync();
    }

    private async void BackClicked(object sender, RoutedEventArgs args) => await back();

    public bool IsWorking => editor.Busy || working;
    public bool RequiresCloseGuard => IsWorking || editor.Dirty;
    public async Task<bool> ConfirmLeaveAsync(string action)
    {
        if (working || editor.Busy || dialogs.IsOpen || disposed) return false;
        editor.DismissWarning();
        return !editor.Dirty || await ConfirmAsync("Đơn còn thay đổi chưa lưu",
            "Nội dung chỉ có trong bộ nhớ và sẽ mất khi rời đơn.", action);
    }

    private async Task<bool> ConfirmAsync(string title, string text, string button)
    {
        if (XamlRoot is null || disposed) return false;
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot, Title = title, Content = Label(text), CloseButtonText = RxWarning.BackText,
            DefaultButton = ContentDialogButton.Close, PrimaryButtonText = button
        };
        PrescriptionWarningDialog.SuppressEnter(dialog);
        return await dialogs.ShowAsync(dialog) == ContentDialogResult.Primary && !disposed;
    }

    private void Render()
    {
        if (disposed || editingText) return;
        Status.Text = editor.Status;
        PatientHeader.Visibility = AllergyBanner.Visibility = Workspace.Visibility = Visible(editor.Loaded);
        CatalogPanel.Visibility = Visible(editor.Loaded && !editor.Completed);
        Grid.SetColumnSpan(OrderPanel, editor.Completed ? 2 : 1);
        var edit = !working && editor.CanEdit;
        FindButton.IsEnabled = Query.IsEnabled = edit;
        MoreButton.IsEnabled = edit && editor.Next is not null;
        ReloadButton.IsEnabled = !working && !editor.Busy;
        SaveButton.IsEnabled = !working && editor.CanSave;
        SaveButton.Visibility = Visible(!editor.Completed);
        var available = SelectedDrug?.Verified == true;
        CatalogResults.IsEnabled = edit;
        AddButton.IsEnabled = edit && available;
        CatalogHint.Text = SelectedDrug is Drug drug ? (drug.Verified
            ? $"Đã chọn {drug.Code}. Thêm dòng mới hoặc dùng Đổi thuốc tại một dòng." : "Thuốc này chưa đủ thông tin để thêm vào đơn.")
            : editor.Catalog.Count == 0 ? "Không có thuốc trong kết quả hiện tại." : "Chọn một thuốc để xem và thêm đủ hoạt chất.";
        for (var i = 0; i < rows.Count; i++)
        {
            var r = rows[i];
            r.Dosage.IsReadOnly = r.Quantity.IsReadOnly = !edit;
            r.Replace.IsEnabled = edit && available;
            r.Remove.IsEnabled = edit;
            r.Up.IsEnabled = edit && i > 0;
            r.Down.IsEnabled = edit && i + 1 < rows.Count;
            r.Replace.Visibility = r.Remove.Visibility = r.Up.Visibility = r.Down.Visibility = Visible(!editor.Completed);
            SetError(r.DrugError, editor.ErrorAt(i, "drug_code"));
            SetError(r.DosageError, editor.ErrorAt(i, "dosage"), r.Dosage);
            SetError(r.QuantityError, editor.ErrorAt(i, "quantity"), r.Quantity);
        }
        if (!editor.Loaded) return;
        Person.Text = editor.Patient.FullName ?? editor.Patient.Code;
        Context.Text = $"{editor.Patient.Code} · Lượt #{editor.Visit.Id} · Bác sĩ {editor.DoctorName}" +
            (editor.Completed ? " · Chỉ xem" : $" · Phiên bản đơn {editor.Version}");
        var current = editor.Patient.Allergy;
        var known = current?.State is "unknown" or "none" or "present";
        var (label, palette) = known ? ClinicRules.AllergyLabel(current!.State) : ("Chưa tải được thông tin", "Unknown");
        var resources = Application.Current.Resources;
        AllergyBanner.Background = (Brush)resources["Allergy" + palette + "Fill"];
        AllergyBanner.BorderBrush = (Brush)resources["Allergy" + palette + "Line"];
        AllergyDetail.Foreground = AllergyStatus.Foreground = (Brush)resources["Allergy" + palette + "Ink"];
        AllergyStatus.Text = "Dị ứng · " + label;
        AllergyDetail.Text = current?.Details ?? (current?.State == "none" ? "" : "Không suy diễn là không dị ứng.");
        AllergyDetailScroll.Visibility = Visible(AllergyDetail.Text.Length != 0);
    }

    private static void SetError(TextBlock error, string? detail, TextBox? box = null)
    {
        error.Text = detail ?? "";
        error.Visibility = Visible(error.Text.Length != 0);
        if (box is not null) AutomationProperties.SetHelpText(box, error.Text);
    }

    private static Visibility Visible(bool visible) => visible ? Visibility.Visible : Visibility.Collapsed;

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        editor.DismissWarning();
        editor.Changed -= Render;
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
