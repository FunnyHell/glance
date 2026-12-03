# UI smoke-test helper for Windows: drives a running Glance window and takes screenshots.
#   powershell -File tools/winui.ps1 <action> [arg1] [arg2]
# Actions: state | screen <png> | click <x> <y> | dblclick <x> <y> | move <x> <y> | wheel <delta> | key <SendKeys> | maximize
# Coordinates are client-area pixels. `screen` captures the screen area of the window, so the
# window must be in the foreground (see `state`).
param([string]$action, [string]$arg1 = "", [string]$arg2 = "", [string]$title = "Glance")
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public class U {
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
 [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
 [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 public struct RECT { public int L, T, R, B; } public struct POINT { public int X, Y; } }
"@
[U]::SetProcessDPIAware() | Out-Null
$p = Get-Process glance -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -like "*$title*" } | Select-Object -First 1
if (-not $p) { "no window"; exit 1 }
$h = $p.MainWindowHandle
function ClientPt($x, $y) { $pt = New-Object U+POINT; $pt.X = [int]$x; $pt.Y = [int]$y; [U]::ClientToScreen($h, [ref]$pt) | Out-Null; $pt }
switch ($action) {
 "state" { "foreground=" + ([U]::GetForegroundWindow() -eq $h) + " title=" + $p.MainWindowTitle }
 "screen" {
   $r = New-Object U+RECT; [U]::GetWindowRect($h, [ref]$r) | Out-Null
   $bmp = New-Object System.Drawing.Bitmap ($r.R-$r.L), ($r.B-$r.T); $g = [System.Drawing.Graphics]::FromImage($bmp)
   $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size); $bmp.Save($arg1); "saved" }
 "click" {
   $pt = ClientPt $arg1 $arg2; [U]::SetForegroundWindow($h) | Out-Null; Start-Sleep -Milliseconds 120
   [U]::SetCursorPos($pt.X, $pt.Y) | Out-Null; Start-Sleep -Milliseconds 100
   [U]::mouse_event(2,0,0,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 50; [U]::mouse_event(4,0,0,0,[IntPtr]::Zero); "clicked" }
 "dblclick" {
   $pt = ClientPt $arg1 $arg2; [U]::SetForegroundWindow($h) | Out-Null; Start-Sleep -Milliseconds 120
   [U]::SetCursorPos($pt.X, $pt.Y) | Out-Null; Start-Sleep -Milliseconds 100
   foreach ($i in 1, 2) { [U]::mouse_event(2,0,0,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 30; [U]::mouse_event(4,0,0,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 60 }; "dblclicked" }
 "move" { $pt = ClientPt $arg1 $arg2; [U]::SetCursorPos($pt.X, $pt.Y) | Out-Null; "moved" }
 "wheel" { [U]::mouse_event(0x0800,0,0,[uint32]([int]$arg1 -band 0xFFFFFFFF),[IntPtr]::Zero); "wheeled" }
 "maximize" { [U]::ShowWindow($h, 3) | Out-Null; "maximized" }
 "key" { [U]::SetForegroundWindow($h) | Out-Null; Start-Sleep -Milliseconds 150
   Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait($arg1); "keyed" }
}
