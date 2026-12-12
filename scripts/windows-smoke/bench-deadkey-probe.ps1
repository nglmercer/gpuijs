param(
  [Parameter(Mandatory=$true)][long]$Hwnd,
  [Parameter(Mandatory=$true)][uint32]$DeadChar,
  [Parameter(Mandatory=$true)][uint32]$ComposedChar
)

$source = @'
using System;
using System.Runtime.InteropServices;
public static class DeadKeyPost {
  [DllImport("user32.dll", SetLastError=true)]
  public static extern bool PostMessageW(IntPtr hWnd, uint Msg, UIntPtr wParam, IntPtr lParam);

  public static string Post(long hwndValue, uint deadChar, uint composedChar) {
    IntPtr hwnd = new IntPtr(hwndValue);
    bool dead = PostMessageW(hwnd, 0x0103, new UIntPtr(deadChar), IntPtr.Zero);
    bool composed = PostMessageW(hwnd, 0x0102, new UIntPtr(composedChar), IntPtr.Zero);
    return string.Format("{{\"dead\":{0},\"composed\":{1}}}",
      dead ? "true" : "false", composed ? "true" : "false");
  }
}
'@

Add-Type -TypeDefinition $source
[DeadKeyPost]::Post($Hwnd, $DeadChar, $ComposedChar)
