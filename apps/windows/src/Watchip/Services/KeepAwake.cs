using System.Runtime.InteropServices;

namespace Watchip;

/// <summary>Keeps the screen on while a video plays (Windows would dim it and sleep).</summary>
public static partial class KeepAwake
{
    const uint Continuous = 0x80000000;
    const uint SystemRequired = 0x00000001;
    const uint DisplayRequired = 0x00000002;

    [LibraryImport("kernel32.dll")]
    private static partial uint SetThreadExecutionState(uint flags);

    public static void Set(bool on) =>
        SetThreadExecutionState(on ? Continuous | SystemRequired | DisplayRequired : Continuous);
}
