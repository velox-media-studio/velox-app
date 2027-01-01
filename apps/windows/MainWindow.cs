using Microsoft.UI;
using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Velox.Windows.Player;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.Storage.Pickers;
using Windows.System;
using Windows.UI;
using WinRT.Interop;

namespace Velox.Windows;

public sealed class MainWindow : Window
{
    private readonly SwapChainPanel _videoSwapChainPanel;
    private readonly StackPanel _emptyOverlay;
    private readonly TextBlock _statusText;
    private readonly Border _hudBadge;
    private readonly TextBlock _hdrBadgeText;
    private readonly MpvSwapChainHost _videoHost;
    private readonly WindowsMpvEngine _mpv = new();
    private bool _mpvReady;

    public MainWindow()
    {
        Title = "Velox";
        ExtendsContentIntoTitleBar = true;
        if (MicaController.IsSupported())
        {
            SystemBackdrop = new MicaBackdrop();
        }

        // Hardware composition surface for libmpv (vo=gpu-next, d3d11-output-mode=composition).
        _videoSwapChainPanel = new SwapChainPanel();

        var titleText = new TextBlock
        {
            Text = "Velox",
            HorizontalAlignment = HorizontalAlignment.Center,
        };
        if (TryResource<Style>("TitleLargeTextBlockStyle") is { } titleStyle)
        {
            titleText.Style = titleStyle;
        }

        _statusText = new TextBlock
        {
            Text = "Drop a video file or click Open (WinUI 3 + libmpv D3D11 HDR / Dolby Vision)",
            Opacity = 0.8,
            HorizontalAlignment = HorizontalAlignment.Center,
        };
        if (TryResource<Style>("BodyTextBlockStyle") is { } bodyStyle)
        {
            _statusText.Style = bodyStyle;
        }

        var openButton = new Button
        {
            Content = "Open Video...",
            HorizontalAlignment = HorizontalAlignment.Center,
        };
        openButton.Click += OnOpenVideoClicked;

        _emptyOverlay = new StackPanel
        {
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            Spacing = 12,
        };
        _emptyOverlay.Children.Add(titleText);
        _emptyOverlay.Children.Add(_statusText);
        _emptyOverlay.Children.Add(openButton);

        _hdrBadgeText = new TextBlock
        {
            FontSize = 12,
            Foreground = new SolidColorBrush(Colors.White),
        };

        _hudBadge = new Border
        {
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Top,
            Padding = new Thickness(10, 6, 10, 6),
            CornerRadius = new CornerRadius(6),
            Background = new SolidColorBrush(Color.FromArgb(0x88, 0x00, 0x00, 0x00)),
            Visibility = Visibility.Collapsed,
            Child = _hdrBadgeText,
        };

        // Translucent SDR UI layer composited by DWM above HDR / Dolby Vision video.
        var uiShellHost = new Grid
        {
            Padding = new Thickness(24),
        };
        uiShellHost.Children.Add(_emptyOverlay);
        uiShellHost.Children.Add(_hudBadge);

        var rootGrid = new Grid
        {
            AllowDrop = true,
        };
        rootGrid.DragOver += OnRootDragOver;
        rootGrid.Drop += OnRootDrop;
        rootGrid.KeyDown += OnRootKeyDown;
        rootGrid.Children.Add(_videoSwapChainPanel);
        rootGrid.Children.Add(uiShellHost);

        Content = rootGrid;

        _videoHost = new MpvSwapChainHost(_videoSwapChainPanel);
        _videoHost.CompositionSizeChanged += (w, h) => _mpv.UpdateCompositionSize(w, h);
        _videoSwapChainPanel.Loaded += OnVideoPanelLoaded;
        Closed += OnWindowClosed;
    }

    private static T? TryResource<T>(string key) where T : class
    {
        return Application.Current.Resources.TryGetValue(key, out var value) && value is T typed
            ? typed
            : null;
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
            _statusText.Text = "libmpv D3D11 DirectComposition HDR ready — drop or open a video";
        }
        catch (Exception ex)
        {
            _statusText.Text = $"libmpv not loaded: {ex.Message}";
        }
    }

    private void PlayPath(string path)
    {
        EnsureMpvInitialized();
        if (!_mpvReady) return;

        _mpv.OpenFile(path);
        _emptyOverlay.Visibility = Visibility.Collapsed;
        _hdrBadgeText.Text = _mpv.DescribeHdrOutput();
        _hudBadge.Visibility = Visibility.Visible;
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
