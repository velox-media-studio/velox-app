using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using WinRT;

namespace Velox.Windows.Player;

/// <summary>
/// Hosts a DirectComposition IDXGISwapChain produced by libmpv
/// (<c>--vo=gpu-next --gpu-context=d3d11 --d3d11-output-mode=composition</c>)
/// inside a WinUI 3 <see cref="SwapChainPanel"/> so 10-bit PQ HDR video renders
/// beneath translucent SDR XAML controls without airspace conflicts.
/// </summary>
public sealed class MpvSwapChainHost : IDisposable
{
    private readonly SwapChainPanel _panel;
    private bool _disposed;

    public event Action<int, int>? CompositionSizeChanged;

    public MpvSwapChainHost(SwapChainPanel panel)
    {
        _panel = panel;
        _panel.SizeChanged += OnPanelSizeChanged;
        _panel.CompositionScaleChanged += OnCompositionScaleChanged;
    }

    /// <summary>
    /// Attaches the <c>IDXGISwapChain*</c> returned by mpv's
    /// <c>display-swapchain</c> property (or <see cref="IntPtr.Zero"/> to detach).
    /// Must be called on the UI thread.
    /// </summary>
    public void SetSwapChain(IntPtr dxgiSwapChainPtr)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);

        var nativePanel = _panel.As<ISwapChainPanelNative>();
        int hr = nativePanel.SetSwapChain(dxgiSwapChainPtr);
        Marshal.ThrowExceptionForHR(hr);
    }

    public (int WidthPx, int HeightPx) CurrentPhysicalSize()
    {
        int width = Math.Max(1, (int)Math.Round(_panel.ActualWidth * _panel.CompositionScaleX));
        int height = Math.Max(1, (int)Math.Round(_panel.ActualHeight * _panel.CompositionScaleY));
        return (width, height);
    }

    private void OnPanelSizeChanged(object sender, SizeChangedEventArgs e) => NotifyPhysicalSize();

    private void OnCompositionScaleChanged(SwapChainPanel sender, object args) => NotifyPhysicalSize();

    private void NotifyPhysicalSize()
    {
        if (_disposed)
        {
            return;
        }

        var (w, h) = CurrentPhysicalSize();
        CompositionSizeChanged?.Invoke(w, h);
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _panel.SizeChanged -= OnPanelSizeChanged;
        _panel.CompositionScaleChanged -= OnCompositionScaleChanged;
    }

    [ComImport]
    [Guid("63aad0b8-7c24-40ff-85a8-640d944cc325")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ISwapChainPanelNative
    {
        [PreserveSig]
        int SetSwapChain(IntPtr swapChain);
    }
}
