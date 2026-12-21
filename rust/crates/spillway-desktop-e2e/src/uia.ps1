# CHG-20261201-02 T13:GUI 測試第 4 層的 UI Automation 驅動(.NET UIAutomationClient,Windows 內建)。
# 由 spillway-desktop-e2e 寫到暫存檔後以 powershell -File 執行;輸出一律 UTF-8 JSON(一行),失敗時結束碼非 0。
#   walk <視窗標題>                → {"role","name","children":[...]}(控制檢視樹,深度 ≤ 14)
#   invoke <視窗標題> <名稱>       → {"ok":true,"via":"invoke|click"}(依 Name 找按鈕,同名取最左邊的;有 InvokePattern 用它,否則點中心)
#   shot <視窗標題> <png 路徑>     → {"ok":true,"w":..,"h":..}(視窗截圖,PrintWindow:不含蓋在上面的其他視窗)
#   close <視窗標題>               → {"ok":true}(WindowPattern.Close)
#   press <視窗標題> <按鈕名稱>    → {"ok":true}(訊息框的按鈕:InvokePattern,或對按鈕 HWND 送 WM_COMMAND;不移動滑鼠)
# invoke 與 press 需要退回滑鼠點擊時,只在目標視窗在最前面且該點沒被蓋住時點,否則失敗,不會點到別的程式
#   menu <視窗標題> <項目文字>     → {"ok":true}(視窗功能表的項目:不在 UIA 控制檢視內,改讀 HMENU;停用或找不到時失敗)
#   endsession <視窗標題>          → {"ok":true,"agreed":true}(對該行程的登出監看視窗送與登出相同的訊息;不會登出使用者)
param([string]$Action, [string]$Title, [string]$Arg)
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class M {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] static extern IntPtr GetMenu(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetSubMenu(IntPtr m, int i);
  [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr m, int i);
  [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr m, uint i, uint f);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuStringW(IntPtr m, uint i, System.Text.StringBuilder s, int n, uint f);
  [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr after, string cls, string name);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] struct PT { public int X; public int Y; }
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(PT p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
  // 對話框的按鈕(有自己的 HWND):送 WM_COMMAND 給對話框,不移動滑鼠、不需要在最前面(CHG-20261218-02)
  public static string Command(IntPtr dialog, IntPtr button) {
    int id = GetDlgCtrlID(button);
    if (id == 0) return "no control id";
    return PostMessageW(dialog, 0x111, (IntPtr)id, button) ? "ok" : "post failed";
  }
  // 只有目標視窗在最前面、而且該點確實落在目標視窗上才點擊;否則不點(CHG-20261218-02:不能點到別的程式)
  public static string Click(IntPtr h, int x, int y) {
    SetForegroundWindow(h);
    System.Threading.Thread.Sleep(200);
    if (GetForegroundWindow() != h) return "target window is not in front";
    PT p; p.X = x; p.Y = y;
    if (GetAncestor(WindowFromPoint(p), 2) != h) return "point is covered by another window";
    SetCursorPos(x, y);
    mouse_event(2, 0, 0, 0, UIntPtr.Zero); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
    return "ok";
  }
  const uint BYPOS = 0x400;
  static string Pick(IntPtr h, IntPtr m, string name) {
    for (int i = 0; i < GetMenuItemCount(m); i++) {
      IntPtr sub = GetSubMenu(m, i);
      if (sub != IntPtr.Zero) { string r = Pick(h, sub, name); if (r != "missing") return r; continue; }
      var s = new System.Text.StringBuilder(256);
      GetMenuStringW(m, (uint)i, s, 256, BYPOS);
      if (s.ToString().Split('\t')[0] != name) continue;
      if ((GetMenuState(m, (uint)i, BYPOS) & 3) != 0) return "disabled";
      return PostMessageW(h, 0x111, (IntPtr)(long)GetMenuItemID(m, i), IntPtr.Zero) ? "ok" : "post failed";
    }
    return "missing";
  }
  public static string Menu(IntPtr h, string name) {
    IntPtr m = GetMenu(h);
    return m == IntPtr.Zero ? "window has no menu" : Pick(h, m, name);
  }
  public static IntPtr Watcher(IntPtr main) {
    uint want, pid; GetWindowThreadProcessId(main, out want);
    IntPtr h = IntPtr.Zero;
    while ((h = FindWindowExW(IntPtr.Zero, h, "SpillwaySessionEnd", null)) != IntPtr.Zero) {
      GetWindowThreadProcessId(h, out pid);
      if (pid == want) return h;
    }
    return IntPtr.Zero;
  }
}
"@
$AE = [System.Windows.Automation.AutomationElement]
$Scope = [System.Windows.Automation.TreeScope]

function Find-Window([string]$t) {
  $cond = New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $t)
  for ($i = 0; $i -lt 40; $i++) {
    $w = $AE::RootElement.FindFirst($Scope::Children, $cond)
    if ($w) { return $w }
    Start-Sleep -Milliseconds 250
  }
  throw "window not found: $t"
}

function Node($el, [int]$depth) {
  $c = $el.Current
  $kids = @()
  if ($depth -lt 14) {
    $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
    $ch = $walker.GetFirstChild($el)
    while ($ch) { $kids += ,(Node $ch ($depth + 1)); $ch = $walker.GetNextSibling($ch) }
  }
  [ordered]@{ role = $c.ControlType.ProgrammaticName.Replace("ControlType.", ""); name = $c.Name; children = $kids }
}

function Out-Json($o) { [Console]::Out.WriteLine(($o | ConvertTo-Json -Depth 40 -Compress)) }

$win = Find-Window $Title
switch ($Action) {
  "walk" { Out-Json (Node $win 0) }
  "invoke" {
    # 同名的元件可能不只一個(頁面標題、表頭與導覽按鈕):先找按鈕並取最左邊的(側欄在內容左邊),沒有才退回任何類型
    $byName = New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $Arg)
    $isButton = New-Object System.Windows.Automation.PropertyCondition($AE::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)
    $buttonCond = New-Object System.Windows.Automation.AndCondition($byName, $isButton)
    $el = $null
    for ($i = 0; $i -lt 20 -and -not $el; $i++) {
      $el = $win.FindAll($Scope::Descendants, $buttonCond) | Sort-Object { $_.Current.BoundingRectangle.X } | Select-Object -First 1
      if (-not $el) { $el = $win.FindFirst($Scope::Descendants, $byName) }
      if (-not $el) { Start-Sleep -Milliseconds 250 }
    }
    if (-not $el) { throw "element not found: $Arg" }
    $p = $null
    if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) {
      $p.Invoke(); Out-Json @{ ok = $true; via = "invoke" }
    } else {
      $r = $el.Current.BoundingRectangle
      $c = [M]::Click([IntPtr]$win.Current.NativeWindowHandle, [int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
      if ($c -ne "ok") { throw "not clicked ${Arg}: $c" }
      Out-Json @{ ok = $true; via = "click" }
    }
  }
  "shot" {
    [M]::SetForegroundWindow([IntPtr]$win.Current.NativeWindowHandle) | Out-Null
    Start-Sleep -Milliseconds 300
    $r = $win.Current.BoundingRectangle
    $bmp = New-Object System.Drawing.Bitmap ([int]$r.Width), ([int]$r.Height)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    # 只畫這個視窗自己的內容(PW_RENDERFULLCONTENT):蓋在上面的其他程式視窗不會被截進來(CHG-20261218-01)
    $hdc = $g.GetHdc()
    $ok = [M]::PrintWindow([IntPtr]$win.Current.NativeWindowHandle, $hdc, 2)
    $g.ReleaseHdc($hdc)
    if (-not $ok) { $g.Dispose(); $bmp.Dispose(); throw "PrintWindow failed" }
    $bmp.Save($Arg, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Out-Json @{ ok = $true; w = [int]$r.Width; h = [int]$r.Height }
  }
  "close" {
    $p = $win.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern)
    $p.Close(); Out-Json @{ ok = $true }
  }
  "press" {
    $cond = New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $Arg)
    $b = $win.FindFirst($Scope::Descendants, $cond)
    if (-not $b) { throw "button not found: $Arg" }
    $p = $null
    if ($b.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) {
      $p.Invoke(); Out-Json @{ ok = $true; via = "invoke" }
    } else {
      # 訊息框的按鈕在 UIA 可能只是 Pane(沒有 InvokePattern):有自己的 HWND 就送 WM_COMMAND,
      # 否則只在不會點到別的視窗時點中心
      $bh = [IntPtr]$b.Current.NativeWindowHandle
      $dh = [IntPtr]$win.Current.NativeWindowHandle
      if ($bh -ne [IntPtr]::Zero) {
        $c = [M]::Command($dh, $bh)
        if ($c -ne "ok") { throw "not pressed ${Arg}: $c" }
        Out-Json @{ ok = $true; via = "command" }
      } else {
        $r = $b.Current.BoundingRectangle
        $c = [M]::Click($dh, [int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
        if ($c -ne "ok") { throw "not clicked ${Arg}: $c" }
        Out-Json @{ ok = $true; via = "click" }
      }
    }
  }
  "menu" {
    $r = [M]::Menu([IntPtr]$win.Current.NativeWindowHandle, $Arg)
    if ($r -ne "ok") { throw "menu item ${Arg}: $r" }
    Out-Json @{ ok = $true }
  }
  "endsession" {
    $h = [M]::Watcher([IntPtr]$win.Current.NativeWindowHandle)
    if ($h -eq [IntPtr]::Zero) { throw "session-end window not found" }
    $agreed = [M]::SendMessageW($h, 0x11, [IntPtr]::Zero, [IntPtr]::Zero) -ne [IntPtr]::Zero
    [M]::SendMessageW($h, 0x16, [IntPtr]1, [IntPtr]::Zero) | Out-Null
    Out-Json @{ ok = $true; agreed = $agreed }
  }
  default { throw "unknown action: $Action" }
}
