# What became of the program, for a test that lost it: gone, stuck, or busy.
$all = @(Get-Process rusearch -ErrorAction SilentlyContinue)
if (-not $all) { '     rusearch is not running' }
$was = @{}; foreach ($p in $all) { $was[$p.Id] = $p.CPU }
Start-Sleep 2
foreach ($p in $all) { $p.Refresh(); "     rusearch $($p.Id): answering $($p.Responding), used $([math]::Round($p.CPU - $was[$p.Id], 2)) s of processor in 2 s, $($p.Threads.Count) threads, started $($p.StartTime.ToString('HH:mm:ss'))" }
Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'Application Error', 'Application Hang', 'Windows Error Reporting'; StartTime = (Get-Date).AddMinutes(-15) } -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -match 'rusearch|msedgewebview2' } | Select-Object -First 6 | ForEach-Object { '     ' + (($_.Message -replace '\s+', ' ').Substring(0, [math]::Min(420, $_.Message.Length - 40))) }
