#Requires -Version 5.1
param(
    [string]$BinDir = (Join-Path $PSScriptRoot '..\..\target\debug'),
    [switch]$ExpectDark,
    # Where to save pictures of some windows, for people to look at.
    [string]$ScreenshotDir = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$BinDir = (Resolve-Path -LiteralPath $BinDir).Path
$python = (Get-Command python.exe -CommandType Application | Select-Object -First 1).Source
$dbScript = Join-Path $PSScriptRoot 'database.py'
Add-Type -Path (Join-Path $PSScriptRoot 'Win32.cs') -ReferencedAssemblies 'Accessibility'
[void][Ui]::SetProcessDPIAware()
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
if ($ScreenshotDir) { [void](New-Item -ItemType Directory -Force -Path $ScreenshotDir) }

function Run-Tool([string]$Exe, [string[]]$Arguments) {
    & $Exe @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path -Leaf $Exe) exited with code $LASTEXITCODE" }
}

function Wait-For([string]$Description, [scriptblock]$Check) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        [Windows.Forms.Application]::DoEvents()
        $value = & $Check
        if ($value) { return $value }
        Start-Sleep -Milliseconds 100
    } while ($watch.Elapsed.TotalSeconds -lt 15)
    throw "Timed out waiting for $Description"
}

function Find-Window([string]$Class, [string]$Title = '') {
    Wait-For "$Class $Title in the test process" {
        if ($app.HasExited) { throw "Test app exited with code $($app.ExitCode)" }
        $window = [Ui]::Find($app.Id, $Class, $Title)
        if ($window -ne [IntPtr]::Zero) { $window }
    }
}

function Find-Control([IntPtr]$Window, [int]$Id) {
    Wait-For "control $Id" {
        $child = [Ui]::GetDlgItem($Window, $Id)
        if ($child -ne [IntPtr]::Zero) { $child }
    }
}

function Find-FileNameEdit([IntPtr]$Dialog) {
    try {
        Wait-For 'the filename field' {
            $field = [Ui]::FileNameEdit($Dialog)
            if ($field -ne [IntPtr]::Zero) { $field }
        }
    }
    catch {
        Write-Host "Visible dialog controls: $([Ui]::ControlTypes($Dialog))"
        throw
    }
}


function Close-Wait([IntPtr]$Window) {
    [void](Wait-For 'the dialog to close' { -not [Ui]::IsWindow($Window) })
}

function Select-Combo([IntPtr]$Window, [int]$Id, [int]$Index) {
    $combo = Find-Control $Window $Id
    if ([Ui]::Send($combo, [Ui]::ComboSelect, $Index, [IntPtr]::Zero).ToInt32() -ne $Index) {
        throw "Combo box $Id has no item $Index"
    }
    # CB_SETCURSEL does not send CBN_SELENDOK to the dialog.
    [Ui]::Post($Window, [Ui]::Command, (9 -shl 16) -bor $Id, $combo)
}

function Submit-FileDialog([IntPtr]$Dialog, [IntPtr]$Edit, [string]$Path) {
    [Ui]::Activate($Dialog)
    [Ui]::TypeFileName($Edit, $Path)
    if ([Ui]::ReadText($Edit) -ne $Path) { throw 'The filename field did not keep the requested path' }
    [Ui]::Post((Find-Control $Dialog 1), [Ui]::Click, 0, [IntPtr]::Zero)
    Close-Wait $Dialog
}

function Save-Export([int]$Command, [string]$Title, [string]$Path) {
    [Ui]::Post($main, [Ui]::Command, $Command, [IntPtr]::Zero)
    $save = Find-Window '#32770' $Title
    Submit-FileDialog $save (Find-FileNameEdit $save) $Path
    try {
        [void](Wait-For "the $(Split-Path -Leaf $Path) export file" { Test-Path -LiteralPath $Path -PathType Leaf })
    }
    catch {
        $files = Get-ChildItem -LiteralPath $scratch -File
        Write-Host "Scratch files: $($files.Name -join ', ')"
        throw
    }
    [void][Ui]::Send($main, 0, 0, [IntPtr]::Zero) # Wait for the export handler to finish.
}

function Save-Screenshot([IntPtr]$Window, [string]$Name) {
    if (-not $ScreenshotDir) { return }
    $size = [Ui]::WindowSize($Window)
    $bitmap = [Drawing.Bitmap]::new($size[0], $size[1])
    try {
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $hdc = $graphics.GetHdc()
        [void][Ui]::PrintWindow($Window, $hdc, 2) # PW_RENDERFULLCONTENT
        $graphics.ReleaseHdc($hdc)
        $graphics.Dispose()
        $bitmap.Save((Join-Path (Resolve-Path -LiteralPath $ScreenshotDir).Path "$Name.png"))
    }
    finally { $bitmap.Dispose() }
}

# Pictures of the whole desktop, notifications included, are for CI's empty desktop only.
function Save-DesktopScreenshot([string]$Name) {
    if (-not $ScreenshotDir -or -not $env:CI) { return }
    $screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = [Drawing.Bitmap]::new($screen.Width, $screen.Height)
    try {
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $graphics.CopyFromScreen($screen.Location, [Drawing.Point]::Empty, $screen.Size)
        $graphics.Dispose()
        $bitmap.Save((Join-Path (Resolve-Path -LiteralPath $ScreenshotDir).Path "$Name.png"))
    }
    finally { $bitmap.Dispose() }
}

# The notification center if it is open: a window of the shell's that takes the focus.
function Get-NotificationCenter {
    $window = [Ui]::GetForegroundWindow()
    if ($window -eq [IntPtr]::Zero) { return }
    $owner = Get-Process -Id ([Ui]::ProcessId($window)) -ErrorAction SilentlyContinue
    if ($owner -and $owner.ProcessName -eq 'ShellExperienceHost') { $window }
}

function Open-NotificationCenter {
    [Ui]::PressKey(0x4E, $true) # Win+N
    for ($i = 0; $i -lt 50; $i++) {
        Start-Sleep -Milliseconds 100
        $window = Get-NotificationCenter
        if ($window) {
            Start-Sleep -Seconds 1 # It slides in.
            return [Windows.Automation.AutomationElement]::FromHandle($window)
        }
    }
    Write-Host 'The notification center did not open'
}

function Close-NotificationCenter([IntPtr]$FocusAfter) {
    # Escape would close the app's window if the center weren't in front.
    for ($i = 0; $i -lt 5 -and (Get-NotificationCenter); $i++) {
        [Ui]::PressKey(0x1B, $false)
        Start-Sleep -Milliseconds 500
    }
    for ($i = 0; $i -lt 20 -and [Ui]::GetForegroundWindow() -ne $FocusAfter; $i++) {
        [Ui]::Activate($FocusAfter)
        Start-Sleep -Milliseconds 100
    }
}

# CI's runners have Do Not Disturb on, which hides notifications. This turns it off there.
# No step needs that to work, so here and in Show-Notification whatever goes wrong is
# printed and nothing more.
function Enable-Notifications([IntPtr]$FocusAfter) {
    if (-not $env:CI) { return }
    try {
        $center = Open-NotificationCenter
        if ($center) {
            $toggles = New-Object Windows.Automation.PropertyCondition(
                [Windows.Automation.AutomationElement]::IsTogglePatternAvailableProperty, $true)
            foreach ($button in $center.FindAll([Windows.Automation.TreeScope]::Descendants, $toggles)) {
                $toggle = $button.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
                Write-Host "Notification center button '$($button.Current.Name)': $($toggle.Current.ToggleState)"
                if ($button.Current.Name -like '*disturb*' -and $toggle.Current.ToggleState -eq 'On') {
                    $toggle.Toggle()
                    Start-Sleep -Seconds 1
                    Write-Host "Do Not Disturb is now $($toggle.Current.ToggleState)"
                }
            }
        }
    }
    catch { Write-Host "Turning Do Not Disturb off failed: $_" }
    Close-NotificationCenter $FocusAfter
}

# Saves a picture of the desktop while the notification should show, and then looks for it
# in the notification center, which keeps it.
function Show-Notification([string]$Title, [string]$Name, [IntPtr]$FocusAfter) {
    if (-not $env:CI) { return }
    try {
        Save-DesktopScreenshot $Name
        $center = Open-NotificationCenter
        if ($center) {
            $all = [Windows.Automation.Condition]::TrueCondition
            $names = $center.FindAll([Windows.Automation.TreeScope]::Descendants, $all) |
                ForEach-Object { $_.Current.Name }
            $matching = @($names | Where-Object { $_ -like "*$Title*" }).Count
            Write-Host "Notification center: $matching of $(@($names).Count) elements name '$Title'"
            Save-DesktopScreenshot "$Name-center"
        }
    }
    catch { Write-Host "Looking for the notification failed: $_" }
    Close-NotificationCenter $FocusAfter
}

# These use the open Statistics window's $stats, $tree, $tabs, $graph and $restore.
function Get-GraphPeriod {
    [Ui]::Send((Find-Control $stats 1044), 0x0147, 0, [IntPtr]::Zero).ToInt32() # CB_GETCURSEL
}

function Get-TreeCount {
    [Ui]::Send($tree, 0x1105, 0, [IntPtr]::Zero).ToInt32() # TVM_GETCOUNT
}

# Checks the days in the Statistics tree, and goes back to Time View.
function Test-GraphRange([string]$Expected, [int]$Monday, [int]$Friday) {
    [Ui]::ClickTab($tabs, 'Statistics')
    [void](Wait-For 'the Statistics tab to show' { [Ui]::IsWindowVisible($tree) })
    [void](Wait-For $Expected {
        [Ui]::VisibleTreeRows($tree, 'UI graph Monday') -eq $Monday -and
        [Ui]::VisibleTreeRows($tree, 'UI graph Friday') -eq $Friday
    })
    [Ui]::ClickTab($tabs, 'Time View')
    [void](Wait-For 'the graph to show' { [Ui]::IsWindowVisible($graph) })
}

# The label beside the graph names the selected bar, or asks for a click without one.
function Wait-NoSelectedBar([string]$After) {
    $label = Find-Control $stats 1037
    [void](Wait-For "no bar to stay selected after $After" {
        [Ui]::ReadText($label) -eq 'Click a bar to set the range'
    })
}

# These use the open Statistics window's $stats and its tag list $tags.
function Get-TagCount {
    [Ui]::Send($tags, 0x1004, 0, [IntPtr]::Zero).ToInt32() # LVM_GETITEMCOUNT
}

function Add-Tag([string]$Name) {
    $count = Get-TagCount
    [Ui]::Post($stats, [Ui]::Command, 1049, [IntPtr]::Zero)
    $question = Find-Window '#32770' 'Add Tag'
    [Ui]::Text((Find-Control $question 1048), $Name)
    [Ui]::Post($question, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $question
    [void](Wait-For 'the added tag' { (Get-TagCount) -eq $count + 1 })
}

# Chooses Remove in the menu of the focused tag, and returns the question.
function Open-RemoveTag {
    [void](Wait-For 'the Statistics window to get focus' {
        [Ui]::Activate($stats)
        [Ui]::GetForegroundWindow() -eq $stats
    })
    [Ui]::Post($stats, 0x007B, $tags.ToInt32(), [IntPtr](-1)) # WM_CONTEXTMENU, from the keyboard
    $menu = Find-Window '#32768'
    [Ui]::Post($menu, 0x0100, 0x4D, [IntPtr]::Zero) # WM_KEYDOWN, M
    Find-Window '#32770' 'ProcrastiTracker'
}

# Presses the button itself, which takes the focus, and expects the given period back.
function Restore-GraphRange([int]$Period) {
    [void](Wait-For 'the Statistics window to get focus' {
        [Ui]::Activate($stats)
        [Ui]::GetForegroundWindow() -eq $stats
    })
    [Ui]::Post($restore, [Ui]::Click, 0, [IntPtr]::Zero)
    [void](Wait-For 'Restore Range to turn itself off' { -not [Ui]::IsWindowEnabled($restore) })
    [void](Wait-For 'the keyboard focus to stay in the window' { [Ui]::HasKeyboardFocus($stats) })
    if ((Get-GraphPeriod) -ne $Period) { throw 'Restore Range did not bring back the period' }
    Wait-NoSelectedBar 'Restore Range'
}

$token = [guid]::NewGuid().ToString('N')
$scratch = Join-Path ([IO.Path]::GetFullPath([IO.Path]::GetTempPath())) "pt-ui-$token"
$class = "PT_UI_$token"
$app = $null
$sample = $null
[void](New-Item -ItemType Directory -Path $scratch)
try {
    $dataDir = (New-Item -ItemType Directory -Path (Join-Path $scratch 'app')).FullName
    $db = Join-Path $dataDir 'db.sqlite'
    $gen = Join-Path $BinDir 'pt-gen.exe'
    $dbTool = Join-Path $BinDir 'pt-db.exe'
    $basePt = Join-Path $scratch 'base.PT'
    $mergePt = Join-Path $scratch 'merge.PT'
    $legacyReference = Join-Path $scratch 'legacy-reference.sqlite'
    $sqliteFixturePt = Join-Path $scratch 'sqlite-fixture.PT'
    $mergeSqlite = Join-Path $scratch 'merge.sqlite'
    Run-Tool $gen @('generate', '--preset', 'tiny', '--days', '1', '--end', '2020-01-02', '--out', $basePt) | Out-Null
    Run-Tool $gen @('generate', '--preset', 'tiny', '--days', '1', '--end', '2020-02-03', '--out', $mergePt) | Out-Null
    Run-Tool $dbTool @('import', $basePt, $db) | Out-Null
    Run-Tool $gen @('generate', '--preset', 'tiny', '--days', '1', '--end', '2020-03-02', '--out', $sqliteFixturePt) | Out-Null
    Run-Tool $dbTool @('import', $mergePt, $legacyReference) | Out-Null
    Run-Tool $dbTool @('import', $sqliteFixturePt, $mergeSqlite) | Out-Null
    Run-Tool $python @($dbScript, 'seed', $db)

    $start = [Diagnostics.ProcessStartInfo]::new((Join-Path $BinDir 'procrastitracker.exe'))
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $scratch
    $start.EnvironmentVariables['PT_DATA_DIR'] = $dataDir
    $start.EnvironmentVariables['PT_WINDOW_CLASS'] = $class
    $app = [Diagnostics.Process]::Start($start)
    $main = Find-Window $class

    Write-Host 'Tracker saves the synthetic foreground window'
    $sample = [Windows.Forms.Form]::new()
    $sample.Text = "PT UI sample $token"
    $sample.Show()
    $processName = (Get-Process -Id $PID).ProcessName.ToLowerInvariant()
    $samplePath = "$processName - $($sample.Text)"
    [void](Wait-For 'the synthetic window to get focus' {
        [Ui]::Activate($sample.Handle)
        [Ui]::GetForegroundWindow() -eq $sample.Handle
    })
    [void](Wait-For 'the foreground sample to be saved' {
        [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
        [int](Run-Tool $python @($dbScript, 'sample', $db, $samplePath)) -gt 0
    })
    $sample.Dispose()
    $sample = $null

    Write-Host 'Tracking Rules rewrite a title and exclude another'
    [Ui]::Post($main, [Ui]::Command, 0x5452, [IntPtr]::Zero) # TR
    $editor = Find-Window '#32770' 'Tracking Rules'
    [Ui]::Post($editor, [Ui]::Command, 1061, [IntPtr]::Zero)
    $rule = Find-Window '#32770' 'Edit Tracking Rule'
    [Ui]::Text((Find-Control $rule 1067), '^PT UI rewrite .*$')
    [Ui]::Text((Find-Control $rule 1068), "PT UI grouped $token")
    [Ui]::Post($rule, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $rule
    [Ui]::Post($editor, [Ui]::Command, 1061, [IntPtr]::Zero)
    $rule = Find-Window '#32770' 'Edit Tracking Rule'
    Select-Combo $rule 1066 2
    [Ui]::Text((Find-Control $rule 1067), '^PT UI exclude .*$')
    [Ui]::Post($rule, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $rule
    [Ui]::Post($editor, [Ui]::Command, 1061, [IntPtr]::Zero)
    $rule = Find-Window '#32770' 'Edit Tracking Rule'
    Select-Combo $rule 1066 4
    Select-Combo $rule 1073 1
    [Ui]::Text((Find-Control $rule 1067), '^PT UI (sample|grouped) ')
    # A dialog closed under another one only hides, but its rule has to be in the list
    # already, and the list has to work already.
    [Ui]::Post($main, [Ui]::Command, 0x4142, [IntPtr]::Zero) # AB
    $about = Find-Window '#32770' 'About'
    [Ui]::Post($rule, [Ui]::Command, 1, [IntPtr]::Zero)
    $ruleList = Find-Control $editor 1060
    [void](Wait-For 'the third rule to join the list' {
        [Ui]::Send($ruleList, 0x018B, 0, [IntPtr]::Zero).ToInt32() -eq 3 # LB_GETCOUNT
    })
    [void](Wait-For 'Edit Tracking Rule to hide' { -not [Ui]::IsWindowVisible($rule) })
    [Ui]::Post($editor, [Ui]::Command, 1, [IntPtr]::Zero)
    [void](Wait-For 'Tracking Rules to hide' { -not [Ui]::IsWindowVisible($editor) })
    $sample = [Windows.Forms.Form]::new()
    $sample.Text = "PT UI rewrite $token"
    $sample.Show()
    [void](Wait-For 'the rewritten foreground sample' {
        [Ui]::Activate($sample.Handle)
        [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
        [int](Run-Tool $python @($dbScript, 'sample', $db, "$processName - PT UI grouped $token")) -gt 0
    })
    $sample.Text = "PT UI exclude $token"
    $until = (Get-Date).AddSeconds(3)
    while ((Get-Date) -lt $until) {
        [Ui]::Activate($sample.Handle)
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 100
    }
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    Run-Tool $python @($dbScript, 'rules', $db, $processName, $token)
    [Ui]::Post($about, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $about
    Close-Wait $rule
    Close-Wait $editor
    $sample.Dispose()
    $sample = $null

    Write-Host 'Away dialog records accepted time and discards declined time'
    [Ui]::Post($main, [Ui]::Away, 0, [IntPtr]4900)
    $away = Find-Window '#32770' 'ProcrastiTracker away time'
    [Ui]::Post($away, [Ui]::Command, 1007, (Find-Control $away 1007))
    Close-Wait $away
    [Ui]::Post($main, [Ui]::Away, 0, [IntPtr]5100)
    $away = Find-Window '#32770' 'ProcrastiTracker away time'
    [Ui]::Post($away, [Ui]::Command, 1011, (Find-Control $away 1011))
    Close-Wait $away
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    Run-Tool $python @($dbScript, 'away', $db)

    Write-Host 'Statistics tabs and filters update the accessible view'
    [Ui]::Post($main, [Ui]::Command, 0x5354, [IntPtr]::Zero) # ST
    $stats = Find-Window '#32770' 'Statistics View'
    $tree = Find-Control $stats 1000
    $tabs = Find-Control $stats 1042
    $period = Find-Control $stats 1043
    if ($ExpectDark) {
        $tags = Find-Control $stats 1036
        # TVM_GETBKCOLOR and LVM_GETBKCOLOR return the controls' actual COLORREF.
        foreach ($view in @($tree, $period)) {
            if ([Ui]::Send($view, 0x111F, 0, [IntPtr]::Zero).ToInt32() -ne 0x292929) {
                throw 'The tree did not use the dark theme background'
            }
        }
        if ([Ui]::Send($tags, 0x1000, 0, [IntPtr]::Zero).ToInt32() -ne 0x292929) {
            throw 'The tag list did not use the dark theme background'
        }
    }
    # Windows PowerShell 5.1 reads BOM-less scripts using the current code page.
    $search = -join ([char[]](0x0441, 0x0435, 0x0431, 0x0435)) # Lowercase Cyrillic.
    $visible = "UI fixture $($search.ToUpperInvariant())"
    $filtered = 'UI fixture filtered'
    [void](Wait-For 'both fixture rows' {
        [Ui]::VisibleTreeRows($tree, $visible) -eq 1 -and [Ui]::VisibleTreeRows($tree, $filtered) -eq 1
    })
    [Ui]::ClickTab($tabs, 'Time View')
    [void](Wait-For 'the Time View tab to show' { [Ui]::IsWindowVisible($period) })
    [Ui]::ClickTab($tabs, 'Statistics')
    [void](Wait-For 'the Statistics tab to show' { [Ui]::IsWindowVisible($tree) })
    Select-Combo $stats 1039 0 # Today
    [void](Wait-For 'Today to show only current fixture rows' {
        [Ui]::VisibleTreeRows($tree, 'UI fixture this day') -eq 1 -and
        [Ui]::VisibleTreeRows($tree, 'UI fixture prior day') -eq 0 -and
        [Ui]::VisibleTreeRows($tree, $visible) -eq 0
    })
    Select-Combo $stats 1039 10 # All Time
    [void](Wait-For 'All Time to restore historical rows' { [Ui]::VisibleTreeRows($tree, $visible) -eq 1 })
    Write-Host 'Rows under a closed row join the tree when it is opened'
    $grouped = "PT UI grouped $token"
    $items = Get-TreeCount
    if (-not [Ui]::SelectTreeRow($tree, $processName)) { throw 'The sampled program has no row' }
    if ([Ui]::VisibleTreeRows($tree, $grouped) -ne 0) { throw 'The sampled program started out open' }
    [Ui]::Post($tree, 0x0100, 0x27, [IntPtr]::Zero) # WM_KEYDOWN, VK_RIGHT
    [void](Wait-For 'the row to open' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 1 })
    if ((Get-TreeCount) -le $items) {
        throw 'The tree held the rows under a closed row from the start'
    }
    [Ui]::Post($tree, 0x0100, 0x25, [IntPtr]::Zero) # VK_LEFT
    [void](Wait-For 'the row to close' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 0 })
    Write-Host 'Time View sets the date range, zooms to a day, and restores the overview'
    [Ui]::Text((Find-Control $stats 1019), 'UI graph')
    [void](Wait-For 'both graph fixture rows' {
        [Ui]::VisibleTreeRows($tree, 'UI graph Monday') -eq 1 -and
        [Ui]::VisibleTreeRows($tree, 'UI graph Friday') -eq 1
    })
    $graph = Find-Control $stats 1079
    $restore = Find-Control $stats 1078
    [Ui]::ClickTab($tabs, 'Time View')
    [void](Wait-For 'the graph to show' { [Ui]::IsWindowVisible($graph) })
    if ([Ui]::IsWindowEnabled($restore)) { throw 'Restore Range was on before any click on a bar' }
    Select-Combo $stats 1077 2 # Show all day gaps
    $firstBar = [IntPtr]((10 -shl 16) -bor 10)
    $lastBar = [IntPtr]((10 -shl 16) -bor ([Ui]::ClientWidth($graph) - 10))
    [Ui]::Post($graph, 0x0201, 1, $firstBar) # WM_LBUTTONDOWN
    Test-GraphRange 'a click on the first bar to select Monday' 1 0
    if (-not [Ui]::IsWindowEnabled($restore)) { throw 'Restore Range was off after a click on a bar' }
    # Friday is only there to click on if the graph still shows the whole range.
    [Ui]::Post($graph, 0x0201, 1, $lastBar)
    Test-GraphRange 'a click on the last bar to select Friday' 0 1
    Select-Combo $stats 1044 1 # Per Week
    Test-GraphRange 'the range to follow the selection to its week' 1 1
    Select-Combo $stats 1044 0 # Per Day
    Test-GraphRange 'the range to follow the selection back to Friday' 0 1
    Restore-GraphRange 0
    Test-GraphRange 'Restore Range to recover both days' 1 1

    Select-Combo $stats 1044 1 # Per Week
    [Ui]::Post($graph, 0x0201, 1, $firstBar)
    [Ui]::Post($graph, 0x0203, 1, $firstBar) # WM_LBUTTONDBLCLK
    [void](Wait-For 'the period to switch from Week to Day' { (Get-GraphPeriod) -eq 0 })
    Test-GraphRange 'double-click to narrow the week to Monday' 1 0
    Select-Combo $stats 1044 1
    [Ui]::Post($graph, 0x0201, 1, $firstBar)
    Test-GraphRange 'a click after zooming to stay on Monday' 1 0
    Select-Combo $stats 1044 2 # Per Month
    Restore-GraphRange 1
    Test-GraphRange 'Restore Range to recover the week' 1 1

    Select-Combo $stats 1044 0
    [Ui]::Post($graph, 0x0201, 1, $lastBar)
    Test-GraphRange 'a click on Friday before a quick range' 0 1
    if ([Ui]::ReadText((Find-Control $stats 1037)) -eq 'Click a bar to set the range') {
        throw 'A click on a bar did not select it'
    }
    Select-Combo $stats 1039 10 # All Time
    Test-GraphRange 'All Time to show both days' 1 1
    Wait-NoSelectedBar 'a quick range'

    Write-Host 'Statistics reopens with the start from before the click on a bar'
    Select-Combo $stats 1044 0
    [Ui]::Post($graph, 0x0201, 1, $lastBar)
    Test-GraphRange 'a click on Friday before closing' 0 1
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats
    [Ui]::Post($main, [Ui]::Command, 0x5354, [IntPtr]::Zero) # ST
    $stats = Find-Window '#32770' 'Statistics View'
    $tree = Find-Control $stats 1000
    [void](Wait-For 'the days before Friday to return' {
        [Ui]::VisibleTreeRows($tree, 'UI graph Monday') -eq 1 -and
        [Ui]::VisibleTreeRows($tree, 'UI graph Friday') -eq 1
    })
    [void](Wait-For 'the tag fixture to return' { [Ui]::VisibleTreeRows($tree, $visible) -eq 1 })
    Write-Host 'Add a custom tag beyond the legacy slots and apply it to a node'
    [Ui]::Post($stats, [Ui]::Command, 1049, [IntPtr]::Zero)
    $inputDialog = Find-Window '#32770' 'Add Tag'
    [Ui]::Text((Find-Control $inputDialog 1048), 'UI custom tag')
    [Ui]::Post($inputDialog, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $inputDialog
    $tags = Find-Control $stats 1036
    [void](Wait-For 'the added tag' {
        [Ui]::Send($tags, 0x1004, 0, [IntPtr]::Zero).ToInt32() -eq 16 # LVM_GETITEMCOUNT
    })
    if (-not [Ui]::SelectTreeRow($tree, $visible)) { throw 'Tagging fixture row is missing' }
    [Ui]::Post($stats, [Ui]::Command, 1035, [IntPtr]::Zero)
    Write-Host 'Removing a tag takes the one it asked about, also after another was removed'
    $count = Get-TagCount
    Add-Tag 'UI first spare tag'
    Add-Tag 'UI second spare tag'
    $question = Open-RemoveTag
    [Ui]::Post($main, [Ui]::Command, 0x4142, [IntPtr]::Zero) # AB
    $about = Find-Window '#32770' 'About'
    [Ui]::Post($question, [Ui]::Command, 1, [IntPtr]::Zero)
    [void](Wait-For 'the question to hide' { -not [Ui]::IsWindowVisible($question) })
    if ((Get-TagCount) -ne $count + 2) { throw 'The answer did not wait for About' }
    [Ui]::Post($tags, 0x0100, 0x26, [IntPtr]::Zero) # WM_KEYDOWN, VK_UP
    [void](Wait-For 'the first spare tag to get focus' {
        [Ui]::Send($tags, 0x100C, -1, [IntPtr]1).ToInt32() -eq $count # LVM_GETNEXTITEM, LVNI_FOCUSED
    })
    $second = Open-RemoveTag
    [Ui]::Post($second, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $second
    [void](Wait-For 'the first spare tag to go' { (Get-TagCount) -eq $count + 1 })
    [Ui]::Post($about, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $question
    [void](Wait-For 'the second spare tag to go' { (Get-TagCount) -eq $count })

    Write-Host 'Include and exclude a custom tag in Statistics'
    [Ui]::Post($stats, [Ui]::Command, 1050, [IntPtr]::Zero)
    $filters = Find-Window '#32770' 'Statistics Filters'
    [void][Ui]::Send((Find-Control $filters 1051), 0x0185, 1, [IntPtr]15) # LB_SETSEL
    [Ui]::Post($filters, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $filters
    [void](Wait-For 'the tag include filter' {
        [Ui]::VisibleTreeRows($tree, $visible) -eq 1 -and [Ui]::VisibleTreeRows($tree, $filtered) -eq 0
    })

    [Ui]::Post($stats, [Ui]::Command, 1050, [IntPtr]::Zero)
    $filters = Find-Window '#32770' 'Statistics Filters'
    [void][Ui]::Send((Find-Control $filters 1051), 0x0185, 0, [IntPtr]15)
    [void][Ui]::Send((Find-Control $filters 1052), 0x0185, 1, [IntPtr]15)
    [Ui]::Post($filters, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $filters
    [void](Wait-For 'the tag exclude filter' {
        [Ui]::VisibleTreeRows($tree, $visible) -eq 0 -and [Ui]::VisibleTreeRows($tree, $filtered) -eq 1
    })

    [Ui]::Post($stats, [Ui]::Command, 1050, [IntPtr]::Zero)
    $filters = Find-Window '#32770' 'Statistics Filters'
    [Ui]::Post($filters, [Ui]::Command, 1055, [IntPtr]::Zero)
    [Ui]::Post($filters, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $filters
    [Ui]::Text((Find-Control $stats 1019), $search)
    [void](Wait-For 'the Unicode text filter to keep one fixture row' {
        [Ui]::VisibleTreeRows($tree, $visible) -eq 1 -and [Ui]::VisibleTreeRows($tree, $filtered) -eq 0
    })

    Write-Host 'Limit Statistics to a time of day'
    # The fixture was in front from 10:00 to 10:10. The lists go by half hours.
    foreach ($case in @(@(21, 47, 0), @(20, 20, 1))) {
        [Ui]::Post($stats, [Ui]::Command, 1050, [IntPtr]::Zero)
        $filters = Find-Window '#32770' 'Statistics Filters'
        foreach ($choice in @(@(1088, $case[0]), @(1089, $case[1]))) {
            $combo = Find-Control $filters $choice[0]
            [void][Ui]::Send($combo, [Ui]::ComboSelect, $choice[1], [IntPtr]::Zero)
        }
        Save-Screenshot $filters 'filters'
        [Ui]::Post($filters, [Ui]::Command, 1, [IntPtr]::Zero)
        Close-Wait $filters
        [void](Wait-For "$($case[2]) fixture rows from half hour $($case[0])" {
            [Ui]::VisibleTreeRows($tree, $visible) -eq $case[2]
        })
    }
    [Ui]::Post($stats, [Ui]::Command, 1050, [IntPtr]::Zero)
    $filters = Find-Window '#32770' 'Statistics Filters'
    [Ui]::Post($filters, [Ui]::Command, 1055, [IntPtr]::Zero)
    [Ui]::Post($filters, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $filters

    Write-Host 'Timeline shows a day in order and follows the date range'
    $tabs = Find-Control $stats 1042
    $rows = Find-Control $stats 1087
    $strip = Find-Control $stats 1086
    $summary = Find-Control $stats 1085
    $priorDay = '0:10:00 tracked, from 10:00:00 to 10:10:00'
    # Soon after midnight the away time above began on the prior day, so leave it out there.
    $text = Find-Control $stats 1019
    [Ui]::Text($text, 'UI fixture')
    Select-Combo $stats 1039 1 # Yesterday
    [Ui]::ClickTab($tabs, 'Timeline')
    [void](Wait-For 'the timeline to show' { [Ui]::IsWindowVisible($rows) })
    if ([Ui]::IsWindowVisible($tree)) { throw 'The Statistics tree stayed visible beside the timeline' }
    [void](Wait-For 'the one interval of the prior day' {
        [Ui]::ReadText($summary) -eq $priorDay -and
        [Ui]::Send($rows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -eq 1 # LVM_GETITEMCOUNT
    })
    # The strip shows 10:00 to 11:00, so the interval is its first sixth.
    $x = [int]([Ui]::ClientWidth($strip) / 12)
    [Ui]::Post($strip, 0x0201, 1, [IntPtr]((40 -shl 16) -bor $x)) # WM_LBUTTONDOWN
    [void](Wait-For 'a click on the strip to select its row' {
        [Ui]::Send($rows, 0x100C, -1, [IntPtr]1).ToInt32() -eq 0 # LVM_GETNEXTITEM, LVNI_FOCUSED
    })
    [Ui]::Text($text, '')
    [void][Ui]::Send($stats, [Ui]::Command, 1083, [IntPtr]::Zero) # Next day
    [void](Wait-For 'the time tracked today' {
        [Ui]::ReadText($summary) -ne $priorDay -and
        [Ui]::Send($rows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -gt 1
    })
    Save-Screenshot $stats 'timeline'
    $programs = [Ui]::Send($rows, 0x1004, 0, [IntPtr]::Zero).ToInt32()
    Select-Combo $stats 1084 1 # By window
    [void](Wait-For 'the windows of one program to get rows of their own' {
        [Ui]::Send($rows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -gt $programs
    })
    Save-Screenshot $stats 'timeline-windows'
    [Ui]::Text($text, 'UI fixture')
    [void][Ui]::Send($stats, [Ui]::Command, 1081, [IntPtr]::Zero) # Previous day
    [void](Wait-For 'the prior day to return' { [Ui]::ReadText($summary) -eq $priorDay })

    Write-Host 'The timeline fits a small window'
    $size = [Ui]::WindowSize($stats)
    $scale = [Ui]::GetDpiForWindow($stats) / 96
    $problems = @()
    [Ui]::Resize($stats, [int](900 * $scale), [int](300 * $scale))
    [Ui]::Text($text, '')
    [void][Ui]::Send($stats, [Ui]::Command, 1083, [IntPtr]::Zero) # Next day
    [void](Wait-For 'more rows than fit' { [Ui]::HasStyle($rows, 0x00200000) }) # WS_VSCROLL
    [void][Ui]::Send($stats, 0, 0, [IntPtr]::Zero) # Wait for the list to be laid out.
    Save-Screenshot $stats 'timeline-low'
    if ([Ui]::HasStyle($rows, 0x00100000)) { # WS_HSCROLL
        $problems += 'the vertical scroll bar brought a horizontal one along'
    }
    [Ui]::Resize($stats, [int](400 * $scale), [int](300 * $scale)) # As small as dragging makes it.
    Save-Screenshot $stats 'timeline-small'
    $misplaced = [Ui]::Misplaced($stats, 1081..1087)
    if ($misplaced) { $problems += "controls $misplaced are cut off or overlap" }
    if ($problems) { throw "In a small window, $($problems -join ' and ')" }
    [Ui]::Resize($stats, $size[0], $size[1])
    Select-Combo $stats 1039 10 # All Time
    [Ui]::Text($text, $search)
    [void](Wait-For 'the text filter to leave nothing of today' {
        [Ui]::Send($rows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -eq 0
    })
    [Ui]::ClickTab($tabs, 'Statistics')
    [void](Wait-For 'the Statistics tree to show' { [Ui]::IsWindowVisible($tree) })
    [void](Wait-For 'the text filter to apply to All Time' {
        [Ui]::VisibleTreeRows($tree, $visible) -eq 1 -and [Ui]::VisibleTreeRows($tree, $filtered) -eq 0
    })

    Write-Host 'Set, list, change and remove a daily limit'
    Enable-Notifications $stats
    $limited = 'UI fixture this day'
    [Ui]::Text((Find-Control $stats 1019), '')
    [void](Wait-For 'a row to set a limit on' { [Ui]::SelectTreeRow($tree, $limited) })
    [Ui]::Post($stats, [Ui]::Command, 0x4C49, [IntPtr]::Zero) # LI
    $question = Find-Window '#32770' 'Daily Limit'
    [Ui]::Text((Find-Control $question 1048), '0:01')
    Save-Screenshot $question 'limit-question'
    [Ui]::Post($question, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $question
    # The row has 10 minutes today, so the next sample announces the limit.
    if ($env:CI) { Start-Sleep -Seconds 3 }
    Show-Notification 'Daily limit reached' 'limit-notification' $stats
    [Ui]::Post($main, [Ui]::Command, 0x444C, [IntPtr]::Zero) # DL
    $limits = Find-Window '#32770' 'Daily Limits'
    $limitRows = Find-Control $limits 1090
    if ([Ui]::Send($limitRows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -ne 1) { # LVM_GETITEMCOUNT
        throw 'The list did not show the one limit'
    }
    Save-Screenshot $limits 'limits'
    [Ui]::Post((Find-Control $limits 1091), [Ui]::Click, 0, [IntPtr]::Zero) # Change
    $question = Find-Window '#32770' 'Daily Limit'
    if ([Ui]::ReadText((Find-Control $question 1048)) -ne '1') { throw 'The question did not start from the limit' }
    [Ui]::Text((Find-Control $question 1048), '90')
    [Ui]::Post($question, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $question
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    Run-Tool $python @($dbScript, 'limits', $db, $limited, '90')

    Write-Host 'Daily Limits keeps up with Statistics beside it'
    $deleted = 'UI fixture prior day'
    [void](Wait-For 'a second row to set a limit on' { [Ui]::SelectTreeRow($tree, $deleted) })
    [Ui]::Post($stats, [Ui]::Command, 0x4C49, [IntPtr]::Zero) # LI
    $question = Find-Window '#32770' 'Daily Limit'
    [Ui]::Text((Find-Control $question 1048), '45')
    [Ui]::Post($question, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $question
    [void](Wait-For 'the second limit to be listed' {
        [Ui]::Activate($limits)
        [Ui]::Send($limitRows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -eq 2
    })
    [Ui]::Post($stats, [Ui]::Command, 0x444C, [IntPtr]::Zero) # DL, here Delete Nodes
    $confirm = Find-Window '#32770' 'Delete Nodes'
    [Ui]::Post($confirm, [Ui]::Command, 1, (Find-Control $confirm 1))
    Close-Wait $confirm
    [void](Wait-For 'the node to be deleted' { [Ui]::VisibleTreeRows($tree, $deleted) -eq 0 })
    # Its row is the selected one. Without a click the list isn't activated, so it doesn't
    # refresh before it gets the command.
    [Ui]::Post($limits, [Ui]::Command, 1091, [IntPtr]::Zero) # Change
    [void](Wait-For 'the row of the deleted node to go away' {
        [Ui]::Send($limitRows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -eq 1
    })
    if ([Ui]::Find($app.Id, '#32770', 'Daily Limit') -ne [IntPtr]::Zero) {
        throw 'Change asked for the limit of a deleted node'
    }
    [Ui]::Post((Find-Control $limits 1092), [Ui]::Click, 0, [IntPtr]::Zero) # Remove
    [void](Wait-For 'the limit to leave the list' {
        [Ui]::Send($limitRows, 0x1004, 0, [IntPtr]::Zero).ToInt32() -eq 0
    })
    if ([Ui]::IsWindowEnabled((Find-Control $limits 1092))) { throw 'Remove stayed on with nothing to remove' }
    [Ui]::Post($limits, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $limits
    [Ui]::Text((Find-Control $stats 1019), $search)
    [void](Wait-For 'the text filter to apply again' {
        [Ui]::VisibleTreeRows($tree, $visible) -eq 1 -and [Ui]::VisibleTreeRows($tree, $limited) -eq 0
    })
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats

    Write-Host 'HTML and SQLite exports keep the filtered view'
    $html = Join-Path $scratch 'view.html'
    $sqlite = Join-Path $scratch 'view.sqlite'
    Save-Export 0x4548 'Save Exported HTML File As...' $html # EH
    $page = [IO.File]::ReadAllText($html)
    if (-not $page.Contains($visible) -or $page.Contains($filtered)) {
        throw 'HTML export did not contain the filtered view'
    }
    Save-Export 0x4546 'Save Exported Database View As...' $sqlite # EF
    Run-Tool $python @($dbScript, 'export', $sqlite)

    Write-Host 'Export CSV and JSON from Statistics and pt-db'
    $pathsCsv = Join-Path $scratch 'paths.csv'
    $tagsCsv = Join-Path $scratch 'tags.csv'
    $treeJson = Join-Path $scratch 'tree.json'
    Save-Export 0x4543 'Save Path CSV As...' $pathsCsv # EC
    Save-Export 0x4554 'Save Daily Tag CSV As...' $tagsCsv # ET
    Save-Export 0x454A 'Save Activity JSON As...' $treeJson # EJ
    $timelineCsv = Join-Path $scratch 'timeline.csv'
    Save-Export 0x4549 'Save Timeline CSV As...' $timelineCsv # EI
    Run-Tool $python @($dbScript, 'reports', $pathsCsv, $tagsCsv, $treeJson, $timelineCsv)
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    $scriptPaths = Join-Path $scratch 'scripted-paths.csv'
    $scriptTags = Join-Path $scratch 'scripted-tags.csv'
    $scriptTree = Join-Path $scratch 'scripted-tree.json'
    Run-Tool $dbTool @('export-csv', $db, $scriptPaths, '--text', $search)
    Run-Tool $dbTool @('export-tags-csv', $db, $scriptTags, '--text', $search)
    Run-Tool $dbTool @('export-json', $db, $scriptTree, '--text', $search)
    $scriptTimeline = Join-Path $scratch 'scripted-timeline.csv'
    Run-Tool $dbTool @('export-timeline-csv', $db, $scriptTimeline, '--text', $search, '--hours', '9:00-11:00')
    Run-Tool $python @($dbScript, 'reports', $scriptPaths, $scriptTags, $scriptTree, $scriptTimeline)

    Write-Host 'Merge a .PT file and a SQLite file from the open dialog'
    foreach ($path in @($mergePt, $mergeSqlite)) {
        [Ui]::Post($main, [Ui]::Command, 0x4D44, [IntPtr]::Zero) # MD
        $open = Find-Window '#32770' 'Merge Database File Into Current Database...'
        Submit-FileDialog $open (Find-FileNameEdit $open) $path
    }
    [void][Ui]::Send($main, 0, 0, [IntPtr]::Zero)
    Run-Tool $python @($dbScript, 'merge', $db, $legacyReference, $mergeSqlite)

    Write-Host 'Scale and delete only the days in the displayed range'
    [Ui]::Post($main, [Ui]::Command, 0x5354, [IntPtr]::Zero) # ST
    $stats = Find-Window '#32770' 'Statistics View'
    $tree = Find-Control $stats 1000
    [Ui]::Text((Find-Control $stats 1019), '')
    Select-Combo $stats 1039 0 # Today
    [void](Wait-For 'Today fixture to appear' {
        [Ui]::VisibleTreeRows($tree, 'UI fixture this day') -eq 1
    })
    if (-not [Ui]::SelectTreeRow($tree, 'UI fixture this day')) { throw 'Date edit fixture row is missing' }
    [Ui]::Post($stats, [Ui]::Command, 0x524F, [IntPtr]::Zero) # RO
    $inputDialog = Find-Window '#32770' 'Manual Override in Date Range'
    [Ui]::Text((Find-Control $inputDialog 1048), '50')
    [Ui]::Post($inputDialog, [Ui]::Command, 1, [IntPtr]::Zero)
    Close-Wait $inputDialog
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    Run-Tool $python @($dbScript, 'range-scale', $db)

    if (-not [Ui]::SelectTreeRow($tree, 'UI fixture this day')) { throw 'Scaled fixture row is missing' }
    [Ui]::Post($stats, [Ui]::Command, 0x5244, [IntPtr]::Zero) # RD
    $confirm = Find-Window '#32770' 'Delete Time in Date Range'
    [Ui]::Post($confirm, [Ui]::Command, 1, (Find-Control $confirm 1))
    Close-Wait $confirm
    [void](Wait-For 'deleted day to leave the Today view' {
        [Ui]::VisibleTreeRows($tree, 'UI fixture this day') -eq 0
    })
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    Run-Tool $python @($dbScript, 'range-delete', $db)
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats

    Write-Host 'Selected rows under a closed row take edits before it was opened'
    [Ui]::Post($main, [Ui]::Command, 0x5354, [IntPtr]::Zero) # ST
    $stats = Find-Window '#32770' 'Statistics View'
    $tree = Find-Control $stats 1000
    Select-Combo $stats 1039 10 # All Time
    [void](Wait-For 'All Time to show' { [Ui]::VisibleTreeRows($tree, $visible) -eq 1 })
    if (-not [Ui]::SelectTreeRow($tree, $processName)) { throw 'The sampled program has no row' }
    [Ui]::Post($tree, 0x0100, 0x27, [IntPtr]::Zero) # WM_KEYDOWN, VK_RIGHT
    [void](Wait-For 'the row to open' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 1 })
    $open = Get-TreeCount
    [Ui]::Post($tree, 0x0100, 0x25, [IntPtr]::Zero) # VK_LEFT
    [void](Wait-For 'the row to close' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 0 })
    [Ui]::Post($tree, 0x0100, 0x27, [IntPtr]::Zero)
    [void](Wait-For 'the row to open again' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 1 })
    if ((Get-TreeCount) -ne $open) { throw 'Opening a row again added its rows again' }
    [void][Ui]::Send($stats, [Ui]::Command, 0x5341, [IntPtr]::Zero) # SA
    [Ui]::Post($tree, 0x0100, 0x25, [IntPtr]::Zero)
    [void](Wait-For 'the selected row to close' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 0 })
    Select-Combo $stats 1039 10
    [void](Wait-For 'a refresh to leave out the rows under it' { -not [Ui]::HasTreeRow($tree, $grouped) })
    [void][Ui]::Send($stats, [Ui]::Command, 0x4849, [IntPtr]::Zero) # HI
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    if ([int](Run-Tool $python @($dbScript, 'hidden', $db, $grouped)) -ne 1) {
        throw 'Hide left out a selected row under a closed one'
    }
    # The top row can't be hidden and is still selected.
    [void][Ui]::Send($stats, [Ui]::Command, 0x5548, [IntPtr]::Zero) # UH
    [void](Wait-For 'the hidden rows to return' { [Ui]::VisibleTreeRows($tree, $visible) -eq 1 })
    if ([Ui]::HasTreeRow($tree, $grouped)) { throw 'The closed row came back open' }

    Write-Host 'Rows that join the tree later show that they are selected'
    if (-not [Ui]::ToggleTreeRow($tree, $processName)) { throw 'The sampled program did not return' }
    [void](Wait-For 'the row to open without a key' { [Ui]::VisibleTreeRows($tree, $grouped) -eq 1 })
    if (-not [Ui]::IsTreeRowSelected($tree, $grouped)) { throw 'A selected row lost its highlight' }

    Write-Host 'The number pad opens every row, also ones that were not in the tree'
    $items = Get-TreeCount
    if ([Ui]::ClosedTreeRows($tree) -eq 0) { throw 'Every row was open already' }
    [Ui]::Post($tree, 0x0100, 0x24, [IntPtr]::Zero) # VK_HOME
    [Ui]::Post($tree, 0x0100, 0x6A, [IntPtr]::Zero) # VK_MULTIPLY
    [void](Wait-For 'every row to open' { [Ui]::ClosedTreeRows($tree) -eq 0 })
    if ((Get-TreeCount) -le $items) { throw 'Opening every row added none' }
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats

    Write-Host 'Tray left click opens Statistics'
    [Ui]::Post($main, 0x0401, 1, [IntPtr]0x0202) # WM_TRAY, WM_LBUTTONUP
    $stats = Find-Window '#32770' 'Statistics View'
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats

    Write-Host 'A notification click opens Statistics, and Daily Limits opens again after closing'
    [Ui]::Post($main, [Ui]::Command, 0x444C, [IntPtr]::Zero) # DL
    $limits = Find-Window '#32770' 'Daily Limits'
    [Ui]::Post($main, 0x0401, 1, [IntPtr]0x0405) # WM_TRAY, NIN_BALLOONUSERCLICK
    $stats = Find-Window '#32770' 'Statistics View'
    [Ui]::Post($limits, [Ui]::Command, 2, [IntPtr]::Zero)
    [void](Wait-For 'Daily Limits to hide' { -not [Ui]::IsWindowVisible($limits) })
    [Ui]::Post($main, [Ui]::Command, 0x444C, [IntPtr]::Zero) # DL
    $again = Find-Window '#32770' 'Daily Limits'
    [Ui]::Post($again, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $again
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats
    Close-Wait $limits

    Write-Host 'An answer held up by another dialog goes to the row it was asked about'
    [Ui]::Post($main, [Ui]::Command, 0x5354, [IntPtr]::Zero) # ST
    $stats = Find-Window '#32770' 'Statistics View'
    $tree = Find-Control $stats 1000
    [void](Wait-For 'a row to scale' { [Ui]::SelectTreeRow($tree, 'UI graph Monday') })
    [Ui]::Post($stats, [Ui]::Command, 0x4D4F, [IntPtr]::Zero) # MO
    $inputDialog = Find-Window '#32770' 'Manual Override'
    [Ui]::Text((Find-Control $inputDialog 1048), '50')
    [Ui]::Post($main, [Ui]::Command, 0x4142, [IntPtr]::Zero) # AB
    $about = Find-Window '#32770' 'About'
    [Ui]::Post($inputDialog, [Ui]::Command, 1, [IntPtr]::Zero)
    [void](Wait-For 'the question to hide' { -not [Ui]::IsWindowVisible($inputDialog) })
    if (-not [Ui]::SelectTreeRow($tree, 'UI graph Friday')) { throw 'The other row is missing' }
    [Ui]::Post($about, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $inputDialog
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    foreach ($row in @(@('UI graph Monday', 300), @('UI graph Friday', 600))) {
        if ([int](Run-Tool $python @($dbScript, 'sample', $db, $row[0])) -ne $row[1]) {
            throw 'Manual Override did not scale the row it asked about'
        }
    }
    [Ui]::Post($stats, [Ui]::Command, 2, [IntPtr]::Zero)
    Close-Wait $stats

    Write-Host 'Every dialog opens again after closing under another one'
    foreach ($dialog in @(
        @(0x5354, 'Statistics View'), @(0x5452, 'Tracking Rules'),
        @(0x4153, 'Advanced Settings'), @(0x4142, 'About')
    )) {
        $command, $title = $dialog
        [Ui]::Post($main, [Ui]::Command, $command, [IntPtr]::Zero)
        $under = Find-Window '#32770' $title
        [Ui]::Post($main, [Ui]::Command, 0x444C, [IntPtr]::Zero) # DL
        $limits = Find-Window '#32770' 'Daily Limits'
        [Ui]::Post($under, [Ui]::Command, 2, [IntPtr]::Zero)
        [void](Wait-For "$title to hide" { -not [Ui]::IsWindowVisible($under) })
        # Twice, like a double click on the tray icon: that must not open two.
        [Ui]::Post($main, [Ui]::Command, $command, [IntPtr]::Zero)
        [Ui]::Post($main, [Ui]::Command, $command, [IntPtr]::Zero)
        $again = Find-Window '#32770' $title
        $problems = @()
        # The second Statistics window frees the tag colors of the hidden one.
        if ($title -eq 'Statistics View' -and
            [Ui]::Send((Find-Control $under 1036), 0x1002, 1, [IntPtr]::Zero) -ne [IntPtr]::Zero) { # LVM_GETIMAGELIST
            $problems += 'its tag list kept an image list that is gone'
        }
        [Ui]::Post($again, [Ui]::Command, 2, [IntPtr]::Zero)
        Close-Wait $again
        if ([Ui]::Find($app.Id, '#32770', $title) -ne [IntPtr]::Zero) { throw "$title opened twice" }
        if ($title -eq 'Statistics View') {
            # Windows can still resize it, for example when the display scale changes.
            [void][Ui]::Send((Find-Control $under 1079), 5, 0, [IntPtr]::Zero) # WM_SIZE
            $busy = $app.TotalProcessorTime
            Start-Sleep -Seconds 2
            $busy = ($app.TotalProcessorTime - $busy).TotalSeconds
            if ($busy -gt 1) { $problems += "it kept the app busy for $busy of 2 seconds" }
        }
        if ($problems) { throw "With $title closed but still there, $($problems -join ' and ')" }
        [Ui]::Post($limits, [Ui]::Command, 2, [IntPtr]::Zero)
        Close-Wait $limits
        Close-Wait $under
    }

    Write-Host 'Pause stops new samples'
    [void][Ui]::Send($main, [Ui]::Command, 0x504D, [IntPtr]::Zero) # PM
    $sample = [Windows.Forms.Form]::new()
    $sample.Text = "PT UI paused $token"
    $sample.Show()
    $pausedPath = "$processName - $($sample.Text)"
    [void](Wait-For 'the paused fixture window to get focus' {
        [Ui]::Activate($sample.Handle)
        [Ui]::GetForegroundWindow() -eq $sample.Handle
    })
    Start-Sleep -Seconds 3
    [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
    if ([int](Run-Tool $python @($dbScript, 'sample', $db, $pausedPath)) -ne 0) {
        throw 'A new sample was recorded while paused'
    }
    $sample.Text = "PT UI resumed $token"
    [void][Ui]::Send($main, [Ui]::Command, 0x5250, [IntPtr]::Zero) # RP
    [void](Wait-For 'tracking to resume from the tray command' {
        [Ui]::Activate($sample.Handle)
        [void][Ui]::Send($main, [Ui]::QueryEndSession, 0, [IntPtr]::Zero)
        [int](Run-Tool $python @($dbScript, 'sample', $db, "$processName - $($sample.Text)")) -gt 0
    })
    $sample.Dispose()
    $sample = $null

    [Ui]::Post($main, [Ui]::Command, 0x4558, [IntPtr]::Zero) # EX
    if (-not $app.WaitForExit(10000) -or $app.ExitCode -ne 0) { throw 'Test app did not exit cleanly' }
    Write-Host 'Windows UI tests passed'
}
finally {
    if ($sample) { $sample.Dispose() }
    if ($app) {
        try {
            if (-not $app.HasExited) {
                $app.Kill()
                if (-not $app.WaitForExit(10000)) { throw 'Test app did not stop' }
            }
        }
        finally { $app.Dispose() }
    }
    Remove-Item -LiteralPath $scratch -Recurse -Force
}
