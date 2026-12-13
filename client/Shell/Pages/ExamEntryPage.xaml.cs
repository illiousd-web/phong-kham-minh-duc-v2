using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MinhDuc.Shell.Pages;

public sealed partial class ExamEntryPage : UserControl
{
    private readonly Func<long, Task> open;
    private readonly Func<Task> queue;

    public ExamEntryPage(Func<long, Task> open, Func<Task> queue, bool prescription = false)
    {
        this.open = open;
        this.queue = queue;
        InitializeComponent();
        if (prescription)
        {
            EntryTitle.Text = "Mở đơn theo lượt khám";
            EntryGuide.Text = "Từ phiếu đang khám đã lưu nháp, chọn Sang kê đơn. Có thể mở theo ID lượt do bạn phụ trách; lượt hoàn tất chỉ xem.";
            EntryOpen.Content = "Mở đơn";
        }
    }

    private async void OpenClicked(object sender, RoutedEventArgs args)
    {
        if (!long.TryParse(VisitId.Text.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out var visitId) || visitId <= 0)
        {
            EntryError.Visibility = Visibility.Visible;
            VisitId.Focus(FocusState.Programmatic);
            return;
        }
        EntryError.Visibility = Visibility.Collapsed;
        await open(visitId);
    }

    private async void QueueClicked(object sender, RoutedEventArgs args) => await queue();
}
