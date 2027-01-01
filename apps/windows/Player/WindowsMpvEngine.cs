using System.Runtime.InteropServices;
using System.Text;

namespace Velox.Windows.Player;

/// <summary>
/// Direct C-ABI P/Invoke wrapper over <c>libmpv-2.dll</c> configured for
/// Windows D3D11 DirectComposition HDR10 / HLG / Dolby Vision RPU output
/// (<c>--vo=gpu-next --gpu-context=d3d11 --d3d11-output-mode=composition</c>).
///
/// Matches the option set in <c>crates/velox-player/src/config.rs</c>
/// (<c>PlayerPlatform::Windows</c>) and can be swapped directly for UniFFI C#
/// <c>FfiPlayerSession.NewNative</c> bindings once generated.
/// </summary>
public sealed class WindowsMpvEngine : IDisposable
{
    private const int MpvFormatString = 1;
    private const int MpvFormatInt64 = 4;

    private IntPtr _handle;
    private readonly object _lock = new();
    private bool _disposed;

    public bool IsInitialized => _handle != IntPtr.Zero;

    /// <summary>
    /// Creates and initializes <c>libmpv</c> in DirectComposition mode, returning
    /// the <c>IDXGISwapChain*</c> pointer from mpv's <c>display-swapchain</c>
    /// property ready to attach to WinUI 3 <c>SwapChainPanel</c>.
    /// </summary>
    public IntPtr InitializeComposition(int initialWidthPx, int initialHeightPx, bool enableHdrPassthrough = true)
    {
        lock (_lock)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_handle != IntPtr.Zero)
            {
                return GetDisplaySwapChainLocked();
            }

            IntPtr handle = Native.mpv_create();
            if (handle == IntPtr.Zero)
            {
                throw new InvalidOperationException("mpv_create() returned null. Ensure libmpv-2.dll is next to Velox.exe.");
            }

            try
            {
                // Core embedded defaults (matching velox-player PlayerPlatform::Windows).
                SetOptionRequired(handle, "config", "no");
                SetOptionRequired(handle, "terminal", "no");
                SetOptionRequired(handle, "idle", "yes");
                SetOptionRequired(handle, "force-window", "yes");
                SetOptionRequired(handle, "input-default-bindings", "no");
                SetOptionRequired(handle, "input-vo-keyboard", "no");
                SetOptionRequired(handle, "background-color", "#000000");
                SetOptionRequired(handle, "keepaspect", "yes");
                SetOptionRequired(handle, "keep-open", "yes");
                SetOptionRequired(handle, "keep-open-pause", "no");

                // D3D11 DirectComposition + libplacebo gpu-next for true 10-bit PQ
                // HDR10 / HLG output and Dolby Vision Profile 5 / 8 RPU reshaping.
                SetOptionRequired(handle, "vo", "gpu-next");
                SetOptionRequired(handle, "gpu-api", "d3d11");
                SetOptionRequired(handle, "gpu-context", "d3d11");
                SetOptionRequired(handle, "d3d11-output-mode", "composition");
                SetOptionRequired(handle, "d3d11-output-csp", "auto");
                SetOptionRequired(handle, "hwdec", "d3d11va");
                SetOptionRequired(handle, "ao", "wasapi");
                SetOptionRequired(handle, "sub-font", "Microsoft YaHei UI");

                // HDR & Dolby Vision signaling.
                string hdrFlag = enableHdrPassthrough ? "yes" : "no";
                SetOptionRequired(handle, "target-colorspace-hint", hdrFlag);
                TrySetOption(handle, "target-colorspace-hint-mode", "target");
                SetOptionRequired(handle, "hdr-compute-peak", "yes");
                SetOptionRequired(handle, "tone-mapping", "auto");
                SetOptionRequired(handle, "video-sync", "audio");

                int w = Math.Max(1, initialWidthPx);
                int h = Math.Max(1, initialHeightPx);
                SetOptionRequired(handle, "d3d11-composition-size", $"{w}x{h}");

                int initRc = Native.mpv_initialize(handle);
                if (initRc < 0)
                {
                    throw new InvalidOperationException($"mpv_initialize failed: {ErrorString(initRc)}");
                }

                _handle = handle;
                return GetDisplaySwapChainLocked();
            }
            catch
            {
                Native.mpv_terminate_destroy(handle);
                throw;
            }
        }
    }

    public void UpdateCompositionSize(int widthPx, int heightPx)
    {
        lock (_lock)
        {
            if (_handle == IntPtr.Zero) return;
            int w = Math.Max(1, widthPx);
            int h = Math.Max(1, heightPx);
            Native.mpv_set_property_string(_handle, "d3d11-composition-size", $"{w}x{h}");
        }
    }

    public void SetHdrPassthrough(bool enabled)
    {
        lock (_lock)
        {
            if (_handle == IntPtr.Zero) return;
            Native.mpv_set_property_string(_handle, "target-colorspace-hint", enabled ? "yes" : "no");
        }
    }

    public void OpenFile(string pathOrUrl)
    {
        lock (_lock)
        {
            if (_handle == IntPtr.Zero) return;
            RunCommandLocked("loadfile", pathOrUrl, "replace");
            Native.mpv_set_property_string(_handle, "pause", "no");
        }
    }

    public void TogglePause()
    {
        lock (_lock)
        {
            if (_handle == IntPtr.Zero) return;
            RunCommandLocked("cycle", "pause");
        }
    }

    public void SeekRelative(double seconds)
    {
        lock (_lock)
        {
            if (_handle == IntPtr.Zero) return;
            RunCommandLocked("seek", seconds.ToString(System.Globalization.CultureInfo.InvariantCulture), "relative");
        }
    }

    public string? GetPropertyString(string name)
    {
        lock (_lock)
        {
            if (_handle == IntPtr.Zero) return null;
            IntPtr strPtr = Native.mpv_get_property_string(_handle, name);
            if (strPtr == IntPtr.Zero) return null;
            try
            {
                return Marshal.PtrToStringUTF8(strPtr);
            }
            finally
            {
                Native.mpv_free(strPtr);
            }
        }
    }

    public string DescribeHdrOutput()
    {
        string? gamma = GetPropertyString("video-target-params/gamma");
        string? primaries = GetPropertyString("video-target-params/primaries");
        string? dvProfile = GetPropertyString("video-params/dolby-vision-profile");
        if (!string.IsNullOrEmpty(dvProfile))
        {
            return $"Dolby Vision (P{dvProfile}) -> {gamma ?? "auto"}/{primaries ?? "auto"}";
        }
        if (gamma is "pq" or "hlg")
        {
            return $"HDR ({gamma.ToUpperInvariant()} / {primaries ?? "bt.2020"})";
        }
        return $"SDR ({gamma ?? "unknown"})";
    }

    private IntPtr GetDisplaySwapChainLocked()
    {
        long swapChainPtr = 0;
        int rc = Native.mpv_get_property(_handle, "display-swapchain", MpvFormatInt64, ref swapChainPtr);
        if (rc < 0 || swapChainPtr == 0)
        {
            throw new InvalidOperationException(
                $"Failed to read mpv display-swapchain (requires mpv 0.41+ with d3d11 composition): {ErrorString(rc)}");
        }
        return new IntPtr(swapChainPtr);
    }

    private void RunCommandLocked(params string[] args)
    {
        IntPtr[] ptrs = new IntPtr[args.Length + 1];
        try
        {
            for (int i = 0; i < args.Length; i++)
            {
                byte[] utf8 = Encoding.UTF8.GetBytes(args[i] + "\0");
                ptrs[i] = Marshal.AllocHGlobal(utf8.Length);
                Marshal.Copy(utf8, 0, ptrs[i], utf8.Length);
            }
            ptrs[args.Length] = IntPtr.Zero;
            Native.mpv_command(_handle, ptrs);
        }
        finally
        {
            for (int i = 0; i < args.Length; i++)
            {
                if (ptrs[i] != IntPtr.Zero) Marshal.FreeHGlobal(ptrs[i]);
            }
        }
    }

    private static void SetOptionRequired(IntPtr handle, string name, string value)
    {
        int rc = Native.mpv_set_option_string(handle, name, value);
        if (rc < 0)
        {
            throw new InvalidOperationException($"mpv_set_option_string({name}={value}) failed: {ErrorString(rc)}");
        }
    }

    private static void TrySetOption(IntPtr handle, string name, string value)
    {
        _ = Native.mpv_set_option_string(handle, name, value);
    }

    private static string ErrorString(int code)
    {
        IntPtr ptr = Native.mpv_error_string(code);
        return ptr == IntPtr.Zero ? $"mpv error {code}" : (Marshal.PtrToStringUTF8(ptr) ?? $"mpv error {code}");
    }

    public void Dispose()
    {
        lock (_lock)
        {
            if (_disposed) return;
            _disposed = true;
            if (_handle != IntPtr.Zero)
            {
                IntPtr h = _handle;
                _handle = IntPtr.Zero;
                Native.mpv_terminate_destroy(h);
            }
        }
    }

    private static class Native
    {
        private const string LibMpv = "libmpv-2.dll";

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr mpv_create();

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int mpv_initialize(IntPtr ctx);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void mpv_terminate_destroy(IntPtr ctx);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int mpv_set_option_string(
            IntPtr ctx,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string name,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string data);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int mpv_set_property_string(
            IntPtr ctx,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string name,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string data);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int mpv_get_property(
            IntPtr ctx,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string name,
            int format,
            ref long data);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr mpv_get_property_string(
            IntPtr ctx,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string name);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int mpv_command(IntPtr ctx, IntPtr[] args);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void mpv_free(IntPtr data);

        [DllImport(LibMpv, CallingConvention = CallingConvention.Cdecl)]
        internal static extern IntPtr mpv_error_string(int error);
    }
}
