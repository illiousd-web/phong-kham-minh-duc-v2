using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace MinhDuc.Shell.Pages;

public sealed partial class ExamEntryPage : UserControl
{
    private readonly Func<long, Task> open;
    private readonly Func<Task> queue;

    public ExamEntryPage(Func<long, Task> open, Func<Task> queue)
    {
        this.open = open;
        this.queue = queue;
        InitializeComponent();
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
