using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Velox.Windows.Player;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.System;
using WinRT.Interop;

namespace Velox.Windows;

public sealed partial class MainWindow : Window
{
    private readonly MpvSwapChainHost _videoHost;
    private readonly WindowsMpvEngine _mpv = new();
    private bool _mpvReady;

    public MainWindow()
    {
        InitializeComponent();
        ExtendsContentIntoTitleBar = true;
        if (MicaController.IsSupported())
        {
            SystemBackdrop = new MicaBackdrop();
        }

        _videoHost = new MpvSwapChainHost(VideoSwapChainPanel);
        _videoHost.CompositionSizeChanged += (w, h) => _mpv.UpdateCompositionSize(w, h);
        VideoSwapChainPanel.Loaded += OnVideoPanelLoaded;
        Closed += OnWindowClosed;
    }

    private void OnVideoPanelLoaded(object sender, RoutedEventArgs e)
    {
        EnsureMpvInitialized();
        var args = Environment.GetCommandLineArgs();
        if (args.Length > 1 && File.Exists(args[1]))
        {
            PlayPath(args[1]);
        }
    }

    private void EnsureMpvInitialized()
    {
        if (_mpvReady) return;
        try
        {
            var (w, h) = _videoHost.CurrentPhysicalSize();
            IntPtr swapChain = _mpv.InitializeComposition(w, h, enableHdrPassthrough: true);
            _videoHost.SetSwapChain(swapChain);
            _mpvReady = true;
            StatusText.Text = "libmpv D3D11 DirectComposition HDR ready — drop or open a video";
        }
        catch (Exception ex)
        {
            StatusText.Text = $"libmpv not loaded: {ex.Message}";
        }
    }

    private void PlayPath(string path)
    {
        EnsureMpvInitialized();
        if (!_mpvReady) return;

        _mpv.OpenFile(path);
        EmptyOverlay.Visibility = Visibility.Collapsed;
        HdrBadgeText.Text = _mpv.DescribeHdrOutput();
        HudBadge.Visibility = Visibility.Visible;
    }

    private async void OnOpenVideoClicked(object sender, RoutedEventArgs e)
    {
        var picker = new FileOpenPicker();
        picker.FileTypeFilter.Add(".mkv");
        picker.FileTypeFilter.Add(".mp4");
        picker.FileTypeFilter.Add(".mov");
        picker.FileTypeFilter.Add(".m2ts");
        picker.FileTypeFilter.Add(".ts");
        picker.FileTypeFilter.Add(".webm");
        picker.FileTypeFilter.Add("*");

        IntPtr hwnd = WindowNative.GetWindowHandle(this);
        InitializeWithWindow.Initialize(picker, hwnd);

        StorageFile? file = await picker.PickSingleFileAsync();
        if (file is not null)
        {
            PlayPath(file.Path);
        }
    }

    private void OnRootDragOver(object sender, DragEventArgs e)
    {
        e.AcceptedOperation = e.DataView.Contains(StandardDataFormats.StorageItems)
            ? DataPackageOperation.Copy
            : DataPackageOperation.None;
    }

    private async void OnRootDrop(object sender, DragEventArgs e)
    {
        if (!e.DataView.Contains(StandardDataFormats.StorageItems)) return;
        var items = await e.DataView.GetStorageItemsAsync();
        if (items.FirstOrDefault() is StorageFile file)
        {
            PlayPath(file.Path);
        }
    }

    private void OnRootKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (!_mpvReady) return;
        switch (e.Key)
        {
            case VirtualKey.Space:
                _mpv.TogglePause();
                e.Handled = true;
                break;
            case VirtualKey.Left:
                _mpv.SeekRelative(-10);
                e.Handled = true;
                break;
            case VirtualKey.Right:
                _mpv.SeekRelative(10);
                e.Handled = true;
                break;
        }
    }

    private void OnWindowClosed(object sender, WindowEventArgs args)
    {
        try
        {
            if (_mpvReady) _videoHost.SetSwapChain(IntPtr.Zero);
        }
        catch
        {
            // Ignore detach errors during window teardown.
        }
        _mpv.Dispose();
        _videoHost.Dispose();
    }
}
