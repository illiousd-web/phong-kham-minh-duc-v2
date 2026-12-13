using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Text;

namespace MinhDuc.Shell.Pages;

public sealed partial class QueuePage : UserControl
{
    public QueuePage()
    {
        InitializeComponent();
        AddRow(true, "Lượt", "Họ tên mẫu", "Mã hồ sơ", "Tiếp đón", "Tình trạng", "Dị ứng", "Thao tác");
        AddRow(false, "M-01", "Người mẫu 01", "MẪU-01", "08:15", "Đang chờ", "—", "—");
        AddRow(false, "M-02", "Người mẫu 02", "MẪU-02", "08:22", "Đang khám", "—", "—");
    }

    private void AddRow(bool header, params string[] cells)
    {
        var resources = Application.Current.Resources;
        double[] sizes = [76, 2, 112, 96, 122, 76, 95];
        var row = new Grid
        {
            Height = (double)resources[header ? "QueueHeaderHeight" : "QueueRowHeight"],
            BorderThickness = new Thickness(0, 0, 0, 1),
            BorderBrush = (Brush)resources["ClinicTableLine"]
        };
        if (header) row.Background = (Brush)resources["ClinicTableHeader"];
        for (var index = 0; index < cells.Length; index++)
        {
            row.ColumnDefinitions.Add(new ColumnDefinition
            {
                Width = new GridLength(sizes[index], index == 1 ? GridUnitType.Star : GridUnitType.Pixel)
            });
            var cell = new TextBlock
            {
                Text = cells[index], Margin = new Thickness(12, 0, 4, 0),
                VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis,
                FontSize = (double)resources[header ? "ClinicTableHeaderSize" : "ClinicTableSize"],
                FontWeight = header ? FontWeights.SemiBold : FontWeights.Normal
            };
            if (header)
            {
                cell.Foreground = (Brush)resources["ClinicTableHeaderInk"];
                AutomationProperties.SetHeadingLevel(cell, AutomationHeadingLevel.Level2);
            }
            Grid.SetColumn(cell, index);
            row.Children.Add(cell);
        }
        Table.Children.Add(row);
    }
}
