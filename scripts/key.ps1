param([string]$Keys = "", [int]$HoldMs = 80)
# 向 rustfc 窗口发送键盘事件（WM_KEYDOWN / WM_KEYUP，带正确扫描码）。Keys 例：0x0D,0x26
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class KeySender {
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint mapType);
}
"@
$proc = Get-Process -Name rustfc -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $proc) { Write-Output "no rustfc window"; exit 1 }
$h = $proc.MainWindowHandle
$list = $Keys -split ","
foreach ($k in $list) {
  $vk = [Convert]::ToInt32($k, 16)
  $sc = [KeySender]::MapVirtualKey([uint32]$vk, 0)
  $down = [IntPtr](1 -bor ($sc -shl 16))
  $up = [IntPtr]((1 -bor ($sc -shl 16)) -bor 0xC0000000)
  [KeySender]::PostMessage($h, 0x100, [IntPtr]$vk, $down) | Out-Null
  Start-Sleep -Milliseconds $HoldMs
  [KeySender]::PostMessage($h, 0x101, [IntPtr]$vk, $up) | Out-Null
  Start-Sleep -Milliseconds 60
}
Write-Output "sent $($list.Count) keys"