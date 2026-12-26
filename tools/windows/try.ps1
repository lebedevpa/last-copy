# Walks the real window by keyboard: pick both places, check, collect, show the folder. Made-up files only.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$w = New-Object -ComObject WScript.Shell
$out = "$pwd\shots"; $lab = 'C:\lab'; New-Item -ItemType Directory -Force $out,"$lab\old\photo","$lab\old\docs","$lab\new\other","$lab\out" | Out-Null
$rnd = New-Object Random 7
1..6 | ForEach-Object { $b = New-Object byte[] 200000; $rnd.NextBytes($b); [IO.File]::WriteAllBytes("$lab\old\photo\p$_.bin", $b) }
$yo = [string][char]0x451 + 'zh.txt'; [IO.File]::WriteAllText("$lab\old\docs\$yo", 'note'); [IO.File]::WriteAllText("$lab\old\docs\only here.txt", 'only')
2..4 | ForEach-Object { Copy-Item "$lab\old\photo\p$_.bin" "$lab\new\other\" }; Copy-Item "$lab\old\photo\p1.bin" "$lab\new\another name.bin"
function Shot($n) { $r=[Windows.Forms.Screen]::PrimaryScreen.Bounds; $b=New-Object Drawing.Bitmap $r.Width,$r.Height; [Drawing.Graphics]::FromImage($b).CopyFromScreen(0,0,0,0,$b.Size); $b.Save("$out\$n.png") }
function Keys([string[]]$k) { foreach ($x in $k) { [Windows.Forms.SendKeys]::SendWait($x); Start-Sleep -Milliseconds 350 } }
function Pick($path,$n) { Start-Sleep 3; Keys $path; Shot "dialog-$n"; Keys '{ENTER}'; Start-Sleep 2; Keys '{ENTER}'; Start-Sleep 2 }
# The installed program is what people get, so the walk goes through the installer.
$setup = Get-ChildItem target\release\bundle\nsis\*-setup.exe | Select-Object -First 1
$i = Start-Process $setup.FullName '/S' -PassThru -Wait; "installer exit $($i.ExitCode)"
$entry = Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq 'Last Copy'
if (-not $entry) { throw 'not in the list of installed programs' }
$dir = "$($entry.InstallLocation)".Trim('"'); "installed in $dir, version $($entry.DisplayVersion)"
foreach ($f in 'LICENSE.txt','THIRD-PARTY-LICENSES.txt') { if (-not (Test-Path "$dir\$f")) { throw "missing $f" } }
$exe = Get-ChildItem "$dir\*.exe" | Where-Object Name -ne 'uninstall.exe' | Select-Object -First 1
$p = Start-Process $exe.FullName -PassThru; Start-Sleep 10; [void]$w.AppActivate($p.Id); Start-Sleep 1; Shot '0-start'
Keys '{TAB}','{TAB}','{ENTER}'; Pick "$lab\old" 'old'; Shot '1-old'
Keys '{TAB}','{ENTER}'; Pick "$lab\new" 'new'; Shot '2-new'
Keys '{TAB}','{ENTER}'; Start-Sleep 8; Shot '3-answer'
Keys '{TAB}','{TAB}','{TAB}','{TAB}','{TAB}'; Shot '4-collect-focus'; Keys '{ENTER}'; Pick "$lab\out" 'out'; Start-Sleep 10; Shot '5-collected'
"alive: $(-not $p.HasExited)"
$got = @(Get-ChildItem "$lab\out" -Recurse -File); $got | ForEach-Object { $_.FullName }
$bad = 0; foreach ($f in $got) { $src = Get-ChildItem "$lab\old" -Recurse -File | Where-Object Name -eq $f.Name; if (-not $src -or (Get-FileHash $src.FullName).Hash -ne (Get-FileHash $f.FullName).Hash) { $bad++ } }
"collected $($got.Count), different $bad, old still has $(@(Get-ChildItem "$lab\old" -Recurse -File).Count)"
# WebView2 can restore focus to Show itself or leave it before the buttons.
# Walk only as far as Show. A fixed second Tab previously activated Back.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
function Test-ShowFolderFocus {
    $focus = [System.Windows.Automation.AutomationElement]::FocusedElement
    if ($null -eq $focus) { return $false }
    $control = $focus.Current
    return $control.AutomationId -eq 'show' -or $control.Name -eq 'Show the folder'
}

function Test-ExplorerFolder($shell, [string]$expected) {
    foreach ($window in $shell.Windows()) {
        try {
            if (-not $window.Visible -or -not $window.HWND) { continue }
            if ([IO.Path]::GetFileName($window.FullName) -ine 'explorer.exe') { continue }
            # The native path preserves spaces and Unicode, unlike LocationURL.
            $path = [string]$window.Document.Folder.Self.Path
            if ($path.TrimEnd('\') -ieq $expected.TrimEnd('\')) { return $true }
        } catch {
            # A shell window can disappear or still be loading while enumerated.
            continue
        }
    }
    return $false
}

try {
    if ($got.Count -ne 4 -or $bad) { throw 'Unexpected collected files.' }
    $folders = @(Get-ChildItem -LiteralPath "$lab\out" -Directory)
    if ($folders.Count -ne 1) { throw 'Expected one collection folder.' }
    $expected = $folders[0].FullName
    $shell = New-Object -ComObject Shell.Application
    if (Test-ExplorerFolder $shell $expected) { throw 'Target already open before Show the folder.' }

    $tabs = 0
    while ($tabs -lt 4 -and -not (Test-ShowFolderFocus)) {
        Keys '{TAB}'
        $tabs++
    }
    Shot '5-show-focus'
    if (-not (Test-ShowFolderFocus)) { throw 'Show the folder did not receive focus.' }
    "Show the folder focused after $tabs Tab(s)"
    Keys '{ENTER}'

    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 300
        $opened = Test-ExplorerFolder $shell $expected
    } until ($opened -or $timer.Elapsed.TotalSeconds -ge 15)
    Shot '6-show-folder'
    if (-not $opened) { throw "Explorer did not open the collected folder: $expected" }
    "Explorer opened: $expected"
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id }
}

$u = Start-Process "$dir\uninstall.exe" '/S' -PassThru -Wait; Start-Sleep 5
$left = Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* | Where-Object DisplayName -eq 'Last Copy'
if ($left -or (Test-Path $exe.FullName)) { throw 'the program is still there after uninstalling' }
$kept = (Get-ChildItem $expected -Recurse -File).Count
if ($kept -ne 4) { throw "collected files after uninstalling: $kept" }
"uninstalled, the 4 collected files stay"
