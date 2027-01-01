using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Velox.Windows.Player;

namespace Velox.Windows;

public sealed partial class MainWindow : Window
{
    private readonly MpvSwapChainHost _videoHost;

    public MainWindow()
    {
        InitializeComponent();
        ExtendsContentIntoTitleBar = true;
        if (MicaController.IsSupported())
        {
            SystemBackdrop = new MicaBackdrop();
        }

        _videoHost = new MpvSwapChainHost(VideoSwapChainPanel);
        Closed += (_, _) => _videoHost.Dispose();
    }
}
